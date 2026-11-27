#!/usr/bin/env bash
# Copies hlab sample characters into testdata/hlab/ (git-ignored).
# hlab samples are NOT open source ("All rights reserved", pending licence): never commit them.
# Source defaults to the rc7.1 release on the Partii Mac; override with HLAB_RELEASE.
# Tests that need them skip when testdata/hlab/ is missing.
set -euo pipefail
SRC="${HLAB_RELEASE:-$HOME/NonCloud/PAZA/Projects/humanoid-lab/release/v1.0.0-rc7.1}"
DST="$(cd "$(dirname "$0")/.." && pwd)/testdata/hlab"
[ -d "$SRC/samples" ] || { echo "hlab release not found at $SRC (set HLAB_RELEASE)"; exit 1; }
mkdir -p "$DST"
for d in "$SRC"/samples/*/; do
  n=$(basename "$d"); mkdir -p "$DST/$n"
  cp "$d"/*.glb "$d"/meta.json "$DST/$n/"
  [ -f "$SRC/samples-hero/$n/hero.glb" ] && cp "$SRC/samples-hero/$n/hero.glb" "$DST/$n/"
done
echo "copied to $DST:"; ls "$DST"
