/** What the mod draws. It only uses elements that every surface has: the app paints them its own way. */

import type { ElementTable, RenderElement } from 'claude-code'

import type { Approval, Autonomous, CardBody, Flow, Gate, Objective } from '../types'
import { RETRIES, flowTitle, isActive, mark, plural, progress, steps, tightest, usage } from './rules'

const BRAND = '#8b5cf6'

type Ui = Pick<ElementTable, 'Box' | 'Button' | 'Code' | 'Progress' | 'Text'>
type Press = () => Promise<void>

export type Status = {
  objective: Objective | null
  gates: readonly Gate[]
  /** The command of the gate that is running now. */
  running: string | null
  autonomous: Autonomous | null
  flow: Flow | null
  now: number
}

const MARK_COLORS = { '✓': 'success', '✗': 'error', '▶': BRAND, '·': 'inactive' } as const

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
export function widget(ui: Ui, { objective, gates, autonomous: a, flow, now }: Status): RenderElement {
  const { Box, Text } = ui
  const isOn = a !== null && a.phase !== 'stopped'
  const passed = gates.filter(g => g.passed === true).length
  const line = [
    isOn && `round ${a.rounds} of ${a.limits.rounds}`,
    gates.length > 0 && `gates ${passed} of ${gates.length}`,
    isActive(flow) && `flow ${flow.view.status}`,
  ].filter(Boolean)

  return (
    <Box flexDirection="column">
      {brand(ui)}
      <Text wrap="truncate-end" dimColor={!objective}>
        {objective ? `${objective.status === 'completed' ? '✓ ' : ''}${objective.text.replace(/\s+/g, ' ')}` : 'No objective'}
      </Text>
      {line.length > 0 && <Text dimColor>{line.join(' · ')}</Text>}
      {isOn && limitBar(ui, tightest(a, now))}
    </Box>
  )
}

export function panel(
  ui: Ui,
  { objective, gates, running, autonomous: a, flow, now }: Status,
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
          {objective ? `Objective ${objective.status}` : 'Objective'}
        </Text>
        {objective ? (
          <Text size="heading" weight="semibold">
            {objective.text}
          </Text>
        ) : (
          <Text dimColor>None. Set one with /objective.</Text>
        )}
        {(objective?.evidence ?? []).map(x => proof(ui, x))}
      </Box>

      <Box flexDirection="column">
        {header('Gates', gates.length > 0 && running === null && <Button key="run-gates" label="Run" onPress={press.runGates} />)}
        {gates.length === 0 && <Text dimColor>None. Add one with /gate.</Text>}
        {gates.map(g => {
          const sign = g.command === running ? '▶' : mark(g)

          return (
            <Box flexDirection="column">
              <Box flexDirection="row" gap={1}>
                <Text color={MARK_COLORS[sign]}>{sign}</Text>
                <Box flexGrow={1} flexShrink={1}>
                  <Text mono>{g.command}</Text>
                </Box>
                {g.command === running && <Text dimColor>running</Text>}
                {g.command !== running && g.failures > 0 && <Text dimColor>{`failure ${g.failures} of ${RETRIES + 1}`}</Text>}
              </Box>
              {g.passed === false && g.output !== '' && <Code source={plain(g.output)} />}
            </Box>
          )
        })}
      </Box>

      <Box flexDirection="column">
        {header('Autonomous mode', isOn && <Button key="stop" label="Stop" onPress={press.stop} />)}
        <Text dimColor>{isOn ? a.phase : progress(a)}</Text>
        {a && usage(a, now).map(limit => isOn && limitBar(ui, limit))}
      </Box>

      <Box flexDirection="column">
        {header('Flow', isActive(flow) && <Button key="stop-flow" label="Stop the flow" onPress={press.stopFlow} />)}
        <Text dimColor={!isActive(flow)}>{flow ? flowTitle(flow.view) : 'None. List them with /flow.'}</Text>
        {isActive(flow) && (
          <Progress
            label={flow.view.flow}
            value={flow.view.steps.filter(s => s.progress === 'done').length}
            max={flow.view.steps.length}
            valueText={`${flow.view.steps.filter(s => s.progress === 'done').length} of ${plural(flow.view.steps.length, 'step')}`}
            color={BRAND}
          />
        )}
        {(flow ? steps(flow.view) : []).map(line => (
          <Text>{line}</Text>
        ))}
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
export function card(ui: Ui, body: CardBody): RenderElement {
  const { Box, Text } = ui

  if (body.kind === 'waiting') {
    return (
      <Box flexDirection="row" gap={1}>
        {brand(ui)}
        <Text>Waiting for</Text>
        <Box flexShrink={1}>
          <Text mono wrap="truncate-end">
            {body.what.replace(/\s+/g, ' ')}
          </Text>
        </Box>
        <Text dimColor>{body.detail}</Text>
      </Box>
    )
  }

  if (body.kind === 'closed') {
    return (
      <Box flexDirection="column" gap={1} borderStyle="round" borderColor={BRAND} paddingX={2}>
        <Box flexDirection="row" gap={1}>
          {brand(ui)}
          <Text>Objective closed</Text>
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
          <Text>{`Gates: ${passed} of ${body.gates.length} passed`}</Text>
        </Box>
        <Text dimColor>{body.round === 0 ? 'first check' : `round ${body.round} of ${body.rounds}`}</Text>
      </Box>
      {body.gates.map(g => (
        <Box flexDirection="row" gap={1}>
          <Text color={MARK_COLORS[signs[g.result]]}>{signs[g.result]}</Text>
          <Text mono dimColor={g.result === 'not run'}>
            {g.command}
          </Text>
          <Box flexShrink={1}>
            <Text dimColor wrap="truncate-end">
              {g.result === 'not run' ? 'did not run' : plain(g.detail)}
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
export function approvalCard(ui: Ui, a: Approval, press: { approve: Press; refuse: Press }): RenderElement {
  const { Box, Button, Code, Text } = ui
  const isNew = a.files.every(f => f.change === 'new')
  const hasPython = a.files.some(f => f.name.endsWith('.py'))

  return (
    <Box flexDirection="column" gap={1} borderStyle="round" paddingX={2}>
      {brand(ui)}
      <Box flexDirection="column">
        <Text size="heading" weight="semibold">{`This project wants to run the flow ${a.flow}`}</Text>
        <Text>
          {isNew
            ? 'It came with the project, and you have not approved it yet. Nothing ran.'
            : 'It changed since you approved it. Nothing ran.'}
        </Text>
        {a.request !== a.flow && <Text mono>{`/flow run ${a.request}`}</Text>}
        {hasPython && <Text color="warning">Its Python runs on your computer without asking for permission.</Text>}
        <Text dimColor size="footnote">
          {a.folder}
        </Text>
      </Box>

      <Box flexDirection="column">
        <Text weight="semibold">Steps</Text>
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
        <Text weight="semibold">Files</Text>
        {a.files.map(f => (
          <Box flexDirection="column">
            <Box flexDirection="row" gap={1}>
              <Text mono>{f.name}</Text>
              <Text color={CHANGE_COLORS[f.change]}>{f.change}</Text>
            </Box>
            {f.diff !== '' && <Code source={f.diff} format="diff" path={f.name} />}
          </Box>
        ))}
      </Box>

      {a.hidden.length > 0 && (
        <Text color="warning">
          {`This card cannot show: ${a.hidden.join(', ')}. Read the folder and, if you trust it, use /flow approve ${a.flow}.`}
        </Text>
      )}
      {a.answer !== '' && <Text>{a.answer}</Text>}
      {a.answer === '' && (
        <Box flexDirection="row" gap={1}>
          {a.hidden.length === 0 && <Button key="approve" variant="primary" label="Approve these files and run" onPress={press.approve} />}
          <Button key="refuse" variant="secondary" label="Not now" onPress={press.refuse} />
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
