#!/bin/bash
# hair H2 farm runner. Shipped: src.tar.gz (worktree snapshot, src.sha),
# style.tar.gz (one hlab style, never committed). MODE=eval (default) runs
# hair-h2 on the style; MODE=checks runs the workspace checks.
set -uo pipefail
J=$PWD
T=${K2_JOB_CACHE:-$J/.cache}/target-hair2; mkdir -p $T
unpack() { mkdir -p $2 && tar xzf $1 -C $2 && find $2 -type f -exec touch {} +; }
unpack src.tar.gz mf
echo "SRC $(cat src.sha 2>/dev/null)"; nproc; rustc --version
export CARGO_TARGET_DIR=$T
t0=$(date +%s)
mkdir -p $J/res
cd $J/mf
if [ "${MODE:-eval}" = eval ]; then
  unpack $J/style.tar.gz $J/style
  S=$(ls $J/style | head -1)
  cargo build -q --profile loop -p meshforge-cli 2>&1 | grep -E "^(error|warning)" -A5 | head -40
  tb=$(date +%s); echo "build $(( tb-t0 ))s"
  $T/loop/meshforge hair-h2 $J/style/$S --out $J/res ${H2ARGS:---tiers hero,game,phone --repeat 3 --render --template} > $J/res/run.log 2> $J/res/err.log; echo "rc $?"
  tail -40 $J/res/err.log
  echo "eval $(( $(date +%s)-tb ))s"
else
  echo "== workspace tests (release, no-fail-fast)"; cargo test --workspace --release --no-fail-fast 2>&1 | tee $J/res/tests.txt | grep -E '^test result|FAILED|panicked|^error'; echo "tests rc ${PIPESTATUS[0]}"
  echo "== hair tests (release)"; cargo test --release -p meshforge --features hair,gltf --test hair_synth --test hair_h2 2>&1 | grep -E '^test result|FAILED|panicked|^error'
  echo "== clippy"; cargo clippy -q --workspace --all-targets --all-features -- -D warnings 2>&1 | tail -30; echo "clippy rc ${PIPESTATUS[0]}"
  echo "== check-features"; bash scripts/check-features.sh 2>&1 | tail -12; echo "check-features rc ${PIPESTATUS[0]}"
fi
cd $J && tar czf res.tar.gz res && ls -la res.tar.gz
echo "total $(( $(date +%s)-t0 ))s"
