# p2.sh: the browser build of NEW against BASE: sizes, d.ts, web tests, core build, wasm-opt settings, first/repeated/large jobs in turn. Exit 1 when a step failed or did not run.
R=$PWD; OUT=$R/out; mkdir -p $OUT; export RUSTUP_TOOLCHAIN=1.100.1 CARGO_INCREMENTAL=0 CARGO_TERM_COLOR=never WASM_OPT=none; unset CARGO_TARGET_DIR
rustup toolchain install 1.100.1 --profile minimal -t wasm32-unknown-unknown --no-self-update >/tmp/rustup.log 2>&1 || exit 2
git fetch -q origin $BASE $NEW && git worktree add -q --detach /tmp/w-old $BASE && git worktree add -q --detach /tmp/w-new $NEW || exit 2
mkdir -p /tmp/b /tmp/bn && cd /tmp/b && curl -fsSL --retry 3 -o w.tgz https://github.com/wasm-bindgen/wasm-bindgen/releases/download/0.2.122/wasm-bindgen-0.2.122-x86_64-unknown-linux-musl.tar.gz && echo "122a3fe2ea9c6e3e89b50e42dd1a346e499f3f65a54aae0b4eaeb658139d1e0e  w.tgz" | sha256sum -c - && tar xzf w.tgz || exit 2
export WASM_BINDGEN=$(ls /tmp/b/wasm-bindgen*/wasm-bindgen); cd /tmp/bn && npm i -s --no-save --no-package-lock binaryen@125 >/dev/null && ./node_modules/.bin/wasm-opt --version || exit 2
ok(){ echo "PASS $1"; echo $1 >> /tmp/ok; }; no(){ echo "FAIL $1"; echo $1 >> /tmp/bad; [ ! -f "${2:-}" ] || tail -25 $2 | cut -c1-400; }
b(){ ( cd /tmp/w-$1; CARGO_TARGET_DIR=/tmp/t-$1 scripts/build-wasm.sh $2 ) > $OUT/$1-$2.log 2>&1 && grep -q 'Compiling meshforge v' $OUT/$1-$2.log && { ok build-$1-$2; grep -E "^$2" $OUT/$1-$2.log; } || no build-$1-$2 $OUT/$1-$2.log; }
b new full; b new core; b old full
( cd /tmp/w-new; node scripts/gen-dts.mjs --check && git diff --quiet ) > $OUT/dts.log 2>&1 && ok dts || no dts $OUT/dts.log
( cd /tmp/w-new; node --test web/test/core.test.mjs web/test/wasm-session.test.mjs web/test/wasm-core.test.mjs ) > $OUT/web.log 2>&1 && ! grep -qE '^# skipped [1-9]' $OUT/web.log && ok web-tests || no web-tests $OUT/web.log; grep -E '^# (tests|pass|fail|skipped)' $OUT/web.log | tr '\n' ' '
P=$R/pk; mkdir -p $P/old $P/new; for n in old new; do cp /tmp/w-$n/web/pkg/meshforge_wasm* $P/$n/; echo '{"type":"module"}' > $P/$n/package.json; done
F="--strip-debug --strip-producers --enable-bulk-memory --enable-nontrapping-float-to-int --enable-sign-ext --enable-mutable-globals --enable-reference-types --enable-multivalue --enable-threads"
o(){ local n=$1; shift; cp -r $P/new $P/$n; /tmp/bn/node_modules/.bin/wasm-opt "$@" $F $P/new/meshforge_wasm_bg.wasm -o $P/$n/meshforge_wasm_bg.wasm > $OUT/$n.log 2>&1 && ok opt-$n || no opt-$n $OUT/$n.log; }
o new-Oz -Oz; o new-Oz-noinline -Oz --one-caller-inline-max-function-size=50; o new-O1 -O1
for n in $(ls $P); do node -e 'const f=require("fs"),z=require("zlib"),b=f.readFileSync(process.argv[1]);console.log("SIZE",process.argv[2].padEnd(16),b.length,"gzip",z.gzipSync(b,{level:9}).length,"brotli",z.brotliCompressSync(b).length)' $P/$n/meshforge_wasm_bg.wasm $n; done | tee $OUT/sizes.txt
for i in $(seq 20); do awk '{exit !($1<=1)}' /proc/loadavg && break; sleep 15; done; echo "LOAD start $(cat /proc/loadavg)"; awk '{exit !($1<=1)}' /proc/loadavg || { echo "ABORT load"; exit 1; }
A=($(ls $P)); K=${#A[@]}; for r in $(seq 0 14); do for i in $(seq 0 $((K-1))); do j=$(( r%2 ? (K-1-i+r)%K : (i+r)%K )); n=${A[$j]}; node $HOME/vm/first.mjs $P/$n $n >> $OUT/perf.jsonl || { no perf-$n; break 2; }; [ $r -gt 6 ] || node $HOME/vm/large.mjs $P/$n $n >> $OUT/large.jsonl || { no large-$n; break 2; }; done; done
echo "LOAD end $(cat /proc/loadavg)"; python3 $HOME/vm/first.py $OUT/perf.jsonl; python3 - $OUT/perf.jsonl $OUT/large.jsonl <<'PY'
import json,sys,statistics as S,random
for f,ks in ((sys.argv[1],['first_small','first_medium','warm_small','warm_medium','rss']),(sys.argv[2],['large','rss'])):
    R={}
    for l in open(f): d=json.loads(l); R.setdefault(d['name'],[]).append(d)
    assert len({d['hash'] for v in R.values() for d in v})==1,'replies differ'
    for n,v in R.items():
        o=[]
        for k in ks:
            q=[a[k]/b[k] for a,b in zip(v,R['old'])]; bs=sorted(S.median(random.choices(q,k=len(q))) for _ in range(1000)); o.append(f'{k} {S.median(d[k] for d in v):.1f} = {S.median(q):.3f}x ({bs[25]:.3f}-{bs[974]:.3f})')
        print('PAIRED',n.ljust(16),len(v),'rounds |',' | '.join(o))
PY
[ $? = 0 ] && ok timing || no timing
[ "$(wc -l < /tmp/ok)" = 9 ] && [ ! -e /tmp/bad ] || { echo "NOT PASSED: $(cat /tmp/bad 2>/dev/null | tr '\n' ' ')"; exit 1; }; echo ALL PASSED
