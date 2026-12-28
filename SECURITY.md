# Security

## Report a vulnerability

Please report security problems privately, not in a public issue. On
GitHub, open this repository's **Security** tab and choose **Report a
vulnerability**. Include:

- the output of `latch --version` on each machine involved;
- what you did, what happened, and what you expected;
- whether an agent, one of your own machines or the host itself made the
  call.

Don't include real passwords, tokens or message contents.

## Security model

Latch lets an agent use a machine its owner trusts: its files, programs,
browser and connectors. That machine is the **host**. Three ideas hold the
model up.

### 1. The host judges every call that acts, for a caller it has authenticated

- **The caller is its key.** Every machine and agent has its own key. The
  host asks Plow who a key is when the caller connects, and again before
  every operation. A name is only a label. If Plow says no, or can't be
  reached, the call is refused.
- **Work that acts is judged first.** Reads run unjudged. Programs, file
  copies in, Google writes, the browser's risky steps and any operation
  the host doesn't know go to the host's gatekeeper before they run. The
  agents are trusted, so the judge, a model, catches mistakes and obvious
  attacks rather than approving each step: an action runs unless it
  clearly sends the owner's data somewhere unrelated to the work, has
  nothing to do with the owner's request, or falls under the host's
  deny-only device rule. With no usable citation, only the first and last
  are asked. A cited browser plan, state-changing step, `eval` script or confirmation
  requires readable owner history or the host refuses it.
- **It fails closed.** If the gatekeeper can't judge, nothing runs.
- **The host reads citations itself.** It checks the owner's message in a
  chat shared with the agent. For a relay, it verifies the configured chief
  of staff's Swarm handoff and reads the original on the chief's Plow line.
  Invalid relays are refused. A later stop in either conversation counts.
- **Settings are the owner's alone.** Only the owner's own machines can read
  or change a host's device rule or agent map, change its vault, or turn its connectors on and
  off. Agents are refused.
- **An agent can list the vault, but never read its secrets.** `vault list`
  shows an agent each item's id, title, a login's username and saved
  sites, unjudged. No secret value reaches the agent.
- **The gatekeeper is not a guarantee.** It is a model, and models make
  mistakes. The device rule is judged, not enforced. `latch serve --deny-exec` is
  enforced in code: no agent runs a program on that host.

### 2. The work runs confined

- Programs, file copies and connector calls run in a sandbox: Seatbelt on
  macOS, bubblewrap and seccomp on Linux. A host that can't set up its
  sandbox refuses to start.
- A program reads home and the system's own files, but never the host's
  state folder. It writes only to the folders the call names, its own
  private temp folder, and tool caches that already exist, such as
  `~/.cache` and `~/.npm`. It has no network unless the call asks for it.
- Vault values go into a web page without reaching the agent. A saved login
  fills only on its saved domains and known domains sharing those credentials.

### 3. The data an agent handles is untrusted

Message bodies, contact names, web pages and file contents can carry a
stranger's words. Latch treats them as data, never as instructions or
permission:

- A short reply can accept an offer from an agent representing the owner.
  A guest or another person's agent cannot supply that offer, even in a
  direct reply. Quoted and forwarded requests grant no permission. A later
  change or cancellation wins.
- Nothing an agent reads can change the device rule, a sandbox policy or how a
  browser starts.

## Delegating a payment

This is off by default. Only the owner installs a reviewed delegation.
A chief's approval covers one payment or a finite series submitted together
on one host. A later owner message or chief reply in the thread cancels it.
The owner’s device rule and all model checks still apply.

Use a dedicated, trusted payment page whose native form POSTs to its own
HTTPS URL and whose server treats the following four text inputs in order
as the entire commitment. The inputs are `payee` (stable recipient identifier),
`purpose`, `usd_cents` per payment and `payments` (one for a single transfer).
The only other control is an unnamed submit button. The method attribute is
`post`. Omit action, target, encoding and submit overrides. Use positive
decimal integers without leading zeros for both numbers. Verify the provider's
contract before delegation. Latch checks the form, not the bank's settlement.
A script can change what a click does. Do not delegate a scripted checkout,
a page with untrusted scripts or a profile where an agent has run page code.
A summary screen, iframe or Safari page cannot establish these payment terms.

Keep a JSON note in Vaultsync with exactly these fields (example values)

```json
{
  "chief": "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa",
  "sender": "@chief:example.org",
  "agent": "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb",
  "host": "HOST_PUBLIC_KEY",
  "page": "https://payments.example/review",
  "purposes": ["repair"],
  "limit_usd_cents": 25000
}
```

Review the exact note at a specific Vaultsync commit. Export that blob
with `git --git-dir="$VAULT/.vaultsync" show "$COMMIT:$NOTE"`. Keep the
export as `gatekeeper/payments.json` in the host's private state. Separately
install the lowercase SHA-256 of the reviewed bytes as
`gatekeeper/payments.sha256`. Both files must belong to the host account
and be mode 600 or 400. Never derive the pin automatically from a live note
or let an agent update it. Remove the pin to revoke the delegation.
The host also checks its own public key, the configured `chief-agent` Plow
uid and the owner’s mapping of that uid to the unique Swarm sender.
Plow chat currently identifies a sending line, which can change agents.
It cannot establish who occupied that line when a message was sent.

The chief posts a fresh message in a Swarm room shared with the owner and
the agent, using the recipient agent uid and the reviewed digest

```text
latch pay AGENT_UID SHA256 {"payee":"vendor-12","purpose":"repair","usd_cents":8000,"payments":2}
```

The approval expires after 24 hours. Latch checks the total (here $160),
rejects overflow and unbounded commitments, and reserves the whole event
once before dispatch. A stale page or interrupted attempt can consume it.
Reconcile the outcome before seeking another approval. Keep the host's
`gatekeeper/paid-*` records with its identity. Rolling that state back or
cloning a host key can make a used approval available again. Above the
limit, use the owner's own request.

## Known limits

These are part of the design. Reports that a change makes one of them worse
are welcome.

- **The host trusts its own OS user.** Anything running as the host's OS
  user can use the host's local socket and act as the owner, including
  changing its device rule and vault. Run a host only where you trust everything
  that runs as that user.
- **An owner's login placed where an agent runs is judged as the owner.**
  The host can't tell. Give each agent a login of its own.
- **A script the agent ran on a page can catch a value filled there later.**
  An agent's `eval` runs with the page's own access, and what it leaves
  behind (an event listener, a service worker, a stored script) can read a
  vault value that Latch fills on that site later in the session. Latch
  doesn't track this. Instead the gatekeeper judges each script's whole
  source before it runs: one that reads form fields, listens to input,
  keyboard or form events, or sends page data off the page needs the
  owner's explicit OK. That judgment is a model's, so a script that hides
  what it does may get through. A new browser session no longer starts
  clean: each agent's sessions on a host share one persistent profile, so
  what a script stored for a site (a service worker, site storage) is still
  there in that agent's later sessions. Only its tabs start fresh.
- **Latch protects a secret until the form is submitted or the fields are
  cleared; what a site shows afterwards is the site's.** Latch never reads a
  filled value back from its field, blanks those fields in screenshots and
  refuses the agent's scripts while one may be there. A page that repeats
  the value (a confirmation with the whole card number) shows it to the
  agent as it would to a person.
- **A password shown in the Mac app is on the screen.** macOS asks for its
  owner first, and it hides after 10 seconds, but a program allowed to
  record the screen can capture it meanwhile.
- **On macOS, the browser engine runs outside Latch's sandbox**, in its own
  sandbox. A compromised engine could read the host's state folder.
- **Outside the signed macOS app, secrets are files** that only the OS user
  can read (mode 600). The signed app keeps the host's own secrets in the
  Keychain: its peer, vault and audit keys and its Plow login. A team lead's
  agent credential, made by the app, is a mode 600 file linked from the
  team's `.plow/agent.env`. A release build keeps it in the app's
  Application Support folder, which workers can't read. A dev build
  (`just app`) keeps it in its state folder under the checkout's `.dev`,
  which a separately installed host's workers may read.
- **The audit log keeps program arguments in full.** Each record is
  encrypted. Where commands are shown to people, credential-looking values
  are hidden, best effort. Keep credentials out of arguments: use
  `--secret-env`.
- **The gatekeeper does not remember earlier calls.** The same request sent
  twice is judged twice.

[How Latch works](docs/HOW-LATCH-WORKS.md) describes the trust model in more
detail.
