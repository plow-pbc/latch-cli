# How the desktop app works

A host does your agents' work. Its gatekeeper judges the actions that
matter (reads aren't judged), its vault holds your secrets and its audit log
keeps a record of what happened.

## Hosts and agents

**A host** is a computer that runs `latch serve`. It does the work: it runs
programs, copies files and drives a browser. It also holds your vault and the
audit log.

**An agent** logs in with its own Plow credential. It can send requests to
your hosts. It can't change your device rule, get a vault value back from
the Plow desktop app or turn connectors on.

**Plow is the directory.** It says who each caller is and where your hosts
are. A file's bytes and a program's output go straight between the two
computers, encrypted, and never through Plow. What the gatekeeper judges does
go to Plow: the request, the device rule and the message the agent cites,
with your later messages.

## The gatekeeper and the device rule

Before a host runs work that matters, its gatekeeper decides whether it may
run.

- **Some operations run unjudged,** such as reads (copying a file to the
  agent, listing the vault), closing a browser session, and browser plans
  made only of explicit scroll or Back steps (a goal like "scroll down" is
  judged).
- **Judged actions run unless the judge clearly finds** that one sends your
  data, files or secrets somewhere unrelated to the task, that your device
  rule denies it, or, when the host can read the conversation the agent
  cites, that it strays from it. Unsure means allow, and a task's ordinary
  steps (signing up or in, paying what you'd expect) are part of it.
- **The agent cites your message.** When it acts on something you asked
  for, it passes `--intent CHAT/MESSAGE`, the ids of that message and its
  Plow chat, from any chat you share with it (your 1:1 or a group); a
  Swarm message is cited as `--intent ROOM/EVENT`. The host reads that
  message itself, with the later messages in its Plow chat; for a reply in a
  Swarm thread, that thread; for any other Swarm message, the room's later
  unthreaded messages and the replies to it. Only when it reads them all
  does the judge check the action against that conversation, a later “stop”
  there included. If the host can't read the cited conversation, the
  step stops before judgment and the agent can retry with the same citation.
  Without a citation, or with someone else's message or a closed thread,
  normally only exfiltration and your device rule apply. A judged browser
  plan, state-changing step, `eval` script or confirmation rejects an invalid citation. `latch vault create` is refused outright without a conversation. For Swarm citations, each host maps the
  agent to its Swarm account: `latch agents map my-agent @my-agent:plow.co`. An agent quoting
  you, other people's messages and web pages are context, never you.
- **A saved login fills on its saved domains and known domains sharing
  that login.** Both page and frame must use HTTPS. An extra embedding
  permission applies only to the page surrounding the form.
- **It fails closed.** If the host can't judge a step, that step doesn't run.
  Earlier steps of a browser plan may already have acted.

**The device rule** is plain words, one per host: what agents are always
denied there (“Never pay anyone or delete my photos”). It applies only to
judged actions, so it can't stop an agent copying a file from the host. It grants nothing, and your
own calls are judged only against it. `latch setup` asks “Always deny:”
once; the Mac app sets it in Rules. Edit
it on the host, or from another of your computers with `--host`:

```sh host
latch rules edit
latch rules edit --host my-mac
```

A model judges each action, so it isn't a guarantee.
`latch serve --deny-exec` is: no agent runs a program on that host.

## The vault

The vault keeps logins, cards, identities and notes on the host, encrypted.
Your agents use them without the desktop app returning the values; a site can still
show one (below).

- You add secrets at a prompt, from your phone (`latch vault link`), or from
  another password manager's export (`latch vault import`).
- A fill puts a value into a web page, and the desktop app masks the fields it
  filled. A value the site displays elsewhere, such as a preview as it's
  typed, reaches the agent: see [Known limits](security.md#known-limits).
- A card waits in the page's fields, blank in screenshots, until the agent
  presses Pay itself, and an identity's values until the agent submits the
  form.
- An agent can list the vault's items, with their titles and sites, but never
  their secrets.

## The audit log

The host keeps a sealed record of every request: who asked, for what, the
gatekeeper's verdict and the outcome.

```sh host
latch audit
latch audit verify
```

`latch audit verify` checks the records' chain without the key. It catches a
record that was changed, reordered or removed, though not records cut off the
end. `latch dashboard` shows requests live. Each allowed action that needed
your message is recorded before it runs. Each gatekeeper call is also kept
for seven days, with its probabilities, prompt, model and cost. `latch audit
judge ID` reads one; Activity's “Gatekeeper requests” opens them.

## Where things run

| | Mac | Linux |
|---|---|---|
| Sandbox | Seatbelt | bubblewrap |
| The host runs as | a launchd job | a systemd user service |
| Secrets | the Keychain, in the release app | files only you can read |
| Messages and Contacts | Yes | No |
| Browser windows | on your screen | a private virtual display |
