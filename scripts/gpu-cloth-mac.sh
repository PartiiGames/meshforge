#!/usr/bin/env bash
# GPU cloth timing on a machine with a real GPU (docs/gpu-cloth.md), in two
# steps so the timed run does not build:
#
#   scripts/gpu-cloth-mac.sh build <sha> <dir>   # clone the public repo at <sha>, build gpu-cloth
#   scripts/gpu-cloth-mac.sh time <dir>          # probe + timing table (JSON) into <dir>
#
# Headless: compute only, no window or surface. The timed step refuses a
# software adapter and aborts if the 1-minute load average is above 1 at its
# start; it logs the load again at the end. Exits non-zero on any failure.
set -euo pipefail

cmd=${1:?build|time}
case "$cmd" in
build)
    sha=${2:?full sha}
    dir=${3:?out dir}
    mkdir -p "$dir"
    if [ ! -d "$dir/src/.git" ]; then
        git clone --quiet https://github.com/PartiiGames/meshforge "$dir/src"
    fi
    git -C "$dir/src" fetch --quiet origin "$sha"
    git -C "$dir/src" checkout --quiet --detach "$sha"
    test "$(git -C "$dir/src" rev-parse HEAD)" = "$sha"
    rustc --version | tee "$dir/rustc.txt"
    (cd "$dir/src" && CARGO_TARGET_DIR="$dir/target" cargo build --release -p meshforge-bench --features gpu --bin gpu-cloth)
    cp "$dir/target/release/gpu-cloth" "$dir/gpu-cloth"
    echo "built $sha" > "$dir/built.txt"
    ;;
time)
    dir=${2:?out dir}
    bin="$dir/gpu-cloth"
    test -x "$bin"
    "$bin" probe | tee "$dir/probe.json"
    # Sizes: 45² = 2,116, 71² = 5,184, 100² = 10,201, 200² = 40,401 vertices;
    # 32 substeps; CPU on 1 and 4 threads; GPU in both modes.
    "$bin" time --sizes 45,71,100,200 --threads 1,4 --modes one,phase --frames 40 --warm 5 \
        > "$dir/time.json" 2> "$dir/time.log"
    cat "$dir/time.json"
    ;;
*)
    echo "usage: $0 build <sha> <dir> | time <dir>" >&2
    exit 2
    ;;
esac
