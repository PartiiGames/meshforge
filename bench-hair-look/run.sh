#!/usr/bin/env bash
# One hair-look round on a clean machine: build the CLI, render every groom
# with meshforge, fetch the pinned Blender 5.0.1 and render the same grooms
# in Cycles, then pack the PNGs and run JSONs into hair-look.tgz.
#   WANT=<40-char sha> bash bench-hair-look/run.sh [--samples 128] [--size 512] [--grooms a,b]
# Exits non-zero on any failed step.
set -u -o pipefail
SAMPLES=128; SIZE=512; GROOMS=short,long,curly,ponytail,fur; SCALE=1.0
while [ $# -gt 0 ]; do case "$1" in
  --samples) SAMPLES=$2; shift ;; --size) SIZE=$2; shift ;; --grooms) GROOMS=$2; shift ;;
  --strands-scale) SCALE=$2; shift ;; *) echo "unknown arg $1"; exit 2 ;; esac; shift; done
export PATH="${CARGO_HOME:-$HOME/.cargo}/bin:$PATH"
if [ -n "${WANT:-}" ]; then test "$(git rev-parse HEAD)" = "$WANT" || { echo "FAILED wrong-head"; exit 2; }; fi
echo "HEAD $(git rev-parse HEAD)"; uname -n; nproc; grep -m1 "model name" /proc/cpuinfo
echo "LOAD start $(cat /proc/loadavg)"
fail=0
step() { n=$1; shift; echo "== $n"; t=$(date +%s); if "$@"; then echo "OK $n $(( $(date +%s)-t ))s"; else echo "FAILED $n rc=$? $(( $(date +%s)-t ))s"; fail=1; fi; }
OUT=/tmp/hair-look; rm -rf "$OUT"; mkdir -p "$OUT"
step build cargo build --release -p meshforge-cli
step meshforge-render bash -c "target/release/meshforge hair-look --out-dir $OUT --grooms $GROOMS --size $SIZE --strands-scale $SCALE --text"
export BLENDER_CACHE="$HOME/.cache/blender-bench"
step blender-fetch bench-blender/run_farm.sh --fetch-only
BL="$BLENDER_CACHE/blender-5.0.1-linux-x64/blender"
for g in ${GROOMS//,/ }; do
  step "blender-$g" bash -c "'$BL' -b --factory-startup --python bench-hair-look/blender_hair.py -- $OUT/$g --samples $SAMPLES --threads $(nproc) > $OUT/$g/blender.log 2>&1; rc=\$?; grep -E 'HAIRLOOK|WARN|Error|Traceback' $OUT/$g/blender.log | head -20; exit \$rc"
  test -f "$OUT/$g/bl_run.json" || { echo "FAILED blender-$g: no bl_run.json"; fail=1; }
done
echo "LOAD end $(cat /proc/loadavg)"
# Hair score: numpy, Pillow and the BSD-3 flip-evaluator 1.7 (NVIDIA FLIP)
# installed at bench time into /tmp/flippkg (never vendored). Without pip,
# Blender's Python reads the PNGs and the FLIP column stays empty.
python3 -m pip install -q --target /tmp/flippkg flip-evaluator==1.7 numpy pillow >/dev/null 2>&1 || echo "NOTE pip install failed"
if PYTHONPATH=/tmp/flippkg python3 -c "import numpy, PIL, flip_evaluator" 2>/dev/null; then
  step hair-score env PYTHONPATH=/tmp/flippkg python3 bench-hair-look/hair_metrics.py images $OUT --json $OUT/hair_score.json
else
  echo "NOTE FLIP unavailable: metrics through Blender's Python"
  step hair-score bash -c "'$BL' -b --factory-startup --python bench-hair-look/hair_metrics.py -- images $OUT --json $OUT/hair_score.json 2>&1 | grep -E '^\\||Error|Traceback' ; test -s $OUT/hair_score.json"
fi
tar -czf hair-look.tgz -C /tmp --exclude='*.bin' --exclude='*.obj' hair-look
ls -l hair-look.tgz; sha256sum hair-look.tgz
echo "DONE fail=$fail"
exit $fail
