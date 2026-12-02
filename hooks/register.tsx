import { atom, read, update } from 'claude-code'
import type { EngineInterface, PromptOrigin, Register, Timer, TurnUsage } from 'claude-code'

import type { Approval, Autonomous, CardBody, Evidence, Gate, Notice, View } from '../types'
import {
  GATE_MINUTES,
  INSTRUCTIONS,
  RETRIES,
  bandText,
  cellLine,
  clickedCommand,
  closedCard,
  closingText,
  continueText,
  exhaustedLimit,
  flowTitle,
  gatesCard,
  initialText,
  isActive,
  isRefusal,
  noticesText,
  parseGate,
  parseRequest,
  plural,
  progress,
  refineText,
  steps,
  summary,
} from './rules'
import { approvalCard, brand, card, panel, underPython, widget } from './views'

const PANE = 'prime'
/** Cards kept for the conversation to draw again; older ones disappear from it. */
const MAX_CARDS = 30
/** How often the panel redraws while autonomous mode is on, for the time used. */
const REDRAW = 30_000
/** How long autonomous mode waits for a background command before it goes on: a server never ends. */
const BACKGROUND_WAIT = 10 * 60_000
const CELL_TIMEOUT = 120
const MAX_CELL_TIMEOUT = 540

const objective = atom({ plugin: 'prime', key: 'objective' } as const, null, { shape: 'objective-1' })
const gates = atom({ plugin: 'prime', key: 'gates' } as const, [], { shape: 'gates-1' })
const autonomous = atom({ plugin: 'prime', key: 'autonomous' } as const, null, { shape: 'autonomous-1' })
const flow = atom({ plugin: 'prime', key: 'flow' } as const, null, { shape: 'flow-1' })
const running = atom({ plugin: 'prime', key: 'running' } as const, null, { shape: 'running-1' })
const cards = atom({ plugin: 'prime', key: 'cards' } as const, [], { shape: 'cards-1' })
const approval = atom({ plugin: 'prime', key: 'approval' } as const, null, { shape: 'approval-1' })

type ReplResponse = {
  output: string
  error?: string | null
  file?: string | null
  new?: boolean
  /** How many bash() commands will still raise a notice. */
  pending?: number
  /** Those that are still running. */
  commands?: string[]
}

type GateResult =
  | { skipped: true; fingerprint: string }
  | { skipped: false; passed: boolean; code: number | null; output: string; fingerprint: string | null }

/** Changes with every message from the user: a check that began before it is dropped. */
let messages = 0

/** Model responses in the turn of the main conversation. */
let responses = { turn: '', total: 0 }

/** Tokens of the turn in progress that repeat the context, and those of subagents, not counted yet. */
let repeated = { turn: '', tokens: 0 }
let subagentTokens = 0

let inTurn = false
let hasPending = false
let pendingCommands: string[] = []
let watching = false

/** What Claude Code itself had in the background (shells, subagents) when the last turn ended. */
let backgroundTasks: string[] = []

/** Set while autonomous mode waits for something in the background; it goes on when this fires. */
let waitLimit: Timer | undefined

/** Redraws the panel while autonomous mode is on. */
let redraw: Timer | undefined

/** The objective closed in this turn: its card waits for the end of the turn, with the final numbers. */
let justClosed = false

let cardsPlaced = 0

/** Runs one thing at a time, in the order they were asked for. */
function inOrder(): <T>(work: () => Promise<T>) => Promise<T> {
  let last: Promise<unknown> = Promise.resolve()

  return work => {
    const turn = last.then(work)
    last = turn.catch(() => undefined)

    return turn
  }
}

/** Two checks of the gates at the same time would fight over the same files. */
const inGateOrder = inOrder()

/** One flow event at a time: each one reads and writes the same state file. */
const enqueue = inOrder()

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

/** In a spawn, because process.run stops at ten minutes. */
async function runGate($: EngineInterface, request: Record<string, unknown>): Promise<GateResult> {
  const child = $.process.spawn({
    argv: ['python3', `${$.plugin.root}/scripts/gate.py`],
    input: JSON.stringify(request),
    env: await $.process.hookEnv(),
  })
  const text = { stdout: '', stderr: '' }

  for (;;) {
    const piece = await child.next()

    if (piece.done) {
      if (piece.value.code !== 0) {
        throw new Error(`gate.py exited with ${piece.value.code ?? piece.value.signal}: ${text.stderr.slice(-1500)}`)
      }

      return JSON.parse(text.stdout) as GateResult
    }

    text[piece.value.stream] += piece.value.text
  }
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
  if (inTurn) {
    return
  }

  if (hasPending) {
    const r = await python<{ notices: Notice[]; pending?: number; commands?: string[] }>($, ['repl.py', 'collect'], { session }, 20)
    hasPending = (r.pending ?? 0) > 0
    pendingCommands = r.commands ?? []

    if (r.notices.length > 0) {
      await $.prompt.submit({ text: noticesText(r.notices) })

      return
    }
  }

  await backgroundEnded($)
}

async function isBackgroundBusy($: EngineInterface): Promise<boolean> {
  return hasPending || backgroundTasks.length > 0 || (await read($, flow))?.view.status === 'running'
}

/**
 * Whether autonomous mode has to wait: what is in the background ends with a message of its own, and
 * telling the model to continue before that would spend a round on nothing.
 */
async function waitForBackground($: EngineInterface): Promise<boolean> {
  const a = await read($, autonomous)
  const now = await $.clock.now()

  // Rounds do not matter here: waiting does not use one.
  if (!a || !(await isBackgroundBusy($)) || exhaustedLimit({ ...a, rounds: 0 }, now)) {
    return false
  }

  const left = a.startedAt + a.limits.minutes * 60_000 - now
  // A flow always ends by itself; a command may be a server.
  const f = await read($, flow)
  const isFlow = f?.view.status === 'running'

  if (inTurn) {
    return true
  }

  waitLimit?.cancel()
  const limit = isFlow ? left : Math.min(left, BACKGROUND_WAIT)
  waitLimit = $.clock.after(limit, () => goOn($))
  $.ui.status('prime: waiting for the background work')
  // It may have ended while this was being set up, before there was anything to wake.
  await backgroundEnded($)

  if (waitLimit) {
    const what = [isFlow && `the flow ${f.view.flow}`, ...pendingCommands, ...backgroundTasks].filter(Boolean).join(', ')
    // Only a command of the REPL is sure to spend nothing: the others may be subagents.
    const isFree = !isFlow && backgroundTasks.length === 0
    await place($, {
      kind: 'waiting',
      what: what || 'the background work',
      detail: `up to ${plural(Math.max(1, Math.round(limit / 60_000)), 'minute')}${isFree ? ', no tokens spent' : ''}`,
    })
  }

  return true
}

/** Puts a card in the conversation. It is only for the eyes: without it, the work goes on the same. */
async function place($: EngineInterface, body: CardBody): Promise<void> {
  try {
    cardsPlaced += 1
    const id = `${body.kind}-${await $.clock.now()}-${cardsPlaced}`
    await update($, cards, list => [...list, { id, body }].slice(-MAX_CARDS))
    await $.ui.place({ id })
  } catch {
    // Nothing draws cards here, or the conversation has reached its limit of them.
  }
}

async function placeClosed($: EngineInterface, a: Autonomous | null): Promise<void> {
  const o = await read($, objective)

  if (justClosed && o?.status === 'completed') {
    await place($, closedCard(o, await read($, gates), a, await $.clock.now()))
  }

  justClosed = false
}

function stopWaiting(): boolean {
  const wasWaiting = waitLimit !== undefined
  waitLimit?.cancel()
  waitLimit = undefined

  return wasWaiting
}

function goOn($: EngineInterface): void {
  if (stopWaiting() && !inTurn) {
    void advance($).catch(error => stop($, messageOf(error)))
  }
}

/** Something ended without a message to the model: nobody else would wake autonomous mode. */
async function backgroundEnded($: EngineInterface): Promise<void> {
  if (waitLimit && !(await isBackgroundBusy($))) {
    goOn($)
  }
}

/**
 * Runs the gates in order and stops at the first that fails, which is returned.
 * Only the end of an autonomous turn counts a failure as an attempt.
 */
function checkGates($: EngineInterface, options: { counts?: boolean; again?: boolean } = {}): Promise<Gate | undefined> {
  return inGateOrder(() => runGates($, options).finally(() => update($, running, () => null)))
}

async function runGates(
  $: EngineInterface,
  { counts = false, again = false }: { counts?: boolean; again?: boolean },
): Promise<Gate | undefined> {
  const cwd = await $.session.cwd()

  for (const { command, minutes = GATE_MINUTES, passed, fingerprint } of await read($, gates)) {
    // A gate that failed always runs again: what was fixed may be outside Git (.env, a database, node_modules).
    const previous = passed === true && !again ? fingerprint : null
    await update($, running, () => command)
    const r = await runGate($, { command, cwd, timeout: minutes * 60, previous })
    let updated: Gate | undefined
    await update($, gates, list =>
      list.map(g => {
        if (g.command !== command) {
          return g
        }

        const passed = r.skipped ? g.passed === true : r.passed
        updated = {
          ...g,
          passed,
          failures: passed ? 0 : g.failures + (counts ? 1 : 0),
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

/** The button of the panel. The result stays in it. */
async function runGatesNow($: EngineInterface): Promise<void> {
  if ((await read($, running)) !== null) {
    return
  }

  try {
    const failed = await checkGates($, { again: true })
    $.ui.toast(failed ? `The gate failed: ${failed.command}` : 'Every gate passed.')
  } catch (error) {
    $.ui.toast(`The gate did not run. ${messageOf(error)}`)
  }
}

/** Puts a command in the prompt for the user to send, and never over something they were writing. */
async function fillPrompt($: EngineInterface, text: string): Promise<void> {
  if ((await $.prompt.read()).text.trim() !== '') {
    $.ui.toast('The prompt has text. Send it or clear it, and try again.')
  } else if (!(await $.prompt.fill({ text })).isFilled) {
    $.ui.toast(`Could not write in the prompt. Type: ${text}`)
  }
}

async function stop($: EngineInterface, reason: string): Promise<boolean> {
  let wasOn = false
  await update($, autonomous, a => {
    wasOn = a !== null && a.phase !== 'stopped'

    return a && wasOn ? { ...a, phase: 'stopped' as const, reason } : a
  })

  if (wasOn) {
    stopWaiting()
    redraw?.cancel()
    redraw = undefined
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
  let isOn = false
  await update($, autonomous, a => {
    isOn = a?.phase === 'working'

    return a && isOn ? { ...a, turns: a.turns + turns, tokens: a.tokens + tokens } : a
  })

  await placeClosed($, isOn ? await read($, autonomous) : null)

  if (!isOn) {
    return
  }

  if ((await read($, objective))?.status === 'completed') {
    await stop($, 'objective completed')

    return
  }

  if (!(await waitForBackground($))) {
    await advance($)
  }
}

/** Runs the gates and decides: stop, or tell the model to continue. */
async function advance($: EngineInterface): Promise<void> {
  const messagesBefore = messages
  let isOn = false
  await update($, autonomous, a => {
    isOn = a?.phase === 'working'

    return a && isOn ? { ...a, phase: 'checking' as const } : a
  })

  if (!isOn) {
    return
  }

  const list = await read($, gates)
  $.ui.status('prime: checking the gates')
  const failed = await checkGates($, { counts: true })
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
  const show = async (outcome: string) => {
    if (list.length > 0) {
      await place($, gatesCard(list, failed, a, outcome))
    }
  }

  if (list.length > 0 && !failed && currentObjective?.status !== 'active') {
    await stop($, 'every gate passed')
    await show('Autonomous mode ended.')

    return
  }

  const exhausted =
    failed && failed.failures > RETRIES
      ? `the gate "${failed.command}" failed ${failed.failures} times`
      : exhaustedLimit(a, await $.clock.now())

  if (exhausted) {
    await stop($, exhausted)
    await show(`Autonomous mode stopped: ${exhausted}.`)
    await send($, closingText(exhausted))

    return
  }

  const upcoming = { ...a, phase: 'waiting' as const, rounds: a.rounds + 1 }
  await update($, autonomous, x => (x?.phase === 'checking' ? upcoming : x))

  if ((await read($, autonomous))?.phase !== 'waiting') {
    return
  }

  $.ui.status(`prime: round ${upcoming.rounds} of ${upcoming.limits.rounds}`)
  await show(failed ? 'The error went back to Claude.' : 'The objective is still open: Claude goes on.')
  await send($, continueText(currentObjective, failed, upcoming, hasPending || backgroundTasks.length > 0))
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

let deadline: Timer | undefined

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

  if (r.notice) {
    const a = await read($, approval)
    // Claude read the refusal, but not the button: without this it would doubt that the flow could run.
    const isApproved = a?.flow === r.view.flow && a.answer.startsWith('Approv')
    const notice = isApproved ? `${r.notice}\n\nThe user approved this flow with the button, after the refusal above.` : r.notice
    // In a timer, so as not to hold the queue or the calling command.
    $.clock.after(0, () => detach($, $.prompt.submit({ text: notice })))
  } else if (r.view.status !== 'running') {
    await backgroundEnded($)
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

  const r = await program<
    | (StepResult & { refusal?: undefined; run: string; source: string })
    | { refusal: Omit<Approval, 'request' | 'answer'> & { text: string } }
  >($, { op: 'start', text, cwd: await $.session.cwd() })

  if (r.refusal) {
    const { text: refusal, ...shown } = r.refusal
    await update($, approval, () => ({ ...shown, request: text, answer: '' }))

    return refusal
  }

  await update($, flow, () => ({ run: r.run, agents: [], view: r.view }))
  void $.ui.open({ id: PANE, title: 'Prime' })
  await apply($, r.run, r)

  return `Flow ${r.view.flow} (${r.source}) started. The result arrives here. To stop it: /flow stop.`
}

/** Writes what came of the approval that shows `shown`, if it still stands at `from`. */
async function answerApproval($: EngineInterface, shown: string, from: string, answer: string): Promise<void> {
  await update($, approval, a => (a?.shown === shown && a.answer === from ? { ...a, answer } : a))
}

/** Approves exactly the files of the card and runs the flow. If they have changed since, it asks again. */
async function approveShown($: EngineInterface, shown: string): Promise<void> {
  const a = await read($, approval)
  const approving = 'Approving…'

  if (a?.shown !== shown || a.answer !== '' || a.hidden.length > 0) {
    return
  }

  await answerApproval($, shown, '', approving)

  try {
    await program($, { op: 'approve_shown', folder: a.folder, shown, cwd: await $.session.cwd() })
    const result = await enqueue(() => runFlow($, a.request))
    await answerApproval($, shown, approving, `Approved. ${result}`)
  } catch (error) {
    await answerApproval($, shown, approving, messageOf(error))
  }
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

/** Cache reads are left out, since they are repeated context. */
function newTokens(usage: TurnUsage | undefined): number {
  return (usage?.input_tokens ?? 0) + (usage?.output_tokens ?? 0) + (usage?.cache_creation_input_tokens ?? 0)
}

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
        'Runs code in a persistent Python REPL: variables, imports and functions stay between calls. Shows what was printed and the value of the last expression. Large output comes back cut, with the path of the full file. bash("command") starts a background process, with .code, .output, .wait(s) and .stop(); if it ends without you seeing it, a notice arrives at the end of the turn. For a server, which never ends, use bash("command", notify=False).',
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
      argumentHint: '[run <name> [parameters] | check <name> | approve <name> | stop | resume]',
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
      argumentHint: '[--minutes N] <command> | run | remove <number> | clear',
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

    await update($, running, () => null)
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
        pendingCommands = r.commands ?? []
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
    justClosed = true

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

      if (action === 'approve' && rest.length === 1) {
        const cwd = await $.session.cwd()

        const { text: approved } = await program<{ text: string }>($, { op: 'approve', name: text, cwd })
        await update($, approval, a => (a?.flow === text ? null : a))

        return { text: approved }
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

    return { text: 'Use /flow, /flow run <name> [parameters], /flow check <name>, /flow approve <name>, /flow stop or /flow resume.' }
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

    const number = /^remove\s+(\d+)$/.exec(command)?.[1]

    if (number !== undefined) {
      const chosen = (await read($, gates))[Number(number) - 1]

      if (!chosen) {
        return { text: `There is no gate ${number}.\n${await showAll($)}` }
      }

      await update($, gates, list => list.filter(g => g.command !== chosen.command))

      return { text: `Gate removed: ${chosen.command}` }
    }

    if (command === 'run') {
      if ((await read($, gates)).length === 0) {
        return { text: 'No gates. Add one with /gate <command>.' }
      }

      try {
        const failed = await checkGates($, { again: true })

        return {
          text: failed
            ? `The gate \`${failed.command}\` failed.\n${failed.output || '(no output)'}`
            : 'Every gate passed.',
        }
      } catch (error) {
        return { text: `The gate did not run. ${messageOf(error)}` }
      }
    }

    const request = parseGate(command)

    if ('error' in request) {
      return { text: request.error }
    }

    await update($, gates, list => [
      ...list.filter(g => g.command !== request.command),
      { ...request, passed: null, failures: 0, output: '', fingerprint: null },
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
    subagentTokens = 0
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
    redraw?.cancel()
    redraw = $.clock.every(REDRAW, () => $.ui.invalidate('ui.render'))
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
      backgroundTasks = []

      if (stopWaiting()) {
        $.ui.status(undefined)
      }
    }

    return next(e)
  })

  on('turn.step', async function* ($, e, next) {
    const response = yield* next(e)

    if (e.agentId === undefined && response.stopReason !== null) {
      if (responses.turn !== e.turnId) {
        // The first response of a turn writes to the cache again whatever expired: it is the same context.
        repeated = { turn: e.turnId, tokens: response.usage?.cache_creation_input_tokens ?? 0 }
      }

      responses = { turn: e.turnId, total: responses.turn === e.turnId ? responses.total + 1 : 1 }
    }

    return response
  })

  on('classic.Stop', ($, e, next) => {
    backgroundTasks = (e.background_tasks ?? []).map(t => t.command ?? t.description)

    return next(e)
  })

  on('turn.complete', async ($, e, next) => {
    const result = await next(e)

    if (e.agentId !== undefined) {
      // The subagents of a flow have the limits of the flow.
      if (!(await read($, flow))?.agents.includes(e.agentId)) {
        subagentTokens += newTokens(e.usage)
      }

      return result
    }

    inTurn = false
    void watchProcesses($).catch(error => $.ui.toast(`prime: could not watch the bash(): ${messageOf(error)}`))

    if (e.reason === 'answer') {
      const turns = responses.turn === e.turnId ? responses.total : 0
      const again = repeated.turn === e.turnId ? repeated.tokens : 0
      const tokens = Math.max(0, newTokens(e.usage) - again) + subagentTokens
      subagentTokens = 0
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

  on('ui.render', { component: 'AbovePrompt' }, async ($, e, next) => {
    if (e.props.hasSurvey) {
      return next(e)
    }

    const ui = $.ui.resolve(e)
    const { Box, Button, Text } = ui
    const a = await read($, autonomous)
    const isOn = a !== null && a.phase !== 'stopped'
    const text = bandText(await read($, objective), await read($, gates), a, await read($, flow))

    return (
      <Box gap={1}>
        {brand(ui)}
        <Box flexShrink={1}>
          <Text dimColor={!isOn} wrap="truncate-end">
            {text}
          </Text>
        </Box>
        <Button key="panel" label="Panel" onPress={async () => void (await $.ui.open({ id: PANE, title: 'Prime' }))} />
        {isOn && <Button key="stop" label="Stop" onPress={async () => void (await stop($, 'you asked to stop'))} />}
      </Box>
    )
  })

  on('ui.render', { component: 'Pane', requestId: PANE }, async ($, e) => {
    const ui = $.ui.resolve(e)
    const status = {
      objective: await read($, objective),
      gates: await read($, gates),
      running: await read($, running),
      autonomous: await read($, autonomous),
      flow: await read($, flow),
      now: await $.clock.now(),
    }

    return e.props.placement === 'widget'
      ? widget(ui, status)
      : panel(ui, status, {
          runGates: () => runGatesNow($),
          stop: async () => void (await stop($, 'you asked to stop')),
          stopFlow: async () => void (await stopFlow($, 'you asked to stop')),
        })
  })

  on('ui.render', { component: 'Placed' }, async ($, e, next) => {
    const found = e.props.plugin === 'prime' ? (await read($, cards)).find(c => c.id === e.props.id) : undefined

    return found ? card($.ui.resolve(e), found.body) : next(e)
  })

  on('ui.render', { component: 'ToolUse', props: { tool: 'mcp__prime__python' } }, async ($, e, next) => {
    const row = await next(e)
    const line = e.props.isRunning || e.props.isErrored ? '' : cellLine(e.props.output)

    return line ? underPython($.ui.resolve(e), row, line) : row
  })

  on('ui.render', { component: 'CommandOutput', props: { command: 'flow' } }, async ($, e, next) => {
    const a = await read($, approval)

    if (!a || !isRefusal(e.props.text, a)) {
      return next(e)
    }

    return approvalCard($.ui.resolve(e), a, {
      approve: () => approveShown($, a.shown),
      refuse: () => answerApproval($, a.shown, '', `Not approved. Nothing ran. To decide again: /flow run ${a.request}`),
    })
  })

  on('ui.render', { component: 'ContextMenu' }, async ($, e, next) => {
    const { Box, Button, Text } = $.ui.resolve(e)
    const { code, selection } = e.props
    const command = clickedCommand(code?.text ?? '')
    const text = selection?.text.trim() ?? ''
    const below = await next(e)

    if (!command && !text) {
      return below
    }

    return (
      <Box flexDirection="column">
        {below}
        {command !== '' && (
          <Button key="gate" onPress={() => fillPrompt($, `/gate ${command}`)}>
            Add as gate <Text dimColor>Puts /gate and the command in the prompt</Text>
          </Button>
        )}
        {text !== '' && (
          <Button key="objective" onPress={() => fillPrompt($, `/objective ${text}`)}>
            Set as objective <Text dimColor>Puts /objective and the text in the prompt</Text>
          </Button>
        )}
      </Box>
    )
  })
}
