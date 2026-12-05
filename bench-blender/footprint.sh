#!/usr/bin/env bash
# SPDX-License-Identifier: MIT OR Apache-2.0
#
# Footprint vs Blender on this machine: installed/download size and max RSS
# (idle start-up and one small job, same job both sides). See README "Footprint".
#
# Usage: bench-blender/footprint.sh [--out DIR (default $TMPDIR/meshforge-footprint)] [--runs N]
# Env:
#   MESHFORGE_BIN      meshforge CLI binary   (default target/release/meshforge)
#   MESHFORGE_ARCHIVE  release archive (.tar.gz); default: dist/release/meshforge-*-linux*.tar.gz
#                      if one exists, else one is built like scripts/release-binaries.sh
#   MESHFORGE_WASM     space-separated .wasm files (default: the wasm in
#                      dist/partii/meshforge/<ver>/ or web/pkg*/, if built)
#   BLENDER_DIR        extracted Blender (default $BLENDER_CACHE/blender-<ver>-linux-x64,
#                      fetched with run_farm.sh --fetch-only if missing)
#   BLENDER_TARBALL    Blender tarball (default next to BLENDER_DIR)
# Exits non-zero if any input is missing or any run fails.
set -euo pipefail
here="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
root="$(cd "$here/.." && pwd)"
OUT="${TMPDIR:-/tmp}/meshforge-footprint"; RUNS=3
while [ $# -gt 0 ]; do
  case "$1" in
    --out) OUT="$2"; shift 2 ;;
    --runs) RUNS="$2"; shift 2 ;;
    -h|--help) sed -n '3,17p' "$0"; exit 0 ;;
    *) echo "footprint: unknown option $1" >&2; exit 2 ;;
  esac
done
BV="${BLENDER_VERSION:-5.0.1}"
MF="${MESHFORGE_BIN:-$root/target/release/meshforge}"
[ -x "$MF" ] || { echo "footprint: FAILED no meshforge binary at $MF (cargo build --release -p meshforge-cli)" >&2; exit 1; }
VER="$("$MF" --version | awk '{print $NF}')"

ARCH="${MESHFORGE_ARCHIVE:-}"
if [ -z "$ARCH" ]; then
  ARCH="$(ls "$root"/dist/release/meshforge-"$VER"-*linux*.tar.gz 2>/dev/null | head -1 || true)"
fi
if [ -z "$ARCH" ]; then
  # Same contents as scripts/release-binaries.sh (binary + README + licences + NOTICE).
  tmp="$(mktemp -d)"; trap 'rm -rf "$tmp"' EXIT; name="meshforge-$VER-local"
  mkdir "$tmp/$name"; cp "$MF" "$root/README.md" "$root/LICENSE-MIT" "$root/LICENSE-APACHE" "$root/NOTICE" "$tmp/$name/"
  tar -C "$tmp" -czf "$tmp/$name.tar.gz" "$name"; ARCH="$tmp/$name.tar.gz"
fi

WASM=()
if [ -n "${MESHFORGE_WASM:-}" ]; then
  read -r -a WASM <<<"$MESHFORGE_WASM"
else
  for d in "$root/dist/partii/meshforge/$VER" "$root/web/pkg" "$root/web/pkg-weights"; do
    for f in "$d"/*.wasm; do [ -f "$f" ] && WASM+=("$f"); done
    [ "$d" = "$root/dist/partii/meshforge/$VER" ] && [ ${#WASM[@]} -gt 0 ] && break
  done
fi

if [ -z "${BLENDER_DIR:-}" ]; then
  CACHE="${BLENDER_CACHE:-${K2_JOB_CACHE:-${K2_CACHE_DIR:-$root/.cache}}}"
  BLENDER_DIR="$CACHE/blender-$BV-linux-x64"
  [ -x "$BLENDER_DIR/blender" ] || BLENDER_CACHE="$CACHE" "$here/run_farm.sh" --fetch-only
fi
BLENDER_TARBALL="${BLENDER_TARBALL:-$(dirname "$BLENDER_DIR")/blender-$BV-linux-x64.tar.xz}"

args=(--meshforge "$MF" --archive "$ARCH" --blender-dir "$BLENDER_DIR" --blender-tarball "$BLENDER_TARBALL" --runs "$RUNS" --out "$OUT")
for w in "${WASM[@]+"${WASM[@]}"}"; do args+=(--wasm "$w"); done
python3 -I "$here/footprint.py" "${args[@]}"
