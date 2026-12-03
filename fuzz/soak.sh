#!/usr/bin/env bash
# Fuzz soak: every target in parallel (one libFuzzer fork-mode job each),
# then triage (reproduce + minimise each crash, one per panic site) and
# coverage, then the artifacts as a base64 tarball between markers.
#
#   fuzz/soak.sh <seconds per target> [target ...]     (from the repo root)
#
# Exits non-zero only if the tooling or the build fails: crashes and
# timeouts are findings, listed in the summary.
set -euo pipefail
DUR=${1:-7200}
shift || true
cd "$(git rev-parse --show-toplevel)/fuzz"
echo "== head $(git rev-parse HEAD), $(nproc) CPUs, ${DUR}s per target"

# boat images set RUSTUP_HOME=/usr/local/rustup but not CARGO_HOME, and
# rustup then refuses to run ("not installed at ~/.cargo").
if [ -z "${CARGO_HOME:-}" ] && [ -x /usr/local/cargo/bin/rustup ]; then export CARGO_HOME=/usr/local/cargo; fi
# The image's stable toolchain with RUSTC_BOOTSTRAP=1 (the newest nightly
# failed to write build-script dep files there). FUZZ_TOOLCHAIN overrides.
TC=${FUZZ_TOOLCHAIN:-stable}
export RUSTC_BOOTSTRAP=1
rustup component add --toolchain "$TC" llvm-tools-preview >/dev/null 2>&1 || rustup toolchain install "$TC" --profile minimal -c llvm-tools-preview >/dev/null
command -v cargo-fuzz >/dev/null || cargo +"$TC" install cargo-fuzz --locked -q
rm -rf target  # never reuse a stale fuzz target dir from the warm image
cargo +"$TC" run -q --example seeds
TARGETS=${*:-$(cargo +"$TC" fuzz list)}
FZ=(-a -s none)
cargo +"$TC" fuzz build "${FZ[@]}" 2>&1 | grep -v -E "^\s+(Compiling|Downloaded|Downloading)" | tail -30

mkdir -p logs triage
set +e
for t in $TARGETS; do
  mkdir -p "corpus/$t" "artifacts/$t"
  dict=()
  [ -f "dicts/$t.dict" ] && dict=("-dict=$PWD/dicts/$t.dict")
  cargo +"$TC" fuzz run "${FZ[@]}" "$t" -- -max_total_time="$DUR" -timeout=10 -rss_limit_mb=2048 \
    -fork=1 -ignore_crashes=1 -ignore_timeouts=1 -ignore_ooms=1 "${dict[@]}" >"logs/$t.log" 2>&1 &
done
wait

echo "== stats (last libFuzzer status line per target)"
for t in $TARGETS; do
  printf '%-26s %s\n' "$t" "$(grep -E '^#[0-9]+' "logs/$t.log" | tail -1)"
  printf '%-26s corpus %s files; artifacts: %s\n' "" "$(ls "corpus/$t" | wc -l)" "$(ls "artifacts/$t" | sed 's/-.*//' | sort | uniq -c | tr '\n' ' ')"
done

echo "== triage"
for t in $TARGETS; do
  declare -A seen=()
  for a in $(ls artifacts/"$t"/* 2>/dev/null | head -300); do
    [ -f "$a" ] || continue
    out=$(RUST_BACKTRACE=1 timeout 60 cargo +"$TC" fuzz run "${FZ[@]}" "$t" "$a" -- -runs=1 -timeout=10 2>&1)
    site=$(printf '%s\n' "$out" | grep -m1 -E "panicked at|ERROR: libFuzzer: (timeout|out-of-memory)" | sed -E 's/ \([0-9]+\)//; s/==[0-9]+==//' || echo "no reproduce")
    n=${seen[$site]:-0}
    seen[$site]=$((n + 1))
    [ "$n" -ge 2 ] && continue
    echo "--- $t $(basename "$a") ($(stat -c %s "$a") bytes): $site"
    printf '%s\n' "$out" | grep -A3 -m1 "panicked at"
    printf '%s\n' "$out" | grep -E "^\s+[0-9]+: (meshforge|fuzz_target|[a-z_]+::)" | grep -v -E "std::|core::|libfuzzer_sys|__rust" | head -12
    if [[ $(basename "$a") == crash-* ]] && [ "$n" -eq 0 ]; then
      cp "$a" "triage/$t-$(basename "$a")"
      timeout 180 cargo +"$TC" fuzz tmin "${FZ[@]}" -r 3000 "$t" "$a" >"triage/$t-$(basename "$a").tmin.log" 2>&1
      m=$(ls -t artifacts/"$t"/minimized-from-* 2>/dev/null | head -1)
      [ -n "$m" ] && mv "$m" "triage/$t-$(basename "$a").min" && echo "minimised: $(stat -c %s "triage/$t-$(basename "$a").min") bytes"
    else
      cp "$a" "triage/$t-$(basename "$a")"
    fi
  done
  for s in "${!seen[@]}"; do echo "  $t: ${seen[$s]}x $s"; done
  unset seen
done

echo "== coverage (llvm-cov line/region totals over the corpus)"
SRC=$(cd ../crates/meshforge/src && pwd)
COV=$(rustc +"$TC" --print sysroot)/lib/rustlib/x86_64-unknown-linux-gnu/bin/llvm-cov
for t in $TARGETS; do
  ( timeout 1200 cargo +"$TC" fuzz coverage -s none "$t" >"logs/$t.cov.log" 2>&1 &&
    "$COV" report --summary-only \
      --instr-profile="coverage/$t/coverage.profdata" \
      "target/x86_64-unknown-linux-gnu/coverage/x86_64-unknown-linux-gnu/release/$t" "$SRC" 2>/dev/null |
      grep TOTAL | awk -v t="$t" '{printf "COV %-24s meshforge regions %s (%s of %s), lines %s (%s of %s)\n", t, $4, $2-$3, $2, $10, $8-$9, $8}' ) &
done
wait

echo "== pack"
tar czf /tmp/fuzz-out.tgz logs triage artifacts
if [ "$(du -sm corpus | cut -f1)" -lt 200 ]; then tar czf /tmp/fuzz-corpus.tgz corpus; fi
ls -la /tmp/fuzz-*.tgz
echo "@@BEGIN fuzz-out.tgz"; base64 -w0 /tmp/fuzz-out.tgz; echo; echo "@@END fuzz-out.tgz"
if [ -f /tmp/fuzz-corpus.tgz ] && [ "$(stat -c %s /tmp/fuzz-corpus.tgz)" -lt 40000000 ]; then
  echo "@@BEGIN fuzz-corpus.tgz"; base64 -w0 /tmp/fuzz-corpus.tgz; echo; echo "@@END fuzz-corpus.tgz"
fi
echo "== done"
