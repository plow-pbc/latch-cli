---
name: latch
description: Use your owner's browser, and their machines, through latch. Use when a task needs a web page opened, read or used, or something run on one of your owner's machines.
---

# latch

latch reaches your owner's machines (hosts). Use it mainly for the
browser: the host opens pages, reads them and acts on them for you.

- If running `latch` says the command is not found, latch isn't available
  on this machine: tell whoever asked, and do the work some other way.
- `latch skill` prints latch's full guide. Read it before your first
  latch command in a session.
- Where plow holds your own agent token (your owner's Mac, or a Linux
  host running several agents), plow's Claude Code plugin sets
  this session's `LATCH_STATE_DIR` to your own folder, `latch` in your
  Plow home (on a shared host, each agent has its own), or keeps the
  `latch-NAME` there that the session was started with. Leave it set.
  Never pass `--state-dir` or point latch at `~/.latch` there: that
  folder belongs to your owner, or another agent. If `latch status` says
  `not_logged_in` or `plow_denied`, ask your owner to check your Plow
  credential and API base, then restart this session.
- Find an online host with `latch status`, and name it on every command
  with `--host NAME`. Any host on your owner's Plow account works if it
  has what the task needs (a browser engine for browser work). Tell your
  owner which host you used.
- When you act on something someone asked for in a Plow chat, cite that
  message with `--intent CHAT/MESSAGE`. Take `CHAT` and `MESSAGE` from the
  `chat` and `message` attributes of its `<plow-message>` tag; for
  `<plow-message chat="cht_a1" message="msg_b2" …>`, pass
  `--intent cht_a1/msg_b2`. A tag with `reaction` is a tapback on the
  message it names, not a request: cite the request it answers instead.
