# Start-up and memory budgets

meshforge runs inside games (Lindii's, in the browser) and on small
machines, so its download size, start-up time and memory are budgeted like
its speed. `scripts/budgets.sh` measures them and fails if any breaks the
limits in `budgets.toml`. Run it every release and in CI
(`scripts/check-features.sh --budgets` runs it after the feature matrix).

## Table

TABLE

Limits keep about 20-30% headroom over the current numbers where those are
well under partii-backend's starting suggestion (full wasm <= 1 MB gzip,
init <= 20 ms, native cold start <= 20 ms, peak memory <= 64 MB per prop
and <= 256 MB per body); see "How the budgets were set".

## What is measured

| what | how |
|---|---|
| wasm size | `web/pkg/meshforge_wasm_bg.wasm` (full) and `web/pkg-weights/meshforge_weights_bg.wasm` (weights-only: mesh core, glTF, auto weights, weight transfer; no command API), as `scripts/build-wasm.sh` ships them (wasm-opt -Oz). Raw bytes and `gzip -9`. |
| wasm init | In node: `WebAssembly.compile` of the bytes, wasm-bindgen's `initSync` (instantiate and start), then our init (`new Session()` for the full build, `build_info()` for weights-only). Median of 20 fresh node processes, so nothing is cached between samples. |
| wasm memory, props | The full build applies each prop's command batch (`scripts/budgets/props/*.json`: chair, sword, barrel, house; extrude, loop cut, bevel, inset, displace, boolean, join, UV unwrap, materials) one command at a time through `Session.apply_json`, then `export_glb`, in a process of its own. Recorded: wasm linear memory at the end (it only grows, so it is the high-water mark), the peak V8 heap (`heapUsed` after every call) and the process's peak RSS (node itself included). |
| wasm memory, body | `auto_weights_glb` on the CC0 test body, in both builds. |
| native start-up | `meshforge apply -e '{"op":"create_primitive","kind":"cube"}'`, fork to exit, median of 50 runs after a warm-up (page cache warm); also `meshforge ops`. Cold: the binary's pages are dropped from the page cache (`posix_fadvise(DONTNEED)`, no root needed) before each of 10 runs; shared libraries stay cached, so this is a cold binary, not a cold machine. |
| native peak RSS | `ru_maxrss` from `wait4` of each run: start-up, `meshforge apply <prop>.json -o prop.glb` per prop, `meshforge weights body.glb --out ...`. |

**The body** is the CC0 MakeHuman test body that meshforge's public tests
use (`testdata/cc0/makehuman`, `body_full.obj`: 26756 triangles, 88-joint
skeleton), with its base layer (`shorts.obj`, `top.obj`) in the same file,
as the owner's rule for that body requires. `cargo run --release -p meshforge
--example cc0_body_glb -- full out.glb` writes it to a scratch file; it is
never committed or rendered. No hlab data is used.

## Running it

```sh
eval "$(scripts/budgets/fetch-tools.sh)"   # wasm-bindgen CLI (Cargo.lock version) + wasm-opt
scripts/budgets.sh                         # build, measure, check; exit 1 on a breach
BUDGETS_SKIP_BUILD=1 scripts/budgets.sh    # reuse web/pkg*, target/release
```

On the farm (meshforge is public, so any node can clone it):

```sh
k2 compute run --no-source --cpus 4 --mem 8G \
  --needs "rust@1.100.1+target:wasm32-unknown-unknown,node@22" -- bash -c '
  git clone -q --depth 1 https://github.com/PartiiGames/meshforge && cd meshforge &&
  eval "$(scripts/budgets/fetch-tools.sh)" && BUDGETS_NODE=<node> scripts/budgets.sh'
```

Output: `bench-results/budgets-<sha>.json` (every metric with its budget
and status: `ok`, `breach`, `info` or `unbudgeted`; plus node, job and
date) and the markdown table above on stdout. Needs node >= 20, python3 >=
3.11 (tomllib) and gzip.

## Timing on shared nodes

Farm nodes are shared, so timings move with whatever else runs there.
Three rules keep the gate honest without flapping:

* every timing is a **median** (20 fresh processes for wasm init, 50 runs
  for native start-up);
* timings are **gated only on the pinned node class** in `budgets.toml`
  `[timing].nodes` (the node name comes from `BUDGETS_NODE`, else the
  hostname). Elsewhere they are recorded with status `info` and never fail;
* on a gated node a timing fails only above **budget x tolerance**
  (`[timing].tolerance`).

Sizes and memory are deterministic enough to gate on every node.

## How the budgets were set

NOTES
