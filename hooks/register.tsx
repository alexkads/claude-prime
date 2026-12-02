import { atom, read, update } from 'claude-code'
import type { EngineInterface, PromptOrigin, Register, Timer } from 'claude-code'

import type { Evidence, Gate, Notice, View } from '../types'
import {
  INSTRUCTIONS,
  RETRIES,
  closingText,
  continueText,
  exhaustedLimit,
  flowTitle,
  initialText,
  isActive,
  mark,
  noticesText,
  parseRequest,
  progress,
  refineText,
  steps,
  summary,
} from './rules'

const PANE = 'prime'
const GATE_TIMEOUT = 300
const CELL_TIMEOUT = 120
const MAX_CELL_TIMEOUT = 540

const objective = atom({ plugin: 'prime', key: 'objective' } as const, null, { shape: 'objective-1' })
const gates = atom({ plugin: 'prime', key: 'gates' } as const, [], { shape: 'gates-1' })
const autonomous = atom({ plugin: 'prime', key: 'autonomous' } as const, null, { shape: 'autonomous-1' })
const flow = atom({ plugin: 'prime', key: 'flow' } as const, null, { shape: 'flow-1' })

type ReplResponse = {
  output: string
  error?: string | null
  file?: string | null
  new?: boolean
  /** How many bash() commands will still raise a notice. */
  pending?: number
}

type GateResult =
  | { skipped: true; fingerprint: string }
  | { skipped: false; passed: boolean; code: number | null; output: string; fingerprint: string | null }

/** Changes with every message from the user: a check that began before it is dropped. */
let messages = 0

/** Model responses in the turn of the main conversation. */
let responses = { turn: '', total: 0 }

let inTurn = false
let hasPending = false
let watching = false

async function python<T>($: EngineInterface, args: string[], request: unknown, seconds: number): Promise<T> {
  const script = `${$.plugin.root}/scripts/${args[0]}`
  const r = await $.process.run(['python3', script, ...args.slice(1)], {
    stdin: JSON.stringify(request),
    env: await $.process.hookEnv(),
    timeoutMs: Math.min(seconds * 1000, 600_000),
  })

  if (r.exitCode !== 0) {
    throw new Error(`${args[0]} exited with ${r.exitCode}: ${r.stderr.slice(-1500)}`)
  }

  return JSON.parse(r.stdout) as T
}

async function shutDownRepl($: EngineInterface, session: string): Promise<void> {
  await python($, ['repl.py', 'shutdown'], { session }, 20)
}

/** While the conversation is idle, waits for a bash() of the REPL to end and tells the model. */
async function watchProcesses($: EngineInterface): Promise<void> {
  if (watching || inTurn || !hasPending) {
    return
  }

  watching = true
  const session = await $.session.id()

  try {
    let state = 'running'

    while (state === 'running' && !inTurn) {
      state = (await python<{ state: string }>($, ['repl.py', 'wait'], { session, timeout: 540 }, 600)).state
    }

    hasPending = state !== 'nothing'
  } finally {
    watching = false
  }

  // In the middle of a turn the model can still see the result by itself: the end of the turn calls this again.
  if (inTurn || !hasPending) {
    return
  }

  const { notices } = await python<{ notices: Notice[] }>($, ['repl.py', 'collect'], { session }, 20)

  if (notices.length > 0) {
    await $.prompt.submit({ text: noticesText(notices) })
  }
}

/** Runs the gates in order and stops at the first that fails, which is returned. */
async function checkGates($: EngineInterface): Promise<Gate | undefined> {
  const cwd = await $.session.cwd()

  for (const { command, fingerprint: previous } of await read($, gates)) {
    const r = await python<GateResult>(
      $,
      ['gate.py'],
      { command, cwd, timeout: GATE_TIMEOUT, previous },
      GATE_TIMEOUT + 180,
    )
    let updated: Gate | undefined
    await update($, gates, list =>
      list.map(g => {
        if (g.command !== command) {
          return g
        }

        const passed = r.skipped ? g.passed === true : r.passed
        updated = {
          command,
          passed,
          failures: passed ? 0 : g.failures + 1,
          output: r.skipped ? g.output : r.output,
          fingerprint: r.fingerprint,
        }

        return updated
      }),
    )

    if (updated && !updated.passed) {
      return updated
    }
  }

  return undefined
}

async function stop($: EngineInterface, reason: string): Promise<boolean> {
  let wasOn = false
  await update($, autonomous, a => {
    wasOn = a !== null && a.phase !== 'stopped'

    return a && wasOn ? { ...a, phase: 'stopped' as const, reason } : a
  })

  if (wasOn) {
    $.ui.status(undefined)
    $.ui.toast(`Autonomous mode stopped: ${reason}`)
  }

  return wasOn
}

/** Sends the message and only counts turns again once its turn begins. */
async function send($: EngineInterface, text: string): Promise<void> {
  const r = await $.prompt.submit({ text })

  if (r.drop !== undefined) {
    await stop($, `the message was not accepted: ${r.drop}`)

    return
  }

  await update($, autonomous, a => (a?.phase === 'waiting' ? { ...a, phase: 'working' as const } : a))
}

async function afterTurn($: EngineInterface, turns: number, tokens: number): Promise<void> {
  const messagesBefore = messages
  let isOn = false
  await update($, autonomous, a => {
    isOn = a?.phase === 'working'

    return a && isOn ? { ...a, phase: 'checking' as const, turns: a.turns + turns, tokens: a.tokens + tokens } : a
  })

  if (!isOn) {
    return
  }

  if ((await read($, objective))?.status === 'completed') {
    await stop($, 'objective completed')

    return
  }

  const list = await read($, gates)
  $.ui.status('prime: checking the gates')
  const failed = await checkGates($)
  const a = await read($, autonomous)

  if (a?.phase !== 'checking') {
    return
  }

  if (messagesBefore !== messages) {
    // The user wrote during the check: the end of their turn checks again.
    await update($, autonomous, x => (x?.phase === 'checking' ? { ...x, phase: 'working' as const } : x))

    return
  }

  const currentObjective = await read($, objective)

  if (list.length > 0 && !failed && currentObjective?.status !== 'active') {
    await stop($, 'every gate passed')

    return
  }

  const exhausted =
    failed && failed.failures > RETRIES
      ? `the gate "${failed.command}" failed ${failed.failures} times`
      : exhaustedLimit(a, await $.clock.now())

  if (exhausted) {
    await stop($, exhausted)
    await send($, closingText(exhausted))

    return
  }

  const upcoming = { ...a, phase: 'waiting' as const, rounds: a.rounds + 1 }
  await update($, autonomous, x => (x?.phase === 'checking' ? upcoming : x))

  if ((await read($, autonomous))?.phase !== 'waiting') {
    return
  }

  $.ui.status(`prime: round ${upcoming.rounds} of ${upcoming.limits.rounds}`)
  await send($, continueText(currentObjective, failed, upcoming))
}

type Action =
  | { type: 'agent'; key: string; description: string; model: string | null; prompt: string }
  | { type: 'python'; key: string; timeout: number }
  | { type: 'cancel'; agent: string }

type StepResult = {
  error?: undefined
  actions: Action[]
  /** Why the event was not accepted. */
  rejection: string | null
  /** Milliseconds until the next time limit. */
  deadline: number | null
  notice: string | null
  view: View
}

/** One flow event at a time: each one reads and writes the same state file. */
let queue: Promise<unknown> = Promise.resolve()
let deadline: Timer | undefined

function enqueue<T>(apply: () => Promise<T>): Promise<T> {
  const turn = queue.then(apply)
  queue = turn.catch(() => undefined)

  return turn
}

async function program<T>($: EngineInterface, request: Record<string, unknown>): Promise<T> {
  const r = await python<T & { error?: string }>($, ['flow.py'], request, 600)

  if (r.error !== undefined) {
    throw new Error(r.error)
  }

  return r
}

/** Tells the program what happened and does what it asks for. */
function notifyFlow($: EngineInterface, run: string, event: Record<string, unknown>): Promise<StepResult> {
  return enqueue(() => step($, run, event))
}

async function step($: EngineInterface, run: string, event: Record<string, unknown>): Promise<StepResult> {
  const r = await program<StepResult>($, { op: 'event', run, event })
  await apply($, run, r)

  return r
}

async function apply($: EngineInterface, run: string, r: StepResult): Promise<void> {
  await update($, flow, f => (f?.run === run ? { ...f, view: r.view } : f))

  if ((await read($, flow))?.run !== run) {
    return
  }

  deadline?.cancel()
  deadline = r.deadline === null ? undefined : $.clock.after(r.deadline, () => detach($, notifyFlow($, run, { type: 'timeout' })))
  $.ui.status(r.view.status === 'running' ? `flow ${r.view.flow}` : undefined)

  for (const action of r.actions) {
    if (action.type === 'cancel') {
      await $.tool.call({ tool: 'TaskStop', task_id: action.agent }).catch(() => undefined)
    } else if (action.type === 'python') {
      detach($, pythonStep($, run, action))
    } else {
      await startAgent($, run, action)
    }
  }

  const { notice } = r

  if (notice) {
    // In a timer, so as not to hold the queue or the calling command.
    $.clock.after(0, () => detach($, $.prompt.submit({ text: notice })))
  }
}

async function startAgent($: EngineInterface, run: string, action: Action & { type: 'agent' }): Promise<void> {
  const { key } = action
  let agent: string | undefined
  let error = 'Claude Code did not start the subagent'

  try {
    const r = await $.agent.spawn({
      prompt: action.prompt,
      description: action.description,
      ...(action.model === null ? {} : { model: action.model }),
    })
    agent = r.agentId
    error = r.deny ?? error
  } catch (failure) {
    error = messageOf(failure)
  }

  if (agent === undefined) {
    await step($, run, { type: 'outcome', key, error })

    return
  }

  const id = agent
  await update($, flow, f => (f?.run === run ? { ...f, agents: [...f.agents, id] } : f))
  await step($, run, { type: 'started', key, agent })
}

async function pythonStep($: EngineInterface, run: string, action: Action & { type: 'python' }): Promise<void> {
  const { key } = action
  const r = await python<Record<string, unknown>>($, ['step.py'], action, action.timeout + 30).catch(error => ({
    error: messageOf(error),
  }))
  await notifyFlow($, run, { type: 'outcome', key, ...r })
}

function detach($: EngineInterface, work: Promise<unknown>): void {
  void work.catch(error => $.ui.toast(`flow: ${messageOf(error)}`))
}

async function stopFlow($: EngineInterface, reason: string): Promise<boolean> {
  const f = await read($, flow)

  if (!isActive(f)) {
    return false
  }

  return (await notifyFlow($, f.run, { type: 'stop', reason })).rejection === null
}

async function runFlow($: EngineInterface, text: string): Promise<string> {
  const current = await read($, flow)

  if (isActive(current)) {
    return `${flowTitle(current.view)}. Run /flow stop first.`
  }

  const r = await program<StepResult & { run: string }>($, { op: 'start', text, cwd: await $.session.cwd() })
  await update($, flow, () => ({ run: r.run, agents: [], view: r.view }))
  void $.ui.open({ id: PANE, title: 'Prime' })
  await apply($, r.run, r)

  return `Flow ${r.view.flow} started. The result arrives here. To stop it: /flow stop.`
}

async function listFlows($: EngineInterface): Promise<string> {
  const { flows, problems } = await program<{
    flows: { name: string; description: string; source: string }[]
    problems: string[]
  }>($, { op: 'list', cwd: await $.session.cwd() })
  const f = await read($, flow)

  return [
    f && `${flowTitle(f.view)}\n${steps(f.view).join('\n')}\n`,
    flows.length > 0 ? 'Flows:' : 'No flows. Create one in .claude/flows/<name>/machine.toml.',
    ...flows.map(x => `- ${x.name} (${x.source}): ${x.description}`),
    ...problems.map(p => `! ${p}`),
  ]
    .filter(Boolean)
    .join('\n')
}

/** Gates, flows and autonomous mode run without asking: only the user turns them on. */
function isFromUser(source: PromptOrigin): boolean {
  return source.kind === 'composer' || source.kind === 'bridge' || source.kind === 'sdk'
}

const USER_ONLY = { text: 'Only the user can run this command.' }

function messageOf(error: unknown): string {
  return error instanceof Error ? error.message : String(error)
}

async function showAll($: EngineInterface): Promise<string> {
  return summary(await read($, objective), await read($, gates), await read($, autonomous))
}

export const register: Register = on => {
  on('session.start', async ($, e, next) => {
    await $.tool.register({
      name: 'python',
      description:
        'Runs code in a persistent Python REPL: variables, imports and functions stay between calls. Shows what was printed and the value of the last expression. Large output comes back cut, with the path of the full file. bash("command") starts a background process, with .code, .output, .wait(s) and .stop(); if it ends without you seeing it, a notice arrives at the end of the turn.',
      inputSchema: {
        type: 'object',
        properties: {
          code: { type: 'string', description: 'Python code' },
          timeout: {
            type: 'number',
            minimum: 1,
            maximum: MAX_CELL_TIMEOUT,
            description: `Seconds until the cell is interrupted (default ${CELL_TIMEOUT})`,
          },
        },
        required: ['code'],
      },
      isDeferred: false,
    })
    await $.tool.register({
      name: 'objective',
      description:
        'Shows (view) or closes (complete) the objective the user created. To complete it, send in evidence each requirement with the proof you ran now; the gates run first, and if one fails the objective stays open.',
      inputSchema: {
        type: 'object',
        properties: {
          action: { type: 'string', enum: ['view', 'complete'] },
          evidence: {
            type: 'array',
            items: {
              type: 'object',
              properties: { requirement: { type: 'string' }, proof: { type: 'string' } },
              required: ['requirement', 'proof'],
            },
          },
        },
        required: ['action'],
      },
      isDeferred: false,
    })
    await $.tool.register({
      name: 'deliver',
      description: 'Delivers the outputs of a /flow step. Only the subagent of that step uses it.',
      inputSchema: {
        type: 'object',
        properties: { values: { type: 'object', description: 'One key per output of the step' } },
        required: ['values'],
      },
      isDeferred: false,
    })
    await $.command.register({
      name: 'flow',
      description: 'Runs subagents in steps, with checked outputs',
      argumentHint: '[run <name> [parameters] | check <name> | stop | resume]',
      immediate: true,
    })
    await $.command.register({
      name: 'objective',
      description: 'Sets the objective of the session, which only closes with proof',
      argumentHint: '[text | pause | resume | clear]',
      immediate: true,
    })
    await $.command.register({
      name: 'gate',
      description: 'Adds a command that says whether the work is done',
      argumentHint: '[command | clear]',
      immediate: true,
    })
    await $.command.register({
      name: 'autonomous',
      description: 'Works without asking until the objective, the gates or a limit',
      argumentHint: '[--rounds N] [--turns N] [--minutes N] [--tokens N] [task] | stop',
      immediate: true,
    })
    await $.command.register({
      name: 'refine',
      description: 'Saves what the conversation taught, in small changes backed by evidence',
      argumentHint: '[focus]',
      immediate: true,
    })
    await $.command.register({
      name: 'prime',
      description: 'Opens the panel with the objective, gates, autonomous mode and flow',
      argumentHint: '[reset]',
      immediate: true,
    })

    // The subagents and steps from before no longer exist in this session.
    detach($, stopFlow($, 'the session restarted'))

    return next(e)
  })

  on('prompt.compose', async ($, e, next) => {
    const { sections } = await next(e)

    return { sections: [...sections, { id: 'prime:mode', text: INSTRUCTIONS, scope: 'session' }] }
  })

  // In tool.run, not in tool.call: this way the normal permission applies to the code.
  on('tool.run', { tool: 'mcp__prime__python' }, async ($, e) => {
    const { code, timeout } = e as unknown as { code: string; timeout?: number }
    const seconds = Math.min(Math.max(timeout ?? CELL_TIMEOUT, 1), MAX_CELL_TIMEOUT)

    try {
      const r = await python<ReplResponse>(
        $,
        ['repl.py', 'run'],
        {
          code,
          timeout: seconds,
          agent: e.agentId ?? '',
          session: await $.session.id(),
          cwd: await $.session.cwd(),
          parent: Number((await $.process.hookEnv()).CLAUDE_PID),
        },
        600,
      )

      if (e.agentId === undefined) {
        hasPending = (r.pending ?? 0) > 0
      }

      const text = [
        r.new && '[new REPL: no variables from before]',
        r.output.trimEnd(),
        r.file && `[full output: ${r.file}]`,
        r.error,
      ]
        .filter(Boolean)
        .join('\n')

      return r.error ? { deny: text } : { result: text || '(no output)' }
    } catch (error) {
      return { deny: messageOf(error) }
    }
  })

  on('tool.run', { tool: 'mcp__prime__objective' }, async ($, e) => {
    const { action, evidence = [] } = e as unknown as { action: string; evidence?: Evidence[] }

    if (action !== 'complete') {
      return { result: await showAll($) }
    }

    if ((await read($, objective))?.status !== 'active') {
      return { deny: 'There is no active objective to complete.' }
    }

    if (evidence.length === 0 || evidence.some(x => !x.requirement?.trim() || !x.proof?.trim())) {
      return { deny: 'Send in evidence each requirement of the objective with the proof you ran now.' }
    }

    try {
      const failed = await checkGates($)

      if (failed) {
        return { deny: `The objective stays open: the gate \`${failed.command}\` failed.\n${failed.output}` }
      }
    } catch (error) {
      return { deny: `The objective stays open: the gate did not run. ${messageOf(error)}` }
    }

    await update($, objective, o => (o?.status === 'active' ? { ...o, status: 'completed' as const, evidence } : o))

    return { result: 'Objective completed.' }
  })

  on('tool.check', { tool: 'mcp__prime__deliver' }, () => ({ decision: 'allow' }))

  on('tool.run', { tool: 'mcp__prime__deliver' }, async ($, e) => {
    const { values } = e as unknown as { values: unknown }
    const f = await read($, flow)

    if (!f || e.agentId === undefined || !f.agents.includes(e.agentId)) {
      return { deny: 'Only the subagent of a running flow can use this tool.' }
    }

    try {
      const { rejection } = await notifyFlow($, f.run, { type: 'deliver', agent: e.agentId, values })

      return rejection === null ? { result: 'Delivered. Finish with one sentence.' } : { deny: rejection }
    } catch (error) {
      return { deny: messageOf(error) }
    }
  })

  on('agent.report', async ($, e, next) => {
    const f = await read($, flow)

    if (!f?.agents.includes(e.agentId)) {
      return next(e)
    }

    const error =
      e.status === 'completed' ? '' : `the subagent ${e.status === 'failed' ? 'failed' : 'was stopped'}. ${e.text.slice(-500)}`
    detach($, notifyFlow($, f.run, { type: 'agent_ended', agent: e.agentId, error }))

    return { consumed: 'a flow step: the result goes to the next step' }
  })

  on('command.run', { command: 'flow' }, async ($, e) => {
    const [action = '', ...rest] = e.args.trim().split(/\s+/)
    const text = e.args.trim().slice(action.length).trim()

    try {
      if (!action) {
        return { text: await listFlows($) }
      }

      if (action === 'check' && rest.length === 1) {
        const cwd = await $.session.cwd()

        return { text: (await program<{ text: string }>($, { op: 'check', name: text, cwd })).text }
      }

      if (!isFromUser(e.origin)) {
        return USER_ONLY
      }

      if (action === 'run' && text) {
        return { text: await enqueue(() => runFlow($, text)) }
      }

      if (action === 'stop') {
        return { text: (await stopFlow($, 'you asked to stop')) ? 'Flow stopped.' : 'No flow is running.' }
      }

      if (action === 'resume') {
        const f = await read($, flow)
        const rejection = f ? (await notifyFlow($, f.run, { type: 'resume' })).rejection : 'No flow is paused.'

        return { text: rejection ?? 'Flow resumed.' }
      }
    } catch (error) {
      return { text: messageOf(error) }
    }

    return { text: 'Use /flow, /flow run <name> [parameters], /flow check <name>, /flow stop or /flow resume.' }
  })

  on('command.run', { command: 'objective' }, async ($, e) => {
    const text = e.args.trim()

    if (!text) {
      return { text: await showAll($) }
    }

    if (!isFromUser(e.origin)) {
      return USER_ONLY
    }

    if (text === 'clear') {
      await update($, objective, () => null)

      return { text: 'Objective cleared.' }
    }

    if (text === 'pause' || text === 'resume') {
      const [from, to] = text === 'pause' ? (['active', 'paused'] as const) : (['paused', 'active'] as const)
      let changed = false
      await update($, objective, o => {
        changed = o?.status === from

        return o && changed ? { ...o, status: to } : o
      })

      return { text: changed ? `Objective ${to}.` : `There is no ${from} objective.` }
    }

    if (text.length > 4000) {
      return { text: 'The objective is over 4000 characters. Shorten it and send it again.' }
    }

    await update($, objective, () => ({ text, status: 'active' as const, evidence: [] }))

    return { text: `Objective set: ${text}\nTo work on it without questions, run /autonomous.` }
  })

  on('command.run', { command: 'gate' }, async ($, e) => {
    const command = e.args.trim()

    if (!command) {
      return { text: await showAll($) }
    }

    if (!isFromUser(e.origin)) {
      return USER_ONLY
    }

    if (command === 'clear') {
      await update($, gates, () => [])

      return { text: 'Gates cleared.' }
    }

    await update($, gates, list => [
      ...list.filter(g => g.command !== command),
      { command, passed: null, failures: 0, output: '', fingerprint: null },
    ])

    return { text: await showAll($) }
  })

  on('command.run', { command: 'autonomous' }, async ($, e) => {
    if (!isFromUser(e.origin)) {
      return USER_ONLY
    }

    if (e.args.trim() === 'stop') {
      return { text: (await stop($, 'you asked to stop')) ? 'Autonomous mode stopped.' : 'Autonomous mode was not on.' }
    }

    const request = parseRequest(e.args)

    if ('error' in request) {
      return { text: request.error }
    }

    const current = await read($, autonomous)

    if (current && current.phase !== 'stopped') {
      return { text: `Already on: ${progress(current)}. Run /autonomous stop first.` }
    }

    const currentObjective = await read($, objective)

    if (!request.task && currentObjective?.status !== 'active') {
      return { text: 'Say the task (/autonomous fix test X) or set an /objective first.' }
    }

    const startedAt = await $.clock.now()
    await update($, gates, list => list.map(g => ({ ...g, failures: 0, fingerprint: null })))
    await update($, autonomous, () => ({
      phase: 'waiting' as const,
      startedAt,
      rounds: 0,
      turns: 0,
      tokens: 0,
      limits: request.limits,
      reason: '',
    }))
    void $.ui.open({ id: PANE, title: 'Prime' })
    const text = initialText(request.task, currentObjective, await read($, gates))
    // In a timer: inside command.run the engine refuses prompt.submit, which would wait for this command to end.
    $.clock.after(0, () => void send($, text).catch(error => stop($, messageOf(error))))
    const { rounds, turns, minutes, tokens } = request.limits

    return { text: `Autonomous mode is on. Limits: ${rounds} rounds, ${turns} turns, ${minutes} minutes, ${tokens} tokens. To stop it: /autonomous stop.` }
  })

  on('command.run', { command: 'refine' }, ($, e) => {
    if (!isFromUser(e.origin)) {
      return USER_ONLY
    }

    const text = refineText(e.args.trim())
    $.clock.after(0, () => void $.prompt.submit({ text }).catch(error => $.ui.toast(`refine: ${messageOf(error)}`)))

    return { text: 'Refining what this conversation taught.' }
  })

  on('command.run', { command: 'prime' }, async ($, e) => {
    if (e.args.trim() === 'reset') {
      await shutDownRepl($, await $.session.id())

      return { text: 'Python REPL closed. The next call opens another one, with no variables.' }
    }

    await $.ui.open({ id: PANE, title: 'Prime' })

    return { text: await showAll($) }
  })

  on('prompt.submit', ($, e, next) => {
    if (e.origin?.kind !== 'plugin') {
      messages += 1
    }

    return next(e)
  })

  on('turn.start', ($, e, next) => {
    if (e.agentId === undefined) {
      inTurn = true
    }

    return next(e)
  })

  on('turn.step', async function* ($, e, next) {
    const response = yield* next(e)

    if (e.agentId === undefined && response.stopReason !== null) {
      responses = { turn: e.turnId, total: responses.turn === e.turnId ? responses.total + 1 : 1 }
    }

    return response
  })

  on('turn.complete', async ($, e, next) => {
    const result = await next(e)

    if (e.agentId !== undefined) {
      return result
    }

    inTurn = false
    void watchProcesses($).catch(error => $.ui.toast(`prime: could not watch the bash(): ${messageOf(error)}`))

    if (e.reason === 'answer') {
      const turns = responses.turn === e.turnId ? responses.total : 0
      // As in Prime Agent: only cache reads are left out, since they are repeated context.
      const tokens =
        (e.usage?.input_tokens ?? 0) + (e.usage?.output_tokens ?? 0) + (e.usage?.cache_creation_input_tokens ?? 0)
      // No await: the gates can take minutes and must not hold the end of the turn.
      void afterTurn($, turns, tokens).catch(error => stop($, messageOf(error)))
    } else {
      await stop($, e.reason === 'aborted' ? 'the turn was interrupted' : 'the turn ended with an error')
    }

    return result
  })

  on('session.stop', async ($, e, next) => {
    await stop($, 'you pressed Stop')
    detach($, stopFlow($, 'you pressed Stop'))

    return next(e)
  })

  on('session.end', async ($, e, next) => {
    await Promise.allSettled([
      shutDownRepl($, e.sessionId),
      stop($, 'the session ended'),
      stopFlow($, 'the session ended'),
    ])

    return next(e)
  })

  on('ui.render', { component: 'Pane', requestId: PANE }, async ($, e) => {
    const { Box, Button, Text } = $.ui.resolve(e)
    const o = await read($, objective)
    const list = await read($, gates)
    const a = await read($, autonomous)
    const isOn = a !== null && a.phase !== 'stopped'
    const f = await read($, flow)

    return (
      <Box flexDirection="column">
        <Text bold>{o ? `Objective ${o.status}` : 'Objective'}</Text>
        <Text dimColor={!o}>{o ? o.text : 'None. Set one with /objective.'}</Text>
        {(o?.evidence ?? []).map(x => (
          <Text>{`✓ ${x.requirement}: ${x.proof}`}</Text>
        ))}
        <Text> </Text>
        <Text bold>Gates</Text>
        {list.length === 0 && <Text dimColor>None. Add one with /gate.</Text>}
        {list.map(g => (
          <Text>{`${mark(g)} ${g.command}${g.failures > 0 ? ` (failures: ${g.failures})` : ''}`}</Text>
        ))}
        <Text> </Text>
        <Text bold>Autonomous mode</Text>
        <Text dimColor={!isOn}>{progress(a)}</Text>
        {isOn && (
          <Button key="stop" label="Stop" onPress={async () => void (await stop($, 'you asked to stop'))} />
        )}
        <Text> </Text>
        <Text bold>Flow</Text>
        <Text dimColor={!isActive(f)}>{f ? flowTitle(f.view) : 'None. List them with /flow.'}</Text>
        {(f ? steps(f.view) : []).map(line => (
          <Text>{line}</Text>
        ))}
        {isActive(f) && (
          <Button
            key="stop-flow"
            label="Stop the flow"
            onPress={async () => void (await stopFlow($, 'you asked to stop'))}
          />
        )}
      </Box>
    )
  })
}
