# Google through latch

A host runs gog ([openclaw/gogcli](https://github.com/openclaw/gogcli), MIT
licensed), the release pinned in `src/google/pin.json`. latch downloads it,
it does not ship it: `install.sh` fetches the release for the machine's OS and
architecture, checks the binary's sha256 against the pin, and puts it in the
state directory's plugins folder, `<state-dir>/plugins/gog/<version>/gog`
(`sh install-binary.sh --state-dir DIR latch` for another state directory). The host looks for it there and nowhere else. Run
`install.sh` again after a latch upgrade that changes the pin; the new gog
goes into its own version folder beside the old one.

`plugins/` is the only part of the state directory a worker may see: the
Google worker reads and runs its own gog folder, read-only, while `exec` and
file workers can neither read nor run anything under the state directory.

Google is off on a host until its owner runs `latch plugins enable google`
there, with or without `latch serve` running: the setup checks that gog is installed
and that Plow has a Google account connected for this host to use. With
none connected, the command (never the host) gets a single-use Google
sign-in link from Plow, `sign_in_url`, which works once, for about 2
minutes. At a terminal it shows the link and a QR code and waits up to 5
minutes for an account Plow did not have, renewing the link if it expires
unopened, then turns Google on; otherwise it fails with
`google_not_connected`, the link in `sign_in_url`. `--events` reports the
wait as JSON lines for an app: `hello`, a `link` for each link, then one
`result` or `error` (`sign_in_timeout` when the wait ended first).
`--add-account` turns Google on and offers a link for another account.
When Google wants the owner to sign in again with a connected account
(Plow can no longer get it credentials), that is `google_needs_sign_in`,
naming the accounts: an enable with none working offers the same link and
waits until an account works (one of them signed in again, or another one
connected); with some working it turns Google on and names the rest in
`needs_sign_in`, as `setup --status` does. An agent's call on such an
account gets the same code. With no connected account, an agent gets
`google_not_connected`. If all need sign-in, `accounts` returns `google_needs_sign_in`.
With `require_google_account` on, an unnamed agent command with several accounts returns `account_required` first.
Since an agent is refused `plugins enable`, their
`next` says to ask the owner to run `latch plugins enable google` on the
host.
The link is a credential until used: latch never writes it to the audit,
saved state or a log, and `connect_url` stays Plow's public Connections
page. Until then every Google call gets `not_enabled`. `latch plugins disable google`
only stops this host asking Plow for Google credentials; nothing is revoked
at Google or Plow, and other hosts keep their access.

The host checks gog's sha256 against the pin before every run and refuses a
gog that does not match (`gog_unverified`). Every Google call gets a unique OS
temp folder with mode 700, granted only to its worker. The host state
directory stays denied to all workers.

```sh
latch google --host my-mac -- accounts
latch google --host my-mac --account me@example.com -- gmail search 'subject:example'
latch google --host my-mac --account me@example.com -- gmail send \
  --to someone@example.com --subject Example --body-file ./body.txt --attach ./report.pdf
latch google --host my-mac --account me@example.com -- gmail attachment MESSAGE ATTACHMENT --out ./report.pdf
```

Agents should read [GOOGLE-AGENT-GUIDE.md](GOOGLE-AGENT-GUIDE.md), which is
built into latch: `latch google --help` prints it. latch google copies the opinions of plow-gog
(the old Latch app's planner, which Plow's Google route also runs), keeping its
own stricter command list, files, token handling and sandbox;
`src/google/parity.rs` runs plow-gog's test argv through latch and says where
latch differs.

`--account` (a comma list allowed) and `--confirm-conflict` may come before
`--` or anywhere among gog's arguments. Name the intended account on every command.
The owner can run `latch settings set --require-google-account on` on the host.
It prints the saved settings and takes effect without a restart. Use `off` to
restore the default. With this on, agents must choose among multiple connected
accounts, including any needing a new sign-in. Update both client and host
to check conflicting flags. Older clients send only their resolved selection.
A single account remains implicit. Help and `accounts` need no selection.
Gmail search and calendar calendars/events/freebusy/conflicts merge the
requested accounts, or all connected accounts by default, running at most
four at once. An account the owner connected without that kind of read (Plow's token answer gives each
account's `capabilities`) is skipped with reason `no_access` instead of run.
Free/busy without `--select` reports only the calendars asked for: Google
can answer a person's calendar that is not shared with the account under
`primary`, with the account's own busy time, so unless `primary` was asked
for (by name, by naming no calendar, or `--all`) that answer is dropped, and
beside it each id asked for without an answer of its own comes back with a
`notShared` error. `--select` passes gog's projection through unchanged.
Other operations need one account. Calendar event lists read `--max 100` and use the host's time zone
(`--timezone`) unless the agent chose; merged ones come back compact
(`summary`, `startDayOfWeek`, `startLocal`, `endLocal`, `allDay`,
`attendees`, `transparency`, `declined`, `id`, `account`) and are cut at the
last whole event past 40,000 characters, with `truncated: {omitted, after}`.
File arguments refer to the client's files. Downloads report client paths,
sizes and SHA-256, and transfer the bytes separately. Calendar
create/update/move/delete supply `--send-updates all` unless a mode was
supplied. A create or update at an exact time (`--from`/`--to` with an
offset) is set in the host's zone (`--start-timezone`/`--end-timezone`)
unless the agent named one; gog alone would give it a fixed-offset zone
(`Etc/GMT+8`) that ignores daylight saving. Upstream gog's `respond` verb has no notification-mode flag.

Timed creates (any create but `--all-day`) check busy time on every calendar
the owner shows (`selected`) on every connected account with Calendar
access (Plow's token answer says which), read-only ones included, plus the calendar being booked (probed even when the account shows
none). An account whose calendar list answered with nothing shown has nothing
to be busy on and counts as checked; one whose list failed does not. Busy or incomplete checks refuse with
times and unchecked account names. After the owner agrees, repeat the command
with `--confirm-conflict`. That submission is checked again. A calendar Google
answers `notFound` for (no access, as with a subscribed holiday calendar) does
not block the booking; the created event's answer names it in
`could_not_check`. Any other per-calendar error, or an account where nothing
answered, makes the check incomplete.

The host obtains short-lived credentials from Plow for each operation. A Google operation has a host deadline of 90 seconds, leaving 30 seconds
inside the client answer window. Expiry kills the worker and gog together.
A read timeout exits 1; a write timeout exits 5 because its outcome is unknown.
Check Google state before resending a timed-out write.
Follow the repository's Google testing restrictions when using real
accounts: marked fixtures only, the reserved calendar day, and final empty
marker searches on every account.

`src/google/schema.json` is the pinned CLI's grammar trimmed to the reviewed
Gmail/Calendar commands, aliases and flags. Regenerate it with:

```sh
python3 latch/scripts/google-schema.py /path/to/pinned/gog latch/src/google/schema.json
```

Review changes to the grammar and file flags together with `policy.rs` when
upgrading gog. The script drops flags latch refuses: `--inline`, tracking,
bulk `--query`/`--thread` on single-message actions, and `--raw-file` (a raw
message whose recipients the audit could not see). The four release executable hashes (macOS and Linux, arm64 and
amd64) live in `src/google/pin.json` with the version. latch compiles that file
in and takes both from it: the host looks for gog in that version's folder and
checks the hashes before each child starts.
