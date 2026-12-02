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

export type Limites = { rodadas: number; minutos: number; tokens: number }

export type Autonomo = {
  /** `esperando`: a mensagem foi enviada e o turno dela ainda não começou. */
  fase: 'parado' | 'esperando' | 'trabalhando' | 'conferindo'
  inicio: number
  rodadas: number
  tokens: number
  limites: Limites
  /** Por que parou. */
  motivo: string
}

declare module 'claude-code' {
  interface PluginState {
    prime: {
      meta: Shaped<Meta | null>
      portoes: Shaped<Portao[]>
      autonomo: Shaped<Autonomo | null>
    }
  }
}
