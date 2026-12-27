# Dev-only: Blender probes and the remesh rows (untuned build unless PROF=release).
P=${PROF:-loop}; export BLENDER_CACHE="$HOME/.cache/blender-bench"
[ -d "$BLENDER_CACHE" ] || bench-blender/run_farm.sh --fetch-only > /tmp/bf.log 2>&1 || { tail -5 /tmp/bf.log; }
B=$(ls -d $BLENDER_CACHE/blender-*/blender | head -1)
[ -e /tmp/probed ] || { touch /tmp/probed; $B -b --factory-startup --python-exit-code 1 --python .dev/probe.py 2>&1 | grep -E 'PROBE|Error|line'; }
cargo build --profile $P -p meshforge-bench --bin meshforge-bench --bin bench-quality > /tmp/bb.log 2>&1 || { grep -E '^(error|warning)' -A9 /tmp/bb.log | head -80; tail -15 /tmp/bb.log; exit 1; }
for c in ${CASES:-voxel_remesh_50k voxel_remesh_500k voxel_remesh_cube voxel_remesh_project decimate_modifier_10pct skin_creature}; do
  o=/tmp/rows/$c; rm -rf $o; mkdir -p $o
  MESHFORGE_BENCH=$PWD/target/$P/meshforge-bench bench-blender/run_farm.sh --threads 4 --case $c --out-dir $o > $o.log 2>&1 || { echo "CASEFAIL $c"; grep -E "ERROR|Error|error|failed|panicked|Traceback" -A3 $o.log | head -20; }
  python3 - $o $c <<'P'
import json,sys
o,c=sys.argv[1:]
for s in ("meshforge","blender"):
    try:
        d=json.load(open(f"{o}/{s}.json"))["cases"][0]; print("ROW",c,s,d.get("status"),d.get("median_ms"),"ms mem",d.get("mem",{}).get("op_peak_extra_kib"),"KiB",d.get("output_counts"),str(d.get("error"))[:300])
    except Exception as e: print("ROW",c,s,"missing",e)
try:
    q=[x for x in json.load(open(f"{o}/quality.json"))["cases"] if x["name"]==c][0]; print("QUAL",c,q.get("verdict"),q.get("summary"),q.get("notes"),q.get("error"))
except Exception as e: print("QUAL",c,"missing",e)
P
done
