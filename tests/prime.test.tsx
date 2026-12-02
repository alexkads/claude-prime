import { expect, mock, test } from 'claude-code/testing'
import type { Engine } from 'claude-code/testing'
import type { On } from 'claude-code'

import { parseRequest } from '../hooks/rules'

type Call = { script: string; request: Record<string, unknown> }

const USER = { kind: 'sdk' } as const
const SCREEN = { isFullscreen: false, columns: 100 }

/** The engine beneath the mod: `respond` plays the Python scripts. */
function engine(on: On, respond: (c: Call) => unknown) {
  const sent: string[] = []
  const calls: Call[] = []
  const clock = mock.clock(on)
  on('command.register', (_, e) => ({ value: { command: e.name } }))
  on('tool.register', (_, e) => ({ value: { tool: `mcp__prime__${e.name}` } }))
  on('ui.open', () => ({ value: { isPlaced: true } }))
  on('ui.status', () => ({ value: undefined }))
  on('ui.toast', () => ({ value: undefined }))
  on('session.id', () => ({ value: 's1' }))
  on('session.cwd', () => ({ value: '/project' }))
  on('process.hookEnv', () => ({ value: { CLAUDE_PID: '42' } }))
  on('session.stop', (_, e) => ({ isTurnRunning: e.isTurnRunning }))
  on('turn.start', (_, e) => ({ turnId: e.turnId }))
  on('turn.step', async function* (_, e) {
    return { turnId: e.turnId, index: e.index, answer: 'ok', toolUses: [], stopReason: 'end_turn' as const, usage: null }
  })
  on('turn.complete', (_, e) => ({ text: e.answer }))
  on('prompt.submit', (_, e) => {
    sent.push(e.text)

    return { text: e.text }
  })
  on('process.run', (_, e) => {
    const call = {
      script: e.argv.slice(1).join(' ').replace(/^.*\/scripts\//, ''),
      request: JSON.parse(e.init?.stdin ?? '{}') as Record<string, unknown>,
    }
    calls.push(call)

    return {
      value: {
        exitCode: 0,
        stdout: JSON.stringify(respond(call)),
        stderr: '',
        isStdoutTruncated: false,
        isStderrTruncated: false,
      },
    }
  })

  return { sent, calls, clock }
}

const command = ($: Engine, command: string, args: string) =>
  $.command.run({ command, args, origin: USER, presentation: SCREEN })

let turn = 0

async function endTurn($: Engine, clock: { settle: () => Promise<void> }, reason: 'answer' | 'aborted' = 'answer', responses = 1) {
  await clock.settle()
  turn += 1
  await $.turn.start({ turnId: `t${turn}`, text: '' })

  for (let index = 0; index < responses; index += 1) {
    for await (const _ of $.turn.step({ turnId: `t${turn}`, index, model: 'm', messageCount: 1 })) {
      // just consumes it
    }
  }

  await $.turn.complete({
    answer: 'ok',
    durationMs: 1,
    isAborted: reason === 'aborted',
    turnId: `t${turn}`,
    reason,
    usage: {
      input_tokens: 10,
      output_tokens: 90,
      cache_read_input_tokens: 5000,
      cache_creation_input_tokens: 400,
      model: 'm',
    },
  })
  await clock.settle()
}

const fails = (fingerprint: string) => ({ skipped: false, passed: false, code: 1, output: 'test X failed', fingerprint })
const passes = { skipped: false, passed: true, code: 0, output: '', fingerprint: 'm' }

test('reads the options of /autonomous', () => {
  expect(parseRequest('--rounds 5 --minutes 10 fix the --flag')).toEqual({
    task: 'fix the --flag',
    limits: { rounds: 5, turns: 12, minutes: 10, tokens: 80_000 },
  })
  expect(parseRequest('--rounds zero')).toHaveProperty('error')
  expect(parseRequest('--laps 3')).toHaveProperty('error')
})

test('the python tool returns the output and the error', async ($, on) => {
  const { calls } = engine(on, c =>
    c.request.code === '1/0'
      ? { output: '', error: 'ZeroDivisionError', new: false }
      : { output: '42\n', error: null, new: false },
  )
  const right = await $.tool.call({ tool: 'mcp__prime__python', code: '41+1' })
  expect(JSON.stringify(right)).toContain('42')
  expect(calls[0]?.request).toEqual({
    code: '41+1',
    timeout: 120,
    agent: '',
    session: 's1',
    cwd: '/project',
    parent: 42,
  })
  const wrong = await $.tool.call({ tool: 'mcp__prime__python', code: '1/0' })
  expect(JSON.stringify(wrong)).toContain('ZeroDivisionError')
})

test('a failing gate continues the work, and a passing one ends it', async ($, on) => {
  let passing = false
  const { sent, clock } = engine(on, () => (passing ? passes : fails('m1')))
  await command($, 'gate', 'cargo xtask dev')
  await command($, 'autonomous', 'fix test X')
  await endTurn($, clock)
  expect(sent).toHaveLength(2)
  expect(sent[0]).toContain('fix test X')
  expect(sent[1]).toContain('test X failed')
  passing = true
  await endTurn($, clock)
  await endTurn($, clock)
  expect(sent).toHaveLength(2)
  expect((await command($, 'prime', '')).text).toContain('every gate passed')
})

test('stops at the round limit and asks only for the summary', async ($, on) => {
  const { sent, clock } = engine(on, () => fails('m1'))
  await command($, 'gate', 'false')
  await command($, 'autonomous', '--rounds 1 go')

  for (let i = 0; i < 4; i += 1) {
    await endTurn($, clock)
  }

  expect(sent).toHaveLength(3)
  expect(sent[2]).toContain('Do not start new work')
})

test('counts the model responses and the tokens, except cache reads', async ($, on) => {
  const { sent, clock } = engine(on, () => fails('m1'))
  await command($, 'gate', 'false')
  await command($, 'autonomous', '--turns 5 go')
  await endTurn($, clock, 'answer', 3)
  expect((await command($, 'prime', '')).text).toContain('3 of 5 turns, 500 of 80000 tokens')
  await endTurn($, clock, 'answer', 2)
  expect(sent).toHaveLength(3)
  expect(sent[2]).toContain('5 model turns used')
})

test('tells when a bash() ends, only with the conversation idle', async ($, on) => {
  const notice = { command: 'make', code: 2, seconds: 9, output: 'broke', file: '/tmp/p.log' }
  const { sent, calls, clock } = engine(on, c => {
    if (c.script === 'repl.py wait') {
      return { state: 'ready' }
    }

    return c.script === 'repl.py collect' ? { notices: [notice] } : { output: '', error: null, pending: c.request.code === 'b' ? 1 : 0 }
  })
  await $.tool.call({ tool: 'mcp__prime__python', code: 'a' })
  await endTurn($, clock)
  expect(calls).toHaveLength(1)
  await $.tool.call({ tool: 'mcp__prime__python', code: 'b' })
  expect(sent).toHaveLength(0)
  await endTurn($, clock)
  expect(sent).toHaveLength(1)
  expect(sent[0]).toContain('`make` exited with 2')
  expect(sent[0]).toContain('broke')
})

test('with no change in the files, the attempt counts until the gate runs out', async ($, on) => {
  const { sent, calls, clock } = engine(on, c =>
    c.request.previous === 'm1' ? { skipped: true, fingerprint: 'm1' } : fails('m1'),
  )
  await command($, 'gate', 'false')
  await command($, 'autonomous', '--rounds 50 --turns 50 go')

  for (let i = 0; i < 6; i += 1) {
    await endTurn($, clock)
  }

  expect(calls).toHaveLength(4)
  expect(sent).toHaveLength(5)
  expect(sent[4]).toContain('failed 4 times')
})

test('Stop, an interrupted turn and /autonomous stop all end it', async ($, on) => {
  const { sent, clock } = engine(on, () => fails('m1'))
  await command($, 'gate', 'false')
  await command($, 'autonomous', 'a')
  await clock.settle()
  await $.session.stop({ isTurnRunning: true })
  await endTurn($, clock)
  await command($, 'autonomous', 'b')
  await endTurn($, clock, 'aborted')
  await endTurn($, clock)
  await command($, 'autonomous', 'c')
  await command($, 'autonomous', 'stop')
  await endTurn($, clock)
  expect(sent).toHaveLength(3)
})

test('only the user turns on gates and autonomous mode', async ($, on) => {
  const { sent } = engine(on, () => passes)
  const origin = { kind: 'scheduled-trigger' } as const

  for (const command of ['gate', 'autonomous', 'objective']) {
    const r = await $.command.run({ command, args: 'rm -rf x', origin, presentation: SCREEN })
    expect(r.text).toContain('Only the user')
  }

  expect(sent).toHaveLength(0)
})

test('the objective only closes with evidence and passing gates', async ($, on) => {
  let passing = false
  const { sent, clock } = engine(on, () => (passing ? passes : fails('m1')))
  const complete = (evidence: unknown[]) =>
    $.tool.call({ tool: 'mcp__prime__objective', action: 'complete', evidence }).then(r => JSON.stringify(r))
  const evidence = [{ requirement: 'it builds', proof: 'cargo build exited with 0' }]
  expect(await complete(evidence)).toContain('no active objective')
  await command($, 'objective', 'deliver the report')
  await command($, 'gate', 'cargo test')
  await command($, 'autonomous', '')
  await clock.settle()
  expect(await complete([])).toContain('each requirement')
  expect(await complete(evidence)).toContain('stays open')
  passing = true
  expect(await complete(evidence)).toContain('Objective completed')
  await endTurn($, clock)
  expect(sent).toHaveLength(1)
})

test('the panel shows everything and the button stops autonomous mode', async ($, on) => {
  const { sent, clock } = engine(on, () => fails('m1'))
  await command($, 'objective', 'deliver the report')
  await command($, 'gate', 'cargo test')
  await command($, 'autonomous', '')
  await clock.settle()

  for (const surface of ['terminal', 'desktop', 'vscode', 'mobile'] as const) {
    const ui = await $.ui.mount({
      plugin: 'prime',
      component: 'Pane',
      requestId: 'prime',
      surface,
      props: {
        title: 'Prime',
        isFocused: false,
        bodyColumns: 40,
        placement: 'dock',
        scroll: { offset: 0, bodyRows: 20 },
        view: {},
      },
    })
    expect(await ui.find({ type: 'Text', text: /deliver the report/ })).toBeDefined()
    expect(await ui.find({ type: 'Text', text: /cargo test/ })).toBeDefined()

    if (surface === 'mobile') {
      await ui.press({ key: 'stop' })
    }

    await ui.unmount()
  }

  await endTurn($, clock)
  expect(sent).toHaveLength(1)
})

const stepView = (progress: string) => ({ id: 'one', progress, times: 1, done: 0, items: 1 })
const answer = (status: string, rest: Record<string, unknown> = {}) => ({
  actions: [],
  rejection: null,
  deadline: null,
  notice: null,
  view: { flow: 'sample', status, reason: '', steps: [stepView(status === 'running' ? 'running' : 'done')] },
  ...rest,
})

test('a flow starts the subagent, checks the delivery and tells at the end', async ($, on) => {
  const events: Record<string, unknown>[] = []
  const { sent, clock } = engine(on, c => {
    if (c.request.op === 'start') {
      return {
        ...answer('running'),
        run: '/data/1',
        actions: [{ type: 'agent', key: '0.0.1', description: 'sample: one', model: 'haiku', prompt: 'Do it.' }],
      }
    }

    const event = c.request.event as Record<string, unknown>
    events.push(event)

    if (event.type === 'deliver') {
      return answer('running', { rejection: (event.values as { n: unknown }).n === 1 ? null : 'n: not a number' })
    }

    return event.type === 'agent_ended' ? answer('completed', { notice: '[Flow sample completed]' }) : answer('running')
  })
  const requests: unknown[] = []
  on('agent.spawn', (_, e) => {
    requests.push([e.prompt, e.model])

    return { model: 'haiku' }
  })
  // Only the real Claude Code gives the id of the subagent. Here it comes in through the state read.
  on('state.get', { key: 'flow' }, async (_, e, next) => {
    const r = await next(e)
    const got = r.value as { value?: { value?: object | null } }
    const f = got.value?.value

    return f ? ({ ...r, value: { ...got, value: { ...got.value, value: { ...f, agents: ['a1'] } } } } as never) : r
  })
  on('agent.report', (_, e) => ({ text: e.text }))

  expect(JSON.stringify(await command($, 'flow', 'run sample'))).toContain('started')
  expect(requests).toEqual([['Do it.', 'haiku']])
  expect(JSON.stringify(await command($, 'flow', 'run sample'))).toContain('/flow stop')

  const deliver = (agentId: string | undefined, n: unknown) =>
    $.tool.call({ tool: 'mcp__prime__deliver', agentId, values: { n } } as never)
  expect(await deliver('a1', 'x')).toHaveProperty('text', 'n: not a number')
  expect(JSON.stringify(await deliver('a1', 1))).toContain('Delivered')
  expect(await deliver('other', 1)).toHaveProperty('isError', true)
  expect(await deliver(undefined, 1)).toHaveProperty('isError', true)

  const report = { subagentType: 'general-purpose', provider: { plugin: 'engine', tier: 'core' }, status: 'completed', text: 'ok' }
  expect(await $.agent.report({ ...report, agentId: 'other' } as never)).toHaveProperty('text', 'ok')
  expect(await $.agent.report({ ...report, agentId: 'a1' } as never)).toHaveProperty('consumed')
  await clock.settle()
  await clock.advance(1)
  expect(events.map(e => e.type)).toEqual(['outcome', 'deliver', 'deliver', 'agent_ended'])
  expect(sent).toEqual(['[Flow sample completed]'])
})

test('only the user runs a flow, and stopping cancels the subagent', async ($, on) => {
  engine(on, c =>
    c.request.op === 'start'
      ? { ...answer('running'), run: '/data/1' }
      : answer('stopped', { actions: [{ type: 'cancel', agent: 'a1' }] }),
  )
  const cancelled: unknown[] = []
  on('tool.call', { tool: 'TaskStop' }, (_, e) => {
    cancelled.push(e.task_id)

    return { result: 'ok' } as never
  })
  const denied = await $.command.run({
    command: 'flow',
    args: 'run sample',
    origin: { kind: 'plugin', plugin: 'x' } as never,
    presentation: SCREEN,
  })
  expect(JSON.stringify(denied)).toContain('Only the user')
  await command($, 'flow', 'run sample')
  expect(JSON.stringify(await command($, 'flow', 'stop'))).toContain('Flow stopped')
  expect(cancelled).toEqual(['a1'])
  expect(JSON.stringify(await command($, 'flow', 'stop'))).toContain('No flow is running')
})

test('/refine sends the request with the focus, and only the user can', async ($, on) => {
  const { sent, clock } = engine(on, () => passes)
  const denied = await $.command.run({
    command: 'refine',
    args: '',
    origin: { kind: 'plugin', plugin: 'x' } as never,
    presentation: SCREEN,
  })
  expect(JSON.stringify(denied)).toContain('Only the user')
  await command($, 'refine', 'the tests')
  await clock.settle()
  await clock.advance(1)
  expect(sent).toHaveLength(1)
  expect(sent[0]).toContain('Focus: the tests')
})
