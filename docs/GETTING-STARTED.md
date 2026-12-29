# Getting started with Latch

This guide takes about 10 minutes. You will:

1. Install Latch on the machine your agents will use.
2. Log it in to Plow and start its host.
3. Call the host from another of your machines.
4. Give an agent a login of its own.

Below, the host is `my-mac`, your second machine is `my-laptop` and the agent
is `my-agent`. Use your own names.

**How commands answer.** Each command prints one JSON object on stdout.
When it fails, it prints one `{"error": …}` line on stderr instead.
`--pretty` indents the JSON. `latch` alone, `latch setup`, `latch serve` and
`latch dashboard` are for a person at a terminal.

| Exit code | Meaning |
|---|---|
| 0 | Done. |
| 1 | Failed. Read the error. |
| 2 | The command is wrong, or the host is unknown or ambiguous. |
| 3 | The host could not be reached, or could not judge the call. |
| 4 | Refused. |
| 5 | The request was sent, but the answer was lost. Check what happened before you send it again. |

## 1. Install

```sh
curl -fsSLO https://releases.plow.co/latch-cli/install.sh && sh install.sh
```

The installer downloads the newest release for your machine, checks that
it is signed with Latch's release key, as `latch update` does, and on a Mac
that Plow signed the app, then installs it. You need `curl`, `tar` and a
SHA-256 tool, which most systems have, and on Linux OpenSSL 3.

| What | Where |
|---|---|
| The `latch` command | `~/.local/bin/latch` |
| The Plow app (Mac only) | `/Applications/Plow.app`, or `~/Applications` if you can't write to `/Applications`. On a Mac, `~/.local/bin/latch` is a link into the app. |
| Latch's state folder: its key, Plow login, settings, vault and audit log | `~/.latch` if it exists, unless all it holds is `agents/`, else `~/.plow/host` |
| Camoufox, the browser a host drives for agents (about 1 GB on a Mac, 1.5 GB on Linux) | `plugins/camoufox/` in the state folder |
| The tool a host runs for Gmail and Calendar | `plugins/gog/` in the state folder |

**PATH.** If `~/.local/bin` isn't on your `PATH`, the installer adds it in
your shell's login profile: `~/.zprofile` for zsh, or `~/.bashrc` and your
login profile for bash on Linux. It also prints the line that fixes the
terminal you are in:

```text
install-binary.sh: added /Users/you/.local/bin to your PATH in /Users/you/.zprofile
install-binary.sh: to run latch in this terminal now: export PATH="$HOME/.local/bin:$PATH"
```

For any other shell, it prints the line to add yourself.

**On a Mac.** What happens next depends on your macOS version:

| macOS | What happens |
|---|---|
| 26 or later | The installer opens the Plow app, which takes you through setup. |
| 15 to 25 | Setup runs in the terminal. The app's window needs macOS 26. |
| 13 or 14 | Setup runs in the terminal. Google doesn't work: it needs macOS 15. |
| 12 or earlier | Not supported. The installer stops and installs nothing. |

The installer never asks for your password on a Mac.

**On Linux.** A host runs its work in a sandbox, which needs bubblewrap and
user namespaces. If a package is missing, the installer installs it with
`apt-get`, `dnf`, `apk` or `pacman`, and asks for your password (`sudo`)
once. On Ubuntu 24.04 and later it also loads the AppArmor profile that lets
bubblewrap work. For Docker, see [DOCKER.md](../latch/DOCKER.md).

**Options.** Put them after `sh install.sh`:

| Option | What it does |
|---|---|
| `TAG` | Installs that release instead of the newest, for example `v0.1.0-151`. Put it first. |
| `--client-only` | Installs `latch` for a machine that only calls hosts, such as an agent's: no browser, no Google tool, no Messages reader and no Linux sandbox packages. It never asks for `sudo` and runs no setup. At a terminal, on a machine holding an agent's Plow credential, it runs `latch login` once at the end, unless this state folder is logged in already. |
| `--no-login` | With `--client-only` at a terminal, doesn't log in at the end. |
| `--bin-dir FOLDER` | Puts `latch` in `FOLDER`. |
| `--state-dir FOLDER` | Uses `FOLDER` as the state folder. Then pass the same `--state-dir FOLDER` to every `latch` command, or set `LATCH_STATE_DIR=FOLDER`. |
| `--browser chrome`, `--browser camoufox` | Chooses the browser to install, instead of Camoufox alone. `--browser chrome` installs Chrome for Testing (about 360 MB) into the state folder's `plugins/cft/`. Repeat it to install both. |
| `--no-browser` | Installs no browser. `latch browser setup` adds Camoufox later, `latch browser setup --engine chrome` Chrome. |
| `--non-interactive` | Doesn't start setup at the end, and leaves your shell profile alone. |
| `--no-modify-path` | Leaves your shell profile alone. |

**Check it worked:**

```sh
latch --version
```

```json
{"version":"0.1.0 (151): commit …, protocol plow/latch/4"}
```

## 2. Log in and start the host

A first install starts setup. To run it yourself:

```sh
latch setup
```

Setup takes these steps. Each one shows the `latch` command it runs, and
each is skipped once done, so you can run setup again at any time:

1. **Log in** to Plow (`latch login`).
2. **Connect Google** (`latch plugins enable google`). If your Plow account
   has no Google account yet, it shows a link and a QR code to sign in.
   To stop waiting for sign-in, type `s` and press Enter. Setup goes on to
   the next step. With Google on, setup asks whether to add another account
   (`latch plugins enable google --add-account`); Enter moves on.
3. **On a Mac, turn on Messages and Contacts.** These need Full Disk Access
   for the Plow app.
4. **Set the device rule**, when there is none yet: it asks “Always
   deny:” for anything agents must never do on this machine, whatever you
   tell them (`latch rules set TEXT`). Enter leaves it empty: nothing
   denied.
5. **Start the host** (`latch serve -d`), if you say yes.

Ctrl-C stops setup at any step. Run `latch setup` again to pick up where
you left off.

`latch setup --status` lists the same steps as JSON and changes nothing.

**Logging in by text.** `latch login` shows a QR code and a line like this:

```text
Text GHCIA to +1 555-000-0100
```

Text that code from the phone your Plow account uses, or scan the QR code
with the phone's camera. Latch waits for the text, then prints
`Logged in as my-mac.`

The machine is named after its hostname. `latch login --name NAME` picks
another name. Names are unique in your account. If another of your machines
has the name, the login asks whether to replace that machine or which name to
use instead. `latch devices` lists your machines. Run on a machine that is
logged in already, `latch login` changes nothing and says as whom;
`latch login --again` logs in anew.

**See this machine at a glance:**

```sh
latch
```

It shows your account, whether this machine is hosting, your hosts, its
connectors and one next step. `latch status` gives the same as JSON, and
`latch status --local` only this machine, without asking Plow.

**Start the host** if setup didn't:

```sh
latch serve
```

`latch serve` starts the host and shows its dashboard, with a row for each
call. `q` closes the dashboard and leaves the host running. Ctrl-C stops the
host. To start it in the background instead, run `latch serve -d`. To stop
it, run `latch stop`.

## 3. Call the host from another machine

On your second machine, install Latch and log in with **the same phone**, so
it joins the same Plow account. Give it its own name:

```sh
latch login --name my-laptop
latch status
```

`latch status` lists your hosts, with `"online":true` for `my-mac`.

**Run a program.** No shell runs unless you name one. The answer has
`stdout`, `stderr` and `exit_code`:

```sh
latch exec --host my-mac -- ls -la
latch exec --host my-mac --write '~/code/my-project' -- sh -c 'pwd; uname -s'
```

```json
{"exit_code":0,"stdout":"/Users/you/code/my-project\nDarwin\n",…}
```

The program can read your home folder and the system's own files. It can
write only to the folders you name with `--write`, its own private temp
folder, and tool caches that already exist, such as `~/.cache` and `~/.npm`.
It has no network unless you add `--network`.

**Copy a file.** Paths on the host are in its home folder. Quote a leading
`~` so your own shell leaves it alone:

```sh
latch file get --host my-mac '~/hello.txt'
latch file put --host my-mac notes.txt '~/Documents'
```

The first saves `./hello.txt`. The second writes `~/Documents/notes.txt` on
the host. Neither reaches Latch's state folder or, on a Mac, `~/Library`: a path
there is refused with `bad_path`. The exceptions are `~/Library/Caches` and
your cloud folders (`~/Library/CloudStorage`, such as Dropbox, and iCloud
Drive), which work like `~/Documents`.

**Drive a browser on the host.** `browser open` answers with a session id,
which later commands read from `LATCH_BROWSER_SESSION`:

```sh
export LATCH_HOST=my-mac
latch browser open https://example.com > open.json
export LATCH_BROWSER_SESSION=$(jq -r .session open.json)
latch browser text
latch browser screenshot page.png
latch browser observe --all
latch browser act click e1
latch browser close
```

`LATCH_HOST` saves typing `--host` each time. `observe` lists the page's
elements as `e1`, `e2` and so on. See [BROWSER.md](../latch/BROWSER.md).

**On the host itself,** leave out `--host`, and use the same state folder as
`latch serve`. Calls such as `exec` then go to the running host directly.
`rules` and `vault` work there even when the host is stopped.

**Your own calls are judged too,** but only against the host's device
rule: `exec`, `file put`, Google writes and the browser's risky steps. With
no device rule they run without a model call. Your settings commands
(`rules`, `vault`) are never judged.

## 4. Give an agent its own login

An agent always logs in with **its own** Plow credential, in its own state
folder. The host then judges each of its calls as that agent's.

> **Never copy your own login to an agent.** Your login is a machine's state
> folder, or its Plow token. A host treats that login as you, so it would
> judge the agent's calls as your own requests.

**An agent that runs on Plow** has its credential and Plow's address in its
environment (`PLOW_AGENT_TOKEN`, `PLOW_TOKEN_FILE` or `PLOW_API_BASE`). If
its machine has no Latch yet, install it with
`sh install.sh --client-only` in that environment: at a terminal, it logs
in at the end. Then, in that same environment (`latch login` logs in when
the install didn't, and otherwise says it is logged in already):

```sh
latch login
latch status
```

`latch status` shows `"kind":"agent"` and your hosts. Keep that environment
for every command the agent runs: Latch doesn't copy the credential into its
state folder.

**An agent you run yourself** needs a free phone line in your account. To
run it in Claude Code on your Mac, follow
[Run your agent on your Mac](#run-your-agent-on-your-mac) instead. Otherwise,
from one of your own machines:

```sh
latch agents lines
latch agents new --own --name my-agent --line LINE --credential-file my-agent.env
```

- `LINE` is a line's number or uid from `latch agents lines`.
- `my-agent.env` is a new file. Latch makes it private (mode 600), and its
  folder too (mode 700) if it is missing. It never overwrites a file.

Treat the file like a password. Give it to the agent. It sets
`PLOW_API_BASE` and `PLOW_AGENT_TOKEN`; its program loads them and logs in,
in a state folder of its own. On the agent's computer, after copying the
file to its home folder:

```sh
set -a
. ~/my-agent.env
set +a
latch --state-dir ~/latch-agent login
```

Keep both variables set for every command the agent runs. Latch never copies
the credential into its state folder.

To revoke the agent, run `latch agents remove my-agent`. It asks you to
confirm (`--yes` skips the question). The agent's credential stops working at
once and its line is freed.

To move the agent to another phone line, run
`latch agents move my-agent --line LINE`. Choose a free phone line where you
have no open chat, by text or email. It doesn't ask first. The agent keeps
its credential and settings, so `my-agent.env` keeps working.

Plow closes your chats on the line the agent leaves, email included. While no
agent of yours uses the old number, one-to-one texts from your number get at
most one generic reply, then no reply. Email to its old address is dropped
unless another account on the thread has an agent on that line. If you later
move the agent back, your first text starts a fresh chat there.

Text the new number first to start a fresh chat: the agent can't text you
until you do.

Plow restarts a cloud agent; it doesn't restart a program you run yourself.
The command doesn't wait for the agent to be ready.

People who text the agent need its new number:
`latch agents card my-agent --output my-agent.vcf` saves its new contact card.

**What an agent may do.** Your agents can look things up in your calendar,
email, messages, contacts, files and the web, and write Gmail drafts,
without asking. What they read goes back to the agent. Everything else
(running programs, copying files in, sending, booking, buying, browser
steps) is judged, and runs unless it clearly sends your data somewhere
unrelated to the work, has nothing to do with what you've been saying to
the agent, or your device rule denies it. When an agent acts on something
you asked for, it cites your message with `--intent`, from any chat you
share with it (your 1:1, a group or an iMessage chat); the host then reads
that message and your later ones itself, and a later “stop” wins.

A Plow citation needs nothing more: the host reads it with its own Plow
login. For Swarm citations the host reads your messages as you, so sign
it in to Swarm once, on the host itself (you must have signed in to Swarm
in a browser before):

```sh
latch swarm signin --company hq
```

Each host must also know the agent's Swarm account. On the host, or with
`--host NAME`:

```sh
latch agents map my-agent @my-agent:plow.co
```

**The device rule** is what agents are always denied on a host, in your
own words. It grants nothing, and no message overrides it. Only you can
read or change it:

```sh
latch rules edit                     # on the host itself
latch rules edit --host my-mac       # from another of your machines
latch rules show
```

`latch rules set TEXT` sets it without an editor, for example
"Never pay anyone or delete my photos." It covers what agents do, not what they read:
reads aren't judged.

A model judges each action, so this is not a guarantee. For a hard stop,
start the host with `latch serve --deny-exec`: no agent can run programs
there. `--deny-exec=AGENT_UID` stops one agent.

**When an agent is refused** (exit 4, `gatekeeper_denied`), the refusal's
`next` says what to do:

- `unconnected` or `exfiltration`: the agent asks you in chat, saying what
  it will do, and cites your answer. Your ordinary reply is enough.
- `denied_by_rule` or `exec_denied`: the answer is no.

If the host can't use the agent's citation (it maps the agent to no Swarm
account, say: run `latch agents map` on that host), the agent's actions
are normally judged without your conversation. For a judged browser plan,
state-changing step, `eval` script or confirmation with an explicit citation, the host
instead refuses with `intent_required` when it cannot read the conversation.

### Run your agent on your Mac

Claude Code on your Mac can be your agent, with plow, Plow's command for
agents. plow brings texts to the agent's number into a Claude Code session
in the agent's folder, which answers them by text. Each agent has its own
folder, `~/Plow/agents/NAME`, with its credential inside, so a second agent
is a second folder. Below, the agent is `robin`.

1. Install Claude Code, if `claude` isn't on your `PATH` yet, and plow:

   ```sh
   curl -fsSL https://claude.ai/install.sh | bash
   curl -fsSL https://releases.plow.co/latch-cli/plow/install.sh | CI=1 sh
   ```

   Follow any PATH instructions the installer prints before running `plow`.
   `CI=1` keeps the installer from going on to `plow setup`, which does the
   steps below for you; it prints a hint to run setup instead. Go on with
   step 2.

2. Create the agent with its credential in its folder. Latch makes the
   folders. Do this instead of the `agents new` above.

   ```sh
   latch agents lines
   latch agents new --own --name Robin --line LINE --credential-file ~/Plow/agents/robin/.plow/agent.env
   ```

   If you already created the agent with the `agents new` above, copy its
   credential into an unused agent folder instead. `cp -n` never replaces a
   file: go on to step 3 only once yours is that folder's `.plow/agent.env`.

   ```sh
   mkdir -p -m 700 ~/Plow/agents/robin/.plow
   cp -n my-agent.env ~/Plow/agents/robin/.plow/agent.env
   ```

3. Set up the folder. Its Claude Code sessions get `PLOW_HOME`, the agent's
   plow folder, from `.claude/settings.local.json`, and plow is installed
   for this folder only. Write the settings first: the install adds to
   them. `env -u PLOW_HOME` keeps a `PLOW_HOME` from your shell out of the
   install.

   ```sh
   cd ~/Plow/agents/robin && mkdir .claude &&
     printf '{"env": {"PLOW_HOME": "%s"}}\n' "$PWD/.plow" > .claude/settings.local.json &&
     env -u PLOW_HOME plow install claude --scope local
   ```

   `mkdir .claude` stops there if the folder already has Claude Code
   settings. Add the `env` entry to its `settings.local.json` yourself, then
   run the install line.

   The agent receives texts only in a Claude Code session started in this
   folder. Your other Claude Code sessions on the Mac don't load plow and
   don't become the agent. If you installed plow for every folder before
   (`plow install claude` without `--scope`), take that out with
   `plow uninstall claude --scope user`, and restart the Claude Code sessions
   that are running. When plow asks you to run `plow install claude` again,
   run the install line above in this folder.

4. Start Claude Code in the folder, and leave it running. The first time, it
   asks whether you trust the folder: choose Yes. Start it from a terminal
   that hasn't loaded another agent's credential (the `set -a` lines above),
   or its texts come to this session.

   ```sh
   claude
   ```

5. Text the agent's number from your phone. Each `latch` command the session
   runs logs in as the agent, so your hosts judge it as the agent's. A
   session running as the same Mac user as a host can still reach that
   host as you, the owner, through its local connection: for agent-only
   authority, run the agent under a separate macOS account or in a VM.

## 5. Update

```sh
latch update
```

This installs the newest release. `latch update --check` only says whether
there is a newer one. `latch update TAG` installs a given release, which is
also how you go back to an older one. On a host with no device rule yet,
it asks “Always deny:” once.

Latch checks the release's signature first, and on a Mac that Plow signed
the app. A host started with `latch serve -d` restarts on the new version.
A host running in a terminal stops, and the update tells you to start it
again. A running host checks for a new release once a day and shows it in
`latch` and on its dashboard. On a Mac, Latch's window also checks every few
hours (Settings turns that off) and shows **Update** in its
toolbar; clicking it runs `latch update`, and the window opens again on the
new version. Latch itself never installs on its own. Each time the Mac app
opens, it installs `kitchen` and `plow` if missing and updates an older
release of either.

An agent runs `latch update` on its own computer too, where latch is
installed alone (`install.sh --client-only`) and no host runs. An agent's
login can't update a host, or a computer where a host runs: the owner does.

## 6. Troubleshooting

| You see | What it means | What to do |
|---|---|---|
| `command not found: latch` | `~/.local/bin` isn't on your `PATH` in this terminal. | Open a new terminal, or run the `export PATH=…` line the installer printed. |
| `host_offline` (exit 3) | Plow doesn't list the host as online. Nothing was sent. | Start `latch serve` on the host. |
| `host_unreachable` (exit 3) | No connection to the host within 15 seconds, or the connection failed. Nothing was sent. | Try again. A host that stopped without telling Plow stays listed as online for up to 25 minutes. |
| `outcome_unknown` (exit 5) | The request was sent, but the answer was lost. | Check whether it happened before you send it again. |
| `serve_required` (exit 3) | This machine's host isn't running. | Start `latch serve` with the same state folder. |
| `host_required` (exit 2) | You have several hosts and didn't name one. | Add `--host NAME`, or set `LATCH_HOST`. |
| `gatekeeper_unavailable` (exit 3) | The host couldn't reach Plow or its decision model. Even the stopped step of a browser plan may have acted. | Read `steps` and `trail`. Check what happened before resending anything. If the host's Plow account is out of credits, the host's owner must add credits. |
| `model_unavailable` (exit 1) | A browser step needed the decision model and couldn't get it. Earlier steps may have acted. | Read `steps` and `trail` in the answer, and retry only what didn't happen. |
| `not_logged_in` (exit 2) | This state folder isn't logged in. | Run `latch login`, with the same `--state-dir` if you use one. |
| `not_configured` (exit 2) | A Latch built from source doesn't know which Plow to use. | Pass `--api-url https://api.plow.co` to `latch login`. |
| `state_format` (exit 1) | The state folder belongs to another version of Latch, or holds files Latch didn't put there. Nothing was read or changed. | Update Latch, or use the version that made it. For a folder with other files, run the command in the error's `next`, which moves them aside, or use another folder. |

In `~/.latch`, Latch moves files it didn't put there into
`~/.latch/leftovers/DATE` by itself, and says so.

**Connection problems.** Set `LATCH_TRACE=iroh=debug,latch=info` on the
calling machine, the host or both. A command writes its trace to `trace.log`
in its state folder. The host writes it to its log (`latch logs`).
