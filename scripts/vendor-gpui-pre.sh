#!/bin/sh
# Recreate vendor/gpui-pre: crates.io's gpui-pre with patches/gpui-pre-*-agent.patch applied.
# The patch (from gpui-agent, github.com/wsp-labs/gpui-agent, Apache-2.0) records each frame's
# elements and text for the `ui-agent` feature; with the feature off it records nothing.
# Cargo.toml's [patch.crates-io] points every build at this copy, so run this script again
# (with the new version and checksum) when gpui-kit moves to another gpui-pre.
set -eu
cd "$(dirname "$0")/.."

VERSION=0.3.15
# sha256 of the .crate, as in Cargo.lock.
SUM=933811cd383807da1024c6804f7edc070075d2459c36b2f6981e159f11407086
PATCH="patches/gpui-pre-$VERSION-agent.patch"
DEST=vendor/gpui-pre

tmp=$(mktemp -d)
trap 'rm -rf "$tmp"' EXIT
crate="$tmp/gpui-pre-$VERSION.crate"
curl -fsSL "https://static.crates.io/crates/gpui-pre/gpui-pre-$VERSION.crate" -o "$crate"
if [ "$(shasum -a 256 "$crate" | cut -d' ' -f1)" != "$SUM" ]; then
  echo "refused: gpui-pre-$VERSION.crate does not match $SUM" >&2
  exit 1
fi
tar -xzf "$crate" -C "$tmp"
src="$tmp/gpui-pre-$VERSION"

# Only the library is built from here: drop the examples (one is a 4 MB GIF), the tests and the
# crate's own lockfile and pre-publish manifest, and the manifest's [[example]] / [[test]] tables that name them.
rm -rf "$src/examples" "$src/tests" "$src/Cargo.lock" "$src/Cargo.toml.orig"
awk '
  /^\[\[(example|test)\]\]$/ { skip = 1; next }
  /^\[/ { skip = 0 }
  !skip
' "$src/Cargo.toml" >"$src/Cargo.toml.new"
mv "$src/Cargo.toml.new" "$src/Cargo.toml"

# Outside any repository, so git apply resolves the paths from the crate's root.
(cd "$src" && GIT_CEILING_DIRECTORIES="$tmp" git apply "$OLDPWD/$PATCH")

rm -rf "$DEST"
mkdir -p vendor
mv "$src" "$DEST"
echo "vendored gpui-pre $VERSION with $PATCH into $DEST"
