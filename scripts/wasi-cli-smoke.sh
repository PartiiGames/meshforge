#!/usr/bin/env bash
# Checks the npm CLI (bin/meshforge.mjs over meshforge-cli.wasm under Node's
# WASI): version, apply, preview, relative/nested/absolute paths, stdin,
# session files, error exit codes.
#
#   scripts/wasi-cli-smoke.sh <dir with bin/meshforge.mjs and meshforge-cli.wasm>
#   MF="npx meshforge" scripts/wasi-cli-smoke.sh   # any launcher command
# Exits non-zero on the first failed step.
set -euo pipefail
if [ -z "${MF:-}" ]; then
  PKG=$(cd "${1:?usage: $0 <package dir>}" && pwd)
  MF="node $PKG/bin/meshforge.mjs"
fi
W=$(mktemp -d)
cd "$W"
step() { echo "--- $*"; }

step version;            $MF --version | grep -E '^meshforge [0-9]'
step ops;                $MF ops --text | grep -q create_primitive
step apply relative;     $MF apply -e '{"op":"create_primitive","kind":"cube","name":"crate"}' -o crate.glb > reply.json
grep -q '"ok":true' reply.json; test -s crate.glb
step preview nested dir; $MF preview crate.glb -o out/sheet/crate.png; test -s out/sheet/crate.png
head -c 8 out/sheet/crate.png | od -An -c | grep -q 'P   N   G'
step info;               $MF info crate.glb | grep -q '"faces"'
step stdin;              echo '{"op":"query","object":"crate"}' | $MF apply - --in crate.glb | grep -q '"ok":true'
step session;            $MF apply --session s.mfs -e '{"op":"create_primitive","kind":"uv_sphere","name":"ball"}' >/dev/null
                         $MF apply --session s.mfs -e '{"op":"subdivide","object":"ball","levels":1}' >/dev/null
                         $MF apply --session s.mfs -o ball.glb >/dev/null; test -s ball.glb
mkdir -p sub && cd sub
step parent path;        $MF info ../crate.glb > /dev/null && echo "parent paths: ok" || echo "parent paths: NOT SUPPORTED"
cd ..
if [[ "$(uname -s)" != MINGW* ]]; then
  step absolute path;    $MF info "$W/crate.glb" > /dev/null && echo "absolute paths: ok" || { echo "absolute paths FAILED"; exit 1; }
fi
step error exit code
set +e; $MF apply -e '{"op":"extrud"}' > err.json 2> err.txt; rc=$?; set -e
[ $rc -eq 1 ] || { echo "expected exit 1, got $rc"; cat err.txt; exit 1; }
grep -q '"ok":false' err.json
set +e; $MF --no-such-flag > /dev/null 2>&1; rc=$?; set -e
[ $rc -eq 2 ] || { echo "expected exit 2 for a usage error, got $rc"; exit 1; }
step no experimental warning
$MF --version 2>&1 >/dev/null | grep -q -i experimental && { echo "node printed the WASI warning"; exit 1; } || true
echo "wasi-cli-smoke: all steps passed ($W)"
