# Security

The Plow desktop app lets an agent work on your computer without handing it the keys.

## How it protects you

- **Every caller is a key.** A host asks Plow who each key is, before every
  operation. A name is only a label.
- **Actions are judged first.** Programs, file writes, sends and risky
  browser steps go to the gatekeeper before they run: see
  [what it judges](how-latch-works.md#the-gatekeeper-and-the-device-rule).
  If it can't judge a step, that step doesn't run.
- **Work runs in a sandbox:** Seatbelt on macOS, bubblewrap on Linux. A
  program can't read the host's state folder. It writes only to the folders
  the request names, its own temp folder and existing tool caches, and it has
  no network unless the request asks for it.
- **The desktop app doesn't hand vault values to agents.** They go into web pages,
  and it masks the fields it fills; what a site displays elsewhere is a
  known limit, below. An agent can list the vault, without its values.
- **What an agent reads is data.** Messages and web pages can't give an agent
  permission, change a rule or change the sandbox.
- **Every request is recorded** in a sealed audit log, which
  `latch audit verify` checks.

## Known limits

- **Your host trusts its own user.** Anything running as that user on the
  host can act as you there. Run a host only where you trust everything that
  runs as that user.
- **Some operations aren't judged,** reading and copying files among them,
  so the device rule can't keep a file from an agent.
- **The gatekeeper is a model,** and models make mistakes. Rules are judged,
  not guaranteed. `latch serve --deny-exec` is enforced in code.
- **A page script can catch a filled value.** If an agent ran its own script
  on a site, what it left behind can read a vault value filled there later,
  in that session or a later one: a new session doesn't start clean. With
  Chrome or Camoufox, an agent's sessions on a host keep one browser profile;
  the optional terminal-browser engine runs every session in the owner's own
  browser profile, with the owner's logins. The gatekeeper judges each
  script's whole source before it runs, and counts one that reads password
  or card fields, listens to input, or sends page data to anywhere but the
  site as exfiltration unless you asked for exactly that. That judgment is a
  model's, so a script that hides what it does may get through.
- **The desktop app masks only the fields it fills.** What a site displays elsewhere,
  such as a preview as you type or a confirmation that repeats your card
  number, is the site's, and your agent reads it as you would.
- **A password you show is on your screen.** The Mac app asks for Touch ID or
  your Mac password first and hides it after 10 seconds, but a program allowed
  to record your screen can capture it meanwhile.
- **Your own login is you.** A host judges it as you, even where an agent
  runs. Give each agent its own login.

## Report a vulnerability

Report it privately, not in a public issue. See
[SECURITY.md](https://github.com/plow-pbc/latch-cli/blob/main/SECURITY.md)
on GitHub.
