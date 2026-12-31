#!/usr/bin/env bash
# The release gate: every check a release candidate must pass, in one run.
# Exits non-zero if any step fails (every step runs; the summary lists each).
#
#   scripts/release-check.sh 0.2.0
#
# Steps: the version number everywhere it counts, the generated pages and the
# packed docs, tests, clippy -D warnings (default and CLI without default features),
# the feature matrix, both wasm targets (wasm-bindgen builds + the WASI CLI),
# node tests of the preview page and the runtime, determinism (native vs
# wasm32-wasip1 hashes), the preview page's lighting in headless Chromium
# (Playwright, installed when missing), the npm package (+ WASI CLI smoke), the release
# folder, crate file lists (no hlab data), cargo publish dry runs, licences,
# the CLI's long-session memory (scripts/session-rss.sh) and its size
# (scripts/size-check.sh), the full wasm's size and its largest function
# (scripts/wasm-functions.mjs), and that the npm package holds no machine
# paths, function names or debug info (scripts/release-clean.mjs).
# Not here: the archives of the program (scripts/release-binaries.sh, which
# checks them for machine paths itself) and the README and docs examples with
# the packaged crates (scripts/fresh-smoke.sh).
#
# Farm (Linux x86_64):
#   --needs "rust@1.100.1+target:wasm32-unknown-unknown+target:wasm32-wasip1,node@22"
# The wasm-bindgen CLI is installed with `cargo install` at the pinned version
# when it is missing.
set -uo pipefail
cd "$(dirname "$0")/.."
VER=${1:?usage: $0 <version>}
# `cargo install` puts tools (wasm-bindgen) in $CARGO_HOME/bin.
export PATH="${CARGO_HOME:-$HOME/.cargo}/bin:$PATH"
TD=${CARGO_TARGET_DIR:-target}
LOG=dist/release-check
rm -rf "$LOG" && mkdir -p "$LOG"
RESULTS=()
FAILED=0

step() {
  local name=$1
  shift
  local t0=$SECONDS
  echo "=== $name: $*"
  # A subshell with errexit, outside any `if`, `&&` or `||`: bash ignores
  # `set -e` inside a function run in those contexts (subshells included),
  # so a failing middle command of a step function would pass unnoticed.
  ( set -e; "$@" ) > "$LOG/$name.log" 2>&1
  local rc=$?
  if [ "$rc" -eq 0 ]; then
    RESULTS+=("ok     $name ($((SECONDS - t0)) s)")
  else
    RESULTS+=("FAILED $name ($((SECONDS - t0)) s; $LOG/$name.log)")
    FAILED=1
    tail -40 "$LOG/$name.log"
  fi
}

wasm_bindgen() {
  local want
  want=$(awk '/^name = "wasm-bindgen"$/ {getline; gsub(/version = |"/, ""); print; exit}' Cargo.lock)
  command -v wasm-bindgen >/dev/null && [ "$(wasm-bindgen --version | awk '{print $2}')" = "$want" ] && return 0
  cargo install --locked wasm-bindgen-cli --version "$want"
}

# The version this release is called, where it is written down. (The Homebrew
# formula, site/quickstart.html and the sizes on the site are made from the
# built archives afterwards.)
version_everywhere() {
  set -euo pipefail
  local bad=0
  has() { # <file> <text>: the file has that text
    grep -qF -- "$2" "$1" && return 0
    echo "$1 does not say: $2"; bad=1
  }
  has Cargo.toml "version = \"$VER\""
  for f in crates/meshforge-cli/Cargo.toml crates/meshforge-wasm/Cargo.toml; do has "$f" "version = \"=$VER\""; done
  for f in Cargo.lock bench-weights/Cargo.lock; do
    awk -v v="$VER" '/^name = "meshforge/ {n = $3; getline; if ($3 != "\"" v "\"") {print FILENAME ": " n " is " $3; bad = 1}} END {exit bad}' "$f" || bad=1
  done
  has README.md "## What is in $VER"
  has CHANGELOG.md "## [$VER]"
  has llms.txt "docs/releases/$VER.md"
  has docs/partii-runtime.md "**meshforge $VER**"
  has docs/partii-runtime.md "/_partii/meshforge/$VER/meshforge.js"
  has examples/partii-jam/index.html "/_partii/meshforge/$VER/meshforge.js"
  has scripts/site/md2html.mjs "meshforge $VER."
  [ -s "docs/releases/$VER.md" ] || { echo "docs/releases/$VER.md is missing"; bad=1; }
  # What is written while a release is being made.
  ! grep -nHF -e '(draft' -e '## Maintainer notes' "docs/releases/$VER.md" || bad=1
  return $bad
}

generated_files() {
  set -euo pipefail
  scripts/build-site.sh --check
  scripts/pack-docs.sh --check
}

# Every hash bench-weights prints: the CC0 bodies and all the cases that need no
# file.
det_hashes() {
  set -euo pipefail
  local hashes='^ *\("[a-z0-9_]+/'
  cargo run --release -q --manifest-path bench-weights/Cargo.toml -- --det-hash | grep -E "$hashes" > "$LOG/det-native.txt"
  CARGO_TARGET_DIR="$TD/det-wasm" cargo build --release -q --manifest-path bench-weights/Cargo.toml --target wasm32-wasip1
  node --no-warnings bench-weights/run-wasm.mjs "$TD/det-wasm/wasm32-wasip1/release/bench-weights.wasm" testdata/hlab --det-hash \
    | grep -E "$hashes" > "$LOG/det-wasm.txt"
  for c in cc0/full pose/leg cloth/self modifiers/remesh curves/more; do
    grep -qF "(\"$c\"," "$LOG/det-native.txt" || { echo "no native hash for $c"; exit 1; }
  done
  diff "$LOG/det-native.txt" "$LOG/det-wasm.txt"
  # and both equal the hashes recorded in tests/determinism.rs (native column)
  while read -r line; do
    case=$(echo "$line" | sed -E 's/.*\("([^"]+)", (0x[0-9a-f]+)\).*/\1/')
    hash=$(echo "$line" | sed -E 's/.*\("([^"]+)", (0x[0-9a-f]+)\).*/\2/')
    grep -q "(\"$case\", $hash" crates/meshforge/tests/determinism.rs || { echo "hash for $case ($hash) is not the recorded one"; exit 1; }
  done < "$LOG/det-native.txt"
  echo "determinism: $(wc -l < "$LOG/det-native.txt") hashes equal on native and wasm32-wasip1 and as recorded"
}

package_lists() {
  set -euo pipefail
  for c in meshforge meshforge-cli meshforge-wasm; do
    cargo package --list --allow-dirty -p "$c" > "$LOG/package-$c.txt"
    echo "--- $c ($(wc -l < "$LOG/package-$c.txt") files)"
    cat "$LOG/package-$c.txt"
    if grep -n -i -E 'hlab|testdata|\.glb$|\.blend|human|tests/|\.png$' "$LOG/package-$c.txt"; then
      echo "$c: the package holds test data or hlab files"; exit 1
    fi
  done
}

publish_dry_run() {
  set -euo pipefail
  # All three at once: cargo resolves the local dependency graph (meshforge
  # first) without anything on crates.io yet.
  cargo publish --dry-run --locked -p meshforge -p meshforge-cli -p meshforge-wasm
}

publish_dry_run_single() {
  # The order the maintainer runs, one crate at a time. Until this meshforge
  # is on crates.io the dependents' dry runs cannot resolve it: reported, not failed.
  set -uo pipefail
  cargo publish --dry-run --locked -p meshforge || exit 1
  for c in meshforge-cli meshforge-wasm; do
    if cargo publish --dry-run --locked -p "$c"; then echo "$c: dry run ok"
    else echo "$c: dry run needs meshforge $VER on crates.io first (expected before publish)"; fi
  done
}

npm_install_smoke() (
  # The packed tarball in an empty project: the npx quickstart and the library.
  set -euo pipefail
  local tgz d REPO
  REPO=$(pwd)
  tgz=$(pwd)/dist/npm/meshforge-$VER.tgz
  d=$(mktemp -d)
  cd "$d"
  npm init -y > /dev/null
  npm install --no-audit --no-fund "$tgz"
  npx meshforge --version
  npx meshforge apply -e '{"op":"create_primitive","kind":"cube","name":"crate"}' -o crate.glb
  npx meshforge preview crate.glb -o crate.png
  test -s crate.png
  npx meshforge ops --text > /dev/null
  node --input-type=module -e "
import meshforge from 'meshforge';
await meshforge.init();
const s = meshforge.session();
const r = s.apply([{op:'create_primitive',kind:'cube',name:'crate'},{op:'bevel',object:'crate',select:{sharper_than_deg:30},width:0.05,segments:3}]);
if (!r.ok) throw new Error(JSON.stringify(r));
const glb = s.exportGlb('crate');
if (!(glb.length > 1000)) throw new Error('glb too small');
console.log('npm library ok', meshforge.version, glb.length, 'bytes');
"
  MF="$d/node_modules/.bin/meshforge" "$REPO/scripts/wasi-cli-smoke.sh"
)

lighting() {
  # The preview page in the release folder, in headless Chromium: no face of
  # a cube or a metal sphere renders near-black from any of 14 directions.
  set -euo pipefail
  if ! node -e "require('playwright')" 2>/dev/null; then
    npm i --no-save --no-package-lock --silent playwright@1.57.0
  fi
  if [ "$(id -u)" = 0 ]; then npx playwright install --with-deps chromium
  else
    sudo -n true 2>/dev/null && sudo -n env PATH="$PATH" npx playwright install-deps chromium || true
    npx playwright install chromium
  fi
  node web/runtime/test/lighting-headless.mjs --dir "dist/partii/meshforge/$VER"
}

no_hlab_in_git() {
  set -euo pipefail
  git check-ignore -q testdata/hlab
  if git ls-files | grep -E '^testdata/hlab/|\.blend$|HumanGenerator|human_generator'; then
    echo "tracked hlab / Human Generator files"; exit 1
  fi
  echo "testdata/hlab is ignored; no hlab or Human Generator files are tracked"
}

# Self-collision's per-thread scratch without rayon: the workspace tests
# above build meshforge with rayon on (bench, lab and cli enable it, and
# features merge across the workspace), so its single-threaded path runs
# only here. Fails if the test is not found (0 passed).
cloth_thread_history() {
  local out
  out=$(cargo test --release --locked -p meshforge --lib -- --exact ops::cloth::tests::self_collision_does_not_depend_on_thread_history 2>&1)
  echo "$out"
  grep -qE 'test result: ok\. [1-9][0-9]* passed' <<<"$out"
}

# Long-session memory of the shipped native CLI (its allocator setting on):
# end RSS of a 61-op session against the budget in scripts/session-rss.sh.
# Linux only (it reads /proc); skipped elsewhere.
session_rss() {
  if [ "$(uname -s)" != Linux ]; then echo "session-rss: skipped (Linux only)"; return 0; fi
  cargo build --release --locked -p meshforge-cli
  scripts/session-rss.sh --bin "$TD/release/meshforge" --runs 3
}

# The program's size and what must not be linked into it (Linux x86-64).
program_size() {
  if [ "$(uname -sm)" != "Linux x86_64" ]; then echo "program-size: skipped (Linux x86-64 only)"; return 0; fi
  scripts/size-check.sh
}

# The full browser wasm as it ships, from the size table of the wasm-build step.
MAX_WASM_BYTES=7450000
wasm_size() {
  awk -v max="$MAX_WASM_BYTES" '$1 == "full" && $3 + 0 > 0 { n = $3 }
    END { printf "wasm-size: %d bytes (limit %d)\n", n, max; exit !(n > 0 && n <= max) }' "$LOG/wasm-build.log"
}

# The largest function of the full browser wasm as cargo links it: one huge
# function starts slowly and takes memory, and the size limit above does not
# notice it (scripts/wasm-functions.mjs, which says what to do).
MAX_WASM_FUNCTION=150000
wasm_functions() {
  node scripts/wasm-functions.mjs "$TD/wasm32-unknown-unknown/release-wasm/meshforge_wasm.wasm" --max "$MAX_WASM_FUNCTION"
}

# The CLI's wasm as scripts/npm-package.sh builds it.
wasip1_cli() (
  set -euo pipefail
  . scripts/release-env.sh
  CARGO_PROFILE_RELEASE_WASM_STRIP=symbols \
    cargo build -p meshforge-cli --target wasm32-wasip1 --profile release-wasm --no-default-features --locked
)

# No path of this machine, no function names and no debug info in the npm
# package as it is uploaded.
npm_clean() { node scripts/release-clean.mjs "dist/npm/meshforge-$VER.tgz"; }

# The commit under test: MESHFORGE_SHA when set (a `git archive` source has
# no .git), else git's HEAD.
HEAD_SHA=${MESHFORGE_SHA:-$(git rev-parse HEAD 2>/dev/null || true)}
echo "release-check at ${HEAD_SHA:-unknown (no git; set MESHFORGE_SHA)}"
step no-hlab no_hlab_in_git
step version version_everywhere
step generated-files generated_files
step test cargo test --workspace --release --locked --no-fail-fast
step cloth-no-rayon cloth_thread_history
step clippy cargo clippy --workspace --all-targets --locked -- -D warnings
step clippy-cli-lean cargo clippy -p meshforge-cli --all-targets --no-default-features --locked -- -D warnings
step features scripts/check-features.sh
step wasm-bindgen-cli wasm_bindgen
step wasm-build scripts/build-wasm.sh all
step wasm-functions wasm_functions
step wasm-core scripts/build-wasm.sh core
step wasip1-cli wasip1_cli
step web-tests node --test scripts/test/release-clean.test.mjs web/test/core.test.mjs web/test/wasm-session.test.mjs web/test/wasm-core.test.mjs web/test/cloth.test.mjs
step release-folder env FORCE=1 SKIP_BUILD=1 scripts/partii-release.sh "$VER"
step runtime-tests env MESHFORGE_DIST="dist/partii/meshforge/$VER" node --test web/runtime/test/runtime.test.mjs
step lighting lighting
step determinism det_hashes
step npm env SKIP_BUILD=1 scripts/npm-package.sh "$VER"
step npm-clean npm_clean
step npm-cli-smoke scripts/wasi-cli-smoke.sh dist/npm/meshforge
step npm-install-smoke npm_install_smoke
step package-lists package_lists
step publish-dry-run publish_dry_run
step publish-dry-run-single publish_dry_run_single
step licenses node scripts/licenses.mjs
step session-rss session_rss
step program-size program_size
step wasm-size wasm_size

echo
echo "release-check $VER at ${HEAD_SHA:-unknown}:"
for r in "${RESULTS[@]}"; do echo "  $r"; done
# A step can exit 0 and still print a failure; look for one in every log.
if grep -l -E 'FAILED|panicked at|^error(\[E[0-9]+\])?:|test result: FAILED' "$LOG"/*.log 2>/dev/null | grep -v -E 'publish-dry-run-single'; then
  echo "failure markers in the logs above"
  FAILED=1
fi
du -sh "dist/partii/meshforge/$VER" 2>/dev/null
exit $FAILED
