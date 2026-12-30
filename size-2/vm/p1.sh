# p1.sh: behaviour of NEW against BASE (native). Tests, pins, every reply and error text byte for byte. Exit 1 when a step failed or did not run.
R=$PWD; OUT=$R/out; mkdir -p $OUT; export RUSTUP_TOOLCHAIN=1.100.1 CARGO_INCREMENTAL=0 CARGO_TERM_COLOR=never CARGO_PROFILE_RELEASE_LTO=off CARGO_PROFILE_RELEASE_CODEGEN_UNITS=64
rustup toolchain install 1.100.1 --profile minimal -c clippy -t wasm32-wasip1 -t wasm32-unknown-unknown --no-self-update >/tmp/rustup.log 2>&1 || exit 2
git fetch -q origin $BASE $NEW && git worktree add -q --detach /tmp/b $BASE && git worktree add -q --detach /tmp/n $NEW || exit 2
s(){ local n=$1 t=$SECONDS; shift; ( set -eo pipefail; "$@" ) > $OUT/$n.log 2>&1; local rc=$?; ! grep -qE '^test .*FAILED|panicked at' $OUT/$n.log || [ $rc != 0 ] || rc=99
  echo "$([ $rc = 0 ] && echo PASS || echo FAIL) $n rc=$rc $((SECONDS-t)) s" | tee -a $OUT/steps.txt; grep -hE '^test result|^SUM|lists, |commands$' $OUT/$n.log | sort | uniq -c | head -12
  [ $rc = 0 ] || { echo $n >> /tmp/bad; grep -E '^error|panicked at|FAILED|DIFF' -A12 $OUT/$n.log | cut -c1-900 | head -60; tail -4 $OUT/$n.log | cut -c1-600; }; }
cli(){ cd /tmp/$1; CARGO_TARGET_DIR=/tmp/tc-$1 cargo build --release --locked -p meshforge-cli; }
clippy(){ cd /tmp/n; CARGO_TARGET_DIR=/tmp/tl cargo clippy --locked -p meshforge -p meshforge-cli --all-features --all-targets -- -D warnings; }
wire(){ cd /tmp/n; CARGO_TARGET_DIR=/tmp/tt cargo test --release --locked -p meshforge --features replay-060 --lib -- --nocapture wire:: ; }
lib(){ cd /tmp/n; CARGO_TARGET_DIR=/tmp/tt cargo test --release --locked -p meshforge --features replay-060 --lib --test lindii --test determinism; }
nor(){ cd /tmp/n; CARGO_TARGET_DIR=/tmp/tt cargo test --release --locked -p meshforge --features rayon --test determinism; }
clit(){ cd /tmp/n; CARGO_TARGET_DIR=/tmp/tc-n cargo test --release --locked -p meshforge-cli; }
wdet(){ cat > /tmp/wasi.cjs <<'JS'
const {WASI}=require('node:wasi'); const root=process.cwd().replace(/\/crates\/.*$/,'')
const wasi=new WASI({version:'preview1',preopens:{[root+'/crates/meshforge/../../testdata/cc0']:root+'/testdata/cc0',[root+'/testdata/cc0']:root+'/testdata/cc0'},args:process.argv.slice(2),env:{MESHFORGE_PRINT_HASHES:'1'}})
wasi.start(new WebAssembly.Instance(new WebAssembly.Module(require('node:fs').readFileSync(process.argv[2])),{wasi_snapshot_preview1:wasi.wasiImport}))
JS
  cd /tmp/n; export CARGO_TARGET_WASM32_WASIP1_RUNNER="node --no-warnings /tmp/wasi.cjs" CARGO_TARGET_DIR=/tmp/tw
  cargo test --release --locked -p meshforge --target wasm32-wasip1 --no-default-features --features command,weights,decimate,uv,png,texgen --test determinism -- --nocapture --test-threads=1 | tee /tmp/wd; ! grep -q 'SKIP determinism' /tmp/wd; }
O=/tmp/tc-b/release/meshforge N=/tmp/tc-n/release/meshforge
texts(){ $O ops --all > /tmp/ops.json; $N ops --all | cmp - /tmp/ops.json; python3 $HOME/vm/schemacorpus.py /tmp/ops.json /tmp/c1 | sed 's/^/SUM /'; : > /tmp/none; python3 $HOME/vm/gencorpus.py /tmp/none /tmp/b /tmp/c2 | sed 's/^/SUM /'; cat /tmp/c1 /tmp/c2 > /tmp/corpus
  local n; for n in b n; do cp -r $HOME/vm/wiredump /tmp/wd-$n; sed -i "s#\"MF\"#\"/tmp/$n/crates/meshforge\"#" /tmp/wd-$n/Cargo.toml; cp /tmp/b/Cargo.lock /tmp/wd-$n/; sed -i 's/{ Command::deserialize(v) }/{ Command::from_json(v) }/' /tmp/wd-$n/src/main.rs; (cd /tmp/wd-$n && CARGO_TARGET_DIR=/tmp/twd-$n cargo build --release); done
  /tmp/twd-b/release/wiredump /tmp/corpus /tmp/dump-b; /tmp/twd-n/release/wiredump /tmp/corpus /tmp/dump-n | sed 's/^/SUM /'; sed -i -E 's/"ms":[0-9.e-]+/"ms":0/g' /tmp/dump-b /tmp/dump-n
  echo "SUM $(wc -l < /tmp/dump-b) lines, $(stat -c%s /tmp/dump-b) bytes"; [ "$(wc -l < /tmp/dump-b)" -gt 50000 ]; cmp /tmp/dump-b /tmp/dump-n || { paste -d'\n' /tmp/dump-b /tmp/dump-n | awk 'NR%2{a=$0;next} a!=$0{print "DIFF line " NR/2 "\n  old " substr(a,1,400) "\n  new " substr($0,1,400); if(++n>9) exit}'; return 1; }; }
replies(){ local i k=0 n; mkdir -p /tmp/L /tmp/ro; python3 - <<'PY'
import json,re
for n,b in enumerate(re.findall(r'```json\n(.*?)```',open('/tmp/b/docs/command-api.md').read(),re.S)):
    v=json.loads(b); json.dump(v if isinstance(v,list) else [v],open(f'/tmp/L/doc-{n}.json','w'))
PY
  python3 $HOME/vm/cases.py /tmp/b /tmp/L; cp /tmp/b/testdata/synth/rig_mannequin.json /tmp/L/; python3 $HOME/vm/every.py /tmp/L
  for i in /tmp/L/*.json; do for n in O N; do rm -rf /tmp/run; mkdir /tmp/run; ( cd /tmp/run; ${!n} apply $i --max-faces 9000000 --max-total-faces 30000000 --session s.mfs -o x.glb > out 2>err ) || true; sed -i -E 's/"ms":[0-9.e-]+/"ms":0/g' /tmp/run/out; ( cd /tmp/run; find . -type f | sort | xargs md5sum ) > /tmp/$n.md5; cp /tmp/run/out /tmp/ro/$(basename $i .json).out; done
    cmp /tmp/O.md5 /tmp/N.md5 || { echo "DIFF $i"; return 1; }; k=$((k+1)); done; echo "SUM $k lists: replies, messages, session files and GLBs equal"; python3 $HOME/vm/covered.py /tmp/ops.json /tmp/ro; }
s cli-old cli b; s cli-new cli n; s wire wire; s texts texts; s replies replies; s lib lib; s det-rayon nor; s cli-tests clit; s det-wasm32 wdet; s clippy clippy
[ "$(wc -l < $OUT/steps.txt)" = 10 ] || { echo "steps missing"; exit 1; }; [ ! -e /tmp/bad ] || { echo "NOT PASSED: $(tr '\n' ' ' </tmp/bad)"; exit 1; }; echo ALL PASSED
