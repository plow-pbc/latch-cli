# Browsers on a latch host

A host runs Camoufox, a Firefox build (see "Camoufox, the default
engine"), and Chrome for Testing (CfT) if its owner adds it. latch
downloads them, it does not ship them: on macOS and on Linux arm64/x86_64
`install.sh` installs Camoufox by default, about 1 GB on macOS and 1.5 GB
on Linux, and so does the Mac app's first setup, when it is copied from
the disk image. `latch update` keeps the engines installed, and installs
none on a host that has none. `--browser chrome` installs Chrome instead, about 360 MB (name
both engines with `--browser camoufox --browser chrome`), and
`install.sh --no-browser` installs no engine. On another platform it says
there is no build and installs none. On Linux it also installs Xvfb, for
hosts with no screen.

Chrome is the release pinned in `src/browser/cft.json`: the installer
fetches the zip for the machine's architecture, checks its sha256 against
the pin, unpacks it (`ditto` on macOS, `unzip` on Linux) into
`<state-dir>/plugins/cft/<version>/` (beside older versions, as gog's are,
until the new latch removes them once no host of an older one runs) and
copies the pin in as `manifest.json`, which marks the install complete.

On Linux, each runtime's engine draws on a private Xvfb display of its own
(see "Handoff and screenless hosts"), or on none with `latch serve
--headless-browsers`.

The download is `browser-engines.sh`'s, beside `install-binary.sh`, which
`install.sh` runs. `latch browser setup [--engine chrome|camoufox]` runs a
copy of it that latch carries, with the same pins, to install an engine
later (Camoufox unless it names `--engine chrome`); it is the host's
owner's command, run on the host, and refuses a
latch logged in as an agent. On Linux, installing an engine either way first
installs unzip, Xvfb and its runtime libraries if they are missing, asking for sudo once. An agent's browser call never downloads anything: with no engine it
fails with `engine_not_installed`, whose `details.setup` is the owner's
command (`latch browser setup --engine chrome` for an `open` that names
Chrome; `latch browser setup` for one that names no engine, whose message
also mentions `--engine chrome`). Its `details.installed` lists the
engines the host does have (`chrome`, `camoufox`; empty with none) and
`details.default` the one an `open` that names no engine runs on (null with
none), and its message says the same: an agent can `open` again on one of
those rather than wait for the owner.

A build may add launch arguments of its own (`args`) after the recipe's.
The macOS builds add `--disable-crashpad-for-testing`, which the pinned
macOS build does not act on: Chrome's crash handler still starts, writing
only to the runtime's scratch folder (`BREAKPAD_DUMP_LOCATION`), never the
user's Library. The handler leaves the browser's process group as it starts
and ends on its own soon after the browser does. The Linux arm64 build
leaves the flag out, because with it the network service crashes at once on
the Pi ("FD ownership violation") and no page loads.

latch hashes the whole unpacked build (every file's bytes and execute bit,
every link and folder) and refuses one that differs from the pin's
`tree_sha256` (`engine_unverified`), so a changed framework or helper is
caught, not only a changed main binary. A hash that matches leaves
`receipt.json` beside the build: the hashes it matched and every entry's
metadata (path, type, size, mode, inode, change times) then. Before each
launch latch compares that metadata alone, tens of milliseconds instead
of seconds, and hashes the whole build again only when anything in it was
written, replaced, renamed or chmodded since, or the pin changed. The
host does this check before it starts the worker, so the receipt is
written where the sandboxed worker could not; `latch browser setup` leaves
one at once, and an install by install.sh gets one at the first `open`.
Anyone who can write the plugins folder can write a receipt too: the host's
own user, whom latch trusts with its state directory anyway.

To pin a new release, run `python3 scripts/cft-pin.py VERSION` on a Mac
and put its output in `builds`.

## Camoufox, the default engine

`install.sh` (macOS and Linux arm64/x86_64), or `latch browser setup`
later, installs Camoufox, pinned in
`src/browser/camoufox.json` with the runtime latch drives it through, into
`<state-dir>/plugins/camoufox/<version>/`, about 1 GB on macOS and 1.5 GB on Linux:

- `camoufox/`: the Camoufox build (zip sha256-checked, unpacked with
  `ditto` on macOS, `unzip` on Linux) and the `version.json` camoufox-js reads;
- `node/`: the pinned Node (tarball sha256-checked);
- `runtime/`: the helper's package from `camoufox/` (Playwright below 1.63
  and camoufox-js, exactly as `package-lock.json` pins them), installed
  with `npm ci --ignore-scripts`. camoufox-js's native SQLite addon is
  replaced by a few lines over Node's own (`camoufox/sqlite/`), so no
  package downloads anything unchecked.

latch checks each part's tree hash against the pin, with a receipt as for
CfT (above).
`python3 scripts/camoufox-pin.py` prints them for both architectures of
the host's OS.

The driver (`src/browser/camoufox.rs`) runs latch's helper,
`camoufox/helper.mjs` (built into latch, written into the session's
scratch folder), on that Node. The helper speaks the driver operations as
JSON lines over its stdio and drives Camoufox through Playwright, which
reaches it over its own pipe (`-juggler-pipe`), never a port. latch's page
reader runs in Camoufox's isolated world; the agent's `eval` in the page's
own world (Camoufox's `mw:`). Each agent's Camoufox profile gets a
fingerprint of its own, made at its first launch and kept with it
(`fingerprint.json`; the pin currently claims macOS on every host): a site
sees the same device in every one of that agent's sessions. A new pinned
Camoufox version makes a new one.
Camoufox ships with password saving and form autofill off; its uBlock
add-on is left out.

`open` names Chrome to run on it where Camoufox is installed too:

    latch browser open --engine chrome https://example.com

A site may silently drop a sign-in from one engine and take it from the
other. Agents are taught (`SKILL.md`) to retry a sign-in that doesn't move
on once, in a new session on the other engine, and a login fill whose
fields the page kept says so in its answer's `next`. Any other kind's
`next` says never to submit again: kept fields don't prove it failed.

## terminal-browser (optional)

Install [terminal-browser](https://terminal-browser.sh) separately and
run `terminal-browser open` in a pane on the host. The host uses
`LATCH_TERMINAL_BROWSER` if set, then looks on the owner's login PATH.
`latch browser setup --engine terminal-browser` prints the instructions.

```sh
latch browser --host my-mac open --engine terminal-browser https://example.com/
```

A session opens and closes one tab in the most recently started pane.
It uses the **owner's own browser profile**, including cookies, logins
and site data. The usual gatekeeper checks apply. Fills that release vault
secrets require Chrome or Camoufox because terminal-browser cannot guard
popups. Downloads use terminal-browser's settings.

The owner can set `{"browser_engine": "terminal-browser"}` in `host.json`
for calls without `--engine`. The setting also accepts `camoufox` or
`chrome`. If omitted, Camoufox is the first choice, then Chrome.

Latch checks for loopback, link-local and private addresses on `open`,
`goto` and ordinary HTTP and HTTPS loads in its tab. Page scripts can
still reach local addresses through popups (`window.open`, `target=_blank`),
shared workers, service workers and WebSockets, which bypass these checks.
Terminal-browser ignores `allow_local_browsing`. Chromium does its own
DNS lookup, so it can connect to a different address than Latch checked.
When the host exits unexpectedly, DevTools disconnects and any remaining
tab can be closed in the pane.

## Safari (macOS)

On the Mac, run `latch browser setup --engine safari` for prerequisites.
Opt in once with `latch browser setup --engine safari --agent-sign-ins on`.
All trusted agents can use your signed-in sites, including via explicit or default Safari.
Safari reaches the LAN directly and cannot safely fill from the vault. LAN permission alone
does not grant access. Upgrades from before 226 try to preserve an agent’s explicit
or default Safari access if its successful audited open and current LAN settings
predate the switch. If the installer cannot confirm whether access carried over,
it warns and continues. Owner choices override imported access. Automatic routing
requires opt-in. To block new agent sessions, run
`latch browser setup --engine safari --agent-sign-ins off`. The result is
“New agent Safari sessions are off. Open sessions continue until closed. Local network settings are unchanged.”
An owner can close an existing session by hash.

The gatekeeper judges even a blank Safari window because it keeps the display awake.
To extend that hold between sessions, enable **Keep the display awake whenever Plow is serving**
in Host Settings → Sleep or run `latch settings set --display-awake always`.
Restore the default with `latch settings set --display-awake safari`. Both apply immediately.

Both modes prevent idle display sleep and the lock it triggers, even on
battery. Anyone nearby can use an unlocked Mac. Latch cannot unlock it.
After a restart, manual lock or lid close, someone must sign in once.
For cited agent `--needs sign-in`, a locked or busy Safari falls back before loading to
managed Chrome or Camoufox. Explicit Safari returns `screen_locked` on a locked screen.
Safari has no screenshots, uploads, downloads or `eval`. Files Safari saves land in Downloads.

## Calling from the host itself

Use the host's own state folder and its existing `serve`:

```sh
latch browser open https://example.com/
latch browser --session SESSION observe
latch browser --session SESSION close
```

A saved local host resolves without Plow and connects through the private
`serve-v5.sock` in its state folder; `--host` naming this machine does the same.
These calls use the same browser sessions, vault, gatekeeper and
audit as remote calls, with caller kind `owner_on_host`. A stopped receiver
returns `serve_required`, with instructions to start `latch serve`.

## Sessions

For Chrome and Camoufox, each `open` makes a new **session** in a browser of its own, its
**runtime**: its caller's profile (below), the engine `open` names (`--engine chrome`
or `--engine camoufox`; with neither, Camoufox if the host has it and it
checks out, else Chrome, and the answer's `engine` says which), and one
long-lived browser worker
(`latch browser-worker`, hidden) driving it, which the host talks to over
stdio. The worker drives CfT over `--remote-debugging-pipe` only: CDP on
Chrome's fds 3 and 4, never a port; Camoufox through its helper (above).
An engine the host does not have, or that its platform has no build of,
is refused with the engine's own error (`engine_not_installed`, naming
the owner's `latch browser setup`, or `unsupported_platform`): latch never
downloads one for a session or runs another in its place. The engine
can't change during a session; `open` and `sessions` say which it is.

The session's tabs and popups share its profile. A download belongs to
the session whose page started it; one that no page of the session
started is never listed.

A call has 60 seconds, every wait for the browser in it together (typing
adds 200 ms a character, a wait its own time): a page too busy to answer
gets `timeout`, never a call that hangs. A browser that leaves three
calls in a row unanswered is closed, and its session with it
(`browser_gone` on the third), and a worker that has not answered 30 seconds
past a call's time is stopped (`browser_gone`).

**Chrome and Camoufox keep a browser profile per agent on a host.** The profile is the agent's by its verified Plow uid
(all of the owner's own calls share one, `owner`), never by a name it
gives: `<state-dir>/browser/agents/<uid>/<engine>/`, whose `data/` is the
engine's data folder (Chrome's with password saving and autofill set off
at every launch, or Firefox's). Everything a browser keeps on disk stays
there from one session to the next, through idle expiry and host
restarts: cookies (HttpOnly ones too), site storage, the cache, site
settings and service workers, and so the sites the agent signed in to. Its
tabs don't: each session starts on its first page alone. A Chrome for
Testing update can sign its Mac profiles out once. Another agent's
sessions never see any of it. Vault items stay in the vault. There is no
reset yet: removing the folder, with no session open on it, starts the
agent over.

A profile runs one session at a time: an `open` while that agent has a
session live on the engine is refused `profile_in_use`, and the agent
opens tabs in the session it has. A session closes on `close`, after 30
minutes without a call (counted from the end of its last one), when its
browser fails to launch, or when the host stops; its browser closes then,
and its profile is free for the next. `close` answers at once: the session
is gone for every later call, and its browser closes behind the answer,
once every command still under way in it has answered in full (a `wait`
or a `do` plan to its end; a pending `handoff` ends with the session); a
host that stops waits for those. Downloads an agent saved with `download
get` are its own files, and the audit keeps its records as ever. `exec`
and file workers are denied the whole state directory, profiles included.

Earlier versions kept each session's own profile in
`<state-dir>/browser/sessions/`, and before that named ones in
`<state-dir>/browser/profiles/`: a host removes both as it starts.

## Commands

```sh
latch browser --host my-mac open http://example.com/   # a new session: its id is in the answer
export LATCH_BROWSER_SESSION=sbkpanajj…                # or --session S on each command
latch browser --host my-mac observe                    # snapshot o2: refs e1, e2, … (on screen; --all for every one)
latch browser --host my-mac do 'type e3 "Acme" -> field: e3=Acme' 'click e7 -> path: /cart'
latch browser --host my-mac do --plan-file plan.json    # the canonical plan (- for stdin)
latch browser --host my-mac do --confirm c4f1a09b2e3d7  # carry out a confirmation, then any steps
latch browser --host my-mac do --history r3f09a1c2b7e4  # what a request did, step by step
latch browser --host my-mac do --history r3f09a1c2b7e4 --shot final --output stop.png
latch browser --host my-mac act click e7 --check "text: Added to cart"
latch browser --host my-mac act type e3 "Ada Lovelace"
latch browser --host my-mac act select e5 Blue
latch browser --host my-mac act press e3 Enter
latch browser --host my-mac act scroll down            # or: act scroll e9 up
latch browser --host my-mac act back
latch browser --host my-mac find --role button --name Download
latch browser --host my-mac wait --text "Saved" | --ref e4 --state hidden | --url-path /done
latch browser --host my-mac screenshot page.png
latch browser --host my-mac goto https://example.com/next   # the active tab loads it (an empty URL is bad_arguments, exit 2, sent nowhere)
latch browser --host my-mac text | tab new URL | tab switch t2 | tab close
latch browser --host my-mac dialog accept | dismiss
latch browser --host my-mac eval --script-file check.js   # its JSON value
latch browser --host my-mac upload e4 ./invoice.pdf
latch browser --host my-mac downloads                    # d1, d2, …
latch browser --host my-mac download get d1 --output report.csv
latch browser --host my-mac fill --item v1 --suggested s3f2a1c09bd   # a mapping observe suggested
latch browser --host my-mac fill --item v1 --field username=e4 --field password=e5 --press e6
latch browser --host my-mac fill --field username=e4 --field password=e5 --press e6   # the login saved for this page's site
latch browser --host my-mac fill --item v1 --field otp=e7 --press e8   # the current authenticator code
latch browser --host my-mac fill --item v2 --field number=e4 --field expiry=e5 --field cvv=e6   # a card: no --press; then click Pay yourself
latch browser --host my-mac handoff --reason captcha      # the owner takes over; waits until handed back
latch browser handoff done [HASH]                          # on the host: hand the session back
latch browser --host my-mac sessions | close
latch browser --host my-mac open --engine camoufox --task basket https://shop.example/
```

`text` answers the page's main-frame text in its JSON, at most 20,000
characters (`truncated` when cut). An error is the usual JSON on stderr
with its exit code.

`fill` takes values from the host's vault without the agent ever seeing
one, into the elements the agent maps or latch suggested; `observe` shows
the items that fit, what the page asks for and latch's suggestions.
[VAULT.md](VAULT.md) has the rules. A field that does not keep the value
latch set stops the fill (`needs_owner`), with one exception: a stored
value with a line break (an import can leave one) fills a single-line
field without it, as a paste would, and the audit names the field under
`dropped_line_breaks` so the owner can fix it in the vault. A value split
across boxes must land whole.

`open` answers the new session's id, once (128 random bits), and its
engine. Every other session
command needs it, as `--session S` or `LATCH_BROWSER_SESSION`; there is no
default session, and a command without one gets `no_session` (exit 2),
which says so. Keep the id when `open` answers: latch never shows it again,
and a session whose id is lost closes itself after 30 idle minutes. The id is a capability, and a session is reachable only
with it and only by the caller (client key) that opened it: an id the
caller has no session for gets `no_such_session` (exit 1), another
caller's session `not_owner` (exit 4), and nothing reaches the session
either way. A session that ended because its host restarted (`latch stop`
and a start, an update, a crash, a kill or a reboot) gets
`session_ended` (exit 1) instead, for 7 days: its `host_restarted_at` says
when the host started again, and `next` says to `open` a new session,
since no retry brings the old one back. `do --history` and its
screenshots still read for it. The host keeps
`<state-dir>/browser/opened/<hash>` (the id's hash and its caller's key)
while a session is open; a session ended while the host runs (`close`,
idle, its browser gone) leaves none. `latch stop` answers how many browser
sessions it ended (`browser_sessions_ended`), and an install that restarts
the host says so too. `sessions` lists
the caller's sessions without their ids: task label (`open --task`),
engine, the site it was last on, its state and how long since its last
call. The audit records a short hash of an id, never the id, with the
task label, and the host's dashboard shows that hash on each row. Each
browser call's record also says where its time went (`timings`, in ms):
`gate_ms`, `launch_ms`, `action_ms`, `settle_ms` and `total_ms`, a part
left out when the call had none (`latch audit --help`). An owner
device (a `device`-kind client of the host's account) ends any session by
it: `latch browser close --session <hash>`; for anyone else a hash is no
id.

A vault fill holds its session's browser: the session's calls get
`session_paused` until the fill's cleanup is confirmed, and while a value
a fill could not clear may be on a page, until the session is closed.

Each element in a snapshot has its ref, role and accessible name, its
value (never for a password, a card's number or code, or another
secret-looking field, which is marked `secret`), checked/expanded/disabled/off-screen state, and the text of its
row or card. Every frame is read, cross-site and sandboxed ones included,
and listed with its effective origin (`self.origin` in latch's isolated
world; `opaque` for a sandboxed frame). A snapshot lists at most 200
elements, reads at most 50 frames, and leaves out a frame that does not
answer before the call's time is three quarters gone; any of these marks
it `truncated`. `observe --scope eN` lists one element's subtree.

An answer shows only the elements on screen, at most 60, and the frames
they are in, each frame's address without its query and cut to 80
characters; `omitted` says how many elements and frames it left out.
`observe --all` lists every element the snapshot read and every frame.
The snapshot holds them all either way, so a ref left out of the display
is still valid once it is shown, after `observe --all` or a scroll and an
`observe`. Only the display is cut: the audit, the gatekeeper and site
reservations read the full addresses.

A ref is bound to its frame's document: after a navigation, a ref from
before it is refused with `stale_snapshot`, with a fresh element list in
the error. Within a document an element keeps its ref from one reading to
the next, and an element the page adds gets a number no element had: a
button the page puts before a field moves nothing, and a ref read before
it still names the same element (one no longer on the page is
`no_such_target`). A target is scrolled only as far as a click needs, since a
scroll can move the page under it (a header that sticks once the page
scrolls): one already in view is clicked where it is, one a click would not
reach at the nearest edge (in a frame, also under the page around the frame)
is centred, and one a scroll brought into view is found again once the page
has moved. If the centre is still covered after centring, latch also checks for exposed points
near the edges that hit the same control. A target that is hidden, disabled,
covered or still moving is
refused with `covered_target`; a covered one's `covered_by` names what a
click would land on instead (its role and name, or a frame's site), and
one under a layer of the page around its frame says so. A click that lands
on the target's own container reaches it only for a checkbox or radio that
itself has no box or takes no pointer events: a selection card whose whole
box takes the click, over the input drawn inside it. A container hit for
anything else covers it (a button that takes no pointer events), and so
does a container that draws a ::before or ::after out of its flow, which
can lie over the target and take its click (one that takes no pointer
events is only drawn, and covers nothing).
Such a checkbox or radio with no name of its own is named by its card's
text. Input is the engine's own mouse and keys at a
person's pace (`isTrusted` is true); `select` focuses the list and types
the option's label, as a person picks one without opening it. `type`
types what the agent gives it into any text field, a password or a
one-time code field included; only a value from the vault (`fill`) stays
out of the agent's sight. While a dialog is open, every call but `dialog` is refused with
`dialog_open`. A key goes only to an element that takes the focus: a hidden
or disabled one, or one a dialog keeps the focus from, is refused
(`not_focused`). `type` into a field a dialog keeps the focus from (a
dialog's focus lock left active under one stacked on it), or one the
engine can't see holding the focus (Safari behind another window or app;
there a password or one-time code, a text with a line break, or one longer
than the field takes, is still refused), sets the value as a page's own script would, with its input and change events, so not
with trusted keys; `type` that leaves the field as it was, its keys turned
away, is `type_failed`.

`eval` runs the script's expression in the page's main frame, in the
page's own world (a promise is awaited), and answers its JSON value (at
most 1 MiB). Uploads and downloads move as files with matching sha256 on
both sides; a download is a handle (`d1`) until `download get`, which waits
a little for one still in progress and never hands over an incomplete one.
An engine without a command's optional feature (`eval`, `upload`,
`downloads`; CfT has all three) refuses it with `unsupported_capability`
before anything is dispatched.

The host audits each call: command, session, engine, tab, origin
(never the path or query), snapshot, target ref and role, the outcome,
and the client's parent process id. A plan
(`do`, or `act`) records its request id, its
step count and how many are goals, its status and stop (step and code),
each step's kind and outcome, and per action the step and action number,
operation, ref and role, how it was chosen (`ref`, or `model` with the
operation's and target's `p`, and what was left out to fit), the risk
`p`, the confirmation id when one was used, the origin, the
dispatch (`sent`, `refused`, `unknown`) and its screenshot's size and
sha256. Each decision-model call records its purpose, provider, model,
the provider's request id, latency and the kinds of data sent, never
content. `scripts/plan-metrics.py` reads these back from the records
`latch audit` shows:

```sh
latch --state-dir STATE audit --all | jq -c 'select(.type == "record") | .record + .record.details' \
  | python3 scripts/plan-metrics.py /dev/stdin
```

It prints, per plan, its actions, model calls, the model's total time and
its cost (an estimate: calls × Plow's stated $0.0001 a call), and over all plans
the plan share, confirmations and how they were answered, what followed
each stop, escapes to `eval`, turns, and stops by code.
What the gatekeeper judged is kept as `judged`: its kind, sites, a
fill's item kind and fields (never a value), and any URL by its origin;
never titles or a plan's steps and facts. `serve.log` names a browser
call by its command only; the dashboard and `latch audit` show `judged`
with credential-looking values hidden. Otherwise never page text, field values
or typed text: `type` records the text's length and sha256. `eval` records its script verbatim up to 4 KiB, its
size and sha256, and workaround tags (other frames, shadow roots,
synthetic events, setting field values, patching `fetch`/XHR, cookies or
storage, polling); files record name, size and sha256; an
`unsupported_capability` refusal records the capability, engine, origin
and command.

## The gatekeeper

Every caller's browser commands pass the host's gatekeeper. An agent's
are judged like its other calls: they run unless the judge clearly finds
exfiltration, an action unconnected to the conversation the agent cites
with `--intent CHAT/MESSAGE` (when it gives one), or one the host's device
rule denies. For a judged `do` plan, state-changing `act` step or confirmation with a citation, the
host must be able to read the owner's request and later messages. Otherwise
it refuses with `intent_required`. The owner's own devices cite nothing and are allowed
unless the device rule denies it. Opening a site (`open URL`, or `goto
URL` or `tab new URL` on another site) outside Safari and downloads run
unjudged. Judged,
each before anything of it reaches the page:

- starting Safari, including its display hold and the initial site origin, even
  when Safari is the default engine. For an agent, cite the owner's request
  with `--intent CHAT/MESSAGE` on open. The host reads that request again
  for each new origin (scheme, host and port) named by `goto` or `tab new`;
- each plan (`do`) and each `act`: its steps as written with each
  step's values, the page it starts on (URL and title), up to 12 nearby control names
  and, for the last button, up to eight lines from its section and four
  fields on a form it submits (no fields from Safari, secret and vault values
  hidden), each masked and limited
  to 100 characters, the sites it
  names and the vault items it may fill (kind, title and saved sites).
  Every click, typing, choice, keypress and fill is judged, one step on
  its own too; only a plan that just scrolls or goes back is not;
- every vault fill: a `fill`, each fill a plan makes (a literal fill step
  or one a goal chose), and every `do --confirm` that releases an
  identity: the item's kind and title, the sites it is saved for, the
  fields and the page's site, never a value. For logins, the judge also
  sees the goal being pursued. A literal fill uses the next goal in the
  plan, and a direct fill uses the last goal reached in the session.
  Without a goal, latch uses the session's `open --task` label if supplied.
  With neither, the judge still sees the cited request when available.
  The agent receives no vault values. Logins fill on saved sites and known
  sites sharing credentials. See [vault rules](VAULT.md#filling) for
  embedded forms. Code rejects mismatches (`login_site_mismatch`).
  A refused fill stops the plan at that step with the reason in `stop`.
  One exception: a card fill that was allowed and filled opens its
  checkout for 10 minutes, and the judge is told so when it judges the
  card. In that session, on that site and into the frames the card went
  to, the same card's approved fields and an identity's name and address
  fields fill with no judgment of their own; the audit's gate record is
  `{"verdict": "allow", "checkout": CARD}`. Any other field is judged, and
  a covered fill into another frame is refused and closes the checkout;
- every `eval`, judged on its whole script: a script that reads password
  or card fields, listens to input, keyboard or form events, or sends page
  data anywhere but the site itself is exfiltration unless the owner asked
  for exactly that;
- every upload (the file's name and size);
- an agent's `--confirm` of a click or Enter the risk decision paused,
  before it is carried out: what it does, the lines around it and the
  whole text of the fields it submits (up to 4,000 characters each, said
  when cut short; a secret field's text is never shown), so what was typed
  is judged with the click that sends it. A field that changes after it
  is judged sends nothing (`confirm_stale`); a secret or vault-filled
  field is bound only as hidden, so its value may change.

Scrolling, going back, page reads and screenshots are not judged:
the risk decision, confirmations and the
fill and pause checks above still hold. A refusal is exit 4,
`gatekeeper_denied`. Its `next` says what to do. When the gatekeeper stops
`do` before execution, `error.plan_started: false` means that request sent
nothing and created no journal. Missing history alone proves neither. With reason `unconnected` or `exfiltration`, ask the owner in chat,
saying what you will do, and cite their answer; with
`denied_by_rule`, don't. An unreadable citation for a judged plan, script, step or confirmation
is exit 4 with reason `intent_required`. A standing citation has its own
reasons: exit 4 with `standing_unverified` once the decision, its message or
the device rule no longer holds, or `standing_unclear` when it does not clearly
cover the action, and exit 3 with `thread_unreadable` when its chat can't be
read. An unreachable decision model is exit 3, `gatekeeper_unavailable`. A Safari destination check can fail after a click.
Read `steps` and `trail` and check what happened before resending. Owner calls
and local modes (`setup`, `handoff done`, `do --dry-run`) refuse
`--intent` instead of ignoring it. The call's audit record holds the
judgment as `gate` (verdict, probabilities, model, cost, latency, the
intent cited), never message text. `just gated-shopping HOST_STATE OUT`
measures a shopping task's judgments on the decision model.

## Plans, literal steps and confirmations

The agent writes every step and every piece of text; latch's decision
model only chooses: whether a click or Enter (or Space, which activates as
a click does) can't be undone, whether a
sentence check holds, and, in a step written as a goal, the next
operation and its target among those the page offers.

**The plan command** (`do`) runs up to 10 steps in order, within
`--within S` (default 120, at most 300). In the short form each argument is
one step: `click|type|select|press eN ["text"]`, or
`fill [--item vN] (--field F=eN… | --suggested S) [--press eN]`, with no item the login
saved for the page's site, as for `fill`; text to type goes in double
quotes (straight or curly). A step's check follows its last ` -> ` outside
quotes, so `type e3 "A -> B"` has none. These are the examples `do
--help` shows, one step per argument, each in single quotes so the shell
keeps its double quotes:

```sh
latch browser do 'type e3 "Ada Lovelace"' 'select e5 "Large"' 'press e3 Enter' 'click e7'   # literal steps on refs
latch browser do 'search for "blue mug"' 'add the note "Ring twice" for the driver'         # goals: they type only their quoted texts
latch browser do 'click e7 -> path: /cart' 'type e3 "Acme" -> field: e3=Acme'               # typed checks
latch browser do 'click e9 -> the cart shows 2 items'                                       # a sentence the model judges
latch browser do --fact street='12 Elm Road' 'enter the delivery street {street}'           # a fact a goal names
latch browser do --dry-run 'add the note "A -> B" for the driver'                           # the plan, nothing sent
```

A plan holds at most 10 steps. A ref is from the last page latch returned
(or `--snapshot`); an element keeps its ref while its document lasts, and
after a navigation, `observe` again for fresh refs. Before going on after a stop, read `steps` (each step's outcome:
those before the stop ran) and `stop` (its step, code and message), and
send only what is left: resending the whole plan repeats what already ran.
An answer that exited 5 names its request: read `do --history R` first,
and never resend it. `--plan-file` takes the canonical
plan object, which every short form compiles to:

```json
{"steps": [{"literal": {"op": "type", "ref": "e3", "text": "Acme"},
            "check": {"kind": "field", "value": "e3=Acme"}},
           {"literal": {"op": "click", "ref": "e7"},
            "check": {"kind": "text", "value": "Saved", "require_change": true}}],
 "within": 60}
```

`act` is a plan of one literal step (`click`, `type`, `select`, `press`,
`scroll`, `back`) with an optional `--check`, and the same answer. Refs
are from any page latch returned to the session (`--snapshot`, else the
latest); each is pinned to its snapshot before anything runs.

**Instruction steps.** Any other step is a goal in words, such as
`add the Greek Salad to the cart -> text: Added`; its quoted texts, and
the plan's facts (`--fact NAME=TEXT`) it names as `{NAME}` outside quotes,
are the only texts it may type (a `{NAME}` the plan has no fact for is
refused before anything runs), and a quoted URL is the only place it may
`navigate` to. `--item vN` names a
vault item the plan may fill from, by its id (`latch vault list`): the model may then choose one of
latch's suggestions for it (item, mapping and button, a card's with no
button, its Pay a click of its own; or `none`), never a
field or a ref of its own; a plan that names none never fills. `--dry-run` prints the canonical plan
and sends nothing; `--output F` writes the page as the plan ended (or
stopped) to F on this machine. Each pass reads the page and asks the
decision model once for the step's status, the line that best shows it is
complete, the next operation and its target, offering only what the page
allows: elements not disabled or covered (a cookie modal hides what is
behind it), field × text pairs always with `none`, dropdown options with
the one already chosen marked. A typed check decides completion
(`checked`); otherwise the model's `complete` at p ≥ 0.7 with an evidence
line (`model_assessed`). Before its first action a step whose result is
already a field's value, the address or the title ends `already_held`;
page text alone, such as a message an earlier step left, never counts. A
pass stops, in this order, at a CAPTCHA shown on screen (`needs_owner`; a
hidden one, such as a payment form's invisible check, is not a stop), a code stage
or a passkey stage (`needs_fields`, before the model is asked; a code
stage's stop points to SKILL.md's "Signing in" for the code; a passkey
stage goes on when a named item that fits holds a password, so the model
can take the page's password path, and otherwise says to use a password
or code the page offers, else stop and tell the owner: latch's browsers
offer no passkey, to the agent or to the owner in a handoff), `blocked`,
`unconfirmed`, `stuck` or `already_true`, a budget (8 actions a step, 30 a
plan, 2 waits a step: `step_budget`, `plan_budget`, `deadline`), a target
below p 0.5 (`ambiguous_target`, with candidate refs), text that was not
supplied (`needs_text`, naming the field), a sign-in form whose login
the plan doesn't name (`needs_login`, with the items that fit), a fill
with no suggestion chosen (`needs_fields`, with the page's fields, offers
and other controls, for a literal `fill`), the same action on an
unchanged page, or, in a step without a typed check, a second click or
submit of the same control (`repeat`), or two actions that change nothing
(`no_progress`), and a click or Enter that can't be undone
(`confirm_needed`). A page a step's click opens in a new tab is followed: the plan
goes on there, nothing comes to the front. Lines written since the step began, even with the
same words as before (a message an add-to-cart writes again), are marked
as new for the model. With no decision model, an instruction step stops
`model_unavailable` before anything is sent.

**Checks**, decided by latch's code and waited for up to 10 s after the
step's action: `origin: https://shop.example` (the origin, whole),
`path: /checkout` (part of the path; never the host or query),
`query: q=salad`, `text: Saved` (the page text holds it),
`field: eN=<value|checked|unchecked>`, `download: complete` (a download
this step started), and `new text: …` (or `"require_change": true`: it must
not hold before the step, and must after). Anything else is a sentence the
decision model judges: met at yes ≥ 0.7 with an evidence line chosen while
"none" stays below 0.3. A sentence that names a task rather than a page
fact is refused before anything runs (`vague_condition`, exit 2).

**The answer** has `status` (`reached`: every step `checked`,
`model_assessed` or `already_held`; `dispatched`: every step ran but one had no check;
`stopped`, with `stop: {step, code, message, …}`), `review: true` when the
last step rests on the model alone, `steps` (per step: `outcome`, its
evidence, its action count), `trail` (per action: page URL and title, `unchanged` and `marks` after a
click or key (what the page itself marks, by field name, never a value;
no `marks` says nothing about the form),
operation, target with role, name and row text, `chosen` (`ref`, or
`model` with the operation's and target's p), the risk `p`,
the confirmation used, `result` `dispatched`/`refused`/`unknown`, what
changed, `events` (a dialog, a new tab, a download, or an `http_error`: a
page load, XHR or fetch of the page's that the site answered with an
error status, such as a sign-in's 429, by its status, origin and any
`retry_after`, at most 5 between two answers), and `screenshot`: the handle `{"request": R, "shot": N}` of a
screenshot taken after it, or `{"suppressed": true}` after a vault fill or
while a filled value is on the page) and `page` (snapshot, URL, title, up to 40 lines, the element
list, bounded as every answer's is). A plan that stopped before sending any
action reads no new snapshot: its `page` is the tab's URL and title with a
`note` saying so, and a ref still names the last page latch returned (a
stop that offers refs, `candidates` or a `field`, reads one). A plan stops at the first step that does not pass, or at its
deadline; nothing is replayed or retried. Exit 0 is `reached` or
`dispatched`; a stop exits 1, or 4 for `confirm_needed`, `confirm_stale` and
`step_not_allowed`.

**Confirmations.** A standing decision always pauses without a preliminary risk
request. Repeat its original `--intent` with `do --confirm C` alone. Its message must
be among its chat's newest 100, read in one answer. It requires an
enabled native button on an isolated top-level page. Any associated form must submit
to the same origin. Hidden submitted values or clipped terms stop preparation.
Changed displayed terms, including choice labels, invalidate confirmation.
A POST to an address with a query the page's own lacks also stops it.
The worker restricts the whole session to the reviewed origin, then clicks the
button itself, not a point on the page: the page sees a script's click
(`isTrusted` is false). A hidden, disabled or covered button is still refused,
and so is a click that would wait for another command (`session_paused`).
Use a new session to browse elsewhere.

For ordinary clicks, latch asks the decision model whether it
would pay, place an order, send, publish or delete something, close or
cancel an account, order, subscription or ticket, sign out, create
credentials or otherwise can't be undone (closing a dialog, popup, banner
or menu is none of these, nor is choosing an option or opening a section
that submits nothing, such as how to pay), judged on the exact
element, its state (collapsed; checked, for a checkbox, radio or switch),
whether it submits its form, its row text, the page title and the lines of the form or section
around it; an Enter in a field is judged as its form's submit (the form's
submit control, else the form), and so is `type` text with a line break,
which the engine types as Enter. The action is then made only if the
worker, at dispatch, still finds that element and those lines unchanged;
a page that changed while the model answered stops with `stale_snapshot`,
nothing sent. At p ≥ 0.5 the step stops with
`confirm_needed` (exit 4) before anything is sent, with a confirmation: its
id, the target's ref and snapshot, the reviewed context, and a screenshot
of the page as a handle (`{"request": R, "shot": "final"}`), which
`do --history R --shot final --output F` streams to the client with
matching sha256 (Safari has no screenshot). In Safari, whose page can reach
latch's reader, the target's name and the lines reviewed and bound are the
ones macOS Accessibility shows at the action's point and around it, which no
page script can change: the largest part of the page around the target that
shows at most 60 lines. A total there that the page reprices makes the
confirmation `confirm_stale`. The agent confirms
with `do --confirm C [STEP…]`, and only so: a click sent any other way,
`act click` on the same ref included, is judged again and stops with a new
confirmation if it still looks consequential. A confirmation is used once, in the same session and document, and
only while what it approves is unchanged: the page's URL, the element and
its state, what it acts on (its form or submit control), where the form
or link goes, and the state of every control its action submits, hidden ones
included (a quantity, a limit price, an account, a recipient, an amount).
A secret or vault-filled control is bound only as hidden, so its value
may change. For ordinary confirmations, text the page shows but the form does not submit is not
bound, so a live quote, a clock, an ad, a choice's label or a total the
page reprices leaves the confirmation valid. Otherwise it is
`confirm_stale` with a fresh page (a quantity typed from 10 to 20 is
refused, even with the same ref, URL and button name). It needs
no new risk decision, so it still works while the model is down; an
agent's confirmation still needs the gatekeeper, and without it stops with
`gatekeeper_unavailable`. A
vault fill needs no confirmation: a card or identity fill presses
nothing, and the agent presses the page's button (Pay, Submit) itself, a click judged like any other ([VAULT.md](VAULT.md)). A step
whose `new text` check already holds stops before the confirmation is
spent.

**No model, no pass.** With no model reachable, a plan with a sentence
check stops with `model_unavailable` before anything is sent, and a click
or Enter that needs a risk decision stops with it before that action is
sent. If the model fails while judging a step's sentence check, the plan
stops with `model_unavailable` after that step's action was sent. Literal
`type`, `select`, `scroll` and `back`, typed checks and confirmations
already issued still work (an agent's while the gatekeeper answers).

**Request ids and the journal.** The client makes an id per request, so it
knows it even if the answer is lost: an exit 5 names it. The host journals
each request in its state directory (`browser/journal/<session hash>/`,
0600): its steps, each action before it is sent and once its result is
known, each step's outcome and the end, each synced to disk. `do --history R`
reads it while the plan runs, after its answer was lost, and after the host
restarted: an action whose result was never recorded reads `unknown`, never
`not_sent`, and a request that never ended reads `interrupted`. An id is
never run twice (`duplicate_request`). Only the caller that sent a request
can read it, or fetch its screenshots with `do --history R --shot N
--output F`. The host's owner fetches any screenshot an audit record names
with `latch audit shot RECORD N --output F` (`--host H` from another of
their machines): the host finds it by the record's session hash, request
and shot, and sends it only if its sha256 is the one the record kept. A
request's journal and screenshots are kept 7 days, after its session
closes too. While a value filled from the vault is on the page, a
screenshot shows the fields that hold it blank, and none is taken of a
fill step; latch redacts nothing else, so typed text and the rest of the
page can show, a card's number included if the page prints it after the
fill ([VAULT.md](VAULT.md)).

**Removed forms.** `act` on a name or description, `act --expect`,
`act --steps`, `act click --at X,Y`, `find "<description>"` and
`wait --for "<sentence>"` are usage errors: unknown arguments, or a
target that is not a ref, which points to the plan command.

**The decision model** runs in the host, never the worker, behind one
interface (`model.rs`): choose one option, or yes/no with a probability.
Answers are checked before use (an offered option; finite probabilities
covering the options and summing to 1). A choice below its top
probability gives way to the top option, and the call's audit record
keeps that answer's option ids and probabilities (`corrected`). Calls send
element names, row text, page lines, the title and non-secret field
values; never cookies, vault values, seeds or screenshots. The host holds
no model key: it asks Plow's decision route (`POST /v1/decisions`) with
its own Plow login, and Plow asks its decision model on OpenRouter,
with zero data retention, and bills the call to the host's Plow account, as
for any model call; the audit records provider `plow`, the model and Plow's
request id. A host not logged in to Plow, an account out of credits,
or a route that fails or can't be reached, means what needs a decision
stops with `model_unavailable`; there is no keyword stand-in. The message
says what fixes it: an account out of credits (Plow's 402) waits for the
host's account owner to add Plow credits, and every retry fails until
then; a login Plow refuses (401) waits for the host's owner to run
`latch login --again` on the host, and one that may not ask the model (403)
for `latch logout`, then `latch login` on an account that may; an
unreachable route or another error is
worth a retry later. The gatekeeper asks the same route, and its
`gatekeeper_unavailable` says the same. No command asks the model only to
report its health: a failure shows when something needs a decision.

## A sign-in code

A goal in words stops at a code stage (`needs_fields`) before typing
anything. How an agent gets the code, the vault's authenticator code, then
the code the site emailed or texted, and only then the owner, is SKILL.md's
"Signing in" (`latch skill`).

## For agents

- **One session at a time.** A session starts with the sign-ins your
  earlier sessions on the host left, and keeps them for the next: sign in
  with `fill` (or `handoff` what only the owner can do, on a host with a
  screen) only where you are not signed in already, and open tabs in the
  session you have rather than another.
- **A hard block is not a challenge.** A challenge has something to click
  or type (a CAPTCHA, "confirm you are human", a code prompt); a hard
  block ("You have been blocked", "Access denied", a check that never
  finishes) has nothing. A block alone doesn't imply an account task. Follow
  [Signing in](SKILL.md#signing-in) for account access. Otherwise stop and tell the owner.
  Never forward a challenge URL, retry a policy denial, bypass a CAPTCHA or repeat a submission.
- **A click that fails is not a reason for `eval`.** A click or key `eval`
  makes is not trusted (`isTrusted` false), which is what a site's bot
  defenses look for. A `covered_target` names what is on top: click the
  banner's or dialog's own button, as a person would.
- **A filled value stays in the page.** Never copy one out, repeat it or
  write it anywhere.
- **A purchase, in order:** `open` the shop; sign in with
  `fill` if it isn't; choose the items; at checkout `fill` the card, check
  the page, and click the order button yourself, carrying out the
  confirmation it may stop for with `do --confirm C`; `screenshot` the
  confirmation page; `close`.
- **Close the session when done.** One whose id is lost closes itself
  after 30 idle minutes.

## Handoff and screenless hosts

`handoff --reason captcha|2fa|passkey|signin [--within S]` hands the
session to the owner, for what only a person can do there. The call waits
until the owner hands it back (at most `--within`, 600 s by default).
Meanwhile that session alone is paused (`session_paused`; `close` still
works), other sessions go on, and its window is the one
thing latch ever brings to the front. The host's dashboard shows the
pending handoff with the session's id hash, the reason and the start of
the caller's key (without a dashboard, the log says so). The owner hands
it back on the host with `latch browser handoff done`, naming the hash
when several are pending: it runs against the host's own state directory
(`browser/handoff/`), which file and exec workers can never reach. The
answer is `handed_back` with a fresh look at the page; every ref from
before the handoff is refused with `stale_snapshot`. At the deadline the
session is the agent's again (`timeout`), its old refs refused the same.

A host with no screen a person could use (any Linux host, or any host
started with `--headless-browsers`) answers `handoff` with `needs_owner`
and `"reason": "no_screen"` at once, and its message says what to do
instead: for a code, ask the owner for it and type it; for anything else,
stop and tell the owner what the page needs. The stops that name the owner
as the way on (a CAPTCHA, a code stage, a fill the page would
not keep) say the same on such a host, never to hand off. On Linux, each headed session
runtime's worker starts a private Xvfb display (`-displayfd`)
for its engine, up for as long as the runtime. It listens on its socket
file in the runtime's private `/tmp` and on the abstract socket of the same
name, never on TCP. The engine's `DISPLAY` is `:N`, which X clients look up
as that abstract socket first: Xvfb holds it, and `-displayfd` skips a
number another server holds, so no other server can answer. (A socket
file's path as `DISPLAY` would avoid the abstract socket, but Ubuntu
24.04's libxcb can't parse one.) Anything on the host's network namespace
can reach the abstract socket, so Xvfb lets in only a client with the
runtime's random cookie, in an Xauthority file only the worker and its
engine see (`XAUTHORITY`). A Linux host never gives the engine its own
`DISPLAY`, even with a monitor attached: its desktop is outside the
runtime's bubblewrap.

## The engine is not inside latch's Seatbelt

macOS lets a Seatbelt-confined process re-apply only the profile it already
has, and every Chrome helper applies its own, so Chrome inside any latch
profile could only run with its sandbox off, which latch never does. The
host therefore starts the engine outside latch's Seatbelt, with Chrome's
own sandbox on for every renderer, GPU and utility process
(`--seatbelt-client`). What latch still controls:

- the pinned build, checked before each launch;
- a launch recipe that never opens a debug port, runs headless or turns
  the sandbox off (latch refuses one that does), with mock Keychain,
  no extensions and no crash reporter; headless comes only from the host's
  own setting (below);
- an environment of only `PATH`, `HOME`, `TMPDIR` and
  `BREAKPAD_DUMP_LOCATION`, the last three in the runtime's own scratch
  folder, removed when the runtime ends;
- every engine process in one process group, killed and waited for on
  close;
- where it goes. `open`, `goto`, `tab new` and a plan's navigation load
  only `http` and `https` addresses: `file:`, `chrome:`, `view-source:`,
  `data:` and every other scheme are refused with `url_refused` before
  anything is sent (by the host, before the gatekeeper is asked, and by
  the worker again). In CfT, every load of a `file:`, `filesystem:`,
  `chrome:`, `devtools:` or `view-source:` address, in any tab or frame
  and however it came about, is stopped before it starts
  (`ERR_BLOCKED_BY_CLIENT`). Camoufox has no such hook: there, a page's
  own link, redirect or script to a file is stopped only by Firefox's own
  rules. Neither engine lets latch stop a `data:` or `blob:` page before
  it loads (Chrome loads them past its interception); both engines refuse
  a page's own top-level `data:` navigation, and a `blob:` page a script
  makes does load. In both, a tab that ends up off the web anyway,
  `data:` and `blob:` pages included, is blanked, never read; `data:`
  images in a web page still load. Both engines reach the network only through a proxy in the
  worker that resolves each name itself and connects only to the address
  it checked, so the host's loopback, link-local and private addresses
  (Tailscale's included) are refused, by number or by a name that resolves
  to one. An owner who wants the browser on local services sets
  `{"allow_local_browsing": true}` in the state folder's `host.json`; it
  holds for every caller. A list of engines instead (`chrome`, `camoufox`,
  `safari`; `["safari"]`) allows it for those engines' sessions only. A session keeps the setting it
  started with: after narrowing it, close the open sessions.

Engines run headed by default: on macOS the browser is a real window in the
owner's session, so the host must run in the logged-in desktop session.
`latch serve --headless-browsers` runs every session in Chrome's headless
mode instead, with no window: for a test host nobody watches. Sites block
headless browsers far more often, so a host people use stays headed.
They stay out of the owner's way: Chrome starts with no window, every tab
latch opens is a new window behind all others (its page still visible and
unthrottled), and switching tabs brings nothing to the front. A page's own
JavaScript dialog still raises its window, and so can a tab the page opens
(`target=_blank`, `window.open`); in Camoufox every window a page opens is
a tab that loads in the background. `handoff` brings the window forward on
purpose (Camoufox's app by its pid).
Camoufox runs the same way: outside latch's Seatbelt, with Firefox's own
sandbox on for every web content process; the helper and the browser each
in a process group of their own, both killed and waited for on close; an
environment of `PATH`, `HOME` and `TMPDIR` (the scratch folder), plus the
session's fingerprint and `MOZ_CRASHREPORTER_DISABLE` for the browser and
the plugin's location for the helper.
A separate macOS user for engines is the later hardening.

## On Linux the engine runs inside bubblewrap

A Linux browser worker confines itself in bubblewrap before it starts
Xvfb or the engine, and Chrome's own sandbox runs inside that, in user,
PID and network namespaces of its own with its seccomp filters on. The
one exception is Ubuntu 23.10 and later (below). The runtime sees:

- the system files the engine and display need, read-only (`/usr`, the
  loader cache, fonts, name resolution, certificates, the time zone and
  the CPU list), and no home folder;
- of the state directory, only its own profile (read-write) and the
  engine's plugin folder (read-only); everything else there is an empty,
  read-only folder;
- its scratch folder (read-write) and a private `/tmp`, which holds the
  display's socket;
- its own `/proc`, showing only its own processes;
- the outbound network, as the engine needs it; latch's seccomp filter
  still refuses mounts, `ptrace` and VM sockets.

It sees no areas. The worker's environment is still only `PATH`, and the
engine's the four variables above (and `DISPLAY` and `XAUTHORITY`).

### Ubuntu 23.10 and later: page isolation off

Where AppArmor restricts unprivileged user namespaces
(`kernel.apparmor_restrict_unprivileged_userns` is 1) and Ubuntu's
`bwrap-userns-restrict` profile is in force, which `install.sh` loads
there, every program bwrap starts runs under that profile's `unpriv_bwrap`,
which denies the capabilities Chrome's sandbox needs: Chrome would stop
with "No usable sandbox". On such a host, and only there, latch starts
Chrome with `--no-sandbox` inside its own bubblewrap and seccomp: web
pages are no longer isolated from one another or from the browser
process, but latch's sandbox still confines them all, as above. The
`open` answer and `latch status --local` say so as `"page_isolation":
"page isolation off on this host"`. Camoufox runs as everywhere else.

## Tests

`src/browser/tests.rs` runs real sessions against the pinned CfT
and Camoufox in `.dev/cft-state`, which `just test browser` (and the gate,
`just test`) installs first; CI does the same. They run headless, so a test run never puts
a window on the screen. `just test-headed` (the `headed-tests` feature)
runs the same tests headed, where the checks that the engine never becomes
the front app have something to check; it is not part of the gate. In headless
Camoufox, native macOS select menus are disabled too: Firefox's headless
flag alone does not prevent those menus from reaching the desktop. Headed
runs retain the engine's native menus.

On a macOS CI runner with a logged-in graphical session, run the opt-in
suite and record its wall-clock time with:

```sh
cd latch
/usr/bin/time -p just test-headed
```

Use a dedicated runner desktop: this suite intentionally opens browser
windows and exercises focus and handoff. A runner with only an SSH login
and no graphical session cannot validate those behaviors. Keep the default
`just test` headless; run the headed suite as a separate CI job. The timed
command includes engine preparation and compilation; use the reported
Cargo test duration to distinguish test execution from setup.

`LATCH_CFT_STATE` points the test
at another state directory. Without an installed engine the test fails,
naming what to run. `src/browser/tests/steps.rs` covers literal steps,
checks, confirmations and the journal, with a fake
provider that answers from fixed facts about the test site and can be made
unreachable; the risk decision and a sentence check on the real model,
through Plow, are built only with `--features live-model`, which `just
gatekeeper` runs.

On Linux they are built only with `--features linux-browser-tests`, which
`just test` (on Linux, or `--linux` in the test container) builds
with, against the engines installed in `.dev/cft-state` or
`LATCH_CFT_STATE`. Missing GTK3/audio/X11/DBus libraries join the
installer's root package step; browser, Node and helper files stay inside
the state folder.
There the sandbox checks look at the user namespaces and
seccomp mode of the engine's processes, exec's view of the network at
`/proc/net`, and the front-app checks have no front app to watch.

These real-engine tests are also the driver conformance runner: each runs
once per engine, as `browser::tests::cft::NAME` and
`browser::tests::camoufox::NAME`, Camoufox on both platforms (and the same
under `fills` and `steps`).
A new engine joins by one line in the `conformance!` macro. Checks after
its `mac:` are tagged `mac`: what macOS can answer differently from Linux.
On macOS the gate runs only those of an engine Linux also runs (and all of
an engine Linux has no pin for); Linux runs them all.
