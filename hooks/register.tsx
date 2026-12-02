import { atom, read, update } from 'claude-code'
import type { EngineInterface, PromptOrigin, Register, Timer } from 'claude-code'

import type { Aviso, Portao, Prova, Visao } from '../types'
import {
  andamento,
  ativo,
  etapas,
  INSTRUCOES,
  lerPedido,
  limiteEsgotado,
  NOVAS_TENTATIVAS,
  resumo,
  sinal,
  textoAvisos,
  textoContinuar,
  textoEncerrar,
  textoInicial,
  textoRefinar,
  tituloFluxo,
} from './regras'

const PAINEL = 'prime'
const LIMITE_PORTAO = 300
const LIMITE_CELULA = 120
const MAXIMO_CELULA = 540

const meta = atom({ plugin: 'prime', key: 'meta' } as const, null, { shape: 'meta-1' })
const portoes = atom({ plugin: 'prime', key: 'portoes' } as const, [], { shape: 'portoes-1' })
const autonomo = atom({ plugin: 'prime', key: 'autonomo' } as const, null, { shape: 'autonomo-2' })

const fluxo = atom({ plugin: 'prime', key: 'fluxo' } as const, null, { shape: 'fluxo-1' })

type Resposta = {
  saida: string
  erro?: string | null
  arquivo?: string | null
  novo?: boolean
  /** Quantos bash() ainda vão gerar aviso. */
  pendentes?: number
}

type ResultadoPortao =
  | { repetido: true; marca: string }
  | { repetido: false; passou: boolean; codigo: number | null; saida: string; marca: string | null }

/** Muda a cada mensagem do usuário: uma conferência começada antes dela é descartada. */
let mensagens = 0

/** Respostas do modelo no turno da conversa principal. */
let respostas = { turno: '', total: 0 }

let emTurno = false
let temPendentes = false
let vigiando = false

async function python<T>($: EngineInterface, argumentos: string[], pedido: unknown, segundos: number): Promise<T> {
  const script = `${$.plugin.root}/scripts/${argumentos[0]}`
  const r = await $.process.run(['python3', script, ...argumentos.slice(1)], {
    stdin: JSON.stringify(pedido),
    env: await $.process.hookEnv(),
    timeoutMs: Math.min(segundos * 1000, 600_000),
  })

  if (r.exitCode !== 0) {
    throw new Error(`${argumentos[0]} saiu com ${r.exitCode}: ${r.stderr.slice(-1500)}`)
  }

  return JSON.parse(r.stdout) as T
}

async function encerrarRepl($: EngineInterface, sessao: string): Promise<void> {
  await python($, ['repl.py', 'encerrar'], { sessao }, 20)
}

/** Com a conversa parada, espera um bash() do REPL terminar e avisa o modelo. */
async function vigiarProcessos($: EngineInterface): Promise<void> {
  if (vigiando || emTurno || !temPendentes) {
    return
  }

  vigiando = true
  const sessao = await $.session.id()

  try {
    let estado = 'rodando'

    while (estado === 'rodando' && !emTurno) {
      estado = (await python<{ estado: string }>($, ['repl.py', 'aguardar'], { sessao, limite: 540 }, 600)).estado
    }

    temPendentes = estado !== 'nada'
  } finally {
    vigiando = false
  }

  // No meio de um turno o modelo ainda pode ver o resultado sozinho: o fim do turno chama de novo.
  if (emTurno || !temPendentes) {
    return
  }

  const { avisos } = await python<{ avisos: Aviso[] }>($, ['repl.py', 'colher'], { sessao }, 20)

  if (avisos.length > 0) {
    await $.prompt.submit({ text: textoAvisos(avisos) })
  }
}

/** Roda os portões em ordem e para no primeiro que falha, que é devolvido. */
async function conferirPortoes($: EngineInterface): Promise<Portao | undefined> {
  const pasta = await $.session.cwd()

  for (const { comando, marca: anterior } of await read($, portoes)) {
    const r = await python<ResultadoPortao>(
      $,
      ['portao.py'],
      { comando, pasta, limite: LIMITE_PORTAO, anterior },
      LIMITE_PORTAO + 180,
    )
    let visto: Portao | undefined
    await update($, portoes, lista =>
      lista.map(p => {
        if (p.comando !== comando) {
          return p
        }

        const passou = r.repetido ? p.passou === true : r.passou
        visto = {
          comando,
          passou,
          falhas: passou ? 0 : p.falhas + 1,
          saida: r.repetido ? p.saida : r.saida,
          marca: r.marca,
        }

        return visto
      }),
    )

    if (visto && !visto.passou) {
      return visto
    }
  }

  return undefined
}

async function parar($: EngineInterface, motivo: string): Promise<boolean> {
  let estava = false
  await update($, autonomo, a => {
    estava = a !== null && a.fase !== 'parado'

    return a && estava ? { ...a, fase: 'parado' as const, motivo } : a
  })

  if (estava) {
    $.ui.status(undefined)
    $.ui.toast(`Autônomo parado: ${motivo}`)
  }

  return estava
}

/** Envia a mensagem e só volta a contar turnos quando o turno dela começa. */
async function enviar($: EngineInterface, text: string): Promise<void> {
  const r = await $.prompt.submit({ text })

  if (r.drop !== undefined) {
    await parar($, `a mensagem não entrou: ${r.drop}`)

    return
  }

  await update($, autonomo, a => (a?.fase === 'esperando' ? { ...a, fase: 'trabalhando' as const } : a))
}

async function depoisDoTurno($: EngineInterface, turnos: number, tokens: number): Promise<void> {
  const vez = mensagens
  let ligado = false
  await update($, autonomo, a => {
    ligado = a?.fase === 'trabalhando'

    return a && ligado ? { ...a, fase: 'conferindo' as const, turnos: a.turnos + turnos, tokens: a.tokens + tokens } : a
  })

  if (!ligado) {
    return
  }

  if ((await read($, meta))?.status === 'concluida') {
    await parar($, 'meta concluída')

    return
  }

  const lista = await read($, portoes)
  $.ui.status('prime: conferindo os portões')
  const falho = await conferirPortoes($)
  const a = await read($, autonomo)

  if (a?.fase !== 'conferindo') {
    return
  }

  if (vez !== mensagens) {
    // O usuário escreveu no meio da conferência: o fim do turno dele confere de novo.
    await update($, autonomo, x => (x?.fase === 'conferindo' ? { ...x, fase: 'trabalhando' as const } : x))

    return
  }

  const metaAtual = await read($, meta)

  if (lista.length > 0 && !falho && metaAtual?.status !== 'ativa') {
    await parar($, 'todos os portões passaram')

    return
  }

  const esgotado =
    falho && falho.falhas > NOVAS_TENTATIVAS
      ? `o portão "${falho.comando}" falhou ${falho.falhas} vezes`
      : limiteEsgotado(a, await $.clock.now())

  if (esgotado) {
    await parar($, esgotado)
    await enviar($, textoEncerrar(esgotado))

    return
  }

  const proximo = { ...a, fase: 'esperando' as const, rodadas: a.rodadas + 1 }
  await update($, autonomo, x => (x?.fase === 'conferindo' ? proximo : x))

  if ((await read($, autonomo))?.fase !== 'esperando') {
    return
  }

  $.ui.status(`prime: rodada ${proximo.rodadas} de ${proximo.limites.rodadas}`)
  await enviar($, textoContinuar(metaAtual, falho, proximo))
}

type Acao =
  | { tipo: 'agente'; chave: string; descricao: string; modelo: string | null; prompt: string }
  | { tipo: 'python'; chave: string; limite: number }
  | { tipo: 'cancelar'; agente: string }

type Passo = {
  erro?: undefined
  acoes: Acao[]
  /** Por que o evento não foi aceito. */
  recusa: string | null
  /** Milissegundos até o próximo limite de tempo. */
  prazo: number | null
  aviso: string | null
  visao: Visao
}

/** Um evento do fluxo por vez: cada um lê e grava o mesmo arquivo de estado. */
let fila: Promise<unknown> = Promise.resolve()
let prazo: Timer | undefined

function naFila<T>(fazer: () => Promise<T>): Promise<T> {
  const vez = fila.then(fazer)
  fila = vez.catch(() => undefined)

  return vez
}

async function programa<T>($: EngineInterface, pedido: Record<string, unknown>): Promise<T> {
  const r = await python<T & { erro?: string }>($, ['fluxo.py'], pedido, 600)

  if (r.erro !== undefined) {
    throw new Error(r.erro)
  }

  return r
}

/** Conta ao programa o que aconteceu e faz o que ele mandar. */
function avisarFluxo($: EngineInterface, execucao: string, evento: Record<string, unknown>): Promise<Passo> {
  return naFila(() => passo($, execucao, evento))
}

async function passo($: EngineInterface, execucao: string, evento: Record<string, unknown>): Promise<Passo> {
  const r = await programa<Passo>($, { op: 'evento', execucao, evento })
  await fazer($, execucao, r)

  return r
}

async function fazer($: EngineInterface, execucao: string, r: Passo): Promise<void> {
  await update($, fluxo, f => (f?.execucao === execucao ? { ...f, visao: r.visao } : f))

  if ((await read($, fluxo))?.execucao !== execucao) {
    return
  }

  prazo?.cancel()
  prazo = r.prazo === null ? undefined : $.clock.after(r.prazo, () => semEspera($, avisarFluxo($, execucao, { tipo: 'tempo' })))
  $.ui.status(r.visao.situacao === 'rodando' ? `fluxo ${r.visao.fluxo}` : undefined)

  for (const acao of r.acoes) {
    if (acao.tipo === 'cancelar') {
      await $.tool.call({ tool: 'TaskStop', task_id: acao.agente }).catch(() => undefined)
    } else if (acao.tipo === 'python') {
      semEspera($, etapaPython($, execucao, acao))
    } else {
      await iniciarAgente($, execucao, acao)
    }
  }

  const { aviso } = r

  if (aviso) {
    // Num timer, para não segurar a fila nem o comando que chamou.
    $.clock.after(0, () => semEspera($, $.prompt.submit({ text: aviso })))
  }
}

async function iniciarAgente($: EngineInterface, execucao: string, acao: Acao & { tipo: 'agente' }): Promise<void> {
  const { chave } = acao
  let agente: string | undefined
  let erro = 'o Claude Code não iniciou o subagente'

  try {
    const r = await $.agent.spawn({
      prompt: acao.prompt,
      description: acao.descricao,
      ...(acao.modelo === null ? {} : { model: acao.modelo }),
    })
    agente = r.agentId
    erro = r.deny ?? erro
  } catch (falha) {
    erro = mensagemDe(falha)
  }

  if (agente === undefined) {
    await passo($, execucao, { tipo: 'resultado', chave, erro })

    return
  }

  const novo = agente
  await update($, fluxo, f => (f?.execucao === execucao ? { ...f, agentes: [...f.agentes, novo] } : f))
  await passo($, execucao, { tipo: 'iniciado', chave, agente })
}

async function etapaPython($: EngineInterface, execucao: string, acao: Acao & { tipo: 'python' }): Promise<void> {
  const { chave } = acao
  const r = await python<Record<string, unknown>>($, ['etapa.py'], acao, acao.limite + 30).catch(erro => ({
    erro: mensagemDe(erro),
  }))
  await avisarFluxo($, execucao, { tipo: 'resultado', chave, ...r })
}

function semEspera($: EngineInterface, trabalho: Promise<unknown>): void {
  void trabalho.catch(erro => $.ui.toast(`fluxo: ${mensagemDe(erro)}`))
}

async function pararFluxo($: EngineInterface, motivo: string): Promise<boolean> {
  const f = await read($, fluxo)

  if (!ativo(f)) {
    return false
  }

  return (await avisarFluxo($, f.execucao, { tipo: 'parar', motivo })).recusa === null
}

async function rodarFluxo($: EngineInterface, texto: string): Promise<string> {
  const atual = await read($, fluxo)

  if (ativo(atual)) {
    return `${tituloFluxo(atual.visao)}. Use /fluxo parar antes.`
  }

  const r = await programa<Passo & { execucao: string }>($, { op: 'iniciar', texto, pasta: await $.session.cwd() })
  await update($, fluxo, () => ({ execucao: r.execucao, agentes: [], visao: r.visao }))
  void $.ui.open({ id: PAINEL, title: 'Prime' })
  await fazer($, r.execucao, r)

  return `Fluxo ${r.visao.fluxo} começou. O resultado chega aqui. Para parar: /fluxo parar.`
}

async function verFluxos($: EngineInterface): Promise<string> {
  const { fluxos, problemas } = await programa<{
    fluxos: { nome: string; descricao: string; origem: string }[]
    problemas: string[]
  }>($, { op: 'listar', pasta: await $.session.cwd() })
  const f = await read($, fluxo)

  return [
    f && `${tituloFluxo(f.visao)}\n${etapas(f.visao).join('\n')}\n`,
    fluxos.length > 0 ? 'Fluxos:' : 'Nenhum fluxo. Crie em .claude/fluxos/<nome>/machine.toml.',
    ...fluxos.map(x => `- ${x.nome} (${x.origem}): ${x.descricao}`),
    ...problemas.map(p => `! ${p}`),
  ]
    .filter(Boolean)
    .join('\n')
}

/** Portões, fluxos e modo autônomo rodam sem perguntar: só o usuário os liga. */
function doUsuario(origem: PromptOrigin): boolean {
  return origem.kind === 'composer' || origem.kind === 'bridge' || origem.kind === 'sdk'
}

const SO_USUARIO = { text: 'Só o usuário pode rodar este comando.' }

function mensagemDe(erro: unknown): string {
  return erro instanceof Error ? erro.message : String(erro)
}

async function verTudo($: EngineInterface): Promise<string> {
  return resumo(await read($, meta), await read($, portoes), await read($, autonomo))
}

export const register: Register = on => {
  on('session.start', async ($, e, next) => {
    await $.tool.register({
      name: 'python',
      description:
        'Executa código num REPL Python persistente: variáveis, imports e funções ficam entre as chamadas. Mostra o que foi impresso e o valor da última expressão. Saída grande volta cortada, com o caminho do arquivo completo. bash("comando") inicia um processo em segundo plano, com .codigo, .saida, .esperar(s) e .parar(); se terminar sem você ver, um aviso chega no fim do turno.',
      inputSchema: {
        type: 'object',
        properties: {
          codigo: { type: 'string', description: 'Código Python' },
          limite: {
            type: 'number',
            minimum: 1,
            maximum: MAXIMO_CELULA,
            description: `Segundos até a célula ser interrompida (padrão ${LIMITE_CELULA})`,
          },
        },
        required: ['codigo'],
      },
      isDeferred: false,
    })
    await $.tool.register({
      name: 'meta',
      description:
        'Mostra (ver) ou fecha (concluir) a meta criada pelo usuário. Para concluir, mande em provas cada requisito com a evidência executada agora; os portões rodam antes, e se um falhar a meta continua aberta.',
      inputSchema: {
        type: 'object',
        properties: {
          acao: { type: 'string', enum: ['ver', 'concluir'] },
          provas: {
            type: 'array',
            items: {
              type: 'object',
              properties: { requisito: { type: 'string' }, prova: { type: 'string' } },
              required: ['requisito', 'prova'],
            },
          },
        },
        required: ['acao'],
      },
      isDeferred: false,
    })
    await $.tool.register({
      name: 'entregar',
      description: 'Entrega as saídas de uma etapa de /fluxo. Só o subagente da etapa usa.',
      inputSchema: {
        type: 'object',
        properties: { valores: { type: 'object', description: 'Uma chave por saída da etapa' } },
        required: ['valores'],
      },
      isDeferred: false,
    })
    await $.command.register({
      name: 'fluxo',
      description: 'Roda subagentes em etapas, com saídas conferidas',
      argumentHint: '[rodar <nome> [parâmetros] | conferir <nome> | parar | retomar]',
      immediate: true,
    })
    await $.command.register({
      name: 'meta',
      description: 'Define a meta da sessão, que só fecha com prova',
      argumentHint: '[objetivo | pausar | retomar | limpar]',
      immediate: true,
    })
    await $.command.register({
      name: 'portao',
      description: 'Acrescenta um comando que diz se o trabalho terminou',
      argumentHint: '[comando | limpar]',
      immediate: true,
    })
    await $.command.register({
      name: 'autonomo',
      description: 'Trabalha sem perguntar até a meta, os portões ou um limite',
      argumentHint: '[--rodadas N] [--turnos N] [--minutos N] [--tokens N] [tarefa] | parar',
      immediate: true,
    })
    await $.command.register({
      name: 'refinar',
      description: 'Guarda o que a conversa ensinou, em mudanças pequenas e com evidência',
      argumentHint: '[foco]',
      immediate: true,
    })
    await $.command.register({
      name: 'prime',
      description: 'Abre o painel da meta, dos portões e do modo autônomo',
      argumentHint: '[reiniciar]',
      immediate: true,
    })

    // Os subagentes e as etapas de antes não existem mais nesta sessão.
    semEspera($, pararFluxo($, 'a sessão recomeçou'))

    return next(e)
  })

  on('prompt.compose', async ($, e, next) => {
    const { sections } = await next(e)

    return { sections: [...sections, { id: 'prime:modo', text: INSTRUCOES, scope: 'session' }] }
  })

  // Em tool.run, e não em tool.call: assim a permissão normal vale para o código.
  on('tool.run', { tool: 'mcp__prime__python' }, async ($, e) => {
    const { codigo, limite } = e as unknown as { codigo: string; limite?: number }
    const segundos = Math.min(Math.max(limite ?? LIMITE_CELULA, 1), MAXIMO_CELULA)

    try {
      const r = await python<Resposta>(
        $,
        ['repl.py', 'executar'],
        {
          codigo,
          limite: segundos,
          agente: e.agentId ?? '',
          sessao: await $.session.id(),
          pasta: await $.session.cwd(),
          pai: Number((await $.process.hookEnv()).CLAUDE_PID),
        },
        600,
      )

      if (e.agentId === undefined) {
        temPendentes = (r.pendentes ?? 0) > 0
      }

      const texto = [
        r.novo && '[REPL novo: nenhuma variável de antes]',
        r.saida.trimEnd(),
        r.arquivo && `[saída completa: ${r.arquivo}]`,
        r.erro,
      ]
        .filter(Boolean)
        .join('\n')

      return r.erro ? { deny: texto } : { result: texto || '(sem saída)' }
    } catch (erro) {
      return { deny: mensagemDe(erro) }
    }
  })

  on('tool.run', { tool: 'mcp__prime__meta' }, async ($, e) => {
    const { acao, provas = [] } = e as unknown as { acao: string; provas?: Prova[] }

    if (acao !== 'concluir') {
      return { result: await verTudo($) }
    }

    if ((await read($, meta))?.status !== 'ativa') {
      return { deny: 'Não há meta ativa para concluir.' }
    }

    if (provas.length === 0 || provas.some(p => !p.requisito?.trim() || !p.prova?.trim())) {
      return { deny: 'Mande em provas cada requisito da meta com a evidência executada agora.' }
    }

    try {
      const falho = await conferirPortoes($)

      if (falho) {
        return { deny: `A meta continua aberta: o portão \`${falho.comando}\` falhou.\n${falho.saida}` }
      }
    } catch (erro) {
      return { deny: `A meta continua aberta: o portão não rodou. ${mensagemDe(erro)}` }
    }

    await update($, meta, m => (m?.status === 'ativa' ? { ...m, status: 'concluida' as const, provas } : m))

    return { result: 'Meta concluída.' }
  })

  on('tool.check', { tool: 'mcp__prime__entregar' }, () => ({ decision: 'allow' }))

  on('tool.run', { tool: 'mcp__prime__entregar' }, async ($, e) => {
    const { valores } = e as unknown as { valores: unknown }
    const f = await read($, fluxo)

    if (!f || e.agentId === undefined || !f.agentes.includes(e.agentId)) {
      return { deny: 'Esta ferramenta é só do subagente de um fluxo em andamento.' }
    }

    try {
      const { recusa } = await avisarFluxo($, f.execucao, { tipo: 'entregar', agente: e.agentId, valores })

      return recusa === null ? { result: 'Entregue. Termine com uma frase.' } : { deny: recusa }
    } catch (erro) {
      return { deny: mensagemDe(erro) }
    }
  })

  on('agent.report', async ($, e, next) => {
    const f = await read($, fluxo)

    if (!f?.agentes.includes(e.agentId)) {
      return next(e)
    }

    const erro =
      e.status === 'completed' ? '' : `o subagente ${e.status === 'failed' ? 'falhou' : 'foi parado'}. ${e.text.slice(-500)}`
    semEspera($, avisarFluxo($, f.execucao, { tipo: 'fim', agente: e.agentId, erro }))

    return { consumed: 'etapa de um fluxo: o resultado vai para a etapa seguinte' }
  })

  on('command.run', { command: 'fluxo' }, async ($, e) => {
    const [acao = '', ...resto] = e.args.trim().split(/\s+/)
    const texto = e.args.trim().slice(acao.length).trim()

    try {
      if (!acao) {
        return { text: await verFluxos($) }
      }

      if (acao === 'conferir' && resto.length === 1) {
        const pasta = await $.session.cwd()

        return { text: (await programa<{ texto: string }>($, { op: 'conferir', nome: texto, pasta })).texto }
      }

      if (!doUsuario(e.origin)) {
        return SO_USUARIO
      }

      if (acao === 'rodar' && texto) {
        return { text: await naFila(() => rodarFluxo($, texto)) }
      }

      if (acao === 'parar') {
        return { text: (await pararFluxo($, 'você mandou parar')) ? 'Fluxo parado.' : 'Nenhum fluxo em andamento.' }
      }

      if (acao === 'retomar') {
        const f = await read($, fluxo)
        const recusa = f ? (await avisarFluxo($, f.execucao, { tipo: 'retomar' })).recusa : 'Nenhum fluxo pausado.'

        return { text: recusa ?? 'Fluxo retomado.' }
      }
    } catch (erro) {
      return { text: mensagemDe(erro) }
    }

    return { text: 'Use /fluxo, /fluxo rodar <nome> [parâmetros], /fluxo conferir <nome>, /fluxo parar ou /fluxo retomar.' }
  })

  on('command.run', { command: 'meta' }, async ($, e) => {
    const texto = e.args.trim()

    if (!texto) {
      return { text: await verTudo($) }
    }

    if (!doUsuario(e.origin)) {
      return SO_USUARIO
    }

    if (texto === 'limpar') {
      await update($, meta, () => null)

      return { text: 'Meta apagada.' }
    }

    if (texto === 'pausar' || texto === 'retomar') {
      const [de, para] = texto === 'pausar' ? (['ativa', 'pausada'] as const) : (['pausada', 'ativa'] as const)
      let mudou = false
      await update($, meta, m => {
        mudou = m?.status === de

        return m && mudou ? { ...m, status: para } : m
      })

      return { text: mudou ? `Meta ${para}.` : `Não há meta ${de}.` }
    }

    if (texto.length > 4000) {
      return { text: 'A meta passa de 4000 caracteres. Encurte e mande de novo.' }
    }

    await update($, meta, () => ({ objetivo: texto, status: 'ativa' as const, provas: [] }))

    return { text: `Meta definida: ${texto}\nPara trabalhar nela sem perguntas, rode /autonomo.` }
  })

  on('command.run', { command: 'portao' }, async ($, e) => {
    const comando = e.args.trim()

    if (!comando) {
      return { text: await verTudo($) }
    }

    if (!doUsuario(e.origin)) {
      return SO_USUARIO
    }

    if (comando === 'limpar') {
      await update($, portoes, () => [])

      return { text: 'Portões apagados.' }
    }

    await update($, portoes, lista => [
      ...lista.filter(p => p.comando !== comando),
      { comando, passou: null, falhas: 0, saida: '', marca: null },
    ])

    return { text: await verTudo($) }
  })

  on('command.run', { command: 'autonomo' }, async ($, e) => {
    if (!doUsuario(e.origin)) {
      return SO_USUARIO
    }

    if (e.args.trim() === 'parar') {
      return { text: (await parar($, 'você mandou parar')) ? 'Autônomo parado.' : 'O autônomo não estava ligado.' }
    }

    const pedido = lerPedido(e.args)

    if ('erro' in pedido) {
      return { text: pedido.erro }
    }

    const atual = await read($, autonomo)

    if (atual && atual.fase !== 'parado') {
      return { text: `Já está ligado: ${andamento(atual)}. Use /autonomo parar antes.` }
    }

    const metaAtual = await read($, meta)

    if (!pedido.tarefa && metaAtual?.status !== 'ativa') {
      return { text: 'Diga a tarefa (/autonomo corrija o teste X) ou defina antes uma /meta.' }
    }

    const inicio = await $.clock.now()
    await update($, portoes, lista => lista.map(p => ({ ...p, falhas: 0, marca: null })))
    await update($, autonomo, () => ({
      fase: 'esperando' as const,
      inicio,
      rodadas: 0,
      turnos: 0,
      tokens: 0,
      limites: pedido.limites,
      motivo: '',
    }))
    void $.ui.open({ id: PAINEL, title: 'Prime' })
    const texto = textoInicial(pedido.tarefa, metaAtual, await read($, portoes))
    // Num timer: dentro de command.run o motor recusa prompt.submit, que esperaria este comando acabar.
    $.clock.after(0, () => void enviar($, texto).catch(erro => parar($, mensagemDe(erro))))
    const { rodadas, turnos, minutos, tokens } = pedido.limites

    return { text: `Autônomo ligado. Limites: ${rodadas} rodadas, ${turnos} turnos, ${minutos} minutos, ${tokens} tokens. Para parar: /autonomo parar.` }
  })

  on('command.run', { command: 'refinar' }, ($, e) => {
    if (!doUsuario(e.origin)) {
      return SO_USUARIO
    }

    const text = textoRefinar(e.args.trim())
    $.clock.after(0, () => void $.prompt.submit({ text }).catch(erro => $.ui.toast(`refinar: ${mensagemDe(erro)}`)))

    return { text: 'Refinando o que esta conversa ensinou.' }
  })

  on('command.run', { command: 'prime' }, async ($, e) => {
    if (e.args.trim() === 'reiniciar') {
      await encerrarRepl($, await $.session.id())

      return { text: 'REPL Python encerrado. A próxima chamada abre outro, sem variáveis.' }
    }

    await $.ui.open({ id: PAINEL, title: 'Prime' })

    return { text: await verTudo($) }
  })

  on('prompt.submit', ($, e, next) => {
    if (e.origin?.kind !== 'plugin') {
      mensagens += 1
    }

    return next(e)
  })

  on('turn.start', ($, e, next) => {
    if (e.agentId === undefined) {
      emTurno = true
    }

    return next(e)
  })

  on('turn.step', async function* ($, e, next) {
    const resposta = yield* next(e)

    if (e.agentId === undefined && resposta.stopReason !== null) {
      respostas = { turno: e.turnId, total: respostas.turno === e.turnId ? respostas.total + 1 : 1 }
    }

    return resposta
  })

  on('turn.complete', async ($, e, next) => {
    const fim = await next(e)

    if (e.agentId !== undefined) {
      return fim
    }

    emTurno = false
    void vigiarProcessos($).catch(erro => $.ui.toast(`prime: não deu para vigiar o bash(): ${mensagemDe(erro)}`))

    if (e.reason === 'answer') {
      const turnos = respostas.turno === e.turnId ? respostas.total : 0
      // Como no Prime Agent: só a leitura do cache fica de fora, por ser contexto repetido.
      const tokens =
        (e.usage?.input_tokens ?? 0) + (e.usage?.output_tokens ?? 0) + (e.usage?.cache_creation_input_tokens ?? 0)
      // Sem await: os portões podem levar minutos e não devem segurar o fim do turno.
      void depoisDoTurno($, turnos, tokens).catch(erro => parar($, mensagemDe(erro)))
    } else {
      await parar($, e.reason === 'aborted' ? 'turno interrompido' : 'o turno terminou com erro')
    }

    return fim
  })

  on('session.stop', async ($, e, next) => {
    await parar($, 'você apertou Stop')
    semEspera($, pararFluxo($, 'você apertou Stop'))

    return next(e)
  })

  on('session.end', async ($, e, next) => {
    await Promise.allSettled([
      encerrarRepl($, e.sessionId),
      parar($, 'a sessão terminou'),
      pararFluxo($, 'a sessão terminou'),
    ])

    return next(e)
  })

  on('ui.render', { component: 'Pane', requestId: PAINEL }, async ($, e) => {
    const { Box, Button, Text } = $.ui.resolve(e)
    const m = await read($, meta)
    const lista = await read($, portoes)
    const a = await read($, autonomo)
    const ligado = a !== null && a.fase !== 'parado'
    const f = await read($, fluxo)

    return (
      <Box flexDirection="column">
        <Text bold>{m ? `Meta ${m.status}` : 'Meta'}</Text>
        <Text dimColor={!m}>{m ? m.objetivo : 'Nenhuma. Defina com /meta.'}</Text>
        {(m?.provas ?? []).map(p => (
          <Text>{`✓ ${p.requisito}: ${p.prova}`}</Text>
        ))}
        <Text> </Text>
        <Text bold>Portões</Text>
        {lista.length === 0 && <Text dimColor>Nenhum. Acrescente com /portao.</Text>}
        {lista.map(p => (
          <Text>{`${sinal(p)} ${p.comando}${p.falhas > 0 ? ` (${p.falhas} falhas)` : ''}`}</Text>
        ))}
        <Text> </Text>
        <Text bold>Autônomo</Text>
        <Text dimColor={!ligado}>{andamento(a)}</Text>
        {ligado && (
          <Button key="parar" label="Parar" onPress={async () => void (await parar($, 'você mandou parar'))} />
        )}
        <Text> </Text>
        <Text bold>Fluxo</Text>
        <Text dimColor={!ativo(f)}>{f ? tituloFluxo(f.visao) : 'Nenhum. Veja os que existem com /fluxo.'}</Text>
        {(f ? etapas(f.visao) : []).map(linha => (
          <Text>{linha}</Text>
        ))}
        {ativo(f) && (
          <Button
            key="parar-fluxo"
            label="Parar o fluxo"
            onPress={async () => void (await pararFluxo($, 'você mandou parar'))}
          />
        )}
      </Box>
    )
  })
}
