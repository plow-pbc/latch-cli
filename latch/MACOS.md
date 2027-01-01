# latch on macOS

On macOS a release's latch is `/Applications/Plow.app`, or
`~/Applications/Plow.app` for a user who can't write `/Applications`. Its
executable, `Contents/MacOS/latch`, is the same `latch` binary Linux ships
bare. The bundle gives that binary a signed identity, so the owner can grant
it Full Disk Access the supported way and it can keep its secrets in the
Keychain, and it carries the app's window.

## The bundle

`scripts/macos-app-bundle.sh` builds it from a latch binary:

- `Contents/MacOS/latch`, the bundle's executable (`CFBundleExecutable`);
- `Contents/Frameworks/libPlowLatchUI.dylib`, the app's window: a SwiftUI
  library (`latch/gui/`, built universal by `gui/build.sh`, Xcode 26 or
  later);
- `Contents/Info.plist`, written by the script: bundle id
  `co.plow.latch.cli`, macOS 13 or later. `CFBundleShortVersionString` is
  the version (0.1.0) and `CFBundleVersion` a release's build number (1327
  for `v0.1.0-1327`), so each build is distinct; a version with no build
  number is used for both;
- `Contents/Library/LaunchAgents/co.plow.latch.cli.login.plist`, the
  agent behind the window's "Start when you log in": registered with
  ServiceManagement, it runs the bundle's `latch serve -d --again` at login,
  on latch's default state folder, so the window offers it only when it
  runs on that folder;
- `Contents/Resources/AppIcon.icns` (`latch/macos/`);
- `Contents/embedded.provisionprofile`, the Developer ID profile that lets
  the signature claim latch's keychain group.

**The window.** When LaunchServices opens the app (the Finder, the Dock,
`open`, a login item) with no arguments, or exactly `--state-dir PATH`
(`open APP --args --state-dir PATH`), latch sees its own bundle id in
`__CFBundleIdentifier`, loads the window's library and hands it the main
thread (`src/gui.rs`): a normal Dock app. The window needs macOS 26 or
later; below that the app shows one alert pointing to `latch setup` and
quits. Every other run of the same binary is the CLI and loads no AppKit or
SwiftUI. The window gets everything it shows from this bundle's own latch,
run with `--state-dir`, except two things. A login's password, shown only by
the signed app once macOS has checked the owner, is read inside the app's own
process, by a function latch hands the window. Agent Teams' teams come from the
separately installed `kitchen` (`kitchen ls`), joined to agents by the uid
in each team's `.plow/agent.env`, so `--state-dir` doesn't change which of
this Mac's teams show or can be started and stopped. A team whose lead is
live shows its session in a terminal in the window (`kitchen attach sous`, in
SwiftTerm); closing it or leaving the row only detaches. The window remembers a `--state-dir` it was opened
with and goes back to it on a launch with no arguments, since macOS's Quit &
Reopen (after Full Disk Access is granted) drops them; opening it with
`--state-dir` naming latch's default folder forgets it.

The window walks a new owner through setup: log in (`login --events`), a
scripted example of the gatekeeper checking an agent's steps (nothing is
judged or sent), Google and Contacts & Messages, both optional (`plugins
enable`), and Keep Plow ready, whose button starts latch (`serve -d`). Then
it shows this Mac's `status --local`. It remembers only which
screens were passed, in its own preferences; a relaunch resumes at the first
screen not passed. `swift run Snapshots DIR` in `latch/gui` renders every
screen and state, light and dark, on a sample latch; `gui/build.sh
--test-hooks` builds a window an end-to-end run can drive.

`gui/hooks.sh` drives that build from a terminal, for a local check of
launch, the flow's state and what it records (`App/TestHooks.swift`; not
run in CI). Its commands are model intents: `send primary` calls the
flow's primary action as its button would, but no control, focus or
keyboard is involved, so it is not a click test. It builds its own app,
`.dev/hooks/Plow Latch Hooks.app` (bundle id `co.plow.latch.hooks`), on
this checkout's debug latch with no Plow, and opens it on a fresh
`.dev/tests/hooks/state`. That app is background-only: no window, no Dock
icon, and its flow starts without a window, so a screen's own work (Log in
starting a login as it appears) doesn't run. `build --window` makes one
that shows its window, for the hooks that snapshot or resize it. `quit`
deletes the app's preferences. For example, Welcome's primary action
leading to Log in:

```sh
latch/gui/hooks.sh build    # about 1 min cold, 20 s warm
latch/gui/hooks.sh open     # "opened on …/.dev/tests/hooks/state"
latch/gui/hooks.sh state    # "step": "welcome", "windows": []
latch/gui/hooks.sh send primary
latch/gui/hooks.sh state    # "step": "login", "passed": {"welcome": "continued"}
latch/gui/hooks.sh quit
```

From `open` to `quit` this took 1.6–2.7 s on an M5 Max.

`open --fixture SPEC` opens it on made-up data instead of latch's
(`App/Synthetic.swift`): logged in, set up, this Mac serving, and the main
window showing (with `build --window`). SPEC sizes it, for measuring the
main window: `hosts=` 1–8 (this Mac, one online, one offline, then a long
name and one whose state Plow can't say), `records=` on each host,
`vault=` items on each, `agents=` 1–8, `rate=` new records a second, and
`delay=` milliseconds each read takes. `send measure PATH` then times every
hook after it, one JSON line each in PATH, with the hook's name but never
its argument (a vault value can be one): `visible_ms`, until the window
server's image of the window first changes, looked at on each display
refresh for up to 2 s (null if it didn't change), and `next_refresh_ms`,
when the refresh after the action was due, which only schedules a frame
and is no proof the change was on it. `visible_ms` is the first change of
any pixel, which a blinking caret or a spinner can make early: check that
the intended content appeared too (`send snapshot PATH` after the hook). Both are null with no window. `send
measure` with no path stops. Each timed hook and each screen's reads are
signposted (`co.plow.latch`, Points of Interest) for Instruments, the
evidence for a visible-response budget alongside `visible_ms`.

```sh
latch/gui/hooks.sh build --window
latch/gui/hooks.sh open --fixture hosts=8,records=10000,vault=1000,agents=5
latch/gui/hooks.sh send measure "$PWD/.dev/tests/timings.jsonl"
latch/gui/hooks.sh send host my-pi
latch/gui/hooks.sh send section activity   # {"command":"section","next_refresh_ms":…,"visible_ms":…}
latch/gui/hooks.sh quit
```

`scripts/package-release.sh` puts the bundle in a macOS release archive,
ad hoc signed (`scripts/macos-sign-app.sh`), with a `latch` symlink beside
`install-binary.sh` that leads into it. The release workflow
(`.github/workflows/release.yml`, on macOS 26's Xcode) then signs it inside
out with the same script: the window's library, then the bundle, with
Plow's Developer ID, the hardened runtime and
`latch/macos/latch.entitlements` (app id `3559PD337Z.co.plow.latch.cli`,
keychain group `3559PD337Z.co.plow.latch`); it notarizes it and staples the
ticket.

## What the identity is for

- **Full Disk Access** (Messages, Contacts) is granted to the app. macOS
  holds a grant against the bundle id and its signer, so a new build signed
  the same way keeps it. `latch setup` and `latch plugins enable` name the
  app to grant: the `.app` the running latch is inside, or the binary
  itself when it is in none (`src/plugins/host.rs`).
- **launchd runs the app's latch.** `latch serve` starts the host as a
  launchd job running the canonical path of the latch it was run as, which
  through the link is the one inside the app, so macOS treats the host as
  the app and not as the terminal that started it (`src/managed.rs`). The
  Full Disk Access check with no host running is a one-shot launchd job for
  the same reason (`src/messages/access.rs`). The jobs' plists are in the
  state folder, loaded for that start only, never at login.
- **The Keychain.** A latch whose signature holds latch's keychain group
  keeps its key, Plow token and vault custody key there; any other build
  keeps them as files in the state folder (`src/secrets.rs`).

## Install and update

`install-binary.sh` sees that the `latch` it was given leads into an app
bundle. Then it copies the whole bundle to `/Applications`, for every account
on the Mac, when this user can write there (an admin can, with no sudo) and
no other user's copy is there. Otherwise, as for a standard user, it goes to
`~/Applications`, this user's own. An app there by the same name that isn't
latch (another bundle id) is never quit, moved or removed: latch goes in
the other folder, and when the only folder it can use holds one, the
install stops before changing anything. Two "Plow" apps can then show in
Spotlight: delete the other one when you no longer use it, and the next
update moves latch to `/Applications` when you can write there. The installer never asks for sudo on macOS. It
replaces the copy there unless every file is the same (a new window with the
same latch is a new app), and makes `~/.local/bin/latch` (or `--bin-dir`'s)
a symlink to `Plow.app/Contents/MacOS/latch` in that folder. Once
the rest of the install is done it removes this user's copy in the other folder, such
as one an earlier latch put in `~/Applications`, so only one app has latch's
bundle id; a link to latch that led into it, other than
the one the installer makes, must be made again. macOS keeps "Start when you
log in" for the copy it was turned on in, so when it was on there, the new
copy's latch turns it on again (`latch login-item --again`, internal) once
the host is started again, since turning it on runs it once. A window open
from that copy runs that copy's latch by path, so the installer quits it
(SIGTERM to the pid `lsappinfo` gives for it) before removing the copy, and
opens the new copy once the install is done. It keeps that copy only while
a host from another latch version, which it could not stop, may run from it,
or a window from it has not quit 10 seconds on, or while something that isn't
latch's app is at its path or beside it (`Plow.app.new`, `Plow.app.old`). `$LATCH_APPLICATIONS` names a folder to use in place of
`/Applications`: the installer tests and dev installs use one, so they never
touch the real one.

A first install at a terminal (no login in the state folder yet, no
`--non-interactive`) ends by opening the installed app on macOS 26 or
later, with `open APP --args --state-dir PATH` when `--state-dir` was
given (as an absolute path), so its window takes the owner through setup;
before macOS 26 it runs `latch setup` in the terminal, as on Linux. Before
macOS 13 the installer refuses and installs nothing.

`latch update` (`src/update.rs`) downloads the release archive, checks it
against the signed `SHA256SUMS`, and refuses the app unless it is
`co.plow.latch.cli` signed by team 3559PD337Z, intact, and accepted by
Gatekeeper. Then it runs that release's own `install-binary.sh`, with no
`--bin-dir` on macOS: the app is what gets replaced, so a link to it
anywhere keeps working (until the app moves to `/Applications`, above), and
the link the installer checks is `~/.local/bin/latch`. The installer:

1. stops a host running the latch being replaced (a different version, or
   the copy in the other folder), with the new latch;
2. quits a window open from the app being replaced, which would otherwise
   keep running the old app until opened again (if it has not quit 10
   seconds on, the update goes on and says to quit and open Plow again);
   then copies the new app beside the old one, moves the old one aside,
   moves the new one into its place, then removes the old one. If a move
   fails the old app goes back, still working;
3. links `~/.local/bin/latch` into it, if the link is not there already;
4. installs what lives outside the bundle (below);
5. starts a host that `serve -d` had started again, with what it was
   given. A host that ran in a terminal stays stopped, and the update says
   to run `latch serve` there again;
6. removes this user's copy in the other folder, quitting a window open
   from it first, and turns "Start when you log in" on again for the new
   copy if it was on for that one: a run that fails before this leaves that
   copy, so the next one still does both;
7. opens the new app if a window was quit in step 2 or 6.

So on macOS the app is replaced as a unit and the binary is never copied
anywhere else. Every install and update also writes these outside the
bundle, into the state folder:

- gog, `plugins/gog/<version>/`;
- the Messages reader, `plugins/messages/<latch version>/latch-messages`: a
  separate Swift binary (`latch/messages-reader`) that latch runs only if
  its sha256 is the one latch was built with. The release workflow signs
  the reader with Plow's Developer ID and notarizes it with the app;
- the browser engines, `plugins/cft/` and `plugins/camoufox/`.

On each launch the app sees to what it needs, a step at a time: its own
install, if unfinished, then `latch clis NAME` (internal,
`src/update/clis.rs`) for each program its teams run on. Until onboarding is
done it waits for them behind Welcome's Plow mark, with one line for the phase;
a failure shows there with Try Again and, for a team program, Continue.
Otherwise they install in the background and a failure shows in Settings with
Retry. A latch built from a checkout installs none of them.

`latch clis check` says what a team still lacks: those tools, a new enough Claude
Code, or its sign-in. Agent Teams, Start and New Team go by it, on any build.
New Team signs in to Claude first, if need be, with `claude auth login` in its
sheet, then runs `plow setup --yes` behind what to expect. Signed out doesn't
stop Start, which is Claude's sign-in, then the team. Setup and Start run in the
window, in a terminal the app holds, so they go on while another page shows.
Setup's row is there before `kitchen ls` lists its team; it shows Starting, and
its terminal only once that stops, goes quiet for 4 seconds (it may be asking
something) or has run for a minute. Once the team is live, that terminal, where
setup ends by attaching, is the team's, with no second attach. Quitting
meanwhile asks first, then hangs up as closing a Terminal window does.

- `kitchen` or `plow` missing from `~/.local/bin` is installed by its
  release's `install.sh` (plow's with `--no-setup`, editing no shell
  profile), run only once the release's signed `SHA256SUMS` lists it; an
  older one is updated by `kitchen update`, or for plow, which has no
  updater, by its newer release's `install.sh`. A plow from before releases
  were numbered (`0.1.0 (commit …)`) counts as older; a local build of
  either says `local` and is kept.
- `tmux`, if none is on the app's PATH, is the tmux project's own build,
  pinned by sha256 in latch. Homebrew isn't used: on a Mac without it, it
  needs an administrator's password.
- `claude`, if missing or older than kitchen can use, is installed by
  Claude Code's own `install.sh`. Setup never signs in to Claude.

## Dev and CI builds

`just build` makes a bare `.dev/bin/latch`, not an app, and so do `cargo
build` and the tests. `just app` wraps that latch, with the window, in
`.dev/app/Plow Latch Dev.app`, under its own bundle id
(`co.plow.latch.dev`), so it never shares the installed app's grants,
preferences or windows, and installs gog, the Messages reader and
Camoufox into its state folder (`.dev/state`, or `.dev/state-prod` for a build on another
Plow than the local stack); `open` it to see the window. Such a latch keeps its secrets as files, and Full Disk
Access is granted to the binary itself. `install-binary.sh` given a bare
binary on macOS copies it into the bin folder as it does on Linux; the
macOS gate's browser tests install that way. The bundle, with the window
built for Apple silicon and Intel (Xcode 26 or later), is built by `just
test`'s installer suite on macOS (`scripts/test-app-bundle.sh`: ad hoc
signed, to check it is valid; with the window's Swift tests), which
`mac-tests.yml` runs on macOS 26, and by `keychain.yml` (Developer ID
signed, to test the Keychain). Every pull request that changes more than
docs type-checks the workspace on macOS 26 (`mac-check`), so the
macOS-only Rust compiles before it merges. Every such push to main, and
every pull request that touches the Mac app, its packaging scripts or
`latch.yml`, also builds the macOS archives on macOS 26 and runs them on
the oldest macOS images GitHub offers (macOS 15, Apple silicon and Intel;
on any other branch, dispatch `latch` by hand): `scripts/macos-smoke.sh` runs latch's
offline commands, the Messages reader up to a database it may not read,
and opens the app, which must show its needs-macOS-26 alert.
