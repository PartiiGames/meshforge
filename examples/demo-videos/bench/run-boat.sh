#!/usr/bin/env bash
# Times the demo machine build: meshforge (native, in process and as the CLI)
# and Blender 5.0.1 headless (bpy, machine_bpy.py), on ONE machine.
# Run from the repo root on a clean VM (boatrun --size xlarge):
#
#   examples/demo-videos/bench/run-boat.sh [RUNS]
#
# Waits (up to 10 min) for the 1-minute load average to be <= 1 before timing
# and aborts otherwise; logs the load again at the end. Prints the results
# between BENCH_JSON_BEGIN / BENCH_JSON_END, and Blender's glb (untimed
# export) as base64 between BLENDER_GLB_BEGIN / BLENDER_GLB_END.
# SPDX-License-Identifier: MIT OR Apache-2.0
set -euo pipefail
RUNS="${1:-15}"
ROOT="$(git rev-parse --show-toplevel)"
B="$ROOT/examples/demo-videos/bench"
W="$(mktemp -d)"
cd "$ROOT"
[ -f "$HOME/.cargo/env" ] && . "$HOME/.cargo/env"

echo "== build" >&2
cargo build --release -q -p meshforge-cli
cargo build --release -q --manifest-path "$B/native/Cargo.toml" --target-dir "$W/t"
MF="$ROOT/target/release/meshforge"
NB="$W/t/release/demo-machine-bench"
echo "== blender" >&2
export BLENDER_CACHE="$HOME/.cache/blender"
bench-blender/run_farm.sh --fetch-only >&2
BL="$BLENDER_CACHE/blender-5.0.1-linux-x64/blender"
"$BL" --version | head -1 >&2
# The CLI takes one batch: every step's commands in one array.
python3 - "$B/machine-steps.json" "$W/all.json" <<'EOF'
import json, sys
steps = json.load(open(sys.argv[1]))
json.dump([c for s in steps for c in s["cmds"]], open(sys.argv[2], "w"))
EOF

load1() { cut -d' ' -f1 /proc/loadavg; }
for i in $(seq 1 60); do
  awk -v l="$(load1)" 'BEGIN{exit !(l <= 1.0)}' && break
  [ "$i" = 60 ] && { echo "load $(load1) still above 1 after 10 min: abort" >&2; exit 3; }
  sleep 10
done
LOAD_START="$(load1)"
echo "== timing (load $LOAD_START)" >&2

now() { date +%s.%N; }
wall() { # wall ms of a command, stdout to a file
  local t0 t1; t0=$(now); "$@" > "$W/last.out" 2>"$W/last.err"; t1=$(now)
  python3 -c "print(($t1-$t0)*1000)"
}

# 1. meshforge in process (fresh Session per run, one warm-up run).
"$NB" "$B/machine-steps.json" "$RUNS" > "$W/native.json"
# 2. meshforge CLI, whole process (start-up + build), and start-up alone.
: > "$W/cli.txt"; : > "$W/cli0.txt"
"$MF" apply "$W/all.json" --brief > /dev/null   # warm the page cache
for i in $(seq 1 "$RUNS"); do
  wall "$MF" apply "$W/all.json" --brief >> "$W/cli.txt"
  grep -Eq '"ok": *true' "$W/last.out" || { cat "$W/last.out" >&2; exit 1; }
  wall "$MF" apply -e '{"op":"query"}' --brief >> "$W/cli0.txt"
done
# 3. Blender: start-up alone (empty script), and the build (in-script time + whole process).
"$BL" -b --factory-startup --python-expr "pass" > /dev/null 2>&1   # warm the page cache
: > "$W/bl0.txt"; : > "$W/bl.txt"; : > "$W/blin.txt"
for i in $(seq 1 "$RUNS"); do
  wall "$BL" -b --factory-startup --python-expr "pass" >> "$W/bl0.txt"
  wall "$BL" -b --factory-startup --python "$B/machine_bpy.py" >> "$W/bl.txt"
  grep '^BLENDER_RESULT ' "$W/last.out" | sed 's/^BLENDER_RESULT //' >> "$W/blin.txt" || { cat "$W/last.out" "$W/last.err" >&2; exit 1; }
done
LOAD_END="$(load1)"
"$BL" -b --factory-startup --python "$B/machine_bpy.py" -- --out "$W/blender.glb" > /dev/null 2>&1

python3 - "$W" "$RUNS" "$LOAD_START" "$LOAD_END" <<'EOF'
import json, statistics as st, sys, subprocess, platform, os
w, runs, l0, l1 = sys.argv[1], int(sys.argv[2]), float(sys.argv[3]), float(sys.argv[4])
num = lambda f: [float(x) for x in open(os.path.join(w, f)).read().split()]
bl_in = [json.loads(l) for l in open(os.path.join(w, "blin.txt")) if l.strip()]
nat = json.load(open(os.path.join(w, "native.json")))
cpu = next((l.split(":", 1)[1].strip() for l in open("/proc/cpuinfo") if l.startswith("model name")), "?")
mem = next((l.split()[1] for l in open("/proc/meminfo") if l.startswith("MemTotal")), "0")
med = lambda v: round(st.median(v), 2)
out = {
  "machine": {"cpu": cpu, "cpus": os.cpu_count(), "mem_gb": round(int(mem) / 1048576, 1), "kernel": platform.release()},
  "runs": runs, "load_start": l0, "load_end": l1,
  "meshforge_in_process_ms": {"median": med(nat["totals_ms"]), "min": round(min(nat["totals_ms"]), 2), "max": round(max(nat["totals_ms"]), 2), "tris": nat["tris"], "steps": nat["steps"]},
  "meshforge_cli_process_ms": {"median": med(num("cli.txt"))},
  "meshforge_cli_startup_ms": {"median": med(num("cli0.txt"))},
  "blender_in_script_ms": {"median": med([r["build_ms"] for r in bl_in]), "min": round(min(r["build_ms"] for r in bl_in), 2), "max": round(max(r["build_ms"] for r in bl_in), 2), "tris": bl_in[0]["tris"],
                           "steps": [{"step": s["step"], "median_ms": med([r["steps"][i]["ms"] for r in bl_in])} for i, s in enumerate(bl_in[0]["steps"])]},
  "blender_process_ms": {"median": med(num("bl.txt"))},
  "blender_startup_ms": {"median": med(num("bl0.txt"))},
  "blender_version": bl_in[0]["version"],
  "meshforge_sha": subprocess.run(["git", "rev-parse", "HEAD"], capture_output=True, text=True).stdout.strip(),
  "threads_note": "meshforge single thread; Blender default threads",
}
print("BENCH_JSON_BEGIN"); print(json.dumps(out, indent=1)); print("BENCH_JSON_END")
EOF
echo "BLENDER_GLB_BEGIN"; base64 -w 0 "$W/blender.glb"; echo; echo "BLENDER_GLB_END"
