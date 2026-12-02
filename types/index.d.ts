export type Prova = { requisito: string; prova: string }

export type Meta = {
  objetivo: string
  status: 'ativa' | 'pausada' | 'concluida'
  provas: Prova[]
}

export type Portao = {
  comando: string
  /** null enquanto não rodou. */
  passou: boolean | null
  falhas: number
  saida: string
  /** Resumo do workspace na última rodada; igual, o portão não roda de novo. */
  marca: string | null
}

/** `turnos` conta respostas do modelo, como no Prime Agent; `rodadas`, mensagens de continuação. */
export type Limites = { rodadas: number; turnos: number; minutos: number; tokens: number }

export type Autonomo = {
  /** `esperando`: a mensagem foi enviada e o turno dela ainda não começou. */
  fase: 'parado' | 'esperando' | 'trabalhando' | 'conferindo'
  inicio: number
  rodadas: number
  turnos: number
  tokens: number
  limites: Limites
  /** Por que parou. */
  motivo: string
}

/** Um comando de bash() que terminou sem o modelo ver o resultado. */
export type Aviso = { comando: string; codigo: number; segundos: number; saida: string; arquivo: string }

/** Como um fluxo está, na forma em que o programa em Rust responde. */
export type Visao = {
  fluxo: string
  situacao: 'rodando' | 'pausado' | 'concluido' | 'falhou' | 'parado'
  motivo: string
  etapas: {
    id: string
    andamento: 'espera' | 'fila' | 'rodando' | 'feito' | 'falhou' | 'parado'
    vezes: number
    prontos: number
    itens: number
  }[]
}

export type Fluxo = {
  /** A pasta da execução. */
  execucao: string
  /** Os subagentes desta execução. */
  agentes: string[]
  visao: Visao
}

declare module 'claude-code' {
  interface PluginState {
    prime: {
      meta: Shaped<Meta | null>
      portoes: Shaped<Portao[]>
      autonomo: Shaped<Autonomo | null>
      fluxo: Shaped<Fluxo | null>
    }
  }
}
