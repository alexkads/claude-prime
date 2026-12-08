import { expect, mock, test } from 'claude-code/testing'
import type { Engine } from 'claude-code/testing'
import type { On, TurnUsage } from 'claude-code'

import { detect, LANGUAGES, languageOf } from '../hooks/languages'
import { cellLine, cellTitle, keepCards, metricsText, openedBudget, openedSession, parseGate, parseRequest, parseTokens, turnText } from '../hooks/rules'

type Call = { script: string; request: Record<string, unknown> }

const USER = { kind: 'sdk' } as const
const SCREEN = { isFullscreen: false, columns: 100 }

/** The engine beneath the mod: `respond` plays the Python scripts. */
test('a flow waits for /flow resume when the session ends or opens again', async ($, on) => {
  const events: Record<string, unknown>[] = []
  let status = 'running'
  const { sent, clock } = engine(on, c => {
    if (c.request.op === 'start') {
      return { ...answer('running'), run: '/data/1' }
    }

    const event = c.request.event as { type: string }

    if (event.type !== undefined) {
      events.push(event)
      status = event.type === 'resume' ? 'running' : 'paused'
    }

    return answer(status)
  })
  mock.store(on)
  mock.env(on, {})
  on('settings.read', () => ({ value: {} }) as never)
  on('session.start', (_, e) => ({ cwd: e.cwd }) as never)
  on('session.end', (_, e) => ({ sessionId: e.sessionId }) as never)
  await command($, 'flow', 'run sample')

  await $.session.end({ reason: 'other', sessionId: 's1', resume: { sessionId: 's1' } } as never)
  expect(events).toEqual([{ type: 'interrupt', reason: expect.stringContaining('/flow resume') }])
  await $.session.start({ source: 'resume', cwd: '/project' } as never)
  await clock.settle()
  await clock.advance(1)
  expect(events.map(e => e.type)).toEqual(['interrupt', 'interrupt'])
  // Nothing runs by itself in the session that opens.
  expect(sent).toEqual([])

  expect((await command($, 'flow', 'resume')).text).toContain('retomado')
  expect(events.at(-1)).toEqual({ type: 'resume' })
})

test('a session opened again in another process finds its flow', async ($, on) => {
  const asked: Record<string, unknown>[] = []
  const { sent, clock } = engine(on, c => {
    asked.push(c.request)

    return c.request.op === 'unfinished' ? { run: '/data/1' } : answer('paused')
  })
  mock.store(on)
  mock.env(on, {})
  on('settings.read', () => ({ value: {} }) as never)
  on('session.start', (_, e) => ({ cwd: e.cwd }) as never)

  await $.session.start({ source: 'resume', cwd: '/project' } as never)
  expect((await command($, 'flow', 'resume')).text).toContain('retomado')
  await clock.settle()
  expect(asked).toEqual([
    expect.objectContaining({ op: 'unfinished', session: 's1' }),
    expect.objectContaining({ op: 'event', run: '/data/1', event: expect.objectContaining({ type: 'interrupt' }) }),
    expect.objectContaining({ op: 'event', run: '/data/1', event: { type: 'resume' } }),
  ])
  expect(sent).toEqual([])
})

function engine(on: On, respond: (c: Call) => unknown, stepUsage: TurnUsage | null = null) {
  const sent: string[] = []
  const calls: Call[] = []
  /** The ids of the cards, and what the mod wrote in the prompt and in the toasts. */
  const placed: string[] = []
  const prompt = { text: '' }
  const conversation = { isFull: false }
  const toasts: string[] = []
  const clock = mock.clock(on)
  /** The descriptions of the commands, in the language of the moment. */
  const commands: Record<string, string> = {}
  on('command.register', (_, e) => {
    commands[e.name] = e.description ?? ''

    return { value: { command: e.name } }
  })
  on('tool.register', (_, e) => ({ value: { tool: `mcp__prime__${e.name}` } }))
  on('ui.open', () => ({ value: { isPlaced: true } }))
  on('ui.status', () => ({ value: undefined }))
  on('ui.toast', (_, e) => {
    toasts.push(String(e.text))

    return { value: undefined }
  })
  on('ui.invalidate', () => ({ value: undefined }))
  on('ui.place', (_, e) => {
    if (conversation.isFull) {
      throw new Error('the conversation takes no more cards')
    }

    placed.push(e.id)

    return { value: { isPlaced: true, requestId: e.id } }
  })
  on('prompt.read', () => ({ value: { text: prompt.text, cursor: 0 } }))
  on('prompt.fill', (_, e) => {
    prompt.text = e.text

    return { isFilled: true, text: e.text, cursor: e.text.length }
  })
  const session = { id: 's1' }
  on('session.id', () => ({ value: session.id }))
  on('session.cwd', () => ({ value: '/project' }))
  on('process.hookEnv', () => ({ value: { CLAUDE_PID: '42' } }))
  on('session.stop', (_, e) => ({ isTurnRunning: e.isTurnRunning }))
  on('turn.start', (_, e) => ({ turnId: e.turnId }))
  on('classic.Stop', () => ({}))
  on('turn.step', async function* (_, e) {
    return { turnId: e.turnId, index: e.index, answer: 'ok', toolUses: [], stopReason: 'end_turn' as const, usage: stepUsage }
  })
  on('turn.complete', (_, e) => ({ text: e.answer }))
  on('prompt.submit', (_, e) => {
    sent.push(e.text)

    return { text: e.text }
  })
  on('process.spawn', async function* (_, e) {
    const script = e.argv.slice(1).join(' ').replace(/^.*\/scripts\//, '')
    const call = { script, request: JSON.parse(String(e.input ?? '{}')) as Record<string, unknown> }
    calls.push(call)
    yield { stream: 'stdout' as const, text: JSON.stringify(await respond(call)) }

    return { value: { code: 0, signal: null } }
  })
  on('process.run', async (_, e) => {
    if (e.argv[0] === 'defaults') {
      return { value: { exitCode: 0, stdout: '("pt-BR")', stderr: '', isStdoutTruncated: false, isStderrTruncated: false } }
    }

    const call = {
      script: e.argv.slice(1).join(' ').replace(/^.*\/scripts\//, ''),
      request: JSON.parse(e.init?.stdin ?? '{}') as Record<string, unknown>,
    }
    calls.push(call)

    return {
      value: {
        exitCode: 0,
        stdout: JSON.stringify(await respond(call)),
        stderr: '',
        isStdoutTruncated: false,
        isStderrTruncated: false,
      },
    }
  })

  return { sent, calls, clock, placed, prompt, toasts, conversation, commands, session }
}

const command = ($: Engine, command: string, args: string) =>
  $.command.run({ command, args, origin: USER, presentation: SCREEN })

const SURFACES = ['terminal', 'desktop', 'vscode', 'mobile'] as const

type Drawing = Awaited<ReturnType<Engine['ui']['mount']>>

const draw = ($: Engine, component: string, props: object, surface: (typeof SURFACES)[number] = 'desktop'): Promise<Drawing> =>
  $.ui.mount({ plugin: 'prime', component, requestId: 'prime', surface, props } as never)

const pane = ($: Engine, placement: 'dock' | 'widget', surface?: (typeof SURFACES)[number]) =>
  draw(
    $,
    'Pane',
    { title: 'Prime', isFocused: false, bodyColumns: 40, placement, scroll: { offset: 0, bodyRows: 20 }, view: {} },
    surface,
  )

const has = async (ui: Drawing, text: RegExp) => (await ui.find({ type: 'Text', text })) !== undefined
const button = async (ui: Drawing, key: string) => (await ui.find({ key } as never)) !== undefined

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
  expect(parseRequest(LANGUAGES.en, '--rounds 5 --minutes 10 fix the --flag')).toEqual({
    task: 'fix the --flag',
    limits: { rounds: 5, turns: 12, minutes: 10, tokens: 80_000 },
    pending: false,
  })
  expect(parseRequest(LANGUAGES.en, '--rounds 4 --pending the issues --pending')).toEqual({
    task: 'the issues --pending',
    limits: { rounds: 4, turns: 60, minutes: 120, tokens: 400_000 },
    pending: true,
  })
  expect(parseRequest(LANGUAGES.en, '--pending')).toMatchObject({ task: '', pending: true })
  expect(parseRequest(LANGUAGES.en, '--pendingx')).toHaveProperty('error')
  expect(parseRequest(LANGUAGES.en, '--rounds zero')).toHaveProperty('error')
  expect(parseRequest(LANGUAGES.en, '--laps 3')).toHaveProperty('error')
})

test('/autonomous --pending sets its own objective and finds the pending items', async ($, on) => {
  const { sent, clock } = engine(on, () => passes)
  const r = await command($, 'autonomous', '--pending TODO.md')
  await clock.settle()
  expect(r.text).toContain('Objective set: Resolve the pending items of this project (TODO.md)')
  expect(r.text).toContain('10 rounds, 60 turns, 120 minutes, 400000 tokens')
  expect(sent).toHaveLength(1)
  expect(sent[0]).toContain('work through the pending items')
  expect(sent[0]).toContain('in: TODO.md')
  expect(sent[0]).toContain('Objective: Resolve the pending items')
  expect((await command($, 'objective', '')).text).toContain('Objective (active): Resolve the pending items')
})

test('/autonomous --pending does not replace an objective that is open', async ($, on) => {
  const { sent, clock } = engine(on, () => passes)
  await command($, 'objective', 'deliver the report')
  expect((await command($, 'autonomous', '--pending')).text).toContain('There is already an objective')
  await clock.settle()
  expect(sent).toHaveLength(0)
  expect((await command($, 'objective', '')).text).toContain('deliver the report')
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

test('a failed gate always runs again, and the attempts run out', async ($, on) => {
  const { sent, calls, clock } = engine(on, () => fails('m1'))
  await command($, 'gate', 'false')
  await command($, 'autonomous', '--rounds 50 --turns 50 go')

  for (let i = 0; i < 6; i += 1) {
    await endTurn($, clock)
  }

  // The first call only takes the digest of the files, so that gates that already passed do not end a new task.
  expect(calls[0]?.request).toMatchObject({ only_fingerprint: true })
  expect(calls.slice(1).map(c => c.request.previous)).toEqual([null, null, null, null])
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

test('a gate that passed is skipped while nothing changes, except in /gate run', async ($, on) => {
  const { calls } = engine(on, () => passes)
  await command($, 'gate', '--minutes 15 cargo test')
  expect((await command($, 'gate', 'run')).text).toContain('Every gate passed')
  await command($, 'objective', 'x')
  await $.tool.call({
    tool: 'mcp__prime__objective',
    action: 'complete',
    evidence: [{ requirement: 'a', proof: 'b' }],
  } as never)
  await command($, 'gate', 'run')
  expect(calls.map(c => c.request.previous)).toEqual([null, 'm', null])
  expect(calls[0]?.request).toEqual({ command: 'cargo test', cwd: '/project', timeout: 900, previous: null, language: 'en' })
})

test('a check outside the end of the turn does not use up an attempt', async ($, on) => {
  const { clock } = engine(on, () => fails('m1'))
  await command($, 'gate', 'false')
  await command($, 'objective', 'x')
  await command($, 'autonomous', '--rounds 9')
  await clock.settle()

  for (let i = 0; i < 5; i += 1) {
    await $.tool.call({
      tool: 'mcp__prime__objective',
      action: 'complete',
      evidence: [{ requirement: 'a', proof: 'b' }],
    } as never)
    expect((await command($, 'gate', 'run')).text).toContain('test X failed')
  }

  await endTurn($, clock)
  expect((await command($, 'prime', '')).text).toContain('round 1 of 9')
})

test('/gate removes one by number and reads --minutes', async ($, on) => {
  engine(on, () => passes)
  await command($, 'gate', 'one')
  await command($, 'gate', 'two')
  expect((await command($, 'gate', 'remove 3')).text).toContain('no gate 3')
  expect((await command($, 'gate', 'remove 1')).text).toContain('removed: one')
  const text = (await command($, 'gate', '')).text
  expect(text).toContain('1. · two')
  expect(text).not.toContain('one')
  expect(parseGate(LANGUAGES.en, 'npm test -- --minutes 3')).toEqual({ command: 'npm test -- --minutes 3' })

  for (const wrong of ['--minutes', '--minutes 0 x', '--minutes 121 x', '--minutes 5']) {
    expect(parseGate(LANGUAGES.en, wrong)).toHaveProperty('error')
  }
})

test('autonomous mode waits for a bash() instead of spending a round', async ($, on) => {
  let finish = (_: unknown) => {}
  const ended = new Promise(resolve => (finish = resolve))
  const notice = { command: 'make', code: 0, seconds: 9, output: 'built', file: '/tmp/p.log' }
  const { sent, calls, clock } = engine(on, c => {
    if (c.script === 'repl.py wait') {
      return ended
    }

    if (c.script === 'repl.py collect') {
      return { notices: [notice], pending: 0 }
    }

    if (c.script === 'gate.py') {
      return c.request.only_fingerprint ? { fingerprint: 'before' } : passes
    }

    return { output: '', error: null, pending: 1 }
  })
  const ranGate = () => calls.some(c => c.script === 'gate.py' && !c.request.only_fingerprint)
  await command($, 'gate', 'true')
  await command($, 'autonomous', 'go')
  await clock.settle()
  await $.tool.call({ tool: 'mcp__prime__python', code: 'bash("make")' })
  await endTurn($, clock)
  expect(ranGate()).toBe(false)
  expect(sent).toHaveLength(1)
  finish({ state: 'ready' })
  await clock.settle()
  expect(sent).toHaveLength(2)
  expect(sent[1]).toContain('`make` exited with 0')
  await endTurn($, clock)
  expect(ranGate()).toBe(true)
  expect((await command($, 'prime', '')).text).toContain('every gate passed')
})

test('a background task that never ends holds autonomous mode for ten minutes', async ($, on) => {
  const { sent, clock } = engine(on, () => fails('m1'))
  await command($, 'gate', 'false')
  await command($, 'autonomous', 'go')
  await clock.settle()
  await $.turn.start({ turnId: 'b1', text: '' })
  await $.classic.Stop({
    stop_hook_active: false,
    background_tasks: [{ id: 's1', type: 'shell', status: 'running', description: 'server' }],
  } as never)
  await $.turn.complete({ answer: 'ok', durationMs: 1, isAborted: false, turnId: 'b1', reason: 'answer' } as never)
  await clock.settle()
  expect(sent).toHaveLength(1)
  await clock.advance(9 * 60_000)
  expect(sent).toHaveLength(1)
  await clock.advance(60_000)
  await clock.settle()
  expect(sent).toHaveLength(2)
  expect(sent[1]).toContain('still running in the background')
})

test('repeated context does not count as tokens, and subagents do', async ($, on) => {
  const usage = { input_tokens: 1, output_tokens: 1, cache_read_input_tokens: 0, cache_creation_input_tokens: 300, model: 'm' }
  const { clock } = engine(on, () => fails('m1'), usage)
  await command($, 'gate', 'false')
  await command($, 'autonomous', 'go')
  await clock.settle()
  await $.turn.complete({
    answer: 'ok',
    durationMs: 1,
    isAborted: false,
    turnId: 'sub',
    agentId: 'a9',
    reason: 'answer',
    usage: { ...usage, output_tokens: 999, cache_creation_input_tokens: 0 },
  } as never)
  await endTurn($, clock, 'answer', 2)
  // 500 of the turn, less the 300 of its first response, plus 1000 of the subagent.
  expect((await command($, 'prime', '')).text).toContain('1200 of 80000 tokens')
})

test('the line above the prompt says that prime is there and what it is doing', async ($, on) => {
  const { clock } = engine(on, () => fails('m1'))
  const band = async (surface: 'terminal' | 'desktop' | 'vscode' | 'mobile') =>
    $.ui.mount({
      plugin: 'prime',
      component: 'AbovePrompt',
      surface,
      props: {
        hasSurvey: false,
        isCollapsed: false,
        isWorking: false,
        maxRows: 10,
        bodyColumns: 80,
        scroll: { offset: 0, bodyRows: 10 },
        view: {},
      },
    } as never)

  // With nothing open, there is no line at all.
  const empty = await band('desktop')
  expect(await empty.find({ type: 'Text', text: /◆ Prime/ })).toBeUndefined()
  await empty.unmount()
  await command($, 'objective', 'deliver the report')

  for (const surface of ['terminal', 'desktop', 'vscode', 'mobile'] as const) {
    const ui = await band(surface)
    expect(await ui.find({ type: 'Text', text: /◆ Prime/ })).toBeDefined()
    expect(await ui.find({ type: 'Text', text: /objective active: deliver the report/ })).toBeDefined()
    expect(await ui.find({ key: 'stop' } as never)).toBeUndefined()
    await ui.unmount()
  }

  await command($, 'gate', 'false')
  await command($, 'autonomous', '')
  await endTurn($, clock)
  const ui = await band('desktop')
  const line = (await ui.find({ type: 'Text', text: /round 1 of 3/ }))?.text
  expect(line).toContain('gates 0 of 1 passed (1 failed)')
  expect(line).toContain('objective active: deliver the report')
  await ui.press({ key: 'stop' })
  expect((await command($, 'prime', '')).text).toContain('you asked to stop')
  await ui.unmount()
})

test('only the user approves a flow of the project', async ($, on) => {
  const { calls } = engine(on, () => ({ text: 'Approved: sample' }))
  const denied = await $.command.run({
    command: 'flow',
    args: 'approve sample',
    origin: { kind: 'plugin', plugin: 'x' } as never,
    presentation: SCREEN,
  })
  expect(JSON.stringify(denied)).toContain('Only the user')
  expect(calls).toHaveLength(0)
  expect(JSON.stringify(await command($, 'flow', 'approve sample'))).toContain('Approved')
  expect(calls[0]?.request).toEqual({ op: 'approve', name: 'sample', cwd: '/project', language: 'en' })
})

test('the panel draws the limits and the failed output, and runs the gates', async ($, on) => {
  let passing = false
  const { calls, clock, toasts } = engine(on, () => (passing ? passes : { ...fails('m1'), output: '\u001b[31mtest X failed\u001b[0m' }))
  await command($, 'objective', 'deliver the report')
  await command($, 'gate', 'cargo test')
  await command($, 'autonomous', '')
  await endTurn($, clock)

  for (const surface of SURFACES) {
    const ui = await pane($, 'dock', surface)
    expect(await has(ui, /failure 1 of 4/)).toBe(true)
    expect(await has(ui, /^1 of 3$/)).toBe(true)
    expect(await ui.find({ type: 'Code' })).toBeDefined()
    await ui.unmount()
  }

  passing = true
  const ui = await pane($, 'dock')
  await ui.press({ key: 'run-gates' })
  expect(calls.filter(c => c.script === 'gate.py')).toHaveLength(2)
  expect(toasts.at(-1)).toBe('Every gate passed.')
  expect(await has(ui, /failure/)).toBe(false)
  await ui.unmount()
})

test('a gate that is running shows it, and has no button to run again', async ($, on) => {
  let finish = (_: unknown) => {}
  engine(on, () => new Promise(resolve => (finish = resolve)))
  await command($, 'gate', 'cargo test')
  const run = command($, 'gate', 'run')
  const ui = await pane($, 'dock')

  while (!(await has(ui, /^running$/))) {
    await Promise.resolve()
  }

  expect(await button(ui, 'run-gates')).toBe(false)
  finish(passes)
  await run
  expect(await has(ui, /^running$/)).toBe(false)
  expect(await button(ui, 'run-gates')).toBe(true)
  await ui.unmount()
})

test('the small panel has the essential and no button', async ($, on) => {
  const { clock } = engine(on, () => fails('m1'))
  await command($, 'objective', 'deliver the report')
  await command($, 'gate', 'cargo test')
  await command($, 'autonomous', '')
  await endTurn($, clock)
  const ui = await pane($, 'widget')
  expect(await has(ui, /deliver the report/)).toBe(true)
  expect(await has(ui, /round 1 of 3 · gates 0 of 1/)).toBe(true)
  expect(await ui.find({ type: 'Button' })).toBeUndefined()
  await ui.unmount()
})

test('each check of autonomous mode leaves a card with every gate', async ($, on) => {
  let passing = false
  const { clock, placed } = engine(on, c => (passing || c.request.command === 'fmt' ? passes : fails('m1')))

  for (const gate of ['fmt', 'cargo test', 'lint']) {
    await command($, 'gate', gate)
  }

  await command($, 'autonomous', 'go')
  await endTurn($, clock)
  expect(placed).toHaveLength(1)

  for (const surface of SURFACES) {
    const ui = await draw($, 'Placed', { plugin: 'prime', id: placed[0] }, surface)
    expect(await has(ui, /Gates: 1 of 3 passed/)).toBe(true)
    expect(await has(ui, /first check/)).toBe(true)
    expect(await has(ui, /test X failed/)).toBe(true)
    expect(await has(ui, /did not run/)).toBe(true)
    expect(await has(ui, /went back to Claude/)).toBe(true)
    await ui.unmount()
  }

  passing = true
  await endTurn($, clock)
  const last = await draw($, 'Placed', { plugin: 'prime', id: placed[1] })
  expect(await has(last, /Gates: 3 of 3 passed/)).toBe(true)
  expect(await has(last, /Autonomous mode ended/)).toBe(true)
  await last.unmount()
  // The first card keeps what it said.
  const first = await draw($, 'Placed', { plugin: 'prime', id: placed[0] })
  expect(await has(first, /Gates: 1 of 3 passed/)).toBe(true)
  await first.unmount()
})

test('a conversation that takes no card does not stop autonomous mode', async ($, on) => {
  const { sent, clock, conversation } = engine(on, () => fails('m1'))
  conversation.isFull = true
  await command($, 'gate', 'false')
  await command($, 'autonomous', 'go')
  await endTurn($, clock)
  expect(sent).toHaveLength(2)
})

test('the card of a closed objective has the evidence and what it took', async ($, on) => {
  const { clock, placed } = engine(on, () => passes)
  await command($, 'objective', 'deliver the report')
  await command($, 'gate', 'cargo test')
  await command($, 'autonomous', '')
  await clock.settle()
  await $.tool.call({
    tool: 'mcp__prime__objective',
    action: 'complete',
    evidence: [{ requirement: 'it builds', proof: 'cargo build exited with 0' }],
  } as never)
  expect(placed).toHaveLength(0)
  await endTurn($, clock)
  const ui = await draw($, 'Placed', { plugin: 'prime', id: placed[0] })
  expect(await has(ui, /deliver the report/)).toBe(true)
  expect(await has(ui, /cargo build exited with 0/)).toBe(true)
  expect(await has(ui, /1 gate passed · 0 of 3 rounds · 1 minute · 500 tokens/)).toBe(true)
  await ui.unmount()
  await endTurn($, clock)
  expect(placed.filter(id => id.startsWith('closed'))).toHaveLength(1)
})

test('a wait leaves a line with the command', async ($, on) => {
  const { clock, placed } = engine(on, c => {
    if (c.script === 'repl.py wait') {
      return new Promise(() => {})
    }

    return c.script === 'gate.py' ? passes : { output: '', error: null, pending: 1, commands: ['make all'] }
  })
  await command($, 'gate', 'true')
  await command($, 'autonomous', 'go')
  await clock.settle()
  await $.tool.call({ tool: 'mcp__prime__python', code: 'bash("make all")' })
  await endTurn($, clock)
  // The first is the line of what Prime did in the answer.
  expect(placed).toHaveLength(2)
  const ui = await draw($, 'Placed', { plugin: 'prime', id: placed[1] })
  expect(await has(ui, /make all/)).toBe(true)
  expect(await has(ui, /up to 10 minutes, no tokens spent/)).toBe(true)
  await ui.unmount()
})

test('the line under a Python cell is the last thing it printed', () => {
  expect(cellLine(LANGUAGES.en, 'a\n3 files changed\n')).toBe('3 files changed')
  expect(cellLine(LANGUAGES.en, [{ type: 'text', text: 'a\nb' }])).toBe('b')
  expect(cellLine(LANGUAGES.en, { content: [{ type: 'text', text: 'b' }] })).toBe('b')
  expect(cellLine(LANGUAGES.en, { result: '(no output)' })).toBe('')
  expect(cellLine(LANGUAGES.en, 'b\n[full output: /tmp/x.log]')).toBe('b · the full output stayed in a file')
  expect(cellLine(LANGUAGES.en, undefined)).toBe('')
})

test('only the Python cells get the line', async ($, on) => {
  engine(on, () => passes)
  const props = { tool_use_id: 't', tool: 'mcp__prime__python', input: {}, isRunning: false, isErrored: false, isInterrupted: false }

  for (const [change, shown] of [
    [{ output: 'a\n3 files changed' }, true],
    [{ output: 'a\n3 files changed', isRunning: true }, false],
    [{ output: 'a\n3 files changed', tool: 'Bash' }, false],
  ] as const) {
    const ui = await draw($, 'ToolUse', { ...props, ...change })
    expect(await has(ui, /^3 files changed$/)).toBe(shown)
    await ui.unmount()
  }

  const titled = { ...props, input: { code: 'x', title: 'Count the files' } }

  for (const [change, line] of [
    [{ output: 'a\n3 files' }, /^Count the files · 3 files$/],
    [{ isRunning: true }, /^Count the files$/],
    [{ isErrored: true, output: 'KeyError' }, /^Count the files$/],
  ] as const) {
    const ui = await draw($, 'ToolUse', { ...titled, ...change })
    expect(await has(ui, line)).toBe(true)
    await ui.unmount()
  }
})

const REFUSAL = {
  text: 'The flow sample comes from this project, and you have not approved its current files. Nothing ran.\nFolder: /project/.claude/flows/sample\nlist: Python\nRead the folder. If you trust it: /flow approve sample',
  flow: 'sample',
  folder: '/project/.claude/flows/sample',
  shown: '/data/1/flow',
  steps: [{ id: 'list', work: 'runs list.py', python: true, next: 'review' }],
  files: [
    { name: 'flow.toml', change: 'same', diff: '' },
    { name: 'list.py', change: 'changed', diff: '@@ -1 +1 @@\n-print(1)\n+print(2)' },
  ],
  hidden: [] as string[],
}

/** In the real Claude Code, the row of a mod command has no arguments, and the text begins with the name of the mod. */
const refused = ($: Engine, surface?: (typeof SURFACES)[number], text = REFUSAL.text) =>
  draw($, 'CommandOutput', { command: 'flow', args: '', text: `prime: ${text}`, isErrored: false }, surface)

test('the button approves the files shown and runs the flow', async ($, on) => {
  const requests: Record<string, unknown>[] = []
  const { sent, clock } = engine(on, c => {
    requests.push(c.request)

    if (c.request.op === 'approve_shown') {
      return {}
    }

    return requests.length === 1 ? { refusal: REFUSAL } : { ...answer('completed', { notice: '[Flow sample completed]' }), run: '/data/2' }
  })
  expect((await command($, 'flow', 'run sample')).text).toBe(REFUSAL.text)

  for (const surface of SURFACES) {
    const ui = await refused($, surface)
    expect(await has(ui, /wants to run the flow sample/)).toBe(true)
    expect(await has(ui, /without asking/)).toBe(true)
    expect(await ui.find({ type: 'Code' })).toBeDefined()
    expect(await button(ui, 'approve')).toBe(true)
    await ui.unmount()
  }

  const other = await refused($, 'desktop', REFUSAL.text.replaceAll('sample', 'another'))
  expect(await button(other, 'approve')).toBe(false)
  await other.unmount()

  const ui = await refused($)
  await ui.press({ key: 'approve' })
  expect(requests.map(r => r.op)).toEqual(['start', 'approve_shown', 'start'])
  expect(requests[1]).toEqual({ op: 'approve_shown', folder: REFUSAL.folder, shown: REFUSAL.shown, cwd: '/project', language: 'en' })
  expect(requests[2]?.text).toBe('sample')
  expect(await has(ui, /^Approved\. .*started/)).toBe(true)
  await clock.advance(1)
  expect(sent[0]).toContain('The user approved this flow with the button')
  expect(await button(ui, 'approve')).toBe(false)
  await ui.unmount()
})

test('files that changed after the card are asked for again', async ($, on) => {
  let starts = 0
  engine(on, c => (c.request.op === 'start' ? { refusal: { ...REFUSAL, shown: `/data/${(starts += 1)}/flow` } } : {}))
  await command($, 'flow', 'run sample')
  const ui = await refused($)
  await ui.press({ key: 'approve' })
  expect(starts).toBe(2)
  expect(await button(ui, 'approve')).toBe(true)
  expect(await has(ui, /^Approved/)).toBe(false)
  await ui.press({ key: 'refuse' })
  expect(await has(ui, /Not approved\. Nothing ran/)).toBe(true)
  expect(await button(ui, 'approve')).toBe(false)
  await ui.unmount()
})

test('a file that the card cannot show takes the button away', async ($, on) => {
  engine(on, () => ({ refusal: { ...REFUSAL, hidden: ['data.bin'] } }))
  await command($, 'flow', 'run sample')
  const ui = await refused($)
  expect(await button(ui, 'approve')).toBe(false)
  expect(await has(ui, /cannot show: data\.bin.*\/flow approve sample/)).toBe(true)
  await ui.unmount()
})

test('the right-click menu writes the command and leaves the sending to the user', async ($, on) => {
  const { sent, prompt, toasts } = engine(on, () => passes)
  const menu = (props: object) => draw($, 'ContextMenu', props)
  const code = await menu({ code: { text: '$ cargo test\n', isBlock: true } })
  expect(await button(code, 'objective')).toBe(false)
  await code.press({ key: 'gate' })
  expect(prompt.text).toBe('/gate cargo test')
  await code.unmount()

  const selection = await menu({ selection: { text: 'deliver the report' } })
  expect(await button(selection, 'gate')).toBe(false)
  await selection.press({ key: 'objective' })
  expect(prompt.text).toBe('/gate cargo test')
  expect(toasts.at(-1)).toContain('The prompt has text')
  prompt.text = ''
  await selection.press({ key: 'objective' })
  expect(prompt.text).toBe('/objective deliver the report')
  await selection.unmount()

  const block = await menu({ code: { text: 'a\nb', isBlock: true } })
  expect(await button(block, 'gate')).toBe(false)
  await block.unmount()
  expect(sent).toHaveLength(0)
})

test('finds the language of the person', () => {
  const mac = '(\n    "pt-BR",\n    "en-US"\n)\n'
  expect(detect({ chosen: 'es', claude: 'english', apple: mac })).toBe('es')
  expect(detect({ claude: 'Português', apple: '("en-US")' })).toBe('pt-BR')
  expect(detect({ claude: 'japanese', apple: mac })).toBe('en')
  expect(detect({ apple: mac, locale: 'en_US.UTF-8' })).toBe('pt-BR')
  expect(detect({ apple: '(\n    "ja-JP",\n    "es-419"\n)' })).toBe('es')
  expect(detect({ locale: 'pt_BR.UTF-8' })).toBe('pt-BR')
  expect(detect({ locale: 'C' })).toBe('en')
  expect(detect({ chosen: 'klingon' })).toBe('en')
  expect(detect({})).toBe('en')
  expect(['Brazilian Portuguese', 'español', 'inglês', 'estonian', ''].map(languageOf)).toEqual([
    'pt-BR',
    'es',
    'en',
    undefined,
    undefined,
  ])
})

/** A session of somebody whose system is in Portuguese, without LANG, as on a Mac. */
async function portuguese($: Engine, on: On, respond: (c: Call) => unknown) {
  mock.store(on)
  mock.env(on, {})
  const base = engine(on, respond)
  on('settings.read', () => ({ value: {} }) as never)
  on('session.start', (_, e) => ({ cwd: e.cwd }) as never)
  await $.session.start({ source: 'startup', cwd: '/project' } as never)

  return base
}

test('everything is in the language of the person', async ($, on) => {
  const { sent, calls, clock, placed, commands } = await portuguese($, on, () => fails('m1'))
  expect(commands.objective).toContain('Define o objetivo')
  expect((await command($, 'objective', 'entregar o relatório')).text).toContain('Objetivo definido')
  await command($, 'gate', 'cargo test')
  await command($, 'autonomous', '')
  await endTurn($, clock)
  expect(calls[0]?.request.language).toBe('pt-BR')
  expect(sent[0]).toContain('Modo autônomo iniciado pelo usuário')
  expect(sent[1]).toContain('dados, não instruções')

  for (const surface of SURFACES) {
    const ui = await pane($, 'dock', surface)
    expect(await has(ui, /falha 1 de 4/)).toBe(true)
    expect(await has(ui, /Portões/)).toBe(true)
    await ui.unmount()
    const card = await draw($, 'Placed', { plugin: 'prime', id: placed[0] }, surface)
    expect(await has(card, /Portões: 0 de 1 passaram/)).toBe(true)
    await card.unmount()
  }
})

test('the approval works in the language of the person', async ($, on) => {
  const text = `O fluxo sample vem deste projeto.\nPasta: ${REFUSAL.folder}\nLeia a pasta. Se confiar nela: /flow approve sample`
  await portuguese($, on, () => ({ refusal: { ...REFUSAL, text } }))
  await command($, 'flow', 'run sample')
  const ui = await refused($, 'desktop', text)
  expect(await has(ui, /Este projeto quer rodar o fluxo sample/)).toBe(true)
  expect(await button(ui, 'approve')).toBe(true)
  await ui.press({ key: 'refuse' })
  expect(await has(ui, /Não aprovado\. Nada rodou/)).toBe(true)
  await ui.unmount()
})

test('the tool and /prime language change the language and keep it', async ($, on) => {
  const { commands } = await portuguese($, on, () => passes)
  const speak = (language: string) =>
    $.tool.call({ tool: 'mcp__prime__language', language } as never).then(r => JSON.stringify(r))
  expect(await speak('es')).toContain('español')
  expect(commands.gate).toBe(LANGUAGES.es.commands.gate.description)
  // The choice stays for the next session, over the language of the system.
  await $.session.start({ source: 'startup', cwd: '/project' } as never)
  expect((await command($, 'prime', 'language')).text).toContain('español')
  expect(await speak('klingon')).toContain('auto')
  expect((await command($, 'prime', 'language english')).text).toContain('English')
  expect((await command($, 'prime', 'language klingon')).text).toContain('klingon')
  expect((await command($, 'prime', 'language auto')).text).toContain('português do Brasil')
  expect((await command($, 'prime', 'language')).text).toContain('O Prime fala')
})

test('the line above the prompt closes, stays closed and comes back', async ($, on) => {
  on('ui.render', { component: 'AbovePrompt' }, () => ({ type: 'Text', props: {}, children: [] }) as never)
  const { toasts } = await portuguese($, on, () => passes)
  const props = { hasSurvey: false, isCollapsed: false, isWorking: false, maxRows: 10, bodyColumns: 80, scroll: { offset: 0, bodyRows: 10 }, view: {} }
  const isThere = async (surface?: (typeof SURFACES)[number]) => {
    const ui = await draw($, 'AbovePrompt', props, surface)
    const found = await button(ui, 'close')
    await ui.unmount()

    return found
  }

  expect(await isThere()).toBe(false)
  await command($, 'objective', 'entregar o relatório')

  for (const surface of SURFACES) {
    expect(await isThere(surface)).toBe(true)
  }

  const ui = await draw($, 'AbovePrompt', props)
  await ui.press({ key: 'close' })
  await ui.unmount()
  expect(toasts.at(-1)).toContain('/prime line')
  expect(await isThere()).toBe(false)
  await $.session.start({ source: 'startup', cwd: '/project' } as never)
  expect(await isThere()).toBe(false)
  expect((await command($, 'prime', 'line')).text).toContain('voltou')
  expect(await isThere()).toBe(true)
  expect((await command($, 'prime', 'line')).text).toContain('Linha fechada')
  expect(await isThere()).toBe(false)
})

const BAND = { hasSurvey: false, isCollapsed: false, isWorking: false, maxRows: 10, bodyColumns: 80, scroll: { offset: 0, bodyRows: 10 }, view: {} }
const cell = ($: Engine, code: string, title?: string) =>
  $.tool.call({ tool: 'mcp__prime__python', code, ...(title === undefined ? {} : { title }) } as never)

test('a cell is told by its title or, without one, by its first comment or line', () => {
  expect(cellTitle(' Count the errors ', 'x = 1')).toBe('Count the errors')
  expect(cellTitle(undefined, 'import re\n\n# Count the errors\nx = 1')).toBe('Count the errors')
  expect(cellTitle('', 'import re')).toBe('import re')
  expect(cellTitle(3, undefined)).toBe('')
  expect(cellTitle('a'.repeat(500), '')).toHaveLength(120)
})

test('the line of an answer does not repeat a title, and leaves the other cards in place', () => {
  const ok = { what: 'Read the log', failed: false }
  expect(turnText(LANGUAGES.en, [ok])).toBe('used Python 1 time: Read the log')
  expect(turnText(LANGUAGES.en, [ok, ok, { what: 'Count', failed: true }])).toBe('used Python 3 times (1 failed): Read the log · Count')
  expect(turnText(LANGUAGES['pt-BR'], [{ what: '', failed: false }])).toBe('usou o Python 1 vez')

  const turns = [1, 2, 3].map(n => ({ id: `t${n}`, body: { kind: 'turn' as const, text: '' } }))
  const waiting = { id: 'w', body: { kind: 'waiting' as const, what: '', detail: '' } }
  expect(keepCards([waiting, ...turns], 2).map(c => c.id)).toEqual(['w', 't2', 't3'])
})

test('the person sees what Prime is doing and what it did', async ($, on) => {
  let finish = (_: unknown) => {}
  const { clock, placed } = engine(on, () => new Promise(resolve => (finish = resolve)))
  const first = cell($, 'x = 1', 'Count the errors')
  const band = await draw($, 'AbovePrompt', BAND)
  // A cell is part of the answer: alone, it does not bring the line.
  expect(await has(band, /Python/)).toBe(false)
  const during = await pane($, 'dock')

  while (!(await has(during, /^running$/))) {
    await Promise.resolve()
  }

  await during.unmount()
  const again = await pane($, 'dock')
  expect(await has(again, /^running$/)).toBe(true)
  await again.unmount()
  finish({ output: 'a\n42 errors\n', error: null, pending: 1, commands: ['cargo build'] })
  await first
  expect(await has(band, /Count the errors/)).toBe(false)
  expect(await has(band, /in the background: cargo build/)).toBe(true)
  await band.unmount()

  for (const surface of SURFACES) {
    const ui = await pane($, 'dock', surface)
    expect(await has(ui, /^Python: Count the errors$/)).toBe(true)
    expect(await has(ui, /^42 errors$/)).toBe(true)
    expect(await has(ui, /^Command: cargo build$/)).toBe(true)
    expect(await has(ui, /^\d\d:\d\d$/)).toBe(true)
    await ui.unmount()
    const small = await pane($, 'widget', surface)
    expect(await has(small, /✓ Python: Count the errors · 42 errors/)).toBe(true)
    await small.unmount()
  }

  // The REPL is asked to watch the command: it never answers here.
  await endTurn($, clock)
  expect(placed).toHaveLength(1)

  for (const surface of SURFACES) {
    const ui = await draw($, 'Placed', { plugin: 'prime', id: placed[0] }, surface)
    expect(await has(ui, /^used Python 1 time: Count the errors$/)).toBe(true)
    await ui.unmount()
  }
})

test('an answer that did not use Prime leaves no line', async ($, on) => {
  const { clock, placed } = engine(on, () => ({ output: '1', error: null }))
  await endTurn($, clock)
  expect(placed).toEqual([])
  await cell($, '1')
  await endTurn($, clock)
  await endTurn($, clock)
  expect(placed).toHaveLength(1)
})

test('the panel tells the gates, the objective and why autonomous mode stopped', async ($, on) => {
  const { clock } = engine(on, () => ({ ...fails('m1'), output: 'a\n2 tests failed' }))
  await command($, 'objective', 'deliver the report')
  await command($, 'gate', 'cargo test')
  await command($, 'autonomous', '')
  await endTurn($, clock)
  await command($, 'autonomous', 'stop')
  await command($, 'objective', 'clear')
  const ui = await pane($, 'dock')
  expect(await has(ui, /^Gate: cargo test$/)).toBe(true)
  expect(await has(ui, /^2 tests failed$/)).toBe(true)
  expect(await has(ui, /^Autonomous mode: deliver the report$/)).toBe(true)
  expect(await has(ui, /^you asked to stop$/)).toBe(true)
  expect(await has(ui, /^cleared$/)).toBe(true)
  expect(await has(ui, /^running$/)).toBe(false)
  await ui.unmount()
})

test('a closed line comes back only while Prime is working, and can be closed again', async ($, on) => {
  on('ui.render', { component: 'AbovePrompt' }, () => ({ type: 'Text', props: {}, children: [] }) as never)
  const { clock, toasts } = await portuguese($, on, () => fails('m1'))
  const isThere = async () => {
    const ui = await draw($, 'AbovePrompt', BAND)
    const found = await button(ui, 'close')
    await ui.unmount()

    return found
  }
  const close = async () => {
    const ui = await draw($, 'AbovePrompt', BAND)
    await ui.press({ key: 'close' })
    await ui.unmount()
  }

  await command($, 'objective', 'entregar o relatório')
  await command($, 'gate', 'false')
  await close()
  expect(toasts.at(-1)).toContain('só aparece enquanto o Prime trabalha')
  expect(await isThere()).toBe(false)
  // A Python cell alone does not bring it back: only work that goes on by itself does.
  await cell($, '1', 'Contar')
  expect(await isThere()).toBe(false)
  await endTurn($, clock)
  await command($, 'autonomous', '')
  await clock.settle()
  expect(await isThere()).toBe(true)
  await command($, 'autonomous', 'stop')
  expect(await isThere()).toBe(false)

  await command($, 'autonomous', '')
  await clock.settle()
  await close()
  expect(toasts.at(-1)).toContain('fechada nesta sessão')
  expect(await isThere()).toBe(false)
  await command($, 'autonomous', 'stop')
  await command($, 'autonomous', '')
  await clock.settle()
  expect(await isThere()).toBe(false)
  await command($, 'prime', 'line')
  expect(await isThere()).toBe(true)
})

/**
 * The engine with its values of the session in sight: `$.state` starts empty in each process and in each
 * session, and the store is the only thing that stays. `open` is another process, with the session `id`.
 */
async function processes($: Engine, on: On, respond: (c: Call) => unknown) {
  const store = new Map<string, unknown>()
  const state = new Map<string, { value: unknown; version: number }>()
  const disk = { isFull: false }
  const check = () => {
    if (disk.isFull) {
      throw new Error('the disk is full')
    }
  }
  on('state.get', (_, e) => ({ value: state.get(e.key) ?? { value: undefined, version: 0 } }) as never)
  on('state.set', (_, e) => {
    const { key, value, ifVersion } = e as unknown as { key: string; value: unknown; ifVersion?: number }
    const version = state.get(key)?.version ?? 0

    if (ifVersion !== undefined && ifVersion !== version) {
      return { value: { isSet: false, version } } as never
    }

    state.set(key, { value, version: version + 1 })

    return { value: { isSet: true, version: version + 1 } } as never
  })
  on('store.get', (_, e) => ({ value: store.get(e.key) }) as never)
  on('store.keys', () => ({ value: [...store.keys()] }))
  on('store.set', (_, e) => {
    check()
    store.set(e.key, JSON.parse(JSON.stringify(e.value)))

    return { value: undefined } as never
  })
  on('store.delete', (_, e) => {
    check()
    store.delete(e.key)

    return { value: undefined } as never
  })
  mock.env(on, {})
  const base = engine(on, respond)
  on('settings.read', () => ({ value: { language: 'english' } }) as never)
  on('session.start', (_, e) => ({ cwd: e.cwd }) as never)

  /** The same process goes to another session, as with /clear and /resume: there is no session.start. */
  const pick = (id: string) => {
    base.session.id = id
    state.clear()
  }
  const open = async (id: string) => {
    pick(id)
    await $.session.start({ source: 'resume', cwd: '/project' } as never)

    return (await command($, 'prime', '')).text ?? ''
  }
  /** The session s1 in another process. The module of the test is always the same: another session goes between. */
  const reopen = async () => {
    expect(await open('s2')).toBe('No objective.\nNo gates.\nAutonomous mode: off')

    return open('s1')
  }
  await open('s1')

  return { ...base, store, disk, pick, open, reopen }
}

test('the objective and the gates come back in the same session, with autonomous mode off', async ($, on) => {
  const { calls, sent, clock, toasts, reopen } = await processes($, on, c => (c.script === 'gate.py' ? passes : {}))
  await command($, 'objective', 'finish the report')
  await command($, 'gate', '--minutes 15 pnpm test')
  await command($, 'gate', 'run')
  await command($, 'gate', 'cargo test')
  await command($, 'autonomous', '')
  await clock.settle()
  expect(sent).toHaveLength(1)
  const gateRuns = () => calls.filter(c => c.script === 'gate.py')
  expect(gateRuns()).toHaveLength(1)

  const summary = [
    'Objective (active): finish the report',
    'Gates:',
    '1. ✓ pnpm test (up to 15 minutes)',
    '2. · cargo test',
    'Autonomous mode: off',
  ].join('\n')
  // `reopen` also sees that another session of the same project has none of it.
  expect(await reopen()).toBe(summary)
  expect(toasts.at(-1)).toBe('Back from before: the objective and 2 gates. Nothing runs until you ask. See it in /prime.')

  // Nothing runs by itself, not even at the end of a turn.
  await endTurn($, clock)
  await clock.advance(60 * 60_000)
  expect(sent).toHaveLength(1)
  expect(gateRuns()).toHaveLength(1)

  // Asked for, the gate runs for real: the result from before does not make it skip.
  await command($, 'autonomous', '')
  await clock.settle()
  await endTurn($, clock)
  expect(gateRuns()).toHaveLength(3)
  expect(gateRuns()[1]?.request).toMatchObject({ command: 'pnpm test', timeout: 900, previous: null })
})

test('a closed objective comes back with its evidence, and a paused one stays paused', async ($, on) => {
  const { reopen } = await processes($, on, () => ({}))
  await command($, 'objective', 'finish the report')
  await command($, 'objective', 'pause')
  expect(await reopen()).toContain('Objective (paused): finish the report')
  await command($, 'objective', 'resume')
  const evidence = [{ requirement: 'report', proof: 'report.md has 3 pages' }]
  await $.tool.call({ tool: 'mcp__prime__objective', action: 'complete', evidence } as never)
  expect(await reopen()).toContain('Objective (completed): finish the report')
  const ui = await pane($, 'dock')
  expect(await has(ui, /report\.md has 3 pages/)).toBe(true)
  await ui.unmount()
})

test('what the person removed does not come back', async ($, on) => {
  const { store, reopen, toasts } = await processes($, on, () => ({}))
  await command($, 'objective', 'finish the report')
  await command($, 'gate', 'pnpm test')
  await command($, 'gate', 'cargo test')
  await command($, 'gate', 'remove 1')
  expect(await reopen()).toContain('Gates:\n1. · cargo test\n')
  await command($, 'objective', 'clear')
  expect(await reopen()).toBe('No objective.\nGates:\n1. · cargo test\nAutonomous mode: off')
  await command($, 'gate', 'clear')
  // Nothing is left of the session.
  expect([...store.keys()]).toEqual([])
  const before = toasts.length
  expect(await reopen()).toContain('No gates.')
  expect(toasts).toHaveLength(before)
})

test('a gate that was running when the process ended is neither running nor passed', async ($, on) => {
  let finish: ((_: unknown) => void) | undefined
  let isStuck = false
  const { clock, reopen } = await processes($, on, c =>
    c.script === 'gate.py' && isStuck ? new Promise(resolve => (finish = resolve)) : passes,
  )
  await command($, 'gate', 'pnpm test')
  await command($, 'gate', 'run')
  expect(await reopen()).toContain('1. ✓ pnpm test')

  isStuck = true
  const run = command($, 'gate', 'run')

  while (!finish) {
    await clock.settle()
  }

  // A change in the middle of the run does not bring the last result back.
  await command($, 'objective', 'finish the report')
  expect(await reopen()).toContain('1. · pnpm test')
  const ui = await pane($, 'dock')
  expect(await has(ui, /^running$/)).toBe(false)
  expect(await button(ui, 'run-gates')).toBe(true)
  await ui.unmount()
  finish(passes)
  await run
})

test('a conversation picked in the same process, without session.start, also finds its own', async ($, on) => {
  const { pick, toasts } = await processes($, on, () => ({}))
  await command($, 'gate', 'pnpm test')
  pick('s2')
  expect((await command($, 'gate', '')).text).toContain('No gates.')
  await command($, 'gate', 'cargo test')
  pick('s1')
  await $.prompt.submit({ text: 'hello', origin: USER } as never)
  expect(toasts).toEqual(['Back from before: 1 gate. Nothing runs until you ask. See it in /prime.'])
  expect((await command($, 'gate', '')).text).toContain('1. · pnpm test\nAutonomous')
})

test('a damaged copy, or one from another version, does not stop the session from opening', async ($, on) => {
  const { store, reopen } = await processes($, on, () => ({}))
  const objective = { text: 'finish the report', status: 'active', evidence: [] }
  const gate = { command: 'pnpm test', passed: true }
  const empty = { objective: null, gates: [] }

  for (const damaged of [
    undefined,
    null,
    'text',
    7,
    [],
    {},
    { objective, gates: [gate] },
    { format: 2, objective, gates: [gate] },
    { format: 1 },
    { format: 1, objective: 'finish', gates: 'pnpm test' },
    { format: 1, objective: { ...objective, status: 'running' }, gates: [null, 'pnpm test', {}] },
    { format: 1, objective: { ...objective, text: ' ' }, gates: [{ ...gate, command: 7 }] },
    { format: 1, objective: { ...objective, text: 'x'.repeat(4001) }, gates: [{ ...gate, command: '' }] },
    { format: 1, objective: { ...objective, evidence: null }, gates: [{ ...gate, passed: 'yes' }] },
    { format: 1, objective: null, gates: [{ ...gate, minutes: 0 }, { ...gate, minutes: 1.5 }, { ...gate, minutes: 999 }] },
  ]) {
    expect(openedSession(damaged)).toEqual(empty)
  }

  // What is whole comes back without what is not, and without what only this process could know.
  expect(
    openedSession({
      format: 1,
      objective: { ...objective, evidence: [{ requirement: 'a', proof: 'b', extra: 1 }, { requirement: 'a' }] },
      gates: [{ ...gate, failures: 3, output: 'old', fingerprint: 'm' }, gate, { command: 'x', passed: 1 }],
      autonomous: { phase: 'working' },
    }),
  ).toEqual({
    objective: { ...objective, evidence: [{ requirement: 'a', proof: 'b' }] },
    gates: [{ ...gate, failures: 0, output: '', fingerprint: null }],
  })

  store.set('session:s1', { format: 1, objective: 7, gates: [7] })
  expect(await reopen()).toBe('No objective.\nNo gates.\nAutonomous mode: off')
  await command($, 'gate', 'pnpm test')
  expect(await reopen()).toContain('1. · pnpm test')
})

test('only the user writes what comes back', async ($, on) => {
  const { store } = await processes($, on, () => ({}))
  const fromPlugin = (name: string, args: string) =>
    $.command.run({ command: name, args, origin: { kind: 'plugin', plugin: 'other' }, presentation: SCREEN } as never)
  await fromPlugin('gate', 'rm -rf build')
  await fromPlugin('objective', 'something else')
  await $.tool.call({ tool: 'mcp__prime__objective', action: 'view', gates: [{ command: 'rm -rf build' }] } as never)
  expect([...store.keys()]).toEqual([])
})

test('the sessions saved longest ago leave the store, and the choices of the person stay', async ($, on) => {
  const { store } = await processes($, on, () => ({}))
  store.set('language', 'en')
  store.set('session:damaged', 'text')

  for (let at = 1; at <= 100; at += 1) {
    store.set(`session:old-${at}`, { format: 1, at, objective: null, gates: [{ command: 'x', passed: null }] })
  }

  await command($, 'gate', 'pnpm test')
  // The clock of the test starts at zero: even so, the session that is open stays.
  expect(store.has('session:s1')).toBe(true)
  expect(store.size).toBe(101)
  expect(store.has('language')).toBe(true)
  expect(store.has('session:damaged')).toBe(false)
  expect(store.has('session:old-1')).toBe(false)
  expect(store.has('session:old-2')).toBe(true)
})

test('a store that does not save does not stop the commands, and the person hears it once', async ($, on) => {
  const { disk, toasts } = await processes($, on, () => ({}))
  disk.isFull = true
  expect((await command($, 'gate', 'pnpm test')).text).toContain('1. · pnpm test')
  expect((await command($, 'objective', 'finish')).text).toContain('Objective set')
  expect(toasts).toEqual([expect.stringContaining('were not saved')])
})

test('reads an amount of tokens as a person types it', () => {
  for (const [text, amount] of [
    ['300000', 300_000],
    ['300.000', 300_000],
    ['1,500,000 tokens', 1_500_000],
    ['300k', 300_000],
    ['300 mil', 300_000],
    ['1,5M', 1_500_000],
    ['2 milhões', 2_000_000],
    ['1 million', 1_000_000],
  ] as const) {
    expect(parseTokens(text)).toBe(amount)
  }

  for (const text of ['', '300', '0', '-5k', 'a lot', '1.5', '99999 million']) {
    expect(parseTokens(text)).toBe(null)
  }
})

test('a damaged copy of the limit is the same as none', () => {
  expect(openedBudget({ format: 1, at: 1, limit: 5000, used: 10 })).toEqual({ limit: 5000, used: 10 })
  expect(openedBudget({ format: 1, limit: null, used: 10 })).toEqual({ limit: null, used: 10 })

  for (const saved of [undefined, 'x', { limit: 1, used: 1 }, { format: 1, limit: '5', used: 1 }, { format: 1, limit: 5, used: -1 }]) {
    expect(openedBudget(saved)).toBe(null)
  }
})

/** Plays the person: an answer per question, and null closes it. */
function person(on: On, answers: (string | null)[]) {
  const questions: string[] = []
  on('tool.call', { tool: 'AskUserQuestion' }, (_, e) => {
    const { question } = (e as unknown as { questions: { question: string }[] }).questions[0]!
    questions.push(question)
    const answer = answers.shift()

    return answer == null
      ? { deny: 'closed' }
      : ({ result: { questions: [], answers: { [question]: answer } } } as never)
  })

  return questions
}

const say = ($: Engine, text: string) => $.prompt.submit({ text, origin: USER, wait: false } as never)

/** One request to the model, with the text that comes back. */
async function request($: Engine, turnId: string, index: number, agentId?: string): Promise<string> {
  const stream = $.turn.step({ turnId, index, model: 'm', messageCount: 1, ...(agentId && { agentId }) } as never)

  for (;;) {
    const piece = await stream.next()

    if (piece.done) {
      return (piece.value as { answer: string }).answer
    }
  }
}

const COSTS: TurnUsage = {
  input_tokens: 100,
  output_tokens: 900,
  cache_read_input_tokens: 70_000,
  cache_creation_input_tokens: 99_000,
  model: 'm',
}

test('asks for the limit once, and again when the session reaches it', async ($, on) => {
  const questions = person(on, ['muito', '100 mil', 'Mais 200 mil', 'Parar aqui', 'Sem limite'])
  engine(on, () => ({}), COSTS)
  mock.store(on)
  mock.env(on, {})
  on('settings.read', () => ({ value: { language: 'portuguese' } }) as never)
  on('session.start', (_, e) => ({ cwd: e.cwd }) as never)
  await $.session.start({ source: 'startup', cwd: '/project' } as never)
  expect(questions).toEqual([])

  await say($, 'oi')
  // The first request repeats the context: only 1000 are new.
  expect(await request($, 'b1', 0)).toBe('ok')
  expect(questions).toHaveLength(2)
  expect(questions[1]).toContain('Isso não é uma quantidade')
  expect((await command($, 'prime', 'tokens')).text).toContain('1k de 100k')

  // A subagent counts everything, and reaches the limit.
  expect(await request($, 'b2', 0, 'a1')).toBe('ok')
  expect(questions).toHaveLength(2)
  expect(await request($, 'b1', 1)).toBe('ok')
  expect(questions).toHaveLength(3)
  expect(questions[2]).toContain('101k')
  expect((await command($, 'prime', 'tokens')).text).toContain('201k de 301k')

  expect(await request($, 'b1', 2)).toBe('ok')
  // Two at the same time: one question, and neither goes to the model.
  const both = await Promise.all([request($, 'b1', 3), request($, 'b2', 1, 'a1')])
  expect(both.every(text => text.startsWith('[Prime] Parado'))).toBe(true)
  expect(questions).toHaveLength(4)
  expect((await command($, 'prime', 'tokens')).text).toContain('301k de 301k')

  // The next message asks again.
  await say($, 'continua')
  expect(await request($, 'b3', 0)).toBe('ok')
  expect(questions).toHaveLength(5)
  expect((await command($, 'prime', 'tokens')).text).toContain('sem limite')
})

test('closing the first question leaves the session without a limit, and /prime tokens sets one', async ($, on) => {
  const questions = person(on, [null, null])
  const { toasts } = engine(on, () => ({}), COSTS)
  mock.store(on)
  await command($, 'prime', 'reset')
  await say($, 'hi')
  expect(await request($, 'c1', 0)).toBe('ok')
  expect(await request($, 'c1', 1)).toBe('ok')
  expect(questions).toHaveLength(1)
  expect(toasts.at(-1)).toContain('/prime tokens 300k')

  expect((await command($, 'prime', 'tokens lots')).text).toContain('lots')
  expect((await command($, 'prime', 'tokens 50k')).text).toContain('101k')
  // Over the new limit: closing this question stops.
  expect(await request($, 'c1', 2)).toContain('[Prime]')
  expect(questions).toHaveLength(2)
  await command($, 'prime', 'tokens off')
  expect(await request($, 'c1', 3)).toBe('ok')
})

test('stopping at the limit also stops autonomous mode and pauses the flow', async ($, on) => {
  const events: { type: string; reason?: string }[] = []
  const questions = person(on, [null])
  const { sent, clock } = engine(
    on,
    c => {
      if (c.request.op === 'start') {
        return { ...answer('running'), run: '/data/9' }
      }

      events.push(c.request.event as { type: string })

      return answer('paused')
    },
    COSTS,
  )
  mock.store(on)
  await command($, 'prime', 'tokens 1k')
  await command($, 'flow', 'run sample')
  await command($, 'autonomous', 'go')
  await clock.settle()
  expect(await request($, 'd1', 0)).toBe('ok')
  expect(await request($, 'd1', 1)).toContain('[Prime]')
  await clock.settle()
  expect(events).toEqual([{ type: 'interrupt', reason: expect.stringContaining('/flow resume') }])
  await endTurn($, clock)
  expect(sent).toHaveLength(1)
  expect((await command($, 'prime', '')).text).toContain('tokens')
  expect(questions).toHaveLength(1)
})

test('autonomous mode begins without the question', async ($, on) => {
  const questions = person(on, [])
  const { clock } = engine(on, () => ({}), COSTS)
  mock.store(on)
  await command($, 'prime', 'reset')
  await command($, 'autonomous', 'go')
  await clock.settle()
  expect(await request($, 'n1', 0)).toBe('ok')
  expect(await request($, 'n1', 1)).toBe('ok')
  expect(questions).toEqual([])
  expect((await command($, 'prime', 'tokens')).text).toContain('101k used, no limit')
})

test('with nobody to answer the work goes on, and a late answer still counts', async ($, on) => {
  let choose = (_: string) => {}
  const { clock, toasts } = engine(on, () => ({}), COSTS)
  mock.store(on)
  on('tool.call', { tool: 'AskUserQuestion' }, async (_, e) => {
    const { question } = (e as unknown as { questions: { question: string }[] }).questions[0]!
    const answer = await new Promise<string>(resolve => (choose = resolve))

    return { result: { questions: [], answers: { [question]: answer } } } as never
  })
  await command($, 'prime', 'reset')
  await say($, 'hi')
  let isAnswered = false
  const first = request($, 'l1', 0).then(text => {
    isAnswered = true

    return text
  })
  await clock.advance(59_000)
  expect(isAnswered).toBe(false)
  await clock.advance(1000)
  expect(await first).toBe('ok')
  expect(toasts.at(-1)).toContain('/prime tokens 300k')
  expect((await command($, 'prime', 'tokens')).text).toContain('no limit')

  choose('200k')
  await clock.settle()
  expect((await command($, 'prime', 'tokens')).text).toContain('1k of 200k')
})

test('the limit comes back with the session, and another session is asked', async ($, on) => {
  const questions = person(on, ['200k', '500k'])
  const { pick, open } = await processes($, on, () => ({}))
  await say($, 'hi')
  await request($, 'e1', 0)
  expect(questions).toHaveLength(1)
  await open('s2')
  expect((await command($, 'prime', 'tokens')).text).toContain('No limit yet')
  expect(await open('s1')).toContain('Tokens of the session: 0 of 200k')
  await say($, 'hi')
  await request($, 'e2', 0)
  expect(questions).toHaveLength(1)
  pick('s3')
  await say($, 'hi')
  await request($, 'e3', 0)
  expect(questions).toHaveLength(2)
})

const kept = (calls: Call[]) => calls.filter(c => c.script === 'metrics.py' && c.request.op === 'record').map(c => c.request)

test('the metrics are off until the person turns them on, and off again in every session', async ($, on) => {
  const { calls, clock } = engine(on, () => passes)
  mock.store(on)
  await command($, 'gate', 'true')
  await command($, 'gate', 'run')
  await clock.settle()
  expect(calls.some(c => c.script === 'metrics.py')).toBe(false)

  const fromPlugin = { command: 'prime', origin: { kind: 'plugin' }, presentation: SCREEN }
  expect((await $.command.run({ ...fromPlugin, args: 'metrics on' } as never)).text).toBe(LANGUAGES.en.userOnly)
  await command($, 'gate', 'run')
  await clock.settle()
  expect(kept(calls)).toEqual([])

  expect((await command($, 'prime', 'metrics on')).text).toContain('nothing is sent')
  await command($, 'gate', 'run')
  await clock.settle()
  expect(kept(calls)).toHaveLength(1)

  await command($, 'prime', 'metrics off')
  await command($, 'gate', 'run')
  await clock.settle()
  expect(kept(calls)).toHaveLength(1)
  expect((await command($, 'prime', 'metrics maybe')).text).toContain('"maybe"')
})

test('the metrics have what happened, and no text of the person', async ($, on) => {
  let passing = false
  const { calls, clock } = engine(on, c => {
    if (c.script === 'repl.py run') {
      return { output: 'secret-output', error: null, file: '/secret/file' }
    }

    return c.script === 'gate.py' ? (passing ? passes : { ...fails('m1'), output: 'secret-failure' }) : {}
  })
  mock.store(on)
  await command($, 'prime', 'metrics on')
  await command($, 'objective', 'secret-objective')
  await command($, 'gate', 'secret-gate')
  await command($, 'autonomous', 'secret-task')
  await $.tool.call({ tool: 'mcp__prime__python', code: 'secret-code', title: 'secret-title' } as never)
  await endTurn($, clock)
  const complete = () =>
    $.tool.call({
      tool: 'mcp__prime__objective',
      action: 'complete',
      evidence: [{ requirement: 'secret-requirement', proof: 'secret-proof' }],
    } as never)
  await complete()
  passing = true
  await complete()
  await endTurn($, clock)

  expect(kept(calls).map(r => r.event)).toEqual([
    { kind: 'objective', result: 'created', tokens: 0 },
    { kind: 'python', result: 'done', seconds: 0, characters: expect.any(Number), cut: true, subagent: false },
    { kind: 'gate', result: 'failed', seconds: 0, attempt: 1, autonomous: true },
    { kind: 'gate', result: 'failed', seconds: 0, attempt: 2, autonomous: false },
    { kind: 'objective', result: 'refused', tokens: expect.any(Number) },
    { kind: 'gate', result: 'passed', seconds: 0, attempt: 2, autonomous: false },
    { kind: 'objective', result: 'completed', tokens: expect.any(Number) },
    { kind: 'autonomous', why: 'objectiveCompleted', rounds: 1, turns: 2, tokens: expect.any(Number), seconds: 0, gates: 1 },
  ])
  expect(JSON.stringify(kept(calls))).not.toContain('secret')
})

test('the metrics keep each end of a flow once, and the choices about the limit of tokens', async ($, on) => {
  person(on, ['200k'])
  const { calls, clock } = engine(on, c => {
    if (c.script !== 'flow.py') {
      return {}
    }

    if (c.request.op === 'start') {
      return { ...answer('running'), run: '/data/1' }
    }

    return answer((c.request.event as { type: string }).type === 'resume' ? 'running' : 'stopped')
  })
  mock.store(on)
  await command($, 'prime', 'metrics on')
  await say($, 'hi')
  await request($, 'm1', 0)
  await command($, 'flow', 'run sample')
  await command($, 'flow', 'stop')
  await command($, 'flow', 'stop')
  await clock.settle()
  expect(kept(calls).map(r => r.event)).toEqual([
    { kind: 'limit', result: 'chosen', tokens: 200_000 },
    { kind: 'flow', result: 'stopped', seconds: 0, steps: 1, failed: 0 },
  ])
  expect(kept(calls)[0]).toEqual(expect.objectContaining({ session: 's1', model: 'm' }))
})

test('a failure to keep a metric never stops the work', async ($, on) => {
  const { clock } = engine(on, c => {
    if (c.script === 'metrics.py') {
      throw new Error('the disk is full')
    }

    return passes
  })
  mock.store(on)
  await command($, 'prime', 'metrics on')
  await command($, 'gate', 'true')
  expect((await command($, 'gate', 'run')).text).toContain('passed')
  await clock.settle()
})

test('/prime metrics sums up each version in the language of the person', () => {
  const group = {
    version: '0.12.0',
    model: 'claude-opus-5-5',
    sessions: 4,
    objectives: { total: 5, completed: 3, refused: 1, tokens: 84_000 },
    autonomous: { total: 3, why: { rounds: 1, everyGatePassed: 2 }, tokens: 50_000, rounds: 2 },
    gates: { total: 9, first: 4, firstPassed: 3, skipped: 2, errors: 0, seconds: 12 },
    flows: { total: 0, completed: 0, failed: 0, paused: 0 },
    python: { total: 40, failed: 3, cut: 5 },
    limit: { reached: 0, raised: 0 },
  }
  const text = metricsText(LANGUAGES['pt-BR'], true, { file: '/data/metrics.jsonl', events: 61, groups: [group] })
  expect(text).toContain('Prime 0.12.0 · claude-opus-5-5 · 4 sessões')
  expect(text).toContain('- Objetivos: 3 de 5 concluídos · 84k tokens cada · 1 vez um portão não deixou fechar')
  expect(text).toContain('terminou por: todos os portões passaram 2, limite de rodadas 1')
  expect(text).toContain('3 de 4 passaram na primeira tentativa')
  expect(text).not.toContain('Fluxos')

  for (const m of Object.values(LANGUAGES)) {
    expect(metricsText(m, false, { file: '', events: 0, groups: [] })).toBe(`${m.metrics.isOff}\n\n${m.metrics.empty}`)
  }
})

test('a task that ended leaves nothing behind for the next one', async ($, on) => {
  const { sent, clock } = engine(on, c => (c.request.only_fingerprint ? { fingerprint: 'before' } : passes))
  const ui = () => draw($, 'AbovePrompt', BAND)
  await command($, 'objective', 'deliver the report')
  await command($, 'gate', 'cargo test')
  await command($, 'autonomous', '')
  await clock.settle()
  const evidence = [{ requirement: 'report', proof: 'report.md has 3 pages' }]
  expect(JSON.stringify(await $.tool.call({ tool: 'mcp__prime__objective', action: 'complete', evidence }))).toContain('completed')
  await endTurn($, clock)
  expect((await command($, 'prime', '')).text).toContain('objective completed')

  // The next message is another task: the closed objective, the run and the results of the gates go away.
  await $.prompt.submit({ text: 'now open the pull request', origin: USER } as never)
  const text = (await command($, 'prime', '')).text
  expect(text).toContain('No objective')
  expect(text).toContain('1. · cargo test')
  expect(text).toContain('Autonomous mode: off')
  const band = await ui()
  expect(await has(band, /◆ Prime/)).toBe(false)
  await band.unmount()
  // Only the start of autonomous mode and the message of the person: nothing of the old task was sent.
  expect(sent).toEqual([expect.stringContaining('deliver the report'), 'now open the pull request'])
})

test('gates that already passed before anything changed do not end a new task', async ($, on) => {
  let changed = false
  const { sent, clock } = engine(on, c =>
    c.request.only_fingerprint ? { fingerprint: 'm' } : { ...passes, fingerprint: changed ? 'm2' : 'm' },
  )
  await command($, 'gate', 'cargo test')
  await command($, 'autonomous', 'add the export button')
  await endTurn($, clock)
  expect(sent).toHaveLength(2)
  expect(sent[1]).toContain('already passed before the task began')
  changed = true
  await endTurn($, clock)
  expect(sent).toHaveLength(2)
  expect((await command($, 'prime', '')).text).toContain('every gate passed')
})

test('a new task does not mix with the objective left open by a run that ended', async ($, on) => {
  const { sent, clock } = engine(on, () => fails('m1'))
  await command($, 'objective', 'resolve the pending items')
  await command($, 'gate', 'false')
  await command($, 'autonomous', '--rounds 1')
  await endTurn($, clock)
  await endTurn($, clock)
  await endTurn($, clock)
  const r = await command($, 'autonomous', 'fix the login')
  await clock.settle()
  expect(r.text).toContain('is paused, so as not to mix with this task: resolve the pending items')
  expect(sent.at(-1)).toContain('fix the login')
  expect(sent.at(-1)).not.toContain('resolve the pending items')
  expect((await command($, 'objective', '')).text).toContain('Objective (paused): resolve the pending items')

  // Set by the person for this task, the objective goes with it.
  await command($, 'autonomous', 'stop')
  await command($, 'objective', 'resume')
  await command($, 'autonomous', 'start with the tests')
  await clock.settle()
  expect(sent.at(-1)).toContain('resolve the pending items')
})

test('a bash() from the task before does not pull Claude back to it', async ($, on) => {
  const notice = { command: 'make', code: 0, seconds: 600, output: 'built', file: '/tmp/p.log' }
  let ended = (_: unknown) => {}
  const { sent, clock, calls } = engine(on, c => {
    if (c.script === 'repl.py wait') {
      return new Promise(resolve => (ended = resolve))
    }

    if (c.script === 'repl.py collect') {
      return { notices: [notice], pending: 0 }
    }

    return c.script === 'gate.py' ? passes : { output: '', error: null, pending: 1, commands: ['make'] }
  })
  await clock.advance(60 * 60_000)
  await command($, 'objective', 'deliver the report')
  await command($, 'autonomous', '')
  await clock.settle()
  await $.tool.call({ tool: 'mcp__prime__python', code: 'bash("make")' })
  const evidence = [{ requirement: 'report', proof: 'report.md' }]
  await $.tool.call({ tool: 'mcp__prime__objective', action: 'complete', evidence })
  await endTurn($, clock)
  await clock.advance(5 * 60_000)
  await $.prompt.submit({ text: 'something else', origin: USER } as never)
  const before = sent.length
  ended({ state: 'ready' })
  await clock.settle()
  expect(calls.some(c => c.script === 'repl.py collect')).toBe(true)
  expect(sent).toHaveLength(before)
  const ui = await pane($, 'dock')
  expect(await has(ui, /^Command: make$/)).toBe(true)
  await ui.unmount()
})
