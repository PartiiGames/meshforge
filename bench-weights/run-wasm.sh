#!/usr/bin/env bash
# Builds bench-weights for wasm32-wasip1 (release, simd128 unless
# SIMD=0) and runs it under node, one process per mesh so the linear-memory
# high-water mark is per mesh. W2: BENCH_ARGS=--auto bench-weights/run-wasm.sh
# cc0:phone cc0:game cc0:full /hlab/<char>/<tier>.glb ... Needs the hlab samples in testdata/hlab
# (scripts/fetch-hlab-samples.sh) and the wasm32-wasip1 target.
set -euo pipefail
ROOT="$(cd "$(dirname "$0")/.." && pwd)"
cd "$ROOT"
FLAGS=""
[ "${SIMD:-1}" = "1" ] && FLAGS="-C target-feature=+simd128"
TD="$ROOT/target/wasm-bench-simd${SIMD:-1}"
RUSTFLAGS="$FLAGS" CARGO_TARGET_DIR="$TD" cargo build --release -q \
  --manifest-path bench-weights/Cargo.toml --target wasm32-wasip1
WASM="$TD/wasm32-wasip1/release/bench-weights.wasm"
FILES=("$@")
if [ ${#FILES[@]} -eq 0 ]; then
  [ -d testdata/hlab ] || { echo "SKIP: testdata/hlab missing"; exit 0; }
  for d in testdata/hlab/*/; do
    for t in phone game hero; do [ -f "$d$t.glb" ] && FILES+=("/hlab/$(basename "$d")/$t.glb"); done
  done
fi
for f in "${FILES[@]}"; do
  node --no-warnings ${NODE_FLAGS:-} bench-weights/run-wasm.mjs "$WASM" testdata/hlab "$f" ${BENCH_ARGS:-}
done
