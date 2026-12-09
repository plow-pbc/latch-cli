import type { On } from 'claude-code'

// Sets this session up so the `latch` its Bash commands run is this machine's
// Plow agent. Before the session's first Bash command, plow's server answers
// its internal `latch_env` tool with the variables (latch's own state folder,
// plow's credential, latch's folder on PATH), and they go in the session's
// environment, which every command started after inherits. Without an
// answer latch still gets the agent's folder, never the owner's `~/.latch`,
// and then has no credential to sign in with.

const SERVER = 'plow'
const TOOL = 'latch_env'

type Env = { LATCH_STATE_DIR?: string; PLOW_API_BASE?: string; PLOW_AGENT_TOKEN?: string; PATH?: string }

export function giveLatch(on: On): void {
  on('tool.offer', { tool: `mcp__${SERVER}__${TOOL}` }, () => ({ isOffered: false }))

  // Once per session: every Bash call waits on the first one's setup.
  let setUp: Promise<void> | undefined
  on('tool.call', { tool: 'Bash' }, async ($, e, next) => {
    setUp ??= (async () => {
      let env: Env = {}
      try {
        if ((await $.mcp.connect(SERVER)).isConnected) {
          const result = await $.mcp.call(SERVER, TOOL)
          const block = result.content[0]
          if (!result.isError && block?.type === 'text') env = JSON.parse(block.text)
        }
      } catch {}
      if (!env.LATCH_STATE_DIR) {
        // No plow server here, or one too old to answer: plow's own folder.
        const plowHome = (await $.env.get('PLOW_HOME')) || `${await $.env.get('HOME')}/.plow`
        env.LATCH_STATE_DIR = `${plowHome}/latch`
      }
      // $.env.set takes only names spelled out.
      await $.env.set('LATCH_STATE_DIR', env.LATCH_STATE_DIR)
      if (env.PLOW_API_BASE) await $.env.set('PLOW_API_BASE', env.PLOW_API_BASE)
      if (env.PLOW_AGENT_TOKEN) await $.env.set('PLOW_AGENT_TOKEN', env.PLOW_AGENT_TOKEN)
      if (env.PATH) await $.env.set('PATH', env.PATH)
    })()
    await setUp
    return next(e)
  })
}
