import { expect, test } from 'claude-code/testing'

type Hooks = Parameters<Parameters<typeof test>[1]>[1]

// A session whose environment is `env` and whose `~/.plow/agent.env` holds
// `agentEnv` (none when undefined); what it set and ran, in order.
const session = (on: Hooks, env: Record<string, string>, agentEnv?: string, clientOnly = false) => {
  const seen: string[] = []
  const vars: Record<string, string> = { HOME: '/h', PATH: '/usr/bin', ...env }
  on('env.get', (_, e) => ({ value: vars[e.name] }))
  on('fs.exists', (_, e) => ({ value: clientOnly && e.path === '/h/.latch/plugins/client-only' }))
  on('fs.read', (_, e) => {
    if (e.path !== '/h/.plow/agent.env' || agentEnv === undefined) throw new Error('ENOENT')
    return { value: agentEnv }
  })
  on('env.set', (_, e) => {
    seen.push(`set ${e.name}=${e.value}`)
    return { value: {} }
  })
  on('tool.call', (_, e) => {
    seen.push(`run ${(e as { command?: string }).command}`)
    return { result: { stdout: 'ok', stderr: '', interrupted: false } } as never
  })
  return seen
}

test("on a Mac the session's first Bash command runs latch as the agent, set up once", async ($, on) => {
  const seen = session(on, {}, '# plow-agent-uid: a1\nPLOW_API_BASE=http://plow.test\nPLOW_AGENT_TOKEN=tok\n')
  await $.tool.call({ tool: 'Bash', command: 'latch status' })
  await $.tool.call({ tool: 'Bash', command: 'ls' })
  expect(seen).toEqual([
    'set LATCH_STATE_DIR=/h/.plow/latch',
    'set PLOW_AGENT_TOKEN=tok',
    'set PLOW_API_BASE=http://plow.test',
    'set PATH=/usr/bin:/h/.local/bin',
    'run latch status',
    'run ls',
  ])
})

test('a token already in the environment keeps its own base, and latch gets the folder', async ($, on) => {
  const seen = session(
    on,
    { PLOW_AGENT_TOKEN: 'env-tok', PATH: '/h/.local/bin' },
    'PLOW_API_BASE=http://other\nPLOW_AGENT_TOKEN=tok\n',
  )
  await $.tool.call({ tool: 'Bash', command: 'ls' })
  expect(seen).toEqual(['set LATCH_STATE_DIR=/h/.plow/latch', 'run ls'])
})

test('with no credential at all latch still gets the agent\'s folder, never the owner\'s', async ($, on) => {
  const seen = session(on, { PATH: '/h/.local/bin' })
  await $.tool.call({ tool: 'Bash', command: 'ls' })
  expect(seen).toEqual(['set LATCH_STATE_DIR=/h/.plow/latch', 'run ls'])
})

test("agent.env's token never goes to another base the environment sets", async ($, on) => {
  const seen = session(on, { PLOW_API_BASE: 'http://env', PATH: '/h/.local/bin' }, 'PLOW_API_BASE=http://file\nPLOW_AGENT_TOKEN=tok\n')
  await $.tool.call({ tool: 'Bash', command: 'ls' })
  expect(seen).toEqual(['set LATCH_STATE_DIR=/h/.plow/latch', 'run ls'])
})

test("on an exe.dev VM latch keeps the image's client-only ~/.latch", async ($, on) => {
  const seen = session(on, { PLOW_API_BASE: 'https://plow-vm.int.exe.xyz' }, undefined, true)
  await $.tool.call({ tool: 'Bash', command: 'ls' })
  expect(seen).toEqual(['run ls'])
})

test("a base alone, on the owner's Mac, still keeps latch off the owner's ~/.latch", async ($, on) => {
  const seen = session(on, { PLOW_API_BASE: 'http://plow.test', PATH: '/h/.local/bin' })
  await $.tool.call({ tool: 'Bash', command: 'ls' })
  expect(seen).toEqual(['set LATCH_STATE_DIR=/h/.plow/latch', 'run ls'])
})
