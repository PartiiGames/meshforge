#!/usr/bin/env bash
# GPU cloth timing on a machine with a real GPU (docs/gpu-cloth.md, §6).
# The build and the timed run are separate jobs, so the timed run never
# builds. Headless: compute only (wgpu without winit; no window, no surface).
#
#   build, from the clone root (macq job a):
#     cargo build --release -p meshforge-bench --features gpu --bin gpu-cloth
#   timed run, from the clone root (macq job b):
#     bash scripts/gpu-cloth-mac.sh time <out dir> [note]
#
# CPU (1 and 4 threads) and GPU (one-workgroup and per-phase) run
# interleaved in the same process, 3 rounds, about 2k, 5k, 10k and 40k
# vertices, 32 substeps, transfer included; the bench stops starting runs
# after 14 minutes (--budget-s 840), so the job stays well inside a 20-minute
# cap. On the Mac the "abort if load > 1" check is off (the night load is
# 6-11 from the owner's browser): the load average and the GPU's busy figure
# are recorded at the start and the end instead, and every GPU number
# carries the note (default "browser GPU helper active").
# Exits non-zero if the bench fails or the adapter is software.
set -euo pipefail

out=${1:?}
[ "$out" = time ] && { shift; out=${1:?out dir}; }
note=${2:-browser GPU helper active}
bin=${BIN:-target/release/gpu-cloth}
test -x "$bin"
mkdir -p "$out"

state() {
    {
        echo "== $1 $(date -u +%Y-%m-%dT%H:%M:%SZ)"
        echo "sha: $(git rev-parse HEAD 2>/dev/null || echo '?')"
        echo "uptime: $(uptime)"
        if command -v sysctl >/dev/null; then echo "loadavg: $(sysctl -n vm.loadavg 2>/dev/null || cat /proc/loadavg)"; fi
        if command -v ioreg >/dev/null; then
            ioreg -r -d 1 -c IOAccelerator 2>/dev/null | grep -i -E '"Device Utilization %"|"Renderer Utilization %"|"Tiler Utilization %"' \
                | head -3 | sed 's/^ *//' || echo "gpu busy: not readable"
        fi
    } >> "$out/state.txt"
}

state start
rustc --version > "$out/rustc.txt" 2>/dev/null || true
"$bin" probe > "$out/probe.json"
cat "$out/probe.json"
# Sizes: 45² = 2,116, 71² = 5,184, 100² = 10,201, 200² = 40,401 vertices.
# One-workgroup mode is skipped above 12k vertices (one GPU core).
"$bin" time --sizes 45,71,100,200 --threads 1,4 --modes one,phase \
    --frames 20 --warm 3 --rounds 3 --budget-s 840 --one-max 12000 \
    --ignore-load --gpu-note "$note" \
    > "$out/time.jsonl" 2> "$out/time.log"
state end
grep '"event":"row"' "$out/time.jsonl" || true
grep -q '"event":"end"' "$out/time.jsonl"
cat "$out/state.txt"
