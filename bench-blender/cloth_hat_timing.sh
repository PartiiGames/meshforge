#!/usr/bin/env bash
# SPDX-License-Identifier: MIT OR Apache-2.0
#
# Timing for stiff cloth (README "Stiff cloth: hats and caps"), one machine:
# - the cap example (crates/meshforge/examples/cloth_cap.rs) at about 2k, 5k
#   and 10k cloth vertices (res 18, 28, 40) x 32 / 64 / 128 substeps,
#   native at 1 and 4 threads and wasm32-wasip1 single-threaded under node;
#   72 frames (36 still, 36 of the head turn), ms per frame;
# - the felt hat (meshforge-bench cloth-hat, 4 threads) at bend 1e-3 x 32 /
#   128 / 256 substeps against Blender 5.0.1 (headless, 4 threads, official
#   tarball, sha256-checked) at the two settings that hold the hat.
# Before each timed run the 1-minute load average is waited down (at most
# 10 min) and checked: above 1, the script stops (exit 3). It is logged
# again after each run. Exits non-zero on any failed step.
set -uo pipefail
echo "LOAD script-start $(cat /proc/loadavg)"; uname -n; nproc; lscpu | grep -E "Model name|^CPU\(s\)" || true
export PATH="${CARGO_HOME:-$HOME/.cargo}/bin:$PATH"
echo "HEAD $(git rev-parse HEAD 2>/dev/null || cat .boatrun-sha)"
rustc -V; node -v
rustup target add wasm32-wasip1 >/dev/null 2>&1 || true
fail=0
step() { n=$1; shift; echo "== $n"; if "$@"; then echo "OK $n"; else echo "FAILED $n rc=$?"; fail=1; fi; }
step build-cap cargo build -q --release -p meshforge --example cloth_cap --features rayon
step build-cap-wasm env CARGO_TARGET_DIR=target/wasm RUSTFLAGS="-C target-feature=+simd128" cargo build -q --release -p meshforge --example cloth_cap --target wasm32-wasip1
step build-hat cargo build -q --release -p meshforge-bench --bin cloth-hat
step fetch-blender env BLENDER_CACHE=$PWD/.cache bash bench-blender/run_farm.sh --fetch-only
BL=$(find "$PWD/.cache" -maxdepth 3 -type f -name blender -perm -u+x | head -1)
echo "blender: $BL"; [ -x "$BL" ] || fail=1
[ $fail = 0 ] || { echo "GATE fail=1 (build)"; exit 1; }
quiet() {
  local i=0
  while awk -v l="$(cut -d' ' -f1 /proc/loadavg)" 'BEGIN{exit !(l>1)}'; do
    i=$((i+1)); [ $i -gt 60 ] && break; sleep 10
  done
  local l; l=$(cut -d' ' -f1 /proc/loadavg); echo "LOAD before $l"
  awk -v l="$l" 'BEGIN{exit !(l>1)}' && { echo "ABORT load1 $l > 1"; exit 3; }
  return 0
}
C=target/release/examples/cloth_cap
W=target/wasm/wasm32-wasip1/release/examples/cloth_cap.wasm
H=target/release/cloth-hat
mkdir -p out
for res in 18 28 40; do for s in 32 64 128; do
  for mode in t1 t4 wasm; do
    quiet
    case $mode in
      t1) r=$(RAYON_NUM_THREADS=1 $C --res $res --substeps $s --structured --frames 72) ;;
      t4) r=$(RAYON_NUM_THREADS=4 $C --res $res --substeps $s --structured --frames 72) ;;
      wasm) r=$(node --no-warnings bench-blender/run-wasi.mjs $W --res $res --substeps $s --structured --frames 72 | tr '\n' ' ') ;;
    esac
    rc=$?; echo "CAP res=$res substeps=$s mode=$mode rc=$rc $r"; [ $rc = 0 ] || fail=1
    echo "LOAD after $(cat /proc/loadavg)"
  done
done; done
for s in 32 128 256; do
  quiet
  RAYON_NUM_THREADS=4 $H run out/hat_s$s --bend 1e-3 --substeps $s || fail=1
  echo "HAT ours substeps=$s $(python3 -c "import json;d=json.load(open('out/hat_s$s/result.json'));print('frames_ms',round(d['frames_ms'],1),'peak_rss_kb',d['peak_rss_kb'])")"
  echo "LOAD after $(cat /proc/loadavg)"
done
for cfg in "10000 5 5000 5000" "100000 5 20000 20000"; do
  quiet
  set -- $cfg
  # --python-exit-code 1: a script that raises fails the run (Blender
  # otherwise exits 0); a Traceback or an error line at the start of a line
  # fails it too (not Blender's "Error: Not freed memory blocks" report).
  log=out/bl_$1.log
  $BL -b --factory-startup -t 4 --python-exit-code 1 --python bench-blender/cloth_hat.py -- out/hat_s32 out/bl_$1 $1 $2 $3 $4 > "$log" 2>&1
  rc=$?
  grep -E "BLENDERHAT" "$log"
  if [ $rc != 0 ] || grep -E "^Traceback|^Error:|^[A-Za-z]+Error: " "$log" | grep -qv "Not freed memory blocks" || ! grep -q BLENDERHAT "$log" || [ ! -s out/bl_$1/frames.bin ]; then
    echo "FAILED blender-hat $1 rc=$rc"; grep -E "^Traceback|^Error:|^[A-Za-z]+Error: " "$log" | grep -v "Not freed memory blocks" | head -5; fail=1
  fi
  echo "LOAD after $(cat /proc/loadavg)"
done
# The droop measure needs numpy; skip it only when numpy is really missing.
if python3 -c "import numpy" 2>/dev/null; then
  for d in out/hat_s32 out/hat_s128 out/hat_s256 out/bl_10000 out/bl_100000; do
    [ -s "$d/frames.bin" ] || { echo "FAILED measure $d: no frames.bin"; fail=1; continue; }
    python3 bench-blender/cloth_hat_measure.py out/hat_s32 "$d" || { echo "FAILED measure $d"; fail=1; }
  done
else
  echo "measure skipped: no numpy"
fi
echo "LOAD end $(cat /proc/loadavg)"; echo "GATE fail=$fail"; exit $fail
