#!/bin/bash
# SWEEP BRANCH ONLY. Usage (repo root): bash /tmp/gs.sh GATE_SHA SWEEP_SHA
GATE_SHA=$1; SWEEP_SHA=$2
unset CARGO_TARGET_DIR
git checkout -q "$GATE_SHA" || exit 2
echo "== load $(cat /proc/loadavg) nproc $(nproc)"
set -o pipefail
rustup target add wasm32-wasip1 wasm32-unknown-unknown >/dev/null 2>&1 || true
echo "HEAD $(git rev-parse HEAD)"
fail=0
export VER=$(sed -n 's/^version = "\(.*\)"/\1/p' Cargo.toml | head -1); echo "VER $VER"
step() { n=$1; shift; echo "== $n"; t=$(date +%s); if "$@"; then echo "OK $n $(( $(date +%s)-t ))s"; else echo "FAILED $n rc=$? $(( $(date +%s)-t ))s"; fail=1; fi; }
step tests cargo test --workspace --release --no-fail-fast
step clippy cargo clippy --workspace --all-targets -- -D warnings
step check-features bash scripts/check-features.sh
step wasm-wasip1 cargo build -p meshforge --release --target wasm32-wasip1
export PATH="${CARGO_HOME:-$HOME/.cargo}/bin:$PATH"
step wasm-bindgen-cli bash -c 'if command -v wasm-bindgen && wasm-bindgen --version | grep -q 0.2.122; then true; else cargo install -q wasm-bindgen-cli --version 0.2.122 --locked; fi'
step wasm-full env -u CARGO_TARGET_DIR bash -c 'WASM_BINDGEN=$(command -v wasm-bindgen) WASM_OPT=none bash scripts/build-wasm.sh full'
step wasm-node-tests node --test web/test/wasm-session.test.mjs
step dts-regen bash -c 'node scripts/gen-dts.mjs && echo DTS-DIFF-BEGIN && git diff web/runtime/meshforge.d.ts && echo DTS-DIFF-END'
step dts-check bash -c 'git checkout -q web/runtime/meshforge.d.ts && node scripts/gen-dts.mjs --check'
step det-native bash -c 'set -o pipefail; MESHFORGE_PRINT_HASHES=1 cargo test -p meshforge --release --test determinism -- --nocapture 2>&1 | grep -E "0x|test result|panicked|got|FAIL"'
step det-wasm bash -c 'set -o pipefail; SIMD=1 BENCH_ARGS=--det-hash bash bench-weights/run-wasm.sh cc0:phone 2>&1 | tail -20'
step ops-sizes bash -c 'set -e; M=target/release/meshforge; for a in "" "--text" "--all" "--all --text" "--sig --text" "create_primitive transform boolean --sig --text"; do printf "ops %-50s %s\n" "$a" "$($M ops $a | wc -c)"; done'
step wasm-weights env -u CARGO_TARGET_DIR bash -c 'WASM_BINDGEN=$(command -v wasm-bindgen) WASM_OPT=none bash scripts/build-wasm.sh weights'
step partii-release env -u CARGO_TARGET_DIR bash -c 'SKIP_BUILD=1 bash scripts/partii-release.sh "$VER"'
step runtime-node-tests node --test web/runtime/test/runtime.test.mjs
step playwright bash -c 'npm i --no-save --no-package-lock --silent playwright@1.57.0 && if [ "$(id -u)" = 0 ]; then npx playwright install --with-deps chromium; else sudo -n true 2>/dev/null && sudo -n env PATH="$PATH" npx playwright install-deps chromium; npx playwright install chromium; fi'
step docs-jam-headless node web/runtime/test/jam-headless.mjs
step lighting node web/runtime/test/lighting-headless.mjs --dir "dist/partii/meshforge/$VER"
echo "GATE fail=$fail"; gate_fail=$fail
echo "== touching sweep at $SWEEP_SHA"
git checkout -q -f "$SWEEP_SHA" || { echo "SWEEP FAILED checkout"; exit 1; }
rm -f /tmp/sweep.tsv
MESHFORGE_TOUCHING_SWEEP=/tmp/sweep.tsv cargo test --workspace --release --no-fail-fast -- --nocapture > /tmp/sweep-test.log 2>&1; echo "sweep cargo rc=$?"
grep -E "^SWEEP-MESH" /tmp/sweep-test.log
grep -E "test result" /tmp/sweep-test.log | grep -v " 0 failed" || echo "sweep: all test results 0 failed"
echo "SWEEP lines $(wc -l < /tmp/sweep.tsv)"
echo "SWEEP by op: op objects_checked tripped capped"
awk -F'\t' '{n[$1]++; if($3>0) t[$1]++; if($4=="true") c[$1]++} END{for(k in n) printf "SWEEP-OP %s %d %d %d\n", k, n[k], t[k]+0, c[k]+0}' /tmp/sweep.tsv | sort
echo "SWEEP tripped rows (first 60):"
awk -F'\t' '$3>0' /tmp/sweep.tsv | sort | uniq -c | sort -rn | head -60
exit $gate_fail
