#!/bin/sh
# Passes when Gatekeeper's assessment of a file (spctl --assess, with the
# options given) names a notarized Developer ID as its source. Prints the
# assessment, whatever spctl answers: the source line decides.
#   macos-notarized.sh SPCTL-OPTIONS... FILE
set -eu
assessment=$(spctl --assess -vvv "$@" 2>&1) || true
printf '%s\n' "$assessment"
printf '%s\n' "$assessment" | grep -Fx 'source=Notarized Developer ID'
