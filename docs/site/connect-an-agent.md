# Connect an agent

Every agent needs its own Plow credential. Your hosts use it to identify the
agent.

> Never copy your own `~/.latch` folder, or its token, to an agent. A host
> would take the agent's requests for yours.

## An agent Plow runs

**Agents built on Plow's OpenClaw or Hermes images:** nothing to set up. `latch` comes installed and signed in.

**Any other agent on Plow:** its credential already works with `latch`. Give
it the [Agent install](index.md#install-on-an-agent), then `latch login`.

## Your own agent

An agent you run yourself, anywhere: your laptop, a server or a container.
It gets its credential in three steps.

**1. Pick a phone line.** Each agent answers on one of your Plow phone lines.
That's where you chat with it. From one of your own computers:

```sh host
latch agents lines
```

**2. Register the agent.** This tells Plow about an agent you run yourself
(that's what `--own` means), on that line, and writes its credential to a new
file that only you can read, in the host's state folder, which hosts keep from
agents. `STATE_DIR` is the `state_dir` that `latch status --local` prints:

```sh host
latch agents new --own --name my-agent --line LINE --credential-file STATE_DIR/agents/my-agent.env
```

`LINE` is a line's number from `latch agents lines`. The file is new. `latch`
makes it private (mode 600), and its folder too (mode 700) if it is missing.
It never overwrites a file. Treat it like a password: it sets `PLOW_API_BASE`
and `PLOW_AGENT_TOKEN`, which the agent's program loads to log in.

**3. Give the agent its credential.** If the agent runs on another machine,
copy only `my-agent.env` into a private folder (`mkdir -p -m 700`) in its home.
`FILE` is its path there, or the `credential_file` step 2 returned. Keep it private,
load it, choose the agent's state folder, follow the
[agent install](index.md#install-on-an-agent) with its `PATH` step, and log
in:

```sh agent
chmod 600 FILE
set -a
. FILE
set +a
export LATCH_STATE_DIR=~/latch-agent
curl -fsSLO https://releases.plow.co/latch-cli/install.sh && sh install.sh --client-only
export PATH="$HOME/.local/bin:$PATH"
latch login
```

Keep both variables set for every command the agent runs. `latch` never copies
the credential into its state folder. Keep `LATCH_STATE_DIR` set too: the
install marks that folder as the agent's own computer, which `latch update`
checks.

Use a state folder of its own. A folder that already holds your own login
uses yours, whatever the agent's credential says.

With plow's Claude Code plugin, a `claude` session where plow holds the
agent's token uses `$PLOW_HOME/latch` (default `~/.plow/latch`) as its
state folder, or a `latch-NAME` beside it that `LATCH_STATE_DIR` already names:
give that as `LATCH_STATE_DIR` above instead of `~/latch-agent`. Use the same
folder for everything the agent runs: Plow keeps one key for each credential.
On a Mac that already runs the Plow desktop app, skip the install and just run `latch login`
with that folder set.

To revoke the agent, run `latch agents remove my-agent`.

To move your agent to another phone line, run
`latch agents move my-agent --line LINE`. Choose a free phone line where you
have no open chat, by text or email. It keeps its credential, settings and
rules, so its file keeps working. Its program keeps running; Plow
doesn't restart it.

Plow closes your chats on the line the agent leaves, email included, so its
program can't read them any more. Text the new number first to start a fresh
chat; the agent can't text you until you do, so a first message from its
program is refused. If you later move it back, your first text starts a fresh
chat there too.

## Moving from plow-agents

Use `latch` to create, list and remove agents. Keep using `plow-agents`, with
its own login, for profiles and image publishing. `latch agents` commands
print JSON, and every new agent needs a `--name`. Removing an agent asks
first; `--yes` skips the question.

`LINE` is a phone line's uid or number from `latch agents lines`. `REF` is
your public image's full `REGISTRY/PATH@sha256:DIGEST` reference, with 64
lowercase hex characters in `DIGEST`.

| plow-agents | `latch` |
|---|---|
| `login` | `latch login`, or `latch login --events` without a terminal |
| `--api-base URL` | `latch login --api-url URL` |
| `--token-file FILE`, for another account | `latch --state-dir DIR login`, then use `--state-dir DIR` on each command |
| `lines` | `latch agents lines` |
| `agents` | `latch agents`; for one agent, `latch agents show NAME` |
| `mint LINE` | `latch agents new --own --name NAME --line LINE --credential-file STATE_DIR/agents/NAME.env` |
| `mint LINE --agent-api-base URL` | Add `--agent-api-url URL` to that command. |
| `deploy exe:SLUG --line LINE` | `latch agents new --cloud exe:SLUG --name NAME --line LINE` |
| `deploy REF --line LINE` | `latch agents new --image REF --name NAME --line LINE` |
| `deploy --local --line LINE` | The two steps below. |
| `revoke LINE` | `latch agents remove --line LINE` |
| `revoke` using the file's uid | `latch agents remove UID`, using the creation result or the file's `# plow-agent-uid:` comment. |
| `rotate` | No replacement. |
| `profile`, `image build/push/show/set/promote` | Keep using `plow-agents` with its publishing login. |

### Running with Docker Compose

Register the agent with [steps 1 and 2](#your-own-agent) first. If the
container reaches Plow at another address, add `--agent-api-url URL` when you
register, such as `--agent-api-url http://host.docker.internal:18934` for a
local stack. Point an existing Compose project's service at the file with
`env_file:` set to the `credential_file` that registering returned. The file stays outside the
project, so neither git nor the image build picks it up. Then start it:

```sh host
docker compose up --build -d
```

Removing the agent revokes its credential but doesn't delete the local file.
After successful removal, delete the file explicitly when you no longer need
it.

## What an agent may do

When an agent acts on something you asked for, it cites your message, from
any chat you share with it or from Swarm. For what a host judges, and how it
reads that message, see
[How the desktop app works](how-latch-works.md#the-gatekeeper-and-the-device-rule).

A Plow citation needs nothing more: the host reads it with its own Plow
login. For Swarm citations, the host reads your messages as you: sign it
in to Swarm once (after signing in to Swarm in a browser), and tell it the
agent's Swarm account. Signing in needs the Swarm CLI, which a host looks
for as it starts: install it first, or restart the host after:

```sh host
latch swarm signin --company hq
latch agents map my-agent @my-agent:plow.co
```

Each host also keeps a device rule: what agents are always denied there,
whatever a message says (“Never pay anyone or delete my photos”), for judged actions only. See
[How the desktop app works](how-latch-works.md#the-gatekeeper-and-the-device-rule).

## Built for agents

Every command prints one JSON object, and errors print as JSON too.

- `latch skill` prints the guide written for agents.
- `latch help COMMAND --examples` shows how to call a command.
- `--host NAME`, or `LATCH_HOST`, picks the host. See
  [Choosing a host](commands.md#choosing-a-host).

```sh agent
latch exec --host my-mac -- ls -la
```

| Exit code | Means | Do |
|---|---|---|
| 0 | Done. | |
| 1 | Failed. | Read the error. |
| 2 | The command is wrong, or it names no host. | Fix the command. |
| 3 | The host couldn't be reached, or couldn't judge the request. | Follow `next` when present, otherwise retry later. A browser plan may have run some steps: read its `steps`. |
| 4 | Refused. | Read the error. Follow `next` when present. |
| 5 | Sent, but no answer came back. | Check what happened before you send it again. |
