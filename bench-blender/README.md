# bench-blender: meshforge vs Blender

This folder measures meshforge against Blender 5.0.1 on a fixed set of mesh operations. Both sides read the same `cases.json`, build the same input meshes, time only the operation, and write results in the same JSON format. `compare.py` turns the two result files into a score-card. The goal is to be at least 2x faster than Blender on every published case.

| File | What it is |
|---|---|
| `cases.json` | The benchmark definition: inputs, op, parameters, expected output counts. |
| `blender_bench.py` | Blender side. Runs inside Blender (`blender -b ... --python`). |
| `run_farm.sh` | Runs inside a `k2 compute run` job on Linux x86_64: fetches and verifies Blender, runs every case, then runs meshforge-bench. |
| `run_mac.sh` | The same on the shared Mac with the installed `Blender.app`, submitted through `macq`. |
| `bench_lib.sh` | Shell helpers shared by both runners. |
| `compare.py` | Reads `blender.json` + `meshforge.json` + `quality.json` and prints a Markdown score-card: every speed row with its quality result. |
| `crates/meshforge-bench/src/bin/bench-quality.rs` | The quality half of every case: compares both sides' result meshes of the same run into `quality.json` (see "Quality check"). |
| `render_clay.py` | Clay render of one cube corner of each `bevel*` case, Blender's result and ours side by side (`bevel.png`, `bevel_s1.png`, ...). |
| `armpit_weights.py` | The demo mannequin's armpit: Blender's automatic weights on the same parts and joints (read back by the test `mannequin_armpit_report` with `MF_ARMPIT_BLENDER`), and Cycles renders of the shirt's upper-arm weight at rest and with the arms raised 150 degrees (the figure stays dressed). |
| `decimate_quality.py` | Blender side of `decimate-quality` (decimation *quality*, not speed; see below). |

## Clean-room note

Blender is GPL. We use it only as an external program:

- These scripts are our own code. They call Blender's public Python API (`bpy`, `bmesh`), which is how any user script drives Blender. They contain no Blender code.
- Nobody working on meshforge may read, copy, port or "read and rewrite" Blender source code. That includes looking at how Blender implements an op to match its output. Match outputs by counts and by documented behaviour, not by reading Blender's code.
- Blender binaries are never committed. `run_farm.sh` downloads the official tarball into a cache outside git (`.cache/` is ignored).

## Running it

### Locally (one case, by hand)

```sh
cd bench-blender
/Applications/Blender.app/Contents/MacOS/Blender -b -t 4 --factory-startup \
  --python blender_bench.py -- --cases cases.json --case extrude_faces \
  --threads 4 --repeat 5 --out /tmp/blender.json
```

`-t 4` sets Blender's thread count; `--threads 4` records the same number in the results (the script warns if the two differ). Leave out `--case` to run every active case in one process; repeat `--case` to pick several. `--out` accumulates: an existing file keeps its other cases and the case you ran is replaced.

Other flags: `--warmup W` (default from `cases.json`), `--impl bmesh` (the alternate Blender path for `extrude_faces`, see below), `--startup-ms a,b,c` (start-up samples measured by the runner), `--list` (print the active case names), `--machine-out FILE` (write machine info and exit).

On the shared Mac, wrap even a one-off in `macq` (see below).

### On the farm

`run_farm.sh` is the command of a `k2 compute run` job. On a Linux x86_64 node it:

1. picks a cache dir: `$BLENDER_CACHE`, else `$K2_JOB_CACHE` (from `--cache NAME`), else `$K2_CACHE_DIR`, else `./.cache`;
2. fetches `blender-5.0.1.sha256` and checks that the line for `blender-5.0.1-linux-x64.tar.xz` matches the sha256 pinned in the script (a mismatch stops the run);
3. downloads `https://download.blender.org/release/Blender5.0/blender-5.0.1-linux-x64.tar.xz`, falling back to the official mirrors (clarkson.edu, nluug.nl), and keeps it only if its sha256 matches;
4. extracts it once into `<cache>/blender-5.0.1-linux-x64/` and writes a `.meshforge-verified` marker, so later jobs on the same cache skip steps 2-4;
5. writes `machine.json`, measures Blender's start-up 3 times, runs each active case in its own Blender process, and writes `blender.json`;
6. runs `target/release/meshforge-bench` with the same cases and threads into `meshforge.json` if the binary exists (or `$MESHFORGE_BENCH`);
7. both sides also write each case's result mesh, untimed, into `meshes/`; `bench-quality` (next to the meshforge-bench binary, or `$BENCH_QUALITY`) compares them into `quality.json`, `render_clay.py` renders the bevel corner into `bevel.png`, and the score-card goes into `scorecard.md`. `meshes/` is deleted afterwards unless `KEEP_MESHES=1`.

Results go to `bench-results/<node>/<YYYY-MM-DD>/` (node = short hostname), with one log per case in `logs/`. One run is one thread count; use `--out-dir` to keep several.

Example job (check flags with `k2 compute run --help`):

```sh
k2 compute run --os linux --arch x86_64 --cache blender --cpus 8 --mem 4G \
  --artifact 'bench-results/**' -- \
  bash -c 'cargo build --release -p meshforge-bench; bench-blender/run_farm.sh --threads 8'
```

Reserve `--cpus` equal to `--threads`. Peak memory measured on the Mac was about 1.3 GB (`gltf_export`), so 4G is plenty. The Blender tarball is 374 MB; keep it in a named cache.

Flags only `run_farm.sh` has: `--fetch-only` (download, verify, extract, check that Blender starts, then stop), `--dry-run` (print the URLs, the pin and the cache dir). Environment: `BLENDER_BASE_URLS` (space-separated release roots, tried in order), `BLENDER_PINNED_SHA256` (set to an empty string to drop the pin; only do that for a different `BLENDER_VERSION`).

If Blender does not start on a node, the script prints the shared libraries `ldd` reports missing.

### On the Mac

`run_mac.sh` uses `/Applications/Blender.app/Contents/MacOS/Blender` (override with `--blender` or `$BLENDER`), always with `-b`, so no window opens. Submit it through macq:

```sh
macq submit --owner meshforge --name blender-bench --kind test \
  --mem 3G --cpus 4 --cap 20m --clean-gate --out bench-results \
  -- bench-blender/run_mac.sh --threads 4
```

Use `--clean-gate` for numbers you will publish; leave it out for a quick check.

### Shared options (both runners)

`--threads T` (farm default `nproc`, Mac default 4), `--repeat R`, `--warmup W`, `--case NAME` (repeatable), `--out-dir DIR`, `--blender PATH`.

Environment `BENCH_ORDER`: `blender-first` (default) or `meshforge-first`, the side that runs first for each case set. Board runs set it per round to alternate it, so neither side always runs first on the machine; the order used is written to `order.txt` in the output directory.

### Score-card

```sh
python3 bench-blender/compare.py bench-results/<node>/<date>        # uses median
python3 bench-blender/compare.py --blender a.json --meshforge b.json --stat min
```

The table has: case, ours ms, Blender ms, speed-up (Blender / ours, bold at 2x or more), output counts match, what the quality check measured, its numbers, its verdict (with notes), node, threads. **No speed number without its quality number:** a case with no `ok` entry in `quality.json` (from the same run) has its times and speed-up printed as "withheld", is left out of the mean, and `compare.py` exits 1. A case whose meshforge result carries `extra.repeated_edits` (`vertex_normals`) gets a second row, `vertex_normals (repeated edits)`: the cached-index time against the same Blender time; it is shown for information and not counted in the mean or the 2x tally. Below it: the geometric-mean speed-up, how many cases reach 2x, and Blender's start-up time (which is not included in any op time). A case whose output counts differ has its speed-up shown in brackets and left out of the mean. It warns if the two files come from different nodes, thread counts or `cases.json` versions.

## The cases

M1 cases are `"status": "active"`. Later phases are listed as `"status": "planned"`; both runners skip them. Converged references (hours of path tracing) are `"status": "reference"`: they run only when named with `--case`.

| case | input | op | Blender API timed |
|---|---|---|---|
| `extrude_faces` | grid n=512 | extrude the 256x256 face block i,j in [128,384) as one region, 0.2 along normals | `bpy.ops.mesh.extrude_region_shrink_fatten` in edit mode (Extrude Faces Along Normals) |
| `subdivide_cc_cube_l2` / `_l3` | cube n=1 | Catmull-Clark, 2 / 3 levels | Subdivision Surface modifier + `bpy.ops.object.modifier_apply` |
| `subdivide_cc_sphere64_l2` / `_l3` | UV sphere 64 x 32 | Catmull-Clark, 2 / 3 levels | same |
| `mirror_x` | grid n=512 spanning x in [0,2] | mirror across x=0, merge seam within 0.001 | Mirror modifier + `bpy.ops.object.modifier_apply` |
| `merge_by_distance` | split grid n=512 (4 verts per face) | merge vertices within 1e-4 | `bmesh.ops.remove_doubles` (what Merge by Distance runs) |
| `vertex_normals` | UV sphere 1024 x 512 | recompute all face + vertex normals | `Mesh.vertex_normals` after a positions change clears the cache |
| `gltf_export` | grid n=1000 (1M faces) | write a .glb | `bpy.ops.export_scene.gltf` (bundled glTF add-on) |
| `uv_unwrap_pack` | UV sphere 256 x 128 | automatic charts, flatten, pack into [0,1]² with margin 0.001 (default quality, `standard`) | `bpy.ops.uv.smart_project` (`--impl angle_based`: `bpy.ops.uv.unwrap` ANGLE_BASED + `bpy.ops.uv.pack_islands`) |
| `uv_unwrap_pack_high` | UV sphere 256 x 128 | the same with `quality: "high"` (least stretch, fewest seams) | the same as `uv_unwrap_pack` |
| `uv_unwrap_pack_8k_below`, `uv_unwrap_pack_8k_above` | UV spheres 127 x 64 (8128 faces) and 129 x 64 (8256 faces) | as `uv_unwrap_pack` (the former patch threshold; both segment on patches now) | the same as `uv_unwrap_pack` |
| `uv_unwrap_pack_4k_below`, `uv_unwrap_pack_4k_above` | UV spheres 63 x 64 (4032 faces) and 65 x 64 (4160 faces) | as `uv_unwrap_pack`, either side of the former 4096-face patch threshold (both segment on patches since perf-uv-smallseg) | the same as `uv_unwrap_pack` |
| `uv_project_pack` | UV sphere 256 x 128 | planar-projection charts (angle limit 66°, area weight 0), pack with margin 0.001 | `bpy.ops.uv.smart_project` with the same angle limit, area weight and margin |
| `uv_project_body` | CC0 MakeHuman body (`testdata/cc0/makehuman/body_game.obj`, 15k triangles) | the same as `uv_project_pack` | the same as `uv_project_pack` |
| `boolean_union` | two UV spheres 128 x 64, r=1, B offset by (0.5, 0, 0) | A ∪ B | Boolean modifier (Exact solver) + `bpy.ops.object.modifier_apply` |
| `boolean_difference` | UV sphere 128 x 64 minus a 5 x 5 grid of 32-segment cylinders (r=0.1, h=3, spacing 0.35, along z) | A − B | same |
| `decimate_50pct` / `decimate_10pct` | UV sphere 1024 x 512 (1,046,528 triangles) | Collapse decimate to 50 % / 10 % of the triangles | Decimate modifier (Collapse) + `bpy.ops.object.modifier_apply` |
| `bevel` | cube n=64 (24576 quads) | bevel the edges sharper than 30 degrees (the 768 cube-edge segments), offset 0.02, 3 segments, profile 0.5, clamp on | Bevel modifier (limit method Angle) + `bpy.ops.object.modifier_apply` |

| `uv_seams_conformal` | `param_set`: 20 artist-UV parts of the parameterization benchmark (55,863 triangles) | unwrap at the artist seams, conformal (LSCM), pack with margin 0.001 | `bpy.ops.uv.unwrap(method="CONFORMAL")` with the same seams marked |
| `uv_seams_min_stretch` | the same | unwrap at the artist seams, isometric (LSCM + ARAP where LSCM stretches) | `bpy.ops.uv.unwrap(method="MINIMUM_STRETCH", iterations=10)` |
| `uv_pin_reunwrap` | the same, every corner at a seam or boundary vertex pinned at its artist UV | re-unwrap at the artist seams, conformal, pins held | `bpy.ops.uv.unwrap(method="CONFORMAL")` with the same pins set |
| `uv_align_rotation` | `param_set`, starting from the artist UVs | `uv::align` rotate: every island to the axes | `bpy.ops.uv.align_rotation(method="AUTO")`, all UVs selected |
| `uv_texel_equalise` | `param_set`, starting from the artist UVs | `uv::set_texel_density` to the mean: every island the same texel density | `bpy.ops.uv.average_islands_scale()`, all UVs selected |
| `uv_udim_pack` | `param_set` with `udim_tiles: 4`: artist islands moved over tiles 1001-1004 | `uv::pack_udim` keep: every island packed inside its tile | `bpy.ops.uv.pack_islands(udim_source="CLOSEST_UDIM", rotate, scale, margin 0.005)` |
| `uv_lightmap_pack` | `param_set` (no artist UVs used) | `uv::lightmap_pack` into `uv1`: automatic charts, padding 2 texels at 1024² | `bpy.ops.uv.lightmap_pack(PREF_CONTEXT="ALL_FACES", PREF_MARGIN_DIV=0.1, PREF_BOX_DIV=12)` into a new empty layer |
| `uv_relax` | the same, starting from the artist UVs | `uv::relax`, 20 iterations | `bpy.ops.uv.minimize_stretch(iterations=20)` |

0.3.0 cases (`revolve_vase`, `loft_circle_square`, `sweep_pipe_knot`, `helix_spring`, `text_ttf`, `array_linear`, `array_linear_merge`, `array_radial`, `stl_export`, `stl_import`): see "New ops (0.3.0)" below.

Bake cases (`bake_ao_terrain_1k`, `bake_ao_terrain_2k`, and the sample sweep in `cases-bake.json`): see "Bake cases" below.

Planned: `auto_weights`, `weight_transfer`.

How each op is set up in Blender:

- **extrude_faces**: the object is put in edit mode and the face block is selected before timing. The timed call is `bpy.ops.mesh.extrude_region_shrink_fatten(TRANSFORM_OT_shrink_fatten={"value": 0.2, "use_even_offset": False})`. It runs Blender's region extrude, moves the new faces, removes the original faces and refreshes the edit mesh, all in C. `--impl bmesh` times `bmesh.ops.extrude_face_region` + `bmesh.ops.delete` (the original faces) + `bmesh.ops.translate` instead. It gives the same counts and was about 5-10% slower on the Mac, so the edit-mode operator is the default.
- **subdivide_cc**: modifier `SUBSURF` with `subdivision_type=CATMULL_CLARK`, `levels` = render levels = L, `use_limit_surface=False` (plain Catmull-Clark positions at level L, not the limit surface), `use_creases=False`. Adding the modifier is untimed; `modifier_apply` is timed.
- **mirror_x**: modifier `MIRROR`, axis X only, no bisect, `use_mirror_merge=True`, `merge_threshold=0.001`, `use_clip=False`, mirror about the object origin (0,0,0).
- **bevel**: modifier `BEVEL`, `affect=EDGES`, `offset_type=OFFSET`, `width=0.02`, `segments=3`, `profile=0.5`, `limit_method=ANGLE` with `angle_limit=30 deg`, `use_clamp_overlap=True`, `harden_normals=False`; adding the modifier is untimed, `modifier_apply` is timed. meshforge side, timed: `meshforge::ops::edges_by_angle(mesh, 30)` + `meshforge::ops::bevel_edges(mesh, edges, 0.02, 3, 0.5, default options)` (selection included, as the modifier's angle limit is).
- **merge_by_distance**: `bmesh.ops.remove_doubles(bm, verts=bm.verts, dist=1e-4)` on a BMesh built from the input before timing.
- **vertex_normals**: before each repeat one vertex position is written back through RNA, which marks positions changed and drops the cached normals. The timed call reads `mesh.vertex_normals[0]`, which recomputes face normals and angle-weighted vertex normals for the whole mesh (multi-threaded). Reading it again without the reset takes about 0.002 ms, so the reset works.
  - meshforge side, timed (the score-card number): `meshforge::ops::vertex_normals`, one call from a plain `Mesh` with no cache of any kind (nothing built beforehand, nothing kept between calls). It reads the half-edge loops and positions, computes face normals, corner angles and vertex normals, and allocates and returns a fresh normals array.
  - `extra.repeated_edits` (min / median / mean / stdev over all calls but the first, and `impl`): the cached path for re-normalising one mesh after each edit, `meshforge::ops::NormalTopology::vertex_normals`. `NormalTopology` is an index built from the mesh's connectivity only (face corner arrays in SIMD blocks, grouped by vertex range; never positions). Blender keeps one mesh, with its face/corner arrays and runtime caches, across all repeats and only tags positions dirty; this row builds the index once, untimed, and reuses it for every repeat (each repeat's input copy has the same topology; the bench checks this). The index holds no positions or results; each call still reads the positions, computes everything and returns a fresh array. We have not checked (and, clean-room, cannot check from source) which of Blender's own topology caches survive a positions change, so the score card counts the cold number and shows this one as an extra row. `extra` also reports, as medians, the index build (`topology_build_median_ms`) and a recompute with a freshly built index (`fresh_index_median_ms`).
  - Accuracy: `normals_accuracy.py` measures Blender's normals against a float64 reference on meshes written by meshforge's `normals_report` test (see the script header), with the same statistics meshforge prints.
- **decimate**: modifier `DECIMATE`, `decimate_type=COLLAPSE`, `ratio` from `op_params`, `use_collapse_triangulate=True` (keep the result triangulated, as meshforge's is; otherwise Blender rejoins triangles into quads and face counts stop being comparable), `use_symmetry=False`, no vertex group. Adding the modifier is untimed; `modifier_apply` is timed. meshforge side: `meshforge::ops::decimate` with `DecimateTarget::Ratio` and default options. Both read the ratio as a fraction of the input's triangles. Two simplifiers need not stop on the same triangle, so these cases carry `"count_tolerance": {"verts": 0.01, "edges": 0.01, "faces": 0.01}` (relative); both runners copy it into their result and `compare.py` accepts counts within it (on Blender 5.0.1 the counts were in fact identical). Speed alone says little here: compare quality with `decimate-quality` too.
- **gltf_export**: `export_format="GLB"`, normals on, no UVs, no materials, no tangents or colours, no animation, skins, morphs, cameras, lights or extras, no Draco, +Y up, `use_selection=False`, `export_apply=False`. The result also records the .glb size and the vertex and triangle counts read back from the file.

- **uv_project_pack**: the like-for-like Smart UV Project comparison. Blender: the same setup and timed call as `uv_unwrap_pack`, with `angle_limit`, `area_weight` and `island_margin` from `op_params`. meshforge: `uv::unwrap` with `ChartMode::Project` (`method: "project"`): faces grouped by normal direction, each chart projected orthographically, skyline raster packing (from 128 charts on, a skyline of the charts' bounding rectangles instead, see `uv/boxpack.rs`). `uv_project_body` is the same op on the CC0 body, the organic case with hundreds of charts; it is read as numbers only and never rendered or exported. The meanings of the angle limit differ: ours bounds the angle between normals inside one chart (each face within about half of it of its projection direction), so at the same value we make more charts with less stretch. Quality is measured by `uv_quality --method project` against `uv_quality.py --methods smart_project`.
- **uv_unwrap_pack** (and the `_high` / `_8k_*` rows): the claim uses the default (`standard`) quality, which must be no worse than Smart UV Project on every quality measure (L2 and max stretch, pack efficiency, flips, overlap) on every input of `uv_quality` (base set, `--set big` and `--set board`, the board's own spheres), with one known exception: `cylinder_256x96` packs below Smart UV (73% vs 77%; open). `uv_unwrap_pack_high` shows the slower `quality: "high"` next to it. Patch segmentation (patches of 12 to 32 faces) starts at 2048 faces (`uv/segment_patch.rs`, `PATCH_MIN_FACES`), with a patch angle of three times the 75th-percentile angle between neighbouring faces, clamped to 5 to 12 degrees (`patch_cos`): on coarse meshes a fixed 5 degrees was below the angle between neighbours, patches held about 3 faces and the face-level path (below 4096 faces) spent most of the unwrap in its Lloyd rounds; fine meshes (the 256 x 128 sphere, `cylinder_256x96`) keep 5 degrees. The two `_4k_` rows mark the former 4096-face threshold, the `_8k_` rows the one before it. edit mode, all faces selected (untimed). Default: the timed call is `bpy.ops.uv.smart_project(angle_limit=66°, margin_method="FRACTION", island_margin=0.001, area_weight=0, correct_aspect=True, scale_to_bounds=False)`, which segments, projects and packs in one operator. `--impl angle_based`: Smart UV Project, Seams from Islands and select-all run untimed; the timed calls are `bpy.ops.uv.unwrap(method="ANGLE_BASED", fill_holes=True, margin_method="FRACTION", margin=0.001)` and `bpy.ops.uv.pack_islands(rotate=True, scale=True, margin_method="FRACTION", margin=0.001)`. The two are not the same work: smart_project projects each island flat (fast, more stretch); meshforge's `uv::unwrap` segments, solves LSCM + ARAP per chart and packs, which is closer to the `angle_based` path in quality. Counts do not change. Quality (stretch, flips, packing) is measured separately by `crates/meshforge-bench/src/bin/uv_quality.rs` with `uv_quality.py` on several inputs.

- **uv_udim_pack**: islands of the artist UVs are first spread over tiles 1001-1004 (see `param_set`'s `udim_tiles`: each island shrunk by a power of two to at most 0.9 tiles across, its bounding box centred in tile `k % 4`; the artist islands span up to hundreds of tiles, so without the shrink the tile an island is in depends on which centre is taken); then both pack each island inside the tile it is in. **Blender under `blender -b` packs everything into tile 1001**: with no UV editor there is no UDIM grid, so Closest UDIM finds 1001 for every island (checked on 4 one-face islands centred in 1001-1004: all landed in 1001). Its row is therefore a one-tile Pack Islands of the same islands, so the case is marked `"board": "reference"` (bracketed, outside the speed claim). Ours must use exactly the input's tiles (4) with no face spanning two, and its L2 and max stretch and flips must be no worse than the input's (packing moves islands rigidly and scales every island in every tile by one factor); overlap is judged only between different islands (texel centres at 1024² per tile covered by two islands: no more than Blender's), because the artist islands fold over themselves (1030 flipped triangles) and that self-overlap is the input's, not the packer's; the mean per-tile pack efficiency is reported next to Blender's one tile, not judged. Judged: tiles equal to the input's, faces spanning two tiles (must be 0), L2 and max stretch and flips against the input, overlap between islands against Blender. Gates time it with one repeat and no warm-up: Blender's Pack Islands with closest UDIM took 163 s on this input locally (2 threads), so the default 1 + 5 runs per round do not fit.
- **uv_align_rotation**: judged on axis alignment (length-weighted mean of `|sin 2θ|` over UV edges, 0 = every edge on an axis), no worse than Blender's; stretch no worse and no flips added to the artist UVs'. Align moves islands rigidly, so the stretch reference is the input (the artist UVs), not Blender's output: L2 stretch within 0.1% of the input's, max stretch within 0.5% (float32 rounding of the input's worst sliver, stretch ~29,000, moves the max by a few tenths of a percent on both sides: +0.14% ours, -0.08% Blender's at 26f52ca). Stitch has no row: `bpy.ops.uv.stitch` returns CANCELLED under `blender -b` with every selection and sync mode we tried (n/a headless); ours is checked by tests (exactly equal UVs across stitched edges, no flips).
- **uv_lightmap_pack**: Blender's Lightmap Pack makes per-face islands; ours (`islands: "auto"`, the default) packs automatic low-stretch charts with the padding kept on the packer's raster. From 512 charts on (this row: 1449) the lightmap uses the fast raster packer: pack efficiency 50.6% instead of 54.8% with the thorough search (Blender 40.1%), for a pack about 4x cheaper; other automatic unwraps keep the thorough search. Judged by `bench-quality` on: overlap (must be 0), pack efficiency, smallest gap between two charts in texels on a 1024² raster, stretch and flips, each no worse than Blender's. `uv_lightmap_pack_faces` is the like-for-like row: our `islands: "faces"` lays every face flat in its plane (no solve) and packs the faces' bounding rectangles, as Blender's Lightmap Pack makes per-face islands.
- **UV parity cases** (`uv_seams_conformal`, `uv_seams_min_stretch`, `uv_pin_reunwrap`, `uv_relax`; parity track, see "UV parity inputs"): the base mesh gets the artist UVs as its UV layer, the artist seams marked (`use_seam`; ours: `Mesh::set_seam`) and, for `uv_pin_reunwrap`, the pins (`uv_layers.active.pin`; ours: `uv::set_pins`), all untimed. Blender: edit mode, every face selected (and, for `uv_relax`, every UV with `uv.select_all`), untimed; the timed call is `bpy.ops.uv.unwrap(method=..., fill_holes=True, correct_aspect=True, margin_method="FRACTION", margin=0.001, iterations=10)` or `bpy.ops.uv.minimize_stretch(fill_holes=True, blend=0, iterations=20)`. meshforge: `uv::unwrap` with `ChartMode::Seams` (`Flatten::Conformal` or `Isometric`, margin 0.001; pinned charts are held and not packed) or `uv::relax` (20 iterations). Quality (`bench-quality`): L2 and max stretch, flips, overlap, and, for the unwraps, pack efficiency; `uv_relax` also reports the artist UVs' own numbers; `uv_pin_reunwrap` how far each tool moved the pinned UVs (`<case>.pins.json`, written by meshforge-bench: the pinned corners as (face, corner) in the input's order).

Every repeat starts from a fresh copy of the input. Input generation, BMesh or object setup, selection and modifier setup are untimed. Python's garbage collector is turned off during the timed call.

- **boolean** (`boolean_union`, `boolean_difference`): the first operand (A) is built as the input mesh; the second (B, the cutter) is built once as a separate object before timing. Modifier `BOOLEAN` on A with `operation` = UNION / DIFFERENCE, `object` = B, `solver` = EXACT, `use_self` = False, `use_hole_tolerant` = False; adding the modifier is untimed, `modifier_apply` is timed. `--impl fast` times the Fast solver (called `FLOAT` in Blender 5) and `--impl manifold` Blender 5's Manifold solver, for reference. meshforge-bench times `meshforge::ops::boolean_with_report` on A and B (both built untimed).
  - **Output check: closedness + volume, not counts.** Blender keeps cut faces as n-gons and triangulates differently, so vertex/edge/face counts legitimately differ. Both sides record in `extra`: `closed` (Blender: every edge `is_manifold`; meshforge: no boundary loops and `validate()` passes) and `volume` (signed, divergence theorem: Blender's `BMesh.calc_volume(signed=True)`, meshforge's own f64 sum). `expect` in `cases.json` pins `closed: true` and the volume (relative tolerance 1e-3); `compare.py` counts a boolean case as matching when both outputs are closed and the volumes agree to 1e-3. On Blender 5.0.1 the Exact, Fast and Manifold solvers and meshforge agree to about 1e-8 relative.

### Input generators

These definitions are exact. meshforge-bench must build the same vertex order and face winding. All faces are counter-clockwise seen from outside (or from +Z for grids). Positions are computed in double precision and stored as float32.

- **`grid`** `{n, size, center}`: an n x n grid of quads in the plane z = center.z, spanning `center.xy ± size/2`. Vertex `v(i,j) = j*(n+1) + i` for `i, j` in `0..=n`, at `x = center.x - size/2 + size*i/n`, `y = center.y - size/2 + size*j/n`. Face `f(i,j) = j*n + i` for `i, j` in `0..n` has corners `[v(i,j), v(i+1,j), v(i+1,j+1), v(i,j+1)]`. Counts: V = (n+1)², E = 2n(n+1), F = n².
- **`grid_split`** `{n, size, center}`: the `grid` faces in the same order, but face f owns vertices `4f .. 4f+3`, at the positions of its 4 `grid` corners in corner order. V = 4n², E = 4n², F = n².
- **`cube`** `{n, size}`: axis-aligned cube centred at the origin, half-size h = size/2. For n = 1: vertex `k = ix + 2*iy + 4*iz` (each bit picks -h or +h for that axis) and faces, in this order, `-X [0,4,6,2]`, `+X [1,3,7,5]`, `-Y [0,1,5,4]`, `+Y [2,6,7,3]`, `-Z [0,2,3,1]`, `+Z [4,5,7,6]`. For n > 1 (planned cases only): each of those 6 quads A,B,C,D is split into an n x n grid with point `(1-u)(1-v)A + u(1-v)B + uvC + (1-u)vD`, `u = i/n`, `v = j/n`, faces row-major `[(i,j), (i+1,j), (i+1,j+1), (i,j+1)]`; vertices are numbered in first-seen order (side order, then j, then i) and shared border vertices are welded.
- **`uv_sphere`** `{segments s, rings r, radius}`: vertex 0 is the north pole (0,0,radius); then rings k = 1..r-1, each with s vertices `1 + (k-1)*s + j` at `θ = πk/r`, `φ = 2πj/s`, position `radius*(sinθ cosφ, sinθ sinφ, cosθ)`; the last vertex `1 + s(r-1)` is the south pole. Faces, in order: s top triangles `[0, ring1[j], ring1[j+1]]`; then for k = 1..r-2 and j = 0..s-1 the quads `[ring_k[j], ring_k+1[j], ring_k+1[j+1], ring_k[j+1]]`; then s bottom triangles `[south, ring_r-1[j+1], ring_r-1[j]]` (j+1 wraps to 0). V = s(r-1)+2, F = sr, E = V+F-2.

- **`uv_sphere_pair`** `{segments, rings, radius, offset}` (boolean cases): A = `uv_sphere`, B = the same sphere translated by `offset`.
- **`sphere_cylinder_grid`** `{segments, rings, radius, grid_n, spacing, cyl_segments, cyl_radius, cyl_height}` (boolean cases): A = `uv_sphere`; B = one mesh holding `grid_n²` disjoint `cylinder`s, row-major over `j` then `i`, centred at `((i - (n-1)/2)·spacing, (j - (n-1)/2)·spacing, 0)`.
- **`none`** (0.3.0 shape builders): no input mesh; the op builds from `op_params`.
- **`cylinder`** `{segments, radius, height, center}`: the `cylinder` below as a case input (`array_radial`).
- **`stl_file`** `{mesh: {generator, params}}`: the inner generator's mesh, each face fan-triangulated from its first corner; `stl_import` writes it as one binary STL (80-byte header `meshforge-bench stl input` padded with spaces, zero facet normals, attribute 0) with each side's own code, and both record the file's sha256.
- **`obj_file`** `{path}`: a mesh file in the repository, path relative to the repository root (the parent of `bench-blender/`): `v` lines are the vertices in order, `f` lines the polygons with their corners in order (only the vertex index of `v/vt/vn` is used; negative indices count back from the last vertex). Nothing else in the file is read.
- **`cylinder`** `{segments s, radius r, height h, center}` (part of the above): along z; bottom ring vertex `j` at `center + (r cos φ, r sin φ, -h/2)`, `φ = 2πj/s`, then the top ring at `+h/2`; faces: s side quads `[b_j, b_j+1, t_j+1, t_j]`, the bottom cap `[b_s-1, ..., b_0]`, the top cap `[t_0, ..., t_s-1]`.
- **`disc`** `{rings R, segments s, radius, center}` (cloth cases): in the plane z = center.z, facing +z. Vertex 0 at the centre; ring `k = 1..R` holds `s` vertices `1 + (k-1)*s + j` at radius `radius*k/R`, angle `φ = 2πj/s`. Faces: `s` centre triangles `[0, ring1[j], ring1[j+1]]`, then for `k = 1..R-1` the quads `[ring_k[j], ring_k+1[j], ring_k+1[j+1], ring_k[j+1]]` (j+1 wraps). V = 1 + Rs, E = 2Rs, F = Rs.
- **`annulus`** `{rings R, segments s, r_in, r_out, center}` (drape rows): a flat ring in the plane z = center.z, facing +z. Ring `k = 0..R` at radius `r_in + (r_out - r_in)·k/R` holds `s` vertices `k·s + j` at angle `φ = 2πj/s`; faces: quads `[k_j, k+1_j, k+1_j+1, k_j+1]` (`j+1` wraps). V = (R+1)s, F = Rs.
- **`box`** `{n, size: [x, y, z], center, rotate_y_deg}` (drape rows): `cube {n, size: 2}`, each coordinate times `size/2` on its axis, turned about +Y by `rotate_y_deg` (default 0: `x' = x cos θ + z sin θ`, `z' = -x sin θ + z cos θ`), then moved to `center`.
- **`obj_zup`** `{path, offset}` (drape rows): `obj_file`, turned from Y up to Z up, `(x, y, z) → (x, -z, y)` (the file's front, +Z, becomes -Y), then moved by `offset`; read in f64 and rounded to f32 once.

- **`param_set`** `{manifest, pins?}` (UV parity cases): every file of the manifest (`bench-blender/param_subset.json`) in its order, read from `$MESHFORGE_PARAM_DIR` (default `<repo>/.cache/param-subset`), concatenated into one mesh: each file's vertices follow the previous file's (indices offset), faces in file order with the vertex index of each `v/vt` corner. Also, per corner, the artist UV: the `vt` it names, `(u, v)` as float32, times a per-part power of two `2^e` with `e = round(0.5·log2(A3 / Auv))` (`A3`, `Auv`: the part's 3D and UV area over fan triangles of its faces, in double precision), so parts whose artists used different UV scales get about one texel density; the product is exact in float32 (Blender's UV layer as is; stored v down as `1 - v` in float32, in the result files and in meshforge's `uv0`). Seams: the interior edges (used once in each direction) whose two faces name different `vt` indices at either end. `udim_tiles: n`: islands (faces joined across interior non-seam edges, numbered by their first face) are moved, one float32 translation each (v up), so island `k`'s corner mean sits at the centre of tile `k % n` (the translation is computed in double precision from the mean; the two sides may round its last bit differently). `pins: "seam_vertices"`: every corner of a vertex on a seam or on an open boundary edge is pinned. See "UV parity inputs".

`blender_bench.py` (functions `gen_*`, and `load_param_set`) is the reference implementation.

### Input files on a fresh clone

Every input is made by the bench itself, deterministically, so a fresh clone
of the public repository runs every row with no preparation (nothing is
hand-made, nothing hlab-derived; the committed data is synthetic or CC0):

- **Written inputs** (`weights_body`, `pbr_glb`, `anim_glb`, the hair-card
  rows' GLB and strands): built from code and committed CC0 data
  (`testdata/cc0/makehuman` for `weights_body`). `bench_lib.sh` writes them
  with `--write-inputs` and exports `MESHFORGE_BENCH_INPUTS`. Run directly,
  `meshforge-bench` writes any missing one itself before the first case
  (untimed): into `$MESHFORGE_BENCH_INPUTS` when set (existing files are
  left alone), else into `<repo>/.cache/bench-inputs/<build>/`, one folder per
  build of the binary (its path, size and modification time), so a rebuilt
  generator never reads a stale file and an A/B pair of binaries never
  overwrite each other. `meshforge-bench --cases C --case NAME
  --ensure-inputs` does only that and prints `INPUTS_DIR <dir>`;
  `blender_bench.py` calls it when `MESHFORGE_BENCH_INPUTS` is not set
  (`$MESHFORGE_BENCH`, else `target/release/meshforge-bench`).
- **`param_set`**: when a listed file is missing or its sha256 differs, both
  sides run `fetch_param_subset.py` (sha256-pinned; CC BY parts, so never
  committed) before the first case.

A missing input is an error, never a skip: `meshforge-bench` exits 2 before
any case runs ("missing bench input: ..."), and a Blender case whose input
cannot be made fails with the reason (non-zero exit).

### UV parity inputs

The UV parity rows use a subset of the Mesh Parameterization Benchmark (G. Shay, J. Solomon, O. Stein, "A Dataset and Benchmark for Mesh Parameterization", arXiv 2208.01772; https://data.csail.mit.edu/gdp-datasets/parameterization/): 20 parts from its `Obj_Files/Artist_UVs/Uncut/` folder (artist UVs, uncut connectivity), chosen from the assets its `credits.xlsx` lists as CC0 1.0 (8) or CC BY 4.0 (12), manifold and not marked small, across organic, hard-surface and architectural shapes (spot cow, seahorse, chess king, footstool, suitcase, remote holder, city block, ...), and only parts whose artist UVs have no degenerate triangles. The files are never committed: `bench-blender/fetch_param_subset.py` (Python standard library only; `bench_lib.sh`, `meshforge-bench` and `blender_bench.py` run it when a selected case needs a missing file) reads just these members out of the 3.1 GB dataset zip with HTTP range requests (about 7 MB), checks each against the sha256 in `param_subset.json` and keeps them in the cache directory. The manifest lists each part's licence, author and source; results published from these rows credit the CC BY authors listed there.

### Expected output counts

Each active case has `expect` in `cases.json`. Both sides record `output_counts` and the Blender side sets `expect_match`. All M1 cases match on Blender 5.0.1. Edges are unique undirected edges; faces are polygons (not triangles). For `gltf_export` the counts are the scene mesh's (the export does not change it); file-level counts are in `extra`.

## New ops (0.3.0): revolve, loft, sweep, helix, text, array, STL

Ten cases cover the ops added for 0.3.0 (`"phase": "0.3.0"` in `cases.json`). Shape builders have no input mesh: their input generator is `none` and their input is `op_params`, computed in f64 by the same formulas on both sides (`blender_bench.py`: `vase_profile`, `loft_sections`, `torus_knot_path`, `helix_path`, `stl_bytes`; `crates/meshforge-bench/src/shapes.rs` mirrors them) and stored as f32.

| case | input | meshforge (timed) | Blender (timed) | how the two were matched |
|---|---|---|---|---|
| `revolve_vase` | profile: pole (0,0), 129 points `r = 0.6 + 0.15 sin(4πt) - 0.2t`, `y = 2t`, pole (0,2) | `ops::revolve`, axis Z, 512 segments, full turn | Screw modifier on the profile as an edge polyline in the XZ plane: axis Z, angle 360°, steps = render steps = 512, offset 0, merge on (1e-5), applied | same profile points, same 512 steps; both put ring k at angle 2πk/512 from +X, so vertices coincide; Blender's `use_normal_flip` is chosen untimed so the solid faces out (a user's check) |
| `loft_circle_square` | 16 sections of 256 points, circle / square alternating, y = 0 .. 3.75, scale 1.0 .. 0.4 | `ops::loft`, caps | bmesh, section loops (vertices + edges) built untimed; timed: `bridge_loops` per neighbouring pair, `contextual_create` on both end loops (n-gon caps), `recalc_face_normals` | same points; point 0 of each section at +X so both pair point k with point k (Blender's bridge picks the same pairing, checked by identical counts and H) |
| `sweep_pipe_knot` | closed (2,3) torus knot, R 1, r 0.4, 1024 samples; tube radius 0.05, 48 around | `ops::sweep`, circle profile, closed path, polyline (smooth 0), no caps | POLY curve through the same points, cyclic, Bevel Round depth 0.05, resolution 22, twist Minimum; evaluated + `meshes.new_from_object` | ring size: a round bevel of resolution k has 2k + 4 vertices (measured on 5.0.1), so 22 gives 48; ring phase differs by construction, which the reference check absorbs |
| `helix_spring` | meshforge's helix: radius 1, pitch 0.3, 6 turns, 64 per turn (385 points); tube 0.08, 48 around, **open ends** (`capped: false`) | `helix::helix_tube`, `capped = false` | POLY curve through the same 385 points, Bevel Round resolution 22, `use_fill_caps` off, twist Minimum; evaluated + `new_from_object` | as for the pipe; Blender's points are computed untimed. Open on both sides so the outputs are the same mesh: 385 rings of 48, 18,480 vertices, 36,912 edges, 18,432 quads on both (measured, 5.0.1). With caps on, the two do different work and give different topology: Blender's fill caps are separate rings (+96 vertices, unwelded, 192 open edges) fanned into 46 triangles each, ours are one welded 48-gon per end (18,480 / 36,912 / 18,434 vs Blender's 18,576 / 37,098 / 18,524), so no cap setting gives equal counts without an extra Blender step (merge by distance, which still leaves 92 cap triangles against our 2 n-gons) |
| `text_ttf` | "MESHFORGE 3D 08", `testdata/fonts/syncopate/Syncopate-Regular.ttf` (Apache-2.0), cap height 1, depth 0.2, 8 pieces per curve | `text::build_text`, left aligned, first baseline at y = 0; font parsed once, untimed | text object, same font file (loaded once, untimed), `align_x` LEFT, `extrude` = depth / 2, `resolution_u` 8, the font's kern pairs set as per-character kerning (untimed); evaluated + `new_from_object`. Counts: after an untimed Merge by Distance (1e-6); the raw counts stay in `extra.raw_counts` | Blender's `size` is not the cap height: at size 1 its H is 0.588 tall (the font's cap height is 1374/2048 = 0.671 em; 0.588 = 2048 / (winAscent + winDescent) × 0.671, measured, not read from source), so the script measures H at size 1 (untimed) and sets size = 1 / 0.588; depth checked the same way (extrude 0.1 gives 0.2). Kerning and counts: see "`text_ttf`: counts and kerning" below |
| `array_linear` | UV sphere 32 x 16, r 0.4 | `modifiers::array`, 64 copies, offset (1, 0, 0), no merge | Array modifier: fixed count 64, constant offset (1, 0, 0), relative offset off, merge off; applied | identical copies expected |
| `array_linear_merge` | grid n = 32, size 1 | same, merge distance 1e-4 | same, merge on, threshold 1e-4, first/last merge off | copies touch at x = ±0.5: 63 seams of 33 vertices welded |
| `array_radial` | cylinder 32 segments, r 0.1, h 0.5, centred at (1, 0, 0) | `modifiers::array` radial: 24 copies about +Z through the origin, 360°, each copy turned | Array modifier with an object offset: an empty at the origin rotated 15° about Z (copy k = that rotation k times) | same 24 angles |
| `stl_export` | UV sphere 512 x 256 (131,072 faces) | `io::stl::export_stl_to` streamed into the file (binary, axes unchanged; same bytes as `export_stl`) | `bpy.ops.wm.stl_export` (binary, all objects, forward Y / up Z, i.e. no conversion, scale 1) | both files go to the mesh dir and are read back by bench-quality's own reader |
| `stl_import` | the same sphere, fan-triangulated (261,120 triangles), written untimed as one binary STL (fixed header, zero facet normals) | read + `io::stl::import_stl_owned` (frees the file before the mesh build; same result as `import_stl`), exact weld | `bpy.ops.wm.stl_import` (no facet normals, no axis change, scale 1) | both sides build the file with their own code and record its sha256; bench-quality checks the two are equal |

## Mesh editing (parity track): bisect, bridge, fill, grid fill, dissolve

Cases with `"phase": "parity-edit"` in `cases.json`. The Blender side is `bench-blender/edit_bench.py` (imported by `blender_bench.py`); ours is `crates/meshforge-bench/src/edit.rs`. Blender's edit-mode operators run on a fresh object per repeat with edit mode entered and everything selected untimed; only the operator call is timed (leaving edit mode, which writes the mesh back, is not). Quality: the generic check (Hausdorff and normals of ours vs Blender's result, closed/boundary/non-manifold edge counts, volume when both are closed) plus the output counts.

| case | input | meshforge (timed) | Blender (timed) | how the two were matched |
|---|---|---|---|---|
| `bisect_sphere_fill` | UV sphere 512 x 256, r 1 (131,072 faces) | `ops::bisect`, plane through (0.1, 0.05, 0.07), normal (0.3, 0.2, 1), clear inner, fill, threshold 1e-4 | `bpy.ops.mesh.bisect` with the same plane, `clear_inner`, `use_fill`, `threshold` 1e-4 | same plane and threshold; both fill the cut with one n-gon |
| `bisect_cube_cut` | cube n = 128, size 2 (98,304 quads) | `ops::bisect`, plane through (0.0123, 0.0071, 0.0031), normal (1, 0.7, 0.4), cut only | `bpy.ops.mesh.bisect`, same plane, no fill, no clear | the surface is unchanged; the counts show every split edge and face |
| `bridge_sphere_band` | `uv_sphere_cut` 512 x 256 without face rows 124..131 (two 512-vertex loops) | `ops::bridge_loops`, 7 cuts (finding the two loops is inside the timed call) | `bpy.ops.mesh.bridge_edge_loops`, 7 cuts, interpolation LINEAR, smoothness 0, boundary edges selected untimed (`select_non_manifold`, boundary only) | straight cut rings on both sides; both pair the loops at the same rotation |
| `fill_ngon_open_sphere` | `uv_sphere_cut` 512 x 256 without face rows 0..31 (one flat 512-vertex hole) | `ops::fill_holes`, n-gon (loop search timed) | `bpy.ops.mesh.edge_face_add` (Make Face) on the selected boundary | one n-gon each |
| `fill_beauty_open_sphere` | the same | `ops::fill_holes`, triangles, beauty | `bpy.ops.mesh.fill(use_beauty=True)` | 510 triangles each over the same flat loop |
| `grid_fill_open_sphere` | the same | `ops::grid_fill`, span 128 | `bpy.ops.mesh.fill_grid(span=128, offset=0, use_interp_simple=False)` | 128 x 128 quads each; the loop is flat, so both grids lie in its plane |
| `dissolve_faces_grid` | grid n = 512 | `ops::dissolve_faces` on the 256 x 256 face block (face `j*512+i`, 128 <= i, j < 384) | `bpy.ops.mesh.dissolve_faces(use_verts=False)`, the same faces selected untimed | one face each |
| `dissolve_edges_grid` | grid n = 512 | `ops::dissolve_edges` on the vertical edges inside that block (looked up inside the timed call) | `bpy.ops.mesh.dissolve_edges(use_verts=False, use_face_split=False)` | each face row of the block becomes one face; two-edge vertices kept on both sides |
| `dissolve_verts_grid` | grid n = 512 | `ops::dissolve_verts` on every inner vertex with i, j multiples of 3 | `bpy.ops.mesh.dissolve_verts(use_face_split=False, use_boundary_tear=False)` | the fans do not touch: four quads become one octagon per vertex |
| `limited_dissolve_cube` | cube n = 64 | `ops::limited_dissolve`, 5 degrees | `bpy.ops.mesh.dissolve_limited(angle_limit=5°, delimit NORMAL)` on everything | 8 vertices, 12 edges, 6 faces each |
| `limited_dissolve_terrain` | terrain n = 256, amp 0.3 (65,536 quads, rolling) | `ops::limited_dissolve`, 5 degrees | `bpy.ops.mesh.dissolve_limited(angle_limit=5°, delimit NORMAL)` on everything | the faces left at the same angle limit (fewer is better), Hausdorff and normals ours vs Blender's |
| `fill_fan_open_sphere` | `uv_sphere_cut` without face rows 0..31 (one flat 512-vertex hole) | `ops::fill_fan` (loop search timed) | `bpy.ops.mesh.edge_face_add` then `bpy.ops.mesh.poke(offset=0, center_mode="MEDIAN")` on the boundary | 512 triangles around the loop's mean each |
| `bridge_faces_cube` | cube n = 64, size 2 (24,576 quads) | `ops::bridge_faces` on the centre 32 x 32 faces of +Z and -Z, 8 cuts (faces picked untimed: normal Z beyond 0.9, centroid X and Y within ±0.5) | `bpy.ops.mesh.bridge_edge_loops(number_cuts=8, interpolation LINEAR, smoothness 0)` with the same faces selected untimed | both delete the 2,048 faces and bridge the two 128-edge outlines: a tunnel, closed, genus 1 |

`uv_sphere_cut {segments, rings, radius, drop_rows}` is `uv_sphere` with whole face rows dropped (row 0 the north fan, row k the quads between rings k and k+1, row rings-1 the south fan), then the unused vertices removed keeping the order of the rest; `gen_uv_sphere_cut` in `edit_bench.py` and `edit.rs` build it the same way.

## Mesh editing, wave 6: slides, proportional, knife, bridge options, delimits

Cases with `"phase": "edit-c"`; Blender side `bench-blender/edit_c_bench.py`, ours `crates/meshforge-bench/src/edit_c.rs`. Same rules as above: selections, seams, materials and UVs are set untimed on both sides and only the edit is timed.

| case | input | meshforge (timed) | Blender (timed) | how the two were matched |
|---|---|---|---|---|
| `edge_slide_terrain` | terrain n = 512, planar UVs | `ops::edge_slide` on 128 vertical lines, factor 0.5, one call per side | `bpy.ops.transform.edge_slide(value=0.5, use_clamp, correct_uv)` in a 3D view (the operator needs one to start) | headless Blender takes the -X side for 44 of the lines and +X for the rest (the same ones every run, whatever the view; `minus_x_columns` lists them), ours is told the same sides; `extra.uv_drift_max`: the largest distance of a corner's UV from the planar map |
| `vertex_slide_terrain` | the same | `ops::vertex_slide`, 16,384 vertices, factor 0.25 | `bpy.ops.transform.vert_slide(value=0.25, use_clamp, correct_uv)` | headless Blender picks the edge towards +X for every one of them (measured), ours is given that edge |
| `proportional_move_terrain` | terrain n = 512 | `ops::proportional_weights` + `proportional_transform`: the middle vertex, radius 0.7, smooth | `bpy.ops.transform.translate(use_proportional_edit, SMOOTH, proportional_size=0.7)` | same radius and falloff |
| `proportional_connected_terrain` | the same | the same, connected | `use_proportional_connected` | both measure over the surface, by different methods |
| `proportional_connected_grid` | grid n = 512 | the same, connected | the same | flat, so the exact answer is known: `extra.flat_err_max` is each side's largest error |
| `knife_zigzag_grid` | grid n = 256 | `ops::knife_surface`, 65 points, ends inside faces kept and joined (as Blender does here) | `bpy.ops.mesh.intersect(SELECT_UNSELECT, separate NONE, FLOAT)` with a wall of quads along the line (built and selected untimed, removed untimed) | Blender's Knife is modal and cannot run headless; Intersect (Knife) is its scripted way to the same cut |
| `knife_project_circle` | grid n = 256 | `ops::knife_project`, 256-point circle, closed | the same, wall closed | Knife Project needs a drawn viewport, so the same stand-in |
| `bridge_chains_band` | the input of `bridge_sphere_band` | `ops::bridge_chains` on the y >= 0 half of each loop, 7 cuts | `bpy.ops.mesh.bridge_edge_loops`, 7 cuts, LINEAR, those edges selected | |
| `bridge_elbow` | `two_tubes`: two 1024-sided pipes at a right angle, bend radius 3 | `ops::bridge_loops`, 64 cuts, path curve, smoothness 1 (loop search timed) | `bridge_edge_loops`, 64 cuts, interpolation PATH, smoothness 1, the two rims at the bend selected untimed | `extra.torus_err_*`: the new vertices' distance from the quarter torus that fits both pipes (the curves differ by design) |
| `bridge_merge_band` | the input of `bridge_sphere_band` | `ops::bridge_loops`, merge at 0.5 (loop search timed) | `bridge_edge_loops(use_merge, merge_factor=0.5)` | |
| `dissolve_border_verts_grid` | grid n = 512 | `ops::dissolve_verts` on every vertex with i, j multiples of 3, the border's included | `bpy.ops.mesh.dissolve_verts(use_face_split=False, use_boundary_tear=False)` | |
| `limited_dissolve_delimit_grid` | grid n = 256, a seam every 32 columns, a material per 64 rows | `ops::limited_dissolve_with`, 5 degrees, seam and material | `bpy.ops.mesh.dissolve_limited(5°, delimit NORMAL, SEAM, MATERIAL)` | 32 faces each |

**What a Blender call costs before its own work.** An edit-mode operator also refreshes the whole edit mesh. So each of these cases times a second Blender call as well, `zero_effect` in `blender.json`: the same operator on the same mesh with nothing, or next to nothing, to do (factor 0, a one-face patch, the knife's wall moved aside; `zero_effect.what` says which). Our side is timed a second time as the JSON command (`json` in `meshforge.json`: parsing, budget check, undo and reply included). `edit_c_table.py DIR` prints them side by side. **Nothing is subtracted**: a zero-effect call may still do part of the operator's own work (proportional editing measures its distances, a slide sets up its edges).

Medians of 3 paired rounds, one 4-CPU AMD EPYC VM, 4 threads, 1-minute load 0.92 at the start and 1.14 at the end, commit cc00a537:

| case | ours ms | ours through JSON ms | Blender ms | Blender zero-effect call ms | Blender / ours | Blender / ours through JSON |
|---|---|---|---|---|---|---|
| `edge_slide_terrain` | 25.85 | 50.16 | 705.3 | 599.3 | 27.3x | 14.1x |
| `vertex_slide_terrain` | 3.62 | 10.83 | 133.9 | 116.7 | 37.0x | 12.4x |
| `proportional_move_terrain` | 1.07 | 6.98 | 103.7 | 113.3 | 96.6x | 14.9x |
| `proportional_connected_terrain` | 20.42 | 27.18 | 250.9 | 259.9 | 12.3x | 9.2x |
| `proportional_connected_grid` | 29.14 | 34.27 | 229.4 | 236.5 | 7.9x | 6.7x |
| `bridge_chains_band` | 0.70 | 5.37 | 89.6 | 85.8 | 128.2x | 16.7x |
| `bridge_elbow` | 8.12 | 34.37 | 59.3 | 13.6 | 7.3x | 1.7x |
| `bridge_merge_band` | 0.54 | 3.25 | 57.7 | 57.7 | 106.5x | 17.7x |
| `dissolve_border_verts_grid` | 28.50 | 37.50 | 194.7 | 99.0 | 6.8x | 5.2x |
| `limited_dissolve_delimit_grid` | 11.35 | 12.05 | 309.2 | 21.1 | 27.2x | 25.7x |

Where the zero-effect call costs about as much as the edit (both slides, all proportional rows, `bridge_chains_band`, `bridge_merge_band`), the ratio compares our edit with Blender's fixed cost, not with its algorithm. Those rows are not for headlines.

### Reference surfaces

Two tools that sample a shape differently (ring phase, cap construction) never "match" vertex for vertex, so every 0.3.0 case except `stl_export` also has a **reference**: `meshforge-bench --mesh-out` writes `<case>.reference.mfbq` (untimed), and `bench-quality` measures both results against it with the same `compare` as above (two-sided sampled Hausdorff and mean distance in % of the reference's bounding-box diagonal, normal deviation, faces facing away, volume error when closed). References are built in `shapes.rs` in f64 by code that does not call the op under test:

- `revolve_vase`: the surface of revolution of the profile polyline, 8192 steps around (chord error 7e-8 of the radius).
- `loft_circle_square`: the ruled surface, each side quad as an 8 x 8 bilinear patch (so neither tool's choice of quad diagonal is favoured), flat caps.
- `sweep_pipe_knot`: the tube of radius 0.05 around the smooth knot (not the sampled polyline), 8192 rings of 128, Frenet frames.
- `helix_spring`: the tube around the smooth helix, 1024 rings of 128 per turn, Frenet frames, open ends (as the case).
- `text_ttf`: there is no outline apart from the font itself, so the reference is meshforge's own build of the same text at 64 pieces per curve (8x the case's). This is our construction; a systematic error of ours in the outline would not show against it, only against Blender. The case is marked `"self_reference": true`: its verdict comes from the direct comparison with Blender (match, or within the case's `tol_*` thresholds); if that fails, it is **unjudged (own reference)** and the reference numbers are reported, not judged.
- `array_*`: the exact copies, transformed in f64 (not welded).
- `stl_import`: the input triangle mesh.

Verdict: **match** when the two results match each other (the thresholds above). Otherwise **within tolerance** when ours is no worse than Blender's against the reference: Hausdorff, mean distance and normal mean at most `tol_vs_reference_ratio` (default 1.05) times Blender's plus the match floor, no more open / non-manifold / mis-wound edges, no more faces facing away, volume error no larger. Else **differs**, with the reason. A case with `quality.self_reference` (its reference is our own build) keeps a direct ours-vs-Blender **within tolerance** (its `tol_*` thresholds); otherwise it is **unjudged (own reference)** instead of within tolerance or differs. `stl_import` is **differs** whenever the two input sha256s differ or either is missing.

The within-tolerance verdicts compare surface accuracy against the reference and also count open edges. Where Blender's result is open and ours closed (text caps), that part of the verdict is a topology difference (Blender leaves the caps unwelded), not surface accuracy. `helix_spring` is open on both sides since bench-counts (both 96 boundary edges), so its verdict is surface accuracy only.

#### `text_ttf`: counts and kerning (measured on 5.0.1, bench-counts)

Raw, Blender gives 10,012 vertices, 17,479 edges, 7,481 faces; ours 4,988 / 12,428 / 7,454. Two separate causes, both measured:

1. **Blender's caps are not welded to the walls.** Its outline has 2,503 points; every point appears 4 times (front cap, back cap, and the two wall rings), so 10,012 vertices and 10,012 open edges. After a merge by distance (1e-6, untimed probe) it is a closed solid of 5,006 / 12,473 / 7,481, the same structure as ours (each outline point once per side; walls one quad per outline edge; each cap triangulated without extra points, so a glyph with V outline points, H holes and C pieces gets V + 2H - 2C triangles per cap; the text has 2,503 points, 6 holes, 13 pieces: 2,489 per cap + 2,503 wall quads = 7,481).
2. **Ours has 9 fewer outline points** (2,494 vs 2,503): all of them lie on a straight piece of outline, within 6e-8 of our edge (f32 rounding). The font has straight quadratic segments (control point on the chord); Blender cuts every curve into `resolution_u` = 8 pieces, straight or not, while ours emits a flat curve as one piece (`text/font.rs`, `Sink::pieces`: deviation under 0.05 font units) and drops collinear points after snapping to its integer grid (`text/geom.rs`, `simplify`). Per glyph: `R` has 8 such points (139 vs 131 per side), `S` 1 (418 vs 417); the other 10 glyphs are identical. Each such point costs exactly 2 vertices, 5 edges and 3 faces, so welded Blender minus ours is 18 / 45 / 27 = 9 x (2, 5, 3). Every one of our points is one of Blender's (within 1e-4).

So equal counts are not reachable by settings alone: ours never keeps collinear points (that would change meshforge's output), and Blender has no setting that skips them (removing them with Limited Dissolve would also re-triangulate the caps).

**Counting rule (agreed with modelii, bench-counts):** Blender's counts for this case are its **welded** counts: `blender_bench.py` (`Text._weld`) runs Merge by Distance (1e-6) on the result **untimed**, after the timed `new_from_object`, and reports those as `output_counts`. Nothing is hidden: `extra.raw_counts` and `extra.raw_boundary_edges` keep Blender's result as returned (10,012 / 17,479 / 7,481, 10,012 open edges), and the quality mesh is the welded one (positions unchanged). The case carries `"count_tolerance"` 0.4 % on vertices, edges and faces: the 9 straight-segment points above are 18 / 45 / 27 = 0.36 % of the welded counts (5,006 / 12,473 / 7,481 against our 4,988 / 12,428 / 7,454). Other cases with a `count_tolerance` (decimate, hair and fur generation, the scene lightmap rows) state their own reason beside them.

**Kerning.** Ours applies the font's `kern` table; Blender 5.0.1 does not (measured: in `"RG"` Blender's G sat 0.0146 cap heights = 20 font units further right, the font's R-G pair; every other pair of the text places identically). Unkerned, that one pair was the whole H 0.084 % between the two. So the Blender side now sets the font's pairs as per-character kerning (`body_format[i].kerning`, what a user sets with Alt + arrow keys in edit mode), untimed: `ttf_kerning_table` reads the `kern` table (version 0, horizontal format 0, as meshforge's layout) and the cmap from the font file itself, and the kerning value is the pair's font units x cap height / OS/2 cap height divided by Blender's step per kerning unit. That step is not the same for every pair (measured: 0.0354 world per unit for "HH", 0.0310 for "RG" at this size; linear in the value), so it is measured on each kerned pair (untimed) and recorded in `extra.kern_pairs`. With it every glyph lands where ours does (per-glyph offsets under 1e-5).

**Verdict.** With the same layout, ours vs Blender is H 2.0e-4 %, mean 1.8e-5 %, normal mean 0.02° (local run on luzz), both closed, volume within 1e-5. The match floor is 1e-4 %; the case sets `tol_hausdorff_pct` 1e-3 %, a quarter of a font unit (1 font unit = 1/1374 cap = 4.2e-3 % of this text's diagonal), below the font's own precision. Since the direct ours-vs-Blender comparison does not use the reference, `bench-quality` keeps a **within tolerance** from it for a self-reference case (before, any non-match of a self-reference case became "unjudged (own reference)"); the own-reference numbers are still reported.

`stl_export` is checked as files: both read back with bench-quality's own binary STL reader (not meshforge's importer), every corner checked to be exactly an input vertex, the soup welded by exact position and compared with the input (Hausdorff, winding, closedness, vertex count), the stored facet normals against the triangles' (max angle, zero normals), and the file sizes. **match** when both reproduce the input exactly.

Speed: these rows' times come from the same runs, but the quality runs are on boat.dev VMs (shared hardware), so their speed numbers are indicative only; the published speed-ups need quiet same-machine timing on the farm.

### Results: quality (2026-12-03, boat.dev xlarge run, sandbox bx_3xpt8khh, 16 vCPU, branch `bench-new-ops` at d0cd601; same numbers as the earlier run bx_4ktt663j at a5987ad)

Blender 5.0.1 (official tarball, sha256 8019580e...0b09 checked), `-t 16` / `--threads 16`, warm-up 1 + 5 repeats. Speed: pending quiet same-machine farm timing (boat VMs are shared hardware).

| case | verdict | ours vs Blender | vs reference (ours / Blender) | notes |
|---|---|---|---|---|
| revolve_vase | **match** | H 2.5e-6 %, vol Δ 2e-15 | H 4.8e-4 % / 4.8e-4 % | identical vertices; both closed |
| loft_circle_square | **match** | H 3.1e-6 % | H 0.081 % / 0.082 % (the quad-diagonal error, same for both) | both closed |
| sweep_pipe_knot | within tolerance | H 0.002 % (ring phase) | H 0.004 % / 0.004 %, normal mean 1.96° / 1.96° | both closed; no clamping |
| helix_spring | within tolerance | H 0.002 % | H 0.108 % / 0.108 % (the 64-per-turn path's chord error) | (this run: capped) surface accuracy is a tie; the verdict's edge over Blender is topology only: Blender's caps are not welded (192 open edges), ours are closed. Since bench-counts the case is open on both sides: counts equal (18,480 / 36,912 / 18,432), within tolerance on surface accuracy alone (H 0.108 % / 0.108 %, local run on luzz) |
| text_ttf | unjudged (own reference) | H 0.084 % | H 0.003 % / 0.085 %, normal mean 0.27° / 1.88° | reference is our own 64-piece build, so not judged; (this run: unkerned, raw counts) the difference to Blender is explained above ("`text_ttf`: counts and kerning"): 9 collinear outline points Blender keeps and ours drops, and the R-G kern pair ours applies and Blender did not (the whole H 0.084 %). Since bench-counts: welded counts within 0.4 %, kerned layout, **within tolerance** vs Blender directly (H 2.0e-4 %, local run on luzz). Topology: Blender's caps are not welded to the walls (10,012 open edges), ours closed |
| array_linear, array_linear_merge, array_radial | **match** | identical faces and vertex order (max Δ 0 / 0 / 7e-7) | equal | 2,079 seam vertices welded by both |
| stl_export | **match** | both files: every corner an input vertex, 261,120 triangles, 0 flipped, facet normals within 7e-6°, 13.06 MB each | – | |
| stl_import | **match** | identical faces and vertex order | H 1.9e-6 % both | same input file (sha256 c1da9634...) |

Not covered yet: `screw_thread` (`helix::screw_thread`). Blender has no like-for-like op: the usual way is a Screw modifier on one thread tooth, which leaves unwelded seams between turns, so a fair case needs a merge step and a definition of the tooth that both sides share. Follow-up.

## Wave-2 edit ops (edit-b): smooth, separate, triangulate, tris to quads, symmetrize, convex hull, spin, ico sphere, circle

Nine cases (`"phase": "edit-b"`). The Blender side is `bench-blender/edit_b_bench.py` (imported by `blender_bench.py`), the meshforge side `crates/meshforge-bench/src/edit_b.rs`. Edit-mode operators run on a fresh object per repeat with every face selected (untimed); only the operator call is timed. Quality: the default geometry check (counts, Hausdorff, normals, closed, volume).

| case | input | meshforge (timed) | Blender (timed) |
|---|---|---|---|
| `smooth_noisy_sphere` | `uv_sphere_noisy` 512 x 256, noise 0.02, seed 1 | `ops::smooth_vertices`, factor 0.5, 10 passes | `mesh.vertices_smooth(factor=0.5, repeat=10)` |
| `separate_loose_cubes` | `cube_lattice` n 10 (1000 cubes) | `ops::split_loose` (1000 meshes) | `mesh.separate(type='LOOSE')` (1000 objects) |
| `triangulate_sphere` | `uv_sphere` 512 x 256 | `ops::triangulate_faces`, beauty / beauty | `mesh.quads_convert_to_tris(BEAUTY, BEAUTY)` |
| `tris_to_quads_grid` | `grid_tris` n 512 | `ops::tris_to_quads`, 40° / 40°, no delimits | `mesh.tris_convert_to_quads(40°, 40°)`, no delimits |
| `symmetrize_noisy_sphere` | `uv_sphere_noisy` 512 x 256 | `ops::symmetrize`, -X to +X, 1e-4 | `mesh.symmetrize(NEGATIVE_X, 1e-4)` |
| `convex_hull_noisy_sphere` | `uv_sphere_noisy` 256 x 128 | `ops::convex_hull_mesh_vertices` (triangles) | `mesh.convex_hull(delete_unused, join_triangles=False)` |
| `spin_profile_half` | `profile_grid` n 64 (XZ plane, x 1..2) | `ops::spin`, axis Z, 180°, 256 steps | `mesh.spin(steps=256, angle=-π, axis Z, auto merge)`: Blender turns the other way for the same signed angle, so the bench passes `-angle` |
| `ico_sphere_8` | none | `Mesh::ico_sphere(1, 8)` (UVs on; turned to Z-up untimed) | `mesh.primitive_ico_sphere_add(subdivisions=8)` |
| `circle_fan_64k` | none | `Mesh::circle(1, 65536, fan)` | `mesh.primitive_circle_add(vertices=65536, fill_type='TRIFAN')` |

Generators: `uv_sphere_noisy` is `uv_sphere` with vertex i (its f32 position) scaled by `1 + noise·(2u - 1)`, `u = ((i·2654435761 + seed·97) mod 2³²) / 2³²`. `cube_lattice {n, size, pitch}`: n³ separate cubes of edge `size`, cube (i, j, k) centred at `pitch·(i, j, k)` (i fastest), 8 vertices each (x fastest, then y, then z) and 6 outward quads. `profile_grid {n, size, offset}`: an n x n grid in the XZ plane, x from `offset` to `offset + size`, z from `-size/2` to `size/2`, vertex `(i, j)` at `j(n+1) + i`. `grid_tris {n, size}`: `grid` with every quad `[a, b, c, d]` split into `[a, b, c]`, `[a, c, d]`. Separate's parts are joined back untimed on both sides for the counts and the quality file. `screw` has no Blender row: Blender's Screw operator takes its axis from selected edges outside the profile, which meshforge meshes (faces only) do not hold; it shares `spin`'s code path.

### Results: speed, memory, quality (boat.dev default VM bx_ma6zdxpk, 4 vCPU AMD EPYC, kernel 7.0.0-44, Blender 5.0.1, 4 threads, branch `edit-b` at 281729d; 2 rounds, alternating which side runs first; 1-minute load 0.81 at timing start, 0.95 at the end)

Median of each round's median (ms); speed-up = Blender / meshforge; memory = peak extra resident memory of the op (KiB, one child process per side).

| case | Blender ms | meshforge ms | speed-up | memory Blender / ours (KiB) | counts | quality (ours vs Blender) |
|---|---|---|---|---|---|---|
| `smooth_noisy_sphere` | 279.6 | 6.34 | 44x | 18,476 / 4,932 | equal | H 0.003 %, normals 0.01° mean (2.4° max); closed both, volume equal to 6.5e-10 |
| `separate_loose_cubes` | 215.2 | 1.09 | 198x | 48,700 / 1,408 | equal (1000 parts both) | identical |
| `triangulate_sphere` | 136.7 | 34.0 | 4.0x | 47,508 / 48,348 | equal | match (H 3e-6 %) |
| `tris_to_quads_grid` | 976.2 | 102.5 | 9.5x | 54,868 / 79,804 | equal | identical |
| `symmetrize_noisy_sphere` | 318.6 | 12.8 | 25x | 64,252 / 35,320 | equal | match (H 2e-6 %), closed both |
| `convex_hull_noisy_sphere` | 59.4 | 10.9 | 5.5x | 19,764 / 4,276 | 2,698 / 2,695 vertices | H 0.005 %, volume equal to 1.7e-6; closed both. Blender keeps 3 more points (within its tolerance of the hull's faces); ours is exact |
| `spin_profile_half` | 10009 | 16.3 | 613x (re-run with Blender at `-angle`; bracketed on the board while normals differ) | 86,988 / 26,204 | equal | same shape (H 2e-4 %, mean 3e-5 %) once Blender gets `-angle`: meshforge turns right-handed about the axis, Blender's Spin the other way. Face orientation differs: 139,264 of 147,456 triangles face opposite ways (normal mean 171°) and Blender's result has 256 misoriented edges at its start cap, while ours is closed, consistent and faces outwards (positive volume). Verdict: differs (orientation only)
| `ico_sphere_8` | 220.9 | 55.2 | 4.0x | 226,244 / 60,376 | equal | H 5e-4 %, normals 0.18° mean: same counts and poles, slightly different vertex placement on the sphere |
| `circle_fan_64k` | 27.4 | 5.85 | 4.7x | 53,800 / 14,168 | equal | match |

Memory: ours is lower on 7 of 9 rows; `triangulate_sphere` is about equal (+2 %) and `tris_to_quads_grid` is higher (+45 %: the rebuild holds a polygon soup beside the mesh).

## Modifier stack with a live boolean (mod-boolean): `modstack_sheet_16`, `modstack_sheet_40`

Two cases (`"phase": "mod-boolean"`, op `modifier_stack`). The Blender side is `bench-blender/modstack_bench.py` (imported by `blender_bench.py`), the meshforge side `crates/meshforge-bench/src/modstack.rs`. Each repeat builds fresh objects with their modifiers (untimed) and times the evaluation of the whole stack, the operand's stack included:

- input `half_sheet {n, amp 0.2}`: an n x n grid over x in [0, 1], y in [-0.5, 0.5], z = amp (1 - x²), open, its x = 0 edge on the mirror plane;
- the stack, in order: Mirror X (merge 1e-4), Solidify (thickness 0.08, offset -1, simple, rim on), Bevel (offset 0.02, 2 segments, edges sharper than 30°, clamp), Array (3, constant offset [0, 1.3, 0]), Catmull-Clark subdivision (1 level; Blender `use_limit_surface=False`), Boolean difference with a second object;
- the operand: `cylinder {32, r 0.15, h 1, center [0.5, 0, 0.1]}` along z with its own Array (3, [0, 1.3, 0]), so the cut reads the operand's evaluated mesh: one hole through each copy.
- meshforge (timed): `ModifierStack::evaluate` of the cutter's stack, `set_operand`, then `evaluate` of the host's stack, fresh stacks (no cache);
- Blender (timed): `bpy.context.evaluated_depsgraph_get()` after adding the modifiers (Boolean: Exact solver, self and hole-tolerant off); the result is read untimed with `evaluated_get(...).to_mesh()`.

Quality: the default geometry check (Hausdorff and mean distance, normals, closed/manifold, volume) on the evaluated host mesh. Tolerances fixed before the first run: Hausdorff 0.1 % of the bounding-box diagonal, normal mean 1°. Face counts differ where the two booleans triangulate cut faces differently.

### Results (boat.dev default VM bx_pg3kstfz, 4 vCPU AMD EPYC, kernel 7.0.0-44, Blender 5.0.1, 4 threads, branch `mod-boolean` at 6aaecce; 3 rounds, alternating which side runs first; 1-minute load 0.88 at timing start, 1.24 at the end)

Median of the three round medians (ms); speed-up = Blender / meshforge; memory = peak extra resident memory of the evaluation (KiB, median of the rounds, one child process per side).

| case | Blender ms | meshforge ms | speed-up | memory Blender / ours (KiB) | faces Blender / ours | quality (ours vs Blender) |
|---|---|---|---|---|---|---|
| `modstack_sheet_16` | 128.4 | 26.7 | 4.8x | 66,080 / 27,704 | 18,204 / 19,620 | match: H 1.3e-5 %, mean 3.1e-7 %, normals 0.01° mean (0.04° max), no flipped faces; closed both, volume equal to 3e-8 |
| `modstack_sheet_40` | 493.5 | 113.2 | 4.4x | 267,488 / 120,336 | 89,281 / 91,804 | match: H 1.3e-5 %, mean 3.2e-7 %, normals 0.01° mean (0.04° max), no flipped faces; closed both, volume equal to 3e-8 |

The shapes are the same to float precision; the counts differ only in how the two booleans split the cut faces (ours triangulates cut faces, Blender's Exact solver keeps n-gons). Per-round medians: `modstack_sheet_16` ours 28.5 / 26.7 / 22.3, Blender 128.4 / 138.6 / 125.4; `modstack_sheet_40` ours 113.2 / 111.4 / 124.9, Blender 534.3 / 484.7 / 493.5. Logs: modelii workspace `bench-runs/wave3/mod-boolean/b1.log`.

## Cloth (parity wave): hanging, sphere drape, Cusick, table cloth

`op: "cloth"`: the case input is the cloth, `op_params.colliders` lists static collider meshes (inputs in the same form as `input`), `op_params.pins` the pinned vertex ids (a list, or `{"radius_xy": r}` for every vertex within r of the z axis). Everything is Z-up with gravity `[0, 0, -9.81]` on both sides (Blender: `scene.gravity`).

**Matched (the physical setup):** the meshes, mass per area `density` (meshforge; Blender's spring stiffness and damping act per vertex, not per area, so with the true per-vertex mass, density x area / vertex count, about 1.5e-5 kg on these meshes, its default cloth is so over-damped it barely moves: measured rms 0.002 m/s over the first frames where it should fall. Its dynamics depend only on force/mass, so Blender keeps its own default cloth vertex mass, `blender.vertex_mass` 0.3 kg), gravity, `fps` 24 with speed multiplier 1, `frames` simulated frames, collision distance `thickness` (Blender: the cloth's `collision_settings.distance_min`; the colliders' outer thickness at its minimum, 0.001), and the pins (Blender: a vertex group `pin` with weight 1 as the pin group). **Not matched (each solver's own knobs):** Blender keeps its default stiffness and damping and uses `op_params.blender` (`quality` steps per frame, `collision_quality`); meshforge runs `cloth_simulate`'s own solver defaults (32 substeps, its default stretch iterations, the default `stretch`: no per-case tuning; `op_params.meshforge` may still override them, but no active case does), and takes four material knobs from Blender's default cloth, each calibrated black-box (`blender_material` in meshforge-bench's `cloth.rs`): the bending ("Cloth bending"), the shear ("Cloth membrane"), the collider friction ("Cloth friction") and the air damping ("Cloth air drag"), all below. Per the parity rules, Blender's steps should be the lowest that pass the quality gate; the first rows use Blender's defaults (5 / 2) until that sweep is run.

**Timed:** meshforge: building the colliders and the simulation, then every frame. Blender: frames 2 .. frames+1 (`scene.frame_set`), after frame 1 (the rest state) was evaluated untimed in `prepare`. Both read every frame's positions inside the timed loop (to measure speed); this costs well under 1 % of a frame. Speed is the case's total (equivalently `extra.ms_per_sim_s` x simulated seconds). `extra` also holds `frame_ms`, the RMS speed of the free vertices per frame (`rms_speed`, from frame-to-frame positions, the same rule on both sides), `rest_frame` (first of 3 frames in a row under `rest_speed`, 0.01 m/s) and `ms_to_rest`. These cases run `warmup` 1 and `repeat` 3 (a case may set its own; the command line still wins).

**Quality** (`bench-quality`, `src/cloth_quality.rs`): each side on its own: stable (finite), pins exact, penetrations (cloth vertices behind a collider by signed distance), self-intersecting triangle pairs, edge strain against the input (max, p95, mean), and for `cloth_cusick_10k` the drape coefficient `DC = (A_shadow - A_pedestal) / (A_sample - A_pedestal)` (shadow rasterised at 0.5 mm) and node count. With `quality.converged` each side also writes a run at 4x its own steps (`<case>.reference.mfbq`): its result against that measures convergence. Verdict **invalid** when either side ends more than 100 % of the bounding diagonal (Hausdorff) from its own converged run: it did not drape (fell through or slid off), so the row says nothing until its setup is fixed. Otherwise verdict **no worse** when ours is stable, pins exact, and has no more penetrations or self-intersections and no higher p95 strain (or under 1 %) than Blender's, is not still moving faster at the last frame, and meets the case's shape limits (below); otherwise **worse** with reasons. The two drapes' shapes are always compared (Hausdorff / mean) and judged only where the case sets a limit.

**Cloth bending: Blender's material in our units.** The two bending models have different parameters, so cotton's 1e-5 N·m against Blender's default (bending stiffness 0.5 at the 0.3 kg vertex mass) compared two different fabrics: our converged Cusick drape was stiff (DC 0.80, 5 nodes), Blender's limp (0.10, 11 nodes). Blender's bending was measured as a black box with the Peirce cantilever (`bench-blender/cantilever.py`): a strip clamped at one end, its overhang `l` drooping under gravity until at rest, tip chord angle `θ`, bending length `c = l·(cos(θ/2) / (8·tan θ))^(1/3)`. Locally (Blender 5.0.1, quality 5, 960 frames; `θ` kept between 20° and 75°):

| edge h | vertex mass m (kg) | overhang | θ | c |
|---|---|---|---|---|
| 5 mm | 3e-4 | 5 cm | 71.5° | 16.2 mm |
| 1 cm | 3e-4 | 10 cm | 65.5° | 36.3 mm |
| 2 cm | 3e-4 | 10 cm | 23.9° | 65.1 mm |
| 1 cm | 3e-3 | 4 cm | 62.0° | 15.4 mm |

so `c³ ≈ 0.011·h³/m` at bending stiffness 0.5 (within about 20 %; Blender's dynamics depend on force/mass, so `c³ ∝ 1/m`, and the bending length scales with the edge length), taken as `c³ = 0.022·s·h³/m` for bending stiffness `s`. At the bench's 0.3 kg, `c ≈ h/3`: about 1 mm on the Cusick disc, 3 mm on the 1 cm sheets. A cloth of mass per area `ρ` has bending length `c` with rigidity `B = ρ·|g|·c³`, so the meshforge side runs `bend = ρ·|g|·0.022·s·h³/m` with `h` the mesh's mean edge length (`cloth::blender_material`; `extra.bend` records it): 1.1e-9 N·m on Cusick, 5.4e-8 on the hang and sphere sheets, 8e-8 on the table cloth (since corrected by a measured factor: "Cloth bending at the bench's own scale" below). Measured locally on Cusick (the debug test `cusick_debug`): DC 0.088 / 13 nodes at the default 32 substeps, 0.113 at 128, against Blender's 0.103 / 11 (0.095 at 4x its steps); the limp cloth comes to rest (RMS 0.0001 m/s at frame 240; cotton never did: 0.075).

**Cloth bending at the bench's own scale.** The Peirce conversion above (`c³ = 0.022·s·h³/m`, `bend = ρ·|g|·c³`) was measured on Blender at light test masses and assumed our solver bends as its nominal `bend`. Both parts were then checked at the bench's own operating point, with the same cantilever on both sides at each row's mean edge length (1 cm: hang and sphere; 1.143 cm: table cloth; 2.70 mm: Cusick): a strip of edge `h`, clamped over 2 cm, overhang 10 edges, Blender's default cloth at its 0.3 kg vertex mass and quality 5, ours at the bench's `bend` and density 0.15 at the default 32 substeps, and gravity lowered on both sides to 0.00395 m/s² so the strip bends 20° to 70° while the stiffness per substep stays the bench's (`bench_bend_factor_debug`; Blender `cantilever.py -- h 10h 0.3 5 7680 default 0.00395`; luzz, logs in the workspace `bench-runs/cloth-bend-fix/`):

| edge h | Blender θ (c) | ours at the bench's `bend` | correction F = (c_ours / c_Blender)³ | ours at `bend` / F |
|---|---|---|---|---|
| 1 cm | 42.2° (50.5 mm) | 19.3° (70.6 mm) | 2.73 | 40.8° |
| 1.143 cm | 49.9° (53.5 mm) | 25.3° (74.6 mm) | 2.71 | 52.5° (still creeping: 50.3° at frame 3840) |
| 2.70 mm | 69.6° (8.7 mm) | 17.2° (19.1 mm) | 10.4 | 70.3° |

Blender's tip held within 0.1° from frame 3840 to 7681. Two effects make up F. (1) Our quad strip bends about 3.9x stiffer than its nominal `bend` (`(c_ours/c_nominal)³`: 3.86 at 1 cm, 3.87 at 2.7 mm and 3.06 at 1.143 cm at the bench's ratio, 32 substeps; the 1.143 cm value was 3.00 at frame 3840 and still creeping, and was never re-run at 10x or 100x). Gravity's push per substep, g·dt², is small against float32 position steps at the strip's coordinates (2.6 to 12 cm): at the bench's ratio and 32 substeps, which are the runs F comes from, it is 6.7e-9 m, about one f32 step (0.9 to 3.6). What supports using those runs is that the same strip at 10x the ratio (about 9 to 36 steps per substep) and 100x (about 90 to 360) gives 3.7 to 4.3 at 32 substeps (and at 256 at 100x), except 3.0 at 2.7 mm, 100x, 32 substeps, where the cap starts (3.84 at 256). At the bench's ratio and 256 substeps g·dt² is about 1e-10 m, 1/18 to 1/70 of one f32 step, and those runs gave factors 9 to 29 that kept drifting at 1.143 cm: most likely float-limited, so they are not used. (2) Blender's bending length does not follow `c³ ∝ h³`: against the formula it is 1.41x at 1 cm, 1.13x at 1.143 cm and 0.37x at 2.7 mm. The bench now divides the nominal `bend` by F (`cloth::bend_correction`, log-log interpolated between the three measured edge lengths, the nearest value outside them; the region between 2.7 mm and 1 cm is interpolated, not measured, and Blender's ratio to the formula is not monotonic there, so it may be off; measured at vertex mass 0.3 kg only, other masses warn once): 1.98e-8 N·m on the 1 cm sheets (was 5.4e-8), 2.97e-8 on the table cloth (was 8.1e-8), 1.02e-10 on Cusick (was 1.06e-9). F was measured at reduced gravity and is applied at full gravity: that transfer is assumed, and the only evidence for it is the shapes getting closer on three of the four rows below. The Cusick disc is not a strip (polar quads, 3 mm radial, up to 4.7 mm round the rim): its F comes from a strip of its mean edge length.

What it changes on the four rows, ours only, run locally on luzz at 6bfd2a4 (base; the bench code is the same at 6cab2cc) and with the correction, each judged by `bench-quality` against Blender's af293b5 r1 meshes (the base run reproduces the af293b5 quality numbers exactly; speed is not judged here):

| row | Blender | ours before | ours with the correction | verdict before / after |
|---|---|---|---|---|
| hang | sag 13.1 %, p95 strain 1.88 %, end 0.018 m/s | sag 12.4 %, p95 3.05 %, end 0.015, H 3.55 % | sag 12.4 %, p95 3.06 %, end 0.016, H 3.24 % | worse / worse (strain) |
| Cusick | nodes 11, fold 4.5 mm, DC 0.103, p95 0.84 %, self-x 0 | nodes 0, fold 2.4 mm, DC 0.079, p95 1.36 %, self-x 9, H 2.74 % | nodes 0, fold 2.4 mm, DC 0.077, p95 1.44 %, self-x 0, H 2.95 % | worse / worse (nodes, strain) |
| table cloth | p95 2.36 %, self-x 578, end 0.010 | p95 0.92 %, self-x 0, end 0.011, H 3.94 % | p95 0.91 %, self-x 122, end 0.010, H 3.67 % | no worse / no worse |
| sphere | p95 3.27 %, self-x 10632, end 0.007 | p95 3.31 %, self-x 3901, end 0.035, H 7.12 % | p95 3.32 %, self-x 3992, end 0.039, H 5.05 % | worse / worse (strain, end speed) |

(H: Hausdorff between ours and Blender's result, % of the diagonal.) The correction brings three of the four shapes closer to Blender's (the sphere's from 7.1 % to 5.1 %) and changes no verdict. These rows were measured before the calibrated friction and air drag ("Cloth friction", "Cloth air drag") were merged; the rows with all three together come from the next boat run. Ten times limper bending does not make the Cusick folds form, so the bending was not what kept them away: the folds' cause is elsewhere (the earlier note: they form and flatten while the cloth settles below 128 substeps).

**Cloth membrane: Blender's stretch and shear in our units, and the hang's sag.** Sterling saw that our hang's top edge ran nearly straight between the pins while Blender's sagged into a deep U. The two pins are exactly the edge's rest length apart, so the edge can sag only by stretching: measured on the 6e4960d meshes, Blender's top edge is 4.35 % longer than its rest length (41 % on the edges at the pins) and sags 13.1 % of the span; ours 1.7 % longer, sag 4.5 % (1.7 % in our 4x-substeps run). Blender's membrane was measured black-box (`bench-blender/membrane.py`, quality 5, 480 frames, at rest by frame 240) with a tensile strip (W x L, top row pinned, hanging; mean strain along the middle column) and an in-plane shear panel (L x H, left column pinned, cantilevered in its own plane; mean drop of the free end, shear-dominated since H > L):

| test | edge h | size | vertex mass m | result |
|---|---|---|---|---|
| tensile | 1 cm | 4 x 30 cm | 0.3 kg | strain 0.253 % |
| tensile | 1 cm | 4 x 30 cm | 0.15 kg | 0.126 % |
| tensile | 2 cm | 8 x 60 cm | 0.3 kg | 0.253 % |
| shear | 1 cm | 10 x 30 cm | 0.3 kg | drop 0.91 mm |
| shear | 1 cm | 10 x 30 cm | 0.15 kg | 0.46 mm |
| shear | 1 cm | 20 x 30 cm | 0.3 kg | 4.02 mm |
| shear | 2 cm | 20 x 60 cm | 0.3 kg | 1.83 mm |

Both are linear in the mass and follow a per-edge force: strain = (N·m·g) / T_B with T_B ≈ 18,200 N (default tension 15), and drop = m·g·L² / (2·h·S_B) with S_B ≈ 1,610 N (default shear 5). Against a weight of m·g/h² per area, Blender's cloth has membrane stiffness T_B/h and shear modulus S_B/h, so the same stiffness over weight for our density ρ is k = ρ·T_B·h/m (91 N/m on the 1 cm sheets) and G = ρ·S_B·h/m (8 N/m). The same two tests on our solver (the debug test `membrane_debug`, attachments off) give an effective shear modulus of `shear` / 4.3 (independent of `stretch`): `shear` 35 drops 0.96 mm (Blender 0.91) and on the 2 cm panel 69 drops 1.88 mm (1.83). Our tensile response is linear only while the stretch constraints converge: 0.367 x `stretch` up to about 100 N/m; above that, 32 substeps x 8 sweeps cap it (on the 1 cm strip `stretch` 248 gives 60 N/m, 1500 gives 76, the cotton default 5000 gives 94, Blender's 91). The rows therefore run `shear = 4.3·G` (`cloth::blender_material`, recorded in `extra`; 35 N/m on the 1 cm sheets) and keep the default `stretch`, which reproduces Blender's tensile strain at 1 cm (0.235 % against 0.253 %); a `stretch` set from k by the linear factor (248) would strain 0.37 %.

The sag itself was not stiffness: on the 1 m hang (240 frames, Blender's bending), ours sags 5.3 % with attachments as they were and 13.3 % (cotton) to 17.8 % (`stretch` 248, `shear` 35) without them. The long-range attachments kept every vertex within its rest distance of its pin, and the middle of the top edge needs 3.4 % more than that to sag 13 %: they made the cloth inextensible away from its pins. They now allow 10 % past the rest distance (`attachment_slack`, default 0.1): they still stop runaway stretch, and the edge can sag. With Blender's shear the hang's mesh edges stretch more, because soft diagonals no longer carry tension. Where it sits (p95 of the edge strain by rest distance from the nearest pin; Blender from its 6e4960d result, ours locally with `hang_debug`, 240 frames):

| | all edges | within 10 cm | 10 to 30 cm | beyond 30 cm | sag | time |
|---|---|---|---|---|---|---|
| Blender | 1.79 % | 16.0 % | 4.4 % | 1.25 % | 13.1 % | |
| ours, 8 sweeps (default) | 2.87 % | 23.8 % | 6.7 % | 1.73 % | 12.5 % | 1x |
| ours, 12 sweeps | 2.02 % | 23.0 % | 5.1 % | 1.26 % | 11.1 % | 1.46x |
| ours, 16 sweeps | 1.55 % | 22.6 % | 4.0 % | 0.98 % | 10.3 % | 1.93x |

Both concentrate strain at the pins, but ours is higher everywhere, not only there. Only 16 sweeps brings it under Blender's, at 1.93x the time, which would take the hang below 2x Blender's speed (3.3x and 2.4x at 8), and more sweeps also stiffen the sheet (less sag). The default stays 8 and the row stays "worse" on strain, with the sag matching: the next gap.

The hang row judges the sag (`quality.sag`: the largest distance of vertices 0..=100 from the line through the pins, over the span; within 3 points of Blender's).

**Cloth presets: Blender's fabrics in our units.** `cloth_simulate`'s `preset` (`meshforge::ops::cloth::presets`) gives Blender's five cloth presets and a wool, each calibrated on Blender 5.0.1 as a black box, locally on luzz (not timing runs; 1-minute load 14 to 21 while they ran). `cloth_presets.py` applies each preset through the public API (`bpy.ops.script.execute_preset` on Blender's own preset files, which we run but never read) and prints what Blender reports back:

| preset | quality | vertex mass (kg) | air damping | tension / compression | shear | bending | spring damping (tension, compression, shear / bending) |
|---|---|---|---|---|---|---|---|
| Cotton | 5 | 0.3 | 1 | 15 | 15 | 0.5 | 5 / 0.5 |
| Silk | 5 | 0.15 | 1 | 5 | 5 | 0.05 | 0 / 0.5 |
| Denim | 12 | 1 | 1 | 40 | 40 | 10 | 25 / 0.5 |
| Leather | 15 | 0.4 | 1 | 80 | 80 | 150 | 25 / 0.5 |
| Rubber | 7 | 3 | 1 | 15 | 15 | 25 | 25 / 0.5 |
| Wool (ours, set through the API) | 8 | 0.55 | 1 | 25 | 25 | 2.2 | 11 / 0.5 |

(The factory default cloth differs from Cotton only in shear, 5.) Blender has no wool preset: Wool is a Blender material whose every value is the geometric mean of Cotton's and Denim's, rounded (`cloth_presets.CUSTOM`): a medium fabric between the two, not a measured wool cloth. Swap it for a sourced fabric when we have one.

Each preset was measured with the same tests at 1 cm edges, each at its own quality: the tensile strip and in-plane shear panel of "Cloth membrane" at the preset's own vertex mass (480 frames, at rest by 240), a new free fall (`membrane.py fall`: a 10 x 10 cm panel, nothing pinned, mean fall speed every 6 frames over 3 s, fitted by `fall_fit.py`), and the cantilever of "Cloth bending" (10 cm overhang, 3840 frames, the mean of frames 1920, 2880 and 3841: the strip still creeps or swings by 1 to 3° late on) at two light test masses, `2.4e-4·s` and `6e-4·s` kg for bending stiffness `s`, since at a preset's own mass its bending length (3 mm for Cotton) is shorter than an edge. Logs: `bench-runs/cloth-materials/` in the workspace (`blender-presets.log`, `blender-cantilever.log`, `blender-membrane2.log`).

What the measurements say about Blender's cloth: (1) at rest its shape depends on vertex mass over stiffness (each preset's two cantilevers sit at 45 to 51° and 64 to 69°, its bending length following `c³ ∝ s/m` within about 15 %); (2) its air damping is a linear drag whose rate is `0.24·air/m` per second (fits within 0.005 m/s: 1.60 /s for Silk, 0.80 Cotton, 0.60 Leather, 0.44 Wool, 0.26 Denim, 0.082 Rubber; the spring dampings do not change a free fall); (3) its cloth falls at 0.58 g at quality 5 to 15 (0.68 g on Denim at 12), with or without air damping: its simulated time runs slower than the frames (at air 0 the speed grows 5.65 m/s per second). We keep real gravity and match the damping rate. (4) Silk, with no spring damping, never comes to rest as a cantilever at the test masses (its tip swings between -13° and 71°, also with 10x the mass at 1/10 the gravity), so its bending is not judged.

The conversion, per preset (`presets.rs`): our mass per area is Blender's vertex mass x 0.5 kg/m² per kg (the benchmark's own pair, Blender's 0.3 kg against our 0.15 kg/m²), so stiffness over weight is Blender's at 1 cm edges. Blender's cloth gets stiffer as its mesh gets coarser and ours does not, so the presets equal Blender's at that edge length only.

- `bend`: `B = ρ·|g|·c³` from Blender's bending length `c` at the test mass (Peirce), divided by our strip's own factor: converged (256 substeps), our 1 cm quad strip bends 4.1 to 4.3x stiffer than its nominal `bend` under Peirce's formula (at the nominal value it reads 15 to 18° where Peirce expects 45°), then trimmed 9 to 10 % so the tip angles match. The cantilevers run at 256 substeps because the test masses make the strip some 1000x stiffer for its weight than the preset: at the default 32 substeps every preset reads 44 to 52° whatever its `bend`. Silk's `bend` follows Cotton's ratio of `bend` to Blender bending (same quality). The bench's own conversion has its measured correction too ("Cloth bending at the bench's own scale").
- `stretch`, `shear`: matched to Blender's strain and drop at the default 32 substeps and 8 sweeps, which is how the presets run (both stiffen with more substeps: Cotton's drop is 0.44 mm at 32, 0.36 at 128, 0.35 at 256). At the defaults our strip's strain stops falling once `stretch` passes about 20000 (Cotton: 0.260 % at 20000, 0.259 % at 1e6): about 0.26 % for Cotton and Wool, 0.226 % for Leather, whose floor is lower (0.231 % at `shear` 766, 0.226 % at its 5000: its stiff shear accounts for only a little of the difference to Cotton's 0.259 %). Cotton, Wool and Leather, whose Blender strain is lower, sit at that floor with `stretch` 20000. Leather's shear is capped the same way (`shear` 5000 drops 0.142 mm; Blender 0.107).
- `damping`: Blender's measured rate, which ours is by definition (checked).

The calibration, ours against Blender (ours: the test `ops::cloth::presets::tests::presets_match_blender`, release build on luzz; it asserts every row within the stated tolerance or, for the marked gaps, at most their measured size):

| preset | ρ (kg/m²) | `stretch` | `shear` | `bend` (N·m) | `damping` | cantilever θ, light mass (ours / Blender) | heavier mass | tensile strain | shear drop (mm) | fall damping (1/s) |
|---|---|---|---|---|---|---|---|---|---|---|
| cotton | 0.15 | 20000 | 86.9 | 1.22e-8 | 0.804 | 50.5° / 50.6° | 69.4° / 68.9° | 0.259 % / 0.215 % (floor) | 0.429 / 0.427 | 0.804 / 0.804 |
| silk | 0.075 | 170 | 27.5 | 1.22e-9 | 1.604 | not judged | not judged | 0.327 % / 0.322 % | 0.635 / 0.641 | 1.606 / 1.604 |
| denim | 0.5 | 20000 | 223.5 | 3.09e-7 | 0.262 | 44.9° / 45.1° | 65.0° / 64.7° | 0.268 % / 0.268 % | 0.523 / 0.534 | 0.261 / 0.262 |
| leather | 0.2 | 20000 | 5000 | 4.73e-6 | 0.602 | 44.5° / 45.2° | 64.5° / 63.6° | 0.226 % / 0.054 % (floor) | 0.142 / 0.107 (cap) | 0.602 / 0.602 |
| rubber | 1.5 | 177 | 78.8 | 7.43e-7 | 0.082 | 45.9° / 47.1° | 65.6° / 64.3° | 2.105 % / 2.119 % | 0.433 / 0.429 | 0.082 / 0.082 |
| wool | 0.275 | 20000 | 143.8 | 6.66e-8 | 0.439 | 45.7° / 46.5° | 65.3° / 64.5° | 0.263 % / 0.236 % (floor) | 0.466 / 0.470 | 0.438 / 0.439 |

Tolerances: cantilever tip angle within 3° (worst: rubber 1.3°), tensile strain within 15 % (worst judged: silk 1.7 %), shear drop within 10 % (worst judged: denim 2.1 %), fall damping within 2 %. Not met: the three strain floors (Cotton +21 %, Wool +11 %, Leather 4.2x; 0.04, 0.03 and 0.17 percentage points, under 0.6 mm on the 30 cm strip) and Leather's shear (1.33x). Raising `substeps` stiffens the membrane past them (at 64 substeps Cotton's floor is about 0.07 %), but the presets are calibrated at 32 and get stiffer than Blender with more. Jersey stays hand-picked: Blender has no such preset. The bench rows still run Blender's factory-default cloth, not a preset; no per-preset bench rows yet.

**Cloth friction: Blender's collider friction as our Coulomb coefficient.** Measured black-box with an incline test (`bench-blender/friction.py`; ours: the debug test `friction_debug`, same geometry; `friction_fit.py` reads both): a 10 x 10 cm patch (1 cm edges, the rows' material: Blender quality 5, vertex mass 0.3 kg, collision distance 5 mm, collider outer thickness 1 mm; ours density 0.15 with `blender_material`'s bending and shear) starts at the origin on a plane tilted by θ, 96 frames, and the speed of its centroid down the slope over the last second is recorded. Blender 5.0.1, luzz, one thread. What we found:

- Blender's friction is the **collider's** `collision.cloth_friction` (default 5); the cloth's own `collision_settings.friction` changes nothing here (0, 5 and 80 give identical results, bit for bit).
- Below a breakaway angle Blender's patch creeps at a steady speed (0.5 to 0.7 mm/s per degree at collision quality 2, 0.1 at 5, whatever the friction); ours creeps too, `|g|·sin θ` per substep's duration (0.22 mm/s per degree at 32 substeps). Above it the patch accelerates. Breakaway is where the speed over the last second passes 1 cm/s (the rows' rest speed; bisection to 0.16°).
- The breakaway angle behaves like Coulomb friction, `tan θ = k·friction`, linear up to friction 40 and independent of the edge length (5 mm and 1 cm give the same angle); it rises with the collision quality and a little at lower vertex mass (0.15 kg: about 18 % higher):

| collider friction | collision quality | breakaway θ | tan θ |
|---|---|---|---|
| 2 | 2 | 0.70° | 0.012 |
| 5 (default) | 2 | 1.49° | 0.026 |
| 10 | 2 | 3.05° | 0.053 |
| 20 | 2 | 5.86° | 0.103 |
| 40 | 2 | 12.9° | 0.229 |
| 80 | 2 | 15.4° | 0.275 |
| 20 | 1 | 5.24° | 0.092 |
| 20 | 3 | 9.14° | 0.161 |
| 5 (default) | 5 | 2.58° | 0.045 |
| 20 | 5 | 10.2° | 0.181 |

- Above breakaway it slides like our Coulomb friction with `μ = tan θ_breakaway` (`friction_fit.py` on the quality 2 and 5 runs and ours, each normalised by its own side's frictionless slide at the same collision quality): against each solver's own frictionless slide, the speed ratios agree within about 0.1 from 3° to 45° at the defaults (Blender friction 5, quality 2 against our 0.026: 0.51, 0.63, 0.79, 0.81, 0.91, 0.89, 0.93, 0.95 at 4, 5, 7.5, 10, 15, 20, 30, 45°, ours 0.61, 0.69, 0.80, 0.85, 0.90, 0.92, 0.96, 0.98; quality 5 against 0.045: 0.33, 0.46, 0.65, 0.72, 0.82, 0.86, 0.91, 0.95, ours 0.35, 0.48, 0.67, 0.74, 0.83, 0.87, 0.92, 0.96), and up to friction 20 within about 0.1 to 20°. Higher frictions (40, 80) slow Blender's fast slides more than Coulomb does (friction 80 at 45°: 0.30 against our 0.61 at `μ` 0.39), which no single coefficient of ours reproduces; the rows do not use them.
- Not friction: Blender's frictionless slide (and free fall) is slower than ours: free fall 6.6 m/s over the fourth second against our 9.2, and the frictionless slide 0.6 times ours from 3° up (0.52 at 2°, less nearer flat). With air damping 0 Blender's patch falls at 0.576·|g| (5.65 m/s² at quality 2, 5 and 20, any vertex mass), and its air damping acts per vertex mass (air damping 1: 6.6 m/s over the fourth second at 0.3 kg, 3.5 at 0.15 kg). Not contact; the ratios above divide it out. The drag is matched in "Cloth air drag" below; the 0.576·|g| is not copied.
- Placing the patch 11 m from the origin (a first version of the test) gave both solvers speed plateaus and false sticking at slow speeds, near breakaway: single-precision positions there round away the small per-step speed change. The test now starts at the origin.

The rows therefore run `friction = k(quality)·5` (`cloth::blender_friction`; `extra.friction` records it), `k` 0.0046, 0.0052, 0.0080 and 0.0090 per unit at collision qualities 1, 2, 3 and 5 (interpolated between): 0.026 on the Cusick and table cloth rows, 0.045 on the sphere row (our default was 0.5). The hang row has no collider.

Logs (workspace, not in this repo): `bench-runs/cloth-friction-fb6fa40/` (`incline/`: every incline run of both sides as JSON lines, with the Blender logs; `rows-old/`, `rows-new/`: the local row runs' `meshforge.json` and `quality.log`; `sphere_debug.txt`).

Effect on the four rows (local, luzz, quality only: ours at fb6fa40, with `damping` still 1, against Blender's af293b5 meshes, `bench-quality`; ours with the old friction 0.5 reproduces the af293b5 boat numbers exactly; the calibrated damping's effect is in "Cloth air drag" below):

| row | friction | verdict | end speed ours / Blender | shape H (mean) vs Blender | other |
|---|---|---|---|---|---|
| sphere | 0.5 | worse | 0.035 / 0.007 m/s | 7.12 % (0.40 %) | self-x 3901 |
| sphere | 0.045 | worse | 0.048 / 0.007 | 5.93 % (0.38 %) | self-x 3531 |
| table cloth | 0.5 | no worse | 0.011 / 0.010 | 3.94 % (0.38 %) | |
| table cloth | 0.026 | **worse** (end speed) | 0.029 / 0.010 | 3.83 % (0.38 %) | |
| Cusick | 0.5 | worse (folds) | 0.000 / 0.002 | 2.74 % (0.26 %) | DC 0.079, rest frame 18, self-x 9 |
| Cusick | 0.026 | worse (folds) | 0.000 / 0.002 | 3.00 % (0.28 %) | DC 0.078, rest frame 21, self-x 2 |
| hang | either | worse (strain) | 0.015 / 0.018 | 3.55 % (0.65 %) | no collider: identical |

The calibrated friction brings both drapes closer to Blender's shape, and the table cloth row turns worse on its end speed (still moving at frame 72). The sphere's late motion is not at the contact: in `sphere_debug` (the same sheet, 240 frames) 97 % of the last frame's motion is more than 1 cm off the sphere, in the hanging corners, moving the same way frame after frame (cos 0.93 to 0.99), at both frictions (RMS at frame 240: 0.013 m/s at 0.045, 0.030 at 0.5; it swings between 0.017 and 0.030 over the last 100 frames, so one frame's speed is noisy). Friction cannot settle it; Blender's slower, more damped fall (0.576·|g|, air drag per vertex mass) is what settles its corners. The air drag is now matched ("Cloth air drag" below); the 0.576·|g| is not copied, so that part of the gap stays.

**Cloth air drag: Blender's air damping as our velocity damping, and its slower fall.** Measured black-box with free falls (`bench-blender/airdrag.py`: the 10 cm patch of the friction test, default cloth, no collider, 96 frames; ours: the debug test `airdrag_debug`; `airdrag_fit.py` fits `dv/dt = A - c·v` to the centroid's fall from frame 6 on). Blender 5.0.1, luzz, one thread, quality 5 unless noted:

| air damping | vertex mass (kg) | A / \|g\| | c (1/s) | c·m/air | speed over the 4th second (m/s) |
|---|---|---|---|---|---|
| 0 | 0.075 to 1.2 | 0.564 to 0.576 | 0.000 | | 19.4 to 19.8 |
| 0.5 | 0.15 / 0.3 / 0.6 / 1.2 | 0.574 to 0.576 | 0.800 / 0.399 / 0.200 / 0.100 | 0.240 | 6.61 / 10.6 / 14.2 / 16.7 |
| 1 | 0.15 / 0.3 / 0.6 / 1.2 | 0.571 to 0.576 | 1.587 / 0.797 / 0.399 / 0.200 | 0.239 | 3.52 / 6.62 / 10.6 / 14.2 |
| 2 | 0.15 / 0.3 / 0.6 / 1.2 | 0.567 to 0.575 | 3.152 / 1.591 / 0.797 / 0.399 | 0.236 to 0.239 | 1.77 / 3.52 / 6.62 / 10.6 |
| 5 | 0.15 / 0.3 / 0.6 / 1.2 | 0.561 to 0.574 | 7.792 / 3.952 / 1.986 / 0.996 | 0.234 to 0.239 | 0.71 / 1.41 / 2.82 / 5.47 |
| 1, 2, 5 | 0.075 | 0.45 to 0.51 | 2.83 / 5.19 / 12.4 | 0.19 to 0.21 | 1.77 / 0.88 / 0.35 |

- Blender's air damping is a linear drag per vertex mass: `c = 0.239·air_damping / m` (1/s). The linear fit leaves under 1 % residual at 0.3 kg and heavier at quality 5 (up to 7 % at 0.15 kg, 9 % at 0.075 kg; at quality 2 and 0.15 kg about 10 %), and `c` is the same for a patch falling flat or edge-on (1.592 and 0.798 against 1.587 and 0.797, so it acts on the whole velocity, not the normal component), for 5 mm and 1 cm edges, for a 20 cm patch and at quality 2 (within 4 %). At 0.075 kg it falls short of the formula: by about 7.5 % already at air damping 0.5 (`c` 1.47 against 1.59) and by up to about a fifth at 5.
- Our `damping` is that rate by construction (velocities scaled by `exp(-damping·h)` every substep); the same fit on our patch gives `c` 0.46, 0.82, 1.07 and 2.06 for `damping` 0.5, 0.797, 1 and 2 (single-precision noise: the fall reaches 30 m). The rows therefore run `damping = 0.239 × 1 / 0.3 = 0.797` (`BLENDER_AIR_DRAG` in meshforge-bench's `cloth.rs`; `extra.damping` records it); our default was 1.
- **Known difference, not copied: Blender's default cloth falls at 0.576·|g|.** With no air damping its acceleration is 5.65 m/s² at every vertex mass and at quality 2, 5 and 20, so it is not drag (the factor is not universal: the Denim preset, quality 12, falls at 0.68·|g|, "Cloth presets" above); it reads as a property of Blender's integrator rather than of the cloth. Ours falls at |g|. Matching it would make our cloth fall wrong, so we do not: with the same drag rate, Blender's terminal speed is 0.576 of ours (7.1 against 12.3 m/s at the rows' 0.797/s), and its motions under gravity are slower than ours by about that factor.

Effect on the four rows (local, luzz, quality only, against Blender's af293b5 meshes; both with the calibrated friction, `damping` 1 is fb6fa40):

| row | damping | verdict | end speed ours / Blender | shape H (mean) vs Blender | other |
|---|---|---|---|---|---|
| sphere | 1 | worse | 0.048 / 0.007 m/s | 5.93 % (0.38 %) | self-x 3531 |
| sphere | 0.797 | worse | 0.033 / 0.007 | 5.68 % (0.38 %) | self-x 3888 |
| table cloth | 1 | worse (end speed) | 0.029 / 0.010 | 3.83 % (0.38 %) | |
| table cloth | 0.797 | worse (end speed) | 0.032 / 0.010 | 4.08 % (0.36 %) | |
| Cusick | 1 | worse (folds) | 0.000 / 0.002 | 3.00 % (0.28 %) | DC 0.078, fold 2.5 mm, self-x 2 |
| Cusick | 0.797 | worse (folds) | 0.000 / 0.002 | 2.94 % (0.26 %) | DC 0.079, fold 2.3 mm, self-x 9 |
| hang | 1 | worse (strain) | 0.015 / 0.018 | 3.55 % (0.65 %) | sag 12.4 %, p95 strain 3.05 % |
| hang | 0.797 | worse (strain) | 0.020 / 0.018 | 5.07 % (1.03 %) | sag 12.4 %, p95 strain 3.06 % |

No verdict changes. The matched drag is a little lighter than our old default, so the rows move a little more: the hang's end speed passes Blender's (still within the 2x rule) and its shape drifts from Blender's (within the row's 10 % limit), and the table cloth stays worse on end speed. The sphere's end speed falls (0.048 to 0.033 m/s) but its last-frame speed swings by that much from frame to frame ("Cloth friction" above). With drag and friction both matched, what remains between our sheets and Blender's settling is the 0.576·|g| fall, which we do not copy.

Logs (workspace, not in this repo): `bench-runs/cloth-air-drag-f3436a3/` (`freefall/`: the free falls of both sides as JSON lines, with the Blender logs; `rows/`: the local row runs' `meshforge.json` and `quality.log`).

**Crossings over the last frames.** One frame's count of crossing face pairs jumps by 2x from frame to frame while folds slide, so each side also writes its last 24 frames (`<case>.tail.f32`: ours from an untimed re-run of the same deterministic simulation, checked to end where the timed run did; Blender's read each frame outside its timed `frame_set`, like the speeds, kept on the dumped repeat only and never in the memory pass), and bench-quality reports the mean (and min and max) crossing pairs over them next to the end frame's count: `self-x 109 / 0 (last 24: mean ... / ...)`, `metrics.self_intersections_tail`. The verdict still judges the end frame's count. Cost: with `--mesh-out`, one extra untimed run of each cloth row on our side (about +116 s on the sphere drape, +8 s on the table cloth).

**Judged shapes and end speed.** Every cloth row also compares the RMS speed at the last frame: ours is worse when it is more than twice Blender's and above `rest_speed`. A case may set `quality.max_shape_vs_blender_pct` (Hausdorff between the two results, % of the diagonal; the hang row: 10, since it runs to rest) and `quality.cusick.max_dc_diff` (the Cusick row: 0.05). Every cloth row also judges compression (p95 of `max(0, 1 - l/l0)` over the edges, no higher than Blender's or 1 %), and the Cusick row the folds themselves: `max_node_diff` (4: at most 4 nodes from Blender's count) and `min_fold_depth_ratio` (0.5: the deepest fold of the outline, a smoothed radius against the lowest within 20°, at least half of Blender's), so a rim that compresses smoothly instead of folding cannot pass on its drape coefficient alone. Measured on the a7729c3 meshes: ours 0 nodes and 2.1 mm against Blender's 11 and 4.5 mm (worse); ours at 4x substeps 15 nodes and 5.0 mm. Locally (`cusick_debug`, rim amplitude) the folds form at every setting (about 2.5 mm one second in) and flatten while the cloth settles below 128 substeps; more stretch sweeps (32), softer compression (to 1 %), damping 0 or no attachments do not keep them. That is still open.

**Rows at af293b5** (boat, default size: 4 vCPU AMD EPYC, `--threads 4` on both sides, Blender 5.0.1; 2 rounds, order alternated; 1-minute load at each row's start 0.86 to 1.00; the quality metrics are identical in both rounds). Speed is Blender's median over ours; memory is the op's peak extra, the median of the two rounds (ours / Blender; per round, sphere Blender 434 / 416 MiB). Speeds in brackets do not count toward the speed claim: their row is "worse".

| case | ours (ms) r1 / r2 | Blender (ms) r1 / r2 | speed r1 / r2 | memory (MiB) | verdict | measured (ours / Blender) |
|---|---|---|---|---|---|---|
| `cloth_hang_2pin_10k` | 11,857 / 12,202 | 39,795 / 35,051 | [3.36x / 2.87x] | 6 / 94 | worse | sag 12.4 % / 13.1 % (passes); p95 strain 3.05 % / 1.88 %; self-x 0 / 0; end speed 0.015 / 0.018 m/s |
| `cloth_cusick_10k` | 14,939 / 14,045 | 47,719 / 46,469 | [3.19x / 3.31x] | 4 / 99 | worse | nodes 0 / 11; DC 0.079 / 0.103; fold 2.4 / 4.5 mm; self-x 9 / 0; p95 strain 1.36 % / 0.84 % |
| `cloth_tablecloth_20k` | 9,392 / 8,406 | 23,908 / 21,312 | [2.55x / 2.54x] | 10 / 87 | worse since fb6fa40 (was no worse) | p95 strain 0.92 % / 2.36 %; self-x 0 / 578 |
| `cloth_drape_sphere_40k` | 48,681 / 48,449 | 252,430 / 253,167 | [5.19x / 5.23x] | 20 / 425 | worse | still moving at the last frame: 0.035 / 0.007 m/s; p95 strain 3.31 % / 3.27 %; self-x 3901 / 10632; shape vs Blender H 7.1 % |

With the calibrated friction (fb6fa40, "Cloth friction" above) the table cloth row reads "worse": it is still moving at frame 72 (end speed 0.029 / 0.010 m/s at fb6fa40, `damping` 1; 0.032 / 0.010 at f3436a3 with the calibrated `damping` 0.797; both local), so its speed is bracketed here until the next rows run. The other three verdicts are unchanged.

The sphere row changed with Blender's shear: before it (6e4960d, cotton's shear) our sheet came to rest at frame 140 with p95 strain 2.27 % and read "no worse"; with the calibrated `shear` 34.6 it is still moving at frame 240 and its strain is a little above Blender's. The hang now sags like Blender's (the top-edge close-up on the sheet) and fails only on strain. Our 4x-substeps hang run keeps a nearly straight top edge (5.3 % Hausdorff from our 32-substep result): more substeps stiffen the attachments even with the slack. Next: the sphere's settling, then the Cusick folds and the hang strain.

**Rows at c99de59, self-collision on both sides** (boat, two default VMs: 4 vCPU AMD EPYC, `--threads 4` on both sides, Blender 5.0.1; VM A ran the hang, Cusick and table cloth rows, VM B the sphere, each row's two sides on the same VM; 1-minute load 0.90 to 0.98 when each row started and 0.90 to 1.00 when each Blender run started; 1.75 to 2.72 at each side's end, from its own threads). Both sides collide the cloth with itself: ours `self_collision` (on in the bench, off by default in the library), Blender `use_self_collision` with `self_distance_min` set to our contact distance (`blender_bench.py`'s `_self_radius`, the same formula; matched within 0.1 % on every row, and `compare.py` now fails a board whose two distances differ by more than 1 %) and `self_friction` 5, the collider friction that our 0.026 / 0.045 are calibrated from (self-contact friction itself is not measured). **Blender's figures are n = 1**: one run per row, no warmup, no repeats, and no 4x-steps reference run (its own convergence check is skipped; ours is kept); ours are the median of three after a warmup. Memory is each process's maximum resident set (`/usr/bin/time`), Blender's from its timed run, ours over the warmup, repeats and memory pass; the op's peak extra for ours in brackets (Blender's was not measured in this run). Speeds in brackets do not count toward the speed claim: every row is "worse".

| case | ours (ms) | Blender (ms), n = 1 | speed | max RSS (MiB) ours [op extra] / Blender | verdict | measured (ours / Blender) |
|---|---|---|---|---|---|---|
| `cloth_hang_2pin_10k` | 11,627 (9,957 / 11,627 / 13,774) | 45,641 | [3.93x] | 19.7 [10.3] / 493.5 | worse: p95 strain | p95 strain 3.05 % / 1.89 %; sag 12.3 % / 13.1 %; self-x 0 / 0; end speed 0.018 / 0.027 m/s; H 3.81 % |
| `cloth_cusick_10k` | 10,430 (10,430 / 10,338 / 10,509) | 45,463 | [4.36x] | 17.1 [7.9] / 492.2 | worse: nodes (more than 4 apart), fold depth (under half), p95 strain | nodes 0 / 13; DC 0.077 / 0.113; fold 2.4 / 5.4 mm; p95 strain 1.44 % / 0.92 %; self-x 0 / 0; H 2.84 % |
| `cloth_tablecloth_20k` | 7,689 (7,689 / 8,523 / 7,469) | 46,149 | [6.00x] | 31.4 [19.3] / 485.4 | worse: self-x, end speed | self-x 109 / 0; end speed 0.027 / 0.009 m/s (Blender at rest at frame 52); p95 strain 0.91 % / 2.86 %; H 3.49 % |
| `cloth_drape_sphere_40k` | 116,037 (111,265 / 116,037 / 117,240) | 786,064 | [6.77x] | 66.9 [49.0] / 981.6 | worse: self-x, shape (H over the 12 % limit) | self-x 7,176 / 648; p95 strain 3.75 % / 12.85 %; compression 0.24 % / 2.37 %; end speed 0.012 / 0.036 m/s (ours at rest at frame 222); H 15.13 % |

(H: Hausdorff between ours and Blender's result, % of the diagonal; no penetrations on either side.) With its self-collision on, Blender's table cloth and sphere lose their crossings (578 to 0, 10,632 to 648) and take about 2x and 3x longer than at af293b5 (46 s against 21 to 24 s; 786 s against 252 s); ours crosses more than Blender's on both, so both rows are worse on self-intersection. **Ours crosses more with its self-collision on than off.** The same commit run locally both ways (4e9048c, luzz, quality only, judged against these Blender meshes; logs `bench-runs/parity-cloth-onoff-4e9048c/`): table cloth 109 crossing pairs on against 51 off (end speed 0.027 / 0.032 m/s, H 3.49 / 3.42 %), sphere drape 7,176 on against 3,776 off (p95 strain 3.75 / 3.30 %, end speed 0.012 / 0.038 m/s, H 15.1 / 16.0 %). So `self_collision` is off by default (as in Blender) until it crosses less; the bench still runs it on both sides, so these rows compare the two self-collisions. Its sphere sheet strains far more than ours with self-collision on (p95 12.85 %), and the two shapes are 15 % of the diagonal apart (7.1 % at af293b5). A local probe before the distances were matched (luzz, 2 threads, `nice`, loaded; not a board figure): Blender's table cloth at its default self distance (0.015 m) took 998.8 s with self-collision against 42.2 s without. Logs (workspace): `bench-runs/parity-cloth-selfon-c99de59/` (`A/`, `B/`: `boat.log` with every row's load lines and both sides' `/usr/bin/time`; the decoded results under `A/retime/retime/` and `B/retime/retime/`); the probe in `bench-runs/parity-cloth-selfcol-rebase/blender-probe/`.

**Self-collision after selfcol-skip** (ours only, quality and time, not a board row). Our self-collision now keeps each pair's side across list rebuilds (a new pair takes the side it is on) and stops enforcing pairs in regions that have passed through the cloth (edges through triangles cut the cloth; every piece but the largest has crossed; the analysis also runs before the first build; after Baraff, Witkin and Kass 2003, without their push back). One farm job (eb963204, k2n11-vin, 4 threads, one run per row, shared host: 1-minute load 3.88 at the start, 2.92 at the end, so the times are indicative), the bench's own cases, every run in the same job: "before" is main 24c6dce2 and "now" is selfcol-skip cd0a1d8 (on main c575b914, whose stretch-block change leaves these two cases bit-identical), each with the per-frame crossing lines added (scratch branches `cloth-onbase-dbg` 8ede0a3d and `selfcol-skip-meas` 1ea097ac); crossing face pairs at the end frame / mean over the last 24 frames:

| case | off | on, before | on, now | Blender on (c99de59) |
|---|---|---|---|---|
| `cloth_tablecloth_20k` | 51 / 52.4, 10.3 s | 109 / 123.7, 12.1 s | 50 / 39.8, 14.1 s | 0 |
| `cloth_drape_sphere_40k` | 3,776 / 3,912.8, 60.3 s | 7,176 / 7,208.5, 159.4 s | 1,810 / 1,802.0, 181.4 s | 648 |

So self-collision on now crosses less than before on both cases and less than off on both over the last 24 frames (the table's end frame is about even: 50 against 51), at 1.14x to 1.16x the time of before, but **still more than Blender's** on both. Logs (workspace) `bench-runs/selfcol-skip/farm-meas2.log`; the loops that led here in `bench-runs/untangle-loop1b/` and `bench-runs/untangle-loop2/`. Tried and dropped on the way: holding crossed pairs on the other side (diverges); pushing crossed vertices back by at most a tenth of the contact distance per substep (sphere 2,645, table 147); giving no side to a new pair closer than the contact distance (sphere 1,269, table 72, but resting layers then sink through each other when a simulation starts or resumes); and restoring a released pair's side from the positions at the last build (sphere 1,566 / 1,491.6, table 37 / 33.4 in job b07ccbaa, but that can be the crossed side, pushing the vertex back through).

| case | cloth | colliders | frames |
|---|---|---|---|
| `cloth_hang_2pin_10k` | `grid` n=100, 1 m, z = 1, corners 0 and 100 pinned | none | 240 (10 s, to rest) |
| `cloth_drape_sphere_40k` | `grid` n=200, 2 m, z = 0.6 | `uv_sphere` 64 x 32, r = 0.5 | 240 (10 s, to rest) |
| `cloth_cusick_10k` | `disc` 50 rings x 200, r = 0.15 (30 cm specimen), z = 0.006; the centre within r = 0.09 pinned (`pins: {radius_xy}`: the standard clamps the specimen between two 18 cm discs) | pedestal `cylinder` r = 0.09 (18 cm), top at z = 0 | 240 (10 s, to rest) |
| `cloth_tablecloth_20k` | `grid` n=140, 1.6 m, z = 0.81 | table `cylinder` r = 0.5, h = 0.8, top at z = 0.8 | 72 (3 s) |

**Blender's sphere drape needs `collision_quality` 5.** At its default 2 (the first gate, 178c99d), Blender's 1 cm cloth passed through the sphere: measured locally (Blender 5.0.1, `-b -t 2`, the same sheet and sphere), 4590 vertices were inside the sphere at frame 16 and 7122 at frame 24, then the sheet fell free (RMS speed 5.8 m/s and rising at frame 72, 448 % Hausdorff from its own 4x-steps run; its 0.07 % strain was a falling sheet's). With `collision_quality` 5 no vertex entered the sphere and the sheet settled (RMS 0.07 m/s at frame 72). On a 5 cm grid (n = 40) quality 2 was enough, so the tunnelling comes with the finer mesh. The other cloth rows pass their checks at 2 and keep it.

### Cloth look (thickness, subdivision, normals after the simulation)

`cloth_look.py` is Blender's equivalent of `ops::cloth::apply_look` (the
`cloth-look` bench bin): Subdivision Surface (Catmull-Clark, level 1, not the
limit surface), Solidify (0.003 m, offset 0, rim fill, no even thickness)
and Shade Auto Smooth (Smooth by Angle, 30°), evaluated into a new mesh and
its corner normals read. The modifiers are switched on inside the timed part
(the shading operator evaluates the depsgraph, which would otherwise leave
only a copy to time). Both sides take the same input: our raw drape of each
cloth row (parity-cloth af293b5 meshes).

Like for like (Blender's Smooth by Angle 30° against our `Auto(30)`
normals, which is what `cloth_simulate` with a look plus `export_glb`'s
default normals does): one boat default VM (4 vCPU AMD EPYC, 4 threads
both sides, 3 rounds of 7 repeats in alternating order, 1-minute load
0.69 at the start, at most 0.95 at each row's start, at most 1.27 at a
row's end (round 1 table cloth, Blender side), 0.94 at the end),
meshforge 0304669, median of the rounds' medians, ms. "Smooth shells" is
our default library look (`LookNormals::SmoothShells`: no angle test, flat
rims), timed in the same rounds:

| row | out faces | meshforge Auto(30) | meshforge smooth shells | Blender | Blender / ours Auto(30) | Blender / ours smooth shells |
|---|---|---|---|---|---|---|
| hang 10k | 80,800 | 11.5 | 6.5 | 14.4 | 1.26x | 2.21x |
| Cusick 10k | 80,000 | 11.1 | 6.9 | 14.9 | 1.34x | 2.15x |
| table cloth 20k | 157,920 | 23.5 | 14.4 | 31.3 | 1.34x | 2.18x |
| sphere drape 40k | 321,600 | 47.1 | 37.7 | 60.4 | 1.28x | 1.60x |

`corner_normals` now tests each edge's angle once, walks and sums each fan
once and normalises each half-edge direction once (same bits as before: the four
Auto(30) outputs hash the same, and a test compares it bit for bit with
the union-find version (still used single-threaded and in wasm) on 12
meshes, among them two 3,000-segment poles and a pinched vertex, and 7
modes). The run before it
(c73e510, another default VM, noisier) had Auto(30) at 14.6 / 23.5 / 50.5
/ 84.4 ms against Blender's 22.4 / 20.4 / 52.9 / 123.8 (1.53x, 0.87x,
1.05x, 1.47x); absolute times differ between VMs, so compare ratios within
one run.
An earlier run at 4cfa984 (smooth shells only, another VM) gave 21.6 /
20.5 / 37.2 / 80.1 ms against Blender's 33.1 / 28.2 / 64.7 / 121.8.

Before the solidify speed-up (7bb22ac, another default VM, noisier: ours on
the Cusick row 23-74 ms across rounds) the rows were 28.4 / 49.5 / 68.8 /
142.6 ms against Blender's 33.9 / 26.3 / 58.6 / 111.4 (1.2x, 0.53x, 0.85x,
0.78x). Solidify was most of our time; it now hands the builder its edge
pairing (closed results are numbered directly), the look computes the
vertex normals once, and vertex normals of subdivided meshes gather each
one-ring.

## Drape rows (wave 5, S1): a garment or cloth settled onto a body or a prop

Seven `op: "cloth"` cases (phase `drape-s1`, one `drape-s1b`, one `drape-s1c`) measure draping, all but the last before any drape-specific code: the same solvers and the same calibration as the cloth rows above (Blender's Cloth and Collision modifiers at quality 5, collision quality 2, vertex mass 0.3 kg; ours at 32 substeps with Blender's material in our units), self-collision on on both sides.

| case | cloth | collider | what it tests |
|---|---|---|---|
| `cloth_drape_body_poncho_5k` | `annulus` 32 x 160 (5,280 vertices), neck hole 12 cm, 55 cm out, 3 cm above the shoulders | the CC0 MakeHuman body (`obj_zup` of `body_game.obj`, 15k triangles), an invisible collider | a garment on a body: shoulders, arms in A-pose (cloth caught between arm and torso), 4 s |
| `cloth_drape_body_poncho_5k_cq5` | the same | the same | the same at Blender collision quality 5 (ours: friction calibrated for it); at quality 2 Blender's poncho slid off the body |
| `cloth_drape_body_poncho_5k_cq5_layer` | the same | the body plus its CC0 base layer (`top.obj`, `shorts.obj`) as two more colliders | the cq5 row with the layer under the garment a collider too (phase `drape-s1b`): show-through on both sides when neither solver can sink the poncho into the layer |
| `cloth_drape_body_poncho_5k_cq5_plan` | the same | the body only (Blender: the same scene as the cq5 row) | ours with the drape plan (phase `drape-s1c`, `op_params.meshforge.plan`, bench code: meshforge-bench `cloth.rs` `Plan`; no library default changes): below |
| `cloth_drape_robot_cape_4k` | `grid` 64 (4,225 vertices), 80 cm, front row pinned just behind the head | a synthetic robot of six separate `box` colliders (torso, head, arms, legs) | a cape falling from horizontal onto a hard-edged back, 5 s |
| `cloth_drape_table_square_10k` | `grid` 100 (10,201 vertices), 1.4 m | a square 90 cm table: top and four legs, separate `box` colliders | corner folds on a box edge, 4 s |
| `cloth_drape_pinch_gap_2k6` | `grid` 50 (2,601 vertices), 50 cm | two square bars turned 45° whose ridges leave a 4 mm gap at the bottom of the V (under two collision distances) | hard pose (thighs touching, abstracted): cloth caught between two surfaces must neither explode nor hang; reports what is left, 4 s |

**The drape plan row** (`cloth_drape_body_poncho_5k_cq5_plan`, wave 5 S1c). Ours does not simulate the 5.3k poncho. It simulates a 1.6k proxy annulus (16 rings x 96 segments) at 64 substeps, damping x4, self-collision with rest exclusion, and a clearance as its thickness. The clearance is the CC0 base layer's p95 offset from the body (about 13 mm; `clearance_from`). At the end it places the 5.3k poncho on the proxy: bilinear in the proxy quad holding each fine rest point, then pushed out of the body to the clearance. Timed: building the colliders, the proxy's simulation and its frames, and the follow. Prepared untimed, before the clock starts (and left out of `setup_ms` too): the body's distance target, the clearance (each base-layer vertex's signed distance to the body, sorted for the p95) and the proxy annulus. `frame_ms`, `rms_speed`, `rest_frame`, `self_report` (so its `p95_strain`) and `constraints` are the proxy's (`extra.plan` says so). **The two sides do not have the same clearance.** Blender's side is the cq5 scene: the body only, at the case's 5 mm. Ours keeps the poncho about 13 mm off the body, taken from the base layer. So show-through and crossings favour ours on this row. The fair reference for show-through is Blender with the layer as a collider, `cloth_drape_body_poncho_5k_cq5_layer`: 0.5 % on Blender's side (4.9 % on the body-only cq5 row; drape-s1b r1-r3). In the lab (bench-weights `--drape s1c`, one boat VM, one thread, `8678d409`) this takes 12.0 s native and 12.6 s wasm to rest at frame 84. It leaves 0 body crossings, 0 self-crossings, 0.4-0.5 % show-through, and p95 compression 7.8 %: the fine mesh lies on the chords of the flat proxy quads, so it is shorter than its rest. Twelve frames of relax on the fine mesh (about 6 s more, for a background pass) bring compression to 0.06 %. The fine mesh with the same settings takes 123 s and slides off one shoulder.

**The bench judges this row WORSE than Blender on compression** (drape-s1b r5, `9ec5d6cb`, one boat VM): p95 compression 7.72 % for ours against 2.09 % for Blender. It comes from the follow, which lays the fine poncho on the chords of the flat proxy quads. The 12-frame relax that removes it (0.06 % in the lab, about 6 s more) is **not** in the row. Same run, ours / Blender: body crossings 0 / 0, self-crossings 0 / 1, show-through 0.4 % / 4.9 % (not like for like: see above; with the layer as a collider, Blender gets 0.5 %), p95 strain 7.81 % / 33.74 %, rest frame 51 (the proxy's) / none.

What is not yet Blender's equal (measured with the lab and Blender's GLB, `8678d409`):
- **The neckline's width.** Ours sits at 11.5 cm radius, about its 12 cm rest circle, with its length almost unchanged (+4 %). Blender's is 7.7 cm and 50 % longer in 3D: it buckles into vertical waves and gathers at the neck. The height matches (0.558 against 0.562 m). A proxy finer only at the neck (11.8 cm) and the neck ring held to its rest length (11.5 cm) did not change it.
- **A cape on box edges.** A coarse proxy's quads (25 mm on the robot cape) straddle the boxes' edges: the 1.1k proxy has 68 body crossings, and the follow's push-out leaves 4. Vertex contact cannot catch an edge between vertices.

**Quality keys** (`cloth_quality.rs`, on top of the cloth rows' checks):
- `quality.body_crossings`: each side's cloth/collider triangle pairs that pass through each other (`ops::fit::poke_through`, summed over the colliders). Judged: ours more than Blender's is worse.
- `quality.at_rest`: each side's rest frame (the same rms-speed rule as the cloth rows). Judged: ours not at rest within the run is worse.
- `quality.layers` (`[{path, offset}]`, OBJs in the repository turned Z up like `obj_zup`): the layer under the garment, the CC0 base layer on the poncho rows. Reported (not judged), the same on both sides: the **show-through** share, the garment's area (per triangle, at its centroid) that lies closer to the body than the layer there plus the clearance (`op_params.thickness`), or closer than the clearance where no layer covers the body (the layer covers a body point when its closest point is within 1.5 cm). On the rows whose colliders are the bare body only, the drawn layer can show through a garment that has no body crossing; `cloth_drape_body_poncho_5k_cq5_layer` makes the layer a collider on both sides.

The strain gate is the cloth rows' gate, unchanged (p95 strain no worse than Blender's or under 1 %). Hausdorff to Blender's rest shape is reported, not judged.

**Pictures:** `drape-pics` (meshforge-bench) writes each side's rest result with its colliders as a GLB (turned back to Y up) for `meshforge preview --views front,side,back --style beauty`. The CC0 body is drawn as a plain grey stand-in and always wears its base layer (`shorts.obj`, `top.obj`). Any other body is not drawn. Boxes and tables are drawn grey.

## Hair (parity wave): generate and interpolate strands

Two cases (`"phase": "parity-hair"`) time strands on a surface: the input is the UV sphere generator (128 x 64, r 1, 16,384 faces); the output is curves, so `output_counts` are curve counts (`verts` = points, `edges` = segments, `faces` = strands) and `count_tolerance` is 2% (Blender's root count is random around the target).

| case | meshforge (timed) | Blender (timed) | how the two were matched |
|---|---|---|---|
| `fur_generate_100k` | `strands::Surface::new` + `strands::generate`: 100,000 strands (exact), 8 points, length 0.1, seed 1 | a hair curves object whose geometry nodes modifier runs Blender's bundled **Generate Hair Curves** node group (Essentials asset `procedural_hair_node_assets.blend`, appended by name; its node tree is never opened): Surface = the sphere, Density = 100,000 / surface area, Hair Length 0.1, Control Points 8, Viewport Amount 1, Distribution Random (default); timed: depsgraph evaluation + reading every point position | same surface, same expected count, points and length; random roots differ, so distributions are compared |
| `hair_interpolate_1m` | `strands::interpolate`: 1,000,000 children from 2,000 guides (each side's own generated guides, untimed), 4 guides per child, follow normal off, part by islands | **Interpolate Hair Curves** node group on a new hair object: Geometry = Object Info of the applied guides (2,000 strands from Generate Hair Curves, applied untimed), Surface = the sphere, Density = 1,000,000 / area, Interpolation Guides 4, Follow Surface Normal off, Part by Mesh Islands on, Viewport Amount 1; timed as above | same counts, guides per child and options; follow normal is off on both sides because with it on, Blender 5.0.1's children on this sphere point into the surface (tips at radius 0.9 instead of 1.1, measured with and without a UV map) |

Both sides write the strands (and for interpolate the guides) untimed as `<case>.mfhc` / `<case>.guides.mfhc` (format: `crates/meshforge-bench/src/curvefile.rs`). `bench-quality` measures both with the same code (`meshforge::strands::metrics` and a BVH of the input): root distance to the surface (max, mean), root-density evenness (CV of the 8-nearest-neighbour density estimate), minimum and mean root spacing, lengths and the length error against the target (generate), and child-to-guide shape deviation against each side's own guides (interpolate). Verdict "within tolerance" when no measure is worse than Blender's (roots: within 1e-5 or no worse; density CV: within 5%; length error: within 1e-5 or no worse; deviation: within 10% + 1e-4).
## Hair: `hair_cards` (parity)

**Input `strands_ball`** (`strands`, `points`, `clumps`): clumped strands on
a ball, built by the op on both sides before the clock starts (mirrors:
`strands_ball` in blender_bench.py, `meshforge::hair_cards::synth::clumped_ball`; bench module
`crates/meshforge-bench/src/hair_cards.rs`).
Strand `i` of `n`, point `k` of `p`, `t = k / (p - 1)`, in f64:

* root direction `d_i`: `y = 1 - 1.2 (i + 0.5) / n`, `r = sqrt(1 - y^2)`,
  `phi = 2.399963229728653 i`, `d = (r cos phi, y, r sin phi)`; root `0.1 d`;
* clump guide `g`: the nearest of `clumps` directions made by the same
  formula with `n = clumps` (ties: lowest index);
* length `L_i = 0.25 (0.8 + 0.2 frac(0.6180339887 i))`;
* `shape(d, L, t) = 0.1 d + L (0.35 t d + (0, -0.8 t^2, 0))`;
* point `= shape(d_g, L_i, t) + 0.1 (d_i - d_g)(1 - 0.75 t) + 0.004 sin(12 t + g) (-d_i.z, 0, d_i.x)`;
* radius 0.00004 at the root, 0.00001 at the tip (ours; Blender's ribbon
  width is `op_params.ribbon_width` = the root diameter).

**Ops.** Blender has no strand-to-card clustering. Its closest built-in
path is one flat ribbon per strand: a hair Curves object with a geometry
nodes modifier (Curve to Mesh, Curve Line profile, no caps); timed: the
depsgraph evaluation and reading the mesh from `Object.evaluated_geometry()`
(Curves objects have no `new_from_object` path). Ours,
`hair_cards::cards_from_strands`, clusters the strands and builds cards at
three levels of detail (timed: all three). The outputs differ in kind:
Blender's mesh has `strands x (points - 1) x 2` triangles; ours has a
few thousand. Quality is reported, not gated, for this row: triangles per
level and the silhouette IoU and coverage of each level against the strands
(4 orthographic views at 512 px, cards opaque). Blender's ribbons match the strand silhouette by construction.
The row also reports, untimed, our texture bake (`bake_ms`, 1024 x 512)
and the silhouette of the finest level with the baked alpha applied
(`textured_lod0`, at cutoff 1/255 and 0.5).

### Hair-card bake (`hair_cards_bake_50k_careful`, `hair_cards_bake_50k_ss4`, `hair_cards_bake_50k`)

The same `strands_ball` strands baked onto the same cards. The cards are
our finest level (default options), written once per run by
`meshforge-bench --write-inputs` as `<case>.glb` (positions, normals, atlas
`uv0`; both sides record its sha256) and imported by Blender untimed. The
glTF importer turns the cards from Y-up to Z-up, so Blender builds the
strands in the same space. An untimed check stops the run unless the
median distance from a card vertex to the nearest strand point is under
a quarter of the cage (0.02) and under a quarter of the same distance with
the swap undone (measured: 0.0008 against 0.0213). (Before the fix
every card sat rotated 90 degrees away from its strands, and all earlier
Blender numbers on these rows were wrong.)

Blender's path for "strands to a card texture" is a Cycles bake, selected
to active. Cycles bakes only from meshes (a hair Curves object as the
selected source is refused: "not a mesh"), so the strands are closed
hexagonal tubes with the strands' tapering radius (`radius_root` 0.00004
to `radius_tip` 0.00001; `tube_sides` 6), built untimed. The cards are
active, with one image texture (`size` 1024 x 512, float, non-colour), and
the tubes emit white: an EMIT bake with `cage_extrusion` = `extrusion`
(0.02), `max_ray_distance` 0.04, margin 0, one sample. Cycles bakes one ray
per texel centre, so a 1x map is 0 or 1 per texel; `supersample` s bakes an
s-times wider and taller image and box-averages each s x s block untimed.
Timed: the bake operator (scene sync, BVH build, bake). Ours, timed:
`hair_cards::bake::bake` of the finest level (colour, flow, depth,
root-tip, id and alpha maps from the member strands of up to 6 cards per
atlas cell, mapped into card space; alpha is the union of those strands'
coverage; the cards are built before the clock).
The output is a coverage map, so both sides report its texels as the
output counts (the claim row bakes onto a subset of the cards).

Three rows:

- `hair_cards_bake_50k_careful` (**speed claim**, shown separately, out
  of the board means: `"board": "coverage_caveat"`): what a careful user
  bakes. The active object is the cards our bake uses, up to 6 per atlas
  cell, joined (`blender_cards_per_cell` 6: `--write-inputs` writes only
  those cards), every strand selected, 4x supersampled.
- `hair_cards_bake_50k_ss4` and `hair_cards_bake_50k` (`"board":
  "reference"`: bracketed, out of the geometric mean, no speed claim):
  every card is active, so each atlas cell (shared by about 125 cards) is
  baked from every card that uses it in turn, each overwriting the last;
  at 4x and at 1x.

Quality, per row against **that row's own Blender output**: the cards
textured with each side's coverage (our alpha, Blender's red channel)
against the strands, 4 orthographic views at 512 px.
Judged: silhouette IoU at alpha cutoffs 1/255, 0.3 (the `hair_cards`
material's cutoff) and 0.5, ours no lower than Blender's minus 0.005 at
each: "no worse on silhouette IoU". That is all the verdict says, and only
for this input: opaque cards score about the same IoU (0.941).

Reported, not judged: coverage accuracy, per pixel the cards'
alpha-blended opacity against the strands' fractional coverage (their area
per pixel), mean absolute error (MAE) and bias, over one pixel mask for
every texture (pixels the strands or the card geometry touch). Each row
also reports two controls: the cards fully opaque, and a flat 50 % alpha.
A flat grey alpha scores well on this MAE, so it cannot rank bakes yet;
a bake would only win on coverage if it beat both controls. On it our
union alpha is about as far off as opaque cards, and Blender's bakes are
closer. (A per-card power-mean alpha that beat Blender on this input was
tried and dropped: it did not hold on other grooms; see the handoff.)


The settings come from a probe on one boat VM (xlarge, 16 vCPU AMD EPYC,
Blender `-t 4`, ours `--threads 4`, one cold bake per setting: no warm-up,
one repeat; not a timing run, the paired gate's times are below it).
Ours at the time (union of 6 cards): 44 to 84 ms, IoU 0.941 / 0.940, MAE
0.204; opaque cards IoU 0.941, MAE 0.208. Blender ms, IoU at 1/255 / 0.5,
MAE:

| Blender active cards | ss1 | ss2 | ss3 | ss4 |
|---|---|---|---|---|
| every card | 28,875; 0.895 / 0.895; 0.160 | 34,995; 0.927 / 0.915; 0.159 | 53,710; 0.931 / 0.902; 0.158 | 78,590; 0.933 / 0.908; 0.158 |
| 1 per cell | 20,410; 0.880 / 0.880; 0.157 | 34,006; 0.917 / 0.900; 0.155 | 60,211; 0.922 / 0.888; 0.155 | 85,106; 0.923 / 0.894; 0.155 |
| 2 per cell | 19,616; 0.887 / 0.887; 0.160 | 31,630; 0.922 / 0.907; 0.159 | 52,727; 0.927 / 0.895; 0.159 | 85,966; 0.929 / 0.901; 0.159 |
| 6 per cell (ours) | 29,683; 0.873 / 0.873; 0.151 | 41,176; 0.916 / 0.895; 0.149 | 45,463; 0.923 / 0.878; 0.148 | 65,761; 0.925 / 0.884; 0.148 |

At 6 cards per cell, ss4 (one cold bake each):

| variant | ms | IoU | MAE |
|---|---|---|---|
| 4 tube sides | 46,274 | 0.924 / 0.879 | 0.146 |
| 3 tube sides | 36,023 | 0.923 / 0.873 | 0.141 |
| cage 0.015 / ray 0.03 | 60,616 | 0.922 / 0.879 | 0.144 |
| cage 0.01 / ray 0.02 | 58,211 | 0.921 / 0.872 | 0.139 |
| cage 0.005 / ray 0.01 | 55,218 | 0.917 / 0.854 | 0.128 |
| only the cards' own strands (3,818) | 18,090 | 0.900 / 0.800 | 0.113 |
| strands within reach (culled untimed) | 62,662 | 0.925 / 0.884 | 0.148 |

Choices: 6 cards per cell, the cards ours uses, the fastest careful
setup at ss4 in this probe and the one with the lowest MAE (so the speed
claim is against Blender's quickest careful bake); 2 per cell has a higher
IoU (0.929 / 0.901) but took 86 s. Then, each the cheapest
setting within 0.005 IoU (both cutoffs) of the best tested: ss4 (ss3
drops 0.007 at cutoff 0.5, ss2 0.008 at 1/255); 6 tube sides (4 drops
0.006 at cutoff 0.5); cage 0.02 / ray 0.04 (0.015 / 0.03 is at the limit,
0.005 below, and was not faster). Every strand stays selected: culling to the strands a ray can
reach (within max(extrusion, ray distance - extrusion) = 0.02 of a card
triangle's box) keeps all 50,000 for these cards (at 1 card per cell it
keeps 36,939, with the same IoU and MAE; the gate checks those two maps
texel for texel). Baking only the cards' own strands is
faster and has the lowest MAE but a lower IoU (0.900 / 0.800): it is not
the same output, so it is not the claim setup. Blender's best IoU of all
rows is the every-card ss4 reference row (0.933 / 0.908).

MAE in the probe tables used each texture's own pixel mask (since replaced
by the shared mask); compare MAE only within a table.

**Claim** (median of 3 boat xlarge VMs: the paired re-time on commit
836d36a (VM1) and two more on 4a3b543 (VM2, VM3). Between the two commits the hair-card
code (`hair_cards/`, which uses no `bake/` or `uv/` code), the benchmark
harness crates and `blender_bench.py` are identical; the other changes
(`bake/` lightmap, curvature and sampling, `uv/`, a command schema text,
docs, fuzz seeds, `compare.py` board printing and the lightmap rows of
`cases.json`) are outside the hair bake's path. On each VM Blender `-t 4` and ours `--threads 4` ran on that VM, 4
rounds alternating which side runs first, each round 1 warm-up + 3
repeats; a VM's figure is the median of its 4 round medians. Every timed
row started only once the 1-minute load was at or below 1 (0.85 to 1.00 at
row start); the 1-minute load logged at the end of each bake row was 1.90
to 3.46, from Blender's own 4 threads):

- Speed (careful row): 1526x, the median of the three VMs' ratios 1503x,
  1526x and 1664x; on the median VM (VM2) ours 67.8 ms, Blender 103,448 ms. Across all 12
  rounds the ratio ranged from 1292x to 1925x, with Blender's round
  medians from 67 s to 137 s. Shown separately here and out of the board's
  means: the row is marked `"board": "coverage_caveat"`, since its coverage
  accuracy is worse than Blender's.
- Memory (the op's own peak): ours 25 MB, Blender 8,909 to 8,917 MB in
  every round on all three VMs.
- Quality: silhouette no worse on this input (ours IoU 0.941 / 0.940 /
  0.940 at cutoffs 1/255 / 0.3 / 0.5, Blender 0.925 / 0.908 / 0.884), which
  is no more than plain opaque cards reach here (the opaque control scores
  0.941 too). Coverage accuracy is not claimed: our MAE is 0.204, Blender's
  0.148; the controls score 0.208 (opaque) and 0.136 (flat 50 % alpha).
- Beside it: Blender baking only the cards' own strands (members only):
  in the functional gate on 836d36a, same VM for both (one cold bake each,
  untimed, started at load 1.7 to 2.0), 52,181 ms against 144,583 ms for
  the careful setup; a lower IoU (0.900 / 0.856 / 0.800), coverage MAE
  0.112 (shared mask), and a different output.

Reference rows in the same re-times (no claim; ours vs Blender ms on VM1 /
VM2 / VM3): every card active at 4x, median ratio 1502x (VM1): 76.2 vs
114,517 (1502x) / 68.7 vs 107,025 (1559x) / 57.5 vs 75,226 (1308x); at 1x,
median ratio 318x (VM1): 83.0 vs 26,404 (318x) / 64.4 vs 22,425 (348x) /
63.6 vs 19,077 (300x).
Quality figures above are from the functional gate on 836d36a. The axis
check measured a median card-to-strand distance of 0.0008 (0.0213 with the
swap undone); the culled-strands check found 0 of 524,288 texels different.

### Hair-card alpha (`hair-alpha-eval`, quality only, no Blender side)

How a cell's alpha map combines the cards baked into it
(`bake::CardAlpha`, command `bake.alpha`), measured on several grooms at
once with no per-groom setting: the hair_cards_50k ball and the five
hair-look grooms (`meshforge hair-look` writes `<groom>/groom.bin`), plus
the same five at half density as a held-out set (`--strands-scale 0.5`,
not used to pick anything). Per input: default cards, the default bake
(1024 x 512, 6 cards per cell), silhouette IoU of the finest level
textured with the bake at alpha cutoffs 1/255 / 0.3 / 0.5, and coverage
MAE (bias) of the alpha-blended cards against the strands' fractional
coverage (`silhouette::compare_opacity`, one shared pixel mask), beside
the opaque-card and flat 50 % controls. `target/release/hair-alpha-eval
[--alpha union|coverage] ball <groom.bin>...` on one boat xlarge VM per
run: the main table from the gate on commit 44a324f, the held-out table
from the gate on commit 16813e2 (the same bake code; the card fix below
changed only the held-out short row: before it, IoU 0.786 and union MAE
0.302).

- `union` (default): the coverage of all the cell's cards' strands
  together. It keeps an alpha-tested (MASK) card's silhouette, but every
  card shows the strands of up to 6 cards, so it overstates opacity
  (mean bias +0.18 on the ball, about as far off as fully opaque cards).
- `coverage` (opt-in): the mean over those cards of each card's own
  coverage, the expected opacity of one card. Accurate for alpha-blended
  (BLEND) or dithered materials; alpha-tested at 0.3 or 0.5, its
  fractional values fall under the cutoff and the silhouette shrinks
  (ponytail and fur most). The command makes the material `blend` with it.

| input | strands | union IoU | union MAE (bias) | coverage IoU | coverage MAE (bias) | opaque IoU / MAE | flat MAE |
|---|---:|---|---|---|---|---|---:|
| ball | 50,000 | 0.941 / 0.940 / 0.940 | 0.204 (+0.183) | 0.941 / 0.924 / 0.847 | 0.131 (+0.085) | 0.941 / 0.208 | 0.136 |
| short | 41,270 | 0.958 / 0.957 / 0.956 | 0.134 (+0.124) | 0.958 / 0.937 / 0.849 | 0.085 (+0.037) | 0.958 / 0.144 | 0.102 |
| long | 41,270 | 0.942 / 0.943 / 0.943 | 0.113 (+0.099) | 0.942 / 0.944 / 0.911 | 0.080 (+0.054) | 0.942 / 0.120 | 0.099 |
| curly | 24,619 | 0.925 / 0.925 / 0.925 | 0.101 (+0.034) | 0.925 / 0.922 / 0.900 | 0.089 (+0.004) | 0.925 / 0.102 | 0.093 |
| ponytail | 36,117 | 0.927 / 0.929 / 0.928 | 0.079 (+0.047) | 0.927 / 0.847 / 0.431 | 0.065 (-0.011) | 0.923 / 0.099 | 0.085 |
| fur | 70,000 | 0.844 / 0.831 / 0.815 | 0.470 (+0.426) | 0.844 / 0.509 / 0.097 | 0.172 (+0.043) | 0.854 / 0.520 | 0.329 |
| mean of 6 | | | 0.183 | | 0.104 | 0.199 | 0.140 |

Held-out, half density:

| input | strands | union IoU | union MAE (bias) | coverage IoU | coverage MAE (bias) | opaque IoU / MAE | flat MAE |
|---|---:|---|---|---|---|---|---:|
| short | 20,630 | 0.942 / 0.940 / 0.938 | 0.240 (+0.224) | 0.942 / 0.879 / 0.591 | 0.132 (+0.039) | 0.943 / 0.256 | 0.180 |
| long | 20,630 | 0.942 / 0.942 / 0.942 | 0.149 (+0.135) | 0.942 / 0.934 / 0.842 | 0.108 (+0.073) | 0.942 / 0.157 | 0.131 |
| curly | 12,317 | 0.917 / 0.917 / 0.917 | 0.146 (+0.079) | 0.917 / 0.914 / 0.893 | 0.130 (+0.043) | 0.917 / 0.147 | 0.128 |
| ponytail | 18,053 | 0.917 / 0.913 / 0.907 | 0.116 (+0.081) | 0.917 / 0.717 / 0.243 | 0.088 (-0.013) | 0.917 / 0.137 | 0.117 |
| fur | 35,000 | 0.762 / 0.737 / 0.710 | 0.529 (+0.489) | 0.761 / 0.396 / 0.069 | 0.186 (+0.097) | 0.782 / 0.613 | 0.398 |
| mean of 5 | | | 0.236 | | 0.129 | 0.262 | 0.191 |

`coverage` lowers the MAE on every input, held-out ones included, and is
below the flat 50 % control on 10 of the 11 inputs (not on held-out
curly: 0.130 vs 0.128); at cutoff 1/255 the IoU is the same as `union`'s
on 10 of 11 (held-out fur 0.761 vs 0.762). Against Blender only the ball
has a Blender bake, two of them (README "Hair-card bake"): the careful
row, which bakes the strands of all a cell's cards together as `union`
does, MAE 0.148; and the members-only bake (each card's own strands),
MAE 0.112, which is the like-for-like comparison for `coverage`. Ours,
0.131, is worse than the members-only bake: no claim against Blender is
made for coverage accuracy. Alpha-tested, `union` is the setting to use,
and its MAE is not claimed either. Also tried, parameter-free, and not
kept: a strand counted once per texel across its segments (no change),
the geometric mean of the cards' transmittances and the most covered card
(each between the two, with lower IoU than `union` at 0.3 / 0.5). Fur and
the half-density short groom lost silhouette with opaque cards too. For
short that was a card bug, fixed (below); fur's cards still miss coverage.

Card geometry, opaque cards, every level (`hair-alpha-eval --geom`, same
inputs, gate on commit 16813e2). Coverage is the share of strand pixels
the cards cover, precision the share of card pixels on strands:

| input | strands | cards | IoU lod0 / 1 / 2 | coverage lod0 / 1 / 2 | precision lod0 / 1 / 2 |
|---|---:|---|---|---|---|
| ball | 50,000 | 2000 / 666 / 222 | 0.941 / 0.910 / 0.890 | 0.959 / 0.965 / 0.964 | 0.981 / 0.941 / 0.921 |
| short | 41,270 | 1651 / 550 / 183 | 0.958 / 0.949 / 0.913 | 0.985 / 0.971 / 0.930 | 0.972 / 0.976 / 0.981 |
| long | 41,270 | 1651 / 550 / 183 | 0.942 / 0.924 / 0.896 | 0.984 / 0.969 / 0.940 | 0.956 / 0.952 / 0.951 |
| curly | 24,619 | 985 / 328 / 109 | 0.925 / 0.870 / 0.800 | 0.937 / 0.874 / 0.805 | 0.987 / 0.995 / 0.992 |
| ponytail | 36,117 | 1445 / 481 / 160 | 0.923 / 0.866 / 0.808 | 0.970 / 0.942 / 0.897 | 0.950 / 0.915 / 0.891 |
| fur | 70,000 | 2000 / 666 / 222 | 0.854 / 0.707 / 0.510 | 0.869 / 0.718 / 0.517 | 0.980 / 0.979 / 0.974 |
| short, half | 20,630 | 826 / 275 / 91 | 0.943 / 0.921 / 0.880 | 0.977 / 0.957 / 0.900 | 0.965 / 0.960 / 0.975 |
| long, half | 20,630 | 826 / 275 / 91 | 0.942 / 0.910 / 0.876 | 0.981 / 0.966 / 0.922 | 0.959 / 0.940 / 0.947 |
| curly, half | 12,317 | 493 / 164 / 54 | 0.917 / 0.857 / 0.773 | 0.928 / 0.863 / 0.775 | 0.987 / 0.991 / 0.997 |
| ponytail, half | 18,053 | 723 / 241 / 80 | 0.917 / 0.861 / 0.796 | 0.964 / 0.939 / 0.875 | 0.950 / 0.912 / 0.898 |
| fur, half | 35,000 | 1400 / 466 / 155 | 0.782 / 0.627 / 0.468 | 0.817 / 0.648 / 0.482 | 0.948 / 0.950 / 0.942 |
| mean of 11, lod0 | | | 0.913 | 0.943 | 0.967 |

The fix: a card took its length from all its strands but its shape from
an even stride of at most 32 (48 on coarser levels); when the longest
strands were the skipped ones, its last rows had no strands and ran to
the origin, across the model (a 1.71 long card on 0.05 hair). A card is
now no longer than the longest strand it samples, and when the stride
skips every strand that reaches the card's length, the strand that sets
it is sampled too, so the card keeps that length. Against main
(44bb62f0), three rows changed (IoU, coverage and precision): half-density
short lod0 IoU 0.785 to 0.943 (coverage 0.941 to 0.977, precision 0.826 to
0.965), curly lod2 IoU 0.640 to 0.800 (coverage 0.790 to 0.805, precision
0.771 to 0.992), and half-density fur lod2 IoU 0.474 to 0.468 (coverage
0.495 to 0.482, precision 0.920 to 0.942). The fur dip is mostly the
broken card gone (it had happened to lie over fur); cards shortened by the
first version of the fix (lengths capped at the sampled strands', commit
38459c4) were part of it too, and sampling the length-setting strand won
back 0.001 of IoU and coverage there. Every other cell is the same.

Fur still misses coverage, most on coarse levels (lod2 0.52): its
strands are short and unclumped, so a flat card per patch of 35 strands
covers them poorly, and the card count is capped at 2000. In a run
before this fix (commit aad1a3d), more cards helped the other grooms (one
card per 12 strands instead of 25: half-density fur lod0 IoU 0.782 to
0.824, curly 0.925 to 0.940) but left full fur at the cap; that is
a triangle-budget choice, not made here:
the default stays, and `cards` sets the count per call.

Cards against `hair_fur` on the fur groom: the same strands and views,
`hair-alpha-eval --fur [--cards C0,C1,C2]` (shells and fins at the
`hair_fur` command's defaults: 16 layers, length 0.02, gravity 0.3,
textures 256 px at density 0.5, built on the groom's own meshes, 10,416
triangles; each layer alpha-tested at its cutoff, fins at 0.3), one boat
gate on commit 16813e2:

| groom | geometry | triangles | IoU | coverage | precision |
|---|---|---:|---:|---:|---:|
| fur | cards, default, lod0 / lod1 / lod2 (opaque) | 30,426 / 6,026 / 1,482 | 0.854 / 0.707 / 0.510 | 0.869 / 0.718 / 0.517 | 0.980 / 0.979 / 0.974 |
| fur | cards, default, lod0 baked alpha at 0.3 | 30,426 | 0.831 | 0.843 | 0.982 |
| fur | cards 5,834 / 1,945 / 648 (one per 12 strands, opaque) | 85,980 / 16,150 / 3,814 | 0.934 / 0.860 / 0.727 | 0.952 / 0.875 / 0.738 | 0.980 / 0.981 / 0.980 |
| fur | cards 5,834, lod0 baked alpha at 0.3 | 85,980 | 0.878 | 0.888 | 0.986 |
| fur | hair_fur shells | 166,656 | 0.943 | 0.992 | 0.950 |
| fur | hair_fur shells + fins | 197,904 | 0.943 | 0.994 | 0.948 |
| fur, half | cards, default, lod0 / lod1 / lod2 (opaque) | 22,130 / 4,372 / 1,044 | 0.782 / 0.627 / 0.468 | 0.817 / 0.648 / 0.482 | 0.948 / 0.950 / 0.942 |
| fur, half | cards, default, lod0 baked alpha at 0.3 | 22,130 | 0.737 | 0.765 | 0.952 |
| fur, half | cards 2,917 / 972 / 324 (opaque) | 45,116 / 8,638 / 2,042 | 0.859 / 0.751 / 0.586 | 0.905 / 0.785 / 0.606 | 0.944 / 0.946 / 0.947 |
| fur, half | cards 2,917, lod0 baked alpha at 0.3 | 45,116 | 0.804 | 0.839 | 0.951 |
| fur, half | hair_fur shells | 166,656 | 0.900 | 0.993 | 0.905 |
| fur, half | hair_fur shells + fins | 197,904 | 0.899 | 0.995 | 0.903 |

Shells cover almost every strand pixel (0.99) and lose a little
precision where the shell outline runs past sparse fur; cards miss strand
pixels between patches, more on coarse levels. Shells cost triangles in
proportion to the base mesh and the layer count (here 16 x 10,416; a
lower-poly body or fewer layers costs less), cards in proportion to the
card count. The silhouette is all this measures: shells show statistical
fur from a tiling texture, not these strands, and fins add almost nothing to
this measure. For short
fur that does not clump, `hair_fur` is the recommendation; cards are for
hair that clumps (the other grooms above, lod0 IoU 0.92-0.96).

### Fur shells and fins (`hair_fur_ball`, quality only)

Blender has no shell-and-fin fur: its fur is real strands. The row grows
them with Generate Hair Curves on the same sphere (radius 0.1, count
20,000, length 0.02, 4 points; the `hair_generate` path above, timed as
there) and times our `hair_fur` geometry and texture generation (shells,
fins and both textures' texels: 16 layers, gravity 0, `uv_scale` 8, a
256 px shell texture at density 0.5; the command's PNG encoding of the
two textures is not in the timed region); the board marks it
`no_blender_equivalent`. Quality: our
alpha-tested layers (each shell at its own cutoff, fins at 0.3, textures
repeating) against Blender's strands drawn with radius `strand_radius`
(0.0001 at the root, a quarter at the tip): silhouette IoU and coverage,
4 orthographic views at 512 px, reported, not judged.

### Painted density map (`fur_generate_painted_100k`)

Blender's curves sculpt brushes are interactive and cannot run headless, so strokes are tested by our own API tests, and the painted-map path is what is timed: the same sphere, a density map `0.5 + 0.5 y` per vertex (both sides compute it from the vertex positions, untimed), 100,000 strands before the mask (about 50,000 after). Blender: a vertex group on the surface, read by a Named Attribute node into Generate Hair Curves' Density Mask; ours: `hair_generate`'s `vertex_group` path. Quality adds the map's fidelity: the share of roots on the upper half against the map's 0.75 (no further from it than Blender plus 0.01); density evenness is not judged (the map makes it uneven on purpose). A length map through Blender's Hair Length socket gives zero-length strands on 5.0.1 (the attribute is not on the curves), so no length-map row.

### Texture density map (`fur_generate_texture_100k`)

The same sphere and 100,000 strands before the map, with the density read from an image instead of a vertex group: an 8 x 1 grey float image (0, 0.25, 0.5, 1, 1, 0.5, 0.25, 0; bilinear, repeating) through a UV layer whose every corner has u = atan2(z, x) / 2 pi + 0.5 of its vertex (v = 0.5: the image is constant along v, so Blender's v-up and our v-down UVs read the same). Both sides build image and UVs untimed. Blender: Image Texture (Linear, Repeat, Non-Color) on a Named Attribute `UVMap` into Generate Hair Curves' Density Mask, Density = 100,000 / area; ours: `strands::RootTexture` (built inside the timed region, as `hair_generate`'s `density_texture` builds it per command) in `DistributeOptions::density_texture`: each root kept with probability = value. Quality adds the map's fidelity: the mean map value at the roots against the integral of map^2 / map (roots spread in proportion to the map), no further from it than Blender plus 0.01, leaving out roots within 1.5 segments of the UV seam (there the corner UVs jump from 1 to 0, so a root's UV is not the u of its position); density evenness is not judged. No length-texture row, for the reason given above for length maps.

### Grooming cases (`hair_groom`)

`hair_trim_200k`, `hair_smooth_straighten_200k` and `hair_clump_frizz_200k` groom 200,000 strands (16 points, length 0.1) on the same sphere. The input is made untimed by each side (Blender: Generate Hair Curves, applied; for the smooth case followed by Frizz Hair Curves 0.01, applied), because Blender's Generate Hair Curves has no length randomness, all input strands have length 0.1. Timed: the `op_params.steps` in order; Blender wires the bundled node groups in a chain (Object Info of the applied input -> Trim / Smooth / Straighten / Clump / Frizz Hair Curves) and is timed as above.

| case | steps (both sides) | Blender sockets |
|---|---|---|
| `hair_trim_200k` | trim to 0.06 | Trim Hair Curves: Replace Length on, Length 0.06 |
| `hair_smooth_straighten_200k` | smooth (10 iterations, weight 0.5), straighten 0.5 | Smooth Hair Curves: Iterations 10, Weight 0.5, Amount 1, Preserve Length on; Straighten Hair Curves: Amount 0.5, Preserve Length on |
| `hair_clump_frizz_200k` | clump (centres one per 0.1, factor 1), frizz 0.01 | Clump Hair Curves: Guide Distance 0.1, Existing Guide Map off, Factor 1, Shape 0.5; Frizz Hair Curves: Distance 0.01, Shape 0.5, Cumulative on |

Both sides write the input and the result (`<case>.input.mfhc`, `<case>.mfhc`). `bench-quality` measures, per side against its own input: root movement (must be none), lengths (trim: error against the target; smooth/straighten: largest relative length change), mean turning angle before and after (how much curvature is left: no more than 1.25x Blender's ratio), and tip spacing over root spacing (clumping). Clump and frizz profiles are each tool's own design (shape semantics differ), so `hair_clump_frizz_200k` reports its numbers with the verdict "reported (council)": it is judged on renders.

## Textured glTF round trip (`pbr_gltf_roundtrip`)

Input: a seeded GLB that `meshforge-bench --write-inputs DIR` writes once
per run, untimed, before either side runs (`run_suite` in `bench_lib.sh`
does it and exports `MESHFORGE_BENCH_INPUTS=DIR`): a UV sphere (256 x 128)
with vertex colours (`COLOR_0`) and two materials. `bark` uses all five PBR
maps (base colour with `KHR_texture_transform` scale/rotation/offset,
metallic-roughness, normal with scale 0.8, occlusion with strength 0.9,
emissive with a mirrored-wrap sampler, emissive factor x
`KHR_materials_emissive_strength` 2); `leaf` is alpha-masked
(cutoff 0.4) and double-sided with an RGBA base colour map. The five
images are 1024 x 1024 PNGs from seeded value noise
(`crates/meshforge-bench/src/pbr.rs`; PNG encoder on miniz_oxide). Both
sides read the same file and record its sha256 (`extra.input_sha256`);
`bench-quality` refuses a row whose two hashes differ.

Timed, Blender: `bpy.ops.import_scene.gltf` then
`bpy.ops.export_scene.gltf` (GLB, whole scene, image format AUTO, active
vertex colours). meshforge: `std::fs::read`, `io::gltf::import_with`,
`read_material_set`, `export_glb_with` with the materials and images,
`std::fs::write`. Everything the Blender import created is removed after
each repeat, untimed.

Quality (`bench-quality`), both output files against the input file:
material factors and flags equal (base colour, metallic, roughness,
effective emissive, alpha mode and cutoff, double-sided; within 1e-4),
texture maps kept with the same UV set, transform, scale/strength and
wrap, map images byte-identical to the input's, geometry Hausdorff vs the
input mesh, and whether vertex colours survived. Verdict: `match` when
both keep everything; `within tolerance` when ours keeps everything and
is no worse than Blender on every count (e.g. Blender re-encodes images);
`differs` when ours keeps less.

## Animation: shape keys, skins and animations in glTF (`anim_gltf_import`, `anim_gltf_export`, `shape_key_blend`)

Input of the two glTF rows: a GLB that `meshforge-bench --write-inputs DIR`
writes once per run, untimed, with meshforge's exporter
(`crates/meshforge-bench/src/anim.rs`, generator `anim_glb`): a tube
creature along +Y (96 vertices round, 1,025 rings, 98,400 vertices, open
ends) skinned to a chain of 32 joints (linear weights between the two
nearest), with 8 morph targets (a radial bulge each, `POSITION` and
`NORMAL` offsets) and one 2 s action `swim` (32 joint rotation channels on
a travelling sine wave, 8 morph weight channels, 17 linear keys each).
Both sides read the same file and record its sha256.

* `anim_gltf_import`, timed: Blender `bpy.ops.import_scene.gltf`; meshforge
  `std::fs::read` + `io::gltf::import_full` (mesh, skin, shape keys,
  actions). Quality: each side's import posed at `op_params.pose_time`
  (1 s): Blender sets the scene frame to the imported action's first frame
  plus time x fps and dumps the evaluated mesh in world space, converted
  back to Y-up; meshforge samples every action through `sample_action`.
  `bench-quality` compares the two posed meshes (Hausdorff, vertex delta).
* `anim_gltf_export`: the file imported once, untimed; timed: Blender
  `bpy.ops.export_scene.gltf` (GLB; skins, morph targets with normals,
  animations, `export_force_sampling` off so keys stay keys); meshforge
  `export_glb_with` + `std::fs::write`. Quality: both output files and the
  input are read with meshforge's importer and posed at 0, 0.3, 0.75, 1,
  1.6 and 2 s (every action sampled); the round-trip error is the largest
  distance from a posed vertex to the nearest posed input vertex, both
  ways. Verdict `match` under 1e-4 of the bounding-box diagonal on both
  sides; also reported: morph targets, channels, samplers, file size.
* `shape_key_blend`: 32 shape keys on a 512 x 256 UV sphere (130,562
  vertices; key k's offset at p is `a_k (c_k * p) + b_k (yz, xz, xy)`,
  `a_k = 0.01 (k mod 5 + 1)`, `b_k = 0.005 (k mod 7)`, `c_k` the bits of
  k; added untimed). Timed: every value set to `((7k) mod 11) / 10` and
  the blend evaluated: Blender `ShapeKey.value` for each key, then the
  evaluated depsgraph's mesh read with `foreach_get("co")`; meshforge
  `shape_keys::blend_into` into a positions buffer. Quality: the blended
  positions, same vertex order (largest vertex difference).

The glTF validator (Khronos `gltf-validator`, Apache-2.0, npm) is run on
both exported files when the anim run has node (`anim-validate.mjs` in the
run's folder); its counts go in the run's notes.

## Procedural textures (`tex_*` rows, op `texture`)

Input: a recipe (crates/meshforge/src/texture, JSON), inline in
`op_params.recipe` or a built-in `op_params.preset`, with `size`.
meshforge times `texture::generate` (every map the recipe asks for, into
float buffers; PNG encoding not timed). Blender (`tex_bake.py`, `TexBake`)
builds the same recipe as a Cycles node tree on a unit plane (Mapping node
so both sides use the same tile coordinates; Noise, Voronoi, Wave,
Gradient, Brick, Checker textures; Map Range, Math, Color Ramp and Mix
nodes for levels, power, ramps and blend modes) and times
`bpy.ops.object.bake` per map in `op_params.blender_maps`: EMIT for base
colour and roughness, NORMAL (tangent) through a Bump node for the normal
map; Cycles CPU, 1 sample, no denoise, margin 0. Both sides record the first
(cold) call as `extra.cold_ms`; the median is warm. meshforge's preset rows
also compute AO and wear, which have no flat-plane node equivalent, so our
side does more work than Blender's there.

Quality (`tex_quality.py`, numpy; bench_lib.sh runs it with Blender's
Python after bench-quality): rows with `compare: exact` (checker, linear
gradient, sine bands: the definitions match after a scale fit, see
`WAVE_*` in tex_bake.py) must reach PSNR >= 30 dB; `compare: stats` rows
(noise, Voronoi, brick, presets: different hash functions, so only the
statistics can agree) report mean, std, histogram EMD, the radial power
spectrum centroid (feature size) and, for normals, tilt statistics. Every
map also reports the seam ratio (wrap-seam difference over the
neighbouring differences: about 1 = seamless; Blender's procedural
textures are not periodic, ours are with `tileable`).

Reading the times: on the 1k single-pattern rows (checker, gradient,
wave, brick) Blender's ~90 ms is mostly the bake's own overhead (scene
sync, BVH, image setup), not pattern evaluation, so their 20-30x ratios
measure call overhead, not how fast the patterns are. The noise, Voronoi
and preset rows (4-7x) are the ones that compare pattern work.

## Shading and normals (`parity-normals` rows)

meshforge side: `crates/meshforge-bench/src/normals.rs`; Blender side:
`normals_bench.py` (public `bpy` API only). Both write their result with
per-corner normals (`.mfbq` flag 8, corner order) and `bench-quality`
measures the angle between ours and Blender's at every corner of the same
faces (mean, p95, max). The winding rows (`recalculate_normals`,
`flip_normals`) are judged instead on faces wound unlike Blender's,
inconsistently wound edges on each side (welded by position) and signed
volume. Blender computes corner normals lazily, so its timed part includes
the first read of `Mesh.corner_normals`; ours includes computing them.
The `shade_*_sphere` rows time only the shading change on both sides:
Blender keeps the vertex and face normals of the input cached, so its
read after Shade Smooth / Shade Flat costs nothing, and meshforge computes
corner normals on export (timed in the glTF rows), so neither side's row
includes them. `flip_normals` flips every face, which meshforge does in
place (a partial flip rebuilds the mesh).

| case | input | meshforge (timed) | Blender (timed) |
|---|---|---|---|
| `shade_smooth_sphere`, `shade_flat_sphere` | UV sphere 1024 x 512 | `set_flat` | `object.shade_smooth(keep_sharp_edges=True)` / `object.shade_flat()` + a read of the cached normals |
| `shade_auto_smooth_cube` | cube, 256 cuts a side | `shade_auto_smooth_normals(30, keep sharp)`: smooth, edges over 30° marked, corner normals (one face-normal pass) | `object.shade_smooth_by_angle(angle=30°)` + corner normals |
| `mark_sharp_cube` | the same cube, shaded smooth (untimed) | `edges_sharper_than(30)` + `set_sharp` | edit mode: `mesh.edges_select_sharp(30°)` + `mesh.mark_sharp()` |
| `weighted_normals_cube_area` | the same cube, edges over 30° sharp (untimed) | `weighted_normals` (face area, 50, 0.01, keep sharp) + `set_custom_normals` | Weighted Normal modifier, same settings, applied + corner normals |
| `weighted_normals_cylinder_area` | cylinder, 65,536 segments (two 65,536-gon caps) | as above, no keep sharp | as above |
| `weighted_normals_sphere_area_angle` | UV sphere 512 x 256 | face area with angle, weight 75 | as above |
| `recalculate_normals_sphere` | UV sphere 512 x 256, every 7th face wound the other way | `recalculate_normals` (rebuild included) | edit mode, all: `mesh.normals_make_consistent(inside=False)` |
| `recalculate_normals_grid_open` | grid 512 x 512 (open), every 5th face reversed | as above | as above |
| `flip_normals_sphere` | UV sphere 512 x 256 | `flip_faces` (every face, in place) | `Mesh.flip_normals()` |
| `transfer_normals_cube` | cube, 64 cuts; source: triangulated UV sphere 256 x 128, radius 1.5 | `nearest_surface_normals` (per corner, BVH build included) + `set_custom_normals` | Data Transfer modifier (custom normals, nearest face interpolated), applied + corner normals |
| `set_normals_sphere` | UV sphere 512 x 256 | `set_custom_normals` (+z) | `Mesh.normals_split_custom_set` (+z) + corner normals |

### Results (boat `bx_4f4yevqe`, one default VM, 4 threads, sha aa37c76)

Blender 5.0.1 headless on the same VM, three rounds with the order
alternating; medians of each side's times and peak memory (memory ratio =
Blender / ours). 1-minute load 0.93 at the start of timing, 1.52 at the
end. Quality is ours against Blender's result on the same input.

| row | ours ms | Blender ms | speed-up | quality (ours vs Blender) | verdict | ours MiB | Blender MiB | memory ratio |
|---|---|---|---|---|---|---|---|---|
| shade_smooth_sphere | 0.225 | 0.211 | 0.94x | mean 4.01e-4° p95 1.10e-3° max 6.42e-2° over 2095104 corners | match | 2.56 | 46.1 | 18.01x |
| shade_flat_sphere | 0.221 | 2.54 | 11.50x | mean 1.10e-3° p95 2.93e-3° max 2.14e-1° over 2095104 corners | match | 2.56 | 30.7 | 11.99x |
| shade_auto_smooth_cube | 17.9 | 17.4 | 0.97x | mean 0.00e0° p95 0.00e0° max 0.00e0° over 1572864 corners | match | 57.8 | 41.6 | 0.72x |
| mark_sharp_cube | 3.37 | 58.5 | 17.34x | mean 0.00e0° p95 0.00e0° max 0.00e0° over 1572864 corners | match | 4.72 | 0 | 0.00x |
| weighted_normals_cube_area | 41.1 | 292 | 7.10x | mean 0.00e0° p95 0.00e0° max 0.00e0° over 1572864 corners | match | 77.7 | 239 | 3.08x |
| weighted_normals_cylinder_area | 9.94 | 1.66e+03 | 167.27x | mean 5.14e-3° p95 1.21e-2° max 2.74e-2° over 393216 corners | match | 19.8 | 65.7 | 3.32x |
| weighted_normals_sphere_area_angle | 15.3 | 144 | 9.41x | mean 3.32e-3° p95 1.14e-2° max 3.07e-2° over 523264 corners | match | 26.8 | 69.2 | 2.58x |
| recalculate_normals_sphere | 29 | 94.6 | 3.26x | 0 of 131072; inconsistent edges ours 0 / Blender 0; volume ours 4.188527 / Blender 4.188527 | match | 23.3 | 19.8 | 0.85x |
| recalculate_normals_grid_open | 117 | 272 | 2.32x | 0 of 262144; inconsistent edges ours 0 / Blender 0; volume ours 0.000000 / Blender 0.000000 | match | 51.8 | 36.7 | 0.71x |
| flip_normals_sphere | 0.583 | 0.267 | 0.46x | 0 of 131072; inconsistent edges ours 0 / Blender 0; volume ours -4.188527 / Blender -4.188527 | match | 0.82 | 4.12 | 5.02x |
| transfer_normals_cube | 60.1 | 752 | 12.51x | mean 7.60e-3° p95 5.94e-3° max 6.62e-1° over 98304 corners | match | 14.7 | 31.7 | 2.16x |
| set_normals_sphere | 5.9 | 46.1 | 7.81x | mean 2.09e-3° p95 5.02e-3° max 1.03e-2° over 523264 corners | match | 19.4 | 52.8 | 2.72x |

The sub-millisecond rows swing with the machine: per round, `shade_smooth_sphere`
1.84x / 0.91x / 0.94x, `flip_normals_sphere` 0.44x / 1.36x / 1.09x and
`shade_auto_smooth_cube` (18 ms) 0.97x / 1.43x / 0.80x, so their medians
above sit at about 1x either way. `mark_sharp_cube` has no Blender memory
figure (edit mode does it in place).

## Hair score (`bench-hair-look/`): measured against Blender on the same grooms

The primary hair benchmark is numeric. A blind council of judges (`bench-hair-look/sheets.py`, `judge_brief.md`) is an optional second opinion only. Every hair track (strands and grooming, cards, look) is measured by the same two parts. Both use the same input on both sides and Blender 5.0.1 as a black box (public Python API, bundled node groups through their sockets, Cycles renders).

**Inputs.** `meshforge hair-look` builds five seeded test grooms on our own synthetic head with clothed shoulders: `short`, `long` (straight), `curly`, `ponytail`, and `fur` (70k strands on a four-legged creature built from primitives). No external data, no hlab data. Each groom is written as `groom.bin` (`MFH1`: offsets, positions, per-point radius, per-strand absorption), plus OBJ meshes and `scene.json` (camera, lights, world, fibre material).

### A. Geometry (`geom.sh`, `hair_metrics.py geom`)

Each case in `bench-hair-look/geom_cases.json` sends the **same input curves** (a hair-look groom) through `meshforge hair-ops` (`meshforge::strands::groom`) and through Blender's bundled Trim / Smooth / Straighten / Frizz / Curl / Clump Hair Curves groups (`blender_hair_ops.py`: Object Info of the loaded curves, then the chain; evaluated and every point read; first and warm timings). Both results are written as `MFHC`. Metrics, ours against Blender's, distances normalised by the bounding-box diagonal of both results:

| metric | definition | pass |
|---|---|---|
| chamfer | mean of the two nearest-point distances (20k points sampled per side, seed 0) | <= 0.005 |
| Hausdorff p95 | larger of the two 95th percentiles of nearest-point distance (the max is reported too) | <= 0.02 |
| tangent agreement | angle between the tangents of nearest-point pairs (0-90 deg): mean and p95 | mean <= 10 deg |
| length distribution | KS statistic and Wasserstein-1 (relative to Blender's mean length) of strand lengths | KS <= 0.10 |
| curvature distribution | KS and W1 of per-point discrete curvature (turning angle / mean segment length) | KS <= 0.15 |
| clump spread | per strand, distance of its 75 % arc-length point from the mean of its 8 root-nearest neighbours' points, over their mean root spacing (both sides reported) | reported |
| root-density evenness | coefficient of variation of root counts per cell (cell = diagonal / 40), both sides | reported |
| voxel IoU | IoU of the occupied voxels (diagonal / 100) of points and segment midpoints | >= 0.85 |

When both results have the same topology (same strand and point counts), the corresponding points are also compared directly (`paired`: mean, p95 and max distance, tangent angle mean and p95); for deterministic steps the chamfer and tangent pass use these paired values. Cases marked `"compare": "distribution"` (seeded steps) are passed on chamfer, the distributions and voxel IoU only. The length pass also accepts a relative W1 under 1 %, because KS alone fails equal-length grooms that differ only by rounding (trim).

**Seed floor (geometry).** For seeded cases (`"compare": "distribution"`: frizz, curl, clump) `geom.sh` also runs Blender a second time with the seed plus one and compares that against Blender's first result (`FLOOR` line, `<case>.floor.json`): the score a seeded comparison can reach at best. A seeded case whose own pass count is at or above its floor's matches Blender as closely as Blender matches itself. Both sides share the guide maps (`hair-ops` writes `<out>.guides.json`, `blender_hair_ops.py --guides` feeds them to the Clump / Curl groups' Guide Index).

The run also reports how far Blender moved the curves from the input (same metrics, input against Blender), so a chamfer can be read against the size of the edit. Deterministic steps (trim, smooth, straighten) should agree point by point. Seeded steps (frizz, curl, clump) are judged on the distribution metrics: their random streams differ by design.

### B. Images (`run.sh`, `hair_metrics.py images`)

The same groom, camera (four turntable views, 512 x 512, 30 deg vertical FOV), three sun lights, world colour and fibre absorption are rendered by meshforge's CPU strand renderer and by Cycles (CPU, 128 samples, denoised, Principled Hair BSDF Chiang model in absorption-coefficient mode fed the same per-strand `sigma_a`, thick curves, Standard view transform). Each side also writes its hair coverage: meshforge's composited hair alpha (`mf_a<k>.png`) and a Cycles pass with the meshes as holdouts on a transparent film (`bl_a<k>.png`, 32 samples). Cycles renders every view a second time with another seed (`bl2_v<k>.png`): the **Blender floor**, which shows what Blender scores against itself (noise, denoiser). Metrics per view, means per groom; the hair mask is the union of both coverages above 0.1:

| metric | definition | pass |
|---|---|---|
| FLIP | NVIDIA FLIP (LDR, default 67 px/deg; BSD-3 package `flip-evaluator` 1.7, installed at bench time, not vendored), mean over the hair mask | <= 0.12 |
| SSIM | luminance SSIM (Gaussian window, sigma 1.5), mean over the hair mask | >= 0.80 |
| PSNR | over the hair mask, sRGB values 0..1 | >= 26 dB |
| coverage IoU | soft IoU (sum of min over sum of max) of the two coverages blurred with a 1.5 px Gaussian: density agreement, stable for strands thinner than a pixel (fur). The plain IoU of coverage > 0.5 and the unblurred soft IoU are reported too | >= 0.90 |
| orientation error | structure-tensor orientation field of the luminance (gradient sigma 1, tensor sigma 2.5), absolute angle difference weighted by the smaller coherence where both coverages are above 0.5 | <= 12 deg |
| colour | CIELAB dE76 between the mean hair colours | <= 6 |
| speed | Blender seconds per view (128 spp + denoise) over meshforge seconds per view (render plus a share of the per-groom shadow maps), same VM, all threads | >= 5x |

Thresholds are set between the Blender floor and a visible difference. They are checked against the floor in every run, so a threshold the floor itself fails would be wrong.

Run: `WANT=<sha> bash bench-hair-look/run.sh` (images) and `bash bench-hair-look/geom.sh <dir>` (geometry) on one VM; then `python3 bench-hair-look/hair_metrics.py images <dir>/hair-look`. Needs numpy and Pillow (or Blender's Python), and optionally the FLIP package.

## Quality check (`bench-quality`, every case)

Every timed case is also a quality comparison on the same input in the same job:

1. After the last timed repeat, each side writes its result mesh, untimed: `blender_bench.py --mesh-out DIR` (from the Blender mesh or BMesh the op produced, through `foreach_get`) and `meshforge-bench --mesh-out DIR`. The format is `.mfbq` (`crates/meshforge-bench/src/meshfile.rs`: positions, polygons, optional vertex normals and corner UVs). meshforge-bench also writes the input (`<case>.input.mfbq`); `obj_file` inputs are read from the repository instead. `vertex_normals` adds each tool's own vertex normals; `gltf_export` keeps both .glb files; the UV cases write only topology and UVs (their geometry is the input's), so the CC0 body of `uv_project_body` is never written to a file.
2. `bench-quality --cases cases.json --dir <results dir>` compares the pairs and writes `quality.json` (`meshforge-bench-quality/1`): per case `checked`, `summary`, `verdict`, `notes` and all `metrics`.
3. `compare.py` prints those columns next to the speed and refuses a speed number without them.

What is measured, by op:

| op | measured | verdict |
|---|---|---|
| extrude, subdivide, mirror, merge, bevel, boolean (every geometric op) | two-sided sampled Hausdorff and mean distance between the two results, in % of the bounding-box diagonal of Blender's result (`ops::decimate::quality::compare`: every vertex plus 100,000 area samples per side); face-normal deviation (mean / p95 / max) at our area samples against Blender's face at the closest point; our faces facing away from Blender's; boundary, non-manifold and mis-wound edges of both, from the raw polygons; signed volume of both when both are closed; whether the two have the same faces and vertex order, and then the largest vertex difference | **match**: Hausdorff <= `match_hausdorff_pct` (1e-4 %) and normal mean <= `match_normal_mean_deg` (0.05°), same closed/boundary status, volumes within `volume_rel_tol` (1e-3), no flipped faces. **within tolerance**: the same with the case's `tol_hausdorff_pct` / `tol_normal_mean_deg`. Else **differs**, with the reason |
| decimate | the above between the two results, plus each result against the input (Hausdorff, mean, normals, flipped faces) | different simplifiers never "match"; **within tolerance** when our Hausdorff and mean error against the input are at most `tol_vs_blender_ratio` (1.25) times Blender's and we flip no more faces |
| uv_unwrap_pack, uv_project_pack | topology checked against the input; `uv::measure` on both (L2 / max / p99 stretch, flips, degenerate, overlap, pack efficiency, charts, seam length) | **within tolerance** when our L2 and max stretch are no worse (0.1 %), pack efficiency no lower, flips no more, overlap no more, no UVs outside [0,1]²; chart count is reported, not judged (the charting differs by design, see above) |
| vertex_normals | per-vertex angle of ours and of Blender's against an f64 angle-weighted reference (Newell face normals, atan2 corner angles, as in `normals_accuracy.py`) and against each other: mean, p99, max | **match** when ours and Blender's are within `match_vertex_normal_max_deg` (0.01°) everywhere |
| gltf_export | both .glb files read back with our own reader (positions, normals, indices of every primitive): position and normal error against the input after undoing the file's axis convention, Hausdorff against the input, triangles shared by the two files (same winding), import by `meshforge::io::gltf::import`, file sizes | **match** when both files reproduce the input (Hausdorff <= 1e-4 %, normal error <= 0.05°, no flipped triangles, importable) with the same vertex and triangle counts |

The thresholds are in each case's `quality` block in `cases.json` (defaults above). They were set before the first comparison run: "match" is the floating-point floor of comparing a mesh with itself (measured: Hausdorff <= 4e-6 %, normal mean <= 0.01°); bevel's tolerance is 10 % of the bevel offset.

Three fixes came out of building this. The Blender side's Decimate modifier setup never returned the modifier, so as committed since 6b6baba `blender_bench.py` raised an AttributeError on `decimate_50pct` / `decimate_10pct` (`decimate-quality` drives Blender separately and was not affected). `weights::bvh` computed the closest point on a triangle in f32, and on thin triangles (booleans make many) the Voronoi-region arithmetic lost enough digits to miss by up to 1e-3 of the triangle's size: a boolean result compared with itself showed a Hausdorff of 0.056 %. It now computes in f64 (this also makes weight transfer and `decimate-quality` slightly more exact). And `quality::compare` measured the normal deviation at vertex samples too, where the "closest face" is an arbitrary one of the faces around the vertex (up to 90° on a box edge); it now uses area samples only and also reports the max.

### Results: speed and quality from one run (2026-11-28, farm job 48c2ebf1, node z13flow, 4 threads)

Branch `bench-quality` at 22322c7. AMD Ryzen AI Max+ 395 (32 logical CPUs), Blender 5.0.1, `-t 4` / `--threads 4`, warm-up 1 + 5 repeats, medians. Every row's speed and quality come from the same job: the timed op's own output, written untimed. Synthetic and CC0 inputs only. The full score-card (`scorecard.md`) also has the exact numbers per case; an earlier run of the same harness (job e063d909, same node, c695101) gave the same verdicts and quality numbers, and speed-ups within 10 % except the sub-millisecond cube subdivisions (noise).

| op (cases) | speed-up vs Blender | what is checked | numbers (ours vs Blender) | verdict |
|---|---:|---|---|---|
| extrude_faces | **53.2x** | Hausdorff, normals, boundary | H 0, normal dev 0 | **match** |
| subdivide_cc (cube L2, L3; sphere L2, L3) | **93.7x, 37.7x, 20.7x, 34.9x** | Hausdorff, normals, closed, volume | H <= 5.2e-5 %, normal mean <= 0.01° (max 0.14°), volume Δ <= 1.8e-7 | **match**: same plain Catmull-Clark on both inputs (closed, no creases, triangles at the sphere poles); no boundary or crease rules are exercised by these cases |
| mirror_x | **7.4x** | Hausdorff, normals, boundary | H 0 | **match** |
| merge_by_distance | **16.1x** | Hausdorff, normals, boundary | identical faces and vertex order, max vertex difference 0 | **match** |
| vertex_normals | 1.80x (cached index 2.98x) | per-vertex angle vs f64 reference and vs Blender | vs f64: ours mean 1.4e-6°, p99 4.5e-6°, max 7.8e-6°; Blender mean 4.0e-4°, p99 4.8e-3°, max 0.064° | **within tolerance**: ours is closer to the f64 reference than Blender's (max 8000x smaller); they differ by up to 0.064° because of Blender's error |
| gltf_export | **11.0x** | both .glb read back: positions, normals, indices vs input; import; size | position and normal error 0 for both, 1,002,001 vertices and 2,000,000 triangles each, 48.0 MB each, both import | **match**; the files differ only in axis convention: Blender converts its Z-up frame to Y-up, meshforge writes its (Y-up) coordinates unchanged |
| bevel | **3.98x** | Hausdorff, normals, closed, volume; clay render | H 0.042 % (7 % of the bevel width), mean 8.3e-6 %, normal mean 0.002°, p95 0°, max 32.9°; same counts; volume Δ 7.8e-8 | **within tolerance**, with one systematic difference: the 8 corner patches (flat centre triangle 7 % of the bevel width off Blender's rounded patch, crease 32.9°). **Fixed on `bevel-corners`** (see "Bevel corner patches" below): H 0.001 % (0.17 % of the bevel width), normal max 0.45° |
| boolean_union | **17.9x** | Hausdorff, normals, closed, volume | H 4.5e-6 %, normal mean 0.01°, closed both, volume Δ 2.4e-9 | **match** (triangulations differ; the surface is the same) |
| boolean_difference | **27.6x** | Hausdorff, normals, closed, volume | H 2.6e-6 %, normal mean 0.01°, closed both, volume Δ 5.0e-9 | **match** |
| uv_unwrap_pack | 0.30x | stretch, flips, overlap, packing | L2 1.0008 vs 1.0224, max 1.04 vs 1.59, 0 flips, 0 overlap, pack 61.4 % vs 56.6 % | **within tolerance** (better UVs, but LSCM + ARAP against Smart UV Project's projection is not the same work and 3.4x slower) |
| uv_project_pack | **3.74x** | the same | L2 1.0011 vs 1.0224, max 1.12 vs 1.59, 0 flips, 0 overlap, pack 67.9 % vs 56.6 % | **within tolerance** (no worse anywhere) |
| uv_project_body (CC0 body, numbers only) | **2.60x** | the same | L2 1.0013 vs 1.0185, max 1.34 vs 1.68, 0 flips, overlap 0 vs 0.02 %, pack 39.1 % vs 27.9 % | **within tolerance** (no worse anywhere) |
| decimate_50pct | **4.78x** | each result vs input; ours vs Blender | vs input: H 6.2e-4 % vs 3.2e-4 %, mean 1.4e-4 % vs 9.1e-5 %, normal mean 0.12° both, 0 flips | **differs**: on this smooth uniform sphere our error is 1.9x Blender's (both under 0.001 % of the diagonal) |
| decimate_10pct | **2.81x** | the same | vs input: H 0.0030 % vs 0.0025 % (1.22x), mean 7.6e-4 % vs 5.3e-4 % (1.43x), normal mean 0.34° vs 0.32°, 0 flips | **differs** (mean error 1.43x, over the 1.25x limit) |

Geometric-mean speed-up 9.20x over 17 cases, 15 at 2x or better; verdicts: 10 match, 5 within tolerance, 2 differ. Blender start-up (not in any time): 224 ms.

On the decimate rows: `decimate-quality` (above) measures more inputs; there meshforge's Hausdorff is within about 1.35x of Blender's, better on the body and on the noisy sphere at 50 %, and it keeps UV seams where Blender does not. On the timed case's dense, perfectly regular sphere, Blender's collapse is about 1.5-2x more accurate. That is a real gap for meshforge to close, not a measurement artefact.

![bevel corner, Blender left, meshforge right](results/bevel-corner-48c2ebf1.png)

### Bevel corner patches (branch `bevel-corners`, farm jobs a4dc11f6 on z13flow and 40ef1780 on ohanarestore)

Corner patch interiors were placed in a flat n-gon domain (mean value coordinates), which put the inner ring near the corners. Now they start from a gnomonic grid through the profile points and are relaxed to a discrete harmonic patch in the superellipsoid's weight space (on a sphere octant: umbrella relaxation with radial projection). Topology and counts are unchanged. Before (main ae63d36) and after, same job, same Blender, 4 threads; the quality numbers are identical in both jobs (deterministic):

| case (segments) | Hausdorff before -> after (% diag) | normal max before -> after | speed-up after (a4dc11f6, z13flow, quiet) |
|---|---|---|---:|
| bevel (3) | 0.042 % -> **0.001 %** (7 % -> 0.17 % of the bevel width) | 32.86° -> **0.45°** | 3.25x (ours 4.70 ms, before 4.69 ms) |
| bevel_s1 (1) | 0 -> 0 (match) | 0° -> 0° | 3.20x |
| bevel_s2 (2) | 1.7e-6 % -> 1.7e-6 % (match) | 0.03° -> 0.03° | 3.49x |
| bevel_s5 (5) | 0.018 % -> **0.002 %** | 16.81° -> **0.90°** | 3.70x |

Our bevel time is unchanged (the relaxation costs nothing measurable on the 8 corners); the speed-up moves with Blender's own run-to-run noise (15.3-16.2 ms in a4dc11f6).

![bevel corner after the fix, Blender left, meshforge right](results/bevel-corner-40ef1780.png)

![bevel corner, 5 segments, Blender left, meshforge right](results/bevel-corner-s5-40ef1780.png)

`bevel`, one cube corner (offset 0.02, 3 segments, profile 0.5), Cycles clay render with edges drawn: Blender 5.0.1 on the left, meshforge on the right, from the meshes of job 48c2ebf1. The edge bands are the same; the corner patch is where the two differ.

## Decimation quality (`decimate-quality`)

Timing a simplifier without its output quality is meaningless, so decimation
also has a quality comparison:

```sh
cargo build --release -p meshforge-bench
target/release/decimate-quality --threads 4 --samples 100000 \
  [--only sphere,noisy_sphere,seam_grid,bench_sphere,body,hlab] [--json out.json] [--work DIR]
```

For each input it writes `input.glb`, runs `decimate_quality.py` in headless
Blender (`-b --factory-startup`, never a window) which imports it with
`merge_vertices=True` (so UV seams are corner data, as in meshforge, not open
borders), applies the Collapse modifier (`use_collapse_triangulate=True`, no
symmetry) to one object and exports the result. meshforge then decimates the
same input to **Blender's exact triangle count**, and both results (plus, for
hlab samples, hlab's own shipped tier at that count) are measured against the
input with `meshforge::ops::decimate::quality::compare`: two-sided sampled
Hausdorff, mean and RMS distance (relative to the bounding-box diagonal),
normal deviation, faces facing away from the input, Sander L2 UV stretch,
boundary and UV-seam deviation and length, and skin-weight error (Blender's
joints are matched to the input's by bone name). The table also lists Blender's
modifier-apply time and meshforge's decimate time for each input. Temporary
files are deleted. Inputs: `sphere` (UV sphere 128 x 64, with its UV seam and
poles), `noisy_sphere` (1 % radial noise), `seam_grid` (wavy 100 x 100 grid
with two UV charts), `bench_sphere` (the timed case's input), `body` (the CC0
MakeHuman body, written only together with its base-layer shorts and top;
only the body is decimated and measured; nothing is rendered) and `hlab/*`
(the hero of each sample in the git-ignored `testdata/hlab/`, or `$HLAB_DIR`,
decimated to the triangle counts of the sample's own mobile, game, phone and
crowd tiers).

## Results JSON (`meshforge-bench-results/1`)

`blender.json` and `meshforge.json` use the same schema:

```jsonc
{
  "schema": "meshforge-bench-results/1",
  "tool": "blender",                 // or "meshforge"
  "tool_version": "5.0.1",           // meshforge: crate version, ideally + git sha
  "node": "luzz",                    // short hostname (hostname -s)
  "threads": 4,                      // the thread count the op was allowed
  "cases_sha256": "…",               // sha256 of the cases.json bytes used
  "timestamp": "2026-11-27T18:41:17+00:00",   // UTC, ISO 8601
  "startup_ms": { "samples_ms": [380.6, 364.0, 409.0], "min_ms": 364.0, "median_ms": 380.6 },  // blender only; null otherwise
  "blender_argv_threads": 4,         // blender only: the -t value Blender was started with
  "render_threads": 4,               // blender only: scene.render.threads as Blender reports it
  "cases": [
    {
      "name": "extrude_faces",
      "op": "extrude_faces",
      "status": "ok",                // or "error", with "error": "message" and no timings
      "impl": "bpy.ops.mesh.extrude_region_shrink_fatten (edit mode)",   // what was timed
      "impl_variant": "default",
      "threads": 4,
      "warmup": 1,
      "repeat": 5,
      "setup_ms": 103.8,              // untimed input generation, for information
      "input_counts":  { "verts": 263169, "edges": 525312, "faces": 262144 },
      "output_counts": { "verts": 264193, "edges": 527360, "faces": 263168 },
      "times_ms": [118.9, 117.1, 117.1, 116.3, 115.8],   // one per timed repeat, warm-up excluded
      "min_ms": 115.8, "median_ms": 117.1, "mean_ms": 117.1, "stdev_ms": 1.1,
      "expect_match": true,          // output_counts == cases.json expect (if present)
      "extra": { },                  // optional, case-specific (gltf: glb_bytes, glb_vertices, glb_triangles;
                                     // vertex_normals: repeated_edits {min_ms, median_ms, mean_ms, stdev_ms, impl}, ...)
      "mem": {                       // untimed memory pass in a fresh process (see "Peak memory"); absent with MESHFORGE_BENCH_MEM=0
        "status": "ok",              // "unsupported" off Linux, "error" with "error": "…"
        "method": "linux-vmhwm-clear_refs",
        "reset_ok": true, "malloc_trim": true,
        "allocator_reset": "glibc malloc_trim(0) + jemalloc MALLOC_CONF=dirty_decay_ms:0,muzzy_decay_ms:0",
        "rss_before_kib": 412340,    // RSS just before the op (input copy in place)
        "peak_kib": 498812,          // process peak RSS during the op (VmHWM)
        "rss_after_kib": 470100,
        "op_peak_extra_kib": 86472   // peak_kib - rss_before_kib: the op's own memory
      }
    }
  ]
}
```

`machine.json` (written by the runner through Blender's Python): `hostname`, `os`, `kernel`, `os_release`, `machine`, `cpu_model`, `physical_cores`, `logical_cpus`, `performance_cores` (Mac), `ram_bytes`, `blender_version`, `blender_build_hash`, `python`.

## Weight editing (`rig_weights_bench.py`, phase `rig-weights`)

`weights_normalize_body`, `weights_limit_body`, `weights_clean_body` and
`weights_smooth_body` time Blender's vertex-group operators
(`bpy.ops.object.vertex_group_normalize_all`, `vertex_group_limit_total`,
`vertex_group_clean`, `vertex_group_smooth`; every group, every vertex)
against `meshforge::skin_edit` on the same weights. The input file
(`weights_body_full_s1.mfw`, written once by `meshforge-bench
--write-inputs`): the CC0 MakeHuman body joined with its base layer (shorts
and top) as one mesh, Catmull-Clark subdivided once, weighted by
`auto_weights` against `skeleton.txt`, every weight then scaled by a fixed
factor in 0.5..1 so the sums are off 1 (no weight above 1: Blender's groups
clamp). `weights_levels_body` and `weights_quantize_body` time
`vertex_group_levels` and `vertex_group_quantize` against `adjust_weights` the
same way. Blender builds its vertex groups from the file untimed (one group
per joint, joint order); smooth runs in edit mode with every vertex
selected (the operator's poll needs edit or weight-paint mode). Numbers
only: the body is never rendered.

Quality (`bench-quality`, from `<case>.weights.bin` on both sides): the
largest and mean |weight difference| per (vertex, joint), a missing weight
counting 0; per side the vertices whose weights do not sum to 1 (1e-4),
influences per vertex and vertices whose joint sets differ. Normalize,
limit and clean follow rules both sides document, so they are judged
(match: 1e-5); smooth uses different formulas (ours: `(1 - factor) x own +
factor x neighbour mean` per pass), so its difference is reported.

## Rig constraints (`rig_constraints_bench.py`, phase `rig-constraints`)

Copies of a small mechanical rig on one skeleton, its root and control
joints keyed (the module tables are the same in
`crates/meshforge-bench/src/rig.rs` and the Python file). Joints have
unrotated rests on both sides, so poses compare directly.

- `rig_constraints_eval`: every constraint type but `ik`, 32 rigs (384
  joints, 352 constraints), 60 frames.
- `rig_ik_two_bone`: 64 two-bone arms with a moving target and pole.
- `rig_ik_chain`: 16 chains of 8 joints.
- `rig_bake`: the first rig baked to an action.

Ours is the `constraint_bake` command in every row (JSON in, every frame
sampled, solved and keyed). Blender's is `scene.frame_set` over the same
frames for the first three (it evaluates and keeps nothing, so it does
less) and `bpy.ops.nla.bake` with visual keying for `rig_bake`.

Quality: a marker tetrahedron per constrained joint at 4 frames, moved by
the joint (rotation included for the constraint rows; positions only for
`ik`, whose roll conventions differ), compared as a mesh. An 8-joint
chain has many solutions, so `rig_ik_chain` compares the tips.
Both solvers run with the settings a new `ik` constraint has (ours: at
most 100 steps, to 1e-5 of the chain's length); neither side was tuned, so
read the `ik` times with their tip errors.
`extra.tip_error_max` is the largest distance from tip to target over all
frames, per side. Blender's `ik` sits on the bone whose tail reaches the
target; ours on the joint there.

The memory of the first three rows is not like for like: our command keeps
the action it writes (38,373 keys in `rig_constraints_eval`), while
`scene.frame_set` stores nothing.

## Weld, Smooth and Cast modifiers (`mod_weld_bench.py`, phase `mod-weld`)

These rows put one modifier on a fresh object and time the evaluated
depsgraph. They compare it with `ModifierStack::evaluate` on a fresh stack
holding the same stage (no cache; both sides copy the input):

- `mod_weld_noisy_grid`: Weld, mode all, 0.001. The input
  (`grid_split_noisy`) is a 512 x 512 grid whose faces own their corners,
  with every coordinate nudged by up to 1e-4 (a hash of the corner index).
- `mod_smooth_terrain_x10`: Smooth, factor 0.5, 10 passes, on an open 384
  x 384 terrain.
- `mod_cast_sphere_cube`: Cast to a sphere, factor 1, automatic size, on a
  cube of 6 x 128 x 128 quads.

Both sides define these the same way: the weld groups and their means, the
midpoint average of Smooth, and Cast's projection and automatic size
(measured against Blender 5.0.1 as a black box; see the module docs of
`modifiers::weld` and `modifiers::cast`). So quality is the largest vertex
difference, with the same vertex order and faces on both sides. Only the
order of the float sums differs. The `cast_matches_blender` and
`smooth_matches_blender` tests in `modifiers::stack` check the other
shapes and options against Blender's own output.

## Peak memory (every case, both sides)

Memory is measured in a **separate, untimed pass**: after a case is timed,
each side starts a fresh child process of itself for that case
(`meshforge-bench --mem-pass`, `blender -b -t T --factory-startup --python
blender_bench.py -- --mem-pass`), so the timed numbers keep exactly the method
above (the only change on the timed path is one atomic flag read outside the
clock). In the child, on Linux, both sides do the same steps in the same order:

1. build the input exactly as for timing and prepare one fresh input
   (meshforge: the case runner and a clone of the input mesh; Blender: the
   case's `prepare()`), then `gc.collect()` (Blender) and glibc
   `malloc_trim(0)` on both sides, so freed setup memory is given back
   instead of reused by the op. meshforge-bench uses the system allocator
   (glibc), where that is enough. Blender 5.0.1 links **jemalloc** (it
   exports `malloc`, `mallocx`, `malloc_conf`), which keeps freed pages for
   10 s (decay) and ignores `malloc_trim`; so the Blender child, and only
   the child (never the timing process), is started with
   `MALLOC_CONF=dirty_decay_ms:0,muzzy_decay_ms:0`, which returns freed
   pages at once. `mem.allocator_reset` records which reset ran;
2. reset the kernel's peak-RSS mark: write `5` to `/proc/self/clear_refs`
   (Linux 4.0+; sets VmHWM to the current RSS), then read `VmRSS` from
   `/proc/self/status` (**before**);
3. run exactly the region the timer covers, once (meshforge: the first
   `timed()` call of the runner, on the same rayon pool; Blender: `op.run()`
   with the GC disabled, as timed);
4. read `VmHWM` (**peak**).

Reported per case under `mem`: `op_peak_extra_kib = peak - before` (the op's
own resident memory at its highest point, transients and all threads
included) and `peak_kib` (the process's absolute peak, which for Blender
includes Blender itself and its scene). `compare.py` prints a second table:
ours MB, Blender MB, Blender/ours (above 1 means meshforge uses less) and both
absolute peaks. Ratios are left out when both sides are under 1 MiB, where
page granularity (4 KiB) and allocator slack dominate.

Why a fresh process: measured in the timing process after the timed repeats,
the op reuses pages that earlier repeats freed but the allocator kept (glibc's
`malloc_trim` does not return the top of a worker thread's arena), and the
delta collapses (subdivide_cc_sphere64_l3 read 0.1 MiB for a 129k-face
result). In a fresh process the op's allocations land on new pages. Fair: the
same kernel counter, peak reset and bracketed region on both sides, each
allocator's freed pages given back before the op (glibc: `malloc_trim`;
Blender's jemalloc: zero decay), same input bytes, same thread count.
Without the jemalloc setting Blender's figures were understated wherever
setup freed memory (measured locally, Blender side, 3 runs each, default vs
zero decay: stl_import 26 vs 45 MiB, loft_circle_square 0.29 vs 2.36 MiB,
helix_spring 2-4 vs 2.5-6.5 MiB). Limits: it is the op's first call in the
process, so any one-time lazy initialisation of either tool counts: for
Blender's gltf_export the glTF add-on's first call keeps about 14.3 MiB
resident (a second call keeps 36 KiB; a local check of the first call on a
cube read 14.1 MiB), and on the tiny cases 0.5-4.5 MiB. The Revolve case
picks Blender's normal flip with a 16-step probe revolve before the measured
call (the orientation does not depend on the step count), so the probe
leaves almost no freed pages behind; a full-size probe made the measured
call reuse its pages (0 MiB in 2 of 3 rounds; with zero jemalloc decay it
still reads 8.5-10.6 MiB against 20-26 MiB with the small probe, so the small
probe stays). Likewise text_ttf's setup
evaluates probe glyphs (cap height, kerning steps): its memory child gets the
timing process's probe results (`--mem-setup`) instead of probing again (with
probes the measured call read 0 MiB; with zero jemalloc decay still only
0.8-1.0 MiB against 3.3-5.2 MiB with `--mem-setup`, so it stays). RSS counts touched pages, not
reserved address space. If `clear_refs` is not writable, `method` says
`noreset (lower bound)` and `status` is `unknown` unless the op raised the
old peak; off Linux `status` is `unsupported`. `MESHFORGE_BENCH_MEM=0` skips
the pass on both sides.

### Results: speed and peak memory, every case (2026-12-04, boat.dev xlarge, sandbox bx_986mqhaf, 16 vCPU AMD EPYC, kernel 6.8.0-117, 4 threads, branch `bench-memory` at a82648b on main 2a25ce4)

Median of 3 rounds (each round: every case timed, then its fresh-process
memory pass, Blender's child with zero jemalloc decay); full gate green in
the same sandbox before timing. 1-min load at timing start 0.89, at the end
1.16. MB = MiB; "ours MB" / "Blender MB" = the op's own memory, "peak MB" =
absolute process peak. Memory ratios only where both sides are above 0 and
one reaches 1 MiB. Method check on the same VM: 50 MiB touched after a
210 MiB earlier peak reads 50.0 MiB.

| case | ours ms | Blender ms | speed-up | quality | ours MB | Blender MB | Blender/ours | ours peak MB | Blender peak MB |
|---|---:|---:|---:|---|---:|---:|---:|---:|---:|
| extrude_faces | 7.411 | 393 | 53.01x | match | 10.2 | 78.1 | 7.65x | 57.1 | 652 |
| subdivide_cc_cube_l2 | 0.003 | 0.489 | 186.36x | match | 0.19 | 2.61 | 13.63x | 4.24 | 297 |
| subdivide_cc_cube_l3 | 0.009 | 0.818 | 89.69x | match | 0.23 | 0.75 | – | 4.18 | 299 |
| subdivide_cc_sphere64_l2 | 0.885 | 11.1 | 12.51x | match | 3.48 | 15.6 | 4.47x | 8.00 | 313 |
| subdivide_cc_sphere64_l3 | 3.477 | 84.1 | 24.18x | match | 14.9 | 73.9 | 4.95x | 19.5 | 371 |
| mirror_x | 15.5 | 102 | 6.56x | match | 57.9 | 186 | 3.22x | 105 | 509 |
| merge_by_distance | 48.7 | 861 | 17.67x | match | 85.7 | 139 | 1.62x | 188 | 738 |
| vertex_normals | 4.801 | 6.626 | 1.38x | within tolerance | 7.00 | 22.0 | 3.14x | 95.6 | 365 |
| gltf_export | 101 | 758 | 7.49x | match | 192 | 759 | 3.96x | 357 | 1130 |
| bevel | 4.820 | 23.3 | 4.84x | within tolerance | 7.70 | 29.1 | 3.78x | 16.1 | 323 |
| bevel_s1 | 5.030 | 22.0 | 4.38x | match | 7.19 | 27.3 | 3.80x | 15.6 | 329 |
| bevel_s2 | 4.370 | 29.8 | 6.81x | match | 7.29 | 29.4 | 4.03x | 15.7 | 326 |
| bevel_s5 | 5.565 | 30.3 | 5.45x | within tolerance | 8.08 | 31.3 | 3.88x | 16.5 | 329 |
| boolean_union | 8.540 | 157 | 18.39x | match | 10.7 | 60.9 | 5.68x | 17.4 | 356 |
| boolean_difference | 18.3 | 455 | 24.84x | match | 17.6 | 73.9 | 4.20x | 23.4 | 370 |
| uv_unwrap_pack | 70.6 | 33.1 | 0.47x | within tolerance | 23.4 | 6.82 | 0.29x | 33.4 | 335 |
| uv_project_pack | 7.335 | 29.0 | 3.96x | within tolerance | 12.2 | 5.50 | 0.45x | 22.3 | 336 |
| uv_project_body | 4.709 | 11.1 | 2.36x | within tolerance | 6.02 | 1.71 | 0.28x | 11.8 | 313 |
| decimate_50pct | 930 | 6589 | 7.09x | differs | 382 | 623 | 1.63x | 471 | 967 |
| decimate_50pct_guard | 4421 | 6637 | 1.50x | differs | 497 | 623 | 1.25x | 586 | 967 |
| decimate_10pct | 1933 | 10607 | 5.49x | differs | 396 | 606 | 1.53x | 484 | 944 |
| decimate_10pct_guard | 11757 | 10806 | 0.92x | differs | 509 | 602 | 1.18x | 598 | 944 |
| revolve_vase | 5.163 | 8.392 | 1.63x | match | 15.7 | 19.8 | 1.26x | 19.8 | 318 |
| loft_circle_square | 0.534 | 11.3 | 21.12x | match | 1.82 | 2.30 | 1.26x | 5.95 | 295 |
| sweep_pipe_knot | 2.058 | 2.967 | 1.44x | within tolerance | 9.31 | 8.07 | 0.87x | 13.4 | 303 |
| helix_spring | 0.333 | 1.523 | 4.57x | within tolerance | 2.45 | 2.38 | 0.97x | 6.36 | 299 |
| text_ttf | 1.189 | 2.160 | 1.82x | within tolerance | 1.79 | 4.55 | 2.54x | 5.84 | 299 |
| array_linear | 0.578 | 1.605 | 2.78x | match | 3.09 | 4.58 | 1.48x | 7.40 | 299 |
| array_linear_merge | 6.001 | 8.629 | 1.44x | match | 20.1 | 25.2 | 1.25x | 24.4 | 322 |
| array_radial | 0.013 | 0.418 | 31.24x | match | 0.34 | 0.20 | – | 4.58 | 295 |
| stl_export | 11.6 | 26.9 | 2.33x | match | 17.9 | 3.07 | 0.17x | 43.6 | 306 |
| stl_import | 15.1 | 32.9 | 2.19x | match | 53.9 | 45.5 | 0.84x | 89.9 | 360 |

Speed: geometric mean 5.98x over 32 cases, 24 at 2x or better.
Memory: geometric mean Blender/ours 1.85x over 30 cases (both sides > 0, one side >= 1 MiB); meshforge uses less in 23 of 30. Without stl_export: 2.01x (stl_export alone pulls the mean down 8%).

Our memory is stable to about 2% between rounds; Blender's varies more
(revolve 20-28 MB, sweep 8-12 MB, array_linear 3-9 MB, the tiny cases
0.6-4.7 MB). stl_export pulls the memory mean down about 8% (Blender writes
triangles to the file as it goes, 3.1 MB; we build the buffer first,
17.9 MB). meshforge also uses more memory on the UV cases, sweep and STL
import; helix is even.

## Allocator (shipped CLI and benchmark)

The native `meshforge` CLI ships an allocator setting, and meshforge-bench uses
the same one: one source file, `crates/meshforge-cli/src/alloc.rs`, called
first thing in the CLI's `main` and included by meshforge-bench (`#[path]`),
which calls it in its timing process and in its memory-pass child. On Linux
with glibc it keeps freed heap pages for reuse: `mallopt(M_TRIM_THRESHOLD,
64 MiB)`, `M_MMAP_THRESHOLD` 32 MiB (glibc's maximum), `M_TOP_PAD` 64 MiB.
Blender's jemalloc retains freed pages in the same way (10 s decay), so its
repeats run on warm pages too. On macOS, Windows and musl nothing changes,
and the library crate and the wasm builds never set anything (the wasm
allocator never returns memory anyway). Off switches:
`MESHFORGE_MALLOC_RETAIN=0` (CLI), `MESHFORGE_BENCH_RETAIN=0` (bench). The
result file records the setting under `allocator`.

The memory pass is unchanged in method: the child runs with the shipped
setting, then `malloc_trim(0)` (which ignores the thresholds) gives free
memory back before the op, as Blender's child runs with zero jemalloc decay.

Why: glibc's defaults give the heap top and blocks above the dynamic mmap
threshold back to the kernel at `free`, so the next op faults its arrays in
again; on boat.dev xlarge VMs (Firecracker with `page_reporting`, so freed
guest pages go back to the host) a fault costs about 0.7-2 us per 4 KiB page
(`target/release/hostprobe`), and alternate repeats ran 2-4x slower than their
warm time (array_linear 1.32 vs 0.39 ms on sandbox bx_askwpud5). One thread vs
four made no difference on the short ops, so rayon wake-ups were not the
cause.

### Measured: glibc default vs this setting vs mimalloc (sandbox bx_y399cnr4)

One boat.dev xlarge VM (16 vCPU AMD EPYC, kernel 6.8.0-117), every case,
3 rounds with the arm order rotated, Blender timed alongside each arm as the
host control; 1-min load 0.84 at timing start, 1.10 at the end. Arms: main
434b367 (glibc defaults), this setting ("mallopt"), mimalloc 0.1.52 (v3) as
global allocator with its defaults, and mimalloc with
`MIMALLOC_ARENA_EAGER_COMMIT=0`. The mallopt and mimalloc arms also carry the
extrude change of the same branch. Op memory: each arm's memory-pass child
with that arm's allocator (mimalloc reset: `mi_collect(true)`).

| | main (glibc) | mallopt (shipped) | mimalloc | mimalloc, eager commit off |
|---|---:|---:|---:|---:|
| geomean speed-up vs Blender, 37 cases | 4.62x | 5.28x | 5.57x | 5.24x |
| time vs main, geomean over cases | 1 | 0.876 | 0.838 | 0.877 |
| op memory vs main, geomean (34 cases >= 1 MiB) | 1 | 1.05x | 2.62x | 1.22x |
| cases with op memory > 10% above main | - | 6 | 32 | 21 |
| CLI max RSS, idle (`--version`) | 4.5 MB | 4.5 MB | 10.5 MB | 4.9 MB |
| CLI max RSS, small job | 8.0 MB | 8.0 MB | 17.9 MB | 8.5 MB |
| CLI long session (61 ops), RSS at exit | (see below) | 167-188 MiB | 328-398 MiB | 256-271 MiB |
| CLI binary / release archive | 11.31 / 4.32 MB | 11.31 / 4.32 MB | 11.54 / 4.40 MB | same |

mallopt is shipped: nearly all of mimalloc's speed (0.876 vs 0.838 of main's
time), op memory and idle/small-job RSS at main's level (the footprint ratios
stay 61x idle and 40x small job vs Blender), and the lowest long-session RSS
of the retaining allocators. mimalloc's defaults cost 2.3x idle RSS and 2.6x op
memory; with eager commit off it is no faster than mallopt and still uses
more memory. The cost of keeping pages: in the long session
(`scripts/session-rss.sh`, a release-check step with a 224 MiB budget) the
process ends near its peak, 167-188 MiB on the VM against about 100-115 MiB
with glibc's defaults (local, 12 threads). Lowering the trim threshold to
32 or 16 MiB did not change that (the kept pages are heap holes below the top
and the 32 MiB mmap threshold), and capping glibc arenas made the parallel
ops slower, so neither is used. One case pays: extrude_faces' op memory
(21.6 vs 10.3 MiB on main; its grown half-edge array is copied in the heap
instead of remapped).

## Footprint (`footprint.sh`): size and memory vs Blender

Goal: meshforge about 100x smaller than Blender. `footprint.sh` measures both
on the same machine and writes `footprint.json` (schema
`meshforge-footprint/1`) and `footprint.md` (the board table, with ratios
Blender / meshforge, so above 1 means meshforge is smaller):

```sh
cargo build --release -p meshforge-cli
BLENDER_CACHE=~/.cache/blender-bench bench-blender/footprint.sh --out /tmp/fp   # --runs 3 (default)
```

* **installed:** the CLI binary (`MESHFORGE_BIN`, default
  `target/release/meshforge`) vs Blender's extracted folder (every file,
  symlinks not followed);
* **download:** the CLI release archive (`MESHFORGE_ARCHIVE`, else
  `dist/release/meshforge-<ver>-*linux*.tar.gz`, else one built the way
  `scripts/release-binaries.sh` builds it) vs Blender's `.tar.xz`;
* **wasm:** every `.wasm` in `dist/partii/meshforge/<ver>/` (else `web/pkg*`,
  or `MESHFORGE_WASM`): raw, gzip -9 and brotli -q 11 (when the `brotli`
  tool or Python module exists);
* **max RSS** (GNU `/usr/bin/time -f %M`, median of `--runs`): idle start-up
  (`meshforge --version` vs `blender -b --factory-startup -noaudio -P` a
  script that only does `import bpy`) and one small job, the same both sides:
  a 1 m cube, bevel all 12 edges (3 segments, width 0.1, applied), write a
  `.glb` (`meshforge apply -e ... -o x.glb` vs `bpy` cube + Bevel modifier +
  `export_scene.gltf`). Both runs must exit 0 and write a non-empty file.

GNU time is the launcher on purpose: Linux keeps the parent's RSS
high-water mark across fork/vfork + exec, so `wait4()` from Python reports
Python's own ~14 MB as the floor. The launcher's floor (`/bin/true`, 1.1 MB
on luzz) is recorded as `max_rss.launcher_floor`. Max RSS counts resident
pages, shared and clean ones included: for meshforge most of it is code
pages of the binary and of glibc (see below), not heap.

Where meshforge's resident memory goes (0.4.x, x86_64 glibc, luzz; process
paused at `exit_group`, `/proc/PID/smaps`): idle 4.2 MB = shared libraries
2.1 MB (libc 1.36, libm 0.37, ld.so 0.22, libgcc_s 0.16) + our code pages
1.08 MB + read-only data 0.84 MB (half of it is the dynamic relocations,
`.rela.dyn` 263 KB, and the `.data.rel.ro` they patch, 242 KB: PIE) + heap
and stack 0.25 MB. The small job adds about 2 MB of code pages (the kernel
maps 64 KB around each code page fault) and almost no heap (cube: 150 KB);
the rayon pool costs nothing measurable here (`RAYON_NUM_THREADS=1` reads
the same). So there is no cheap cut left: the relocations (about 0.5 MB)
go only with a non-PIE binary (no ASLR) or RELR packing (glibc 2.36+, but
the release binaries target glibc 2.17), and the 2.1 MB of shared libraries
only with a static musl build (with a slower allocator). Neither is a cheap
or free change, so neither is done; 2.5 MB idle is out of reach without one.

Size cuts made for this goal: the wasm-bindgen builds drop the wasm `name`
section (`--remove-name-section`, scripts/build-wasm.sh; 0.4.0:
meshforge_bg.wasm 5.85 -> 3.08 MB raw, 1.23 -> 0.99 MB gzip;
weights 1.42 -> 0.83 MB raw, 0.35 -> 0.29 MB gzip), the npm WASI CLI is
built stripped, and the native CLI is stripped by the release profile
(`[profile.release.package.meshforge-cli] strip`, 13.4 -> 11.6 MB; the
release archives were already stripped). Code generation is unchanged, so
speed is unchanged.

## meshforge-bench: the contract for the Rust side

The runners call it as:

```sh
target/release/meshforge-bench --cases bench-blender/cases.json --threads T \
  [--repeat R] [--warmup W] [--case NAME]... --out meshforge.json [--mesh-out DIR]
```

It must:

- **CLI**: accept exactly these flags. `--case` is repeatable; with no `--case`, run every case whose `status` is neither `"planned"` nor `"reference"`. `--repeat` / `--warmup` default to `cases.json` `defaults`. An unknown case name: exit 2 with a message. A `planned` case given by name: print `SKIP <name> (planned)` and leave it out. Overwrite `--out` (it is not merged).
- **Threads**: run the op on at most T threads (for example a rayon pool built with `num_threads(T)`) and record T in `threads` at the top level and in every case.
- **Inputs**: build each input with the generators above, from `input.generator` and `input.params`, outside the timed region.
- **Timing**: for each case run `warmup + repeat` iterations; each starts from a fresh copy of the input (copy untimed); time only the op with a monotonic clock (`std::time::Instant`); keep the `repeat` timed values in `times_ms`, in milliseconds as f64, and report `min_ms`, `median_ms` (mean of the middle two for an even count), `mean_ms`, `stdev_ms` (sample standard deviation, 0 for one value).
- **Ops**: do what `op` + `op_params` say, with the same meaning as the Blender setup above (e.g. `extrude_faces` removes the original faces of the region; `subdivide_cc` with `limit_surface: false` gives level-L Catmull-Clark positions; `mirror` welds the seam within `merge_distance`; `gltf_export` writes a real .glb with positions, normals and indices, no UVs or materials, to a temp file that is deleted afterwards).
- **Output**: write the schema above with `tool: "meshforge"`, `node` = short hostname, `startup_ms: null`, `cases_sha256` of the cases file bytes, and per case `name`, `op`, `status`, `impl` (e.g. `"meshforge::ops::extrude_faces"`), `threads`, `warmup`, `repeat`, `input_counts`, `output_counts`, `times_ms` and the stats. `setup_ms`, `expect_match` and `extra` are optional. A failing case gets `"status": "error"` and an `"error"` string; the process still writes the file and exits 1.
- **Result meshes**: with `--mesh-out DIR`, write the last repeat's result (untimed) as described in "Quality check".
- **Counts**: `output_counts` counts vertices, unique undirected edges and polygons after the op, so `compare.py` can check them against Blender's.

## Local check (2026-11-27)

Apple M5 MacBook Pro (10 cores: 4 performance + 6 efficiency, 24 GB, macOS 27.2.1), Blender 5.0.1 (a3db93c5b259), `-t 4`, warm-up 1 + 5 repeats, through macq without `--clean-gate`. These numbers show the harness works; they are not a published result.

| case | min ms | median ms | mean ms | output counts (V / E / F) |
|---|---:|---:|---:|---|
| extrude_faces | 115.8 | 117.1 | 117.1 | 264193 / 527360 / 263168 |
| subdivide_cc_cube_l2 | 0.180 | 0.215 | 0.219 | 98 / 192 / 96 |
| subdivide_cc_cube_l3 | 0.315 | 0.391 | 0.387 | 386 / 768 / 384 |
| subdivide_cc_sphere64_l2 | 9.90 | 10.1 | 10.1 | 32258 / 64512 / 32256 |
| subdivide_cc_sphere64_l3 | 64.8 | 65.9 | 66.2 | 129026 / 258048 / 129024 |
| mirror_x | 45.8 | 47.6 | 47.4 | 525825 / 1050112 / 524288 |
| merge_by_distance | 518.1 | 523.3 | 525.2 | 263169 / 525312 / 262144 |
| vertex_normals | 2.87 | 2.88 | 2.89 | 523266 / 1047552 / 524288 |
| gltf_export | 400.3 | 407.3 | 407.3 | 1002001 / 2002000 / 1000000 |

Blender start-up (`blender -b --factory-startup --python-expr pass`): 369-422 ms. The whole suite takes about 16 s.

The cube cases run in well under 1 ms, so their timings are noisy and mostly overhead. They stay because they were asked for; the sphere cases are the meaningful Catmull-Clark numbers.

### Boolean cases (2026-11-27, local, not published)

Same M5 MacBook Pro, Blender 5.0.1, `-t 4` / `--threads 4`, warm-up 1 + 5 repeats, run directly (not through macq) on a busy machine (load average 15-27 during the run), median ms:

| case | meshforge | Blender Exact | Blender Fast | Blender Manifold | speed-up vs Exact | output match |
|---|---:|---:|---:|---:|---:|:---:|
| boolean_union | 9.0 | 226 | 41.3 | 39.4 | 25x | closed, volume within 1e-8 |
| boolean_difference | 14.2 | 936 | 52.4 | 39.0 | 66x | closed, volume within 1e-8 |

An earlier run at load ~6-9 measured meshforge at 5.7 / 8.5 ms (Exact 182 / 853 ms). Single-threaded meshforge: 8.9 / 16.2 ms.

### Local decimation results (2026-11-27)

Same M5 MacBook Pro, Blender 5.0.1, `-t 4` / `--threads 4`, run directly on a
busy machine (`uptime` load average 32-35 during the timing run, 42-80 during
the quality run). Output counts identical to Blender's.

| case | meshforge median ms | Blender median ms | speed-up |
|---|---:|---:|---:|
| decimate_50pct | 788 | 2280 | 2.90x |
| decimate_10pct | 2380 | 3729 | 1.57x |

`decimate-quality --samples 100000`, two-sided Hausdorff in % of the bbox
diagonal (meshforge / Blender), same triangle count:

| input | 50 % | 10 % |
|---|---|---|
| UV sphere 128 x 64 (seam + poles) | 0.027 / 0.020 | 0.146 / 0.116 |
| same, no UVs | 0.032 / 0.020 | 0.117 / 0.116 |
| noisy sphere | 0.295 / 0.358 | 0.562 / 0.532 |
| seam grid | 0.004 / 0.004 | 0.029 / 0.026 |
| CC0 body (numeric only) | 0.034 / 0.039 | 0.207 / 0.246 |

Blender does not keep UV seams (seam deviation 1-4.5 % of the diagonal,
UV stretch up), meshforge keeps them (seam deviation <= 0.2 %); much of the
gap on UV meshes is that constraint. Per-tier hlab results are in the
decimate report, not here (hlab data stays out of git).

### Decimation with the Hausdorff guard (farm job 7fba55c6, node z13flow, 4 threads)

Branch `decimate-quality` (ca1d267), quiet host. Default options now bound
every collapse by a tracked-point Hausdorff guard (see the module docs);
`hausdorff_guard: false` is the quadric-only mode.

| case | guard ms | quadric-only ms | Blender ms | guard speed-up | quadric-only speed-up |
|---|---:|---:|---:|---:|---:|
| decimate_50pct | 3047 | 769 | 4456 | 1.46x | 5.8x |
| decimate_10pct | 7573 | 1755 | 8044 | 1.06x | 4.6x |

Quality (`decimate-quality --samples 50000`, Mac via macq job 1818), two-sided
Hausdorff % of the bbox diagonal, meshforge seams on / seams off / Blender:

| input | 50 % | 10 % |
|---|---|---|
| UV sphere | 0.018 / 0.017 / 0.020 | 0.091 / 0.089 / 0.116 |
| noisy sphere | 0.215 / 0.228 / 0.358 | 0.413 / 0.427 / 0.532 |
| seam grid | 0.003 / 0.003 / 0.004 | 0.018 / 0.017 / 0.026 |

The guard costs speed (well under the 2x goal on the bench sphere) and buys
a maximum error below Blender's on every input and hlab tier measured.

#### Two modes side by side (farm job 0b91ff6f, node luzz, 4 threads, 2026-11-28)

Branch `decimate-quality` (4012c95). Cases `decimate_*pct` run
`hausdorff_guard: false` (fast, quadric only); `decimate_*pct_guard` run the
default guard. Quality is bench-quality's error vs the input (ours / Blender).

| case | ours ms | Blender ms | speed-up | H % vs input | mean % vs input | flips |
|---|---:|---:|---:|---|---|---|
| decimate_50pct (fast) | 1379 | 5732 | 4.16x | 6.2e-4 / 3.2e-4 (1.94x) | 1.4e-4 / 9.1e-5 | 0 / 0 |
| decimate_10pct (fast) | 2432 | 9971 | 4.10x | 0.003 / 0.002 (1.20x) | 7.6e-4 / 5.3e-4 | 0 / 0 |
| decimate_50pct_guard | 5882 | 5855 | 1.00x | 4.4e-4 / 3.2e-4 (1.37x) | 1.3e-4 / 9.1e-5 | 0 / 0 |
| decimate_10pct_guard | 11866 | 9896 | 0.83x | 0.002 / 0.002 (0.70x) | 7.0e-4 / 5.3e-4 | 0 / 0 |

**The guarded default is not 2x Blender on the bench sphere: it is about
Blender's speed (1.00x at 50 %, 0.83x at 10 % on luzz; 1.46x / 1.06x on
z13flow).** Only the fast mode meets the speed goal (4.1-5.8x). On this
1M-triangle sphere both modes' errors are tiny (below 0.003 % of the
diagonal) and bench-quality's verdict is "differs" for all four (mean above
the 1.25x limit). On the noisy and seam inputs and on the hlab characters the
guard's maximum error is below Blender's and the fast mode's is not. Same job,
`decimate-quality --guard both --samples 50000` (H % / mean % / flips / ms):

| input | target | Blender | guard | fast |
|---|---|---|---|---|
| sphere | 50 % | 0.020 / 0.0046 / 0 / 40 | 0.018 / 0.0052 / 0 / 81 | 0.027 / 0.0056 / 0 / 19 |
| sphere | 10 % | 0.118 / 0.0310 / 0 / 85 | 0.092 / 0.0313 / 0 / 197 | 0.145 / 0.0342 / 0 / 34 |
| noisy sphere | 50 % | 0.358 / 0.0298 / 15 / 54 | 0.215 / 0.0283 / 23 / 125 | 0.295 / 0.0286 / 18 / 28 |
| noisy sphere | 10 % | 0.532 / 0.0975 / 6 / 66 | 0.467 / 0.0936 / 11 / 236 | 0.562 / 0.1005 / 3 / 37 |
| seam grid | 50 % | 0.004 / 0.0008 / 0 / 54 | 0.003 / 0.0007 / 0 / 96 | 0.004 / 0.0008 / 0 / 21 |
| seam grid | 10 % | 0.026 / 0.0052 / 0 / 73 | 0.019 / 0.0050 / 0 / 272 | 0.028 / 0.0056 / 0 / 37 |

The default stays guard-on until the fast mode is shown no worse than
Blender on the hlab rows (flips, H max, mean, judged LOD renders).

#### Guard speedups (farm job d921e4e4, node k2-pool-08, 4 threads, 2026-11-28)

Branch `decimate-lb` (846db6b) against `main` (4ca64da), both built and run in
the same job. The guard's vanish cost is computed once per plan and cached per
edge, whole tracked triangles are skipped when they cannot raise the maximum
(both exact), and a collapse that would flip a triangle tries the other
candidates before it is deferred.

| case | main ms | branch ms | Blender ms | branch speed-up | H % vs input (ours / Blender) | flips |
|---|---:|---:|---:|---:|---|---|
| decimate_50pct (fast) | 1369 | 1400 | 5912 | 4.22x | 6.2e-4 / 3.2e-4 | 0 / 0 |
| decimate_10pct (fast) | 2481 | 2312 | 10155 | 4.39x | 0.003 / 0.002 | 0 / 0 |
| decimate_50pct_guard | 6291 | 6437 | 5830 | 0.91x | 4.4e-4 / 3.2e-4 | 0 / 0 |
| decimate_10pct_guard | 12846 | 12778 | 10341 | 0.81x | 0.002 / 0.002 | 0 / 0 |

The sphere has no small shells or layers, so its guard time does not change;
the savings are on characters with many small shells (hair, lashes, cards)
at strong reductions. **Guard-on runs at roughly Blender's speed (0.8-0.9x
here) and is meant for offline LOD builds; the fast mode
(`hausdorff_guard: false`, 4.2-4.4x Blender) is the speed path.** Same job,
`decimate-quality --guard both --samples 50000`: every row equals main's
except noisy sphere at 10 % (guard H 0.403 vs 0.467, mean 0.0939 vs 0.0936,
UV stretch 1.385 vs 1.193, 11 flips both).

#### Quality gate for a guard change that moves output (agreed 2026-12-04)

Written down before the run. A change to the guard that changes decimate
output (anything but the quadric-only mode, whose output must stay
byte-identical) passes only if, on **every** row of
`decimate-quality` (`--threads 4`, default 100 000 samples, Blender 5.0.1
headless as the reference on the same input and triangle count):

- **Per row, vs Blender:** the new guard's max Hausdorff <= Blender's, mean
  error <= Blender's, and flipped faces <= Blender's.
- **Fallback where today's guard already loses to Blender:** for a metric on
  a row where today's guard is worse than Blender, the new guard must be no
  worse than today's guard on that metric instead.
- **Aggregate:** the median over rows of (new max Hausdorff / today's max
  Hausdorff) <= 1.05.

Inputs (all rows of `decimate-quality`): plain_sphere, sphere (UVs),
noisy_sphere, seam_grid and bench_sphere (1024 x 512) at 50 % and 10 %; the
CC0 body (with its base layer in the scene) at 50 % and 10 %; every hlab
sample (hero-man, hero-woman, person-1113-00, person-1113-01) at its shipped
tiers' triangle counts (mobile, game, phone, crowd). hlab rows are
measure-only: their numbers may be reported, their meshes and renders stay
out of the repo. "Today's guard" is main at the time of the run
(perf-decimate-guard merged, 9375da3). Why not "within 2 % of today's guard":
max Hausdorff and flips react chaotically to any change in collapse order
(a 10 % change of the queue estimate moved single rows by -21 % to +27 %).

### UV project mode vs Smart UV Project (2026-11-27, farm job 075760f5, node z13flow, 4 threads)

Branch `uv-project` at c53c672. Each row pair comes from one job: Blender 5.0.1 `smart_project` (angle limit 66°, area weight 0) and meshforge `method: "project"` (angle_limit_deg 66, area_weight 0). Margin 0.001 for the timed case and 0.005 for the quality table. Times are medians. Stretch, flips and packing are measured by the same code (`uv::measure`) for both sides. The body is the CC0 MakeHuman body, numbers only.

Timed case: `uv_project_pack` 7.27 ms vs 23.9 ms (**3.29x**); an earlier run on k2n11 (job fb813d32) gave 14.1 vs 44.0 ms (3.13x).

| input | method | charts | L2 stretch | max stretch | flips | pack eff | ms |
|---|---|---:|---:|---:|---:|---:|---:|
| uv_sphere_64x32 | meshforge project | 24 | 1.0012 | 1.11 | 0 | 59.5% | 1.2 |
| uv_sphere_64x32 | Smart UV Project | 6 | 1.0227 | 1.57 | 0 | 53.0% | 1.5 |
| body_game | meshforge project | 784 | 1.0013 | 1.34 | 0 | 36.3% | 35.1 |
| body_game | Smart UV Project | 487 | 1.0185 | 1.68 | 0 | 24.4% | 10.4 |
| cylinder_48x12 | meshforge project | 10 | 1.0005 | 1.06 | 0 | 73.8% | 0.3 |
| cylinder_48x12 | Smart UV Project | 6 | 1.0216 | 1.91 | 0 | 76.3% | 0.4 |
| torus_64x24 | meshforge project | 42 | 1.0011 | 1.10 | 0 | 42.3% | 1.3 |
| torus_64x24 | Smart UV Project | 10 | 1.0221 | 1.60 | 0 | 45.7% | 1.1 |
| mechanical | meshforge project | 21 | 1.0000 | 1.00 | 0 | 77.8% | 0.2 |
| mechanical | Smart UV Project | 21 | 1.0000 | 1.00 | 0 | 76.7% | 0.2 |
| uv_sphere_256x128 | meshforge project | 26 | 1.0011 | 1.12 | 0 | 64.8% | 7.4 |
| uv_sphere_256x128 | Smart UV Project | 6 | 1.0224 | 1.59 | 0 | 53.9% | 24.0 |

Stretch is no worse anywhere (L2 and max), with 0 flips and 0 overlap. Pack efficiency is higher on 4 of 6 inputs and lower on the cylinder (-2.5 points) and the torus (-3.4). Speed: 3.3x on the large sphere, about even on the small inputs, and **3.4x slower on the body**, where packing 784 charts dominates.

`auto` on the same node, before (33df5a4) and after: the same quality numbers on every input, and faster: sphere 64 9.6 to 5.4 ms, body 77.6 to 54.6, cylinder 4.0 to 1.4, torus 8.3 to 4.1, mechanical 2.6 to 0.6, sphere 256 97.2 to 90.7 (that one is dominated by ARAP).

### UV project mode on the body (2026-11-27, farm job d19870f1, node z13flow, 4 threads)

Branch `uv-project-body` at b12c74f (main merged). Same setup as above; the timed cases come from `run_farm.sh --case uv_project_pack --case uv_project_body` (margin 0.001, 21 repeats, medians) and the quality table from `uv_quality` against `uv_quality.py --methods smart_project` (margin 0.005), all in the one job.

Timed cases: `uv_project_body` (CC0 body, new) 4.03 ms vs 10.3 ms (**2.56x**, was 0.29x in job 075760f5); `uv_project_pack` (sphere 256 x 128) 6.70 vs 24.3 ms (**3.63x**, was 3.29x).

| input | method | charts | L2 stretch | max stretch | flips | pack eff | ms |
|---|---|---:|---:|---:|---:|---:|---:|
| uv_sphere_64x32 | meshforge project | 24 | 1.0012 | 1.11 | 0 | 59.5% | 1.4 |
| uv_sphere_64x32 | Smart UV Project | 6 | 1.0227 | 1.57 | 0 | 53.0% | 1.4 |
| body_game | meshforge project | 784 | 1.0013 | 1.34 | 0 | 32.4% | 3.7 |
| body_game | Smart UV Project | 487 | 1.0185 | 1.68 | 0 | 24.4% | 10.2 |
| cylinder_48x12 | meshforge project | 10 | 1.0005 | 1.06 | 0 | 73.8% | 0.3 |
| cylinder_48x12 | Smart UV Project | 6 | 1.0216 | 1.91 | 0 | 76.3% | 0.4 |
| torus_64x24 | meshforge project | 42 | 1.0011 | 1.10 | 0 | 42.3% | 1.2 |
| torus_64x24 | Smart UV Project | 10 | 1.0221 | 1.60 | 0 | 45.7% | 1.1 |
| mechanical | meshforge project | 21 | 1.0000 | 1.00 | 0 | 77.8% | 0.2 |
| mechanical | Smart UV Project | 21 | 1.0000 | 1.00 | 0 | 76.7% | 0.2 |
| uv_sphere_256x128 | meshforge project | 26 | 1.0011 | 1.12 | 0 | 64.8% | 6.4 |
| uv_sphere_256x128 | Smart UV Project | 6 | 1.0224 | 1.59 | 0 | 53.9% | 23.2 |

0 overlap on every meshforge row (Smart UV: 0.02% on the body). What changed: packing 784 charts with the skyline raster was about 80% of the body's time, so from 128 charts on, project mode packs the charts' bounding rectangles with a continuous skyline (`uv/boxpack.rs`; about 0.3 ms on the body, pack efficiency 36.3% to 32.4%, still above Smart UV's 24.4%). The rest of the pipeline lost allocations and passes: per-thread scratch instead of a mesh-sized buffer per rayon task, packer charts borrow their triangles, normalisation and flip checks in parallel, no buckets for small boundaries, one gather of triangle normals per chart direction. Chart count is unchanged: merging small charts (larger merge cones and size limits, a majority-vote smoothing of the face directions) took the body to 720 charts at best but lowered pack efficiency and did not save time, so it was left out. The other inputs have under 128 charts and keep the raster packer, with identical layouts.



## Bake cases

Input generator **terrain** `(n, size, amp, detail)`: the `grid` generator (n x n quads of side `size`, centred at the origin, same vertex order), with `z = amp * (sin(3x + 0.5) cos(2.5y) + 0.5 sin(7x) sin(6y + 1) + 0.25 cos(11x - 9y)) + detail * (sin(40x) sin(37y) + 0.5 sin(90x + 60y))` computed in f64. UVs are planar and identical on both sides: meshforge's `uv0` is `((x + s/2)/s, (s/2 - y)/s)` (glTF convention, v down), Blender's `UVMap` is `((x + s/2)/s, (y + s/2)/s)` (v up); both images are compared top row first. Smooth shading on both sides.

| case | input | op | Blender API timed |
|---|---|---|---|
| `bake_ao_terrain_1k` | terrain n=256 (65,536 quads), size 2, amp 0.3 | AO bake, 1024², 64 samples, distance 0.5, margin 16 (extend), seed 0 | `bpy.ops.object.bake(type='AO', target='IMAGE_TEXTURES', margin_type='EXTEND')` |
| `bake_ao_terrain_2k` | terrain n=512 (262,144 quads) | the same at 2048² (judged against `bake_ao_terrain_2k_ref`, 1024 samples) | the same |
| `bake_normal_terrain_1k` | low: terrain n=64 (4,096 quads); high (`op_params.high`, built untimed): terrain n=1024 with `detail` 0.02 (1M quads) | tangent-space normal map high to low, 1024², cage extrusion 0.05, max distance 0.1, 1 sample, margin 16 | `bpy.ops.object.bake(type='NORMAL', use_selected_to_active=True, cage_extrusion, max_ray_distance, normal_space='TANGENT', +X +Y +Z)` |
| `bake_normal_terrain_1k_object` | the same | the same in object space | the same with `normal_space='OBJECT'` |
| `bake_curvature_torus_1k` | torus_grid n=512, m=128, R=1, r=0.3 (65,536 quads) | mean curvature per vertex, signed, scale 0.25, 1024² | EMIT bake of the Geometry node's Pointiness (1 Cycles sample) |
| `bake_lightmap_room_1k` | room n=16 (1,360 quads: 4 x 4 x 3 shell open at -y, 1 m box) | lightmap, sun (0.2, 0.7, -0.6) strength 3 + point (-0.5, 0.3, 2.5) 300 W, albedo 0.8, 3 bounces, 64 paths, 1024² | `bpy.ops.object.bake(type='DIFFUSE', pass_filter={'DIRECT','INDIRECT'})`, Diffuse BSDF, black world, diffuse = max bounces 3, no sample clamping |
| `bake_thickness_torus_1k` | the same | thickness, 16 rays, distance 0.6, 1024² | EMIT bake of an Ambient Occlusion node (Inside, Only Local, 16 samples, distance 0.6; 1 Cycles sample) |

Blender setup (untimed): Cycles, CPU device, `samples` = the case's samples, adaptive sampling and denoising off, `seed` fixed, render threads = `-t`, `world.light_settings.distance` = the AO distance, a float Non-Color image (the active Image Texture node of the object's material) as target. The timed call is the bake operator alone (image pixels stay in memory; no file save on either side). The first call of each case (Cycles kernel load and scene sync) is reported as `extra.cold_ms`; the board times the warm calls. meshforge: `meshforge::bake::bake_ao` on `BakeSurface::from_mesh(uv0, smooth normals)`, timed from the surface build through BVH build, raster, rays and margin.

Quality (`bench-quality`): PSNR and SSIM (11 x 11 Gaussian window) inside our UV coverage mask shrunk by one texel (margin texels and UV borders excluded), of each side against **Blender's converged bake** (`bake_ao_terrain_1k_ref`: 4096 samples, seed 1; for `bake_ao_terrain_2k`, `bake_ao_terrain_2k_ref`: 1024 samples, seed 1; both in `cases-bake.json` as `"status": "reference"` cases, run only when named, so a cases-bake sweep fetches them instead of rebuilding; at 16x the row's samples its own noise adds the same small error to both sides' MSE, so it narrows the gap between them but cannot reorder it). Boards do not rebuild them: both references (both sides) are stored once as assets of the GitHub prerelease `bench-refs-ao-1` (Blender 5.0.1, built on a default 4 vCPU boat VM; 1k: 4096 samples, 2k: 1024 samples, seed 1), their sums are in `refs/SHA256SUMS`, and `run_farm.sh` / `run_mac.sh` fetch the ones the selected rows need with `refs/fetch.sh` (sha256-checked, into `$MESHFORGE_BENCH_REFS`) before `bench-quality`. PSNR against a stored image does not depend on the board's CPU. Rebuild them (`KEEP_MESHES=1 MESHFORGE_BENCH_MEM=0 BENCH_CASES=bench-blender/cases-bake.json bench-blender/run_farm.sh --case bake_ao_terrain_1k_ref --case bake_ao_terrain_2k_ref`, about 37 min on a default VM) only when the case input, the Blender version or the sample count changes, and publish them under a new tag: [refs/README.md](refs/README.md). A reference built in the same job (in the run's `meshes/<side>/`) is read first. Without either the rows stay "unjudged (no reference)", and ours against Blender at the same sample count. A row is "within tolerance" when our PSNR against that reference is no lower than Blender's (`tol_psnr_db`, 0 dB). The two samplers differ (texel-centre rays with a per-texel scrambled Sobol sequence here; Cycles' own sampler there), so equal sample counts are not equal work: `cases-bake.json` runs both sides at 4 to 256 samples, and **time at matched quality** is the time of the cheapest sample count of each side that reaches a given PSNR against Blender's reference. The reference of our own sampler (`meshforge.f32` of the same case) is reported next to it ("refs agree") as the bias floor: the PSNR a perfect estimator of our definition would reach against Cycles' definition. Run the sweep with `BENCH_CASES=bench-blender/cases-bake.json KEEP_MESHES=1 bench-blender/run_farm.sh ...`.

Normal bakes: both sides bake the low terrain (smooth shading, planar UVs as above) from the high terrain, casting from the cage (the low surface pushed out by `extrusion` along its normal) inward. meshforge times the low surface build, its MikkTSpace tangents, the BVH over the high mesh (2M triangles) and the bake; Blender times the bake operator (it builds its own BVH and tangents inside it). Quality: the angle between the two decoded normal maps inside our UV coverage (shrunk by one texel), mean and p95, "within tolerance" at mean <= 1° and p95 <= 3° (`tol_mean_deg`, `tol_p95_deg`); the object-space row also measures both against the analytic normal of the continuous high terrain under each texel and passes when ours is no farther from it than Blender's. Small differences are expected where the two triangulate the low quads along different diagonals (the interpolated normal, and so the ray, differs inside a quad).

Input generator **torus_grid** `(n, m, major_radius, minor_radius)`: an (n+1) x (m+1) vertex grid wrapped onto a torus around z with the seams left open (duplicate vertices), vertex `j(n+1) + i` at `u = 2πi/n` around z and `v = 2πj/m` around the tube (`v = 0` on the outer equator), quads `[v, v+1, v+1+w, v+w]`. UVs are the grid indices: meshforge `(i/n, 1 − j/m)`, Blender `(i/n, j/m)`.

Curvature and thickness: Blender has neither bake type. Its closest are Pointiness (a per-vertex curvature approximation, not linear in curvature) and the AO node with Inside (the fraction of inward rays blocked within the distance, where our thickness is the mean capped distance), each baked as EMIT. So the curvature row is judged by the Pearson correlation of each side's map with the torus's analytic mean curvature `H = (R + 2r cos v) / (2r (R + r cos v))` ("within tolerance" when ours correlates at least as well), and the thickness row reports the correlation of the two maps without a verdict. Because Blender has no thickness bake, `bake_thickness_torus_1k` is marked `"board": "no_blender_equivalent"`: the board prints its timing in brackets as "no Blender equivalent" and leaves it out of the geometric-mean speed-up and the 2x tally (it is reported separately, like the repeated-edits rows).

Input generator **room** `(n, pad)`: ten rectangles (floor, ceiling, three walls of a 4 x 4 x 3 room open on its -y side, each n x n quads; five faces of a 1 m box, n/4 x n/4), each with its own vertices (`j(na+1) + i` along edge a then b, quads `[v, v+1, v+1+w, v+w]`, normal a x b). Lightmap UVs are identical on both sides: quad k gets tile (k mod G, k div G) of a G x G grid (G = ceil(sqrt(quads))), inset by `pad` of a tile (meshforge `uv1` v-down, Blender v-up), so the bake rows compare the bakes alone (`uv_lightmap_pack` is parity-uv's row).

Lightmaps: both sides store irradiance / π without albedo (Blender's Diffuse bake with Color off). Lights in Blender units: sun angle 0, point radius 0 (meshforge: intensity = power / 4π, as Cycles). Blender's sample clamping is off (`sample_clamp_direct = sample_clamp_indirect = 0`; Cycles clamps indirect samples at 10 by default, a biased firefly filter that meshforge does not apply). meshforge's bounces = Cycles' diffuse and max bounces. Quality: channel 0 PSNR/SSIM against Blender's 16384-path bake (`bake_lightmap_room_1k_ref16k` in `cases-bake.json`), "within tolerance" when ours is no further from it than Blender's own bake at the row's sample count.

Denoised rows (`bake_ao_terrain_1k_denoised`, `bake_lightmap_room_1k_denoised`): ours runs with `meshforge_params` (fewer samples plus `denoise` 3) against Blender's default bake. They are bracketed and left out of the geometric mean; the board prints the denoise's mean bias beside each (ours' mean over Blender's inside the mask: within 0.1% for AO at 4-32 samples (was +1.0% / +0.3% / +0.1% / +0.1%) and for the lightmap at 4 / 8 / 16 / 32 samples (was -4.3% / -2.3% / -1.1% / -0.5%), since the denoise's energy correction; that correction is local and capped at 2x, so sparse bright fireflies on near-black still lose most of their energy). A denoised row claims "matched PSNR" only when its verdict is "within tolerance" or "match" and the run compared both converged references and found them within 30 dB; otherwise it says "no claim".

Lightmap references: our 4096-path lightmap agrees with a second seed of itself 29.7 dB (PSNR, peak 1), Blender's with itself 27.9 dB, and ours with Blender's 28.5 dB, with equal means (3.1301 vs 3.1295). Before the sampler fix (each bounce now samples its own Sobol dimension pair) ours agreed with itself only 10.6 dB and with Blender 13.6 dB, and both lightmap rows were "no claim". At 16384 paths per side (`bake_lightmap_room_1k_ref16k` and `_s2`, boat xlarge, 16 threads) ours agrees with Blender's 33.98 dB (seed 2: 33.96 dB; ours seed 1 vs Blender seed 2: 33.96 dB), ours with itself 35.68 dB, Blender's with itself 33.98 dB, means 3.13007 vs 3.13023; the rows are judged against these (the 30 dB rule, PSNR at peak 1, is unchanged). Against them both lightmap rows are within tolerance: raw (64 paths) 13.51 vs 11.94 dB, denoised (16 paths + denoise 3) 23.54 vs 11.94 dB (ours / Blender's 64-path bake; was 21.71 before the denoise's energy correction), so the denoised row claims matched PSNR with a mean bias within 0.1% (was -1.1%). Sweep against the same references (ours / Blender, dB; 0aead47, boat xlarge): raw 8, 16, 32, 64 paths 2.87/1.60, 6.18/5.07, 9.76/8.49, 13.51/11.94; denoised 4, 8, 16, 32 paths 18.36/-1.76, 21.10/1.60, 23.54/5.07, 25.81/8.49 (Blender at the same sample count, no denoise; ours was 14.96, 18.65, 21.71, 23.91 before the correction), with the mean within 0.1% of Blender's at every count. Reference cases have `"status": "reference"`: they run only when named with `--case` (about 1.5 h per 16384-path case on both sides at 16 threads), never in a full sweep; `bench-quality` reads a reference from the run's `meshes/<side>/` or, if absent, from `$MESHFORGE_BENCH_REFS/<side>/<case>.f32`; when neither has it the row is unjudged and the notes name the missing file (no fallback to the 4096-path references). The 16384-path files are not in the repo: their SHA-256 sums and the rebuild command are in [refs/README.md](refs/README.md). AO, thickness and normal bakes integrate 2D domains and were not affected.

Scene lightmap rows (`bench-blender/cases-scene.json`, run with `BENCH_CASES=bench-blender/cases-scene.json`; every case is `"board": "no_claim"`, so these rows never reach the geometric mean or the 2x tally). Input generator **scene** `(name)`: Blender's Classroom demo scene (Christophe Seux, CC0; listed on https://www.blender.org/download/demo-files/, zip https://download.blender.org/demo/test/classroom.zip; sha256s, licence note and export settings in `bench-blender/scenes.json`). It is never committed: `bench_lib.sh` runs `fetch_scene.py` when a selected case uses a scene, which downloads and checks the zip and has headless Blender (`scene_export.py`, untimed) write one OBJ: every render-visible mesh instance of `_mainScene` in world space (602,800 triangles), glass polygons dropped (the bakes are opaque, so lamp covers would block every light), and one lightmap UV layer (Smart UV Project, then Pack Islands: 39 % of the square). Both sides read that OBJ and check its pinned sha256, and bake it as one grey object (albedo 0.8, face normals on both sides). Faces match exactly; ours has 404 more vertices and 374 more edges (317,781 / 622,759 vs 317,377 / 622,385) because meshforge's mesh builder splits the joined scene's non-manifold vertices, so these rows allow 0.2 % on vertex and edge counts (`count_tolerance`). Lights: the scene's sun direction (strength 3), its corridor point light (60 W) and the positions of its six ceiling lamps (100 W each); the scene's area lights and emissive lamp materials are left out, the strengths are ours, and the lamps stay where the scene puts them (inside their housings).

Scene lightmap quality metric: channel 0 on interior texels (the `bench-quality` mask: the texel centre and its 4 neighbours inside a UV triangle), PSNR and SSIM with peak 1 on min(irradiance / π, 1) (`quality.clamp` = 1). Without the clamp, the few texels next to a point light inside its lamp housing (values 300-650) decide the score (PSNR at peak 1 is negative). Beside it, unclamped and on the same texels, `metrics.full_range` gives the relative error of the mean per channel and the share of texels where one side is 0 and the other is not, so neither the hot spots nor a dark-area bias can hide. Diagnostics (`bake_lightmap_classroom_diag_*`, 512², boat xlarge, at 2f8e876): on interior texels ours over Blender's mean is 0.9985 for the sun alone (direct, 43 dB), 0.9995 for the seven point lights alone (direct), 1.0014 with 1 bounce and 1.0028 with 3 bounces (64 paths), so lights, strengths, falloff and bounces agree. The classroom rows are judged against 16384-path references (`bake_lightmap_classroom_1k_ref16k`, seeds 1 and 2 on both sides; sums in `refs/SHA256SUMS`): ours and Blender's agree 31.35 dB under this metric (cross-seed 31.34 / 31.35 dB; ours with itself 35.30 dB, Blender's 30.15 dB), means within 0.08 %. The 4096-path pair agreed only 25.8 dB (Blender's with itself 24.2 dB): at equal paths Blender's bake is noisier here.

Known rule difference, not changed: at UV chart borders ours bakes a texel that a triangle covers only partly (its samples fall in the covered part), while Blender bakes texel centres only and fills such texels from the margin. On the classroom's fragmented atlas these border texels (30 % of the baked ones) read 10-15 % brighter on our side; the interior-texel mask leaves them out of PSNR and SSIM, and `metrics.full_range.border_mean_error` (channel 0, unclamped, on baked texels outside the interior mask) reports their mean error so the excess stays visible.

Light sampling at bounce vertices (9a6b74b; bakes with 3 or more lights): each bounce vertex traces one shadow ray, to one light picked with probability proportional to its unshadowed irradiance there and divided by that probability (unbiased; the bake point still traces every light). Matched-quality sweep, one boat xlarge VM, 4 threads, single-VM numbers (not a board claim), median of 3 runs, PSNR against Blender's 16384-path reference (classroom: the clamped metric above; room: the room rows' metric). Before = every light at every vertex (1eb7fa5), same VM, same run:

| case | paths | ours before ms / PSNR | ours now ms / PSNR | Blender ms / PSNR |
|---|---|---|---|---|
| classroom 1k | 4 | 3115 / 15.33 | 1640 / 14.91 | 1732 / 14.73 |
| classroom 1k | 8 | 5735 / 16.32 | 2871 / 16.01 | 3356 / 14.75 |
| classroom 1k | 16 | 10972 / 17.49 | 5424 / 17.26 | 5736 / 15.48 |
| classroom 1k | 32 | 21211 / 18.47 | 11090 / 18.32 | 10432 / 16.77 |
| classroom 1k | 64 | 45847 / 18.81 | 20945 / 18.72 | 21301 / 18.06 |
| classroom 1k | 128 | 86694 / 18.92 | 37918 / 18.88 | 41968 / 18.85 |
| room 1k | 32 | 7403 / 9.76 | 7399 / 9.55 | 15873 / 8.49 |
| room 1k | 128 | 27042 / 16.84 | 27960 / 16.57 | 63676 / 15.29 |
| room 1k | 256 | 56645 / 20.11 | 57447 / 19.83 | 127052 / 18.53 |

On the classroom (8 lights) a path costs about half as much and loses 0.04-0.4 dB at equal paths. On the room (2 lights) the time did not change and PSNR dropped 0.2-0.3 dB at equal paths (the "now" room rows above), so bakes with at most `ALL_LIGHTS_AT_BOUNCES_MAX` = 2 lights keep every light at bounce vertices and match the "before" rows bit for bit. Both sides flatten near 19 dB on the classroom. That floor is not a handful of fireflies: at 128 paths the worst 0.1 % of interior texels carry 6.4 % of the clamped squared error on both sides (leaving them out would raise PSNR by 0.3 dB), and the worst 1 % carry 46 % (ours) / 42 % (Blender). Those texels read about 1.3-1.6 where the reference reads about 0.1, on both sides. A likely cause, not yet shown: bounce vertices that land next to a point light inside its lamp housing, where the 1 / r² falloff has no bound. Nothing is clamped.

Which rows count: `compare.py` puts a row in the geometric mean and the 2x tally only when its quality verdict is "match" or "within tolerance" (and the output counts match and no board kind brackets it). "differs" / "worse than Blender" rows are bracketed as "quality differs"; unjudged and reported verdicts as "not judged: <verdict>"; an unknown board kind as such. The memory geometric mean uses the same rule: only rows whose speed counts. Tests: `python3 -m unittest discover -s bench-blender -p 'test_*.py'`.

## Cloth on moving colliders (`cloth-moving`)

`cloth-moving scenes <dir>` writes two Z-up scenes; `cloth-moving run <dir>`
runs ours and `blender -b --python bench-blender/cloth_moving.py -- <dir>
blender_cqN N` runs Blender 5.0.1's cloth with the collider as a keyframed
object with a Collision modifier and, when the cloth is pinned to it, the
cloth parented to it. `cloth-moving measure <dir>` reads each side's
frames and writes the table.

Each side's settings:

- Blender: default cloth material, quality 5 (5 steps a frame), the
  scene's vertex mass, collision quality N (2 or 5), cloth collision
  distance 5 mm (the scene's thickness), the Collision modifier's
  `thickness_outer` 0.001, self-collision off.
- Ours: the calibrated Blender-default material, 32 substeps a frame (8
  stretch iterations each), thickness 5 mm, self-collision off (our
  default).

Scenes:

- `ball_curtain`: a 0.8 m curtain (30 x 30 quads) pinned at its top
  edge; a ball of radius 10 cm waits 12 frames, then moves into it at
  4 m/s (17 cm a frame) until its centre is 5 cm past the curtain's
  plane.
- `skirt_turn`: a tube skirt pinned at its waistband to a cylinder that
  turns 180°/s and moves 0.6 m/s, 54 frames.

Columns: vertices inside the collider at a frame end (most over the run)
and the deepest of them; vertices behind the ball, in its shadow and more
than two thicknesses off its surface (cloth it passed through);
self-crossings (edges through triangles, most / last frame); pin drift
(pinned vertices off their bound surface point); time for the whole run.
Path crossings (vertex paths that cross the surface within a frame) is a
diagnostic only: cloth sliding round the ball also counts.

Boat default VM bx_ajycmf6a (4 vCPU AMD EPYC), sha a1dfaec8 (on main
1e1292be), 4 threads both sides, 2 rounds in alternating order; every
row identical in both rounds except time (round 1 / round 2). The
1-minute load read 0.96-0.97 before every run and 1.18 at the end (this
VM's load average barely moved during the run). This VM ran both sides
about 1.7x slower than an earlier one; compare within the table. Later
commits on the branch leave both scenes' output bit-identical (checked
with `cmp` on our frames, run on luzz at 61e80b5c (416d8dd6 before the rebase) and re-checked at 765bce82; the deepest-inside column is `cloth-moving measure` re-run on the boat run's frames), so these rows stand.

| scene | side | most inside | deepest inside (mm) | behind (most / last) | self-x (most / last) | pin drift | time (ms) |
|---|---|---|---|---|---|---|---|
| ball_curtain | Blender, collision quality 2 | 10 | 46.3 | 0 / 0 | 3 / 0 | 0 | 399 / 414 |
| ball_curtain | Blender, collision quality 5 | 9 | 46.3 | 0 / 0 | 0 / 0 | 0 | 449 / 435 |
| ball_curtain | ours | 0 | 0 | 0 / 0 | 44 / 1 | 0 | 416 / 445 |
| skirt_turn | Blender, collision quality 2 | 0 | 0 | - | 0 / 0 | 0 | 634 / 576 |
| skirt_turn | Blender, collision quality 5 | 0 | 0 | - | 0 / 0 | 0 | 647 / 626 |
| skirt_turn | ours | 0 | 0 | - | 0 / 0 | 0 | 389 / 431 |

Reading: on the fast ball ours keeps every vertex out of the collider;
Blender leaves 9-10 inside, up to 46 mm deep. Ours is SLOWER there:
1.04-1.08x Blender's time at collision quality 2, and 0.93-1.02x at
quality 5 (one round faster, one slower). Ours shows up to 44
self-crossings while the ball pushes the curtain into folds (1 at the
end) with self-collision off. On the skirt both are clean and ours is
faster: 1.3-1.7x. Profile of the ball scene (perf, 1 thread, luzz): 85 %
of our time is the stretch sweep (serial Gauss-Seidel over 3,630
constraints, 32 substeps x 8 iterations a frame), about 3 % bending,
1.8 % contact, 1 % contact-plane queries; posing, refits and normals do
not show. Refit of the collider tree (65,024-triangle sphere, same VM):
refit plus normals 4.94 ms against a rebuild of 44.75 ms (9.1x) on 4
threads, 5.75 against 47.77 ms on 1.

Since cloth-sweep-blocks (next section) the ball and the skirt run on the
small-cloth sweep: ours takes 0.60-0.64x Blender's time on the ball and
0.62-0.66x on the skirt (rows there).

## Stretch blocks: small cloths sweep short blocks, interleaved

The stretch sweep (85 % of the ball scene's time) is Gauss-Seidel over
blocks of consecutive constraints, coloured so the blocks of one colour
share no vertex; blocks of a colour run in parallel. With blocks of 2048
constraints a small cloth has one to three blocks per colour, so the sweep
is a few long serial chains. Below 12,288 stretch constraints (about a
55 x 55 grid) a cloth now uses blocks of 256 and sweeps the blocks of a
colour round-robin on one thread, one constraint of each in turn: each
block's own order is kept, so the result equals sweeping them one by one
(the same partition swept either way gives the same bits), and the
independent chains overlap in the CPU. Larger cloths are unchanged, bit
for bit. The smaller blocks change the order of the Gauss-Seidel sweep,
so small cloths' output changes (re-pinned `cloth/drape`, `cloth/self`,
`cloth/moving`; `cloth/fan` is unchanged: all its constraints meet at the
apex, so every block is its own colour and the order is the same).

Where the line sits (exploration on one default boat VM, 4 threads,
hang-like grids, 2 corner pins, 120 frames, median of 3, two rounds in
opposite orders; logs `bench-runs/cloth-sweep-blocks/explore2.log` in the
workspace): blocks of 256 interleaved against 2048 in parallel.

| grid | stretch constraints | 2048, parallel (ms) | 256, interleaved (ms) |
|---|---|---|---|
| 30 x 30 | 3,660 | 1,635 / 1,848 | 1,325 / 1,385 |
| 40 x 40 | 6,480 | 2,814 / 3,324 | 2,272 / 2,435 |
| 50 x 50 | 10,100 | 4,272 / 5,294 | 3,757 / 3,694 |
| 60 x 60 | 14,520 | 5,775 / 6,460 | 5,557 / 5,573 |
| 70 x 70 | 19,740 | 7,233 / 8,236 | 7,918 / 8,112 |
| 85 x 85 | 29,070 | 8,387 / 9,726 | 12,896 / 13,027 |

Blocks of 512 were no better than 256 (`explore.log`, `explore2.log`), and
interleaving blocks of 2048 on the board rows changed nothing measurable,
so large cloths keep their parallel path.

The proof: one default boat VM (4 vCPU AMD EPYC), main 78424c85 (before)
against 258a888b (after), both built on the VM, 4 threads. The 1-minute
load was at or below 1 before every run and is logged at each run's end
(`bench-runs/cloth-sweep-blocks/proof.log`). The cloth-moving scenes ran
2 rounds in opposite orders, with Blender 5.0.1 at collision quality 2
and 5 each round. The board rows ran ours before and after (the cases'
warmup 1 and 3 repeats, median; memory pass off) and Blender once, as the
board does, then `bench-quality` judged both of ours against that one
Blender run.

| scene | before (ms) | after (ms) | Blender cq2 / cq5 (ms) | after vs Blender | quality before → after |
|---|---|---|---|---|---|
| ball_curtain | 350 / 359 | 176 / 177 | 277, 291 / 290, 285 | 0.60-0.64x Blender's time | inside 0 → 0, behind 0 → 0, pin drift 0 → 0, self-x (most / last) 44 / 1 → 49 / 0 (Blender 3 / 0 and 0 / 0) |
| skirt_turn | 311 / 314 | 246 / 249 | 399, 379 / 395, 390 | 0.62-0.66x | all 0 → all 0 |

Board rows: our output is bit-identical before and after on all four
(`cmp` of the result meshes), so every verdict and metric is unchanged:
hang, Cusick, table cloth and sphere drape stay "worse" for the reasons
in "Rows at c99de59". Times, before / after (in-run order), and the
ratio to Blender's single run on the same VM:

| row | before (ms) | after (ms) | order | Blender (ms) | before / after vs Blender |
|---|---|---|---|---|---|
| cloth_hang_2pin_10k | 13,113 | 14,366 | before first | 47,822 | 3.65x / 3.33x |
| cloth_cusick_10k | 13,848 | 13,513 | after first | 58,673 | 4.24x / 4.34x |
| cloth_tablecloth_20k | 9,369 | 9,921 | before first | 39,999 | 4.27x / 4.03x |
| cloth_drape_sphere_40k | 113,416 | 114,050 | after first | 745,395 | 6.57x / 6.54x |

The rows take the same code path before and after (above the line). The
hang and the table cloth read slower after, but after ran second there;
on Cusick, where before ran second, before read slower. A second VM ran
both rows in ABBA order, twice (before/after alternating, 4 runs each;
`order.log`): medians of the runs' medians, hang 11,546 before against
11,218 after, table cloth 18,506 against 14,553; that VM was noisy (the
table cloth's repeats spread from 8.3 to 30.8 s), so the order check shows
no slowdown and no gain. Ball self-crossings: with self-collision off on
both sides, the most crossings at a frame end go from 44 to 49 and the
last frame's from 1 to 0 (the ball pushes the curtain into folds; Blender
cq2 3 / 0).

**Presets and a small sheet, before and after.** The calibration test
`presets_match_blender` still passes after the change (farm 82a8bfc8 on
luzz at fed8ab96, main 78424c85 run beside it with the same test file).
The tensile strips (4 x 30 cm, 1 cm edges) give the same strain before
and after for every preset (cotton 0.2592 %, silk 0.3272 %, denim 0.2676 %,
leather 0.2262 %, rubber 2.1052 %, wool 0.2626 %; Blender 0.2145 /
0.3216 / 0.2681 / 0.0537 / 2.1190 / 0.2359 %), and so do the cantilevers
and the fall damping. The in-plane shear drops move a little: cotton
0.4294 to 0.4312 mm (Blender 0.4270), silk 0.6352 to 0.6354 (0.6406),
denim 0.5226 to 0.5263 (0.5338), wool 0.4662 to 0.4675 (0.4697), rubber
4.3299 to 4.3293 (4.2926), leather 0.1424 to 0.1488 (0.1067; held to at
most 0.15 mm, now 0.8 % under it). A 1 m sheet of 30 x 30 quads pinned at
two corners (`small_sheet_sag_debug`) sags 1.845 % before and 1.829 %
after.

**Scattered vertex order.** Where the vertex order is scattered, every
256-block overlaps every earlier one, so each gets a colour of its own and
the sweep is serial: it gains nothing, and paid per-colour bookkeeping
for about 40 colours instead of 5. Cloth-moving's skirt with its vertex
indices shuffled (seeded; faces and pins remapped), and a 64 x 40 skirt
(10,240 stretch constraints, just under the line), ordered and shuffled,
3 rounds in alternating order, one default boat VM each, `run` times (ms).
"Before" is the 2048-block code (78424c85), not current main; c61a46b4
is the 256-blocks without the fallback (the code first merged as
cloth-sweep-blocks, plus the shared update):

| skirt | 2048-block code (78424c85) | 256-blocks, no fallback (c61a46b4) | 78424c85 (second VM) | 256-blocks with the fallback (fed8ab96) |
|---|---|---|---|---|
| 32 x 16 ordered | 324 / 326 / 321 | 291 / 274 / 232 | 516 / 507 / 519 | 444 / 418 / 415 |
| 32 x 16 shuffled | 314 / 336 / 295 | 371 / 311 / 314 | 499 / 499 / 535 | 522 / 521 / 501 |
| 64 x 40 ordered | 1827 / 1622 / 1594 | 1079 / 1056 / 1045 | 2678 / 2738 / 2681 | 2064 / 1962 / 2038 |
| 64 x 40 shuffled | 1483 / 1504 / 1598 | 1580 / 1591 / 1653 | 2576 / 2559 / 2540 | 2535 / 2537 / 2542 |

(The second VM ran everything about 1.6x slower; compare within a VM.)
The shuffled 64 x 40 skirt was 6 % slower on the 256-blocks without the
fallback. A cloth whose 256-blocks all need a colour of their own now
sweeps the 2048-blocks: those all overlap too, so the order, and the
bits, are the same (the shuffled skirts' results equal those of the
2048-block code (78424c85), md5 of the frames), and the shuffled 64 x 40
skirt is level with the 2048-block code (median 2,537 ms against 2,559).
The shuffled 32 x 16 skirt runs the 2048-block code's path; its medians, 499 before
and 521 after, cross between rounds (535 against 501 in the third), so
that gap is in the run-to-run spread. A colour with one block is swept
directly. A partly scattered order (some colours with two or more
blocks) keeps the 256-blocks and was not measured. Logs:
`bench-runs/sweep-shuffle/` in the workspace.

## Stiff cloth: hats and caps

Can the cloth solver hold a modelled shape (a hat brim, a structured cap
crown)? Two scenes, both built in code (no assets):

- **Felt hat** (`meshforge-bench cloth-hat`): crown + flat brim, 128
  segments, 5.3k vertices, ~5 mm edges; density 0.5, stretch 20000, shear
  5000; dropped 3 cm onto a head form (sphere, r 0.10 m). Droop = the brim
  edge's drop below the brim plane, in the hat's own frame
  (`cloth_hat_measure.py`), read at frame 72 (3 s). Not every row has come
  to rest by then (only ours at 256 substeps rested, at frame 22), but
  every row's RMS vertex speed at frame 72 is at most 0.1 m/s.
- **Cap** (`examples/cloth_cap.rs`): six-panel crown (bend 1e-7, shear 90,
  cotton-like) sewn to a rigid bill: the band's front ±65° is pinned and
  bound to the bill (`bind_pins`), the bill is also a moving collider; head
  turn ±40° and a nod. `--structured` gives the front two panels
  `bend_scale` 300 and `stretch_scale` 50 (`ClothOptions`, or
  `cloth_simulate.regions`).

Blender 5.0.1 runs the same scenes as a black box (`cloth_hat.py`,
`cloth_cap.py`; vertex mass = our density / 0.5, the presets' conversion).

### Brim droop (mm / degrees, mean over the brim, at frame 72)

From a separate run of the same code (droop and speed per row recorded in
the workspace's bench-runs/cloth-hat-e5122d1/droop.jsonl, not in this
repo); our native results are deterministic, so they do not depend on the
machine or thread count.

| ours, bend (N·m) | 32 substeps | 64 | 128 | 256 |
|---|---|---|---|---|
| 1e-2 | 46.1 / 47.6 | 26.3 / 24.4 | 9.5 / 8.4 | 3.1 / 2.7 |
| 1e-3 | 46.2 / 47.8 | 26.6 / 24.7 | 9.9 / 8.8 | 5.0 / 4.4 |
| 1e-4 | 49.0 / 51.4 | 30.5 / 28.8 | 17.0 / 15.2 | 12.1 / 10.7 |
| 1e-5 | 57.5 / 65.5 | 55.5 / 61.1 | 42.8 / 42.5 | 39.7 / 38.9 |
| 4.73e-6 (leather) | 60.3 / 71.8 | 59.0 / 67.9 | 52.2 / 54.6 | 46.2 / 46.7 |

At 32 substeps the band stretches ~11 % and slides over the head whatever
the bend (a 2 mm drop does the same): stiff shapes need 128 to 256
substeps. Felt: bend 1e-3, 256 substeps.

| Blender bending / quality / tension = shear | droop mm / deg |
|---|---|
| 0.5 to 1000 / 5 to 20 / 80 or 1000 | 51 to 59 / 56 to 76 |
| 10000 / 5 / 80 | 46.9 / 48.1 |
| 10000 / 5 / 5000 | 18.9 / 17.0 |
| 10000 / 20 / 5000 | 17.1 / 15.4 |
| 100000 / 5 / 20000 | 3.2 / 2.8 |

### Time and memory (boat.dev default, sandbox bx_e3auj28f, 4 vCPU AMD EPYC, rustc 1.97.1, node 24.22.1, commit e5122d15; `cloth_hat_timing.sh`)

Each run waited for the 1-minute load to fall to 1 (abort above): all 32
runs started at load1 0.85 to 1.00; after a run 0.88 to 2.03 (its own
threads); 1.12 at the end.

Felt hat, 72 frames, 4 threads, both on that sandbox:

| run | time | droop mm | peak RSS |
|---|---|---|---|
| ours, 32 substeps | 4.98 s | 46 (creeps) | 14.9 MB |
| ours, 128 | 32.0 s | 9.9 | 14.8 MB |
| ours, 256 | 53.2 s | 5.0 | 14.7 MB |
| Blender 10000 / q5 / 5000 | 16.2 s | 18.9 | 356 MB (342 before the cloth) |
| Blender 100000 / q5 / 20000 | 12.6 s | 3.2 | 354 MB (332 before) |

The two closest pairs:

- ours at 256 substeps, 5.0 mm in 53.2 s, against Blender 100000 / q5 /
  20000, 3.2 mm in 12.6 s: Blender is 4.2x faster and droops less;
- ours at 128 substeps, 9.9 mm in 32.0 s, against Blender 10000 / q5 /
  5000, 18.9 mm in 16.2 s: Blender is 2.0x faster, ours droops less.

Process peak RSS is ~24x smaller for ours (Blender starts at ~340 MB; its
cloth adds 14 to 22 MB).

Cap (structured), ms per frame, mean over 72 frames:

| vertices | substeps | 1 thread | 4 threads | wasm32-wasip1, node, 1 thread |
|---|---|---|---|---|
| 2,161 | 32 | 46.5 | 44.8 | 53.4 |
| 2,161 | 64 | 81.5 | 65.7 | 92.8 |
| 2,161 | 128 | 144.8 | 122.1 | 173.8 |
| 5,146 | 32 | 130.7 | 82.1 | 130.0 |
| 5,146 | 64 | 211.9 | 171.4 | 236.4 |
| 5,146 | 128 | 482.7 | 522.8 | 455.1 |
| 10,591 | 32 | 303.1 | 286.6 | 292.4 |
| 10,591 | 64 | 633.1 | 335.2 | 463.9 |
| 10,591 | 128 | 742.9 | 437.2 | 807.5 |

Some cells are noisy: at 5k / 128 substeps, 4 threads were slower than 1;
at 10k on 1 thread, 128 substeps took only 1.17x the time of 64.
None fits 60 fps (16.7 ms) or 30 fps (33.3 ms); 32 substeps also
under-converges (max strain 24 % at 2k vs 2 % at 128). Peak RSS 6.7 / 9.1 /
13.7 MB; wasm linear memory 4.3 / 6.8 / 11.6 MB.

Known issues: a thin collider within contact reach of free cloth (the bill
at the band) throws nearby vertices near its edges by 1 to 2 cm, so the
cap's collision bill starts 12 mm out from the band; `penetrations` counts
vertices "inside" a thin closed collider that are not.
(Re-checked at 88ee643, see "Shape matching" below: neither reproduces in
the current scene.)

### Shape matching: stiff shapes at 8 substeps (`shape_stiffness`)

**Why more substeps were needed.** Past about bend 1e-4 the per-substep
bending constraint is already rigid (at 32 substeps, bend 1e-3 gives
α / h² ≈ 1e8 against w |∇θ|² ≈ 1e10), so the droop is set by how few
Gauss-Seidel passes reach across the shell, not by the bend value (bend
1e-2 and 1e-3 droop alike in the table above). Before this change bending
ran one pass per substep with no multipliers carried over; a hat with no
pins also has no long-range attachments, and it rests on the head form by
a wedge contact that only the few vertices touching the head can push.

**What helps.** `ClothOptions::shape_stiffness` (1/s², per vertex; command
`shape_stiffness`, `regions[].shape_stiffness`, presets `twill`,
`twill_structured`, `felt`): shape matching (Müller, Heidelberger,
Teschner, Gross 2005) over overlapping clusters (Rivers and James 2007) at
three sizes (`shape_radius`, default 4 mean edges, then 3x and 9x),
coarsest first; each cluster's rotation by Müller, Bender, Chentanez and
Macklin 2016; every vertex gets one XPBD pull toward the mean of its
clusters' goals. Vertices in contact weigh 100x in a cluster's centre (as
in Müller et al. 2014's mass scaling), so a crown rests on the head rather
than sliding. Tried and not kept as the answer: more iterations per
substep (`solver_iterations`), Chebyshev acceleration (Wang 2015,
`chebyshev_rho`) and bend links (flexion springs, Choi and Ko 2002,
`bend_links`): see the rows below.

**Ripple measures** (`meshforge::ops::cloth::shape_metrics`), on the
back panels (the two panels around the back, azimuth beyond 120°):
*ripple mm* is the largest |residual now - residual at rest|, a vertex's
residual being its offset from 8 rounds of umbrella smoothing of the
surface, along its normal, less that offset smoothed the same way (a
smooth sag or a rigid move scores 0); *sign changes* counts curvature sign
changes along lines of vertices (meridians every fourth column and ring
arcs), a change counting only past 2 /m on each side. *Front droop*: the
largest drop of the front panels below their modelled shape, in the
head's frame. *vs 256*: the worst frame's mean distance to the 256-substep
run of the same scene.

Boat.dev default VM (sandbox bx_kab7rkvw, 4 vCPU AMD EPYC, rustc 1.97.1,
node 24.22.1), commit 88ee643a, run.sh in the workspace's
bench-runs/stiff-fast-88ee643. Each timed run waited for the 1-minute load
to fall to 1 (abort above): the 58 runs started at load1 0.88 to 0.97 and
ended at 0.91 to 1.34. Native, one thread (`cloth_cap` without rayon,
release), 2,161 cloth vertices (res 18), 72 frames (36 still, 36 of the
head turn); ms per frame, median (mean). Old soft twill (bend 1e-7, shear
90) unless "shape"; "shape" is preset `twill` (0.25 kg/m², stretch 20000,
shear 150, bend 2e-5) at 8 substeps, `stretch_iterations` 2, shape 3e4
(structured: front panels bend x20, stretch x3, shape 1e5).

| cap | method | ms/frame | max strain | back ripple mm / sign changes | front droop | vs 256 |
|---|---|---|---|---|---|---|
| six, structured | 256 substeps | 296.1 (293.4) | 0.8 % | 4.75 / 199 | 8.4 mm | - |
| | 32 substeps | 44.7 (43.4) | 24 % | 3.99 / 286 | 17.9 mm | 15.6 mm |
| | 8 substeps | 13.3 (16.0) | 152 % | 0.14 / 411 | 22.6 mm | 23.9 mm |
| | 8, 4 iterations | 21.3 (24.6) | 47 % | 0.17 / 507 | 25.3 mm | 31.0 mm |
| | 8, 4 iterations, Chebyshev 0.8 | 20.9 (22.5) | 37 % | 0.19 / 408 | 24.3 mm | 27.4 mm |
| | 8, bend links 1e4 | 14.3 (15.8) | 57 % | 0.20 / 521 | 24.4 mm | 28.1 mm |
| | **shape** | **10.1 (12.6)** | **4.2 %** | **0.25 / 0** | **1.6 mm** | **4.0 mm** |
| | shape, stretch_iterations 4 | 12.3 (14.9) | 4.2 % | 0.25 / 0 | 1.6 mm | 4.0 mm |
| | shape, 2 iterations | 18.6 (21.5) | 3.2 % | 0.13 / 0 | 1.1 mm | 4.1 mm |
| six, soft | 256 substeps | 311.8 (310.5) | 1.2 % | 4.75 / 235 | 21.5 mm | - |
| | 32 substeps | 45.6 (45.4) | 33 % | 3.30 / 355 | 21.6 mm | 18.1 mm |
| | 8 substeps | 12.8 (14.6) | 63 % | 0.17 / 469 | 22.3 mm | 23.8 mm |
| | **shape** | **11.0 (11.8)** | **4.4 %** | **0.25 / 0** | **1.7 mm** | **7.5 mm** |
| five, structured | 256 substeps | 231.5 (231.1) | 0.6 % | 5.02 / 210 | 11.0 mm | - |
| | 32 substeps | 38.2 (38.9) | 21 % | 3.97 / 294 | 18.9 mm | 14.5 mm |
| | 8 substeps | 11.7 (14.1) | 134 % | 0.15 / 456 | 24.5 mm | 23.9 mm |
| | **shape** | **8.4 (10.7)** | **4.3 %** | **0.23 / 2** | **1.5 mm** | **4.4 mm** |

(Ripple mm reads low on the crumpled 8-substep rows: they have collapsed
into folds larger than the smoothing; their sign changes show it.)

- **The 256-substep reference ripples too**: 199 to 235 sign changes in
  its back panels and 4.75 to 5.02 mm ripple. It is converged for the
  soft twill, and soft twill ripples; it is not the shape a cap should
  hold. Shape matching ends about 4 mm (worst frame's mean) from it and
  closer to the modelled shape than it is.
- **Five-panel fold** (one wide front panel folded at its centre, rest
  dihedral 18.4°): its largest change from rest is 0.34° with shape, 1.8°
  at 256 substeps, 10.2° at 32 and 32° at 8.
- **Soft and structured caps look alike with shape matching**: the
  cluster pull holds each cap in its modelled shape, so the soft crown
  does not slouch more than the structured one (front droop 1.7 against
  1.6 mm). Lowering `shape_stiffness` does not make a clean slouch: on
  the unstructured caps at 8 substeps, ripples and strain come back
  before the droop grows (six-panel: 2.5e4 still 0 sign changes, 5.0 %,
  1.9 mm; 1e4 37 sign changes, 8.6 %, 3.8 mm; 5e3 103, 27 %, 14 mm; a
  local sweep, so no times). A slouchier cap is a modelling choice: model
  the crown slouched (or lower), and shape matching holds that shape.
- Memory: peak RSS 13.7 MB with shape (11.8 MB without); wasm linear
  memory at exit 8.1 MB (6.1 MB without).

wasm32-wasip1 (simd128, node 24.22.1, one thread), the same caps and
arguments, second boat.dev default VM (sandbox bx_abjque2q, 4 vCPU AMD
EPYC, rustc 1.97.1), commit 8df0a3a1 (88ee643a plus this README); the 24
timed runs started at load1 0.93 to 0.99 and ended at 0.93 to 1.31. ms per
frame, median (mean); strain and sign changes as natively.

| method | six, structured | six, soft | five, structured |
|---|---|---|---|
| 32 substeps | 53.6 (52.0) | 53.1 (53.4) | 46.6 (47.6) |
| 8 substeps | 16.9 (20.2) | 15.1 (19.0) | 15.8 (19.9) |
| 8, 4 iterations | 20.2 (23.6) | 20.9 (23.0) | 21.5 (24.4) |
| 8, 4 iterations, Chebyshev 0.8 | 19.5 (23.1) | 19.7 (23.1) | 19.8 (22.9) |
| 8, bend links 1e4 | 14.8 (18.1) | 16.6 (20.2) | 14.3 (17.2) |
| **shape** | **10.7 (13.8)** | **12.2 (15.5)** | **10.0 (12.4)** |
| shape, stretch_iterations 4 | 11.7 (14.7) | 13.5 (17.3) | 11.1 (13.8) |
| shape, 2 iterations | 17.2 (20.1) | 18.0 (21.9) | 14.1 (17.2) |

Felt hat (5.2k vertices, density 0.45, stretch 30000, shear 11000, bend
3e-3; explicit values: the `felt` preset now uses shear 11500, not
re-run), one thread, same VM and runs:

| run | ms/frame (72 frames) | droop mm | max strain | brim / crown sign changes |
|---|---|---|---|---|
| 32 substeps | 105.9 | 46.6 | 42 % | 756 / 748 |
| 256 substeps (48 frames, rests at 30) | 654.1 | 3.6 | 0.27 % | 0 / 0 |
| 32 substeps, band bound to the head | 96.2 | 38.5 | 7.0 % | 760 / 1624 |
| 8 substeps, shape 1e5 | 23.9 | 0.0 | 0.06 % | 0 / 0 |
| 8 substeps, shape 1e5, band bound | 24.6 | 0.1 | 0.23 % | 0 / 0 |
| same, head turning | 24.3 | 0.1 | 0.23 % | 0 / 0 |

Without pins the shape-matched hat holds its shape but is balanced on the
round head form like a ball on a ball: it starts to slide off after
about a second (its droop is still 0; the row's end speed is 6.4 m/s).
Bind the band to the head (`pin` + `pin_to`, `cloth-hat --bind-band`) as
an app keeps a hat on.

**Bill fling and bill penetrations, re-checked.** At this commit, over
bill gaps 0 to 12 mm, 72 and 240 frames, 32 and 128 substeps and res 18
and 28: `pen_bill` is 0 in every run, and the bill's inside test agrees
with the exact winding number at all 48,000 probe points around it,
static and moving (test
`closed_thin_slab_inside_test_matches_the_winding_number`). The largest
frame-to-frame move (15 to 19 mm, whatever the gap) is a back-crown
vertex about 13 cm from the bill while the soft crown settles; cloth
within 12 mm of the bill moves at most 5.1 mm a frame, the head's own
motion (5.8 mm); with shape matching the largest move is 4.3 to 4.8 mm.

## Curves (`curve_bench.py`, phase `curves`)

The Rust side is `crates/meshforge-bench/src/curves.rs` (library calls, no session). Blender's side builds the curve object untimed and times its evaluation.

| case | input and settings | ours | Blender |
|---|---|---|---|
| `curve_bevel_tube` | a 4-turn Bezier helix, round bevel, open ends | `curve_to_mesh` | curve object evaluated, `new_from_object` |
| `curve_nurbs_slab` | cyclic NURBS with tilt, extrude and bevel | the same | the same |
| `curve_fill_holes` | flat curve: outlines with holes, extrude and bevel | the same | the same |
| `curve_deform_bar` | a bar of 102,464 vertices stretched along a 4-turn Bezier helix with tilt and radius | `ModifierStack` of one `curve_deform` | Curve modifier, evaluated depsgraph |
| `text_on_curve_ttf` | `text_ttf`'s string along an arch | `build_text_on_curve` | text object with Follow Curve |

### Results (boat.dev default VM bx_dpkuxp4x, 4 vCPU AMD EPYC, kernel 7.0.0-44, Blender 5.0.1, 4 threads, branch `curves` at eb57a2d1; 5 rounds, alternating which side runs first; 1-minute load 0.29 at timing start, 1.05 at the end)

Median of the round medians (ms); speed-up = median of the rounds' ratios (all rounds in brackets); memory = median peak extra memory of the op (KiB).

| case | ours ms | Blender ms | speed-up | ours KiB | Blender KiB | quality |
|---|---:|---:|---|---:|---:|---|
| `curve_bevel_tube` | 3.24 | 4.98 | 1.58x (1.41, 1.53, 1.58, 2.17, 1.81) | 12,808 | 15,152 | match, H 1.7e-5 % |
| `curve_nurbs_slab` | 1.98 | 3.97 | 2.01x (1.83, 2.01, 2.01, 2.29, 2.02) | 9,148 | 12,152 | match, H 1.1e-5 %, closed both |
| `curve_fill_holes` | 6.94 | 13.97 | 2.01x (2.01, 1.66, 2.48, 3.48, 1.87) | 7,036 | 9,104 | match, H 7.6e-6 %, closed both |
| `curve_deform_bar` | 1.60 | 11.86 | 7.51x (7.51, 6.87, 7.97, 8.61, 4.24) | 1,864 | 1,752 | **differs**, H 3.9e-4 % (limit 1e-4 %) |
| `text_on_curve_ttf` | 1.12 | 2.74 | 2.36x (2.36, 2.26, 2.67, 3.55, 1.95) | 2,316 | 2,612 | **differs**, H 0.126 %, normals 3.8° |

`curve_deform_bar`: vertices lie at most 2.0e-4 % of the diagonal apart (mean 8.8e-5 %). That is a slip along the curve: 1.4e-5 units on a curve 50.6 units long, 3.6 steps of a single-precision number of that size; across the curve the two agree to 2.1e-5 %. The larger Hausdorff distance comes from 8 of the 102,400 quads, whose two diagonals are so nearly equal in length that the check cuts them along different ones in the two results; the diagonals of those bent quads pass up to 1.2e-3 % apart. The limit stays as it is.

`text_on_curve_ttf` differs on purpose: letters keep their shape and stand by true arc length, where Blender places them by its own rule and squeezes them in tight bends.

## Voxel remesh, live decimate and skin (`remesh_bench.py`, phase `remesh`)

The Rust side is `crates/meshforge-bench/src/remesh.rs` (library calls, no session).

| case | input and settings | ours | Blender |
|---|---|---|---|
| `voxel_remesh_50k`, `voxel_remesh_500k` | a UV sphere of 256 x 128 with noise of 0.02, voxel 0.02 and 0.0062 | `voxel_remesh` | Remesh modifier, Voxel mode, evaluated depsgraph |
| `voxel_remesh_body` | the CC0 MakeHuman body, voxel 1 cm (numbers only, nothing is rendered) | the same | the same |
| `voxel_remesh_cube` | a cube of 32 x 32 quads a side, voxel 0.013 | the same | the same |
| `voxel_remesh_project` | the noisy sphere at 0.02, projected onto the source | `project: true` | `object.voxel_remesh` with Preserve Volume |
| `decimate_modifier_10pct` | the noisy sphere to 10% | `ModifierStack` of one `decimate` (no guard) | Decimate modifier, Collapse, triangulated |
| `skin_creature` | a wavy spine of 2,000 points with three-point legs, a radius per point | `skin_mesh` | Skin modifier, branch smoothing 0 |

Quality: each result against the input (Hausdorff and mean distance), closed and manifold, and the shape of the faces (share of quads and of vertices with four edges, corner angles, aspect; the limits are in `remesh_quality.rs`). Face counts must agree within 2%; a row outside that differs and its speed is bracketed.

### Results (boat.dev default VM, 4 vCPU AMD EPYC, kernel 7.0.0-44, Blender 5.0.1, 4 threads, branch `remesh` at 2c208961; 5 rounds, alternating which side runs first; 1-minute load 0.20 at timing start, 1.68 at the end, at most 2.07 between rounds)

Median of the rounds (ms); speed-up = median of the rounds' ratios (all rounds in brackets; the whole in brackets where the row differs); memory = median peak extra memory of the op (KiB). An earlier run (db154aeb) on a host about twice as fast gave the same outputs and 13.0, 4.6, 11.8, 5.4, 5.8, 2.0 and 73x.

| case | ours ms | Blender ms | speed-up | ours KiB | Blender KiB | faces ours / Blender | quality |
|---|---:|---:|---|---:|---:|---:|---|
| `voxel_remesh_50k` | 17.2 | 186 | 10.38x (9.91, 9.68, 10.38, 11.55, 11.38) | 11,344 | 37,076 | 51,204 / 50,740 | within tolerance: mean distance 0.122 / 0.173%; slightly fewer four-edge vertices, 38.7 / 40.5% (limit 2 points) |
| `voxel_remesh_500k` | 173 | 843 | (4.85x: 4.79, 4.91, 5.09, 4.51, 4.85) | 117,140 | 150,244 | 718,314 / 671,154 | **differs in count**: 7.0% more faces |
| `voxel_remesh_body` | 5.75 | 56.8 | 9.88x (9.88, 12.78, 9.13, 9.84, 9.96) | 4,948 | 35,300 | 22,512 / 22,270 | no worse; Hausdorff 0.647 / 3.232% |
| `voxel_remesh_cube` | 23.3 | 125 | 5.49x (5.14, 5.49, 5.74, 6.01, 5.46) | 21,052 | 46,008 | 129,654 / 129,654 | no worse |
| `voxel_remesh_project` | 40.5 | 210 | (5.31x: 5.58, 5.31, 6.15, 4.64, 5.15) | 15,320 | 38,792 | 51,204 / 52,808 | **differs, worse than Blender** in distance to the input: Hausdorff 0.782 / 0.742%; 3.0% fewer faces; mean distance 0.087 / 0.092% |
| `decimate_modifier_10pct` | 198 | 313 | 1.60x (1.56, 1.35, 1.60, 1.69, 1.79) | 24,872 | 39,960 | 6,502 / 6,502 | **worse than Blender** in distance to the input: Hausdorff 1.158 / 0.970%, mean 0.164 / 0.158% (inside the row's limit of 1.25x) |
| `skin_creature` | 38.3 | 2,858 | (68.14x: 80.95, 61.65, 59.20, 75.68, 68.14) | 26,468 | 62,956 | 66,238 / 73,861 | **differs in count**: 10.3% fewer faces; slightly worse shape: corner angles off by 3.9 / 3.3 degrees (limit 1 more), aspect 1.28 / 1.23 |

`voxel_remesh_500k`: at the same voxel size Blender's surface lies further from the input (mean 0.064% against our 0.016%) and has fewer steps, so fewer faces. Ours stays closer.

`skin_creature`: the two cut tubes and build joints by different rules, so the counts are not expected to agree.

How the evening of single-node noise was chosen: on the noisy sphere without it, ours made 20% more faces than Blender and had 28% four-edge vertices against 40.5%. The rule (`ops/remesh/even.rs`) was picked among about 50 variants (filters, vertex placements, relaxations) by comparing outputs on the rows above, then checked on five inputs not used for choosing. Three were no worse than Blender (a sphere with noise 0.01 at voxel 0.012, a smooth sphere at 0.02, the body at 1.4 cm). Two had fewer four-edge vertices: a sphere with noise 0.05 at 0.031 (36.5 against 39.5%; without the evening 20.1%) and the body at 2 cm (55.3 against 57.4%; without it 56.6%, which passes). On both, ours was closer to the input in mean distance.

## Scatter, hierarchy and files (`sceneio_bench.py`, phase `scene-io`)

The Rust side is `crates/meshforge-bench/src/sceneio.rs`. Both sides record what they made in `extra`.
Rows marked *library* time the Rust functions (no JSON, no session, no undo); the others go through
`command::Session` as an agent does. Blender's side always runs its operator, node tree or property update.

| case | input | ours | Blender | checked |
|---|---|---|---|---|
| `scatter_random` | 100 x 100 grid of 10,000 quads, 10 copies per unit² of a 16 x 8 UV sphere | *library*: `ops::scatter::scatter` | geometry nodes: Distribute Points on Faces (Random), aligned rotation + random spin, random scale, Instance on Points; the evaluated depsgraph | copies: 100,000 expected |
| `scatter_poisson` | the same, density 40, distance 0.3 | *library*: the same with `min_distance` | the same, Poisson Disk | copies kept, smallest spacing >= 0.3 |
| `scatter_realize` | the same, 1 per unit² | *library*: + `scene_graph::replicate` | + Realize Instances | faces of the result |
| `hierarchy_move_linked` | 2,000 objects sharing one 512-face sphere, under 20 empties under one | `set_transform` on the root through a `Session` (JSON parsed, undoable): the root goes from no transform to 0.1 in X and 5 degrees about Z | the same location and rotation from the same start, `view_layer.update()` | objects, final position of the last one |
| `hierarchy_move_own` | 1,000 objects, each its own mesh | the same; meshforge keeps vertices in scene space, so it moves 482,000 vertices where Blender updates 1,000 matrices | the same | objects, final position of the last one (mean of its vertices) |
| `gltf_tree_export` | the linked tree | `export_glb` through a `Session` (JSON in, base64 reply), decoded and written | `bpy.ops.export_scene.gltf` | nodes, meshes, roots, bytes |
| `obj_export`, `ply_export` | UV sphere 512 x 256, smooth normals, no UVs | *library*: normals + `export_obj` / `export_ply` (binary) + write | `bpy.ops.wm.obj_export` / `ply_export` | each file read back with its own side's importer; meshes compared |
| `ply_import` | the same sphere as a binary PLY both sides write byte for byte (sha256 recorded) | *library*: read + `import_ply` | `bpy.ops.wm.ply_import` | meshes compared |

3MF has no Blender counterpart (no importer or exporter ships with it).

Measured on one boat VM (4 threads, Blender 5.0.1, commit `e9ff1ad5`, 3 rounds with the order
alternating, median of the round medians; 1-minute load 0.74 at the start, 1.52 at the end; peak extra
memory of the op; `hierarchy_move_own` from a second VM at `7c42ec2a`):

| case | level | ours ms | Blender ms | speed-up (rounds) | ours MiB | Blender MiB | quality |
|---|---|---:|---:|---:|---:|---:|---|
| `scatter_random` | library | 11.7 | 12.2 | tie (0.98x, 0.99x, 3.17x) | 10.6 | 18.2 | match (100,000 copies each) |
| `scatter_poisson` | library | 87.2 | 257.8 | 2.95x | 32.6 | 30.5 | within tolerance (60,473 / 60,759 copies, closest pair 0.30000 both) |
| `scatter_realize` | library | 22.6 | 24.4 | tie (0.99x, 1.16x, 0.93x) | 99.5 | 114.7 | within tolerance (1,280,000 / 1,285,888 faces) |
| `hierarchy_move_linked` | session | 10.5 | 8.5 | **0.81x** | 2.9 | 0.0 | match (last object within 6e-6) |
| `hierarchy_move_own` | session | 8.1 | 2.8 | **0.35x** (0.33x, 0.34x, 0.38x) | 55.4 | 0.0 | match (last object within 1e-5) |
| `gltf_tree_export` | session | 27.9 | 427.7 | 15.4x | 4.5 | 96.3 | match (2,021 nodes, 1 mesh) |
| `obj_export` | library | 62.5 | 61.5 | tie (0.98x, 0.85x, 0.99x) | 40.3 | 24.8 | match |
| `ply_export` | library | 19.2 | 10.1 | **0.52x** | 22.8 | 15.3 | match |
| `ply_import` | library | 19.9 | 58.1 | 2.92x | 24.2 | 26.0 | match |

Slower: the two hierarchy rows (every descendant's vertices or undo state change, where Blender updates
matrices) and `ply_export` (the smooth normals are computed inside our time; Blender may reuse normals it
cached in an earlier repeat of the same mesh).
