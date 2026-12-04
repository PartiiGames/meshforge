#!/usr/bin/env bash
# Regenerates testdata/synth/mannequin.obj, the CC0 stock mannequin, from the
# meshforge batch testdata/synth/mannequin.json (capsules and spheres joined
# by boolean union: one closed surface, neutral and all-ages, no anatomy
# detail). Agents and tests fit outfits onto it.
#
#   scripts/gen-mannequin.sh            # rewrite the OBJ
#   scripts/gen-mannequin.sh --check    # exit 1 if the OBJ is stale
set -euo pipefail
cd "$(dirname "$0")/.."
tmp=$(mktemp -d)
trap 'rm -rf "$tmp"' EXIT
cargo run -q --release -p meshforge-cli -- apply testdata/synth/mannequin.json -o "$tmp/m.obj" >/dev/null
{
  echo "# Stock mannequin (Y up, faces +Z, feet at y = 0, about 1.77 m tall): one closed surface."
  echo "# Built by scripts/gen-mannequin.sh from testdata/synth/mannequin.json with meshforge."
  echo "# Released under CC0 1.0 (public domain) / MIT OR Apache-2.0, at your option."
  grep -v '^# written by meshforge' "$tmp/m.obj"
} > "$tmp/mannequin.obj"
# The check compares topology exactly and positions rounded to 1e-4 m: the
# primitives use the platform's sin/cos, whose last bits differ between
# machines, so the raw bytes may not match.
canon() { awk '/^v /{printf "v %.4f %.4f %.4f\n", $2+0, $3+0, $4+0; next} /^#/{next} {print}' "$1" | sed 's/-0\.0000/0.0000/g'; }
if [ "${1:-}" = "--check" ]; then
  if ! diff -q <(canon "$tmp/mannequin.obj") <(canon testdata/synth/mannequin.obj) >/dev/null; then
    echo "testdata/synth/mannequin.obj is stale (topology, or a position off by more than 1e-4): run scripts/gen-mannequin.sh"
    diff <(canon "$tmp/mannequin.obj") <(canon testdata/synth/mannequin.obj) | head -5
    exit 1
  fi
  echo "mannequin.obj is up to date (topology exact, positions to 1e-4)"
else
  cp "$tmp/mannequin.obj" testdata/synth/mannequin.obj
  echo "wrote testdata/synth/mannequin.obj ($(grep -c '^f ' testdata/synth/mannequin.obj) faces)"
fi
