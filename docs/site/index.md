# Install and first run

The Plow desktop app lets your AI agents use a computer you trust: its files, programs,
browser, Google account and, on a Mac, Messages and Contacts. That computer is
a host. Its gatekeeper decides which of an agent's actions run: see
[how it judges](how-latch-works.md#the-gatekeeper-and-the-device-rule).

You need macOS 13 or later, or 64-bit Linux, and a Plow account.

## Install on a host

On a Mac, [download Plow](https://releases.plow.co/latch-cli/Plow.dmg), open it
and drag Plow to your Applications folder. It needs macOS 26 or later: on an
older Mac, it shows you how to install in Terminal. If Finder asks to replace
a Plow app you didn't get from Plow, choose Stop or Cancel, and move that app
out of Applications first.

On Linux, or in Terminal on a Mac:

```sh host
curl -fsSLO https://releases.plow.co/latch-cli/install.sh && sh install.sh
```

On a Mac, the desktop app installs as `Plow.app` in `/Applications` (`~/Applications` if you can't write there) and links `latch` to it
at `~/.local/bin/latch`; on Linux, `latch` goes in `~/.local/bin`.
The installer adds `~/.local/bin` to your `PATH`: open a new terminal to pick it up.

## Install on an agent

On the computer your agent runs on. Then [connect the agent](connect-an-agent.md).

```sh agent
curl -fsSLO https://releases.plow.co/latch-cli/install.sh && sh install.sh --client-only
```

This install leaves your `PATH` alone. Put `~/.local/bin` on it where your
agent runs:

```sh agent
export PATH="$HOME/.local/bin:$PATH"
```

## First run

On macOS 26 or later, open Plow to start setup: the app walks you
through it. The Terminal installer starts setup itself, in the app on macOS 26
or later.

1. **Log in to Plow.** Text the code it shows from your phone.
2. **Optional: connect Google.**
3. **Optional, Mac only: turn on Messages and Contacts.** Grant Full Disk
   Access to Plow.
4. **Say what agents are always denied** on this host ("Never delete my tax
   returns"), or nothing. It applies only to judged actions: it can't stop an
   agent reading or copying a file. `latch setup` asks; the
   Mac app doesn't. There, set it in Rules once the host has started, or
   with `latch rules edit` before.
5. **Start the host.**

Change that list any time:

```sh host
latch rules edit
```

The Mac app runs on the `latch` command: anything it does, `latch` can do.

## Check it worked

On a host or an agent's computer, see its login and the hosts it can reach:

```sh host agent
latch status
```

## Update

```sh host agent
latch update
```

An agent runs it with the `LATCH_STATE_DIR` it was installed with, if it has
one. `latch` never updates on its own; the Mac app, each time it opens,
installs `kitchen` and `plow` if missing and updates an older release.
