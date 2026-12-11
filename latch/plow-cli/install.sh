#!/bin/sh
# Installs plow from one of its releases on releases.plow.co into
# ~/.local/bin or the folder --bin-dir names: the release a tag names, or
# with no tag (or `latest`) the newest published one, which plow/latest.json
# names. On a Mac it then starts `plow setup` at this terminal, unless
# --no-setup says not to or there is no terminal (as in CI), when it prints
# that command instead.
#
#   sh install.sh [TAG|latest] [--bin-dir DIR] [--no-setup]
set -eu
usage='usage: install.sh [TAG|latest] [--bin-dir DIR] [--no-setup]'
setup=1
for arg do
  shift
  case "$arg" in --no-setup) setup= ;; *) set -- "$@" "$arg" ;; esac
done
tag=latest
case "${1:-}" in
  -h | --help) echo "$usage"; exit 0 ;;
  "" | --bin-dir) ;;
  -*) echo "$usage" >&2; exit 1 ;;
  *) tag=$1; shift ;;
esac
bin="$HOME/.local/bin"
case "$#/${1:-}" in
  0/) ;;
  2/--bin-dir) bin=$2 ;;
  *) echo "$usage" >&2; exit 1 ;;
esac
releases=https://releases.plow.co/latch-cli
# The minisign public key (id DA695E5C4D2D36B9) Plow's releases are signed
# with. It signs latch's too: a signature counts only if its trusted comment
# is exactly `plow <tag>`.
release_key=RWS5Ni1NXF5p2g7U9HvReN/6scLD8gpzhEZVW//t8Dkn4SyhqAdExFTu
command -v curl >/dev/null || { echo 'install curl first' >&2; exit 1; }
case "$(uname -s)/$(uname -m)" in
  Darwin/arm64) target=aarch64-apple-darwin ;;
  Darwin/x86_64) target=x86_64-apple-darwin ;;
  Linux/x86_64) target=x86_64-unknown-linux-musl ;;
  Linux/aarch64|Linux/arm64) target=aarch64-unknown-linux-musl ;;
  *) echo 'unsupported OS/architecture' >&2; exit 1 ;;
esac
[ "$(uname -s)" = Darwin ] || command -v openssl >/dev/null || { echo "install OpenSSL 3 first: it checks the release's signature" >&2; exit 1; }
case "$bin" in /*) ;; *) bin="$(pwd)/$bin" ;; esac
tmp=$(mktemp -d)
trap 'rm -rf "$tmp"' EXIT HUP INT TERM
mkdir "$tmp/release" "$tmp/unpacked"
download() {
  curl -fsSLg --proto '=https' -o "$tmp/release/${1##*/}" "$releases/$1" || { echo "could not download $1" >&2; exit 1; }
}
# latest.json names its release only once its signature, which that release
# carries and which is checked below with SHA256SUMS's, is the release key's
# for that same tag.
if [ "$tag" = latest ]; then
  download plow/latest.json
  tag=$(sed -n 's/.*"tag": *"\([^"]*\)".*/\1/p' "$tmp/release/latest.json")
fi
[ -n "$tag" ] && [ "$(printf '%s\n' "$tag" | LC_ALL=C grep -Ex 'plow-v[0-9]+\.[0-9]+\.[0-9]+-[0-9]+')" = "$tag" ] || { echo 'expected a plow release tag such as plow-v0.1.0-7, or latest' >&2; exit 1; }
archive="$tag-$target.tar.gz"
for file in "$archive" SHA256SUMS SHA256SUMS.minisig; do
  download "releases/$tag/$file"
done
[ ! -e "$tmp/release/latest.json" ] || download "releases/$tag/latest.json.minisig"
cd "$tmp"
plow="unpacked/$tag-$target/plow"
# Nothing in the archive runs until SHA256SUMS (and latest.json, when it
# named the release) is signed with the release key as `plow <tag>` and
# SHA256SUMS lists the archive. A Mac has no tool for minisign's
# signatures, so there the release's own plow checks it, once codesign and
# Gatekeeper vouch that Plow signed and notarized it: a Mac unpacks the
# archive first, to reach it. On Linux, openssl checks minisign's Ed25519
# signature of SHA256SUMS's BLAKE2b-512 hash, then its signature of that
# signature and the trusted comment, and the archive is unpacked only once
# both check out.
if [ "$(uname -s)" = Darwin ]; then
  tar -xzf "release/$archive" -C unpacked
  { codesign --verify --strict \
      -R='anchor apple generic and identifier "co.plow.plow" and certificate leaf[subject.OU] = "3559PD337Z"' "$plow" &&
    spctl --assess --type open --context context:primary-signature "$plow"; } ||
    { echo "the plow in $archive is not one Plow signed; nothing installed" >&2; exit 1; }
fi
signed() {
  if [ "$(uname -s)" = Darwin ]; then
    "$plow" verify-signature --key "$release_key" --tag "$tag" "release/$1" >/dev/null
  else
    printf '%s\n' "$release_key" | openssl base64 -d -A > release.key &&
      sed -n 2p "release/$1.minisig" | openssl base64 -d -A > signature &&
      # The key and signature bytes follow minisign's 2-byte algorithm and
      # 8-byte key id; the DER header makes the key one openssl reads.
      { printf '\060\052\060\005\006\003\053\145\160\003\041\000'; dd if=release.key bs=1 skip=10 2>/dev/null; } > release.der &&
      dd if=signature of=signature.ed25519 bs=1 skip=10 2>/dev/null &&
      openssl dgst -blake2b512 -binary "release/$1" > hash &&
      openssl pkeyutl -verify -pubin -keyform DER -inkey release.der -rawin -in hash -sigfile signature.ed25519 >/dev/null &&
      [ "$(sed -n 3p "release/$1.minisig")" = "trusted comment: plow $tag" ] &&
      { cat signature.ed25519; printf 'plow %s' "$tag"; } > comment &&
      sed -n 4p "release/$1.minisig" | openssl base64 -d -A > comment.sig &&
      openssl pkeyutl -verify -pubin -keyform DER -inkey release.der -rawin -in comment -sigfile comment.sig >/dev/null
  fi || { echo "$1 is not signed with the release key for plow $tag; nothing installed" >&2; exit 1; }
}
signed SHA256SUMS
[ ! -e release/latest.json ] || signed latest.json
cd release
awk -v name="$archive" '$2 == name {print; found=1} END {if (!found) exit 1}' SHA256SUMS > ../selected.sha256 ||
  { echo "SHA256SUMS does not list $archive; nothing installed" >&2; exit 1; }
if command -v sha256sum >/dev/null 2>&1; then
  sha256sum -c ../selected.sha256
else
  shasum -a 256 -c ../selected.sha256
fi
cd "$tmp"
[ "$(uname -s)" = Darwin ] || tar -xzf "release/$archive" -C unpacked
# Into place by a rename in the same folder, so a running plow is never
# half-written, from a file of this run's own, so two runs never share one.
mkdir -p "$bin"
new=$(mktemp "$bin/.plow.XXXXXX")
trap 'rm -rf "$tmp" "$new"' EXIT HUP INT TERM
cp "$plow" "$new"
chmod 755 "$new"
mv -f "$new" "$bin/plow"
"$bin/plow" --version
# plow as one shell word, to paste: the bin folder may hold spaces or quotes.
word="'$(printf '%s' "$bin/plow" | sed "s/'/'\\\\''/g")'"
# Claude Code starts plow's server by the name plow, on the session's PATH,
# so its folder goes on it in the shell's profiles, as latch's installer
# does, even when this terminal's PATH has it: that may be an export of this
# terminal's only. A profile that already puts it there (latch's own line,
# or this one) is left alone. A folder with a colon can't be a PATH entry.
colon=
case "$bin" in *:*) colon=1; printf '%s\n' "PATH can't name $bin, which holds a colon: run plow as $word" ;; esac
case "$colon" in
  1) ;;
  *)
    dir=$bin prefix=
    case "$bin" in "$HOME"/*) dir=${bin#"$HOME"/} prefix='$HOME/' ;; esac
    export="export PATH=\"$prefix$(printf '%s' "$dir" | sed 's/[\\"$`]/\\&/g'):\$PATH\""
    line="$export  # added by plow's installer"
    case "$(basename "${SHELL:-}")" in
      # A Mac's terminals are login shells; Linux's read ~/.zshrc.
      zsh) set -- "${ZDOTDIR:-$HOME}/.zprofile"
        [ "$(uname -s)" = Darwin ] || set -- "$@" "${ZDOTDIR:-$HOME}/.zshrc" ;;
      # A login shell reads the first of the last three; one that isn't a
      # login, ~/.bashrc.
      bash)
        login="$HOME/.profile"
        [ ! -f "$HOME/.bash_login" ] || login="$HOME/.bash_login"
        [ ! -f "$HOME/.bash_profile" ] || login="$HOME/.bash_profile"
        set -- "$HOME/.bashrc" "$login" ;;
      *) set -- ;;
    esac
    hint="open a new terminal, or run: $export"
    [ $# != 0 ] || hint="add $bin to your shell's PATH to run plow by name: $export"
    for profile do
      [ -f "$profile" ] && grep -qxF -e "$export" -e "$line" -e "$export  # added by latch's installer" "$profile" && continue
      {
        # A profile that doesn't end in a newline gets one first.
        if [ -s "$profile" ] && [ -n "$(tail -c 1 "$profile")" ]; then echo; fi
        printf '%s\n' "$line"
      } >> "$profile" && echo "added $bin to your PATH in $profile" || {
        echo "could not write $profile" >&2
        hint="add $bin to your shell's PATH to run plow by name: $export"
      }
    done
    case ":$PATH:" in *":$bin:"*) ;; *) printf 'to run plow in this terminal, %s\n' "$hint" ;; esac
    ;;
esac
# On a Mac, setup next: by the path just installed, which PATH may not
# have yet (nor, without it, the agent setup starts, whose Claude Code runs
# plow by name), reading the terminal, since `curl | sh` gives this script's
# input to curl. With no terminal to read, or a bin folder PATH can't name,
# the command to run.
[ "$(uname -s)" = Darwin ] || exit 0
# A subshell tries it: a failed redirection would end this one.
if [ -n "$setup" ] && [ -z "$colon" ] && [ -z "${CI:-}" ] && (: < /dev/tty) 2>/dev/null; then
  echo
  PATH="$bin:$PATH" "$bin/plow" setup < /dev/tty
else
  printf '\n  Next, set up your agent at a terminal:\n\n    %s setup\n\n' "$word"
fi
