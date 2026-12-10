import type { Messages } from './languages'
import type { Activity, Approval, Autonomous, Budget, Card, CardBody, Flow, Gate, Limits, MetricsGroup, MetricsReport, Notice, Objective, StopWhy, View } from '../types'

export const LIMITS: Limits = { rounds: 3, turns: 12, minutes: 30, tokens: 80_000 }
/** The limits of `/autonomous --pending`, which works through a list of items instead of one task. */
export const PENDING_LIMITS: Limits = { rounds: 10, turns: 60, minutes: 120, tokens: 400_000 }
/** Amounts offered when the limit of the session is reached, next to no limit and to an amount that is typed. */
export const TOKEN_CHOICES = [200_000, 500_000, 1_000_000] as const
const MIN_TOKENS = 1000
const MAX_TOKENS = 1_000_000_000
export const RETRIES = 3
export const GATE_MINUTES = 5
const MAX_GATE_MINUTES = 120
/** Characters of what an activity says it is about. */
const MAX_WHAT = 120
/** Versions, each with each model, that `/prime metrics` shows. */
const MAX_GROUPS = 6
export const MAX_OBJECTIVE = 4000
/** Evidence longer than this does not go in the copy of a session: every session shares one file of 4 MiB. */
const MAX_EVIDENCE = 20_000

export const INSTRUCTIONS = `# Prime mode (a mod the user installed)
- \`mcp__prime__python\` is a persistent Python REPL: variables, imports and functions stay between calls. Use it for broad searches, large logs or JSON, and for crossing many files: keep the data in a variable and print only the conclusion. Reading, editing or a simple command stays in the normal tools.
- Inside it, \`p = bash("command")\` runs in the background; then use \`p.code\`, \`p.output\`, \`p.wait(seconds)\` and \`p.stop()\`. If it ends before you have seen the result, a notice arrives by itself when your turn is over: do not poll in a loop. Start a server, or anything else that never ends, with \`bash("command", notify=False)\`. Subagents get no notice and must use \`p.wait()\`.
- Python orchestrates; the project runs in its own environment (cargo, pnpm, uv). Do not install dependencies in the REPL just to import the project.
- Only the user creates the objective, with /objective. \`mcp__prime__objective\` shows the objective and the gates, and closes it. Close it only after checking the current state against each requirement, with proof you ran now. Partial progress, the memory of an old test or an exhausted limit is not completion.
- Gates are the user's commands that say whether the work is done. Never weaken a test, a lint or the gate itself to make it pass.
- A flow (/flow) runs subagents in steps, in the background. Only the user starts, stops and resumes it. The result arrives by itself: do not poll. \`mcp__prime__deliver\` is only for the subagents of the flow.
- Write for the user, the evidence of the objective included, in the language they use. When they ask to change the language of Prime itself, call \`mcp__prime__language\`.`

export type Request = { task: string; limits: Limits; pending: boolean } | { error: string }

/**
 * Reads `/autonomous [--pending] [--rounds N] [--turns N] [--minutes N] [--tokens N] [task]`. With `--pending`, the
 * task says where the pending items are, and the limits not given are those of `PENDING_LIMITS`.
 */
export function parseRequest(m: Messages, text: string): Request {
  const given: Partial<Limits> = {}
  let pending = false
  let rest = text.trim()

  for (;;) {
    const flag = /^--pending(?:\s+|$)/.exec(rest)

    if (flag) {
      pending = true
      rest = rest.slice(flag[0].length)
      continue
    }

    const option = /^--(\S+)\s*(\S*)\s*/.exec(rest)

    if (!option) {
      return { task: rest, limits: { ...(pending ? PENDING_LIMITS : LIMITS), ...given }, pending }
    }

    const [chunk, name = '', value = ''] = option

    if (name !== 'rounds' && name !== 'turns' && name !== 'minutes' && name !== 'tokens') {
      return { error: m.autonomous.unknownOption(name) }
    }

    if (!/^[1-9]\d{0,8}$/.test(value)) {
      return { error: m.autonomous.badNumber(name) }
    }

    given[name] = Number(value)
    rest = rest.slice(chunk.length)
  }
}

/** Reads an amount as a person types it: 300000, 300.000, 300k, 300 mil, 1.5M. null when it is not one. */
export function parseTokens(text: string): number | null {
  const typed = text.trim().toLowerCase().replace(/\s*tokens?$/, '')
  const unit = /^(\d+(?:[.,]\d+)?)\s*(?:(k|mil|thousand)|(?:m|mi|million|millions|milhão|milhões|millón|millones))$/.exec(typed)
  let amount = NaN

  if (unit) {
    amount = Math.round(Number((unit[1] ?? '').replace(',', '.')) * (unit[2] ? 1000 : 1_000_000))
  } else if (/^(\d+|\d{1,3}([., ]\d{3})+)$/.test(typed)) {
    amount = Number(typed.replace(/\D/g, ''))
  }

  return amount >= MIN_TOKENS && amount <= MAX_TOKENS ? amount : null
}

/** Reads what was saved of the tokens of a session, which may be damaged. null when the person has to be asked. */
export function openedBudget(saved: unknown): Budget | null {
  if (!isRecord(saved) || saved.format !== 1) {
    return null
  }

  const { limit, used } = saved
  const isAmount = (x: unknown): x is number => typeof x === 'number' && Number.isSafeInteger(x) && x >= 0

  return isAmount(used) && (limit === null || isAmount(limit)) ? { limit, used } : null
}

export function budgetText(m: Messages, b: Budget): string {
  return b.limit === null ? m.tokens.unlimited(shortNumber(b.used)) : m.of(shortNumber(b.used), shortNumber(b.limit))
}

/** Reads `/gate [--minutes N] <command>`. Any other option belongs to the command. */
export function parseGate(m: Messages, text: string): { command: string; minutes?: number } | { error: string } {
  const option = /^--minutes(?:\s+(\S+))?\s*/.exec(text)

  if (!option) {
    return { command: text }
  }

  const minutes = /^\d{1,3}$/.test(option[1] ?? '') ? Number(option[1]) : 0
  const command = text.slice(option[0].length)

  if (minutes < 1 || minutes > MAX_GATE_MINUTES) {
    return { error: m.gates.badMinutes(MAX_GATE_MINUTES) }
  }

  return command ? { command, minutes } : { error: m.gates.noCommand }
}

/**
 * What is kept of a session for when it opens again in another process. Autonomous mode is not here, and it
 * must not be: opening a session starts nothing. The output of a gate may have a secret, so it is not here either.
 */
export type SavedSession = {
  format: 1
  /** When it was saved, to leave out the oldest ones. */
  at: number
  objective: Objective | null
  gates: Pick<Gate, 'command' | 'minutes' | 'passed'>[]
}

/** Nothing when there is nothing to keep. `checking` is the gate that is running: its last result no longer counts. */
export function savedSession(
  objective: Objective | null,
  gates: readonly Gate[],
  checking: string | null,
  at: number,
): SavedSession | null {
  if (!objective && gates.length === 0) {
    return null
  }

  const isLong = objective !== null && JSON.stringify(objective.evidence).length > MAX_EVIDENCE

  return {
    format: 1,
    at,
    objective: isLong ? { ...objective, evidence: [] } : objective,
    gates: gates.map(({ command, minutes, passed }) => ({
      command,
      ...(minutes === undefined ? {} : { minutes }),
      passed: command === checking ? null : passed,
    })),
  }
}

/**
 * Reads what was saved, which may be from another version or damaged: what is not exactly as `/objective` and
 * `/gate` would have left it stays out. A gate comes back without the digest of the files, so it runs again.
 */
export function openedSession(saved: unknown): { objective: Objective | null; gates: Gate[] } {
  if (!isRecord(saved) || saved.format !== 1) {
    return { objective: null, gates: [] }
  }

  const gates = new Map<string, Gate>()

  for (const gate of Array.isArray(saved.gates) ? saved.gates.map(openedGate) : []) {
    if (gate && !gates.has(gate.command)) {
      gates.set(gate.command, gate)
    }
  }

  return { objective: openedObjective(saved.objective), gates: [...gates.values()] }
}

function openedObjective(saved: unknown): Objective | null {
  if (!isRecord(saved)) {
    return null
  }

  const { text, status, evidence } = saved
  const isStatus = status === 'active' || status === 'paused' || status === 'completed'

  if (!isText(text) || text.length > MAX_OBJECTIVE || !isStatus || !Array.isArray(evidence)) {
    return null
  }

  return {
    text,
    status,
    evidence: evidence.flatMap(x =>
      isRecord(x) && isText(x.requirement) && isText(x.proof) ? [{ requirement: x.requirement, proof: x.proof }] : [],
    ),
  }
}

function openedGate(saved: unknown): Gate | null {
  if (!isRecord(saved)) {
    return null
  }

  const { command, minutes, passed } = saved
  const isMinutes =
    minutes === undefined ||
    (typeof minutes === 'number' && Number.isInteger(minutes) && minutes >= 1 && minutes <= MAX_GATE_MINUTES)

  if (!isText(command) || !isMinutes || (passed !== null && typeof passed !== 'boolean')) {
    return null
  }

  return { command, ...(minutes === undefined ? {} : { minutes }), passed, failures: 0, output: '', fingerprint: null }
}

function isRecord(x: unknown): x is Record<string, unknown> {
  return typeof x === 'object' && x !== null && !Array.isArray(x)
}

function isText(x: unknown): x is string {
  return typeof x === 'string' && x.trim() !== ''
}

export function exhaustedLimit(m: Messages, a: Autonomous, now: number): { why: StopWhy; text: string } | null {
  if (a.rounds >= a.limits.rounds) {
    return { why: 'rounds', text: m.reasons.rounds(a.limits.rounds) }
  }

  if (a.turns >= a.limits.turns) {
    return { why: 'turns', text: m.reasons.turns(a.turns, a.limits.turns) }
  }

  if (a.tokens >= a.limits.tokens) {
    return { why: 'tokens', text: m.reasons.tokens(a.tokens, a.limits.tokens) }
  }

  if (now - a.startedAt >= a.limits.minutes * 60_000) {
    return { why: 'minutes', text: m.reasons.minutes(a.limits.minutes) }
  }

  return null
}

export function initialText(
  m: Messages,
  task: string,
  objective: Objective | null,
  gates: readonly Gate[],
  pending = false,
): string {
  return [
    m.prompt.started,
    pending ? m.prompt.pending(task) : task && m.prompt.task(task),
    objectiveText(m, objective),
    gates.length > 0 && m.prompt.gates(gates.map(g => `- ${g.command}`).join('\n')),
    m.prompt.noHuman,
  ]
    .filter(Boolean)
    .join('\n\n')
}

export function continueText(
  m: Messages,
  objective: Objective | null,
  failed: Gate | undefined,
  a: Autonomous,
  isBackgroundBusy: boolean,
  isUnchanged = false,
): string {
  return [
    m.prompt.continuation(a.rounds, a.limits.rounds),
    failed ? m.prompt.gateFailed(failed, RETRIES + 1) : isUnchanged ? m.prompt.passedBefore : m.prompt.goOn,
    isBackgroundBusy && m.prompt.background,
    objectiveText(m, objective),
    m.prompt.noHuman,
  ]
    .filter(Boolean)
    .join('\n\n')
}

export function noticesText(m: Messages, notices: readonly Notice[]): string {
  return [
    m.prompt.commandEnded,
    ...notices.map(n => m.prompt.notice(n.command, n.code, n.seconds, n.file, n.output.trimEnd() || m.noOutput)),
    m.prompt.afterNotice,
  ].join('\n\n')
}

function objectiveText(m: Messages, objective: Objective | null): string {
  return objective?.status === 'active' ? m.prompt.objective(objective.text) : ''
}

export function mark(g: Gate): '✓' | '✗' | '·' {
  return g.passed === null ? '·' : g.passed ? '✓' : '✗'
}

function gateLine(m: Messages, g: Gate, i: number): string {
  return `${i + 1}. ${mark(g)} ${g.command}${g.minutes ? ` ${m.gates.upTo(g.minutes)}` : ''}`
}

export function summary(
  m: Messages,
  objective: Objective | null,
  gates: readonly Gate[],
  a: Autonomous | null,
  budget: Budget | null,
): string {
  return [
    objective ? m.objective.line(objective.status, objective.text) : `${m.objective.none}.`,
    gates.length > 0 ? `${m.gates.line}\n${gates.map((g, i) => gateLine(m, g, i)).join('\n')}` : m.gates.none,
    m.autonomous.line(progress(m, a)),
    ...(budget ? [m.tokens.line(budgetText(m, budget))] : []),
  ].join('\n')
}

export function progress(m: Messages, a: Autonomous | null): string {
  if (!a) {
    return m.autonomous.off
  }

  if (a.phase === 'stopped') {
    return m.autonomous.stoppedWith(a.reason)
  }

  const { rounds, turns, tokens } = a.limits

  return m.autonomous.progress(
    a.phase,
    { used: a.rounds, limit: rounds },
    { used: a.turns, limit: turns },
    { used: a.tokens, limit: tokens },
  )
}

const MARKS = { waiting: '·', queued: '·', running: '▶', done: '✓', failed: '✗', stopped: '■' } as const

export function steps(m: Messages, view: View): string[] {
  return view.steps.map(s => {
    const items = s.items > 1 ? ` ${m.flow.items(s.done, s.items)}` : ''
    const times = s.times > 1 ? ` ${m.flow.pass(s.times)}` : ''

    return `${MARKS[s.progress]} ${s.id}${items}${times}`
  })
}

export function flowTitle(m: Messages, { flow, status, reason }: View): string {
  return `${flow}: ${m.flow.status[status]}${reason && ` (${reason})`}`
}

export function isActive(f: Flow | null): f is Flow {
  return f?.view.status === 'running' || f?.view.status === 'paused'
}

/** What a cell is about: the title Claude gave it or, without one, its first comment or line of code. */
export function cellTitle(title: unknown, code: unknown): string {
  const lines = (typeof code === 'string' ? code : '').split('\n').map(line => line.trim()).filter(Boolean)
  const line = lines.find(x => !/^(import|from)\s/.test(x)) ?? lines[0] ?? ''
  const text = (typeof title === 'string' && title.trim()) || line.replace(/^#+\s*/, '')

  return short(text)
}

/** One line, of a size that fits a row. */
export function short(text: string): string {
  const line = text.replace(/\s+/g, ' ').trim()

  return line.length > MAX_WHAT ? `${line.slice(0, MAX_WHAT - 1)}…` : line
}

export function activityText(m: Messages, x: Activity): string {
  return [`${m.activity.kinds[x.kind]}: ${x.what}`, x.detail].filter(Boolean).join(' · ')
}

/** The cell or the gate that is running now. The rest has its own place in the line. */
export function doing(log: readonly Activity[]): Activity | undefined {
  return log.filter(x => x.result === 'running' && (x.kind === 'python' || x.kind === 'gate')).at(-1)
}

/** What Prime did in one answer: the titles of its cells, without repeating them. */
export function turnText(m: Messages, cells: readonly { what: string; failed: boolean }[]): string {
  const titles = [...new Set(cells.map(c => c.what).filter(Boolean))]
  const used = m.card.usedPython(cells.length, cells.filter(c => c.failed).length)

  return titles.length > 0 ? `${used}: ${titles.join(' · ')}` : used
}

/** The lines of each answer are many: they never take the place of the other cards. */
export function keepCards(list: readonly Card[], max: number): Card[] {
  const last = (isTurn: boolean) => list.filter(c => (c.body.kind === 'turn') === isTurn).slice(-max)
  const kept = new Set([...last(true), ...last(false)])

  return list.filter(c => kept.has(c))
}

/** What the line above the prompt says next to the name of the mod. */
export function bandText(
  m: Messages,
  objective: Objective | null,
  gates: readonly Gate[],
  a: Autonomous | null,
  f: Flow | null,
  log: readonly Activity[],
  background: readonly string[],
  budget: Budget | null,
): string {
  // Only a gate: a Python cell is part of the answer, and the answer already shows it.
  const now = log.filter(x => x.result === 'running' && x.kind === 'gate').at(-1)
  const isOn = a !== null && a.phase !== 'stopped'
  const passed = gates.filter(g => g.passed === true).length
  const failed = gates.filter(g => g.passed === false).length
  const parts = [
    now && m.band.now(activityText(m, now)),
    isOn && m.band.autonomous(a.phase, a.rounds, a.limits.rounds),
    isActive(f) && m.band.flow(flowTitle(m, f.view)),
    gates.length > 0 && m.band.gates(passed, gates.length, failed),
    background.length > 0 && m.band.background(short(background.join(', '))),
    objective && objective.status !== 'completed' && m.band.objective(objective.status, objective.text.replace(/\s+/g, ' ')),
  ].filter(Boolean)

  const tokens = budget && budget.limit !== null ? [m.band.tokens(budgetText(m, budget))] : []

  return [...(parts.length > 0 ? parts : [m.band.ready]), ...tokens].join(' · ')
}

export function shortNumber(n: number): string {
  return n < 1000 ? String(n) : `${Math.round(n / 1000)}k`
}

export function lastLine(text: string): string {
  return text.trimEnd().split('\n').at(-1)?.trim() ?? ''
}

/** How much of each limit is used, in the order the panel shows. */
export function usage(m: Messages, a: Autonomous, now: number): { name: string; used: number; text: string }[] {
  const { limits } = a
  const minutes = Math.min(limits.minutes, Math.floor((now - a.startedAt) / 60_000))
  const bar = (name: string, value: number, limit: number) => ({
    name,
    used: Math.min(100, Math.round((100 * value) / limit)),
    text: m.of(shortNumber(value), shortNumber(limit)),
  })

  return [
    bar(m.autonomous.limits.rounds, a.rounds, limits.rounds),
    bar(m.autonomous.limits.turns, a.turns, limits.turns),
    bar(m.autonomous.limits.minutes, minutes, limits.minutes),
    bar(m.autonomous.limits.tokens, a.tokens, limits.tokens),
  ]
}

/** The limit that is closest to running out. */
export function tightest(m: Messages, a: Autonomous, now: number): { name: string; used: number; text: string } {
  return usage(m, a, now).reduce((most, limit) => (limit.used > most.used ? limit : most))
}

/** The gates run in order and stop at the first that fails: the ones after it did not run. */
export function gatesCard(gates: readonly Gate[], failed: Gate | undefined, a: Autonomous, outcome: string): CardBody {
  const end = failed ? gates.findIndex(g => g.command === failed.command) : gates.length

  return {
    kind: 'gates',
    round: a.rounds,
    rounds: a.limits.rounds,
    gates: gates.map((g, i) => ({
      command: g.command,
      result: i < end ? ('passed' as const) : i === end ? ('failed' as const) : ('not run' as const),
      detail: i === end && failed ? lastLine(failed.output) : '',
    })),
    outcome,
  }
}

export function closedCard(
  m: Messages,
  o: Objective,
  gates: readonly Gate[],
  a: Autonomous | null,
  now: number,
): CardBody {
  return {
    kind: 'closed',
    objective: o.text,
    evidence: o.evidence,
    detail: [
      m.card.gatesPassed(gates.length),
      a && m.card.rounds(a.rounds, a.limits.rounds),
      a && m.card.minutes(Math.max(1, Math.round((now - a.startedAt) / 60_000))),
      a && m.card.tokens(shortNumber(a.tokens)),
    ]
      .filter(Boolean)
      .join(' · '),
  }
}

/**
 * Whether a row of the conversation is the refusal of this flow, in any language: it has the folder in a
 * line and ends with the command that approves. The row of a mod command comes without its arguments.
 */
export function isRefusal(text: string, a: Pick<Approval, 'flow' | 'folder'>): boolean {
  return text.trimEnd().endsWith(`/flow approve ${a.flow}`) && text.includes(`${a.folder}\n`)
}

/** The text of a tool result, in any of the shapes the engine keeps it. */
export function resultText(output: unknown): string {
  if (typeof output === 'string') {
    return output
  }

  if (Array.isArray(output)) {
    return output.map(resultText).filter(Boolean).join('\n')
  }

  if (typeof output === 'object' && output !== null) {
    const { text, content, result } = output as Record<string, unknown>

    return resultText(text ?? content ?? result)
  }

  return ''
}

/** The conclusion of a cell, for the line under its row: the last thing it printed. */
export function cellLine(m: Messages, output: unknown): string {
  const text = resultText(output).trimEnd()
  const file = /\n\[full output: .*\]$/.exec(text)
  const line = lastLine(file ? text.slice(0, file.index) : text)

  return [line === '(no output)' ? '' : line, file && m.cell.fullOutput].filter(Boolean).join(' · ')
}

/** The command a person clicked on, without the `$` of a shell prompt; empty when it is not one line. */
export function clickedCommand(text: string): string {
  const command = text.trim().replace(/^\$\s+/, '')

  return command.includes('\n') ? '' : command
}

/** What `/prime metrics` shows: each version with each model, the one used last first. */
export function metricsText(m: Messages, isOn: boolean, r: MetricsReport): string {
  const groups = r.groups.slice(0, MAX_GROUPS).map(g => metricsGroup(m, g))

  return [
    isOn ? m.metrics.isOn : m.metrics.isOff,
    ...(groups.length > 0 ? [...groups, m.metrics.compare, m.metrics.file(r.events, r.file)] : [m.metrics.empty]),
  ].join('\n\n')
}

function metricsGroup(m: Messages, g: MetricsGroup): string {
  const { objectives, autonomous, gates, flows, python, limit } = g
  const tokens = (n: number | null) => (n === null ? null : m.metrics.tokens(shortNumber(n)))
  const line = (name: string, parts: (string | false | null)[]) => `- ${name}: ${parts.filter(Boolean).join(' · ')}`
  const why = (Object.entries(autonomous.why) as [StopWhy, number][])
    .sort(([, a], [, b]) => b - a)
    .map(([reason, n]) => `${m.metrics.why[reason]} ${n}`)

  return [
    `Prime ${g.version} · ${g.model} · ${m.metrics.sessions(g.sessions)}`,
    objectives.total + objectives.refused > 0 &&
      line(m.metrics.objectives, [
        m.metrics.completed(objectives.completed, objectives.total),
        tokens(objectives.tokens),
        objectives.refused > 0 && m.metrics.refused(objectives.refused),
      ]),
    autonomous.total > 0 &&
      line(m.metrics.autonomous, [
        m.metrics.times(autonomous.total),
        tokens(autonomous.tokens),
        autonomous.rounds !== null && m.metrics.rounds(autonomous.rounds),
        m.metrics.ended(why.join(', ')),
      ]),
    gates.total + gates.skipped + gates.errors > 0 &&
      line(m.metrics.gates, [
        m.metrics.ran(gates.total),
        gates.first > 0 && m.metrics.first(gates.firstPassed, gates.first),
        gates.seconds !== null && m.metrics.seconds(gates.seconds),
        gates.skipped > 0 && m.metrics.skipped(gates.skipped),
        gates.errors > 0 && m.metrics.errors(gates.errors),
      ]),
    flows.total + flows.paused > 0 &&
      line(m.metrics.flows, [
        m.metrics.completed(flows.completed, flows.total),
        flows.failed > 0 && m.metrics.failed(flows.failed),
        flows.paused > 0 && m.metrics.paused(flows.paused),
      ]),
    python.total > 0 &&
      line('Python', [
        m.metrics.times(python.total),
        python.failed > 0 && m.metrics.failed(python.failed),
        python.cut > 0 && m.metrics.cut(python.cut),
      ]),
    limit.reached > 0 && line(m.metrics.limit, [m.metrics.reached(limit.reached, limit.raised)]),
  ]
    .filter(Boolean)
    .join('\n')
}
