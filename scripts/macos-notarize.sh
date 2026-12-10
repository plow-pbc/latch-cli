#!/bin/sh
# Submits FILE (a zip or a disk image) to Apple's notary service with the
# latch-notary profile the release stored in KEYCHAIN, and waits. Prints the
# notary's log and fails unless it is Accepted.
#   macos-notarize.sh FILE KEYCHAIN
set -eu
[ "$#" -eq 2 ] || { echo 'usage: macos-notarize.sh FILE KEYCHAIN' >&2; exit 1; }
file=$1 keychain=$2
result=$(mktemp)
xcrun notarytool submit "$file" --keychain-profile latch-notary --keychain "$keychain" \
  --wait --timeout 30m --output-format json | tee "$result"
if [ "$(jq -r .status "$result")" != Accepted ]; then
  xcrun notarytool log "$(jq -r .id "$result")" --keychain-profile latch-notary --keychain "$keychain"
  exit 1
fi
