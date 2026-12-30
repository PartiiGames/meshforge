#!/usr/bin/env bash
# Fresh-machine smoke: install the CLI from the packaged crates, then run the
# README quickstart (and the AGENTS.md example, the worked chair of docs/cli.md,
# the README's Rust snippet and the hero scene) verbatim in empty directories.
#
#   scripts/fresh-smoke.sh                 # cargo side
#   NPM_TGZ=dist/npm/meshforge-0.2.0.tgz scripts/fresh-smoke.sh   # also the npx quickstart
#
# Run it on a clean farm job (no --cache). Exits non-zero on the first failure.
set -euo pipefail
# A failing command ends a $(...) too: without this a failing line of the
# README block below would pass.
shopt -s inherit_errexit
cd "$(dirname "$0")/.."
REPO=$(pwd)
W=$(mktemp -d)
echo "work dir $W"

# 1. Package meshforge and meshforge-cli exactly as `cargo publish` would, and
#    install the CLI from the packaged sources. meshforge is not on crates.io
#    yet at this version, so the packaged meshforge is patched in for
#    crates.io's.
cargo package --locked --allow-dirty --no-verify -p meshforge -p meshforge-cli
PKGDIR=${CARGO_TARGET_DIR:-target}/package
VER=$(awk -F'"' '/^version = / {print $2; exit}' Cargo.toml)
mkdir -p "$W/crates"
tar -xzf "$PKGDIR/meshforge-$VER.crate" -C "$W/crates"
tar -xzf "$PKGDIR/meshforge-cli-$VER.crate" -C "$W/crates"
export CARGO_INSTALL_ROOT="$W/root"
cargo install --locked --path "$W/crates/meshforge-cli-$VER" \
  --config "patch.crates-io.meshforge.path=\"$W/crates/meshforge-$VER\""
export PATH="$W/root/bin:$PATH"
command -v meshforge
meshforge --version | grep -q "meshforge $VER"

# Runs the ```sh block between <!-- NAME:start --> and <!-- NAME:end --> of a
# markdown file, line by line as written ('cargo install meshforge-cli' is
# the step above), in a fresh directory.
run_block() {
  local file=$1 name=$2 dir
  dir=$(mktemp -d)
  awk -v s="<!-- $name:start -->" -v e="<!-- $name:end -->" '
    $0 == s {on = 1; next} $0 == e {on = 0} on && !/^```/' "$file" > "$dir/block.sh"
  [ -s "$dir/block.sh" ] || { echo "no $name block in $file"; exit 1; }
  echo "--- $file $name block (in $dir):"
  cat "$dir/block.sh"
  (cd "$dir" && grep -v '^cargo install meshforge-cli' block.sh | bash -euo pipefail -x)
  echo "$dir"
}

# The first ```LANG block after a heading.
first_block() { # <file> <heading> <lang>
  awk -v h="$2" -v l="$3" '
    index($0, h) == 1 {found = 1; next}
    found && $0 == "```" l {on = 1; next}
    on && /^```/ {exit}
    on {print}' "$1"
}

# Runs the first ```sh block after a heading; with a name, the first ```json
# block after it is that file.
run_section() {
  local file=$1 heading=$2 input=${3:-} dir
  dir=$(mktemp -d)
  first_block "$file" "$heading" sh > "$dir/block.sh"
  [ -s "$dir/block.sh" ] || { echo "no sh block after '$heading' in $file"; exit 1; }
  if [ -n "$input" ]; then
    grep -qF "\`$input\`:" "$file" || { echo "$file does not name $input"; exit 1; }
    first_block "$file" "$heading" json > "$dir/$input"
    [ -s "$dir/$input" ] || { echo "no json block after '$heading' in $file"; exit 1; }
  fi
  echo "--- $file '$heading' (in $dir):"
  cat "$dir/block.sh"
  (cd "$dir" && grep -v '^meshforge --version || cargo install' block.sh | bash -euo pipefail -x)
}

# 2. README quickstart, verbatim.
d=$(run_block README.md quickstart | tail -1)
test -s "$d/crate.glb" && test -s "$d/crate.png"
meshforge validate "$d/crate.glb" --text

# 3. The AGENTS.md example, verbatim.
run_section AGENTS.md '## A complete example (shell)'
# SKILL.md has no shell example; its JSON examples are checked by the CLI tests (skill_md_common_ops_are_valid_commands).

# 4. The CLI guide's worked chair (docs/cli.md), verbatim.
run_section docs/cli.md '## Worked example: a chair from a cube' chair.json

# 5. The hero image: docs/img/hero.json through the packaged CLI.
mkdir -p "$REPO/dist/smoke"
d=$(mktemp -d)
cp docs/img/hero.json "$d/"
(cd "$d" && meshforge apply hero.json --session hero.mfs > hero-reply.json \
  && grep -q '"ok":true' hero-reply.json \
  && meshforge preview hero.mfs -o hero.png --size 480 --json > preview.json \
  && cat preview.json && meshforge apply --session hero.mfs -o hero.glb > /dev/null && meshforge validate hero.glb --text)
cp "$d/hero.png" "$d/preview.json" "$d/hero-reply.json" "$REPO/dist/smoke/"

# 6. The README's Rust snippet, as a program against the packaged library.
d=$(mktemp -d)
mkdir -p "$d/src"
cat > "$d/Cargo.toml" <<EOF
[package]
name = "readme-snippet"
version = "0.0.0"
edition = "2021"
publish = false
[dependencies]
meshforge = { path = "$W/crates/meshforge-$VER" }
[workspace]
EOF
{
  echo 'fn main() {'
  awk '/^```rust/ {on = 1; next} on && /^```/ {exit} on {print}' README.md
  echo 'println!("README snippet ok");'
  echo '}'
} | sed 's/^use meshforge::command::Session;$//' | sed '1i use meshforge::command::Session;' > "$d/src/main.rs"
cat "$d/src/main.rs"
(cd "$d" && cargo run --release -q)

# 7. npm: install the packed tarball into an empty project and run the npx quickstart.
if [ -n "${NPM_TGZ:-}" ]; then
  TGZ=$(cd "$(dirname "$NPM_TGZ")" && pwd)/$(basename "$NPM_TGZ")
  d=$(mktemp -d)
  (cd "$d" && npm init -y > /dev/null && npm install --no-audit --no-fund "$TGZ" \
    && npx meshforge --version \
    && npx meshforge apply -e '{"op":"create_primitive","kind":"cube","name":"crate"}' -o crate.glb \
    && npx meshforge preview crate.glb -o crate.png && test -s crate.png \
    && npx meshforge ops --text > /dev/null \
    && node --input-type=module -e "
import meshforge from 'meshforge';
await meshforge.init();
const s = meshforge.session();
const r = s.apply([{op:'create_primitive',kind:'cube',name:'crate'},{op:'bevel',object:'crate',select:{sharper_than_deg:30},width:0.05,segments:3}]);
if (!r.ok) throw new Error(JSON.stringify(r));
const glb = s.exportGlb('crate');
if (!(glb.length > 1000)) throw new Error('glb too small');
console.log('npm library ok', meshforge.version, glb.length, 'bytes');
")
  MF="$d/node_modules/.bin/meshforge" "$REPO/scripts/wasi-cli-smoke.sh"
fi
echo "fresh-smoke: all steps passed"
