#!/usr/bin/env bash
# Assembles the browser runtime release folder Partii hosts at
# /_partii/meshforge/<ver>/ (immutable; the bare specifier "meshforge" maps
# to <ver>/meshforge.js in a game's import map).
#
#   scripts/partii-release.sh 0.2.0-rc.1        # -> dist/partii/meshforge/0.2.0-rc.1/
#   SKIP_BUILD=1 scripts/partii-release.sh ...  # reuse web/pkg and web/pkg-weights
#   FORCE=1 scripts/partii-release.sh ...       # overwrite an existing folder
#
# Contents:
#   meshforge.js               the API (full build): import meshforge from "meshforge"
#   meshforge-weights.js       the same API over the weights-only build
#   meshforge-cloth.js         the cloth API over the cloth-only build (import ... from "meshforge-cloth")
#   meshforge-core.js          shared wrapper code (imported by all three; RELEASE stamped with <ver>)
#   meshforge-cloth-core.js    the streaming cloth wrapper (imported by meshforge-core.js)
#   meshforge-worker.js        module worker (meshforge.worker())
#   meshforge_glue.js, meshforge_bg.wasm                  wasm-bindgen glue + wasm (full)
#   meshforge-weights_glue.js, meshforge-weights_bg.wasm  same (weights-only)
#   meshforge-cloth_glue.js, meshforge-cloth_bg.wasm      same (cloth-only)
#   meshforge.d.ts             declare module "meshforge" / "meshforge-weights"
#   LICENSE-MIT, LICENSE-APACHE, NOTICE
#   partii-runtime.md          the runtime guide for Lindii (docs/partii-runtime.md)
#   index.html, app.js, core.js  the three.js preview page (web/), over the same
#                              glue and wasm: open <folder>/index.html. Relative
#                              paths only, so the folder works under any prefix
#                              (partii.games/_partii/meshforge/<ver>/); three.js
#                              0.170.0 comes from cdn.jsdelivr.net (import map)
#   PIN.json                   version, git commit, sha256 + raw/gzip size per file
#   SHA256SUMS                 sha256sum -c format
#
# Nothing is uploaded: hand the folder to partii-backend.
set -euo pipefail
cd "$(dirname "$0")/.."

VER=${1:-}
if ! [[ "$VER" =~ ^[0-9]+\.[0-9]+\.[0-9]+(-(rc|pre|alpha|beta)\.[0-9]+)?$ ]]; then
  echo "usage: $0 <semver>   e.g. 0.2.0-rc.1" >&2
  exit 2
fi
OUT=dist/partii/meshforge/$VER
if [ -e "$OUT" ] && [ -z "${FORCE:-}" ]; then
  echo "$OUT exists; releases are immutable (FORCE=1 to rebuild it locally)" >&2
  exit 1
fi

if [ -z "${SKIP_BUILD:-}" ]; then
  scripts/build-wasm.sh full
  scripts/build-wasm.sh weights
  scripts/build-wasm.sh cloth
fi
node scripts/gen-dts.mjs --check

rm -rf "$OUT"
mkdir -p "$OUT"
cp web/runtime/meshforge.js web/runtime/meshforge-weights.js web/runtime/meshforge-cloth.js \
  web/runtime/meshforge-cloth-core.js web/runtime/meshforge-worker.js web/runtime/meshforge.d.ts "$OUT/"
# The release version, so init() and meshforge.version report it.
sed "s/^const RELEASE = null;\$/const RELEASE = '$VER';/" web/runtime/meshforge-core.js > "$OUT/meshforge-core.js"
grep -q "^const RELEASE = '$VER';\$" "$OUT/meshforge-core.js" || { echo "could not stamp RELEASE in meshforge-core.js" >&2; exit 1; }
# Glue files are renamed; their default wasm URL follows (the wrappers pass
# the URL explicitly anyway).
sed 's/meshforge_wasm_bg\.wasm/meshforge_bg.wasm/' web/pkg/meshforge_wasm.js > "$OUT/meshforge_glue.js"
cp web/pkg/meshforge_wasm_bg.wasm "$OUT/meshforge_bg.wasm"
sed 's/meshforge_weights_bg\.wasm/meshforge-weights_bg.wasm/' web/pkg-weights/meshforge_weights.js > "$OUT/meshforge-weights_glue.js"
cp web/pkg-weights/meshforge_weights_bg.wasm "$OUT/meshforge-weights_bg.wasm"
sed 's/meshforge_cloth_bg\.wasm/meshforge-cloth_bg.wasm/' web/pkg-cloth/meshforge_cloth.js > "$OUT/meshforge-cloth_glue.js"
cp web/pkg-cloth/meshforge_cloth_bg.wasm "$OUT/meshforge-cloth_bg.wasm"
cp LICENSE-MIT LICENSE-APACHE NOTICE docs/partii-runtime.md "$OUT/"
# The preview page, pointed at the release's glue (same wasm, no second copy).
cp web/index.html web/core.js "$OUT/"
sed "s#from './pkg/meshforge_wasm.js'#from './meshforge_glue.js'#" web/app.js > "$OUT/app.js"
grep -q "from './meshforge_glue.js'" "$OUT/app.js" || { echo "could not point app.js at meshforge_glue.js" >&2; exit 1; }
if grep -n -E "(src|href)=\"/|from '/|import\('/" "$OUT/index.html" "$OUT/app.js" "$OUT/core.js"; then
  echo "absolute paths in the preview page; it must work under any prefix" >&2; exit 1
fi

COMMIT=$(git rev-parse HEAD)
DIRTY=$(git status --porcelain --untracked-files=no | head -1)
CRATE=$(awk -F'"' '/^version = / {print $2; exit}' Cargo.toml)
node - "$OUT" "$VER" "$COMMIT" "${DIRTY:+dirty}" "$CRATE" <<'EOF'
const [out, version, commit, dirty, crate] = process.argv.slice(2);
const fs = require('node:fs');
const crypto = require('node:crypto');
const zlib = require('node:zlib');
const files = {};
let sums = '';
for (const f of fs.readdirSync(out).sort()) {
  const b = fs.readFileSync(`${out}/${f}`);
  const sha256 = crypto.createHash('sha256').update(b).digest('hex');
  files[f] = { sha256, bytes: b.length, gzip_bytes: zlib.gzipSync(b, { level: 9 }).length };
  sums += `${sha256}  ${f}\n`;
}
const pin = {
  name: 'meshforge',
  version,
  crate_version: crate,
  git_commit: commit,
  git_dirty: dirty === 'dirty',
  license: 'MIT OR Apache-2.0',
  entry: 'meshforge.js',
  entries: { meshforge: 'meshforge.js', 'meshforge-weights': 'meshforge-weights.js', 'meshforge-cloth': 'meshforge-cloth.js' },
  types: 'meshforge.d.ts',
  docs: 'partii-runtime.md',
  files,
};
fs.writeFileSync(`${out}/PIN.json`, JSON.stringify(pin, null, 2) + '\n');
fs.writeFileSync(`${out}/SHA256SUMS`, sums);
console.log(`\n${out}`);
console.log('file'.padEnd(28), 'bytes'.padStart(10), 'gzip-9'.padStart(10));
for (const [f, v] of Object.entries(files)) console.log(f.padEnd(28), String(v.bytes).padStart(10), String(v.gzip_bytes).padStart(10));
EOF
