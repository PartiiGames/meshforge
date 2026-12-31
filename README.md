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

## What is in 0.8.0

| Stable | |
|---|---|
| Command API | JSON in, JSON out; selection by direction, box, topology or tag; undo/redo; named checkpoints; face budgets; errors with a `hint`; brief replies (rounded, news only) by default in the CLI (`--full` for everything); `query` of area, volume and closedness |
| Tags and selectors | built-in face tags on everything generated (`top`, `front`, `side`, `cap`, ...), user tags (`tag` / `untag`), `{"tag":...}` selector, edge selectors (`border`, `between`, `vertical`, `horizontal`, `boundary`, `sharper_than_deg`) |
| Edit ops | extrude, inset, loop cut, bevel (edges and vertices), Catmull-Clark subdivide, mirror, merge by distance, displace, transform (with proportional falloff), `edge_slide`, `vertex_slide`, join, duplicate, rename; `array` (linear, radial, grids); `bisect`, `bridge`, `fill`, `grid_fill`, `dissolve`, `limited_dissolve`, `smooth`, `separate`, `triangulate`, `tris_to_quads`, `symmetrize`, `convex_hull`, `spin`, `screw` |
| Shading | smooth, flat or by angle (`shade_*`), sharp edges, weighted and custom normals, `recalculate_normals`, `flip_normals` |
| Shape keys and animation | `shape_key_*`, `keyframe`, `sample_action`; morph targets and animations in glTF, in and out |
| Placement and fit | `place` (rest on a surface, no corner floating), `align`, `check_contacts` (contact graph; fails a build on floating parts); `shrinkwrap`, `snap_to_surface`, `check_poke_through` |
| Cloth | `cloth_simulate`: fabric presets calibrated against Blender's, pins, static and moving colliders (skinned or rigid), opt-in self-collision, a rendered `look` (thickness, subdivision, smooth shading) exported per frame as glTF morph targets; stiff presets for hats, rest shapes, target surfaces, `untangle`; `garment` (T-shirts and caps sewn from patterns, a dress form); `meshforge.cloth()` streams frames in the browser |
| Materials and bakes | PBR texture maps on materials (`set_material`, `load_image`), vertex colours (`paint_vertex_colors`), procedural textures (`generate_texture`, 20 presets, triplanar), bakes: ambient occlusion, normal and height (high to low), curvature, thickness, lightmaps; optional edge-aware denoise |
| Hair | strands on any mesh (`hair_generate`, `hair_interpolate`), grooming (trim, smooth, straighten, clump, frizz, curl, comb), brushes (`hair_stroke`), texture groom maps, game hair cards (`hair_cards`) and fur shells and fins (`hair_fur`) |
| Assets | `asset`: a whole prop in one call (21 kinds: chair, table, barrel, crate, house, tree, rock, sword, treasure chest, boat, ...), closed parts with UVs, textured materials and part tags |
| Vehicles | `vehicle`: a car, pickup, van, bus, truck, sports car or tractor in one call, from sliders, whose wheels turn about their hubs |
| Animals | `animal`: a dog, cat or fox in one call, from sliders: skinned body, baked coat texture, skeleton with joint roles, idle and walk clips, far version |
| Shapes | primitives (`ico_sphere` and `circle` too); `sweep`, `pipe` / `tube`, `revolve` / `lathe`, `loft`; `helix`, `thread`; `create_text` (3D text in a built-in font, or a TrueType font via `load_font`; CFF fonts are refused) |
| Booleans | union, difference, intersection; exact predicates, watertight output |
| Curves | Bezier, poly and NURBS splines (`curve_create`, `curve_edit`) with tilt and radius per point; `curve_to_mesh` (round or custom profile, taper, caps, filled plates with holes); text on a curve; a mesh bent along a curve (`curve_deform` modifier) |
| Remesh and skin | `remesh`: any mesh as an even, closed grid of quads, overlapping parts as their union; `skin_mesh`: closed tubes around a skeleton of points and edges |
| Modifiers | non-destructive stack: subdivide, mirror, bevel, array, solidify, wireframe, live boolean, live shrinkwrap, simple deform, lattice, wave, curve deform, weld, smooth, cast, live remesh, decimate and skin |
| UVs | unwrap (LSCM + ARAP charts, or fast planar projection; `quality` standard or high) and packing; seams and pins (`mark_seam`, `uv_pin`), `uv_relax`, `uv_stitch`, `uv_align`, texel density (`uv_texel`), UDIM packing (`uv_udim`), lightmap UVs (`uv_lightmap`) |
| Decimate | quadric edge collapse with UV seams, normals, colours and skin weights carried across |
| Scene | parents (`parent`, `add_empty`, `set_transform`, `set_origin`), collections, linked duplicates (`duplicate` with `linked`), `scatter` over a surface, cameras and lights; kept in glTF, in and out |
| Files | glTF 2.0 import and export (.glb, .gltf), STL import (binary, ASCII) and export (binary), OBJ and PLY import and export, 3MF export, `EXT_meshopt_compression` decoding |
| Rigging | `create_skeleton`, `auto_weights` (local by default: weights stay near their bone; `profile:"hlab"` for the 0.3 behaviour), `transfer_weights` and `pose` (bend a rigged object; preview `--pose`, `--skeleton`, `--weights`) as JSON commands (native and wasm); weight editing (`weights_normalize`, `weights_limit`, `weights_clean`, `weights_adjust`, `weights_mirror`, `weights_smooth`, `vertex_group_*`: Blender's vertex-group tools, and rigging a prop to one joint by hand); rig constraints and inverse kinematics (`constraint_add`, baked into an action for glTF by `constraint_bake`); `auto_weights` (bone heat; `AutoWeightsOptions::for_correctives_runtime()` for runtimes that apply corrective shapes), `transfer_weights` (robust weight inpainting) |
| CLI | `apply`, session files, `make` (one recipe to a finished model, a far version, a picture and a check; `--agent` for tools that run it for an AI agent), `check` (is a model ready for a game?), `preview` (4-view PNG with textures; `--style beauty` for showing a model), `info`, `validate`, `ops` (an index; `ops NAME` short: fields, defaults, an example; several names: signatures; `--long` in full, `--all` for everything; also as JSON Schema or a GBNF grammar: `--format json-schema\|gbnf`), `weights`, `transfer` |
| wasm | `meshforge-wasm` (wasm-bindgen) and the ES-module runtime in `web/runtime/` |

**Experimental** (may change without a major version): the `face` and `hair` cargo features of the `meshforge` crate (face refinement, hair cards and their metrics), the hidden `meshforge face-corner-metrics` and `hair-*` subcommands (cargo feature `experimental` of `meshforge-cli`, on by default), and garment fitting. They are not part of the stable API.

What works today and what we are building toward Blender parity: [PARITY.md](PARITY.md).

## Benchmarks against Blender

![meshforge vs headless Blender 5.0.1, speed and memory per op](bench-results/blender-d298a96/board.png)

*Board at d298a96c on 4 vCPU default VMs, 81 cases: not like-for-like with the 568f752 board (37 cases, 16 vCPU), which the public "about 5x" claim comes from. Some bars are edit-mode operations: see the note on [Blender's fixed costs](#board-note).*

Every active case of the harness (81 in `bench-blender/cases.json`), meshforge at d298a96c (main) against headless Blender 5.0.1, on boat.dev **default** VMs (4 vCPU AMD EPYC, 8 GB; three board VMs plus two top-up VMs for rounds and rows the first three could not finish). For every row and round Blender and meshforge run back to back on the same VM, which side runs first alternates per round, 4 threads each side, and each row shows the median of its paired rounds: 8 for 45 rows, 7 for 26, and 1 or 2 for six slow rows (three cloth rows, `bake_ao_terrain_2k` and the two room lightmaps), which were planned at 2 to 4 rounds to fit the VM budget; some were cut by job deadlines (`cloth_tablecloth_20k` to 1) (the count is in every row of [board.md](bench-results/blender-d298a96/board.md)). 1-minute load at the start of timing 0.80 to 0.99 on every VM; CPU steal over the timing 0.005 % to 3.9 %. Speed: faster on 69 of 71 measured cases, geometric mean 7.56x (a second run of 18 edit and UV rows on other VMs brings it to about 7.2x and 67 of 71, and to 5.65x with those rows as JSON commands: see the [note](#board-note), also for the range of the UV rows named below). This board is not like-for-like with the 568f752 board (different VM size and case set); the public headline stays "about 5x faster on average" from 568f752 until both commits are measured on the same VMs. Slower than Blender: `uv_unwrap_pack_high` (0.92x) and `uv_unwrap_pack_4k_below` (0.85x); `uv_unwrap_pack_8k_below` and `uv_unwrap_pack_4k_above` are at 1.06x overall but were under 1x on the top-up VM (0.94x, 0.96x; `uv_unwrap_pack_high` was 0.52x there). Counting only rows whose quality verdict is "match" or "within tolerance" (left out: the four decimate rows and `uv_lightmap_pack_faces`, judged "differs"; the three cloth rows, judged "worse" on strain; the two AO rows, unjudged because their converged reference was not rebuilt; `hair_clump_frizz_200k`, reported; and the nine texture rows, which `tex_quality.py` checks outside these verdicts): 49 of 51, 7.81x. Peak memory: 59 of 70 cases use less, geometric mean 3.45x less. More memory than Blender: the six `uv_unwrap_pack` rows (0.22x to 0.57x), `uv_project_pack` (0.58x), `uv_project_body` (0.44x), `uv_lightmap_pack_faces` (0.37x), `uv_lightmap_pack` (0.59x) and `sweep_pipe_knot` (0.92x). Six rows with a board kind (reference, no Blender equivalent, denoised at matched PSNR) are shown in grey and left out of every tally; `bake_thickness_torus_1k` (no Blender equivalent) is slower, at 0.69x. **Not measured on this board:** `cloth_drape_sphere_40k` (one round did not finish in 2.3 h on a default VM) and the three `hair_cards_bake_50k*` rows (Blender's bake was killed out of memory on the 8 GB VM; earlier runs used 32 GB); with their board kinds (reference, coverage caveat) they would be left out of the tallies anyway. On the 37 cases of the previous board alone: faster on 35, 5.97x (568f752: 32, 5.05x); memory less on 27 of 36, 1.85x (26, 1.62x). The VMs differ (4 vCPU default now, 16 vCPU xlarge then), so the change is not only the code. Added since that board: 44 cases (cloth, UV, hair, bake, glTF round trip, procedural textures; none dropped). Numbers: [board.md](bench-results/blender-d298a96/board.md) (VMs, rounds, added cases), each VM on its own: [VM 1](bench-results/blender-d298a96/board-vm1-bx_rmas644p.md) (7.72x), [VM 2](bench-results/blender-d298a96/board-vm2-bx_qwsgyrwb.md) (8.77x), [top-ups](bench-results/blender-d298a96/board-topup-bx_q4ftszpn-bx_fgn3v46h.md) (7.18x); size and start-up memory: [footprint.md](bench-results/blender-d298a96/footprint.md) (CLI install 68.9x smaller, idle memory 48x less; at 568f752 these were 100.8x and 61x).

| board | cases measured | faster | geometric mean | less memory | memory geometric mean |
|---|---:|---:|---:|---:|---:|
| [d298a96c](bench-results/blender-d298a96/board.md) (default VMs) | 71 (+6 bracketed, 4 not measured) | 69 | 7.56x | 59 of 70 | 3.45x |
| d298a96c, the 37 cases of 568f752 | 37 | 35 | 5.97x | 27 of 36 | 1.85x |
| [568f752](bench-results/blender-568f752/board.md) (xlarge VMs) | 37 | 32 | 5.05x | 26 of 36 | 1.62x |

<a id="board-note"></a>Note: Blender's edit-mode operators carry a fixed cost for the whole mesh. We ran 18 of these rows again (extrude, merge by distance and the UV rows; 3 paired rounds, on other VMs of the same size), with one more Blender call that does the same on a tiny separate patch, so almost nothing.

* **The fixed cost.** That call takes about 40% of Blender's time for `extrude_faces` and `uv_align_rotation`, 34% for `uv_texel_equalise` and at most about 20% for the others. Without it the 7.56x becomes about 7.2x.
* **Other VMs give other times.** With the times of the second run for those 18 rows the average is also about 7.2x, and 67 of 71 rows are faster. UV unwrapping varies most: `uv_unwrap_pack` was 1.1x to 1.2x there (2.15x on the board), and `uv_unwrap_pack_high` (0.58x) and three of the four small `uv_unwrap` rows (0.80x to 0.99x) were slower than Blender.
* **The board times our Rust library.** The same 18 operations sent as JSON commands take longer: with those times the average is 5.65x, and 65 of 71 rows are faster.

The rows on the board stay as they were published. The ratios are what a headless Blender user waits, not a comparison of the algorithms alone. A few very small cases (cube subdivide, small arrays) mostly measure fixed overhead.

Earlier boards (the note above applies to them too): [568f752](bench-results/blender-568f752/board.md) (5.05x, 37 cases, two xlarge VMs), [f2b8bc4](bench-results/blender-f2b8bc4/board.md) (3.32x, 6 rounds on two slower VM hosts, before the allocator change; [regression check](bench-results/blender-f2b8bc4/regression-a82648b.md)) and [a82648b](bench-results/blender-a82648b/board.md) (5.98x, 32 cases, one VM). Boat hosts differ; the board pairs both sides on one VM per row so host speed mostly cancels, but not entirely: on slow hosts freed-page faults cost meshforge more than Blender (whose jemalloc keeps freed pages), which the CLI's allocator setting now addresses (see "Allocator" in [bench-blender/README.md](bench-blender/README.md)).

The table below is from earlier single runs on quiet farm nodes, with the quality measure of each row. The note on [Blender's fixed costs](#board-note) applies here too: rows for edit-mode operations, such as extrude, merge by distance and the UV rows, may include them. UV unwrapping speed varies a lot between machines; the note gives the range.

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
