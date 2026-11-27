#!/usr/bin/env bash
# Builds crates/meshforge-wasm into web/pkg (ES module + .wasm) for the preview
# page and for node. Needs the wasm32-unknown-unknown target and the
# wasm-bindgen CLI at the exact version pinned in crates/meshforge-wasm/Cargo.toml.
# Runs wasm-opt -Oz when it is on PATH (or set WASM_OPT=/path/to/wasm-opt;
# WASM_OPT=none skips it).
set -euo pipefail
cd "$(dirname "$0")/.."

OUT=web/pkg
PROFILE=release-wasm
WASM_BINDGEN=${WASM_BINDGEN:-$(command -v wasm-bindgen || echo "$HOME/.cargo/bin/wasm-bindgen")}

want=$(awk '/^name = "wasm-bindgen"$/ {getline; gsub(/version = |"/, ""); print; exit}' Cargo.lock)
have=$("$WASM_BINDGEN" --version | awk '{print $2}')
if [ "$want" != "$have" ]; then
  echo "wasm-bindgen CLI is $have but the crate is $want." >&2
  echo "Install the matching CLI: cargo install wasm-bindgen-cli --version $want" >&2
  exit 1
fi

cargo build -p meshforge-wasm --target wasm32-unknown-unknown --profile "$PROFILE"
mkdir -p "$OUT"
"$WASM_BINDGEN" --target web --out-dir "$OUT" \
  "target/wasm32-unknown-unknown/$PROFILE/meshforge_wasm.wasm"

WASM="$OUT/meshforge_wasm_bg.wasm"
raw_before=$(wc -c < "$WASM" | tr -d ' ')
WASM_OPT=${WASM_OPT:-$(command -v wasm-opt || true)}
if [ -n "$WASM_OPT" ] && [ "$WASM_OPT" != none ]; then
  "$WASM_OPT" -Oz --strip-debug --strip-producers \
    --enable-bulk-memory --enable-nontrapping-float-to-int --enable-sign-ext \
    --enable-mutable-globals --enable-reference-types --enable-multivalue \
    "$WASM" -o "$WASM.opt"
  mv "$WASM.opt" "$WASM"
  echo "wasm-opt: $raw_before -> $(wc -c < "$WASM" | tr -d ' ') bytes"
else
  echo "wasm-opt not found; skipped"
fi

raw=$(wc -c < "$WASM" | tr -d ' ')
gz=$(gzip -9 -c "$WASM" | wc -c | tr -d ' ')
echo "meshforge_wasm_bg.wasm: $raw bytes raw, $gz bytes gzip -9"
