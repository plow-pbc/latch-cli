#!/bin/sh
# Installs a latch binary you already have into ~/.local/bin, or --bin-dir.
#
#   sh install-binary.sh [--bin-dir DIR] [--state-dir DIR] [--browser chrome|camoufox]... [--no-browser] [--client-only] [--no-login] [--non-interactive] [--no-modify-path] [path/to/latch]
#
# A first install (no login in the state directory yet) at a terminal ends
# by running `latch setup` (log in, connect Google, and so on), or, when it
# installs Plow.app on macOS 26 or later, by opening the app, whose
# window does the same; --non-interactive, or no terminal, leaves that for
# later. An upgrade never runs either: setup could start a host the upgrade
# did not mean to. On macOS it refuses anything before macOS 13.
#
# When the binary directory isn't on PATH, it adds one line that puts it
# there to the login profile of the user's shell: ~/.zprofile for zsh, and
# ~/.bashrc and the login profile for bash on Linux. For any other shell it
# says what to add. --no-modify-path, --client-only (an image sets its own
# PATH) and --non-interactive (`latch update` to another build, dev
# builds) leave profiles alone.
#
# With no binary path, installs the latch next to this script. Options can
# appear before or after the path. --help prints usage without installing.
#
# A host on the state directory runs the latch being replaced: when the
# version changes, the new latch stops it (`latch stop`) first. One
# `serve -d` started is started again with the new latch, with what it was
# last given (`serve -d --again`), once everything is in place. One that
# runs in a terminal (an attached `latch serve`, or `serve --foreground`)
# cannot be started again in that terminal: the install says to run `latch
# serve` there again. A host the new latch cannot reach (one from an older
# protocol) is left for its owner to stop; the install says how, and goes
# on.
#
# On macOS a release's latch is inside Plow.app (the `latch` beside
# this script leads into it). Then the whole app goes to /Applications, for
# every account on the Mac, when this user can write there and no other
# user's copy is there; otherwise to ~/Applications, this user's own. It
# replaces an older one at the same path, so it keeps its identity and its
# Full Disk Access, and ~/.local/bin/latch becomes a link to the latch
# inside it. Another app by the same name (another bundle id) is never
# quit, moved or removed: the app goes in the other folder, and with no
# other folder the install stops before anything changes. The one exception:
# the retired Plow desktop app (co.plow.app) in /Applications is renamed to
# "Plow (old).app", unless it is running or can't be renamed. This user's copy
# in the other folder, from an earlier install, is removed once the rest of
# the install is done, so only one app has latch's bundle id; "Start when you
# log in", if it was on for that copy, is turned on again for the new one, and
# a window open from it is quit first and the new one opened in its place. A
# copy under the app's name through build 217, Plow Latch.app, goes the same
# way. $LATCH_APPLICATIONS names a folder to use in place of
# /Applications (tests and dev installs, which never touch the real one).
#
# It also installs gog, the Google CLI a host runs for `latch google`: the
# release pinned in src/google/pin.json next to this script (the pin latch
# itself checks gog against), into the state directory's plugins folder,
# <state-dir>/plugins/gog/<version>/gog. The state directory is ~/.latch,
# latch's default, unless --state-dir names another (a dev install's). Each
# version gets its own folder, so a new pin never overwrites the old gog.
# That download needs curl and tar.
#
# On macOS it installs the Messages reader that came with this latch, if it
# did, into <state-dir>/plugins/messages/<latch version>/latch-messages; latch
# runs only the reader it was built with.
#
# Once the new versions are in, it removes the ones this latch does not
# run (an older latch's gog, reader and browser engines), unless a host it
# could not stop still runs.
#
# It also installs a browser engine for `latch browser`, with
# browser-engines.sh next to this script: Camoufox by default (on macOS and
# Linux arm64/x86_64), or the engines `--browser` names (camoufox, chrome;
# repeat it for both). `--no-browser` installs none;
# `latch browser setup [--engine ENGINE]` installs one later.
#
# On Linux it also installs bubblewrap, which `latch serve` uses to sandbox
# its workers, and on Ubuntu 24.04 and later the AppArmor profile that lets
# bubblewrap create user namespaces there (browser-engines.sh adds Xvfb and
# unzip and the browser's runtime libraries). Those need root, so it asks for sudo
# once, and only when something is missing. On macOS none of that is
# needed. It downloads no latch binary. Running it again changes
# nothing that is already in place.
#
# --client-only installs latch alone, for a machine that only asks other
# hosts, such as an agent's image: no gog, Messages reader, bubblewrap or
# browser engine, and no setup or app window at the end, only the word to
# run `latch login`. It leaves plugins/client-only in the state folder, so
# `latch update` installs latch alone again. At a terminal, with this
# machine holding an agent's Plow credential ($PLOW_AGENT_TOKEN, the file
# $PLOW_TOKEN_FILE names or /config/secrets/plow-api-token, or
# $PLOW_API_BASE's proxy) and a state folder not logged in yet, it runs
# `latch login` itself; --no-login, --non-interactive or no terminal (an
# image's boot) leaves the login to whoever runs it.
set -eu

say() { printf 'install-binary.sh: %s\n' "$*"; }
die() { say "$*" >&2; exit 1; }
# One word for the shell, whatever it holds.
quote() { printf "'%s'" "$(printf '%s' "$1" | sed "s/'/'\\\\''/g")"; }

# Quits each window open from the app at $1, by the pid macOS gives for it,
# and waits for them to go; fails if one is still open after 10 seconds.
quit_windows() {
  command -v lsappinfo >/dev/null 2>&1 || return 0
  pids=""
  for asn in $(lsappinfo find bundlepath="$1"); do
    pid=$(lsappinfo info -only pid "$asn" | sed -n 's/.*pid = \([0-9][0-9]*\).*/\1/p')
    [ -n "$pid" ] && kill -TERM "$pid" 2>/dev/null && pids="$pids $pid"
  done
  [ -n "$pids" ] || return 0
  for _ in 1 2 3 4 5 6 7 8 9 10; do
    open_still=""
    for pid in $pids; do kill -0 "$pid" 2>/dev/null && open_still=1; done
    if [ -z "$open_still" ]; then
      reopen=1
      say "quit ${name%.app}'s window that ran from $1"
      return 0
    fi
    sleep 1
  done
  return 1
}

# The bundle id of the app at $1, or nothing if it has none.
bundle_id() { plutil -extract CFBundleIdentifier raw -o - "$1/Contents/Info.plist" 2>/dev/null || true; }

# Whether anything but latch's app is at $1, a link to nothing included.
unrelated_at() { { [ -e "$1" ] || [ -L "$1" ]; } && ! ours_at "$1"; }

# Whether the app at $1 is this user's copy of latch's app: a folder this
# user owns, signed with the bundle id $ours by the team that signed the app
# being installed ($team: Plow's, for a release).
ours_at() {
  [ -d "$1" ] && [ ! -L "$1" ] && [ -O "$1" ] &&
    codesign --verify "-R=identifier \"$ours\"${team:+ and anchor apple generic and certificate leaf[subject.OU] = \"$team\"}" "$1" 2>/dev/null
}

usage="usage: sh install-binary.sh [--bin-dir DIR] [--state-dir DIR] [--browser chrome|camoufox]... [--no-browser] [--client-only] [--no-login] [--non-interactive] [--no-modify-path] [path/to/latch]"
# HOME=/ (a container's root) gives /.local/bin, not //.local/bin.
bin_dir="${HOME%/}/.local/bin"
state_dir=${LATCH_STATE_DIR:-}
browsers=""
no_browser=""
client_only=""
no_login=""
non_interactive=""
modify_path=1
src="$(dirname "$0")/latch"
given_src=""
while [ $# -gt 0 ]; do
  case "$1" in
    -h|--help)
      printf '%s\n' "$usage" '' \
        'Without a binary path, installs the latch next to this script.' \
        'Options may appear before or after the binary path.' \
        'Binary directory defaults to ~/.local/bin; state and plugins default to $LATCH_STATE_DIR, else ~/.latch with --client-only, else the default of the latch being installed.' \
        'The browser engine defaults to Camoufox; --browser chrome|camoufox' \
        'names the engines instead (repeat it for both), --no-browser installs none.' \
        '--client-only installs latch alone, for a machine that only asks hosts;' \
        'at a terminal, it logs in with an agent credential it finds, unless --no-login.' \
        '--no-modify-path leaves your shell profile alone when the binary directory is not on PATH.'
      exit 0
      ;;
    --bin-dir)
      [ $# -ge 2 ] && [ -n "$2" ] || die "$usage"
      bin_dir=$2
      shift 2
      ;;
    --state-dir)
      [ $# -ge 2 ] && [ -n "$2" ] || die "$usage"
      state_dir=$2
      shift 2
      ;;
    --browser)
      case "${2:-}" in
        chrome | camoufox) browsers="$browsers $2" ;;
        *) die "$usage" ;;
      esac
      shift 2
      ;;
    --no-browser)
      no_browser=1
      shift
      ;;
    --client-only)
      client_only=1
      shift
      ;;
    --no-login)
      no_login=1
      shift
      ;;
    --non-interactive)
      non_interactive=1
      shift
      ;;
    --no-modify-path)
      modify_path=""
      shift
      ;;
    -*) die "$usage" ;;
    *)
      [ -z "$given_src" ] || die "$usage"
      src=$1
      given_src=1
      shift
      ;;
  esac
done
if [ -n "$client_only" ]; then
  [ -z "$browsers" ] || die "--client-only installs no browser, so --browser can't be given"
elif [ -n "$no_browser" ]; then
  [ -z "$browsers" ] || die "--no-browser and --browser can't both be given"
elif [ -z "$browsers" ]; then
  browsers=camoufox
fi
[ -f "$src" ] && [ -x "$src" ] || die "$src is not an executable file"
# Run as the file it is, never looked up on PATH.
case "$src" in */*) ;; *) src=./$src ;; esac

dest="$bin_dir/latch"
# On macOS, the app bundle the binary (or the link to it) sits in, if any.
app=""
if [ "$(uname -s)" = Darwin ]; then
  macos_version=$(sw_vers -productVersion)
  macos=${macos_version%%.*}
  [ "$macos" -ge 13 ] || die "latch needs macOS 13 or later, and this Mac runs macOS $macos_version; nothing was installed"
  inner=$src
  if [ -L "$src" ]; then
    case "$(readlink "$src")" in
      /*) inner=$(readlink "$src") ;;
      *) inner="$(dirname "$src")/$(readlink "$src")" ;;
    esac
  fi
  case "$inner" in
    *.app/Contents/MacOS/*) app=${inner%/Contents/MacOS/*} ;;
  esac
fi
# latch picks the state folder, once macOS is known to run it. A client-only
# install keeps ~/.latch, where Plow's plugin looks for its mark.
state_given=${state_dir:+1}
if [ -z "$state_given" ]; then
  state_dir="${HOME%/}/.latch"
  [ -n "$client_only" ] || state_dir=$(unset LATCH_STATE_DIR; "$src" state-dir) || die "$src could not name its state folder; nothing was installed"
fi
# A folder this user can't write, such as /.local/bin for a user whose HOME
# is /, is refused before anything changes.
if ! { mkdir -p "$bin_dir" && [ -w "$bin_dir" ]; } 2>/dev/null; then
  where="choose a folder you can write to with --bin-dir DIR"
  [ -n "$state_given" ] || where="$where, and set \`LATCH_STATE_DIR\` to a writable state folder"
  die "can't write to $bin_dir; $where; nothing was installed"
fi
# The latch being replaced: on macOS the app's own, in either folder,
# wherever a link to it is (or none is), since the app is what gets
# replaced; elsewhere $dest.
old=$dest
other=""
legacy_shared=""
legacy_own=""
if [ -n "$app" ]; then
  name=$(basename "$app")
  shared=${LATCH_APPLICATIONS:-/Applications}
  own="${HOME%/}/Applications"
  ours=$(bundle_id "$app")
  team=$(codesign -dv "$app" 2>&1 | sed -n 's/^TeamIdentifier=//p')
  [ "$team" != "not set" ] || team=""
  # The retired Plow desktop app has the same file name. It is renamed,
  # never removed, so latch's app can take it; not while it runs.
  retired="$shared/$name"
  if [ ! -L "$retired" ] && [ "$(bundle_id "$retired")" = co.plow.app ]; then
    if command -v lsappinfo >/dev/null 2>&1 && [ -n "$(lsappinfo find bundlepath="$retired")" ]; then
      say "$retired, the retired Plow desktop app, is running, so it was not renamed"
    else
      aside="$shared/${name%.app} (old).app"
      n=1
      while [ -e "$aside" ] || [ -L "$aside" ]; do
        n=$((n + 1))
        aside="$shared/${name%.app} (old $n).app"
      done
      if mv "$retired" "$aside" 2>/dev/null; then
        say "renamed the retired Plow desktop app from $retired to $aside"
      else
        say "could not rename $retired, the retired Plow desktop app, so it was left in place"
      fi
    fi
  fi
  if [ -e "$shared/$name" ] && [ ! -O "$shared/$name" ]; then
    say "$shared/$name is another user's; installing to $own, for this user only"
    apps=$own
  elif unrelated_at "$shared/$name"; then
    say "$shared/$name is a different app; leaving it in place and installing to $own, for this user only"
    apps=$own
  elif [ -d "$shared" ] && [ -w "$shared" ]; then
    apps=$shared
  else
    apps=$own
  fi
  installed="$apps/$name"
  if unrelated_at "$installed"; then
    die "$installed is a different app, so nothing was installed; move it out of $apps, then install again"
  fi
  # This user's copy in the other folder, never another user's or another
  # app's (and none when both folders are one, as for a user whose HOME is /
  # or whose ~/Applications is a link to /Applications).
  if [ "$apps" = "$shared" ]; then other="$own/$name"; else other="$shared/$name"; fi
  if [ "$other" = "$installed" ] || [ "$own" -ef "$shared" ] || unrelated_at "$other"; then
    other=""
  fi
  # What a run cut short left beside a copy, which this run restores or
  # removes, must be latch's app too.
  ambiguous=""
  for staged in "$installed.new" "$installed.old" "${other:-$installed}.new" "${other:-$installed}.old"; do
    if [ -d "$staged" ]; then ambiguous=1; fi
    if unrelated_at "$staged"; then
      die "$staged is not latch's app, so nothing was installed; move it out of $(dirname "$staged"), then install again"
    fi
  done
  # The app was Plow Latch.app through build 217. This user's copies under
  # that name go as the copy in the other folder does, which lets such an
  # install update itself. Delete this once no build 217 or older is left.
  ours_at "$shared/Plow Latch.app" && legacy_shared="$shared/Plow Latch.app"
  [ "$own" -ef "$shared" ] || ! ours_at "$own/Plow Latch.app" || legacy_own="$own/Plow Latch.app"
  old="$installed/Contents/MacOS/$(basename "$inner")"
  for copy in "$other" "$legacy_shared" "$legacy_own"; do
    if [ -x "$old" ] && [ -d "$copy" ]; then ambiguous=1; fi
    if [ ! -x "$old" ] && [ -n "$copy" ]; then
      old="$copy/Contents/MacOS/$(basename "$inner")"
    fi
  done
fi
# Whether the install replaces the latch there. On macOS the whole app
# counts: a new window with the same latch is a new app. cksum, unlike cmp,
# is on every system.
replace=1
# Whether this user has a copy in the other folder to remove: its host is
# stopped first, as for a replaced one.
moving=""
if [ -n "$app" ]; then
  if [ -n "$other" ] && [ -d "$other" ] || [ -n "$legacy_shared$legacy_own" ]; then
    moving=1
  fi
  if [ -d "$installed" ] && diff -rq "$app" "$installed" >/dev/null 2>&1; then
    replace=""
  fi
elif [ -f "$dest" ] && [ ! -L "$dest" ] && [ "$(cksum < "$src")" = "$(cksum < "$dest")" ]; then
  replace=""
fi
# A --client-only install replaces or removes an app only as `latch update`
# would: the new latch knows every app a host on this Mac may run from, on
# any state folder, which the latch that started this install may not.
if [ -n "$app" ] && [ -n "$client_only" ] && { [ -d "$installed" ] && [ -n "$replace" ] || [ -n "$moving" ]; }; then
  "$src" --state-dir "$state_dir" may-update > /dev/null || die "nothing was installed (see above)"
fi

# 0. A host running the latch being replaced is stopped first; only a stop
# it confirms counts, and a failed one changes nothing. If anything fails
# before one `serve -d` started runs again, show the command for one
# explicit start.
restart_host=""
reopen=""
terminal_host=""
left_running=""
tmp=""
on_exit() {
  ended=$?
  rm -rf ${tmp:+"$tmp"}
  if [ "$ended" -ne 0 ] && [ -n "$restart_host" ]; then
    say "the host on $state_dir is stopped; start once with: $restart_host (plus any --deny-exec or --headless-browsers flags you need)" >&2
  fi
  if [ "$ended" -ne 0 ] && [ -n "$reopen" ]; then
    say "${name%.app}'s window was quit for the install; open ${name%.app} again" >&2
  fi
}
trap on_exit EXIT
# The new latch asks and stops: the latch there may be too old to know
# `stop`, or to reach a host of a latch older still.
host=""
if [ -x "$old" ] && { [ -n "$replace" ] || [ -n "$moving" ]; }; then
  # Its errors stay quiet; what it moved aside from the state folder is said.
  said=$(mktemp)
  host=$("$src" --state-dir "$state_dir" status --local 2>"$said") || host=""
  sed -n '/^latch: /p' "$said" >&2
  rm -f "$said"
  case "$host" in
    # A host this latch cannot reach: its owner is told how to stop it,
    # and the install goes on.
    *'"other_version"'*)
      say "$(printf '%s\n' "$host" | sed -n 's/.*"blocked":{"code":"other_version","message":"\([^"]*\)"}.*/\1/p')"
      host=""
      left_running=1
      ;;
  esac
fi
case "$host" in
  *'"running":true'*)
    stopped=$("$src" --state-dir "$state_dir" stop) || die "could not stop the host on $state_dir (see above); nothing was changed"
    case "$stopped" in
      *'"stopped":true'*)
        case "$host" in
          *'"attached":true'*) terminal_host=1 ;;
          *'"managed":true'*) restart_host="$(quote "$dest") --state-dir $(quote "$state_dir") serve -d" ;;
          *) terminal_host=1 ;;
        esac
        if [ -n "$terminal_host" ]; then
          say "stopped the host on $state_dir, which ran in a terminal; run \`latch serve\` again to start it with the new latch"
        else
          say "stopped the host on $state_dir; it starts again with the new latch once the install is done"
        fi
        sessions=$(printf '%s\n' "$stopped" | sed -n 's/.*"browser_sessions_ended":\([0-9]*\).*/\1/p')
        case "$sessions" in
          ''|0) ;;
          1) say "1 browser session was open on the host and ended with it; its caller must open a new one" ;;
          *) say "$sessions browser sessions were open on the host and ended with it; their callers must open new ones" ;;
        esac
        ;;
    esac
    ;;
esac

# Only migrate from a verified pre-switch app. A missing setting on
# later builds cannot distinguish a restored backup from a first upgrade.
if [ -n "$app" ] && [ -z "$client_only$left_running$ambiguous" ] &&
   [ -x "$old" ] && [ -f "$state_dir/host.json" ]; then
  previous=$(plutil -extract CFBundleVersion raw -o - "${old%/MacOS/*}/Info.plist" 2>/dev/null || true)
  if [ "$previous" -gt 0 ] 2>/dev/null && [ "$previous" -lt 226 ]; then
    "$src" --state-dir "$state_dir" migrate-safari || say "could not confirm whether agents’ Safari access carried over. Continuing installation."
  fi
fi

# 1. The binary. Copy next to the target, then rename, so a running latch is
# never overwritten in place.
if [ -n "$app" ]; then
  if [ -z "$replace" ]; then
    say "$(basename "$app") already installed at $installed"
  else
    # A window open from the app being replaced keeps running the old one
    # until it is opened again: it is quit here, after the host is stopped,
    # and opened again from the new app (step 9).
    if ! quit_windows "$installed"; then
      say "${name%.app}'s window did not quit; quit it and open ${name%.app} again to see the new version"
    fi
    # Copied beside the old one first. The old one then moves aside, not
    # away, until the new one has its path: if that fails, the old one goes
    # back, still working, and the link into it with it. A run cut short
    # between the two leaves the old one aside, which the next run restores.
    mkdir -p "$apps"
    if [ ! -d "$installed" ] && [ -d "$installed.old" ]; then
      mv "$installed.old" "$installed"
    fi
    rm -rf "$installed.new" "$installed.old"
    cp -R "$app" "$installed.new"
    if [ -d "$installed" ] && ! mv "$installed" "$installed.old"; then
      rm -rf "$installed.new"
      die "could not move $installed aside to update it; it is unchanged"
    fi
    if ! mv "$installed.new" "$installed"; then
      if [ -d "$installed.old" ]; then
        mv "$installed.old" "$installed"
      fi
      rm -rf "$installed.new"
      die "could not put the new $(basename "$app") in place; the old one is still at $installed"
    fi
    rm -rf "$installed.old"
    say "installed $(basename "$app") to $installed"
  fi
  link="$installed/Contents/MacOS/$(basename "$inner")"
  if [ -L "$dest" ] && [ "$(readlink "$dest")" = "$link" ]; then
    say "latch already linked at $dest"
  else
    mkdir -p "$bin_dir"
    ln -sf "$link" "$dest.tmp"
    mv -f "$dest.tmp" "$dest"
    say "linked $dest to $link"
  fi
elif [ -z "$replace" ]; then
  say "latch already installed at $dest"
else
  mkdir -p "$bin_dir"
  cp "$src" "$dest.tmp"
  chmod 755 "$dest.tmp"
  mv "$dest.tmp" "$dest"
  say "installed latch to $dest"
fi
# The binary directory on PATH, by one line in the shell's login profile.
# The line names it under $HOME when it is there, so it reads the same in
# every profile and holds if the home moves.
bin_abs=$(cd "$bin_dir" && pwd)
home=${HOME%/}
case "$bin_abs" in
  "$home"/*) bin_word="\$HOME/$(printf '%s' "${bin_abs#"$home"/}" | sed 's/[\\"$`]/\\&/g')" ;;
  *) bin_word=$(printf '%s' "$bin_abs" | sed 's/[\\"$`]/\\&/g') ;;
esac
path_line="export PATH=\"$bin_word:\$PATH\"  # added by latch's installer"
now="to run latch in this terminal now: export PATH=\"$bin_word:\$PATH\""
# Adds the line to profile $1 once; fails if it can't be written.
add_path_line() {
  if [ -f "$1" ] && grep -qxF "$path_line" "$1"; then
    say "$1 already puts $bin_dir on your PATH"
    return 0
  fi
  {
    # A profile that doesn't end in a newline gets one first.
    if [ -s "$1" ] && [ -n "$(tail -c 1 "$1")" ]; then echo; fi
    printf '%s\n' "$path_line"
  } 2>/dev/null >> "$1" || return 1
  say "added $bin_dir to your PATH in $1"
}
case ":$PATH:" in
  *":$bin_dir:"* | *":$bin_abs:"*) ;;
  *)
    profiles=""
    if [ -n "$modify_path" ] && [ -z "$client_only" ] && [ -z "$non_interactive" ]; then
      case "$(uname -s)/$(basename "${SHELL:-}")" in
        Darwin/zsh | Linux/zsh) profiles="${ZDOTDIR:-$home}/.zprofile" ;;
        # A login shell reads the first of these three; an interactive one
        # that isn't a login, ~/.bashrc.
        Linux/bash)
          login="$home/.profile"
          [ -f "$home/.bash_login" ] && login="$home/.bash_login"
          [ -f "$home/.bash_profile" ] && login="$home/.bash_profile"
          profiles="$home/.bashrc
$login"
          ;;
      esac
    fi
    if [ -z "$profiles" ]; then
      say "add $bin_dir to your PATH to run latch by name: export PATH=\"$bin_word:\$PATH\""
    else
      added=1
      old_ifs=$IFS
      IFS='
'
      for profile in $profiles; do
        add_path_line "$profile" || { say "could not write $profile"; added=""; }
      done
      IFS=$old_ifs
      if [ -n "$added" ]; then
        say "$now"
      else
        say "add $bin_dir to your PATH to run latch by name: export PATH=\"$bin_word:\$PATH\""
      fi
    fi
    ;;
esac
# Whether latch is installed alone, kept where `latch update` looks, so it
# installs the next build the same way. An install without --client-only
# makes this machine a host from then on.
client_record="$state_dir/plugins/client-only"
if [ -n "$client_only" ]; then
  (umask 077 && mkdir -p "$state_dir")
  mkdir -p "$state_dir/plugins"
  : > "$client_record"
else
  rm -f "$client_record"
fi

# 2. Linux hosts: work out what needs root, then run it all under one sudo.
# What the browser needs is browser-engines.sh's to install, then or later.
if [ "$(uname -s)" = Linux ] && [ -z "$client_only" ]; then
  packages=""
  want() { packages="${packages:+$packages }$1"; }
  command -v bwrap >/dev/null 2>&1 || want bubblewrap

  # Ubuntu 24.04 and later let a program create user namespaces only if an
  # AppArmor profile allows it (the kernel setting below reads 1). Ubuntu's
  # bwrap-userns-restrict profile allows it for /usr/bin/bwrap; 24.04 ships it
  # in apparmor-profiles, later releases install it already. Without AppArmor
  # (a container, WSL) the setting is absent and nothing is needed. The profile
  # is copied only after it loads, so a rerun can trust the copy.
  apparmor=""
  profile=/etc/apparmor.d/bwrap-userns-restrict
  restrict=/proc/sys/kernel/apparmor_restrict_unprivileged_userns
  if [ "$(cat "$restrict" 2>/dev/null)" = 1 ] && [ ! -f "$profile" ]; then
    want "apparmor apparmor-profiles"
    extra=/usr/share/apparmor/extra-profiles/bwrap-userns-restrict
    apparmor="apparmor_parser -r $extra && cp $extra $profile"
  fi

  if [ -z "$packages" ]; then
    say "bubblewrap already installed"
  else
    . "$(dirname "$0")/install-packages.sh"
    if [ -n "$apparmor" ]; then
      as_root_install --then "$apparmor" "loading the bwrap-userns-restrict AppArmor profile" $packages
    else
      as_root_install $packages
    fi
  fi
fi

# 3. The browser engines, before the other helpers: an install cut off
# here has not yet put in gog or the Messages reader, so the Mac app
# still finds its install unfinished and runs it again, and the engine
# folder this step makes first has `latch update` name the engine then.
if [ -n "$browsers" ]; then
  sh "$(dirname "$0")/browser-engines.sh" --state-dir "$state_dir" $browsers
fi

# 4. The pinned gog, which only a host runs. The pin is JSON, but its shape
# is fixed: one version string and a list of sha256 hashes, one for each OS
# and architecture.
if [ -z "$client_only" ]; then
  pin="$(dirname "$0")/src/google/pin.json"
  [ -f "$pin" ] || die "$pin not found; run install-binary.sh from the latch workspace"
  gog_version=$(sed -n 's/^ *"version": *"\([0-9][0-9.]*\)".*/\1/p' "$pin")
  gog_hashes=$(tr -cs '0-9a-f' '\n' < "$pin" | grep -x '[0-9a-f]\{64\}' || true)
  [ -n "$gog_version" ] && [ -n "$gog_hashes" ] || die "$pin has no gog version or hashes"
  if command -v sha256sum >/dev/null 2>&1; then
    sha256() { sha256sum < "$1" | cut -d ' ' -f 1; }
  elif command -v shasum >/dev/null 2>&1; then
    sha256() { shasum -a 256 < "$1" | cut -d ' ' -f 1; }
  else
    die "need sha256sum or shasum to check gog"
  fi
  pinned() { printf '%s\n' "$gog_hashes" | grep -qx "$(sha256 "$1")"; }

  gog_dir="$state_dir/plugins/gog/$gog_version"
  gog="$gog_dir/gog"
  if [ -f "$gog" ] && pinned "$gog"; then
    say "gog $gog_version already installed at $gog"
  else
    case "$(uname -s)" in
      Darwin) os=darwin ;;
      Linux) os=linux ;;
      *) die "no gog release for $(uname -s)" ;;
    esac
    case "$(uname -m)" in
      arm64 | aarch64) arch=arm64 ;;
      x86_64 | amd64) arch=amd64 ;;
      *) die "no gog release for $(uname -m)" ;;
    esac
    for tool in curl tar; do
      command -v "$tool" >/dev/null 2>&1 || die "need $tool to download gog; install it, then run this again"
    done
    url="https://github.com/openclaw/gogcli/releases/download/v$gog_version/gogcli_${gog_version}_${os}_${arch}.tar.gz"
    # The state directory is this user's only, as latch keeps it.
    (umask 077 && mkdir -p "$state_dir")
    mkdir -p "$gog_dir"
    tmp=$(mktemp -d "$gog_dir/.download.XXXXXX")
    curl -fsSL --proto '=https' -o "$tmp/gog.tar.gz" "$url" || die "could not download $url"
    # Only the one file, written by this script, so the archive chooses no
    # path, owner or mode.
    tar -xzOf "$tmp/gog.tar.gz" ./gog > "$tmp/gog" || die "$url has no gog in it"
    pinned "$tmp/gog" || die "the gog in $url has sha256 $(sha256 "$tmp/gog"), which $pin does not list; nothing installed"
    chmod 755 "$tmp/gog"
    mv "$tmp/gog" "$gog"
    say "installed gog $gog_version to $gog (sha256 $(sha256 "$gog"))"
  fi
fi

# 5. macOS: the Messages reader packaged beside this latch, if there is one,
# in a folder named for this latch's version (the one that runs it).
reader="$(dirname "$src")/latch-messages"
if [ "$(uname -s)" = Darwin ] && [ -f "$reader" ] && [ -z "$client_only" ]; then
  # `--version` says {"version":"0.1.0 (1327): commit …"}: its first word.
  latch_version=$("$dest" --version | sed -n 's/.*"version": *"\([^" ]*\).*/\1/p')
  [ -n "$latch_version" ] || die "could not read $dest's version"
  reader_dir="$state_dir/plugins/messages/$latch_version"
  mkdir -p "$reader_dir"
  cp "$reader" "$reader_dir/latch-messages.tmp"
  chmod 755 "$reader_dir/latch-messages.tmp"
  mv "$reader_dir/latch-messages.tmp" "$reader_dir/latch-messages"
  say "installed the Messages reader to $reader_dir/latch-messages"
fi

# 6. The helper versions an older latch installed and this one does not
# run. The host was stopped in step 0; one this latch could not stop keeps
# them, and removes them itself once it starts again on this latch. A state
# folder latch refuses stops the install here, before a setup that could
# only fail.
if [ -z "$client_only" ]; then
  if ! said=$("$dest" --state-dir "$state_dir" prune-helpers 2>&1 > /dev/null); then
    printf '%s\n' "$said" >&2
    case "$said" in
      *'"code":"state_format"'*) die "latch can't use $state_dir as it is: clear it as the line above says, then run \`latch setup\`" ;;
    esac
    say "could not remove older helper versions from $state_dir/plugins (see above)"
  elif [ -n "$said" ]; then
    printf '%s\n' "$said" >&2
  fi
fi

# 7. The host stopped in step 0, started again by the new latch.
if [ -n "$restart_host" ]; then
  "$dest" --state-dir "$state_dir" serve -d --again > /dev/null ||
    die "the new latch did not start the host again (see above)"
  restart_host=""
  say "started the host on $state_dir again with the new latch"
fi
if [ -n "$terminal_host" ]; then
  say "the host on $state_dir ran in a terminal and was stopped: run \`latch serve\` there again to start it with the new latch"
fi

# 8. The copy in the other folder goes, with what a run cut short left
# beside it, unless a host this latch could not stop may run from it, or
# something that isn't latch's app got there since the checks above. macOS
# keeps "Start when you log in" for the copy it was turned on in, so the new
# copy turns it on again once that one is gone. That copy is what tells a
# rerun to do so, so it stays until every step that can fail is done. Turning
# it on runs it once, as at login, so this comes after step 7: run first, it
# would start the host step 7 then finds running. A window open from that copy
# runs its latch by path, which would be gone: it is quit first, and the new
# copy's window opened in its place (step 9).
[ -n "$other" ] && { [ -e "$other" ] || [ -e "$other.new" ] || [ -e "$other.old" ]; } || other=""
if [ -n "$other$legacy_shared$legacy_own" ]; then
  login_item=$("$link" login-item 2>/dev/null) || login_item=""
  removed=""
  for copy in "$other" "$legacy_shared" "$legacy_own"; do
    [ -n "$copy" ] || continue
    # What a run cut short left beside it goes only for the copy named Plow.app.
    set -- "$copy"
    [ "$copy" != "$other" ] || set -- "$copy" "$copy.new" "$copy.old"
    unrelated=""
    for entry in "$@"; do
      if unrelated_at "$entry"; then unrelated=$entry; fi
    done
    if [ -n "$left_running" ]; then
      say "left $copy in place, since a host from another latch version may run from it; remove it once that host is stopped"
    elif [ -n "$unrelated" ]; then
      say "skipped removing $copy, since $unrelated is not latch's app; move $unrelated out, then install again"
    elif ! quit_windows "$copy"; then
      say "left $copy in place, since ${name%.app}'s window from it did not quit; quit it, then remove $copy"
    elif rm -rf "$@" 2>/dev/null; then
      say "removed $copy; $installed replaces it (relink any link to latch other than $dest)"
      removed=1
    else
      say "could not remove $copy; remove it, so only one $name is left"
    fi
  done
  case "$removed/$login_item" in
    1/*'"login_item":"enabled"'*)
      case "$("$link" login-item --again 2>/dev/null)" in
        *'"login_item":"enabled"'*) say "Start when you log in now starts latch from $installed" ;;
        *) say "could not turn Start when you log in on again for $installed; turn it on in ${name%.app}'s window" ;;
      esac
      ;;
  esac
fi

# 9. A window quit in step 1 or 8, opened again from the new app. With no
# arguments: the window goes back to the state folder it last ran on, which
# need not be the one this install was given.
if [ -n "$reopen" ]; then
  if open "$installed"; then
    say "opened ${name%.app}'s window again from $installed"
  else
    say "could not open $installed; open ${name%.app} again"
  fi
  reopen=""
fi

# Whether this machine holds an agent's Plow credential, where `latch login`
# looks for one: set and not blank, as latch reads it.
agent_credential() {
  [ -n "$(printf %s "${PLOW_AGENT_TOKEN:-}" | tr -d '[:space:]')" ] ||
    [ -e "${PLOW_TOKEN_FILE:-/config/secrets/plow-api-token}" ] ||
    [ -n "$(printf %s "${PLOW_API_BASE:-}" | tr -d '[:space:]')" ]
}

# Whether latch, asked, says this state folder has no login: never a second
# login over one, and none when it can't say.
not_logged_in() {
  case "$("$dest" --state-dir "$state_dir" status --local 2>/dev/null)" in
    '{"login":null,'*) return 0 ;;
    *) return 1 ;;
  esac
}

# A first install: no login in the state directory yet, once latch has
# moved aside what an older install left there (a config.json among it).
first_install=""
[ -f "$state_dir/config.json" ] || first_install=1

# What this macOS can't run, said before setup.
if [ -n "${macos:-}" ] && [ -z "$client_only" ]; then
  [ "$macos" -ge 15 ] || say "macOS $macos_version: Google accounts (gog) need macOS 15 or later and won't work on this Mac"
  [ "$macos" -ge 26 ] || say "macOS $macos_version: the app's window needs macOS 26 or later; set up in Terminal with \`latch setup\`"
fi

# On a first install at a terminal, `latch setup` takes it from here,
# reading the terminal itself (this script's own stdin may be the download
# it came from), or, on macOS 26 or later, the installed app's window. A
# state directory given here goes to the app as an absolute path, since it
# runs from another folder. Whatever happens in setup, the install is done.
if [ -n "$first_install" ]; then
  if [ -n "$client_only" ]; then
    if [ -z "$no_login" ] && [ -z "$non_interactive" ] && [ -t 1 ] && (: </dev/tty) 2>/dev/null &&
      agent_credential && not_logged_in; then
      say "logging in with this machine's agent credential"
      if "$dest" --state-dir "$state_dir" login </dev/null; then
        say "logged in"
      else
        say "the login did not work (see above); run \`latch login\` to try again"
      fi
    else
      say "next: run \`latch login\` to log in"
    fi
  elif [ -n "$non_interactive" ] || [ ! -t 1 ] || ! (: </dev/tty) 2>/dev/null; then
    say "next: run \`latch setup\` to log in and set up the rest"
  elif [ -n "$app" ] && [ "$macos" -ge 26 ]; then
    say "opening $installed to set up the rest"
    if [ -n "$state_given" ]; then
      set -- "$installed" --args --state-dir "$(cd "$state_dir" && pwd)"
    else
      set -- "$installed"
    fi
    open "$@" || say "could not open $installed; run \`latch setup\` instead"
  else
    say "running latch setup"
    if [ -n "$state_given" ]; then
      set -- --state-dir "$state_dir" setup
    else
      set -- setup
    fi
    "$dest" "$@" </dev/tty || say "setup did not finish; run \`latch setup\` any time"
  fi
fi
say "done"
