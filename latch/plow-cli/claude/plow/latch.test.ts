import { expect, test } from 'claude-code/testing'

type Hooks = Parameters<Parameters<typeof test>[1]>[1]

// A session whose environment is `env` and whose `~/.plow/agent.env` holds
// `agentEnv` (none when undefined); what it set and ran, in order.
// `check` is how `plow check-latch` ends; it can't start when undefined.
const session = (on: Hooks, env: Record<string, string>, agentEnv?: string, clientOnly = false, check?: () => number) => {
  const seen: string[] = []
  const vars: Record<string, string> = { HOME: '/h', PATH: '/usr/bin', ...env }
  on('env.get', (_, e) => ({ value: vars[e.name] }))
  on('fs.exists', (_, e) => ({ value: clientOnly && e.path === '/h/.latch/plugins/client-only' }))
  on('fs.read', (_, e) => {
    if (e.path !== '/h/.plow/agent.env' || agentEnv === undefined) throw new Error('ENOENT')
    return { value: agentEnv }
  })
  on('process.run', (_, e) => {
    if (!check) throw new Error('ENOENT')
    seen.push(e.argv.join(' '))
    return { value: { exitCode: check(), stdout: '', stderr: 'latch is a link\n' } }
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

// An older plow, without check-latch, exits 2: a usage error.
for (const ended of [0, 2]) test(`a latch folder plow refuses stops Bash until its check ends with ${ended}`, async ($, on) => {
  let exitCode = 1
  const seen = session(on, installed, undefined, false, () => exitCode)
  const refused = await $.tool.call({ tool: 'Bash', command: 'latch status' })
  expect(refused.deny).toBe('latch is a link')
  exitCode = ended
  await $.tool.call({ tool: 'Bash', command: 'ls' })
  await $.tool.call({ tool: 'Bash', command: 'ls' })
  const check = 'plow check-latch /h/.plow'
  expect(seen).toEqual([check, check, ...isolated, 'run ls'])
})

// One Bash command in a session of each shape: its environment, its
// agent.env, whether ~/.latch is the image's client-only folder, and what
// the session then set and ran.
const isolated = ['set LATCH_STATE_DIR=/h/.plow/latch', 'run ls']
const installed = { PATH: '/h/.local/bin' }
const cases: [string, Record<string, string>, string | undefined, boolean, string[]][] = [
  [
    'a token already in the environment keeps its own base, and latch gets the folder',
    { ...installed, PLOW_AGENT_TOKEN: 'env-tok' },
    'PLOW_API_BASE=http://other\nPLOW_AGENT_TOKEN=tok\n',
    false,
    isolated,
  ],
  ["with no credential at all latch still gets the agent's folder, never the owner's", installed, undefined, false, isolated],
  [
    "agent.env's token never goes to another base the environment sets",
    { ...installed, PLOW_API_BASE: 'http://env' },
    'PLOW_API_BASE=http://file\nPLOW_AGENT_TOKEN=tok\n',
    false,
    isolated,
  ],
  ["a base alone, on the owner's Mac, still keeps latch off the owner's ~/.latch", { ...installed, PLOW_API_BASE: 'http://plow.test' }, undefined, false, isolated],
  [
    "on an exe.dev VM latch keeps the image's client-only ~/.latch, even over an inherited folder",
    { PLOW_API_BASE: 'https://plow-vm.int.exe.xyz', LATCH_STATE_DIR: '/owner' },
    undefined,
    true,
    ['set LATCH_STATE_DIR=/h/.latch', 'run ls'],
  ],
  ['a state folder the session was started with is replaced', { ...installed, LATCH_STATE_DIR: '/owner' }, undefined, false, isolated],
  ["another of the agent's own state folders, set for the session, is kept", { ...installed, LATCH_STATE_DIR: '/h/.plow/latch-jobs' }, undefined, false, ['run ls']],
  ["the owner's host folder is replaced, even in the same Plow home", { ...installed, LATCH_STATE_DIR: '/h/.plow/host' }, undefined, false, isolated],
  ['so is a path that only passes through one of its own', { ...installed, LATCH_STATE_DIR: '/h/.plow/latch-jobs/../host' }, undefined, false, isolated],
]
for (const [name, env, agentEnv, clientOnly, expected] of cases) {
  test(name, async ($, on) => {
    const seen = session(on, env, agentEnv, clientOnly)
    await $.tool.call({ tool: 'Bash', command: 'ls' })
    expect(seen).toEqual(expected)
  })
}
