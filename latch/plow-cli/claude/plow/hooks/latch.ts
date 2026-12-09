import type { On } from 'claude-code'

// Sets this session up so the `latch` its Bash commands run is this machine's
// Plow agent, before the session's first Bash command. The variables go in the
// session's environment, which every command started after inherits.
//
// Behind exe.dev's proxy (a `PLOW_API_BASE` and no token of plow's own),
// `~/.latch` is already the agent's own: nothing changes. Anywhere else, as
// on the owner's Mac, latch gets a state folder of the agent's own beside
// plow's, never the owner's `~/.latch`, with the agent's token from
// `$PLOW_HOME/agent.env` when the environment has none, and the folder
// latch installs to on PATH. Without any credential latch can't sign in,
// and still never acts as the owner.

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
      const base = await $.env.get('PLOW_API_BASE')
      if (!ownToken && !file.PLOW_AGENT_TOKEN && base) return
      await $.env.set('LATCH_STATE_DIR', `${plow}/latch`)
      // As plow resolves it: the file's token goes with the file's base, and
      // not at all where the environment sets another base.
      const bare = (url?: string) => url?.replace(/\/+$/, '')
      const fileBase = bare(file.PLOW_API_BASE)
      if (!ownToken && file.PLOW_AGENT_TOKEN && !(base && fileBase && bare(base) !== fileBase)) {
        await $.env.set('PLOW_AGENT_TOKEN', file.PLOW_AGENT_TOKEN)
        if (fileBase && !base) await $.env.set('PLOW_API_BASE', fileBase)
      }
      const path = (await $.env.get('PATH')) ?? ''
      const bin = `${home}/.local/bin`
      if (!path.split(':').includes(bin)) await $.env.set('PATH', path ? `${path}:${bin}` : bin)
    })()
    await setUp
    return next(e)
  })
}
