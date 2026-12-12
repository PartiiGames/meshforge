#!/usr/bin/env bash
# Cloth truncate rows: our solver only (Blender's meshes come from the
# c99de59 run, judged locally afterwards). Per case, configs:
#   off    self_collision false, truncate false
#   on     self_collision true,  truncate false (main's default at 4437e7a)
#   trunc  self_collision false, truncate true
#   both   self_collision true,  truncate true
# Env: WANT (40-char sha), CASES, CONFIGS, REPEAT (default 3), WARMUP (default 1),
#      THREADS (default 4), NOLOAD=1 skips the load rule (untimed local runs).
set -u
export WANT="${WANT:?}"; T0=$(date +%s)
echo "LOAD script-start $(cat /proc/loadavg)"; uname -a; nproc; grep -m1 "model name" /proc/cpuinfo
export PATH="${CARGO_HOME:-$HOME/.cargo}/bin:$PATH"
test "$(git rev-parse HEAD)" = "$WANT" || { echo "FAILED wrong-head"; exit 2; }
echo "HEAD $(git rev-parse HEAD)"
fail=0
above1() { awk -v l="$1" 'BEGIN{exit !(l>1.0)}'; }
cargo build --release -p meshforge-bench --bins 2>&1 | tail -1
B=${CARGO_TARGET_DIR:-target}/release
[ -x $B/meshforge-bench ] || { echo "FAILED bench-build"; exit 2; }
R=${OUT:-/tmp/trunc}; rm -rf $R; mkdir -p $R
for cfg in ${CONFIGS:-off on trunc both}; do
  case $cfg in
    off) sc=false; tr=false;; on) sc=true; tr=false;; trunc) sc=false; tr=true;; both) sc=true; tr=true;;
    *) echo "FAILED bad config $cfg"; exit 2;;
  esac
  python3 - "$sc" "$tr" "$R/cases-$cfg.json" <<'PY'
import json,sys
sc,tr,out=sys.argv[1]=="true",sys.argv[2]=="true",sys.argv[3]
d=json.load(open("bench-blender/cases.json"))
for c in d["cases"]:
    if c["name"].startswith("cloth_"):
        m=c["op_params"].setdefault("meshforge",{})
        m["self_collision"]=sc; m["truncate"]=tr
json.dump(d,open(out,"w"))
PY
done
for c in $CASES; do
  for cfg in ${CONFIGS:-off on trunc both}; do
    D=$R/$c/$cfg; mkdir -p $D/meshes/meshforge
    if [ "${NOLOAD:-0}" != 1 ]; then
      for i in $(seq 1 90); do read -r l1 _ < /proc/loadavg; above1 "$l1" || break; sleep 10; done
      if above1 "$l1"; then echo "ABORT: 1-min load $l1 > 1 before $c $cfg"; fail=1; continue; fi
    fi
    echo "ROW $c $cfg start load $(cut -d' ' -f1-3 /proc/loadavg) elapsed $(( $(date +%s)-T0 ))s"
    MESHFORGE_BENCH_MEM=${MEM:-1} $B/meshforge-bench --cases $R/cases-$cfg.json --threads ${THREADS:-4} --warmup ${WARMUP:-1} --repeat ${REPEAT:-3} --out $D/meshforge.json --mesh-out $D/meshes/meshforge --case $c > $D/ours.log 2>&1 || { echo "FAILED ours $c $cfg"; tail -5 $D/ours.log; fail=1; continue; }
    echo "ROW $c $cfg end load $(cut -d' ' -f1-3 /proc/loadavg) elapsed $(( $(date +%s)-T0 ))s"
    python3 - $D/meshforge.json $c $cfg <<'PY'
import json,sys
m=json.load(open(sys.argv[1]))['cases'][0]; e=m['extra']; r=e['self_report']; mem=m.get('mem',{})
print('SUMMARY %s %s ms=%.0f times=%s rest=%s last_rms=%.4f p95=%.4f max_strain=%.4f pen=%s peak_extra_kib=%s trunc=%s'%(sys.argv[2],sys.argv[3],m['median_ms'],[round(t) for t in m.get('times_ms',[])],e.get('rest_frame'),e['rms_speed'][-1],r['p95_strain'],r['max_strain'],r['penetrations'],mem.get('op_peak_extra_kib'),json.dumps(e.get('truncate_stats'))))
PY
    grep -h panicked $D/ours.log && fail=1
  done
done
echo "LOAD end $(cat /proc/loadavg) elapsed $(( $(date +%s)-T0 ))s"
git rev-parse HEAD > $R/sha.txt
tar -czf "$PWD/trunc.tgz" -C $(dirname $R) $(basename $R) && echo "ARTIFACT trunc.tgz $(wc -c < "$PWD/trunc.tgz")"
echo "DONE fail=$fail"
exit $fail
