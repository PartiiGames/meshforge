#!/usr/bin/env bash
# SPDX-License-Identifier: MIT OR Apache-2.0
#
# Blender comparison benchmark on the shared Mac. Uses the installed
# /Applications/Blender.app (5.0.1), headless only (-b): no window is opened.
# Submit it through macq, never run it bare on the shared Mac, e.g.:
#
#   macq submit --owner modelii --name blender-bench --kind test \
#     --mem 3G --cpus 4 --cap 20m --clean-gate --out bench-results \
#     -- bench-blender/run_mac.sh --threads 4
#
# Writes bench-results/<node>/<date>/{blender,machine}.json, and modelii.json
# if target/release/modelii-bench exists.
#
# Usage: bench-blender/run_mac.sh [options]

set -euo pipefail
# shellcheck source=bench_lib.sh
source "$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)/bench_lib.sh"

DEFAULT_THREADS=4
parse_bench_args "$@"
for a in "${EXTRA_ARGS[@]+"${EXTRA_ARGS[@]}"}"; do
  case "$a" in
    -h|--help) sed -n '3,15p' "${BASH_SOURCE[0]}" | sed 's/^# \{0,1\}//'; bench_usage; exit 0 ;;
    *) die "unknown option: $a" ;;
  esac
done

BLENDER_BIN="${BLENDER_OVERRIDE:-${BLENDER:-/Applications/Blender.app/Contents/MacOS/Blender}}"
[[ -x "$BLENDER_BIN" ]] || die "Blender not found at $BLENDER_BIN"
ver="$("$BLENDER_BIN" --version 2>/dev/null | head -1)"
[[ "$ver" == "Blender 5.0.1"* ]] || log "WARNING: expected Blender 5.0.1, found '$ver'"

run_suite "$BLENDER_BIN"
