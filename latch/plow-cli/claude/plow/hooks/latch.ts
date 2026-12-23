import type { On } from 'claude-code'

// Sets this session up so the `latch` its Bash commands run is this machine's
// Plow agent, before the session's first Bash command. The variables go in the
// session's environment, which every command started after inherits.
//
// Behind exe.dev's proxy plow holds no token, and the image's client-only
// `~/.latch` is already the agent's own: nothing changes. On the owner's Mac
// plow holds the agent's token (`$PLOW_HOME/agent.env` or the environment):
// latch gets a state folder of the agent's own beside plow's, never the
// owner's `~/.latch`, that token, and the folder latch installs to on PATH.
// A Mac session with no credential gets the folder too: latch can't sign
// in there, but never acts as the owner.

export function giveLatch(on: On): void {
  // Once per session: every Bash call waits on the first one's setup, which
  // answers why plow refused the latch folder, if it did.
  let setUp: Promise<string | undefined> | undefined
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
      // `install.sh --client-only` leaves this mark; an owner's host has none.
      const clientOnly = await $.fs.exists(`${home}/.latch/plugins/client-only`)
      if (!ownToken && !file.PLOW_AGENT_TOKEN && base && clientOnly) {
        // Never a folder the session inherited, which may be the owner's.
        await $.env.set('LATCH_STATE_DIR', `${home}/.latch`)
        return
      }
      // Another folder may be the owner's or another agent's. One beside this,
      // `latch-NAME`, is the agent's own: replacing it would put a second key on
      // the agent's login, and Plow keeps one key a login.
      const dir = await $.env.get('LATCH_STATE_DIR')
      if (!dir?.startsWith(`${plow}/latch-`) || dir.includes('/', plow.length + 1)) {
        // Only plow's own refusal stops Bash, not a plow that's missing, older or stuck.
        const check = await $.process.run(['plow', 'check-latch', plow], { timeoutMs: 5_000 }).catch(() => undefined)
        if (check?.exitCode === 1 && check.stderr) return check.stderr.trim()
        await $.env.set('LATCH_STATE_DIR', `${plow}/latch`)
      }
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
    const deny = await setUp
    if (deny === undefined) return next(e)
    // Checked again on the next command: the person may have fixed it.
    setUp = undefined
    return { deny }
  })
}
