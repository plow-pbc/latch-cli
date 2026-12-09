import { expect, test } from 'claude-code/testing'
import { mock } from 'claude-code/testing'

type Hooks = Parameters<Parameters<typeof test>[1]>[1]

const start = async ($: Parameters<Parameters<typeof test>[1]>[0], on: Hooks) => {
  on('session.start', (_, e) => ({ cwd: e.cwd }))
  await $.session.start({ cwd: '/', surface: 'terminal', isInteractive: true })
}

const connected = (on: Hooks) => {
  on('mcp.connect', (_, e) => ({ value: { isConnected: true, server: e.server } }))
}

const answer = (value: object) => ({ value: { content: [{ type: 'text', text: JSON.stringify({ protocol: 1, ...value }) }] } })

// The inbox as `plow mcp claude` answers it: the first of `turns` handed out
// on every ask until it is acknowledged; what was submitted and acknowledged.
const inbox = (on: Hooks, turns: { id: string; text: string }[], drops = 0) => {
  connected(on)
  const seen = { submitted: [] as string[], acked: [] as string[], order: [] as string[] }
  on('ui.status', () => ({ value: undefined }))
  on('state.set', (_, e, next) => (seen.order.push('record'), next(e)))
  on('mcp.call', (_, e) => {
    const args = e.args as { op: string; id?: string; protocol: number }
    expect([e.server, e.tool, args.protocol]).toEqual(['plow', 'inbox', 1])
    if (args.op === 'idle') {
      seen.order.push('idle')
      return answer({})
    }
    if (args.op === 'ack') {
      seen.acked.push(args.id!)
      if (turns[0]?.id === args.id) turns.shift()
      return answer({})
    }
    return answer({ turn: turns[0] ?? null })
  })
  // The first `drops` submits a prompt hook drops.
  on('prompt.submit', (_, e) => {
    seen.submitted.push(e.text)
    seen.order.push('submit')
    return seen.submitted.length <= drops ? { drop: 'not now' } : { text: e.text, origin: e.origin }
  })
  return seen
}

test('each turn is submitted once and acknowledged', async ($, on) => {
  const clock = mock.clock(on)
  const seen = inbox(on, [
    { id: 't-1', text: '<plow-message>hi</plow-message>' },
    { id: 't-2', text: '<plow-message>again</plow-message>' },
  ])
  await start($, on)
  await clock.advance(1_000)
  expect(seen.submitted).toEqual([expect.stringContaining('>hi<'), expect.stringContaining('>again<')])
  expect(seen.acked).toEqual(['t-1', 't-2'])
  // An id recorded before its submit is taken could make a reload skip the turn.
  expect(seen.order).toEqual(['submit', 'record', 'submit', 'record'])
})

test('a turn handed out again after a reload is acknowledged, not submitted twice', async ($, on) => {
  const clock = mock.clock(on)
  on('state.get', () => ({ value: { value: { shape: 'last-1', value: 't-1' }, version: 1 } }))
  const seen = inbox(on, [{ id: 't-1', text: 'x' }])
  await start($, on)
  await clock.advance(1_000)
  expect(seen.submitted).toEqual([])
  expect(seen.acked).toEqual(['t-1'])
})

test('a submit a hook drops is not acknowledged: the turn comes again and goes in', async ($, on) => {
  const clock = mock.clock(on)
  const seen = inbox(on, [{ id: 't-1', text: 'x' }], 1)
  await start($, on)
  await clock.advance(1_000)
  expect(seen.submitted.length).toBe(1)
  expect(seen.acked).toEqual([])
  // Not recorded as taken, so a reload now submits it again.
  expect(seen.order).toEqual(['submit'])
  await clock.advance(6_000)
  expect(seen.submitted.length).toBe(2)
  expect(seen.acked).toEqual(['t-1'])
})

const ended = (agentId?: string) => ({ answer: '', durationMs: 1, isAborted: false, turnId: 'turn-1', reason: 'answer' as const, agentId })

test("the session's turn ending is told to the server, a subagent's is not", async ($, on) => {
  const clock = mock.clock(on)
  on('turn.complete', (_, e) => ({ text: e.answer }))
  const seen = inbox(on, [{ id: 't-1', text: 'x' }])
  await start($, on)
  await clock.advance(1_000)
  await $.turn.complete(ended('agt-sub'))
  expect(seen.order).toEqual(['submit', 'record'])
  await $.turn.complete(ended())
  expect(seen.order).toEqual(['submit', 'record', 'idle'])
})

test("a turn end the server didn't take is told again, once", async ($, on) => {
  const clock = mock.clock(on)
  connected(on)
  on('ui.status', () => ({ value: undefined }))
  on('turn.complete', (_, e) => ({ text: e.answer }))
  let idles = 0
  on('mcp.call', (_, e) => {
    if ((e.args as { op: string }).op !== 'idle') return answer({ turn: null })
    idles += 1
    return idles <= 2 ? { value: { isError: true, content: [{ type: 'text', text: '{}' }] } } : answer({})
  })
  await start($, on)
  await clock.advance(1_000)
  await $.turn.complete(ended())
  expect(idles).toBe(2)
  await $.turn.complete(ended())
  expect(idles).toBe(3)
})

test('a session that does not receive tells no turn end', async ($, on) => {
  const clock = mock.clock(on)
  let calls = 0
  connected(on)
  on('turn.complete', (_, e) => ({ text: e.answer }))
  const error = { code: 'folder_in_use', message: 'Not here.' }
  on('mcp.call', () => (calls++, { value: { isError: true, content: [{ type: 'text', text: JSON.stringify({ error }) }] } }))
  on('ui.status', () => ({ value: undefined }))
  on('ui.toast', () => ({ value: undefined }))
  await start($, on)
  await clock.advance(1_000)
  await $.turn.complete(ended())
  expect(calls).toBe(1)
})

test('the model is never offered the inbox tool', async ($, on) => {
  inbox(on, [])
  await start($, on)
  expect(await $.tool.offer({ tool: 'mcp__plow__inbox' })).toMatchObject({ isOffered: false })
})

test('a server that fails is told once, and the warning clears when it answers', async ($, on) => {
  const clock = mock.clock(on)
  let up = false
  const shown = { status: [] as (string | undefined)[], toasts: [] as string[], notices: [] as string[] }
  connected(on)
  on('mcp.call', () => {
    if (!up) throw new Error('no connected MCP tool "inbox" on a server named "plow"')
    return answer({ turn: null })
  })
  on('ui.status', (_, e) => (shown.status.push(e.text), { value: undefined }))
  on('ui.toast', (_, e) => (shown.toasts.push(e.text), { value: undefined }))
  on('prompt.submit', (_, e) => (shown.notices.push(e.text), { text: e.text, origin: e.origin }))
  await start($, on)
  await clock.advance(60_000)
  expect(shown.status).toEqual(['not connected'])
  expect(shown.toasts.length).toBe(1)
  expect(shown.notices).toEqual([expect.stringContaining('Run `plow install claude`')])
  up = true
  await clock.advance(6_000)
  expect(shown.status).toEqual(['not connected', undefined])
})

test('a protocol the server does not speak is told with the fix', async ($, on) => {
  const clock = mock.clock(on)
  connected(on)
  const notices: string[] = []
  const error = { code: 'protocol_mismatch', message: "plow's plugin in this session speaks protocol 1, and its server speaks 2." }
  on('mcp.call', () => ({ value: { isError: true, content: [{ type: 'text', text: JSON.stringify({ error }) }] } }))
  on('ui.status', () => ({ value: undefined }))
  on('ui.toast', () => ({ value: undefined }))
  on('prompt.submit', (_, e) => (notices.push(e.text), { text: e.text, origin: e.origin }))
  await start($, on)
  await clock.advance(30_000)
  expect(notices).toEqual([expect.stringContaining('its server speaks 2')])
  expect(notices[0]).toContain('Run `plow install claude`')
})

for (const [code, status] of [
  ['folder_in_use', ['another session here receives']],
  ['receiving_off', []],
] as const) {
  test(`a session refused with ${code} stops asking, and isn't sent a prompt`, async ($, on) => {
    const clock = mock.clock(on)
    connected(on)
    const shown = { calls: 0, status: [] as (string | undefined)[], toasts: [] as string[], notices: [] as string[] }
    const error = { code, message: 'Not here.', next: 'Do this.' }
    on('mcp.call', () => (shown.calls++, { value: { isError: true, content: [{ type: 'text', text: JSON.stringify({ error }) }] } }))
    on('ui.status', (_, e) => (shown.status.push(e.text), { value: undefined }))
    on('ui.toast', (_, e) => (shown.toasts.push(e.text), { value: undefined }))
    on('prompt.submit', (_, e) => (shown.notices.push(e.text), { text: e.text, origin: e.origin }))
    await start($, on)
    await clock.advance(60_000)
    expect(shown.calls).toBe(1)
    expect(shown.status).toEqual(status)
    expect(shown.toasts).toEqual(status.length ? ['Not here. Do this.'] : [])
    expect(shown.notices).toEqual([])
  })
}

for (const reason of ['unlisted', 'disabled', 'unapproved', 'policy'] as const) {
  test(`a server Claude marks ${reason} gets no calls and no warnings`, async ($, on) => {
    const clock = mock.clock(on)
    const shown = { calls: 0, notices: [] as string[] }
    on('mcp.connect', () => ({ value: { isConnected: false, reason, message: 'Server not available in this session' } }))
    on('mcp.call', () => (shown.calls++, { value: { content: [], isError: true } }))
    on('prompt.submit', (_, e) => (shown.notices.push(e.text), { text: e.text, origin: e.origin }))
    await start($, on)
    await clock.advance(30_000)
    expect(shown).toEqual({ calls: 0, notices: [] })
  })
}
