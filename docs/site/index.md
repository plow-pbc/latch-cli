# Install and first run

Latch lets your AI agents use a computer you trust: its files, programs,
browser, Google account and, on a Mac, Messages and Contacts. That computer is
a host. Its gatekeeper refuses an agent's actions that send your data somewhere
unrelated to the task, that have nothing to do with what you asked, or that
you always deny: see [how it judges](how-latch-works.md#the-gatekeeper-and-the-device-rule).

You need macOS 13 or later, or 64-bit Linux, and a Plow account.

## Install on a host

On a Mac, [download Plow Latch](https://releases.plow.co/latch-cli/Plow-Latch.dmg),
open it and drag Plow Latch to Applications. It needs macOS 26 or later: on an
older Mac, it shows you how to install in Terminal. To let your agent use the
browser, finish setup in Plow Latch, then run `~/.local/bin/latch browser setup`
in Terminal.

On Linux, or in Terminal on a Mac:

```sh host
curl -fsSLO https://releases.plow.co/latch-cli/install.sh && sh install.sh
```

On a Mac, Latch installs `/Applications/Plow Latch.app` and links `latch` to it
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

On macOS 26 or later, open Plow Latch to start setup: the app walks you
through it. The Terminal installer starts setup itself, in the app on macOS 26
or later.

1. **Log in to Plow.** Text the code it shows from your phone.
2. **Optional: connect Google.**
3. **Optional, Mac only: turn on Messages and Contacts.** Grant Full Disk
   Access to Plow Latch.
4. **Say what agents are always denied** on this host ("Never delete my tax
   returns"), or nothing. It covers what agents do, not what they read: it
   can't stop an agent reading or copying a file. `latch setup` asks; the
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
one. Nothing updates on its own.
