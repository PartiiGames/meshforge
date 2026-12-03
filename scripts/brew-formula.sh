#!/usr/bin/env bash
# Writes packaging/homebrew/meshforge.rb from the template and a release's
# SHA256SUMS (scripts/release-binaries.sh writes dist/release/SHA256SUMS).
#
#   scripts/brew-formula.sh 0.2.0 dist/release/SHA256SUMS
#   BASE_URL=file:///tmp/rel scripts/brew-formula.sh 0.2.0 SUMS out.rb   # local test formula
#
# BASE_URL defaults to the GitHub release assets of tag v<ver>. Fails if a
# target the formula needs has no checksum (a target that did not build).
set -euo pipefail
cd "$(dirname "$0")/.."
VER=${1:?usage: $0 <version> <SHA256SUMS> [out.rb]}
SUMS=${2:?usage: $0 <version> <SHA256SUMS> [out.rb]}
OUT=${3:-packaging/homebrew/meshforge.rb}
BASE_URL=${BASE_URL:-https://github.com/PartiiGames/meshforge/releases/download/v$VER}
ALLOW_MISSING=${ALLOW_MISSING:-}
s=$(sed -e "s#@VERSION@#$VER#g" -e "s#@BASE_URL@#$BASE_URL#g" packaging/homebrew/meshforge.rb.in)
for t in aarch64-apple-darwin x86_64-apple-darwin aarch64-unknown-linux-gnu x86_64-unknown-linux-gnu; do
  sha=$(awk -v f="meshforge-$VER-$t.tar.gz" '$2 == f {print $1}' "$SUMS")
  if [ -z "$sha" ]; then
    if [ -n "$ALLOW_MISSING" ]; then sha=MISSING-no-build-for-$t; else echo "no checksum for $t in $SUMS" >&2; exit 1; fi
  fi
  s=${s//@SHA_$t@/$sha}
done
printf '%s\n' "$s" > "$OUT"
echo "wrote $OUT"
