#!/usr/bin/env bash
# SPDX-License-Identifier: MIT OR Apache-2.0
# Farm setup + self-test for the agent benchmark (run inside `k2 compute run ... --cache agentbench`):
#   1. builds the meshforge CLI (release) and keeps it as an artifact (out/meshforge),
#   2. installs Blender 5.0.1 into the job cache (sha256-verified official tarball; it is
#      only run as an external program), where per-call Blender jobs find it,
#   3. runs the scorer unit tests and the replay self-test on both surfaces.
# Exits non-zero if any step fails.
set -euo pipefail
cd "$(git rev-parse --show-toplevel)"
: "${K2_JOB_CACHE:?run with --cache}"
mkdir -p out
echo "== build meshforge-cli"
cargo build --release -p meshforge-cli
BIN="${CARGO_TARGET_DIR:-target}/release/meshforge"
cp "$BIN" out/meshforge
sha256sum out/meshforge | tee out/meshforge.sha256
echo "== Blender into the cache"
BLENDER_CACHE="$K2_JOB_CACHE" bash bench-blender/run_farm.sh --fetch-only
BL="$K2_JOB_CACHE/blender-5.0.1-linux-x64/blender"
"$BL" -b --factory-startup --version | head -1
echo "== unit tests"
python3 -m unittest discover -s bench/agent/tests -v
echo "== self-test (replays through tool.py, both surfaces, local Blender)"
python3 bench/agent/selftest.py --meshforge-bin "$BIN" --blender-bin "$BL" --out out/selftest 2>&1 | tee out/selftest.log
tar -czf out/selftest.tgz -C out selftest
echo "SETUP OK"
