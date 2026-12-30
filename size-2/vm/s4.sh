# s4.sh: point 4. CLI of main as it is (base), with the CLI crate at "s" (s), and as a thin program at opt-level 3 over the same code in a crate at "s" (t). Sizes, equal outputs, paired times.
R=$PWD; OUT=$R/out; mkdir -p $OUT; export RUSTUP_TOOLCHAIN=1.100.1 CARGO_INCREMENTAL=0 CARGO_TERM_COLOR=never; unset CARGO_TARGET_DIR
rustup toolchain install 1.100.1 --profile minimal --no-self-update >/tmp/rustup.log 2>&1 || exit 2
nproc; free -g | sed -n 2p; for d in base t; do git worktree add -q --detach /tmp/w-$d HEAD || exit 2; done
python3 $HOME/vm/cases.py $R /tmp/cs && python3 $HOME/vm/recipes.py /tmp/rx || exit 2; mkdir /tmp/rc; for k in chair barrel house tree car dog c_small c_medium c_textured c_boolean; do cp /tmp/rx/$k.json /tmp/rc/ || exit 2; done
cd /tmp/w-t/crates && cp -r meshforge-cli meshforge-cli-impl && cd meshforge-cli-impl && sed -i 's/^name = "meshforge-cli"/name = "meshforge-cli-impl"/; s/^\[\[bin\]\]/[lib]/; s/^name = "meshforge"$/name = "meshforge_cli_impl"/' Cargo.toml && sed -i 's/^fn main() -> ExitCode/pub fn main() -> ExitCode/' src/main.rs && rm -rf tests || exit 2
cd ../meshforge-cli && printf 'fn main() -> std::process::ExitCode {\n    meshforge_cli_impl::main()\n}\n' > src/main.rs && find src -mindepth 1 ! -name main.rs -delete && python3 - <<'P' || exit 2
s=open('Cargo.toml').read(); a=s.index('[features]'); s=s[:a]+'[features]\ndefault = []\n[dependencies]\nmeshforge-cli-impl = { path = "../meshforge-cli-impl" }\n'; open('Cargo.toml','w').write(s)
p='/tmp/w-t/Cargo.toml'; t=open(p).read().replace('"crates/meshforge-cli",','"crates/meshforge-cli", "crates/meshforge-cli-impl",'); open(p,'w').write(t)
P
b(){ local n=$1 d=$2 t=$SECONDS; shift 2; ( cd /tmp/w-$d; find crates -name '*.rs' -exec touch {} +; RUSTFLAGS="-C symbol-mangling-version=v0" CARGO_TARGET_DIR=/tmp/tc cargo build --release -p meshforge-cli --config 'profile.release.package.meshforge-cli.strip="none"' "$@" ) > /tmp/$n.log 2>&1 && grep -q 'Compiling meshforge v' /tmp/$n.log || { echo "FAIL build $n"; grep -E '^error' -A9 /tmp/$n.log | head -40; tail -5 /tmp/$n.log; return 1; }
  nm -S --size-sort /tmp/tc/release/meshforge | gzip > $OUT/$n.nm.gz; strip -s -o /tmp/$n.bin /tmp/tc/release/meshforge; echo "PASS CROW $n $(stat -c%s /tmp/$n.bin) $((SECONDS-t)) s"; }
b base base --locked || exit 1
b t t --config 'profile.release.package.meshforge-cli-impl.opt-level="s"' && A="t=/tmp/t.bin" || { echo "arm t left out"; A=; bad=1; }
b s base --locked --config 'profile.release.package.meshforge-cli.opt-level="s"' || exit 1
cd /tmp; T1=1500 T2=420 python3 $HOME/vm/t4.py /tmp/cs /tmp/rc $OUT base=/tmp/base.bin s=/tmp/s.bin $A || bad=1
[ -z "${bad:-}" ] || { echo "NOT PASSED"; exit 1; }; echo ALL PASSED
