#!/usr/bin/env bash
# Start-up and memory budgets (docs/budgets.md): builds the native CLI and
# the full and weights-only wasm, measures them and checks budgets.toml.
# Exits non-zero on any failed step or any budget breach.
#
#   scripts/budgets.sh                 # build, measure, check
#   BUDGETS_SKIP_BUILD=1 scripts/budgets.sh   # reuse the builds already there
#
# Writes bench-results/budgets-<sha>.json (every metric, its budget and
# status) and prints a markdown table (metric, current, budget, job) for
# docs/budgets.md. Timings are gated only on the node class named in
# budgets.toml [timing].nodes (the node name comes from BUDGETS_NODE, else
# the hostname); elsewhere they are recorded as info.
#
# Needs: cargo with the wasm32-unknown-unknown target, the wasm-bindgen CLI
# pinned in Cargo.lock and wasm-opt (scripts/budgets/fetch-tools.sh installs
# both), node >= 20, python3 >= 3.11, gzip.
# Env: BUDGETS_INIT_RUNS (20), BUDGETS_START_RUNS (50), BUDGETS_COLD_RUNS (10),
#      BUDGETS_BODY_TIER (full), BUDGETS_JOB (job id for the report).
set -euo pipefail
cd "$(dirname "$0")/.."
ROOT=$(pwd)
TD=${CARGO_TARGET_DIR:-$ROOT/target}
SHA=$(git rev-parse --short=12 HEAD)
NODE=${BUDGETS_NODE:-$(hostname -s)}
JOB=${BUDGETS_JOB:-${K2_COMPUTE_JOB:-}}
OUT=$ROOT/bench-results/budgets-$SHA.json
WORK=$(mktemp -d "${TMPDIR:-/tmp}/meshforge-budgets.XXXXXX")
trap 'rm -rf "$WORK"' EXIT
M=$WORK/measured
mkdir -p "$M"

step() { echo "==> $*" >&2; }

if [ "${BUDGETS_SKIP_BUILD:-0}" != 1 ]; then
  step "build native CLI (release)"
  cargo build --release -p meshforge-cli
  cargo build --release -p meshforge-bench --bin peakrss
  step "build wasm (full, weights)"
  scripts/build-wasm.sh full
  scripts/build-wasm.sh weights
fi
step "build the CC0 clothed test body"
cargo build --release -p meshforge --example cc0_body_glb
BODY=$WORK/cc0_${BUDGETS_BODY_TIER:-full}_clothed.glb
"$TD/release/examples/cc0_body_glb" "${BUDGETS_BODY_TIER:-full}" "$BODY"

FULL_JS=web/pkg/meshforge_wasm.js
FULL_WASM=web/pkg/meshforge_wasm_bg.wasm
W_JS=web/pkg-weights/meshforge_weights.js
W_WASM=web/pkg-weights/meshforge_weights_bg.wasm
for f in "$FULL_JS" "$FULL_WASM" "$W_JS" "$W_WASM" "$TD/release/meshforge" "$TD/release/peakrss"; do
  [ -f "$f" ] || { echo "budgets: missing $f (build first)" >&2; exit 1; }
done

step "wasm sizes"
size_json() { printf '"%s":{"raw_bytes":%s,"gzip_bytes":%s}' "$1" "$(wc -c <"$2" | tr -d ' ')" "$(gzip -9 -c "$2" | wc -c | tr -d ' ')"; }
echo "{$(size_json full "$FULL_WASM"),$(size_json weights "$W_WASM")}" >"$M/sizes.json"
cat "$M/sizes.json"

step "wasm init (node, ${BUDGETS_INIT_RUNS:-20} fresh processes per build)"
node scripts/budgets/wasm.mjs init "$FULL_JS" "$FULL_WASM" "${BUDGETS_INIT_RUNS:-20}" | tee -a "$M/wasm-full.json"
node scripts/budgets/wasm.mjs init "$W_JS" "$W_WASM" "${BUDGETS_INIT_RUNS:-20}" | tee -a "$M/wasm-weights.json"

step "wasm props (full build, one process per prop)"
for p in scripts/budgets/props/*.json; do
  node scripts/budgets/wasm.mjs prop "$FULL_JS" "$FULL_WASM" "$p" | tee -a "$M/wasm-full.json"
done
step "wasm auto weights on the CC0 body (full and weights builds)"
node scripts/budgets/wasm.mjs body "$FULL_JS" "$FULL_WASM" "$BODY" | tee -a "$M/wasm-full.json"
node scripts/budgets/wasm.mjs body "$W_JS" "$W_WASM" "$BODY" | tee -a "$M/wasm-weights.json"

step "native CLI start-up and peak RSS"
python3 scripts/budgets/native.py --bin "$TD/release/meshforge" --peakrss "$TD/release/peakrss" \
  --props scripts/budgets/props \
  --body "$BODY" --tmp "$WORK/native" --runs "${BUDGETS_START_RUNS:-50}" \
  --cold-runs "${BUDGETS_COLD_RUNS:-10}" | tee "$M/native.json"

step "check against budgets.toml"
rc=0
python3 scripts/budgets/check.py --budgets budgets.toml --measured "$M" --out "$OUT" \
  --sha "$SHA" --node "$NODE" --job "$JOB" --markdown "$WORK/table.md" || rc=$?
echo
echo "README table (docs/budgets.md):"
cat "$WORK/table.md"
exit "$rc"
