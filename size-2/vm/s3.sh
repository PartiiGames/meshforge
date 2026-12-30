# s3.sh: wire tests of a.patch alone in memory, then shipped sizes (wasm-opt 125) of main, bl (split + fat LTO) and abl. From s2.sh: sizes of remesh-2 and knife, and prototypes (a = lists of fields through visit_map, b = dispatch split, abl = both + fat LTO). Lane W (browser wasm) and lane C (CLI), side by side. Every step prints PASS/FAIL; exit 1 when one failed or did not run.
R=$PWD; OUT=$R/out; mkdir -p $OUT; export RUSTUP_TOOLCHAIN=1.100.1 CARGO_INCREMENTAL=0 CARGO_TERM_COLOR=never; unset CARGO_TARGET_DIR
rustup toolchain install 1.100.1 --profile minimal -t wasm32-unknown-unknown --no-self-update >/tmp/rustup.log 2>&1 || { tail -5 /tmp/rustup.log; exit 2; }
nproc; free -g | sed -n 2p; cat /proc/loadavg
MAIN=3dde8d3ff55ccf14cc0c097d299d81d14f71f85f REMESH=e45b23c793d7e12d091d973bcbba2452a0258fc0 KNIFE=df200e3234d5a41c0c03772d7c77f3bf374e587a K12=f88f2aeb8fbe6296e4f4e0cd5b22edeed1ab2897
git fetch -q origin $MAIN $REMESH $KNIFE $K12 || exit 2
for p in main:$MAIN remesh:$REMESH knife:$KNIFE a:$MAIN bl:$MAIN abl:$MAIN; do git worktree add -q --detach /tmp/w-${p%%:*} ${p#*:} || exit 2; done
for d in a abl; do git -C /tmp/w-$d apply $HOME/vm/a.patch || exit 2; done
for d in bl abl; do python3 $HOME/vm/split_prototype.py /tmp/w-$d/crates/meshforge/src/command || exit 2; done
sed -i 's/^    weights|lod) args/    full|weights|lod) args/' /tmp/w-abl/scripts/build-wasm.sh /tmp/w-bl/scripts/build-wasm.sh; git -C /tmp/w-abl diff --stat | tail -1
mkdir -p /tmp/b && cd /tmp/b && curl -fsSL --retry 3 -o w.tgz https://github.com/wasm-bindgen/wasm-bindgen/releases/download/0.2.122/wasm-bindgen-0.2.122-x86_64-unknown-linux-musl.tar.gz && echo "122a3fe2ea9c6e3e89b50e42dd1a346e499f3f65a54aae0b4eaeb658139d1e0e  w.tgz" | sha256sum -c - && tar xzf w.tgz || exit 2
export WASM_BINDGEN=$(ls /tmp/b/wasm-bindgen*/wasm-bindgen) WASM_OPT=none
( cd /tmp/w-main; cargo fetch --locked >/dev/null 2>&1 )
fail(){ echo "FAIL $1"; grep -E '^error|signal' -A9 $2 | cut -c1-400 | head -30; tail -5 $2; echo $1 >> /tmp/bad; }
fresh(){ grep -qE 'Compiling meshforge v' $2 || { echo "FAIL $1: meshforge was not compiled again"; echo $1 >> /tmp/bad; return 1; }; }
# w NAME TREE [RUSTFLAGS] [ENV=VAL]
w(){ local n=$1 d=/tmp/w-$2 f="${3:-}" t=$SECONDS; shift 3
  ( cd $d; find crates -name '*.rs' -exec touch {} +; env RUSTFLAGS="-C symbol-mangling-version=v0 -C link-arg=-Map=/tmp/wasm.map $f" CARGO_TARGET_DIR=/tmp/tw "$@" scripts/build-wasm.sh full ) > /tmp/$n.log 2>&1 || { fail $n /tmp/$n.log; return; }
  fresh $n /tmp/$n.log || return; local raw=/tmp/tw/wasm32-unknown-unknown/release-wasm/meshforge_wasm.wasm
  python3 $HOME/vm/wasmsize.py $raw 2>$OUT/$n.sect | gzip > $OUT/$n.nm.gz; gzip -c /tmp/wasm.map > $OUT/$n.map.gz; [ $n != w-abl ] || gzip -c $raw > $OUT/$n.wasm.gz
  mkdir -p $R/pk/$n; cp $d/web/pkg/meshforge_wasm* $R/pk/$n/; echo "{\"type\":\"module\"}" > $R/pk/$n/package.json
  echo "PASS WROW $n $(grep -E '^full' /tmp/$n.log | awk '{print $3,$5}') $(cut -d' ' -f3- $OUT/$n.sect) $((SECONDS-t)) s" | tee -a $OUT/table.txt; }
# c NAME TREE [cargo args]
c(){ local n=$1 d=/tmp/w-$2 t=$SECONDS b=/tmp/tc/release/meshforge; shift 2
  ( cd $d; find crates -name '*.rs' -exec touch {} +; RUSTFLAGS="-C symbol-mangling-version=v0" CARGO_TARGET_DIR=/tmp/tc cargo build --release --locked -p meshforge-cli --config 'profile.release.package.meshforge-cli.strip="none"' "$@" ) > /tmp/$n.log 2>&1 || { fail $n /tmp/$n.log; return; }
  fresh $n /tmp/$n.log || return; size -A $b > $OUT/$n.size; nm -S --size-sort $b | gzip > $OUT/$n.nm.gz; strip -s -o /tmp/$n.strip $b; [ $n != c-main ] || { objcopy -O binary -j .rodata $b /tmp/ro && gzip -c /tmp/ro > $OUT/$n.rodata.gz; }
  echo "PASS CROW $n $(stat -c%s /tmp/$n.strip) $(awk '$1~/^\.(text|rodata|eh_frame|eh_frame_hdr|gcc_except_table|data.rel.ro|rela.dyn)$/{printf "%s=%s ",$1,$2}' $OUT/$n.size) $((SECONDS-t)) s" | tee -a $OUT/table.txt; }
( cd /tmp/w-a; CARGO_PROFILE_DEV_DEBUG=0 CARGO_TARGET_DIR=/tmp/tk cargo test --locked -p meshforge --lib -- wire:: ) > /tmp/wire.log 2>&1 && grep -E '^test result: ok. [1-9]' /tmp/wire.log && echo "PASS wire" || { fail wire /tmp/wire.log; grep -E '^test |FAILED' /tmp/wire.log | head -20; grep -A12 "panicked at" /tmp/wire.log | cut -c1-900 | head -60; }
mkdir -p /tmp/bn && ( cd /tmp/bn && npm i -s --no-save --no-package-lock binaryen@125 >/dev/null && ./node_modules/.bin/wasm-opt --version ) || { echo "FAIL binaryen"; exit 1; }
w w-main main ""; w w-bl bl ""; w w-abl abl ""
for n in w-main w-bl w-abl; do i=$R/pk/$n/meshforge_wasm_bg.wasm; mkdir -p $R/pk/$n-opt; cp $R/pk/$n/* $R/pk/$n-opt/
  /tmp/bn/node_modules/.bin/wasm-opt -Oz --strip-debug --strip-producers --enable-bulk-memory --enable-nontrapping-float-to-int --enable-sign-ext --enable-mutable-globals --enable-reference-types --enable-multivalue --enable-threads $i -o $R/pk/$n-opt/meshforge_wasm_bg.wasm || { echo "FAIL opt $n"; echo opt >> /tmp/bad; }
  for k in $n $n-opt; do node -e 'const f=require("fs"),z=require("zlib"),b=f.readFileSync(process.argv[1]);console.log("SIZE",process.argv[2],b.length,"gzip",z.gzipSync(b,{level:9}).length,"brotli",z.brotliCompressSync(b).length)' $R/pk/$k/meshforge_wasm_bg.wasm $k | tee -a $OUT/table.txt; done; done
echo CW > /tmp/lanes
cd $R; echo "load before perf $(cat /proc/loadavg)"
for r in $(seq 1 15); do for n in $(ls pk); do node $HOME/vm/first.mjs $R/pk/$n $n || { echo "FAIL perf $n"; echo perf-$n >> /tmp/bad; break 2; }; done; done > $OUT/perf.jsonl
echo "perf lines $(wc -l < $OUT/perf.jsonl)"; python3 $HOME/vm/first.py $OUT/perf.jsonl
[ "$(sort /tmp/lanes | tr -d '\n')" = CW ] && [ "$(wc -l < $OUT/table.txt)" = 9 ] || { echo "steps missing"; exit 1; }
[ ! -e /tmp/bad ] || { echo "NOT PASSED $(tr '\n' ' ' </tmp/bad)"; exit 1; }; echo ALL PASSED
