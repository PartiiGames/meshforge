#!/usr/bin/env bash
# Builds the npm package `meshforge` (dry run only: npm pack, never publish).
#
#   scripts/npm-package.sh 0.2.0            # -> dist/npm/meshforge/ and dist/npm/meshforge-0.2.0.tgz
#   SKIP_BUILD=1 scripts/npm-package.sh ..  # reuse dist/partii/meshforge/<ver> and the CLI wasm
#
# The package holds:
#   - the library: the browser/node runtime of scripts/partii-release.sh
#     (meshforge.js over the full wasm build, meshforge-weights.js over the
#     weights-only build, meshforge-worker.js, meshforge.d.ts);
#   - the CLI: crates/meshforge-cli built for wasm32-wasip1
#     (--no-default-features: single-threaded, no experimental subcommands),
#     run by bin/meshforge.mjs under Node's built-in WASI, so `npx meshforge`
#     works on Linux, macOS and Windows with no native binary and no download.
#
# Needs: the wasm32-unknown-unknown and wasm32-wasip1 targets, the
# wasm-bindgen CLI (see scripts/build-wasm.sh), node >= 20 and npm.
set -euo pipefail
cd "$(dirname "$0")/.."

VER=${1:-}
if ! [[ "$VER" =~ ^[0-9]+\.[0-9]+\.[0-9]+(-(rc|pre|alpha|beta)\.[0-9]+)?$ ]]; then
  echo "usage: $0 <semver>   e.g. 0.2.0" >&2
  exit 2
fi
CRATE=$(awk -F'"' '/^version = / {print $2; exit}' Cargo.toml)
REL=dist/partii/meshforge/$VER
OUT=dist/npm/meshforge
TARGET_DIR=${CARGO_TARGET_DIR:-target}
CLI_WASM=$TARGET_DIR/wasm32-wasip1/release-wasm/meshforge.wasm

if [ -z "${SKIP_BUILD:-}" ]; then
  FORCE=1 scripts/partii-release.sh "$VER"
  # strip: drops the wasm name section (function names; not used by error
  # messages), as scripts/build-wasm.sh does for the library builds.
  CARGO_PROFILE_RELEASE_WASM_STRIP=symbols \
    cargo build -p meshforge-cli --target wasm32-wasip1 --profile release-wasm --no-default-features
fi
[ -d "$REL" ] || { echo "missing $REL (run scripts/partii-release.sh $VER)" >&2; exit 1; }
[ -f "$CLI_WASM" ] || { echo "missing $CLI_WASM" >&2; exit 1; }

rm -rf "$OUT"
mkdir -p "$OUT/bin"
for f in meshforge.js meshforge-weights.js meshforge-cloth.js meshforge-core.js meshforge-cloth-core.js meshforge-worker.js \
  meshforge_glue.js meshforge_bg.wasm meshforge-weights_glue.js meshforge-weights_bg.wasm \
  meshforge-cloth_glue.js meshforge-cloth_bg.wasm \
  meshforge.d.ts LICENSE-MIT LICENSE-APACHE NOTICE; do
  cp "$REL/$f" "$OUT/$f"
done
cp "$CLI_WASM" "$OUT/meshforge-cli.wasm"
if [ -n "${WASM_OPT:-$(command -v wasm-opt || true)}" ] && [ "${WASM_OPT:-}" != none ]; then
  "${WASM_OPT:-wasm-opt}" -Oz --strip-debug --strip-producers --enable-bulk-memory \
    --enable-nontrapping-float-to-int --enable-sign-ext --enable-mutable-globals \
    "$OUT/meshforge-cli.wasm" -o "$OUT/meshforge-cli.wasm.opt"
  mv "$OUT/meshforge-cli.wasm.opt" "$OUT/meshforge-cli.wasm"
fi
cp npm/bin/meshforge.mjs "$OUT/bin/"
chmod +x "$OUT/bin/meshforge.mjs"
cp npm/README.md "$OUT/README.md"
cp AGENTS.md "$OUT/AGENTS.md"
# package.json with the version filled in
node -e '
const fs = require("node:fs");
const [src, dst, ver] = process.argv.slice(1);
const p = JSON.parse(fs.readFileSync(src, "utf8"));
p.version = ver;
fs.writeFileSync(dst, JSON.stringify(p, null, 2) + "\n");
' npm/package.json "$OUT/package.json" "$VER"

# Every file package.json lists must exist, and nothing else may ship.
node -e '
const fs = require("node:fs");
const dir = process.argv[1];
const p = JSON.parse(fs.readFileSync(dir + "/package.json", "utf8"));
const missing = p.files.filter((f) => !fs.existsSync(dir + "/" + f));
if (missing.length) { console.error("missing from the package: " + missing.join(", ")); process.exit(1); }
' "$OUT"

# Smoke the CLI in place before packing.
node "$OUT/bin/meshforge.mjs" --version
node "$OUT/bin/meshforge.mjs" ops --text > /dev/null

(cd "$OUT" && npm pack --dry-run --json > ../pack-dry-run.json)
(cd "$OUT" && npm pack --pack-destination ..)
TGZ=dist/npm/meshforge-$VER.tgz
[ -f "$TGZ" ] || { echo "npm pack did not write $TGZ" >&2; exit 1; }
echo
echo "files in $TGZ:"
node -e '
const j = JSON.parse(require("node:fs").readFileSync(process.argv[1], "utf8"))[0];
for (const f of j.files) console.log(String(f.size).padStart(10), f.path);
console.log(`package ${j.size} bytes packed, ${j.unpackedSize} unpacked, ${j.entryCount} files`);
' dist/npm/pack-dry-run.json
for f in meshforge-cli.wasm meshforge_bg.wasm meshforge-weights_bg.wasm meshforge-cloth_bg.wasm; do
  printf '%-28s raw %10s  gzip-9 %10s\n' "$f" "$(wc -c < "$OUT/$f" | tr -d ' ')" "$(gzip -9 -c "$OUT/$f" | wc -c | tr -d ' ')"
done
echo "crate version $CRATE, npm version $VER"
