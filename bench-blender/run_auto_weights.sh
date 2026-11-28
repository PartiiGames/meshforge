#!/usr/bin/env bash
# SPDX-License-Identifier: MIT OR Apache-2.0
#
# Blender automatic weights (column C) on the hlab baseline bodies, headless,
# on this Mac only (the bodies are All rights reserved: never on the farm).
# Submit through macq, e.g.:
#
#   macq submit --owner meshforge --name blender-autoweights --kind test \
#     --mem 4G --cpus 4 --cap 40m --out bench-results/local/w6/blender \
#     -- bench-blender/run_auto_weights.sh
#
# Writes bench-results/local/w6/blender/<hero>_<tier>.json (git-ignored).
set -euo pipefail
cd "$(dirname "${BASH_SOURCE[0]}")/.."
BLENDER_BIN="${BLENDER:-/Applications/Blender.app/Contents/MacOS/Blender}"
BASE="${MESHFORGE_BASELINE:-$HOME/NonCloud/PAZA/Projects/humanoid-lab/out/modelii-baseline}"
OUT="${MACQ_OUT:-bench-results/local/w6/blender}"
mkdir -p "$OUT"
"$BLENDER_BIN" --version | head -1
for hero in hero-man hero-woman; do
  for tier in full game phone; do
    if [[ $tier == full ]]; then src="$BASE/$hero/body_full.glb"; else src="$BASE/$hero/$tier/body.glb"; fi
    [[ -f "$src" ]] || { echo "skip $src"; continue; }
    echo "== $hero $tier"
    "$BLENDER_BIN" -b --factory-startup -t 4 --python bench-blender/auto_weights_dump.py -- "$src" "$OUT/${hero}_${tier}.json" 2>&1 | grep -vE "^(Blender quit|Read prefs|$)" || echo "FAILED $hero $tier"
  done
done
