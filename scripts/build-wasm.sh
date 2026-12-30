#!/usr/bin/env bash
# Builds crates/meshforge-wasm for the browser and node (ES module + .wasm).
#
#   scripts/build-wasm.sh            # four default builds, then a size table
#   scripts/build-wasm.sh full       # web/pkg/meshforge_wasm{.js,_bg.wasm}
#   scripts/build-wasm.sh core       # web/pkg-core/meshforge_core{.js,_bg.wasm} (opt-in)
#   scripts/build-wasm.sh weights    # web/pkg-weights/meshforge_weights{.js,_bg.wasm}
#   scripts/build-wasm.sh lod        # web/pkg-weights-lod/meshforge_weights_lod{.js,_bg.wasm}
#   scripts/build-wasm.sh cloth      # web/pkg-cloth/meshforge_cloth{.js,_bg.wasm}
#   scripts/build-wasm.sh cloth-threads  # web/pkg-cloth-threads/... (nightly; not in `all`)
#   scripts/build-wasm.sh cloth-gpu      # web/pkg-cloth-gpu/meshforge_cloth_gpu{.js,_bg.wasm} (not in `all`)
#
# full: every feature (command Session, preview buffers, weights, booleans,
#   UV, bevel, modifiers, decimate); the preview page and web/test use it.
# core: `--no-default-features --features core` for sessions, previews,
#   modelling and GLB I/O without optional solvers. Opt in separately from
#   `all` and check unavailable_ops in ops_schema_json() before dispatch.
# weights: `--no-default-features --features weights-only`: mesh core, glTF
#   import/export, auto_weights_glb and transfer_weights_glb (for hlab).
#   Built with its own cargo profile (release-wasm-weights, same settings) so
#   the builds keep separate caches.
# lod: weights plus decimate_glb (`--features weights-lod`), for LOD tiers.
#   Built by `all` too, so the size table shows what decimate costs.
# cloth: `--no-default-features --features cloth-only`: the streaming
#   ClothEngine alone (a garment on moving colliders), for shirt viewers.
# cloth-threads: cloth with the `threads` feature (rayon on Web Workers via
#   wasm-bindgen-rayon). Needs a nightly toolchain with rust-src
#   (NIGHTLY=nightly-YYYY-MM-DD, default `nightly`), and a page served
#   cross-origin isolated (COOP same-origin + COEP require-corp) for
#   SharedArrayBuffer. Experimental: only the timing harness uses it.
# cloth-gpu: cloth plus the `gpu` feature (GpuClothEngine: the cloth on
#   WebGPU through wgpu; web/runtime/meshforge-cloth-gpu.js registers it as
#   the "gpu" cloth backend). Experimental (docs/gpu-cloth.md).
#
# Needs the wasm32-unknown-unknown target and the wasm-bindgen CLI at the
# exact version pinned in crates/meshforge-wasm/Cargo.toml. Runs wasm-opt -Oz
# when it is on PATH (or set WASM_OPT=/path/to/wasm-opt; WASM_OPT=none skips it).
set -euo pipefail
cd "$(dirname "$0")/.."

WHICH=${1:-all}
case "$WHICH" in
  all | full | core | weights | lod | cloth | cloth-threads | cloth-gpu) ;;
  *) echo "usage: $0 [all|full|core|weights|lod|cloth|cloth-threads|cloth-gpu]" >&2; exit 2 ;;
esac

WASM_BINDGEN=${WASM_BINDGEN:-$(command -v wasm-bindgen || echo "${CARGO_HOME:-$HOME/.cargo}/bin/wasm-bindgen")}
want=$(awk '/^name = "wasm-bindgen"$/ {getline; gsub(/version = |"/, ""); print; exit}' Cargo.lock)
have=$("$WASM_BINDGEN" --version | awk '{print $2}')
if [ "$want" != "$have" ]; then
  echo "wasm-bindgen CLI is $have but the crate is $want." >&2
  echo "Install the matching CLI: cargo install wasm-bindgen-cli --version $want" >&2
  exit 1
fi
WASM_OPT=${WASM_OPT:-$(command -v wasm-opt || true)}

# Binaryen 108 (Ubuntu 24.04) caps wasm-bindgen's externref table, so
# even a successful build throws in __wbindgen_init_externref_table.
if [ -n "$WASM_OPT" ] && [ "$WASM_OPT" != none ]; then
  if [[ $("$WASM_OPT" --version) =~ ^wasm-opt[[:space:]]version[[:space:]]108($|[[:space:]]) ]]; then
    echo "wasm-opt 108 breaks module initialization; skipping (use e.g. 123)" >&2
    WASM_OPT=none
  fi
fi

SIZES=()

# build <label> <profile> <out dir> <out name> [cargo feature args...]
# MF_CARGO (default cargo) runs the build: the threads build passes nightly.
# MF_WASM_OPT_LEVEL (default -Oz) is wasm-opt's level: the cloth builds,
# compiled for speed (opt-level 3), pass -O3 so wasm-opt keeps them fast.
build() {
  local label=$1 profile=$2 out=$3 name=$4
  shift 4
  # Building only the cdylib enables fat LTO and shrinks weights packages.
  # full keeps the rlib: with the cdylib alone the file is 0.8 MB smaller but
  # 0.1 MB (5%) larger as brotli, which is what a page downloads, and it starts
  # only 2.5 ms faster. core has the same commands and stays like full; it and
  # the cloth builds were not measured with the cdylib alone.
  local args=(build)
  case "$label" in
    weights|lod) args=(rustc --lib --crate-type cdylib) ;;
  esac
  ${MF_CARGO:-cargo} "${args[@]}" -p meshforge-wasm --target wasm32-unknown-unknown --profile "$profile" "$@"
  mkdir -p "$out"
  # The name section (function names for stack traces and profilers) is 47%
  # of the full build's bytes (2.8 of 5.9 MB in 0.4.0) and 20% of its gzip;
  # error messages do not use it. For profiling, build without these flags.
  "$WASM_BINDGEN" --target web --remove-name-section --remove-producers-section \
    --out-dir "$out" --out-name "$name" \
    "${CARGO_TARGET_DIR:-target}/wasm32-unknown-unknown/$profile/meshforge_wasm.wasm"
  local wasm="$out/${name}_bg.wasm"
  local bindgen
  bindgen=$(wc -c < "$wasm" | tr -d ' ')
  if [ -n "$WASM_OPT" ] && [ "$WASM_OPT" != none ]; then
    "$WASM_OPT" "${MF_WASM_OPT_LEVEL:--Oz}" --strip-debug --strip-producers \
      --enable-bulk-memory --enable-nontrapping-float-to-int --enable-sign-ext \
      --enable-mutable-globals --enable-reference-types --enable-multivalue --enable-threads \
      "$wasm" -o "$wasm.opt"
    mv "$wasm.opt" "$wasm"
  else
    echo "wasm-opt disabled or unavailable; skipped" >&2
  fi
  local raw gz
  raw=$(wc -c < "$wasm" | tr -d ' ')
  gz=$(gzip -9 -c "$wasm" | wc -c | tr -d ' ')
  SIZES+=("$(printf '%-8s %-52s %10s %10s %10s' "$label" "$wasm" "$bindgen" "$raw" "$gz")")
}

if [ "$WHICH" = all ] || [ "$WHICH" = full ]; then
  build full release-wasm web/pkg meshforge_wasm
fi
if [ "$WHICH" = core ]; then
  build core release-wasm web/pkg-core meshforge_core --no-default-features --features core
fi
if [ "$WHICH" = all ] || [ "$WHICH" = weights ]; then
  build weights release-wasm-weights web/pkg-weights meshforge_weights \
    --no-default-features --features weights-only
fi
if [ "$WHICH" = all ] || [ "$WHICH" = lod ]; then
  build lod release-wasm-lod web/pkg-weights-lod meshforge_weights_lod \
    --no-default-features --features weights-lod
fi

if [ "$WHICH" = all ] || [ "$WHICH" = cloth ]; then
  MF_WASM_OPT_LEVEL=-O3 build cloth release-wasm-cloth web/pkg-cloth meshforge_cloth \
    --no-default-features --features cloth-only
fi
if [ "$WHICH" = cloth-gpu ]; then
  build cloth-gpu release-wasm-cloth-gpu web/pkg-cloth-gpu meshforge_cloth_gpu \
    --no-default-features --features cloth-only,gpu
fi
if [ "$WHICH" = cloth-threads ]; then
  # Shared memory for the workers: the std library is rebuilt with atomics
  # and the module links a shared, imported memory with its TLS exports
  # (wasm-bindgen's threads transform needs them). RUSTFLAGS is exported in
  # a subshell so it stays scoped to this build.
  row=$(mktemp)
  (
    export RUSTFLAGS="-C target-feature=+atomics,+bulk-memory,+mutable-globals -C link-arg=--shared-memory -C link-arg=--max-memory=1073741824 -C link-arg=--import-memory -C link-arg=--export=__wasm_init_tls -C link-arg=--export=__tls_size -C link-arg=--export=__tls_align -C link-arg=--export=__tls_base -C link-arg=--export=__heap_base"
    MF_CARGO="cargo +${NIGHTLY:-nightly}"
    MF_WASM_OPT_LEVEL=-O3
    build cloth-mt release-wasm-cloth-mt web/pkg-cloth-threads meshforge_cloth_threads \
      --no-default-features --features threads -Z build-std=panic_abort,std
    echo "${SIZES[-1]}" > "$row"
  )
  SIZES+=("$(cat "$row")")
  rm -f "$row"
fi

echo
printf '%-8s %-52s %10s %10s %10s\n' build file bindgen shipped gzip-9
for s in "${SIZES[@]}"; do echo "$s"; done
