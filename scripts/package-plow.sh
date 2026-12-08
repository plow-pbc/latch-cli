#!/bin/sh
# Packs a plow binary as a release archive: dist/TAG-TARGET.tar.gz (TAG is
# plow-v<version>-<build>), holding TAG-TARGET/plow and the license.
#   package-plow.sh TAG TARGET BINARY
set -eu
[ "$#" -eq 3 ] || { echo 'usage: package-plow.sh TAG TARGET BINARY' >&2; exit 1; }
tag=$1 target=$2 binary=$3
cd "$(dirname "$0")/.."
name="$tag-$target"
mkdir -p "dist/$name"
cp "$binary" "dist/$name/plow"
chmod 755 "dist/$name/plow"
cp LICENSE "dist/$name/"
tar -czf "dist/$name.tar.gz" -C dist "$name"
