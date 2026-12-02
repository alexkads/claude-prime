import { expect, mock, test } from 'claude-code/testing'
import type { Engine } from 'claude-code/testing'
import type { On } from 'claude-code'

import { lerPedido } from '../hooks/regras'

type Chamada = { script: string; pedido: Record<string, unknown> }

const USUARIO = { kind: 'sdk' } as const
const TELA = { isFullscreen: false, columns: 100 }

/** O motor por baixo do mod: `responder` faz o papel dos scripts Python. */
function motor(on: On, responder: (c: Chamada) => unknown) {
  const enviados: string[] = []
  const chamadas: Chamada[] = []
  const relogio = mock.clock(on)
  on('command.register', (_, e) => ({ value: { command: e.name } }))
  on('tool.register', (_, e) => ({ value: { tool: `mcp__prime__${e.name}` } }))
  on('ui.open', () => ({ value: { isPlaced: true } }))
  on('ui.status', () => ({ value: undefined }))
  on('ui.toast', () => ({ value: undefined }))
  on('session.id', () => ({ value: 's1' }))
  on('session.cwd', () => ({ value: '/projeto' }))
  on('process.hookEnv', () => ({ value: { CLAUDE_PID: '42' } }))
  on('session.stop', (_, e) => ({ isTurnRunning: e.isTurnRunning }))
  on('turn.start', (_, e) => ({ turnId: e.turnId }))
  on('turn.step', async function* (_, e) {
    return { turnId: e.turnId, index: e.index, answer: 'ok', toolUses: [], stopReason: 'end_turn' as const, usage: null }
  })
  on('turn.complete', (_, e) => ({ text: e.answer }))
  on('prompt.submit', (_, e) => {
    enviados.push(e.text)

    return { text: e.text }
  })
  on('process.run', (_, e) => {
    const chamada = {
      script: e.argv.slice(1).join(' ').replace(/^.*\/scripts\//, ''),
      pedido: JSON.parse(e.init?.stdin ?? '{}') as Record<string, unknown>,
    }
    chamadas.push(chamada)

    return {
      value: {
        exitCode: 0,
        stdout: JSON.stringify(responder(chamada)),
        stderr: '',
        isStdoutTruncated: false,
        isStderrTruncated: false,
      },
    }
  })

  return { enviados, chamadas, relogio }
}

const comando = ($: Engine, command: string, args: string) =>
  $.command.run({ command, args, origin: USUARIO, presentation: TELA })

let turno = 0

async function fimDoTurno($: Engine, relogio: { settle: () => Promise<void> }, reason: 'answer' | 'aborted' = 'answer', respostas = 1) {
  await relogio.settle()
  turno += 1
  await $.turn.start({ turnId: `t${turno}`, text: '' })

  for (let index = 0; index < respostas; index += 1) {
    for await (const _ of $.turn.step({ turnId: `t${turno}`, index, model: 'm', messageCount: 1 })) {
      // só consome
    }
  }

  await $.turn.complete({
    answer: 'ok',
    durationMs: 1,
    isAborted: reason === 'aborted',
    turnId: `t${turno}`,
    reason,
    usage: {
      input_tokens: 10,
      output_tokens: 90,
      cache_read_input_tokens: 5000,
      cache_creation_input_tokens: 400,
      model: 'm',
    },
  })
  await relogio.settle()
}

const reprova = (marca: string) => ({ repetido: false, passou: false, codigo: 1, saida: 'teste X falhou', marca })
const aprova = { repetido: false, passou: true, codigo: 0, saida: '', marca: 'm' }

test('lê as opções do /autonomo', () => {
  expect(lerPedido('--rodadas 5 --minutos 10 corrija o --flag')).toEqual({
    tarefa: 'corrija o --flag',
    limites: { rodadas: 5, turnos: 12, minutos: 10, tokens: 80_000 },
  })
  expect(lerPedido('--rodadas zero')).toHaveProperty('erro')
  expect(lerPedido('--voltas 3')).toHaveProperty('erro')
})

test('a ferramenta python devolve a saída e o erro', async ($, on) => {
  const { chamadas } = motor(on, c =>
    c.pedido.codigo === '1/0'
      ? { saida: '', erro: 'ZeroDivisionError', novo: false }
      : { saida: '42\n', erro: null, novo: false },
  )
  const certo = await $.tool.call({ tool: 'mcp__prime__python', codigo: '41+1' })
  expect(JSON.stringify(certo)).toContain('42')
  expect(chamadas[0]?.pedido).toEqual({
    codigo: '41+1',
    limite: 120,
    agente: '',
    sessao: 's1',
    pasta: '/projeto',
    pai: 42,
  })
  const errado = await $.tool.call({ tool: 'mcp__prime__python', codigo: '1/0' })
  expect(JSON.stringify(errado)).toContain('ZeroDivisionError')
})

test('portão que falha continua o trabalho, e o que passa encerra', async ($, on) => {
  let passa = false
  const { enviados, relogio } = motor(on, () => (passa ? aprova : reprova('m1')))
  await comando($, 'portao', 'cargo xtask dev')
  await comando($, 'autonomo', 'corrija o teste X')
  await fimDoTurno($, relogio)
  expect(enviados).toHaveLength(2)
  expect(enviados[0]).toContain('corrija o teste X')
  expect(enviados[1]).toContain('teste X falhou')
  passa = true
  await fimDoTurno($, relogio)
  await fimDoTurno($, relogio)
  expect(enviados).toHaveLength(2)
  expect((await comando($, 'prime', '')).text).toContain('todos os portões passaram')
})

test('para no limite de rodadas e pede só o resumo', async ($, on) => {
  const { enviados, relogio } = motor(on, () => reprova('m1'))
  await comando($, 'portao', 'false')
  await comando($, 'autonomo', '--rodadas 1 faça')

  for (let i = 0; i < 4; i += 1) {
    await fimDoTurno($, relogio)
  }

  expect(enviados).toHaveLength(3)
  expect(enviados[2]).toContain('Não comece trabalho novo')
})

test('conta as respostas do modelo e os tokens, menos a leitura do cache', async ($, on) => {
  const { enviados, relogio } = motor(on, () => reprova('m1'))
  await comando($, 'portao', 'false')
  await comando($, 'autonomo', '--turnos 5 faça')
  await fimDoTurno($, relogio, 'answer', 3)
  expect((await comando($, 'prime', '')).text).toContain('3 de 5 turnos, 500 de 80000 tokens')
  await fimDoTurno($, relogio, 'answer', 2)
  expect(enviados).toHaveLength(3)
  expect(enviados[2]).toContain('5 turnos do modelo usados')
})

test('avisa quando um bash() termina, só com a conversa parada', async ($, on) => {
  const aviso = { comando: 'make', codigo: 2, segundos: 9, saida: 'quebrou', arquivo: '/tmp/p.log' }
  const { enviados, chamadas, relogio } = motor(on, c => {
    if (c.script === 'repl.py aguardar') {
      return { estado: 'pronto' }
    }

    return c.script === 'repl.py colher' ? { avisos: [aviso] } : { saida: '', erro: null, pendentes: c.pedido.codigo === 'b' ? 1 : 0 }
  })
  await $.tool.call({ tool: 'mcp__prime__python', codigo: 'a' })
  await fimDoTurno($, relogio)
  expect(chamadas).toHaveLength(1)
  await $.tool.call({ tool: 'mcp__prime__python', codigo: 'b' })
  expect(enviados).toHaveLength(0)
  await fimDoTurno($, relogio)
  expect(enviados).toHaveLength(1)
  expect(enviados[0]).toContain('`make` saiu com 2')
  expect(enviados[0]).toContain('quebrou')
})

test('sem mudança nos arquivos, a tentativa conta até esgotar o portão', async ($, on) => {
  const { enviados, chamadas, relogio } = motor(on, c =>
    c.pedido.anterior === 'm1' ? { repetido: true, marca: 'm1' } : reprova('m1'),
  )
  await comando($, 'portao', 'false')
  await comando($, 'autonomo', '--rodadas 50 --turnos 50 faça')

  for (let i = 0; i < 6; i += 1) {
    await fimDoTurno($, relogio)
  }

  expect(chamadas).toHaveLength(4)
  expect(enviados).toHaveLength(5)
  expect(enviados[4]).toContain('falhou 4 vezes')
})

test('Stop, turno interrompido e /autonomo parar encerram', async ($, on) => {
  const { enviados, relogio } = motor(on, () => reprova('m1'))
  await comando($, 'portao', 'false')
  await comando($, 'autonomo', 'a')
  await relogio.settle()
  await $.session.stop({ isTurnRunning: true })
  await fimDoTurno($, relogio)
  await comando($, 'autonomo', 'b')
  await fimDoTurno($, relogio, 'aborted')
  await fimDoTurno($, relogio)
  await comando($, 'autonomo', 'c')
  await comando($, 'autonomo', 'parar')
  await fimDoTurno($, relogio)
  expect(enviados).toHaveLength(3)
})

test('só o usuário liga portão e autônomo', async ($, on) => {
  const { enviados } = motor(on, () => aprova)
  const origin = { kind: 'scheduled-trigger' } as const

  for (const command of ['portao', 'autonomo', 'meta']) {
    const r = await $.command.run({ command, args: 'rm -rf x', origin, presentation: TELA })
    expect(r.text).toContain('Só o usuário')
  }

  expect(enviados).toHaveLength(0)
})

test('a meta só fecha com provas e portões passando', async ($, on) => {
  let passa = false
  const { enviados, relogio } = motor(on, () => (passa ? aprova : reprova('m1')))
  const concluir = (provas: unknown[]) =>
    $.tool.call({ tool: 'mcp__prime__meta', acao: 'concluir', provas }).then(r => JSON.stringify(r))
  const provas = [{ requisito: 'compila', prova: 'cargo build saiu com 0' }]
  expect(await concluir(provas)).toContain('Não há meta ativa')
  await comando($, 'meta', 'entregar o relatório')
  await comando($, 'portao', 'cargo test')
  await comando($, 'autonomo', '')
  await relogio.settle()
  expect(await concluir([])).toContain('cada requisito')
  expect(await concluir(provas)).toContain('continua aberta')
  passa = true
  expect(await concluir(provas)).toContain('Meta concluída')
  await fimDoTurno($, relogio)
  expect(enviados).toHaveLength(1)
})

test('o painel mostra tudo e o botão para o autônomo', async ($, on) => {
  const { enviados, relogio } = motor(on, () => reprova('m1'))
  await comando($, 'meta', 'entregar o relatório')
  await comando($, 'portao', 'cargo test')
  await comando($, 'autonomo', '')
  await relogio.settle()

  for (const surface of ['terminal', 'desktop', 'vscode', 'mobile'] as const) {
    const ui = await $.ui.mount({
      plugin: 'prime',
      component: 'Pane',
      requestId: 'prime',
      surface,
      props: {
        title: 'Prime',
        isFocused: false,
        bodyColumns: 40,
        placement: 'dock',
        scroll: { offset: 0, bodyRows: 20 },
        view: {},
      },
    })
    expect(await ui.find({ type: 'Text', text: /entregar o relatório/ })).toBeDefined()
    expect(await ui.find({ type: 'Text', text: /cargo test/ })).toBeDefined()

    if (surface === 'mobile') {
      await ui.press({ key: 'parar' })
    }

    await ui.unmount()
  }

  await fimDoTurno($, relogio)
  expect(enviados).toHaveLength(1)
})

const etapa = (andamento: string) => ({ id: 'um', andamento, vezes: 1, prontos: 0, itens: 1 })
const passo = (situacao: string, resto: Record<string, unknown> = {}) => ({
  acoes: [],
  recusa: null,
  prazo: null,
  aviso: null,
  visao: { fluxo: 'teste', situacao, motivo: '', etapas: [etapa(situacao === 'rodando' ? 'rodando' : 'feito')] },
  ...resto,
})

test('um fluxo inicia o subagente, confere a entrega e avisa no fim', async ($, on) => {
  const eventos: Record<string, unknown>[] = []
  const { enviados, relogio } = motor(on, c => {
    if (c.pedido.op === 'iniciar') {
      return {
        ...passo('rodando'),
        execucao: '/dados/1',
        acoes: [{ tipo: 'agente', chave: '0.0.1', descricao: 'teste: um', modelo: 'haiku', prompt: 'Faça.' }],
      }
    }

    const evento = c.pedido.evento as Record<string, unknown>
    eventos.push(evento)

    if (evento.tipo === 'entregar') {
      return passo('rodando', { recusa: (evento.valores as { n: unknown }).n === 1 ? null : 'n: não é um número' })
    }

    return evento.tipo === 'fim' ? passo('concluido', { aviso: '[Fluxo teste concluído]' }) : passo('rodando')
  })
  const pedidos: unknown[] = []
  on('agent.spawn', (_, e) => {
    pedidos.push([e.prompt, e.model])

    return { model: 'haiku' }
  })
  // Só o Claude Code de verdade dá o id do subagente. Aqui ele entra pela leitura do estado.
  on('state.get', { key: 'fluxo' }, async (_, e, next) => {
    const r = await next(e)
    const lido = r.value as { value?: { value?: object | null } }
    const f = lido.value?.value

    return f ? ({ ...r, value: { ...lido, value: { ...lido.value, value: { ...f, agentes: ['a1'] } } } } as never) : r
  })
  on('agent.report', (_, e) => ({ text: e.text }))

  expect(JSON.stringify(await comando($, 'fluxo', 'rodar teste'))).toContain('começou')
  expect(pedidos).toEqual([['Faça.', 'haiku']])
  expect(JSON.stringify(await comando($, 'fluxo', 'rodar teste'))).toContain('/fluxo parar')

  const entregar = (agentId: string | undefined, n: unknown) =>
    $.tool.call({ tool: 'mcp__prime__entregar', agentId, valores: { n } } as never)
  expect(await entregar('a1', 'x')).toHaveProperty('text', 'n: não é um número')
  expect(JSON.stringify(await entregar('a1', 1))).toContain('Entregue')
  expect(await entregar('outro', 1)).toHaveProperty('isError', true)
  expect(await entregar(undefined, 1)).toHaveProperty('isError', true)

  const relato = { subagentType: 'general-purpose', provider: { plugin: 'engine', tier: 'core' }, status: 'completed', text: 'ok' }
  expect(await $.agent.report({ ...relato, agentId: 'outro' } as never)).toHaveProperty('text', 'ok')
  expect(await $.agent.report({ ...relato, agentId: 'a1' } as never)).toHaveProperty('consumed')
  await relogio.settle()
  await relogio.advance(1)
  expect(eventos.map(e => e.tipo)).toEqual(['resultado', 'entregar', 'entregar', 'fim'])
  expect(enviados).toEqual(['[Fluxo teste concluído]'])
})

test('só o usuário roda um fluxo, e parar cancela o subagente', async ($, on) => {
  motor(on, c =>
    c.pedido.op === 'iniciar'
      ? { ...passo('rodando'), execucao: '/dados/1' }
      : passo('parado', { acoes: [{ tipo: 'cancelar', agente: 'a1' }] }),
  )
  const cancelados: unknown[] = []
  on('tool.call', { tool: 'TaskStop' }, (_, e) => {
    cancelados.push(e.task_id)

    return { result: 'ok' } as never
  })
  const negado = await $.command.run({
    command: 'fluxo',
    args: 'rodar teste',
    origin: { kind: 'plugin', plugin: 'x' } as never,
    presentation: TELA,
  })
  expect(JSON.stringify(negado)).toContain('Só o usuário')
  await comando($, 'fluxo', 'rodar teste')
  expect(JSON.stringify(await comando($, 'fluxo', 'parar'))).toContain('Fluxo parado')
  expect(cancelados).toEqual(['a1'])
  expect(JSON.stringify(await comando($, 'fluxo', 'parar'))).toContain('Nenhum fluxo')
})

test('/refinar manda o pedido com o foco, e só o usuário pode', async ($, on) => {
  const { enviados, relogio } = motor(on, () => aprova)
  const negado = await $.command.run({
    command: 'refinar',
    args: '',
    origin: { kind: 'plugin', plugin: 'x' } as never,
    presentation: TELA,
  })
  expect(JSON.stringify(negado)).toContain('Só o usuário')
  await comando($, 'refinar', 'os testes')
  await relogio.settle()
  await relogio.advance(1)
  expect(enviados).toHaveLength(1)
  expect(enviados[0]).toContain('Foco: os testes')
})
