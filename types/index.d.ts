export type Evidence = { requirement: string; proof: string }

export type Objective = {
  text: string
  status: 'active' | 'paused' | 'completed'
  evidence: Evidence[]
}

export type Gate = {
  command: string
  /** How long it may run; the default when absent. */
  minutes?: number
  /** null until it has run. */
  passed: boolean | null
  failures: number
  output: string
  /** Digest of the workspace in the last run; if it is the same, a gate that passed does not run again. */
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

/** The new tokens of the session, its subagents and flows included. */
export type Budget = {
  /** null when the person wants no limit. */
  limit: number | null
  used: number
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

/** A row of the mod in the conversation, as things were when it was placed. */
export type Card = { id: string; body: CardBody }

export type CardBody =
  | {
      kind: 'gates'
      round: number
      rounds: number
      gates: { command: string; result: 'passed' | 'failed' | 'not run'; detail: string }[]
      /** What happened because of the result. */
      outcome: string
    }
  | { kind: 'waiting'; what: string; detail: string }
  | { kind: 'closed'; objective: string; evidence: Evidence[]; detail: string }
  /** What Prime did in one answer. */
  | { kind: 'turn'; text: string }

/** Something Prime is doing or did in this session, for the person to see. */
export type Activity = {
  id: string
  /** When it began. */
  at: number
  kind: 'python' | 'command' | 'gate' | 'objective' | 'autonomous' | 'flow'
  what: string
  /** How it ended. */
  detail: string
  result: 'running' | 'done' | 'failed' | 'stopped'
}

/** A flow of the project that did not run, and what the user sees to decide. */
export type Approval = {
  /** The flow and its parameters, to run once approved. */
  request: string
  flow: string
  folder: string
  /** The copy with exactly the files shown. */
  shown: string
  steps: { id: string; work: string; python: boolean; next: string }[]
  files: { name: string; change: 'new' | 'changed' | 'removed' | 'same'; diff: string }[]
  /** Files the card cannot show: with any, there is no button to approve. */
  hidden: string[]
  /** What came of the buttons; empty while they wait. */
  answer: string
  /** The user pressed the button that approves. */
  approved: boolean
}

declare module 'claude-code' {
  interface PluginState {
    prime: {
      objective: Shaped<Objective | null>
      gates: Shaped<Gate[]>
      autonomous: Shaped<Autonomous | null>
      /** null until the person is asked. */
      budget: Shaped<Budget | null>
      flow: Shaped<Flow | null>
      /** The command of the gate that is running now. */
      running: Shaped<string | null>
      cards: Shaped<Card[]>
      approval: Shaped<Approval | null>
      /** What Prime did, oldest first. */
      log: Shaped<Activity[]>
      /** The bash() commands of the Python that are still running. */
      background: Shaped<string[]>
    }
  }
}
