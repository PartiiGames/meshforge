#!/usr/bin/env bash
# SPDX-License-Identifier: MIT OR Apache-2.0
#
# Long-session memory check (gate step): one `meshforge apply` session of 61
# mixed ops (five rounds of: a 32k-face subdivided sphere, a boolean with a
# subdivided cube, decimate, UV project, array, mirror, then both objects
# deleted; it ends on one small cube), run with MESHFORGE_REPORT_RSS=1. The
# CLI prints its resident memory just before exit (VmRSS) and its peak
# (VmHWM). A retaining allocator could keep the peak resident for the rest of
# a long session; the gate fails if the end RSS is above the budget.
# Budget: 224 MiB, about 1.2x the highest end RSS measured with the shipped
# setting (167-188 MiB, boat.dev xlarge, 16 vCPU, 8c372f1); with glibc's
# defaults (MESHFORGE_MALLOC_RETAIN=0) the same session ends near 100-115 MiB.
# Part of scripts/release-check.sh (step session-rss).
#
# Usage: scripts/session-rss.sh [--bin PATH (default target/release/meshforge)]
#                               [--max-end-mib N (default 224)] [--runs N (default 3)]
# Prints one SESSION-RSS line per run and exits non-zero on any failed run
# or any run over budget (Linux only: it reads /proc).
set -euo pipefail
root="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
BIN="$root/target/release/meshforge"; MAX=224; RUNS=3
while [ $# -gt 0 ]; do
  case "$1" in
    --bin) BIN="$2"; shift 2 ;;
    --max-end-mib) MAX="$2"; shift 2 ;;
    --runs) RUNS="$2"; shift 2 ;;
    *) echo "session-rss: unknown option $1" >&2; exit 2 ;;
  esac
done
[ -x "$BIN" ] || { echo "session-rss: FAILED no binary at $BIN" >&2; exit 1; }
work="$(mktemp -d)"; trap 'rm -rf "$work"' EXIT
python3 -I - "$work/session.json" <<'PY'
import json, sys
ops = []
for i in range(5):
    s, c = f"s{i}", f"c{i}"
    ops += [
        {"op": "create_primitive", "kind": "uv_sphere", "name": s, "segments": 64, "rings": 32},
        {"op": "subdivide", "object": s, "levels": 2},
        {"op": "create_primitive", "kind": "cube", "name": c, "size": 1.2},
        {"op": "subdivide", "object": c, "levels": 3},
        {"op": "transform", "object": c, "target": "object", "translate": [0.5, 0.2, 0.1]},
        {"op": "boolean", "object": s, "with": c, "mode": "difference"},
        {"op": "decimate", "object": s, "ratio": 0.5},
        {"op": "uv_unwrap", "object": s, "method": "project"},
        {"op": "array", "object": c, "count": 5, "offset": [1.5, 0, 0]},
        {"op": "mirror", "object": c, "axis": "x"},
        {"op": "delete_object", "object": s},
    ]
ops += [{"op": "delete_object", "object": f"c{i}"} for i in range(5)]
ops += [{"op": "create_primitive", "kind": "cube", "name": "end"}]
assert len(ops) == 61, len(ops)
json.dump(ops, open(sys.argv[1], "w"))
PY
fail=0
for r in $(seq 1 "$RUNS"); do
  if ! MESHFORGE_REPORT_RSS=1 "$BIN" apply "$work/session.json" --dry-run >"$work/out.json" 2>"$work/err.txt"; then
    echo "SESSION-RSS run $r FAILED: $(head -c 400 "$work/out.json") $(tail -3 "$work/err.txt")"; fail=1; continue
  fi
  line=$(grep -o 'rss_end_kib=[0-9]* rss_peak_kib=[0-9]*' "$work/err.txt" || true)
  [ -n "$line" ] || { echo "SESSION-RSS run $r FAILED: no rss line (Linux only)"; fail=1; continue; }
  end=$(echo "$line" | sed 's/rss_end_kib=\([0-9]*\).*/\1/'); peak=$(echo "$line" | sed 's/.*rss_peak_kib=\([0-9]*\)/\1/')
  verdict=ok; [ $((end / 1024)) -le "$MAX" ] || { verdict=OVER-BUDGET; fail=1; }
  echo "SESSION-RSS run $r ops=61 end_mib=$((end / 1024)) peak_mib=$((peak / 1024)) budget_end_mib=$MAX $verdict"
done
[ $fail = 0 ] || echo "SESSION-RSS FAILED"
exit $fail
