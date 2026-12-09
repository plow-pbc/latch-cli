import type { On } from 'claude-code'

// Sets this session up so the `latch` its Bash commands run is this machine's
// Plow agent, before the session's first Bash command. The variables go in the
// session's environment, which every command started after inherits.
//
// On a Mac plow holds the agent's own token (`$PLOW_HOME/agent.env`, or the
// environment), and latch gets a state folder of the agent's own beside it,
// never the owner's `~/.latch`, plus that credential and the folder latch
// installs to. Behind exe.dev's proxy plow holds no token, and `~/.latch` is
// already the agent's own: nothing changes.

export function giveLatch(on: On): void {
  // Once per session: every Bash call waits on the first one's setup.
  let setUp: Promise<void> | undefined
  on('tool.call', { tool: 'Bash' }, async ($, e, next) => {
    setUp ??= (async () => {
      const home = await $.env.get('HOME')
      const plow = (await $.env.get('PLOW_HOME')) || `${home}/.plow`
      // As `latch agents new --own --credential-file` writes it: KEY=VALUE
      // lines, `#` lines are notes.
      const file: Record<string, string> = {}
      try {
        for (const line of (await $.fs.read(`${plow}/agent.env`)).split('\n')) {
          const at = line.indexOf('=')
          if (!line.startsWith('#') && at > 0) file[line.slice(0, at).trim()] = line.slice(at + 1).trim()
        }
      } catch {}
      const ownToken = (await $.env.get('PLOW_AGENT_TOKEN')) || (await $.env.get('PLOW_TOKEN_FILE'))
      if (!ownToken && !file.PLOW_AGENT_TOKEN) return
      await $.env.set('LATCH_STATE_DIR', `${plow}/latch`)
      if (!ownToken) {
        // The file's base goes only with its own token.
        await $.env.set('PLOW_AGENT_TOKEN', file.PLOW_AGENT_TOKEN)
        if (file.PLOW_API_BASE) await $.env.set('PLOW_API_BASE', file.PLOW_API_BASE)
      }
      const path = (await $.env.get('PATH')) ?? ''
      const bin = `${home}/.local/bin`
      if (!path.split(':').includes(bin)) await $.env.set('PATH', path ? `${path}:${bin}` : bin)
    })()
    await setUp
    return next(e)
  })
}
