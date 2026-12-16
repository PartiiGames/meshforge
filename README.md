# meshforge

**Modelling, rigging and mesh editing for Rust, the web and AI agents.**

meshforge is a code-first 3D modelling kernel in pure Rust: a half-edge mesh with edit ops (extrude, inset, loop cut, bevel, subdivide, mirror, merge), exact mesh booleans, a modifier stack, UV unwrap and packing, decimation, automatic skin weights and weight transfer, and glTF 2.0 in and out. It runs on the CPU only (no GPU, no C dependencies), so the same code works natively, in a server, or as wasm in a browser tab. You drive it with small JSON commands ("create a cube", "bevel the sharp edges 0.05", "subtract this cylinder", "export a .glb"), from Rust, JavaScript or the `meshforge` command line, and every command answers with JSON that says what changed, or exactly what was wrong and how to fix it. It was built so that AI agents can make game assets on their own, and it is just as usable by people.

![A chair, a sword and a drilled bracket, rendered by meshforge's own 4-view CPU preview](docs/img/hero.png)

*Rendered by `meshforge preview` from [docs/img/hero.json](docs/img/hero.json): a chair (loop cuts, extrusions, bevel), a sword (extrude, scale, join) and a bracket (bevel, then two exact boolean differences).*

## Quickstart

<!-- quickstart:start -->
```sh
cargo install meshforge-cli                       # installs the `meshforge` binary (pure Rust, no C toolchain needed)
meshforge apply -e '[{"op":"create_primitive","kind":"cube","name":"crate"},{"op":"bevel","object":"crate","select":{"sharper_than_deg":30},"width":0.05,"segments":3}]' -o crate.glb
meshforge preview crate.glb -o crate.png          # 4-view PNG: look before you ship
meshforge info crate.glb --text                   # counts, bounding box, materials
meshforge ops --text                              # every op name; meshforge ops OP [OP...]: fields and defaults, short
```
<!-- quickstart:end -->

<!-- flip each line below to plain text when its channel is live -->
- **npx** (coming soon: the npm package is not published yet): `npx meshforge <cmd>` will run the same CLI with zero install, through WebAssembly, on Linux, macOS and Windows.
- **Homebrew** (macOS and Linux): `brew tap partiigames/tap && brew trust partiigames/tap && brew install meshforge`. Homebrew 7 asks you to trust a third-party tap once before it loads the formula. If Homebrew says your Command Line Tools are outdated, update them in System Settings > Software Update, then run it again.

In Rust, add the library with `cargo add meshforge`:

```rust
use meshforge::command::Session;

let mut s = Session::new();
let reply = s.apply_json(r#"[
  {"op":"create_primitive","kind":"cube","name":"crate"},
  {"op":"bevel","object":"crate","select":{"sharper_than_deg":30},"width":0.05,"segments":3},
  {"op":"export_glb","objects":["crate"]}
]"#);
assert!(reply.contains(r#""ok":true"#));
```

Next: the [CLI guide](docs/cli.md) (a worked chair, session files, previews), the [command API](docs/command-api.md), and the [browser runtime](docs/partii-runtime.md) (three.js, workers, budgets).

## What is in 0.5.0

| Stable | |
|---|---|
| Command API | JSON in, JSON out; selection by direction, box, topology or tag; undo/redo; named checkpoints; face budgets; errors with a `hint`; brief replies (rounded, news only) by default in the CLI (`--full` for everything); `query` of area, volume and closedness |
| Tags and selectors | built-in face tags on everything generated (`top`, `front`, `side`, `cap`, ...), user tags (`tag` / `untag`), `{"tag":...}` selector, edge selectors (`border`, `between`, `vertical`, `horizontal`, `boundary`, `sharper_than_deg`) |
| Edit ops | extrude, inset, loop cut, bevel (edges and vertices), Catmull-Clark subdivide, mirror, merge by distance, displace, transform, join, duplicate, rename; `array` (linear, radial, grids) |
| Placement and fit | `place` (rest on a surface, no corner floating), `align`, `check_contacts` (contact graph; fails a build on floating parts); `shrinkwrap`, `snap_to_surface`, `check_poke_through` |
| Cloth | `cloth_simulate`: fabric presets calibrated against Blender's, pins, static and moving colliders (skinned or rigid), opt-in self-collision, a rendered `look` (thickness, subdivision, smooth shading) exported per frame as glTF morph targets |
| Materials and bakes | PBR texture maps on materials (`set_material`, `load_image`), vertex colours (`paint_vertex_colors`), procedural textures (`generate_texture`, ten presets, triplanar), bakes: ambient occlusion, normal and height (high to low), curvature, thickness, lightmaps; optional edge-aware denoise |
| Hair | strands on any mesh (`hair_generate`, `hair_interpolate`), grooming (trim, smooth, straighten, clump, frizz, curl, comb), brushes (`hair_stroke`), texture groom maps, game hair cards (`hair_cards`) and fur shells and fins (`hair_fur`) |
| Assets | `asset`: a whole prop in one call (16 kinds: chair, table, barrel, crate, house, tree, rock, sword, ...), closed parts with UVs, materials and part tags |
| Shapes | primitives; `sweep`, `pipe` / `tube`, `revolve` / `lathe`, `loft`; `helix`, `thread`; `create_text` (3D text in a built-in font, or a TrueType font via `load_font`; CFF fonts are refused) |
| Booleans | union, difference, intersection; exact predicates, watertight output |
| Modifiers | non-destructive stack: subdivide, mirror, bevel, array, solidify |
| UVs | unwrap (LSCM + ARAP charts, or fast planar projection; `quality` standard or high) and packing; seams and pins (`mark_seam`, `uv_pin`), `uv_relax`, `uv_stitch`, `uv_align`, texel density (`uv_texel`), UDIM packing (`uv_udim`), lightmap UVs (`uv_lightmap`) |
| Decimate | quadric edge collapse with UV seams, normals, colours and skin weights carried across |
| Files | glTF 2.0 import and export (.glb, .gltf), STL import (binary, ASCII) and export (binary), OBJ import, `EXT_meshopt_compression` decoding |
| Rigging | `create_skeleton`, `auto_weights` (local by default: weights stay near their bone; `profile:"hlab"` for the 0.3 behaviour), `transfer_weights` and `pose` (bend a rigged object; preview `--pose`, `--skeleton`, `--weights`) as JSON commands (native and wasm); `auto_weights` (bone heat; `AutoWeightsOptions::for_correctives_runtime()` for runtimes that apply corrective shapes), `transfer_weights` (robust weight inpainting) |
| CLI | `apply`, session files, `preview` (4-view PNG; `--style beauty` for showing a model), `info`, `validate`, `ops` (an index; `ops NAME` short: fields, defaults, an example; several names: signatures; `--long` in full, `--all` for everything; also as JSON Schema or a GBNF grammar: `--format json-schema\|gbnf`), `weights`, `transfer` |
| wasm | `meshforge-wasm` (wasm-bindgen) and the ES-module runtime in `web/runtime/` |

**Experimental** (may change without a major version): the `face` and `hair` cargo features of the `meshforge` crate (face refinement, hair cards and their metrics), the hidden `meshforge face-corner-metrics` and `hair-*` subcommands (cargo feature `experimental` of `meshforge-cli`, on by default), and garment fitting. They are not part of the stable API.

What works today and what we are building toward Blender parity: [PARITY.md](PARITY.md).

## Benchmarks against Blender

![meshforge vs headless Blender 5.0.1, speed and memory per op](bench-results/blender-568f752/board.png)

Every case of the harness, meshforge at 568f752 (main) against headless Blender 5.0.1, on two boat.dev xlarge VMs (16 vCPU, AMD EPYC), 4 paired rounds each: for every row Blender and meshforge run back to back on the same VM, which side runs first alternates per round, 4 threads each side, and each row shows the median of the 8 rounds. 1-minute load at the start of timing 0.90 and 0.88, CPU steal 0. **Speed: faster on 32 of 37 cases, geometric mean 5.05x.** Slower than Blender: `uv_unwrap_pack_high` (0.66x), three of the small `uv_unwrap` rows (0.93x each) and `decimate_10pct_guard` (0.99x). Peak memory (each op's own extra memory, measured in a fresh process per op on each side with the allocator and kernel peak reset first; meshforge with the allocator setting the CLI ships; method in [bench-blender/README.md](bench-blender/README.md)): 26 of 36 cases use less, geometric mean 1.62x less; UV unwrap and project use more. Where meshforge is slower or uses more it is shown in orange. Numbers: [board.md](bench-results/blender-568f752/board.md), each VM on its own: [VM 1](bench-results/blender-568f752/board-vm1-bx_y79at36f.md) (4.84x), [VM 2](bench-results/blender-568f752/board-vm2-bx_wan9qpbs.md) (5.18x); size and start-up memory: [footprint.md](bench-results/blender-568f752/footprint.md) (CLI install 100.8x smaller, idle memory 61x less).

Earlier boards: [f2b8bc4](bench-results/blender-f2b8bc4/board.md) (3.32x, 6 rounds on two slower VM hosts, before the allocator change; [regression check](bench-results/blender-f2b8bc4/regression-a82648b.md)) and [a82648b](bench-results/blender-a82648b/board.md) (5.98x, 32 cases, one VM). Boat hosts differ; the board pairs both sides on one VM per row so host speed mostly cancels, but not entirely: on slow hosts freed-page faults cost meshforge more than Blender (whose jemalloc keeps freed pages), which the CLI's allocator setting now addresses (see "Allocator" in [bench-blender/README.md](bench-blender/README.md)).

The table below is from earlier single runs on quiet farm nodes, with the quality measure of each row.

Same machine, same thread count, headless Blender 5.0.1 (`blender -b`) running our own scripts through its public Python API. Each row's speed and quality come from one farm job (listed per row); the harness, the cases and every raw number are in [bench-blender/README.md](bench-blender/README.md). Speed-up is Blender's median time divided by ours (above 1 = meshforge is faster). Synthetic and CC0 inputs only.

| op | speed-up vs Blender | quality, ours vs Blender | verdict | job, machine |
|---|---:|---|---|---|
| extrude faces (256x256 block) | **53.2x** | Hausdorff 0, normal deviation 0 | match | 48c2ebf1, z13flow |
| Catmull-Clark subdivide (cube L2, L3; sphere L2, L3) | **93.7x, 37.7x, 20.7x, 34.9x** | Hausdorff <= 5.2e-5 % of the diagonal | match | 48c2ebf1, z13flow |
| mirror (x) | **7.4x** | Hausdorff 0 | match | 48c2ebf1, z13flow |
| merge by distance | **16.1x** | identical faces and vertex order | match | 48c2ebf1, z13flow |
| vertex normals | 1.80x | max angle error vs an f64 reference: 7.8e-6° (ours) vs 0.064° (Blender) | within tolerance | 48c2ebf1, z13flow |
| glTF export (1M faces) | **11.0x** | both files reproduce the input exactly | match | 48c2ebf1, z13flow |
| bevel (3 segments) | **3.25x** | Hausdorff 0.001 % (0.17 % of the bevel width), normal max 0.45° | within tolerance | a4dc11f6, z13flow |
| boolean union (vs Blender's Exact solver) | **17.9x** | Hausdorff 4.5e-6 %, both closed, volume Δ 2.4e-9 | match | 48c2ebf1, z13flow |
| boolean difference (vs Exact) | **27.6x** | Hausdorff 2.6e-6 %, both closed, volume Δ 5.0e-9 | match | 48c2ebf1, z13flow |
| UV project + pack (vs Smart UV Project) | **3.74x** | L2 stretch 1.0011 vs 1.0224, max 1.12 vs 1.59, pack 67.9 % vs 56.6 % | within tolerance | 48c2ebf1, z13flow |
| UV unwrap + pack (LSCM + ARAP, vs Smart UV Project) | 0.30x (slower) | L2 stretch 1.0008 vs 1.0224, max 1.04 vs 1.59 | within tolerance | 48c2ebf1, z13flow |
| decimate to 50 %, default (Hausdorff guard) | 1.00x | max error vs input 4.4e-4 % vs 3.2e-4 % (1.37x Blender's) | differs | 0b91ff6f, luzz |
| decimate to 10 %, default (Hausdorff guard) | 0.83x (slower) | max error 0.002 % vs 0.002 % (0.70x Blender's) | differs (mean error) | 0b91ff6f, luzz |
| decimate to 50 %, fast mode (quadric only) | **4.16x** | max error 6.2e-4 % vs 3.2e-4 % (1.94x Blender's) | differs | 0b91ff6f, luzz |
| decimate to 10 %, fast mode | **4.10x** | max error 0.003 % vs 0.002 % (1.20x Blender's) | differs | 0b91ff6f, luzz |
| auto skin weights, weight transfer | not measured against Blender | | | |

Machines: z13flow is an AMD Ryzen AI Max+ 395, luzz an x86_64 Linux farm node; 4 threads on both sides. Where we are slower or worse it is listed: the default decimate runs at about Blender's speed (it bounds every collapse by a measured Hausdorff distance, for LOD tiers), and on the dense, perfectly regular benchmark sphere Blender's collapse is more accurate. On noisier inputs and characters the guard's maximum error is below Blender's (see `decimate-quality` in the bench README).

## For AI agents

meshforge is designed to be driven by a model in a loop. Read [AGENTS.md](AGENTS.md) (or [SKILL.md](SKILL.md) as a drop-in skill, and [llms.txt](llms.txt) for the doc index). In short:

1. **Discover**: SKILL.md's "Common ops" covers a typical prop; `meshforge ops` lists every op, `meshforge ops OP1 OP2` gives their fields, types and defaults in one line each (`--long`: in full), and `meshforge ops --all` the whole schema as JSON (`command::schema::ops_schema()` in Rust, `meshforge.schema()` in JS). Do not guess field names; unknown fields are errors.
2. **Act** in small batches: one JSON command or an array, kept in a session file (`--session crate.mfs`) between calls. Select by direction (`{"faces_facing":[0,1,0]}`) or box instead of tracking ids.
3. **Read the reply**: `ok`, `counts`, `stats.bbox`, `selection`, `warnings`. A failed command changes nothing and returns `error.code`, `error.message` and a `hint` that says what to do next.
4. **Look**: `meshforge preview` renders four views to one PNG; back faces are hatched magenta so inside-out parts stand out, and the reply counts them.
5. **Stay in budget**: every command predicts its face count before allocating and fails with `budget_exceeded` instead of running away.
6. **Ship**: `export_glb`, then `meshforge validate file.glb`.

An MCP server (stdio, wrapping the command API and the preview) is planned; until then, agents call the CLI.

## Crates and packages

| package | what | install |
|---|---|---|
| [`meshforge`](crates/meshforge) | the library: mesh core, ops, command API, weights, glTF | `cargo add meshforge` |
| [`meshforge-cli`](crates/meshforge-cli) | the `meshforge` binary | `cargo install meshforge-cli` |
| [`meshforge-wasm`](crates/meshforge-wasm) | wasm-bindgen bindings (command `Session`, preview buffers, weights) | `cargo add meshforge-wasm` |
| npm `meshforge` | the wasm runtime for browsers and node, plus the CLI under WASI | coming soon |

Repository layout: `crates/` (above, plus the unpublished `meshforge-bench` and `meshforge-lab`), `web/` (a three.js preview page: `scripts/build-wasm.sh`, then serve `web/`), `docs/`, `bench-blender/` (the Blender comparison harness: our own scripts; Blender runs as an external program and none of its code is included), `scripts/`, `fuzz/`.

Building from source: `cargo build --release -p meshforge-cli`; `cargo test`; `scripts/check-features.sh` builds every feature set for native and wasm. The browser build needs the `wasm32-unknown-unknown` target and the wasm-bindgen CLI at the version pinned in `crates/meshforge-wasm/Cargo.toml`.

## Clean-room rule

Blender is GPL. Contributors must not copy, port, or read-and-rewrite Blender source. meshforge is written from published papers and permissively licensed libraries; each is cited with its licence in [NOTICE](NOTICE).

## Licence

Dual-licensed under [MIT](LICENSE-MIT) or [Apache-2.0](LICENSE-APACHE), at your option. Third-party notices: [NOTICE](NOTICE).
