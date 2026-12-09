import { expect, test } from 'claude-code/testing'

type Hooks = Parameters<Parameters<typeof test>[1]>[1]

// What the session saw, in order: each ask of plow's server, each variable
// set and each Bash command run.
const session = (on: Hooks, connected: boolean, env: object) => {
  const seen: string[] = []
  on('mcp.connect', (_, e) => ({ value: { isConnected: connected, server: e.server, reason: 'unlisted' } }) as never)
  on('mcp.call', (_, e) => {
    seen.push(`ask ${e.server} ${e.tool}`)
    return { value: { content: [{ type: 'text', text: JSON.stringify(env) }] } }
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

test("the session's first Bash command runs with latch set up as the agent, once", async ($, on) => {
  const seen = session(on, true, {
    LATCH_STATE_DIR: '/h/.plow/latch',
    PLOW_API_BASE: 'http://plow.test',
    PLOW_AGENT_TOKEN: 'tok',
  })
  await $.tool.call({ tool: 'Bash', command: 'latch status' })
  await $.tool.call({ tool: 'Bash', command: 'ls' })
  expect(seen).toEqual([
    'ask plow latch_env',
    'set LATCH_STATE_DIR=/h/.plow/latch',
    'set PLOW_API_BASE=http://plow.test',
    'set PLOW_AGENT_TOKEN=tok',
    'run latch status',
    'run ls',
  ])
})

test("without plow's server, latch still gets the agent's folder in plow's, never the owner's", async ($, on) => {
  const seen = session(on, false, {})
  on('env.get', (_, e) => ({ value: e.name === 'HOME' ? '/h' : undefined }))
  await $.tool.call({ tool: 'Bash', command: 'ls' })
  expect(seen).toEqual(['set LATCH_STATE_DIR=/h/.plow/latch', 'run ls'])
})
