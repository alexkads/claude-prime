export type Evidence = { requirement: string; proof: string }

export type Objective = {
  text: string
  status: 'active' | 'paused' | 'completed'
  evidence: Evidence[]
}

export type Gate = {
  command: string
  /** null until it has run. */
  passed: boolean | null
  failures: number
  output: string
  /** Digest of the workspace in the last run; if it is the same, the gate does not run again. */
  fingerprint: string | null
}

/** `turns` counts model responses, as in Prime Agent; `rounds`, continuation messages. */
export type Limits = { rounds: number; turns: number; minutes: number; tokens: number }

export type Autonomous = {
  /** `waiting`: the message was sent and its turn has not begun yet. */
  phase: 'stopped' | 'waiting' | 'working' | 'checking'
  startedAt: number
  rounds: number
  turns: number
  tokens: number
  limits: Limits
  /** Why it stopped. */
  reason: string
}

/** A bash() command that ended without the model seeing the result. */
export type Notice = { command: string; code: number; seconds: number; output: string; file: string }

/** How a flow is doing, in the shape the Rust program answers. */
export type View = {
  flow: string
  status: 'running' | 'paused' | 'completed' | 'failed' | 'stopped'
  reason: string
  steps: {
    id: string
    progress: 'waiting' | 'queued' | 'running' | 'done' | 'failed' | 'stopped'
    times: number
    done: number
    items: number
  }[]
}

export type Flow = {
  /** The folder of the run. */
  run: string
  /** The subagents of this run. */
  agents: string[]
  view: View
}

declare module 'claude-code' {
  interface PluginState {
    prime: {
      objective: Shaped<Objective | null>
      gates: Shaped<Gate[]>
      autonomous: Shaped<Autonomous | null>
      flow: Shaped<Flow | null>
    }
  }
}
