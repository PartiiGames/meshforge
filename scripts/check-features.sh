#!/usr/bin/env bash
# Feature matrix: builds meshforge with no default features, with each
# feature alone, with the weights-only set and with everything, for native
# and wasm32-unknown-unknown, and runs clippy -D warnings on each (all
# targets natively, so tests/benches/examples compile in every combination).
# Then the wasm bindings crate: full, core, weights-only, weights-lod, cloth-only
# and cloth-gpu (native and wasm32), and threads (native).
#
#   scripts/check-features.sh          # the matrix (clippy + wasm32 check)
#   scripts/check-features.sh --test   # also `cargo test --lib` per combination
#
# Run it after adding a feature or a cfg; CI-style, exits non-zero on the
# first failure and prints a summary.
set -euo pipefail
cd "$(dirname "$0")/.."

RUN_TESTS=0
[ "${1:-}" = "--test" ] && RUN_TESTS=1

# One combination per line: a label and the --features list ("" = none).
COMBOS=(
  "none|"
  "gltf|gltf"
  "command|command"
  "weights|weights"
  "uv|uv"
  "boolean|boolean"
  "decimate|decimate"
  "cloth|cloth"
  "cloth-rayon|cloth,rayon"
  "bevel|bevel"
  "modifiers|modifiers"
  "rayon|rayon"
  "hair|hair"
  "ttf|ttf"
  "bake|bake"
  "command-bake|command,bake"
  "png|png"
  "texgen|texgen"
  "texgen-rayon|texgen,rayon"
  "hair-gltf|gltf,hair"
  "weights-set|gltf,weights"
  "command-lite|command,weights"
  "weights-lod|gltf,weights,decimate"
  "default|gltf,command,weights,uv,boolean,bevel,modifiers,decimate,ttf,bake,png,texgen,cloth"
  "default+rayon|gltf,command,weights,uv,boolean,bevel,modifiers,decimate,ttf,bake,png,texgen,cloth,rayon"
  "gpu|gpu"
  "gpu-weights|gpu,weights"
  "gpu-command|gpu,command,weights"
  "all|gltf,command,weights,uv,boolean,bevel,modifiers,decimate,ttf,bake,png,texgen,cloth,face,hair,rayon"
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

for c in "full|" "core|--no-default-features --features core" "weights-only|--no-default-features --features weights-only" \
  "weights-lod|--no-default-features --features weights-lod" \
  "cloth-only|--no-default-features --features cloth-only" \
  "cloth-gpu|--no-default-features --features cloth-only,gpu"; do
  label=${c%%|*}
  # shellcheck disable=SC2206
  extra=(${c#*|})
  step "meshforge-wasm native clippy [$label]" cargo clippy -p meshforge-wasm ${extra[@]+"${extra[@]}"} --all-targets -- -D warnings
  step "meshforge-wasm wasm32 clippy [$label]" cargo clippy -p meshforge-wasm ${extra[@]+"${extra[@]}"} --target wasm32-unknown-unknown -- -D warnings
  if [ "$RUN_TESTS" = 1 ]; then
    step "meshforge-wasm test [$label]" cargo test -p meshforge-wasm ${extra[@]+"${extra[@]}"} --release -q
  fi
done
# The threads feature (wasm-bindgen-rayon): its wasm build needs nightly and
# build-std (scripts/build-wasm.sh cloth-threads), so stable checks the
# native build only, which keeps the feature compiling.
step "meshforge-wasm native clippy [threads]" cargo clippy -p meshforge-wasm --no-default-features --features threads --all-targets -- -D warnings

echo
echo "check-features: ${#PASSED[@]} steps passed"
