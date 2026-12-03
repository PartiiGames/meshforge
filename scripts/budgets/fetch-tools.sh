#!/usr/bin/env bash
# Installs the wasm tools scripts/build-wasm.sh needs, for CI and farm
# jobs: the wasm-bindgen CLI at the version pinned in Cargo.lock (cargo
# install, MIT/Apache-2.0) and binaryen's wasm-opt (release binary,
# Apache-2.0). Build tools only: nothing of them ships in meshforge.
#
#   eval "$(scripts/budgets/fetch-tools.sh)"    # installs, then puts them on PATH
#
# Tools go to $MESHFORGE_TOOLS (default ~/.cache/meshforge-tools) and are
# reused when already there. Prints the export line on stdout; logs on stderr.
set -euo pipefail
cd "$(dirname "$0")/../.."
T=${MESHFORGE_TOOLS:-$HOME/.cache/meshforge-tools}
BINARYEN=${BINARYEN_VERSION:-123}
mkdir -p "$T"
want=$(awk '/^name = "wasm-bindgen"$/ {getline; gsub(/version = |"/, ""); print; exit}' Cargo.lock)
if [ "$("$T/bin/wasm-bindgen" --version 2>/dev/null | awk '{print $2}')" != "$want" ]; then
  echo "fetch-tools: cargo install wasm-bindgen-cli $want" >&2
  cargo install -q --locked --root "$T" wasm-bindgen-cli --version "$want" >&2
fi
if [ ! -x "$T/binaryen-version_$BINARYEN/bin/wasm-opt" ]; then
  echo "fetch-tools: binaryen version_$BINARYEN" >&2
  curl -fsSL "https://github.com/WebAssembly/binaryen/releases/download/version_$BINARYEN/binaryen-version_$BINARYEN-x86_64-linux.tar.gz" |
    tar -xz -C "$T"
fi
"$T/bin/wasm-bindgen" --version >&2
"$T/binaryen-version_$BINARYEN/bin/wasm-opt" --version >&2
echo "export PATH=\"$T/bin:$T/binaryen-version_$BINARYEN/bin:\$PATH\""
