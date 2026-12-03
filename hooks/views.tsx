/** What the mod draws. It only uses elements that every surface has: the app paints them its own way. */

import type { ElementTable, RenderElement } from 'claude-code'

import type { Messages } from './languages'
import type { Activity, Approval, Autonomous, Budget, CardBody, Flow, Gate, Objective } from '../types'
import { RETRIES, activityText, budgetText, doing, flowTitle, isActive, mark, progress, steps, tightest, usage } from './rules'

const BRAND = '#8b5cf6'
/** Rows of what Prime did in the panel. */
const MAX_SHOWN = 8

type Ui = Pick<ElementTable, 'Box' | 'Button' | 'Code' | 'Progress' | 'Text'>
type Press = () => Promise<void>

export type Status = {
  objective: Objective | null
  gates: readonly Gate[]
  /** The command of the gate that is running now. */
  running: string | null
  autonomous: Autonomous | null
  budget: Budget | null
  flow: Flow | null
  log: readonly Activity[]
  /** The commands that are still running. */
  background: readonly string[]
  now: number
}

const RESULT_MARKS = { running: '▶', done: '✓', failed: '✗', stopped: '■' } as const
const MARK_COLORS = { '■': 'inactive', '✓': 'success', '✗': 'error', '▶': BRAND, '·': 'inactive' } as const

/** Never shrinks: a long text beside it is what gets cut. */
export function brand({ Box, Text }: Ui): RenderElement {
  return (
    <Box flexShrink={0}>
      <Text weight="semibold">
        <Text color={BRAND}>◆</Text> Prime
      </Text>
    </Box>
  )
}

function limitBar({ Box, Text }: Ui, limit: { name: string; used: number; text: string }): RenderElement {
  return (
    <Box flexDirection="row" gap={1} alignItems="center">
      <Box width={8}>
        <Text>{limit.name}</Text>
      </Box>
      <Box flexGrow={1} height={1} backgroundColor="subtle">
        <Box width={`${limit.used}%`} height={1} backgroundColor={limit.used >= 90 ? 'warning' : BRAND} />
      </Box>
      <Box width={12} justifyContent="flex-end">
        <Text dimColor tabular>
          {limit.text}
        </Text>
      </Box>
    </Box>
  )
}

/** The small form of the pane: what reads at a glance, and nothing to click. */
export function widget(m: Messages, ui: Ui, { objective, gates, autonomous: a, flow, log, now }: Status): RenderElement {
  const { Box, Text } = ui
  const isOn = a !== null && a.phase !== 'stopped'
  const passed = gates.filter(g => g.passed === true).length
  const latest = doing(log) ?? log.at(-1)
  const line = [
    isOn && m.widget.round(a.rounds, a.limits.rounds),
    gates.length > 0 && m.widget.gates(passed, gates.length),
    isActive(flow) && m.widget.flow(flow.view.status),
  ].filter(Boolean)

  return (
    <Box flexDirection="column">
      {brand(ui)}
      <Text wrap="truncate-end" dimColor={!objective}>
        {objective ? `${objective.status === 'completed' ? '✓ ' : ''}${objective.text.replace(/\s+/g, ' ')}` : m.objective.none}
      </Text>
      {line.length > 0 && <Text dimColor>{line.join(' · ')}</Text>}
      {latest && (
        <Text dimColor wrap="truncate-end">
          {`${RESULT_MARKS[latest.result]} ${plain(activityText(m, latest))}`}
        </Text>
      )}
      {isOn && limitBar(ui, tightest(m, a, now))}
    </Box>
  )
}

export function panel(
  m: Messages,
  ui: Ui,
  { objective, gates, running, autonomous: a, budget, flow, log, background, now }: Status,
  press: { runGates: Press; stop: Press; stopFlow: Press },
): RenderElement {
  const { Box, Button, Code, Progress, Text } = ui
  const isOn = a !== null && a.phase !== 'stopped'
  const header = (title: string, button?: RenderElement | false) => (
    <Box flexDirection="row" justifyContent="space-between" alignItems="center">
      <Text weight="semibold">{title}</Text>
      {button}
    </Box>
  )

  return (
    <Box flexDirection="column" gap={1}>
      <Box flexDirection="column">
        <Text dimColor size="footnote">
          {objective ? m.objective.titleWith(objective.status) : m.objective.title}
        </Text>
        {objective ? (
          <Text size="heading" weight="semibold">
            {objective.text}
          </Text>
        ) : (
          <Text dimColor>{m.objective.noneHint}</Text>
        )}
        {(objective?.evidence ?? []).map(x => proof(ui, x))}
      </Box>

      <Box flexDirection="column">
        {header(m.activity.title)}
        {log.length === 0 && background.length === 0 && <Text dimColor>{m.activity.none}</Text>}
        {background.map(command => activityRow(ui, '▶', '', `${m.activity.kinds.command}: ${command}`, m.activity.running))}
        {log
          .slice(-MAX_SHOWN)
          .reverse()
          .map(x =>
            activityRow(
              ui,
              RESULT_MARKS[x.result],
              time(x.at),
              `${m.activity.kinds[x.kind]}: ${x.what}`,
              x.result === 'running' ? m.activity.running : x.detail,
            ),
          )}
      </Box>

      <Box flexDirection="column">
        {header(m.gates.title, gates.length > 0 && running === null && <Button key="run-gates" label={m.gates.run} onPress={press.runGates} />)}
        {gates.length === 0 && <Text dimColor>{m.gates.noneHint}</Text>}
        {gates.map(g => {
          const sign = g.command === running ? '▶' : mark(g)

          return (
            <Box flexDirection="column">
              <Box flexDirection="row" gap={1}>
                <Text color={MARK_COLORS[sign]}>{sign}</Text>
                <Box flexGrow={1} flexShrink={1}>
                  <Text mono>{g.command}</Text>
                </Box>
                {g.command === running && <Text dimColor>{m.gates.running}</Text>}
                {g.command !== running && g.failures > 0 && <Text dimColor>{m.gates.failure(g.failures, RETRIES + 1)}</Text>}
              </Box>
              {g.passed === false && g.output !== '' && <Code source={plain(g.output)} />}
            </Box>
          )
        })}
      </Box>

      <Box flexDirection="column">
        {header(m.autonomous.title, isOn && <Button key="stop" label={m.autonomous.stop} onPress={press.stop} />)}
        <Text dimColor>{isOn ? m.autonomous.phase[a.phase] : progress(m, a)}</Text>
        {a && usage(m, a, now).map(limit => isOn && limitBar(ui, limit))}
      </Box>

      <Box flexDirection="column">
        {header(m.tokens.title)}
        {budget && budget.limit !== null ? (
          limitBar(ui, {
            name: m.autonomous.limits.tokens,
            used: Math.min(100, Math.round((100 * budget.used) / budget.limit)),
            text: budgetText(m, budget),
          })
        ) : (
          <Text dimColor>{budget ? budgetText(m, budget) : m.tokens.notAsked}</Text>
        )}
      </Box>

      <Box flexDirection="column">
        {header(m.flow.title, isActive(flow) && <Button key="stop-flow" label={m.flow.stop} onPress={press.stopFlow} />)}
        <Text dimColor={!isActive(flow)}>{flow ? flowTitle(m, flow.view) : m.flow.noneHint}</Text>
        {isActive(flow) && (
          <Progress
            label={flow.view.flow}
            value={flow.view.steps.filter(s => s.progress === 'done').length}
            max={flow.view.steps.length}
            valueText={m.flow.steps(flow.view.steps.filter(s => s.progress === 'done').length, flow.view.steps.length)}
            color={BRAND}
          />
        )}
        {(flow ? steps(m, flow.view) : []).map(line => (
          <Text>{line}</Text>
        ))}
      </Box>
    </Box>
  )
}

/** The hour and the minute, in the time of the person. */
function time(at: number): string {
  const date = new Date(at)

  return [date.getHours(), date.getMinutes()].map(n => String(n).padStart(2, '0')).join(':')
}

function activityRow({ Box, Text }: Ui, sign: keyof typeof MARK_COLORS, at: string, what: string, detail: string): RenderElement {
  return (
    <Box flexDirection="row" gap={1}>
      <Text color={MARK_COLORS[sign]}>{sign}</Text>
      {at !== '' && (
        <Text dimColor tabular>
          {at}
        </Text>
      )}
      <Box flexDirection="column" flexShrink={1}>
        <Text>{plain(what)}</Text>
        {detail !== '' && (
          <Text dimColor size="footnote">
            {plain(detail)}
          </Text>
        )}
      </Box>
    </Box>
  )
}

function proof({ Box, Text }: Ui, x: { requirement: string; proof: string }): RenderElement {
  return (
    <Box flexDirection="row" gap={1}>
      <Text color="success">✓</Text>
      <Box flexDirection="column" flexShrink={1}>
        <Text>{x.requirement}</Text>
        <Text dimColor size="footnote">
          {x.proof}
        </Text>
      </Box>
    </Box>
  )
}

/** A row of the mod in the conversation. */
export function card(m: Messages, ui: Ui, body: CardBody): RenderElement {
  const { Box, Text } = ui

  if (body.kind === 'waiting') {
    return (
      <Box flexDirection="row" gap={1}>
        {brand(ui)}
        <Text>{m.card.waitingFor}</Text>
        <Box flexShrink={1}>
          <Text mono wrap="truncate-end">
            {body.what.replace(/\s+/g, ' ')}
          </Text>
        </Box>
        <Text dimColor>{body.detail}</Text>
      </Box>
    )
  }

  if (body.kind === 'turn') {
    return (
      <Box flexDirection="row" gap={1}>
        {brand(ui)}
        <Box flexShrink={1}>
          <Text dimColor wrap="truncate-end">
            {plain(body.text)}
          </Text>
        </Box>
      </Box>
    )
  }

  if (body.kind === 'closed') {
    return (
      <Box flexDirection="column" gap={1} borderStyle="round" borderColor={BRAND} paddingX={2}>
        <Box flexDirection="row" gap={1}>
          {brand(ui)}
          <Text>{m.objective.closed}</Text>
        </Box>
        <Text size="heading" weight="semibold">
          {body.objective}
        </Text>
        <Box flexDirection="column">{body.evidence.map(x => proof(ui, x))}</Box>
        <Text size="footnote" dimColor>
          {body.detail}
        </Text>
      </Box>
    )
  }

  const passed = body.gates.filter(g => g.result === 'passed').length
  const signs = { passed: '✓', failed: '✗', 'not run': '·' } as const

  return (
    <Box flexDirection="column" borderStyle="round" paddingX={2}>
      <Box flexDirection="row" gap={1}>
        {brand(ui)}
        <Box flexGrow={1}>
          <Text>{m.card.gates(passed, body.gates.length)}</Text>
        </Box>
        <Text dimColor>{body.round === 0 ? m.card.firstCheck : m.card.round(body.round, body.rounds)}</Text>
      </Box>
      {body.gates.map(g => (
        <Box flexDirection="row" gap={1}>
          <Text color={MARK_COLORS[signs[g.result]]}>{signs[g.result]}</Text>
          <Text mono dimColor={g.result === 'not run'}>
            {g.command}
          </Text>
          <Box flexShrink={1}>
            <Text dimColor wrap="truncate-end">
              {g.result === 'not run' ? m.card.didNotRun : plain(g.detail)}
            </Text>
          </Box>
        </Box>
      ))}
      <Text size="footnote" dimColor>
        {body.outcome}
      </Text>
    </Box>
  )
}

/** The line under the row of a Python cell. */
export function underPython(ui: Ui, row: RenderElement, line: string): RenderElement {
  const { Box, Text } = ui

  return (
    <Box flexDirection="column">
      {row}
      <Box flexDirection="row" gap={1}>
        {brand(ui)}
        <Box flexShrink={1}>
          <Text dimColor wrap="truncate-end">
            {plain(line)}
          </Text>
        </Box>
      </Box>
    </Box>
  )
}

const CHANGE_COLORS = { new: 'success', changed: 'warning', removed: 'error', same: 'inactive' } as const

/** The request to approve a flow of the project, in the place of the output of /flow run. */
export function approvalCard(m: Messages, ui: Ui, a: Approval, press: { approve: Press; refuse: Press }): RenderElement {
  const { Box, Button, Code, Text } = ui
  const isNew = a.files.every(f => f.change === 'new')
  const hasPython = a.files.some(f => f.name.endsWith('.py'))

  return (
    <Box flexDirection="column" gap={1} borderStyle="round" paddingX={2}>
      {brand(ui)}
      <Box flexDirection="column">
        <Text size="heading" weight="semibold">{m.approval.title(a.flow)}</Text>
        <Text>
          {isNew ? m.approval.isNew : m.approval.isChanged}
        </Text>
        {a.request !== a.flow && <Text mono>{`/flow run ${a.request}`}</Text>}
        {hasPython && <Text color="warning">{m.approval.python}</Text>}
        <Text dimColor size="footnote">
          {a.folder}
        </Text>
      </Box>

      <Box flexDirection="column">
        <Text weight="semibold">{m.approval.steps}</Text>
        {a.steps.map(s => (
          <Box flexDirection="row" gap={1}>
            <Text weight="medium">{s.id}</Text>
            <Text color={s.python ? 'warning' : undefined} dimColor={!s.python}>
              {s.work}
            </Text>
            {s.next !== '' && <Text dimColor>{`→ ${s.next}`}</Text>}
          </Box>
        ))}
      </Box>

      <Box flexDirection="column">
        <Text weight="semibold">{m.approval.files}</Text>
        {a.files.map(f => (
          <Box flexDirection="column">
            <Box flexDirection="row" gap={1}>
              <Text mono>{f.name}</Text>
              <Text color={CHANGE_COLORS[f.change]}>{m.flow.change[f.change]}</Text>
            </Box>
            {f.diff !== '' && <Code source={f.diff} format="diff" path={f.name} />}
          </Box>
        ))}
      </Box>

      {a.hidden.length > 0 && (
        <Text color="warning">
          {m.approval.hidden(a.hidden.join(', '), a.flow)}
        </Text>
      )}
      {a.answer !== '' && <Text>{a.answer}</Text>}
      {a.answer === '' && (
        <Box flexDirection="row" gap={1}>
          {a.hidden.length === 0 && <Button key="approve" variant="primary" label={m.approval.approve} onPress={press.approve} />}
          <Button key="refuse" variant="secondary" label={m.approval.refuse} onPress={press.refuse} />
        </Box>
      )}
    </Box>
  )
}

/** Output of a command, without the color codes and other control characters the elements refuse. */
function plain(text: string): string {
  // eslint-disable-next-line no-control-regex
  return text.replace(/\u001b\[[0-9;?]*[ -/]*[@-~]/g, '').replace(/[\u0000-\u0008\u000b-\u001f\u007f-\u009f]/g, '')
}
