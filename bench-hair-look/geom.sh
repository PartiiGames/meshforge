#!/usr/bin/env bash
# Hair score, geometry part: for every case in geom_cases.json, the same
# input groom goes through `meshforge hair-ops` and Blender's bundled hair
# node groups (blender_hair_ops.py); hair_metrics.py geom compares the two
# results (and reports how far Blender moved from the input, for scale).
#   bash bench-hair-look/geom.sh <out_dir> [meshforge-bin] [blender-bin]
# Exits non-zero on any failed step.
set -u -o pipefail
OUT=${1:?out dir}; MF=${2:-target/release/meshforge}; BL=${3:-$HOME/.cache/blender-bench/blender-5.0.1-linux-x64/blender}
mkdir -p "$OUT"; fail=0
# The metrics need numpy: system Python if it has it, else Blender's own.
if python3 -c "import numpy" 2>/dev/null; then metrics() { python3 bench-hair-look/hair_metrics.py "$@"; }
elif PYTHONPATH=/tmp/flippkg python3 -c "import numpy" 2>/dev/null; then metrics() { PYTHONPATH=/tmp/flippkg python3 bench-hair-look/hair_metrics.py "$@"; }
else metrics() { "$BL" -b --factory-startup --python bench-hair-look/hair_metrics.py -- "$@" > "$OUT/.metrics.log" 2>&1 || { cat "$OUT/.metrics.log"; return 1; }; }; fi
GROOMS=$(python3 -c "import json;print(' '.join(sorted({c['groom'] for c in json.load(open('bench-hair-look/geom_cases.json'))['cases']})))")
$MF hair-look --out-dir "$OUT/in" --grooms "${GROOMS// /,}" --size 16 --azimuths 0 --ss 1 > /dev/null || { echo "FAILED groom export"; exit 2; }
while read -r name groom mode steps; do
  dist=""; [ "$mode" = distribution ] && dist=--distribution
  echo "$steps" > "$OUT/$name.steps.json"
  in="$OUT/in/$groom/groom.bin"
  $MF hair-ops "$in" "$OUT/$name.steps.json" -o "$OUT/$name.mf.mfhc" --json > "$OUT/$name.mf.json" || { echo "FAILED $name meshforge"; fail=1; continue; }
  "$BL" -b --factory-startup --python bench-hair-look/blender_hair_ops.py -- "$in" "$OUT/$name.steps.json" "$OUT/$name.bl.mfhc" --threads "$(nproc)" --guides "$OUT/$name.mf.mfhc.guides.json" > "$OUT/$name.bl.log" 2>&1 || { echo "FAILED $name blender"; grep -E "Error|Traceback" -A3 "$OUT/$name.bl.log" | head; fail=1; continue; }
  metrics geom "$OUT/$name.mf.mfhc" "$OUT/$name.bl.mfhc" $dist --json "$OUT/$name.geom.json" > /dev/null || { echo "FAILED $name metrics"; fail=1; continue; }
  metrics geom "$in" "$OUT/$name.bl.mfhc" --json "$OUT/$name.blmove.json" > /dev/null || true
  # Seeded steps: Blender against itself with another seed (the floor a
  # seeded comparison can reach).
  if [ "$mode" = distribution ]; then
    python3 -c "import json,sys;s=json.load(open(sys.argv[1]));[x.__setitem__('seed',int(x.get('seed',7))+1) for x in s];json.dump(s,open(sys.argv[2],'w'))" "$OUT/$name.steps.json" "$OUT/$name.steps2.json"
    "$BL" -b --factory-startup --python bench-hair-look/blender_hair_ops.py -- "$in" "$OUT/$name.steps2.json" "$OUT/$name.bl2.mfhc" --threads "$(nproc)" --guides "$OUT/$name.mf.mfhc.guides.json" > "$OUT/$name.bl2.log" 2>&1 \
      && metrics geom "$OUT/$name.bl2.mfhc" "$OUT/$name.bl.mfhc" --distribution --json "$OUT/$name.floor.json" > /dev/null \
      && python3 -c "import json,sys;g=json.load(open(sys.argv[1]));print('FLOOR',sys.argv[2],'blender seed+1 vs blender: pass',sum(g['pass'].values()),'/',len(g['pass']),'chamfer',g['chamfer'],'vox',g['voxel_iou'],'curvKS',g['curvature_ks'],'lenKS',g['length_ks'],'tan',g['tangent_mean_deg'])" "$OUT/$name.floor.json" "$name"
  fi
  python3 - "$OUT" "$name" <<'PY'
import json, sys
o, n = sys.argv[1], sys.argv[2]
g = json.load(open(f"{o}/{n}.geom.json")); mv = json.load(open(f"{o}/{n}.blmove.json"))
mf = json.load(open(f"{o}/{n}.mf.json")); bl = json.load(open(f"{o}/{n}.bl.mfhc.json"))
print("GEOM", n, "chamfer", g["chamfer"], "(blender moved", mv["chamfer"], ") haus_p95", g["hausdorff_p95"],
      "tan", g["tangent_mean_deg"], "/", g["tangent_p95_deg"], "paired", g.get("paired"), "lenKS", g["length_ks"], "curvKS", g["curvature_ks"],
      "clump", g["clump_spread"], "vox", g["voxel_iou"], "pass", sum(g["pass"].values()), "/", len(g["pass"]),
      "| mf ms", mf["ms"], "bl ms warm", bl["ms_warm_min"], "speedup", round(bl["ms_warm_min"] / max(mf["ms"], 1e-3), 1))
PY
  [ $? = 0 ] || { echo "FAILED $name summary"; fail=1; }
done < <(python3 -c "import json;[print(c['name'],c['groom'],c.get('compare','points'),json.dumps(c['steps'],separators=(',',':'))) for c in json.load(open('bench-hair-look/geom_cases.json'))['cases']]")
exit $fail
