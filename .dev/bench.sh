# Dev-only: Blender probes and the remesh rows (untuned build unless PROF=release).
QUAD=1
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
if [ -n "$QUAD" ]; then
cargo build --profile $P -p meshforge-bench --bin quad-proto > /tmp/bq.log 2>&1 || { grep -E '^(error|warning)' -A9 /tmp/bq.log | head -80; exit 1; }
python3 - <<'P'
import math
# A lumpy smooth ball (scan-like density, no poles).
n=96; v={};vs=[];fs=[]
def vid(p):
    k=tuple(round(c*1e6) for c in p)
    if k not in v:
        l=math.sqrt(sum(c*c for c in p)); d=[c/l for c in p]
        r=1+.15*math.sin(3*d[0]+1)*math.cos(4*d[1])+.08*math.sin(5*d[2]+2*d[0])
        v[k]=len(vs)+1; vs.append([c*r for c in d])
    return v[k]
for ax in range(3):
    for s in(-1,1):
        for i in range(n):
            for j in range(n):
                q=[]
                for a,b in((0,0),(1,0),(1,1),(0,1)):
                    p=[0,0,0];p[ax]=s;p[(ax+1)%3]=math.tan(((i+a)*2/n-1)*math.pi/4)*s;p[(ax+2)%3]=math.tan(((j+b)*2/n-1)*math.pi/4); q.append(vid(p))
                fs.append(q)
open("/tmp/lumpy.obj","w").write("".join("v %r %r %r\n"%tuple(p) for p in vs)+"".join("f %d %d %d %d\n"%tuple(f) for f in fs))
P
for x in "/tmp/lumpy.obj 5000" "testdata/cc0/makehuman/body_game.obj 5000" "testdata/cc0/makehuman/body_game.obj 12000"; do set -- $x
echo "== $x"; $B -b --factory-startup --python-exit-code 1 --python .dev/qf.py -- $1 $2 /tmp/qf.obj 2>&1 | grep -E 'QFTIME|Error'
timeout 300 target/$P/quad-proto $1 $2 /tmp/q.mfbq --against /tmp/qf.obj 2>&1 | tail -5
done; fi
