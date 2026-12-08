import { atom, read, update } from 'claude-code'
import type { EngineInterface, PromptOrigin, Register, Timer, TurnUsage } from 'claude-code'

import { CHOICES, LANGUAGES, detect, languageOf } from './languages'
import type { Choice, Messages } from './languages'
import type { Activity, Approval, Autonomous, CardBody, Evidence, Gate, Metric, MetricsReport, Notice, Objective, StopWhy, View } from '../types'
import {
  GATE_MINUTES,
  INSTRUCTIONS,
  MAX_OBJECTIVE,
  RETRIES,
  TOKEN_CHOICES,
  bandText,
  budgetText,
  cellLine,
  cellTitle,
  clickedCommand,
  closedCard,
  continueText,
  exhaustedLimit,
  flowTitle,
  gatesCard,
  initialText,
  isActive,
  isRefusal,
  keepCards,
  lastLine,
  metricsText,
  noticesText,
  openedBudget,
  openedSession,
  parseGate,
  parseRequest,
  parseTokens,
  progress,
  savedSession,
  short,
  shortNumber,
  steps,
  summary,
  turnText,
} from './rules'
import { approvalCard, brand, card, panel, underPython, widget } from './views'

const PANE = 'prime'
/** Cards kept for the conversation to draw again, the lines of each answer apart; older ones disappear from it. */
const MAX_CARDS = 30
/** What Prime did that the panel keeps. */
const MAX_ACTIVITY = 50
/** How often the panel redraws while autonomous mode is on, for the time used. */
const REDRAW = 30_000
/** How long autonomous mode waits for a background command before it goes on: a server never ends. */
const BACKGROUND_WAIT = 10 * 60_000
/** How long the first question about tokens holds the work: the person may have sent the task and left. */
const ANSWER_WAIT = 60_000
const CELL_TIMEOUT = 120
const MAX_CELL_TIMEOUT = 540

const objective = atom({ plugin: 'prime', key: 'objective' } as const, null, { shape: 'objective-1' })
const gates = atom({ plugin: 'prime', key: 'gates' } as const, [], { shape: 'gates-1' })
const autonomous = atom({ plugin: 'prime', key: 'autonomous' } as const, null, { shape: 'autonomous-1' })
const budget = atom({ plugin: 'prime', key: 'budget' } as const, null, { shape: 'budget-1' })
const flow = atom({ plugin: 'prime', key: 'flow' } as const, null, { shape: 'flow-1' })
const running = atom({ plugin: 'prime', key: 'running' } as const, null, { shape: 'running-1' })
const cards = atom({ plugin: 'prime', key: 'cards' } as const, [], { shape: 'cards-1' })
const approval = atom({ plugin: 'prime', key: 'approval' } as const, null, { shape: 'approval-2' })
const log = atom({ plugin: 'prime', key: 'log' } as const, [], { shape: 'log-1' })
const background = atom({ plugin: 'prime', key: 'background' } as const, [], { shape: 'background-1' })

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

/** The person sent something in this session: from here on there is somebody to ask for the limit of tokens. */
let hasPerson = false

/** The person chose to stop at the limit: no request goes to the model until they ask for something again. */
let isOverLimit = false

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

/** When the last task ended and the next one began: what was still running from before is not news to Claude. */
let pageTurnedAt = 0

/** The open objective outlived a run of autonomous mode: a new task given to /autonomous is something else. */
let isObjectiveFromBefore = false

/** What the person reads, in their language. */
let m: Messages = LANGUAGES.en

/** Where the choice of the person is kept for the next sessions. */
const LANGUAGE_KEY = 'language'
const LINE_KEY = 'line'
/** `on` when the person turned the metrics on. Anything else is off. */
const METRICS_KEY = 'metrics'

/** Before the id of a session, where its objective and gates are kept. Only the mod writes there. */
const SESSION_KEY = 'session:'
/** Before the id of a session, where its limit of tokens is kept. Apart, so as not to push out the objectives. */
const BUDGET_KEY = 'tokens:'
/** Sessions kept; beyond them, the ones saved longest ago are left out. */
const MAX_SESSIONS = 100

/** The gate that is running, whose last result no longer counts in what is saved. */
let checking: string | null = null

/** The last save worked. When it stops working the person hears it once, and not at every gate. */
let isSaving = true

/** The session whose objective and gates were already looked for. After /clear or /resume it is another one. */
let opened: { session: string; work: Promise<void> } | undefined

/** The person closed the line above the prompt: it only appears while Prime is working. */
let isLineClosed = false

/** Closed while Prime was working: it does not appear again in this session. */
let isLineHidden = false

/** The cells of the answer in progress, for the line in its end. Those of subagents too. */
let cells: { what: string; failed: boolean }[] = []

let activities = 0

/** The model of the conversation, for the metrics. */
let model = ''

/** The flow as the metrics last saw it: they keep each time it stops running, once. */
let measuredFlow: { run: string; status: View['status']; at: number } | undefined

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

/** One question at a time: subagents reach the limit together. */
const inLimitOrder = inOrder()

/** One save at a time, so that the last one is the one that stays. */
const inSaveOrder = inOrder()

/** One metric at a time, and the last ones before the session ends. */
const inMetricOrder = inOrder()

async function changeObjective($: EngineInterface, change: (o: Objective | null) => Objective | null): Promise<void> {
  await update($, objective, change)
  await save($)
}

async function changeGates($: EngineInterface, change: (list: Gate[]) => Gate[]): Promise<void> {
  await update($, gates, change)
  await save($)
}

/**
 * Keeps the objective and the gates for when this session opens again: the values of the session go away with
 * its process. At every change, because a process that is killed has no last moment to save.
 */
function save($: EngineInterface): Promise<void> {
  return inSaveOrder(async () => {
    const session = await $.session.id()
    const key = SESSION_KEY + session

    try {
      const saved = savedSession(await read($, objective), await read($, gates), checking, await $.clock.now())

      if ((await $.session.id()) !== session) {
        // A /clear in the middle: those were the values of another session.
        return
      }

      if (saved) {
        await $.store.set(key, saved)
        await forgetOldSessions($, key).catch(() => undefined)
      } else {
        await $.store.delete(key)
      }

      isSaving = true
    } catch (error) {
      // The copy from before would bring back what the person has removed.
      await $.store.delete(key).catch(() => undefined)

      if (isSaving) {
        isSaving = false
        $.ui.toast(m.saved.failed(messageOf(error)))
      }
    }
  })
}

/** All sessions share one file, which has a limit. */
async function forgetOldSessions($: EngineInterface, current: string, prefix = SESSION_KEY): Promise<void> {
  const keys = (await $.store.keys()).filter(k => k.startsWith(prefix) && k !== current)

  if (keys.length < MAX_SESSIONS) {
    return
  }

  const dated = await Promise.all(
    keys.map(async key => ({ key, at: Number(((await $.store.get(key)) as { at?: unknown } | null | undefined)?.at) || 0 })),
  )

  for (const { key } of dated.sort((a, b) => b.at - a.at).slice(MAX_SESSIONS - 1)) {
    await $.store.delete(key)
  }
}

/**
 * Brings back the objective and the gates of this session, once. Nothing runs because of it: autonomous mode is
 * never saved, and a gate only runs when somebody asks.
 */
async function restore($: EngineInterface): Promise<void> {
  const session = await $.session.id()

  if (opened?.session !== session) {
    opened = { session, work: bringBack($, session) }
  }

  await opened.work
}

async function bringBack($: EngineInterface, session: string): Promise<void> {
  // Another session: what was decided in the one before does not count here.
  hasPerson = false
  isOverLimit = false
  const tokens = openedBudget(await $.store.get(BUDGET_KEY + session).catch(() => undefined))

  if (tokens) {
    await update($, budget, b => b ?? tokens)
  }

  // The mod was only loaded again: the values are still there, and they are newer.
  if ((await read($, objective)) || (await read($, gates)).length > 0) {
    return
  }

  const back = openedSession(await $.store.get(SESSION_KEY + session).catch(() => undefined))

  if (back.objective || back.gates.length > 0) {
    await update($, objective, () => back.objective)
    await changeGates($, () => back.gates)
    $.ui.toast(m.saved.back(back.objective !== null, back.gates.length))

    if (back.objective) {
      isObjectiveFromBefore = back.objective.status === 'active'
      await note($, 'objective', back.objective.text, 'done', m.activity.back)
    }
  }
}

/** Without the copy, the person is only asked again when the session opens again. */
function saveBudget($: EngineInterface): Promise<void> {
  return inSaveOrder(async () => {
    const session = await $.session.id()
    const key = BUDGET_KEY + session
    const b = await read($, budget)
    const at = await $.clock.now()

    if (b && (await $.session.id()) === session) {
      await $.store.set(key, { format: 1, at, ...b })
      await forgetOldSessions($, key, BUDGET_KEY)
    }
  }).catch(() => undefined)
}

/** The person asked for something: if the limit has been reached, they are asked again. */
function personAsked(): void {
  hasPerson = true
  isOverLimit = false
}

/** Asks for an amount until the answer is one. It fails when the person closes the question or nobody is there. */
async function askTokens<T>($: EngineInterface, question: string, choices: readonly { label: string; value: T }[]): Promise<T | number> {
  let text = question

  for (;;) {
    const answer = await $.ui.ask(text, { header: m.tokens.header, options: choices.map(c => c.label) })
    const choice = choices.find(c => c.label === answer)
    const amount = choice ? choice.value : parseTokens(answer)

    if (amount !== null || choice) {
      return amount as T | number
    }

    text = m.tokens.notUnderstood(question)
  }
}

/** Whether a request may go to the model. It asks for the limit in the first one, and again when it is reached. */
function mayAskModel($: EngineInterface): Promise<boolean> {
  return inLimitOrder(async () => {
    const b = await read($, budget)

    if (isOverLimit) {
      return false
    }

    if (!b) {
      if (hasPerson) {
        await askLimit($)
      }

      return true
    }

    return b.limit === null || b.used < b.limit || askForMore($, b.used, b.limit)
  })
}

async function askLimit($: EngineInterface): Promise<void> {
  // Autonomous mode has its own limit of tokens, and is there so that nobody has to be around.
  if (!isAutonomousOn(await read($, autonomous))) {
    let timer: Timer | undefined
    const timeout = new Promise<false>(resolve => {
      timer = $.clock.after(ANSWER_WAIT, () => resolve(false))
    })
    // Closed, or nobody to ask (claude -p): the work goes on as without the question.
    const isChosen = await Promise.race([chooseLimit($).catch(() => false), timeout])
    timer?.cancel()

    if (isChosen) {
      return
    }

    $.ui.toast(m.tokens.notChosen)
  }

  await update($, budget, b => b ?? { limit: null, used: 0 })
}

/** The engine cannot close the question, so an answer may come after the work went on: it counts from then on. */
async function chooseLimit($: EngineInterface): Promise<boolean> {
  const session = await $.session.id()
  const limit = await askTokens<number | null>($, m.tokens.question, [
    ...TOKEN_CHOICES.map(value => ({ label: m.tokens.amount(value), value })),
    { label: m.tokens.noLimit, value: null },
  ])

  if ((await $.session.id()) !== session) {
    return false
  }

  await update($, budget, b => ({ limit, used: b?.used ?? 0 }))
  record($, { kind: 'limit', result: limit === null ? 'unlimited' : 'chosen', tokens: limit ?? 0 })
  await saveBudget($)

  return true
}

async function askForMore($: EngineInterface, used: number, limit: number): Promise<boolean> {
  record($, { kind: 'limit', result: 'reached', tokens: limit })
  const more = await askTokens<number | null | 'stop'>($, m.tokens.reached(shortNumber(used), shortNumber(limit)), [
    ...TOKEN_CHOICES.slice(0, 2).map(value => ({ label: m.tokens.more(m.tokens.amount(value)), value })),
    { label: m.tokens.noLimit, value: null },
    { label: m.tokens.stopHere, value: 'stop' },
  ]).catch(() => 'stop' as const)

  record($, { kind: 'limit', result: more === 'stop' ? 'stopped' : 'raised', tokens: used })

  if (more !== 'stop') {
    await update($, budget, b => b && { ...b, limit: more === null ? null : b.used + more })
    await saveBudget($)

    return true
  }

  isOverLimit = true
  await stop($, 'sessionTokens', m.reasons.sessionTokens)
  // No await: pausing the flow cancels its subagents, and one of them may be waiting for this answer.
  detach($, interruptFlow($, m.flow.outOfTokens))

  return false
}

async function spend($: EngineInterface, tokens: number): Promise<void> {
  if (tokens > 0) {
    await update($, budget, b => b && { ...b, used: b.used + tokens })
  }
}

async function tokensCommand($: EngineInterface, text: string, isUser: boolean): Promise<string> {
  await restore($)

  if (text) {
    const limit = text === 'off' ? null : parseTokens(text)

    if (!isUser) {
      return m.userOnly
    }

    if (limit === null && text !== 'off') {
      return m.tokens.unknown(text)
    }

    await update($, budget, b => ({ limit, used: b?.used ?? 0 }))
    await saveBudget($)
    isOverLimit = false
  }

  const b = await read($, budget)

  return b ? `${m.tokens.line(budgetText(m, b))}\n${m.tokens.howToChange}` : m.tokens.notAsked
}

async function python<T>($: EngineInterface, args: string[], request: unknown, seconds: number): Promise<T> {
  const script = `${$.plugin.root}/scripts/${args[0]}`
  const r = await $.process.run(['python3', script, ...args.slice(1)], {
    stdin: JSON.stringify(request),
    env: await $.process.hookEnv(),
    timeoutMs: Math.min(seconds * 1000, 600_000),
  })

  if (r.exitCode !== 0) {
    throw new Error(m.exited(args[0] ?? '', r.exitCode, r.stderr.slice(-1500)))
  }

  return JSON.parse(r.stdout) as T
}

/** In a spawn, because process.run stops at ten minutes. */
async function runGate($: EngineInterface, request: Record<string, unknown>): Promise<GateResult> {
  const child = $.process.spawn({
    argv: ['python3', `${$.plugin.root}/scripts/gate.py`],
    input: JSON.stringify({ ...request, language: m.code }),
    env: await $.process.hookEnv(),
  })
  const text = { stdout: '', stderr: '' }

  for (;;) {
    const piece = await child.next()

    if (piece.done) {
      if (piece.value.code !== 0) {
        throw new Error(m.exited('gate.py', piece.value.code ?? piece.value.signal, text.stderr.slice(-1500)))
      }

      return JSON.parse(text.stdout) as GateResult
    }

    text[piece.value.stream] += piece.value.text
  }
}

async function areMetricsOn($: EngineInterface): Promise<boolean> {
  return (await $.store.get(METRICS_KEY).catch(() => undefined)) === 'on'
}

/**
 * Keeps a metric on this computer, if the person turned them on. The choice is read every time: turned off in one
 * session, it is off in all. It holds nothing up, and a failure never stops the work.
 */
function record($: EngineInterface, event: Metric): void {
  const about = model
  const session = $.session.id().catch(() => '')
  void inMetricOrder(async () => {
    if (await areMetricsOn($)) {
      await python($, ['metrics.py'], { op: 'record', session: await session, model: about, event }, 10)
    }
  }).catch(() => undefined)
}

async function secondsSince($: EngineInterface, start: number): Promise<number> {
  return Math.max(0, Math.round(((await $.clock.now()) - start) / 1000))
}

async function recordObjective($: EngineInterface, result: (Metric & { kind: 'objective' })['result']): Promise<void> {
  record($, { kind: 'objective', result, tokens: (await read($, budget))?.used ?? 0 })
}

async function recordFlow($: EngineInterface, run: string, view: View): Promise<void> {
  const { status } = view
  const before = measuredFlow?.run === run ? measuredFlow : undefined

  if (before?.status === status) {
    return
  }

  const now = await $.clock.now()
  measuredFlow = { run, status, at: now }

  if (status !== 'running') {
    record($, {
      kind: 'flow',
      result: status,
      seconds: before?.status === 'running' ? await secondsSince($, before.at) : 0,
      steps: view.steps.length,
      failed: view.steps.filter(s => s.progress === 'failed').length,
    })
  }
}

async function metricsCommand($: EngineInterface, text: string, isUser: boolean): Promise<string> {
  if (text && !isUser) {
    return m.userOnly
  }

  if (text === 'on') {
    await $.store.set(METRICS_KEY, 'on')

    return m.metrics.on
  }

  if (text === 'off') {
    await $.store.delete(METRICS_KEY)

    return m.metrics.off
  }

  if (text === 'clear') {
    await inMetricOrder(() => python($, ['metrics.py'], { op: 'clear' }, 10))

    return m.metrics.cleared
  }

  if (text) {
    return m.metrics.unknown(text)
  }

  return metricsText(m, await areMetricsOn($), await inMetricOrder(() => python<MetricsReport>($, ['metrics.py'], { op: 'report' }, 30)))
}

/** Writes down what Prime did. It is only for the eyes: without it, the work goes on the same. */
async function note(
  $: EngineInterface,
  kind: Activity['kind'],
  what: string,
  result: Activity['result'],
  detail = '',
): Promise<string> {
  activities += 1
  const at = await $.clock.now()
  const id = `${at}-${activities}`
  await update($, log, list =>
    [...list, { id, at, kind, what: short(what), detail: short(detail), result }].slice(-MAX_ACTIVITY),
  ).catch(() => undefined)

  return id
}

/** How an activity went: the one with this id, or the last of its kind. */
async function settle(
  $: EngineInterface,
  which: { id: string } | { kind: Activity['kind'] },
  result: Activity['result'],
  detail = '',
): Promise<void> {
  await update($, log, list => {
    const id = 'id' in which ? which.id : list.filter(x => x.kind === which.kind).at(-1)?.id

    return list.map(x => (x.id === id ? { ...x, result, detail: short(detail) } : x))
  }).catch(() => undefined)
}

/** Whatever was running has no end to wait for any more. */
async function settleLost($: EngineInterface, isLost: (x: Activity) => boolean): Promise<void> {
  await update($, log, list =>
    list.map(x => (x.result === 'running' && isLost(x) ? { ...x, result: 'stopped' as const } : x)),
  ).catch(() => undefined)
}

/** The commands of the REPL that will still raise a notice, and those that are still running. */
async function setPending($: EngineInterface, pending: number, commands: string[]): Promise<void> {
  hasPending = pending > 0
  pendingCommands = commands
  await update($, background, () => commands).catch(() => undefined)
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

    if (!hasPending) {
      await setPending($, 0, [])
    }
  } finally {
    watching = false
  }

  // In the middle of a turn the model can still see the result by itself: the end of the turn calls this again.
  if (inTurn) {
    return
  }

  if (hasPending) {
    const r = await python<{ notices: Notice[]; pending?: number; commands?: string[] }>($, ['repl.py', 'collect'], { session }, 20)
    await setPending($, r.pending ?? 0, r.commands ?? [])

    const now = await $.clock.now()
    // Started before the task in progress: it stays in the panel, and does not pull Claude back to the old one.
    const fresh = r.notices.filter(n => pageTurnedAt === 0 || now - n.seconds * 1000 >= pageTurnedAt)

    for (const n of r.notices) {
      await note($, 'command', n.command, n.code === 0 ? 'done' : 'failed', m.activity.exited(n.code, n.seconds))
    }

    if (fresh.length > 0) {
      await $.prompt.submit({ text: noticesText(m, fresh) })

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
  if (!a || !(await isBackgroundBusy($)) || exhaustedLimit(m, { ...a, rounds: 0 }, now)) {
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
  $.ui.status(m.autonomous.statusWaiting)
  // It may have ended while this was being set up, before there was anything to wake.
  await backgroundEnded($)

  if (waitLimit) {
    const what = [isFlow && m.card.theFlow(f.view.flow), ...pendingCommands, ...backgroundTasks].filter(Boolean).join(', ')
    // Only a command of the REPL is sure to spend nothing: the others may be subagents.
    const isFree = !isFlow && backgroundTasks.length === 0
    await place($, {
      kind: 'waiting',
      what: what || m.card.theBackground,
      detail: m.card.upTo(Math.max(1, Math.round(limit / 60_000)), isFree),
    })
  }

  return true
}

/** Puts a card in the conversation. It is only for the eyes: without it, the work goes on the same. */
async function place($: EngineInterface, body: CardBody): Promise<void> {
  try {
    cardsPlaced += 1
    const id = `${body.kind}-${await $.clock.now()}-${cardsPlaced}`
    await update($, cards, list => keepCards([...list, { id, body }], MAX_CARDS))
    await $.ui.place({ id })
  } catch {
    // Nothing draws cards here, or the conversation has reached its limit of them.
  }
}

async function placeClosed($: EngineInterface, a: Autonomous | null): Promise<void> {
  const o = await read($, objective)

  if (justClosed && o?.status === 'completed') {
    await place($, closedCard(m, o, await read($, gates), a, await $.clock.now()))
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
    void advance($).catch(error => stop($, 'error', messageOf(error)))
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
  return inGateOrder(() =>
    runGates($, options).finally(() => {
      checking = null

      return update($, running, () => null)
    }),
  )
}

async function runGates(
  $: EngineInterface,
  { counts = false, again = false }: { counts?: boolean; again?: boolean },
): Promise<Gate | undefined> {
  const cwd = await $.session.cwd()

  for (const { command, minutes = GATE_MINUTES, passed, fingerprint, failures } of await read($, gates)) {
    // A gate that failed always runs again: what was fixed may be outside Git (.env, a database, node_modules).
    const previous = passed === true && !again ? fingerprint : null
    await update($, running, () => command)
    checking = command
    await save($)
    const id = await note($, 'gate', command, 'running')
    const startedAt = await $.clock.now()
    const measure = async (result: (Metric & { kind: 'gate' })['result']) =>
      record($, { kind: 'gate', result, seconds: await secondsSince($, startedAt), attempt: failures + 1, autonomous: counts })
    const r = await runGate($, { command, cwd, timeout: minutes * 60, previous }).catch(async (error: unknown) => {
      await settle($, { id }, 'failed', messageOf(error))
      await measure('error')
      throw error
    })
    await measure(r.skipped ? 'skipped' : r.passed ? 'passed' : 'failed')
    let updated: Gate | undefined
    checking = null
    await changeGates($, list =>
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

    if (r.skipped) {
      await settle($, { id }, 'done', m.activity.unchanged)
    } else {
      await settle($, { id }, r.passed ? 'done' : 'failed', r.passed ? m.activity.passed : lastLine(r.output) || m.activity.failed)
    }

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
    $.ui.toast(failed ? m.gates.failed(failed.command) : m.gates.everyPassed)
  } catch (error) {
    $.ui.toast(m.gates.didNotRun(messageOf(error)))
  }
}

/** Puts a command in the prompt for the user to send, and never over something they were writing. */
async function fillPrompt($: EngineInterface, text: string): Promise<void> {
  if ((await $.prompt.read()).text.trim() !== '') {
    $.ui.toast(m.menu.promptHasText)
  } else if (!(await $.prompt.fill({ text })).isFilled) {
    $.ui.toast(m.menu.cannotWrite(text))
  }
}

/**
 * A task that has ended leaves nothing behind for the next one: its closed objective, its run of autonomous mode
 * and the results of its gates, which run again for real. The gates themselves stay: the person chose them.
 */
async function turnPage($: EngineInterface): Promise<void> {
  const a = await read($, autonomous)
  const o = await read($, objective)

  if (isAutonomousOn(a) || isActive(await read($, flow)) || (o?.status !== 'completed' && (a === null || o?.status === 'active'))) {
    return
  }

  pageTurnedAt = await $.clock.now()

  if (o?.status === 'completed') {
    await changeObjective($, () => null)
  }

  await update($, autonomous, () => null)

  if ((await read($, gates)).some(g => g.passed !== null || g.failures > 0)) {
    await changeGates($, list => list.map(g => ({ ...g, passed: null, failures: 0, output: '', fingerprint: null })))
  }
}

async function stop($: EngineInterface, why: StopWhy, reason: string): Promise<boolean> {
  let wasOn = false
  await update($, autonomous, a => {
    wasOn = a !== null && a.phase !== 'stopped'

    return a && wasOn ? { ...a, phase: 'stopped' as const, reason } : a
  })

  if (wasOn) {
    isObjectiveFromBefore = (await read($, objective))?.status === 'active'
    stopWaiting()
    redraw?.cancel()
    redraw = undefined
    $.ui.status(undefined)
    const isDone = why === 'everyGatePassed' || why === 'objectiveCompleted'
    await settle($, { kind: 'autonomous' }, isDone ? 'done' : 'stopped', reason)
    $.ui.toast(m.autonomous.stoppedBecause(reason))
    const a = await read($, autonomous)

    if (a) {
      const { rounds, turns, tokens } = a
      const total = (await read($, gates)).length
      record($, { kind: 'autonomous', why, rounds, turns, tokens, seconds: await secondsSince($, a.startedAt), gates: total })
    }
  }

  return wasOn
}

/** Sends the message and only counts turns again once its turn begins. */
async function send($: EngineInterface, text: string): Promise<void> {
  const r = await $.prompt.submit({ text })

  if (r.drop !== undefined) {
    await stop($, 'notAccepted', m.reasons.notAccepted(r.drop))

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
    await stop($, 'objectiveCompleted', m.reasons.objectiveCompleted)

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
  $.ui.status(m.autonomous.statusChecking)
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

  const isUnchanged =
    a.rounds === 0 && a.baseline != null && (await read($, gates)).every(g => g.fingerprint === a.baseline)

  if (list.length > 0 && !failed && currentObjective?.status !== 'active' && !isUnchanged) {
    await stop($, 'everyGatePassed', m.reasons.everyGatePassed)
    await show(m.card.ended)

    return
  }

  const exhausted =
    failed && failed.failures > RETRIES
      ? { why: 'gate' as const, text: m.reasons.gate(failed.command, failed.failures) }
      : exhaustedLimit(m, a, await $.clock.now())

  if (exhausted) {
    await stop($, exhausted.why, exhausted.text)
    await show(m.card.stopped(exhausted.text))
    await send($, m.prompt.closing(exhausted.text))

    return
  }

  const upcoming = { ...a, phase: 'waiting' as const, rounds: a.rounds + 1 }
  await update($, autonomous, x => (x?.phase === 'checking' ? upcoming : x))

  if ((await read($, autonomous))?.phase !== 'waiting') {
    return
  }

  $.ui.status(m.autonomous.statusRound(upcoming.rounds, upcoming.limits.rounds))
  await show(failed ? m.card.errorWentBack : m.card.goesOn)
  await send($, continueText(m, currentObjective, failed, upcoming, hasPending || backgroundTasks.length > 0, isUnchanged))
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

/** The flow this session had when it closed is back in place, if there was one. */
let recovered = Promise.resolve()

async function program<T>($: EngineInterface, request: Record<string, unknown>): Promise<T> {
  const r = await python<T & { error?: string }>($, ['flow.py'], { ...request, language: m.code }, 600)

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
  await recordFlow($, run, r.view)

  if ((await read($, flow))?.run !== run) {
    return
  }

  const { status, reason } = r.view
  const result = ({ running: 'running', completed: 'done', failed: 'failed', paused: 'stopped', stopped: 'stopped' } as const)[status]
  await settle($, { kind: 'flow' }, result, status === 'running' ? '' : reason || m.flow.status[status])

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
    const isApproved = a?.flow === r.view.flow && a.approved
    const notice = isApproved ? `${r.notice}\n\n${m.prompt.approvedFlow}` : r.notice
    // In a timer, so as not to hold the queue or the calling command.
    $.clock.after(0, () => detach($, $.prompt.submit({ text: notice })))
  } else if (r.view.status !== 'running') {
    await backgroundEnded($)
  }
}

async function startAgent($: EngineInterface, run: string, action: Action & { type: 'agent' }): Promise<void> {
  const { key } = action
  let agent: string | undefined
  let error = m.flow.notStarted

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
  const r = await python<Record<string, unknown>>($, ['step.py'], { ...action, language: m.code }, action.timeout + 30).catch(error => ({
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

/**
 * The session ends or opens again: its subagents and steps no longer exist, and the flow waits for
 * `/flow resume`. It says nothing in the conversation, where it would start a turn by itself.
 */
async function interruptFlow($: EngineInterface, reason = m.flow.interrupted): Promise<void> {
  const f = await read($, flow)

  if (isActive(f)) {
    await notifyFlow($, f.run, { type: 'interrupt', reason })
    await update($, flow, x => (x?.run === f.run ? { ...x, agents: [] } : x))
  }
}

/** Opened again, the session is another process, which starts without the values of the one before. */
async function recoverFlow($: EngineInterface): Promise<void> {
  if (await read($, flow)) {
    return interruptFlow($)
  }

  // Only Python: the Rust program may not be there yet, and most sessions never use a flow.
  const { run } = await python<{ run?: string | null }>(
    $,
    ['flow.py'],
    { op: 'unfinished', session: await $.session.id(), language: m.code },
    30,
  )

  if (run) {
    const { view } = await program<StepResult>($, {
      op: 'event',
      run,
      event: { type: 'interrupt', reason: m.flow.interrupted },
    })
    await update($, flow, f => f ?? { run, agents: [], view })
    await note($, 'flow', view.flow, 'stopped', m.flow.status[view.status])
  }
}

async function runFlow($: EngineInterface, text: string): Promise<string> {
  const current = await read($, flow)

  if (isActive(current)) {
    return m.flow.stopFirst(flowTitle(m, current.view))
  }

  const r = await program<
    | (StepResult & { refusal?: undefined; run: string; source: string })
    | { refusal: Omit<Approval, 'request' | 'answer' | 'approved'> & { text: string } }
  >($, { op: 'start', text, session: await $.session.id(), cwd: await $.session.cwd() })

  if (r.refusal) {
    const { text: refusal, ...shown } = r.refusal
    await update($, approval, () => ({ ...shown, request: text, answer: '', approved: false }))

    return refusal
  }

  await update($, flow, () => ({ run: r.run, agents: [], view: r.view }))
  await note($, 'flow', r.view.flow, 'running')
  void $.ui.open({ id: PANE, title: 'Prime' })
  await apply($, r.run, r)

  return m.flow.started(r.view.flow, sourceName(r.source))
}

/** Writes what came of the approval that shows `shown`, if it still stands at `from`. */
async function answerApproval(
  $: EngineInterface,
  shown: string,
  from: string,
  answer: string,
  approved: boolean,
): Promise<void> {
  await update($, approval, a => (a?.shown === shown && a.answer === from ? { ...a, answer, approved } : a))
}

/** Approves exactly the files of the card and runs the flow. If they have changed since, it asks again. */
async function approveShown($: EngineInterface, shown: string): Promise<void> {
  const a = await read($, approval)
  const approving = m.approval.approving

  if (a?.shown !== shown || a.answer !== '' || a.hidden.length > 0) {
    return
  }

  personAsked()

  await answerApproval($, shown, '', approving, true)

  try {
    await program($, { op: 'approve_shown', folder: a.folder, shown, cwd: await $.session.cwd() })
    const result = await enqueue(() => runFlow($, a.request))
    await answerApproval($, shown, approving, m.approval.approved(result), true)
  } catch (error) {
    await answerApproval($, shown, approving, messageOf(error), false)
  }
}

async function listFlows($: EngineInterface): Promise<string> {
  const { flows, problems } = await program<{
    flows: { name: string; description: string; source: string }[]
    problems: string[]
  }>($, { op: 'list', cwd: await $.session.cwd() })
  const f = await read($, flow)

  return [
    f && `${flowTitle(m, f.view)}\n${steps(m, f.view).join('\n')}\n`,
    flows.length > 0 ? m.flow.list : m.flow.emptyList,
    ...flows.map(x => `- ${x.name} (${sourceName(x.source)}): ${(x.source === 'prime' && m.flow.own[x.name]) || x.description}`),
    ...problems.map(p => `! ${p}`),
  ]
    .filter(Boolean)
    .join('\n')
}

function isAutonomousOn(a: Autonomous | null): boolean {
  return a !== null && a.phase !== 'stopped'
}

/** Gates, flows and autonomous mode run without asking: only the user turns them on. */
function isFromUser(source: PromptOrigin): boolean {
  return source.kind === 'composer' || source.kind === 'bridge' || source.kind === 'sdk'
}

/** Cache reads are left out, since they are repeated context. */
function newTokens(usage: TurnUsage | undefined): number {
  return (usage?.input_tokens ?? 0) + (usage?.output_tokens ?? 0) + (usage?.cache_creation_input_tokens ?? 0)
}

function messageOf(error: unknown): string {
  return error instanceof Error ? error.message : String(error)
}

/** Asks, in order of who knows best, which language the person reads. A sign that cannot be read is only missing. */
async function detectLanguage($: EngineInterface): Promise<Messages> {
  const chosen = await $.store.get(LANGUAGE_KEY).catch(() => undefined)
  const claude = await $.settings.read({ key: 'language' }).catch(() => undefined)
  // On a Mac, an app has no LANG: the language is in the system preferences.
  const apple =
    chosen || claude
      ? ''
      : await $.process
          .run(['defaults', 'read', '-g', 'AppleLanguages'], { timeoutMs: 5000 })
          .then(r => (r.exitCode === 0 ? r.stdout : ''))
          .catch(() => '')
  const locale = await (async () =>
    (await $.env.get('LC_ALL')) || (await $.env.get('LC_MESSAGES')) || (await $.env.get('LANG')))().catch(() => undefined)

  return LANGUAGES[detect({ chosen, claude, apple, locale })]
}

/** Keeps the choice for the next sessions and shows everything in the new language at once. */
async function chooseLanguage($: EngineInterface, choice: Choice): Promise<string> {
  if (choice === 'auto') {
    await $.store.delete(LANGUAGE_KEY)
  } else {
    await $.store.set(LANGUAGE_KEY, choice)
  }

  m = await detectLanguage($)
  await registerCommands($)
  $.ui.invalidate('ui.render')

  return choice === 'auto' ? m.language.auto(m.name) : m.language.set(m.name)
}

/** Closes or brings back the line above the prompt, also for the next sessions. */
async function closeLine($: EngineInterface, isClosed: boolean): Promise<void> {
  isLineClosed = isClosed
  $.ui.invalidate('ui.render')
  // Without the store, it is closed only in this session.
  await (isClosed ? $.store.set(LINE_KEY, 'closed') : $.store.delete(LINE_KEY)).catch(() => undefined)
}

async function languageCommand($: EngineInterface, text: string): Promise<string> {
  if (!text) {
    return m.language.current(m.name, CHOICES.join(' | '))
  }

  const choice = text === 'auto' ? text : languageOf(text)

  return choice ? chooseLanguage($, choice) : m.language.unknown(text, CHOICES.join(', '))
}

/** Again after a change of language: the one with the same name is replaced. */
async function registerCommands($: EngineInterface): Promise<void> {
  for (const name of ['flow', 'objective', 'gate', 'autonomous', 'refine', 'prime'] as const) {
    await $.command.register({ name, ...m.commands[name], immediate: true })
  }
}

function sourceName(source: string): string {
  return m.flow.source[source] ?? source
}

async function showAll($: EngineInterface): Promise<string> {
  return summary(m, await read($, objective), await read($, gates), await read($, autonomous), await read($, budget))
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
          title: {
            type: 'string',
            description: 'What this cell does, in 3 to 8 words, in the language of the user: Prime shows it to them',
          },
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
    await $.tool.register({
      name: 'language',
      description:
        'Changes the language the Prime mod itself speaks (band, panel, cards, commands), now and in the next sessions. Call it when the user asks for it. auto follows Claude Code or the system.',
      inputSchema: {
        type: 'object',
        properties: { language: { type: 'string', enum: [...CHOICES] } },
        required: ['language'],
      },
      isDeferred: false,
    })
    m = await detectLanguage($)
    await registerCommands($)
    isLineHidden = false
    isLineClosed = (await $.store.get(LINE_KEY).catch(() => undefined)) === 'closed'
    // The line above the prompt may already be on the screen, in English.
    $.ui.invalidate('ui.render')

    await update($, running, () => null)
    await settleLost($, () => true)
    await restore($)
    recovered = recoverFlow($)
    detach($, recovered)

    return next(e)
  })

  on('prompt.compose', async ($, e, next) => {
    const { sections } = await next(e)

    return { sections: [...sections, { id: 'prime:mode', text: INSTRUCTIONS, scope: 'session' }] }
  })

  // In tool.run, not in tool.call: this way the normal permission applies to the code.
  on('tool.run', { tool: 'mcp__prime__python' }, async ($, e) => {
    const { code, timeout, title } = e as unknown as { code: string; timeout?: number; title?: string }
    const seconds = Math.min(Math.max(timeout ?? CELL_TIMEOUT, 1), MAX_CELL_TIMEOUT)
    const cell = { what: cellTitle(title, code), failed: false }
    cells.push(cell)
    const id = await note($, 'python', cell.what, 'running')
    const startedAt = await $.clock.now()
    const measure = async (result: (Metric & { kind: 'python' })['result'], characters = 0, cut = false) =>
      record($, {
        kind: 'python',
        result,
        seconds: await secondsSince($, startedAt),
        characters,
        cut,
        subagent: e.agentId !== undefined,
      })
    const end = (error: string | null | undefined, output: string) => {
      cell.failed = Boolean(error)

      return settle($, { id }, error ? 'failed' : 'done', lastLine(error || output))
    }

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
        await setPending($, r.pending ?? 0, r.commands ?? [])
      }

      const text = [
        r.new && '[new REPL: no variables from before]',
        r.output.trimEnd(),
        r.file && `[full output: ${r.file}]`,
        r.error,
      ]
        .filter(Boolean)
        .join('\n')

      await end(r.error, r.output)
      await measure(r.error ? 'failed' : 'done', text.length, Boolean(r.file))

      return r.error ? { deny: text } : { result: text || '(no output)' }
    } catch (error) {
      await end(messageOf(error), '')
      await measure('error')

      return { deny: messageOf(error) }
    }
  })

  on('tool.run', { tool: 'mcp__prime__objective' }, async ($, e) => {
    const { action, evidence = [] } = e as unknown as { action: string; evidence?: Evidence[] }
    await restore($)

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
        await recordObjective($, 'refused')

        return { deny: `The objective stays open: the gate \`${failed.command}\` failed.\n${failed.output}` }
      }
    } catch (error) {
      return { deny: `The objective stays open: the gate did not run. ${messageOf(error)}` }
    }

    await changeObjective($, o => (o?.status === 'active' ? { ...o, status: 'completed' as const, evidence } : o))
    justClosed = true
    await recordObjective($, 'completed')
    await note($, 'objective', (await read($, objective))?.text ?? '', 'done', m.objective.status.completed)

    return { result: 'Objective completed.' }
  })

  on('tool.check', { tool: 'mcp__prime__deliver' }, () => ({ decision: 'allow' }))
  on('tool.check', { tool: 'mcp__prime__language' }, () => ({ decision: 'allow' }))

  on('tool.run', { tool: 'mcp__prime__language' }, async ($, e) => {
    const { language } = e as unknown as { language?: string }
    const choice = CHOICES.find(c => c === language)

    try {
      return choice ? { result: await chooseLanguage($, choice) } : { deny: `Use one of: ${CHOICES.join(', ')}.` }
    } catch (error) {
      return { deny: messageOf(error) }
    }
  })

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
      e.status === 'completed' ? '' : m.flow[e.status === 'failed' ? 'agentFailed' : 'agentStopped'](e.text.slice(-500))
    detach($, notifyFlow($, f.run, { type: 'agent_ended', agent: e.agentId, error }))

    return { consumed: 'a flow step: the result goes to the next step' }
  })

  on('command.run', { command: 'flow' }, async ($, e) => {
    const [action = '', ...rest] = e.args.trim().split(/\s+/)
    const text = e.args.trim().slice(action.length).trim()
    await recovered.catch(() => undefined)

    try {
      if (!action) {
        return { text: await listFlows($) }
      }

      if (action === 'check' && rest.length === 1) {
        const cwd = await $.session.cwd()

        const r = await program<{ text: string; source: string }>($, { op: 'check', name: text, cwd })

        return { text: `${r.text}\n${m.flow.noProblems(sourceName(r.source))}` }
      }

      if (!isFromUser(e.origin)) {
        return { text: m.userOnly }
      }

      await restore($)
      personAsked()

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
        return { text: (await stopFlow($, m.reasons.asked)) ? m.flow.stopped : m.flow.notRunning }
      }

      if (action === 'resume') {
        const f = await read($, flow)
        const rejection = f ? (await notifyFlow($, f.run, { type: 'resume' })).rejection : m.flow.notPaused

        return { text: rejection ?? m.flow.resumed }
      }
    } catch (error) {
      return { text: messageOf(error) }
    }

    return { text: m.flow.usage }
  })

  on('command.run', { command: 'objective' }, async ($, e) => {
    const text = e.args.trim()
    await restore($)

    if (!text) {
      return { text: await showAll($) }
    }

    if (!isFromUser(e.origin)) {
      return { text: m.userOnly }
    }

    if (text === 'clear') {
      const cleared = await read($, objective)
      await changeObjective($, () => null)

      if (cleared) {
        await note($, 'objective', cleared.text, 'stopped', m.activity.cleared)
        await recordObjective($, 'cleared')
      }

      return { text: m.objective.cleared }
    }

    if (text === 'pause' || text === 'resume') {
      const [from, to] = text === 'pause' ? (['active', 'paused'] as const) : (['paused', 'active'] as const)
      let changed = false
      await changeObjective($, o => {
        changed = o?.status === from

        return o && changed ? { ...o, status: to } : o
      })

      if (changed) {
        isObjectiveFromBefore = false
        await note($, 'objective', (await read($, objective))?.text ?? '', to === 'active' ? 'done' : 'stopped', m.objective.status[to])
      }

      return { text: changed ? m.objective.changed(to) : m.objective.notThere(from) }
    }

    if (text.length > MAX_OBJECTIVE) {
      return { text: m.objective.tooLong }
    }

    await turnPage($)
    await changeObjective($, () => ({ text, status: 'active' as const, evidence: [] }))
    isObjectiveFromBefore = false
    await note($, 'objective', text, 'done', m.objective.status.active)
    await recordObjective($, 'created')

    return { text: m.objective.set(text) }
  })

  on('command.run', { command: 'gate' }, async ($, e) => {
    const command = e.args.trim()
    await restore($)

    if (!command) {
      return { text: await showAll($) }
    }

    if (!isFromUser(e.origin)) {
      return { text: m.userOnly }
    }

    if (command === 'clear') {
      await changeGates($, () => [])

      return { text: m.gates.cleared }
    }

    const number = /^remove\s+(\d+)$/.exec(command)?.[1]

    if (number !== undefined) {
      const chosen = (await read($, gates))[Number(number) - 1]

      if (!chosen) {
        return { text: `${m.gates.notThere(number)}\n${await showAll($)}` }
      }

      await changeGates($, list => list.filter(g => g.command !== chosen.command))

      return { text: m.gates.removed(chosen.command) }
    }

    if (command === 'run') {
      if ((await read($, gates)).length === 0) {
        return { text: m.gates.noneToRun }
      }

      try {
        const failed = await checkGates($, { again: true })

        return { text: failed ? m.gates.failedWith(failed.command, failed.output || m.noOutput) : m.gates.everyPassed }
      } catch (error) {
        return { text: m.gates.didNotRun(messageOf(error)) }
      }
    }

    const request = parseGate(m, command)

    if ('error' in request) {
      return { text: request.error }
    }

    await changeGates($, list => [
      ...list.filter(g => g.command !== request.command),
      { ...request, passed: null, failures: 0, output: '', fingerprint: null },
    ])

    return { text: await showAll($) }
  })

  on('command.run', { command: 'autonomous' }, async ($, e) => {
    if (!isFromUser(e.origin)) {
      return { text: m.userOnly }
    }

    if (e.args.trim() === 'stop') {
      return { text: (await stop($, 'asked', m.reasons.asked)) ? m.autonomous.stopped : m.autonomous.wasOff }
    }

    const request = parseRequest(m, e.args)

    if ('error' in request) {
      return { text: request.error }
    }

    await restore($)
    const current = await read($, autonomous)

    if (current && current.phase !== 'stopped') {
      return { text: m.autonomous.alreadyOn(progress(m, current)) }
    }

    await turnPage($)
    let created = ''
    let paused = ''
    const before = await read($, objective)

    if (request.task && !request.pending && before?.status === 'active' && isObjectiveFromBefore) {
      // A new task, and the objective is what was left of a run that ended: it waits, and does not mix with it.
      paused = before.text
      await changeObjective($, o => (o?.status === 'active' ? { ...o, status: 'paused' as const } : o))
      await note($, 'objective', paused, 'stopped', m.objective.status.paused)
    }

    if (request.pending) {
      const previous = await read($, objective)

      if (previous && previous.status !== 'completed') {
        return { text: m.autonomous.pendingHasObjective }
      }

      created = m.autonomous.pendingObjective(request.task)

      if (created.length > MAX_OBJECTIVE) {
        return { text: m.objective.tooLong }
      }

      await changeObjective($, () => ({ text: created, status: 'active' as const, evidence: [] }))
      isObjectiveFromBefore = false
      await note($, 'objective', created, 'done', m.objective.status.active)
      await recordObjective($, 'created')
    }

    const currentObjective = await read($, objective)

    if (!request.task && currentObjective?.status !== 'active') {
      return { text: m.autonomous.noTask }
    }

    personAsked()
    const startedAt = await $.clock.now()
    subagentTokens = 0
    await update($, gates, list => list.map(g => ({ ...g, failures: 0, fingerprint: null })))
    const list = await read($, gates)
    const baseline =
      list.length > 0 && currentObjective?.status !== 'active'
        ? await runGate($, { cwd: await $.session.cwd(), only_fingerprint: true })
            .then(r => r.fingerprint)
            .catch(() => null)
        : null
    await update($, autonomous, () => ({
      phase: 'waiting' as const,
      startedAt,
      rounds: 0,
      turns: 0,
      tokens: 0,
      limits: request.limits,
      reason: '',
      baseline,
    }))
    await note($, 'autonomous', request.task || currentObjective?.text || '', 'running')
    redraw?.cancel()
    redraw = $.clock.every(REDRAW, () => $.ui.invalidate('ui.render'))
    void $.ui.open({ id: PANE, title: 'Prime' })
    const text = initialText(m, request.task, currentObjective, await read($, gates), request.pending)
    // In a timer: inside command.run the engine refuses prompt.submit, which would wait for this command to end.
    $.clock.after(0, () => void send($, text).catch(error => stop($, 'error', messageOf(error))))
    const { rounds, turns, minutes, tokens } = request.limits

    const started = m.autonomous.started(rounds, turns, minutes, tokens)

    return { text: [paused && m.autonomous.pausedBefore(paused), created && m.autonomous.pendingStarted(created), started].filter(Boolean).join('\n') }
  })

  on('command.run', { command: 'refine' }, async ($, e) => {
    if (!isFromUser(e.origin)) {
      return { text: m.userOnly }
    }

    await restore($)
    personAsked()
    const text = m.prompt.refine(e.args.trim())
    $.clock.after(0, () => void $.prompt.submit({ text }).catch(error => $.ui.toast(`refine: ${messageOf(error)}`)))

    return { text: m.prime.refining }
  })

  on('command.run', { command: 'prime' }, async ($, e) => {
    const [action = '', ...rest] = e.args.trim().split(/\s+/)

    if (action === 'language') {
      return { text: await languageCommand($, rest.join(' ')) }
    }

    if (action === 'tokens') {
      return { text: await tokensCommand($, rest.join(' '), isFromUser(e.origin)) }
    }

    if (action === 'metrics') {
      return { text: await metricsCommand($, rest.join(' '), isFromUser(e.origin)) }
    }

    if (action === 'line') {
      isLineHidden = false
      await closeLine($, !isLineClosed)

      return { text: isLineClosed ? m.band.closed : m.band.back }
    }

    if (action === 'reset') {
      await shutDownRepl($, await $.session.id())
      await setPending($, 0, [])

      return { text: m.prime.reset }
    }

    await restore($)
    await $.ui.open({ id: PANE, title: 'Prime' })

    return { text: await showAll($) }
  })

  on('prompt.submit', async ($, e, next) => {
    if (e.origin?.kind !== 'plugin') {
      messages += 1
    }

    // A conversation picked in /resume has no session.start: it begins here, or in the first command.
    await restore($)

    if (isFromUser(e.origin)) {
      personAsked()
      await turnPage($)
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
    if (e.agentId === undefined) {
      model = e.model
    }

    if (!(await mayAskModel($))) {
      const answer = m.tokens.stopped
      yield { kind: 'text', index: 0, text: answer }
      yield { kind: 'stop', stopReason: 'end_turn', usage: null }

      return { turnId: e.turnId, index: e.index, answer, toolUses: [], stopReason: 'end_turn', usage: null }
    }

    const response = yield* next(e)
    // The first response of a turn writes to the cache again whatever expired: it is the same context.
    const isRepeated = e.agentId === undefined && e.index === 0
    const again = isRepeated ? (response.usage?.cache_creation_input_tokens ?? 0) : 0
    await spend($, newTokens(response.usage ?? undefined) - again)

    if (e.agentId === undefined && response.stopReason !== null) {
      if (responses.turn !== e.turnId) {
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

    if ((await read($, budget))?.limit != null) {
      await saveBudget($)
    }

    if (e.agentId !== undefined) {
      // The subagents of a flow have the limits of the flow.
      if (!(await read($, flow))?.agents.includes(e.agentId)) {
        subagentTokens += newTokens(e.usage)
      }

      return result
    }

    inTurn = false

    if (e.reason !== 'answer') {
      await settleLost($, x => x.kind === 'python')
    }

    if (cells.length > 0) {
      const text = turnText(m, cells)
      cells = []
      await place($, { kind: 'turn', text })
      // A closed line was there only because of these cells.
      $.ui.invalidate('ui.render')
    }

    void watchProcesses($).catch(error => $.ui.toast(m.prime.cannotWatch(messageOf(error))))

    if (e.reason === 'answer') {
      const turns = responses.turn === e.turnId ? responses.total : 0
      const again = repeated.turn === e.turnId ? repeated.tokens : 0
      const tokens = Math.max(0, newTokens(e.usage) - again) + subagentTokens
      subagentTokens = 0
      // No await: the gates can take minutes and must not hold the end of the turn.
      void afterTurn($, turns, tokens).catch(error => stop($, 'error', messageOf(error)))
    } else {
      const why = e.reason === 'aborted' ? 'interrupted' : 'turnError'
      await stop($, why, m.reasons[why])
    }

    return result
  })

  on('session.stop', async ($, e, next) => {
    await stop($, 'pressedStop', m.reasons.pressedStop)
    detach($, stopFlow($, m.reasons.pressedStop))

    return next(e)
  })

  on('session.end', async ($, e, next) => {
    await Promise.allSettled([
      shutDownRepl($, e.sessionId),
      stop($, 'sessionEnded', m.reasons.sessionEnded),
      interruptFlow($),
    ])
    // What has just ended is still being written.
    await inMetricOrder(async () => undefined)

    return next(e)
  })

  on('ui.render', { component: 'AbovePrompt' }, async ($, e, next) => {
    const isOn = isAutonomousOn(await read($, autonomous))
    const commands = await read($, background)
    const f = await read($, flow)
    const o = await read($, objective)
    // A Python cell is not here: it is part of the answer, and the line would come and go with each one.
    const isWorking = isOn || commands.length > 0 || (await read($, running)) !== null || f?.view.status === 'running'
    // Only what is still open: a closed objective or a finished run has nothing more to say.
    const isOpen = isWorking || isActive(f) || o?.status === 'active' || o?.status === 'paused'

    if (e.props.hasSurvey || !isOpen || (isLineClosed && (isLineHidden || !isWorking))) {
      return next(e)
    }

    const ui = $.ui.resolve(e)
    const { Box, Button, Text } = ui
    const a = await read($, autonomous)
    const activity = await read($, log)
    const text = bandText(m, o, await read($, gates), a, f, activity, commands, await read($, budget))

    return (
      <Box gap={1}>
        {brand(ui)}
        <Box flexShrink={1}>
          <Text dimColor={!isWorking} wrap="truncate-end">
            {text}
          </Text>
        </Box>
        <Button key="panel" label={m.band.panel} onPress={async () => void (await $.ui.open({ id: PANE, title: 'Prime' }))} />
        {isOn && <Button key="stop" label={m.autonomous.stop} onPress={async () => void (await stop($, 'asked', m.reasons.asked))} />}
        <Button
          key="close"
          role="dismiss"
          label={m.band.close}
          onPress={async () => {
            // Otherwise it would not go away: it stays while Prime is working.
            isLineHidden = isWorking
            await closeLine($, true)
            $.ui.toast(isWorking ? m.band.hidden : m.band.closed)
          }}
        />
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
      budget: await read($, budget),
      flow: await read($, flow),
      log: await read($, log),
      background: await read($, background),
      now: await $.clock.now(),
    }

    return e.props.placement === 'widget'
      ? widget(m, ui, status)
      : panel(m, ui, status, {
          runGates: () => runGatesNow($),
          stop: async () => void (await stop($, 'asked', m.reasons.asked)),
          stopFlow: async () => void (await stopFlow($, m.reasons.asked)),
        })
  })

  on('ui.render', { component: 'Placed' }, async ($, e, next) => {
    const found = e.props.plugin === 'prime' ? (await read($, cards)).find(c => c.id === e.props.id) : undefined

    return found ? card(m, $.ui.resolve(e), found.body) : next(e)
  })

  on('ui.render', { component: 'ToolUse', props: { tool: 'mcp__prime__python' } }, async ($, e, next) => {
    const row = await next(e)
    const { title } = (e.props.input ?? {}) as { title?: unknown }
    const line = [
      typeof title === 'string' && short(title),
      !e.props.isRunning && !e.props.isErrored && cellLine(m, e.props.output),
    ]
      .filter(Boolean)
      .join(' · ')

    return line ? underPython($.ui.resolve(e), row, line) : row
  })

  on('ui.render', { component: 'CommandOutput', props: { command: 'flow' } }, async ($, e, next) => {
    const a = await read($, approval)

    if (!a || !isRefusal(e.props.text, a)) {
      return next(e)
    }

    return approvalCard(m, $.ui.resolve(e), a, {
      approve: () => approveShown($, a.shown),
      refuse: () => answerApproval($, a.shown, '', m.approval.refused(a.request), false),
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
            {m.menu.gate} <Text dimColor>{m.menu.gateHint}</Text>
          </Button>
        )}
        {text !== '' && (
          <Button key="objective" onPress={() => fillPrompt($, `/objective ${text}`)}>
            {m.menu.objective} <Text dimColor>{m.menu.objectiveHint}</Text>
          </Button>
        )}
      </Box>
    )
  })
}
