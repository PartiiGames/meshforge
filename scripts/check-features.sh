#!/usr/bin/env bash
# Feature matrix: builds meshforge with no default features, with each
# feature alone, with the weights-only set and with everything, for native
# and wasm32-unknown-unknown, and runs clippy -D warnings on each (all
# targets natively, so tests/benches/examples compile in every combination).
# Then the wasm bindings crate: full and weights-only.
#
#   scripts/check-features.sh          # the matrix (clippy + wasm32 check)
#   scripts/check-features.sh --test   # also `cargo test --lib` per combination
#   scripts/check-features.sh --budgets  # then the start-up/memory budgets
#                                        # (scripts/budgets.sh, docs/budgets.md)
#
# Run it after adding a feature or a cfg; CI-style, exits non-zero on the
# first failure and prints a summary.
set -euo pipefail
cd "$(dirname "$0")/.."

RUN_TESTS=0
RUN_BUDGETS=0
for a in "$@"; do
  case "$a" in
    --test) RUN_TESTS=1 ;;
    --budgets) RUN_BUDGETS=1 ;;
    *) echo "usage: $0 [--test] [--budgets]" >&2; exit 2 ;;
  esac
done

# One combination per line: a label and the --features list ("" = none).
COMBOS=(
  "none|"
  "gltf|gltf"
  "command|command"
  "weights|weights"
  "uv|uv"
  "boolean|boolean"
  "decimate|decimate"
  "bevel|bevel"
  "modifiers|modifiers"
  "rayon|rayon"
  "hair|hair"
  "hair-gltf|gltf,hair"
  "weights-set|gltf,weights"
  "command-lite|command,weights"
  "weights-lod|gltf,weights,decimate"
  "default|gltf,command,weights,uv,boolean,bevel,modifiers,decimate"
  "default+rayon|gltf,command,weights,uv,boolean,bevel,modifiers,decimate,rayon"
  "all|gltf,command,weights,uv,boolean,bevel,modifiers,decimate,face,hair,rayon"
)

PASSED=()
step() {
  local what=$1
  shift
  echo "==> $what: $*"
  "$@"
  PASSED+=("$what")
}

for c in "${COMBOS[@]}"; do
  label=${c%%|*}
  feats=${c#*|}
  args=(-p meshforge --no-default-features)
  [ -n "$feats" ] && args+=(--features "$feats")
  step "native clippy [$label]" cargo clippy "${args[@]}" --all-targets -- -D warnings
  if [[ "$feats" != *rayon* ]]; then
    step "wasm32 clippy [$label]" cargo clippy "${args[@]}" --lib --target wasm32-unknown-unknown -- -D warnings
  fi
  if [ "$RUN_TESTS" = 1 ]; then
    step "native test --lib [$label]" cargo test "${args[@]}" --lib --release -q
  fi
done

for c in "full|" "weights-only|--no-default-features --features weights-only" \
  "weights-lod|--no-default-features --features weights-lod"; do
  label=${c%%|*}
  # shellcheck disable=SC2206
  extra=(${c#*|})
  step "meshforge-wasm native clippy [$label]" cargo clippy -p meshforge-wasm ${extra[@]+"${extra[@]}"} --all-targets -- -D warnings
  step "meshforge-wasm wasm32 clippy [$label]" cargo clippy -p meshforge-wasm ${extra[@]+"${extra[@]}"} --target wasm32-unknown-unknown -- -D warnings
  if [ "$RUN_TESTS" = 1 ]; then
    step "meshforge-wasm test [$label]" cargo test -p meshforge-wasm ${extra[@]+"${extra[@]}"} --release -q
  fi
done

if [ "$RUN_BUDGETS" = 1 ]; then
  step "budgets" scripts/budgets.sh
fi

echo
echo "check-features: ${#PASSED[@]} steps passed"
