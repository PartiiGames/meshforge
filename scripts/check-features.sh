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
#   scripts/check-features.sh --test-only   # only the `cargo test` steps (the daily check; the gate runs clippy)
#   scripts/check-features.sh --list   # print "lane<TAB>step" for every step, run nothing
#   scripts/check-features.sh --test --list   # the same, with the test steps (either order)
#
# Lanes: CHECK_FEATURES_LANE=i/N runs only lane i of N (1-based), so N
# processes with separate CARGO_TARGET_DIRs can share the matrix. Every
# combination (its native and wasm32 steps together) goes to exactly one
# lane: the gpu combinations and cloth-gpu all to lane N (wgpu is checked
# once per lane), the rest to the least-loaded lane in list order, weighted
# by step count. The union of all lanes is the full matrix; with --list the
# assignment can be checked without building anything. Every lane of one
# matrix must use the same --test / --test-only flag: they change the step
# weights, so lanes run with and without it would split the combinations differently.
# A lane that gets no steps (N larger than the number of groups) fails.
#
# Run it after adding a feature or a cfg; CI-style, exits non-zero on the
# first failure and prints a summary.
set -euo pipefail
cd "$(dirname "$0")/.."

RUN_TESTS=0
RUN_CLIPPY=1
LIST=0
for arg in "$@"; do
  case "$arg" in
    --test) RUN_TESTS=1 ;;
    --test-only)
      RUN_TESTS=1
      RUN_CLIPPY=0
      ;;
    --list) LIST=1 ;;
    *)
      echo "check-features: unknown argument '$arg' (expected --test or --test-only, and/or --list)" >&2
      exit 2
      ;;
  esac
done

LANE_SPEC=${CHECK_FEATURES_LANE:-1/1}
if ! [[ "$LANE_SPEC" =~ ^([1-9][0-9]*)/([1-9][0-9]*)$ ]]; then
  echo "CHECK_FEATURES_LANE must be i/N with 1 <= i <= N (got '$LANE_SPEC')" >&2
  exit 2
fi
LANE=${BASH_REMATCH[1]}
LANES=${BASH_REMATCH[2]}
if [ "$LANE" -gt "$LANES" ]; then
  echo "CHECK_FEATURES_LANE must be i/N with 1 <= i <= N (got '$LANE_SPEC')" >&2
  exit 2
fi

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
  "replay-060|replay-060"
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
  "all|gltf,command,weights,uv,boolean,bevel,modifiers,decimate,ttf,bake,png,texgen,cloth,face,hair,replay-060,rayon"
)

# Lane assignment, computed the same way in every lane: the gpu groups
# (meshforge combos with "gpu" in their features, and meshforge-wasm
# cloth-gpu) are preloaded on lane N; each other group takes the
# least-loaded lane (lowest index on ties). Weight = steps in the group.
group_weight() { # <feats> <kind: mf|wasm|threads>
  if [ "$RUN_CLIPPY" = 0 ]; then
    [ "$2" = threads ] && echo 0 || echo 1
    return
  fi
  local w=1
  if [ "$2" = mf ]; then [[ "$1" != *rayon* ]] && w=$((w + 1)); fi
  [ "$2" = wasm ] && w=2
  [ "$RUN_TESTS" = 1 ] && [ "$2" != threads ] && w=$((w + 1))
  echo "$w"
}
LOAD=()
for ((i = 1; i <= LANES; i++)); do LOAD[i]=0; done
for c in "${COMBOS[@]}"; do
  feats=${c#*|}
  [[ ",$feats," == *,gpu,* ]] && LOAD[LANES]=$((LOAD[LANES] + $(group_weight "$feats" mf)))
done
LOAD[LANES]=$((LOAD[LANES] + $(group_weight "" wasm))) # meshforge-wasm cloth-gpu
GROUP_LANE=0
# assign_group <is_gpu 0|1> <weight>: sets GROUP_LANE.
assign_group() {
  if [ "$1" = 1 ]; then
    GROUP_LANE=$LANES
    return
  fi
  local best=1
  for ((i = 2; i <= LANES; i++)); do
    [ "${LOAD[i]}" -lt "${LOAD[best]}" ] && best=$i
  done
  LOAD[best]=$((LOAD[best] + $2))
  GROUP_LANE=$best
}

PASSED=()
MINE=0 # steps assigned to this lane
step() {
  local what=$1
  shift
  [ "$RUN_CLIPPY" = 0 ] && [[ "$what" == *clippy* ]] && return 0
  [ "$GROUP_LANE" = "$LANE" ] && MINE=$((MINE + 1))
  if [ "$LIST" = 1 ]; then
    printf '%s\t%s\n' "$GROUP_LANE" "$what"
    return
  fi
  [ "$GROUP_LANE" = "$LANE" ] || return 0
  echo "==> $what: $*"
  "$@"
  PASSED+=("$what")
}

for c in "${COMBOS[@]}"; do
  label=${c%%|*}
  feats=${c#*|}
  args=(-p meshforge --no-default-features)
  [ -n "$feats" ] && args+=(--features "$feats")
  gpu=0
  [[ ",$feats," == *,gpu,* ]] && gpu=1
  assign_group "$gpu" "$(group_weight "$feats" mf)"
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
  gpu=0
  [ "$label" = cloth-gpu ] && gpu=1
  assign_group "$gpu" "$(group_weight "" wasm)"
  step "meshforge-wasm native clippy [$label]" cargo clippy -p meshforge-wasm ${extra[@]+"${extra[@]}"} --all-targets -- -D warnings
  step "meshforge-wasm wasm32 clippy [$label]" cargo clippy -p meshforge-wasm ${extra[@]+"${extra[@]}"} --target wasm32-unknown-unknown -- -D warnings
  if [ "$RUN_TESTS" = 1 ]; then
    step "meshforge-wasm test [$label]" cargo test -p meshforge-wasm ${extra[@]+"${extra[@]}"} --release -q
  fi
done
# The threads feature (wasm-bindgen-rayon): its wasm build needs nightly and
# build-std (scripts/build-wasm.sh cloth-threads), so stable checks the
# native build only, which keeps the feature compiling.
assign_group 0 "$(group_weight "" threads)"
step "meshforge-wasm native clippy [threads]" cargo clippy -p meshforge-wasm --no-default-features --features threads --all-targets -- -D warnings

if [ "$MINE" = 0 ]; then
  echo "check-features: lane $LANE/$LANES has no steps (more lanes than groups)" >&2
  exit 1
fi
[ "$LIST" = 1 ] && exit 0
echo
echo "check-features: ${#PASSED[@]} steps passed (lane $LANE/$LANES)"
