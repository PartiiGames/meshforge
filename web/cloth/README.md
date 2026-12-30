# Cloth in the browser

`meshforge.cloth()` streams a cloth simulation to three.js: a garment on
moving colliders, stepped frame by frame, its positions and normals read in
place from the wasm memory. The demo (`web/cloth.html`) puts a T-shirt on a
turning, swaying dress form.

* The shirt: `meshforge.garment({kind: "tshirt", targetVertices, form})`
  (Rust `meshforge::ops::garment::tshirt`, also the `garment` command):
  a pattern of front, back and two set-in sleeves drawn as smooth
  outlines (round neckline, armholes, sleeve caps as long as the
  armholes), each meshed into even triangles whose border follows the
  outline exactly, sewn vertex to vertex at the shoulders, sides,
  armholes and underarms, placed around the form and relaxed towards its
  pattern lengths. `pins` are the shoulder seams; `render` gives each
  panel's own vertices with pattern UVs and the distance to the nearest
  finished edge (neckline, hem, cuff).
* `look.js`: how the demo draws it: two shells (outside and inside) a
  fabric's thickness apart, rounded folded rims at the hem, cuffs and
  neckline, a thicker band there with a rib at the neck and cover-stitch
  lines at the hems (bump in the shader), so no raw inside faces show.
* `garment.js`: the dress form (an abstract torso of elliptical sections,
  no head; the same profile as the Rust `dress_form`), `formArm(side)` its
  short arm stubs (tapered capsules sloping 25 degrees down, like a shop
  mannequin's; the same surface as the Rust `dress_form_arm`; each its own
  collider so the sleeves hang on something), `joinMeshes` (torso and arms
  as one triangle list for `garment({form})`),
  `formMatrix(t)` its motion (a turn of up to 30 degrees, a tilt and a
  sway, period 4 s), and the earlier quad-grid `tshirt({targetVerts})`
  (two panels sewn at the sides, shoulder line and under the sleeves),
  kept for the API tests and as `bench shirt=grid`.
* `app.js`: the demo page (fabric, size, substeps, play/pause, ms per step).
  `?arms=0` drops the arm stubs; `?fit=regular` or `?fit=slim` shapes the waist (`?chest=1.12` sets the chest); `?moving=0` keeps the form still. It draws at twice the CSS resolution
  (`?pixelRatio=1` for 1:1): seams and folds are sharper than a pixel at
  the default view and break up into specks when drawn 1:1.
  `?build=full` runs it on the full build, `?build=threads` on the threads
  build (see below).
* `bench.html`, `bench.js`, `bench-worker.js`: ms per frame in a Worker,
  driven by `web/test/cloth-headless.mjs bench`.
* `cap.js`, `cap-app.js`: the stiff-cloth demo (`web/cap.html`): a cap on
  a head form that turns and nods; structured, soft or plain crown (see
  "Stiff cloth" below).

```sh
scripts/build-wasm.sh cloth                           # web/pkg-cloth
node --test web/test/cloth.test.mjs                   # API tests (node)
node web/test/cloth-headless.mjs shot cloth.png       # a still of the demo (Chromium)
node web/test/cloth-headless.mjs bench sizes=3000,6000,12000,20000 substeps=8,16   # shirt=grid: the old shirt
```

## API

```js
import meshforge from "meshforge";            // or "meshforge-cloth": the cloth-only build
await meshforge.init();
const cloth = await meshforge.cloth({
  mesh: { positions, indices, faceSizes },    // the garment, welded; quads or triangles
  colliders: [{ positions, indices }],        // closed triangle meshes (a mannequin)
  pins: [{ vertices: collarIds, collider: 0 }], // bound to the collider's surface
  preset: "cotton", substeps: 16, fps: 30,
  backend: "auto",                            // "auto" | "cpu" | "gpu"
  rest: { pattern: shirt.pattern, seamBendDeg: 10 }, // optional: rest at the cut lengths (below)
});
cloth.backend;                                // "cpu": which solver runs it
// Every frame:
cloth.setColliderTransform(0, mannequin.matrixWorld.elements); // or setColliderPose(0, positions)
await cloth.step(1);
geometry.attributes.position.array.set(cloth.positions); // Float32Array view, no copy until here
geometry.attributes.normal.array.set(cloth.normals);
geometry.attributes.position.needsUpdate = geometry.attributes.normal.needsUpdate = true;
```

Types: `web/runtime/meshforge.d.ts` (`ClothOptions`, `Cloth`, `ClothReport`).
A GPU solver plugs in with `meshforge.registerClothBackend("gpu", factory)`
(the engine interface is in `web/runtime/meshforge-cloth-core.js`; the
factory may be sync or async). `auto` tries it first and falls back to the
CPU when it returns `null` or throws; `cloth.fallback` (and
`report().fallback`) says why. `auto` tries only `"gpu"` among registered
names; a backend under another name runs only when asked for. `step()`
calls made while one runs wait for it.

## Rest apart from the start shape

Without `rest` a cloth rests in the shape it starts in. A garment placed
around a body starts curved and a little strained, though, and real
fabric is cut flat: `rest` gives the lengths and rest angles apart from
the start positions (the engine's `set_rest`, Rust
`ClothSim::with_rest`, as `cloth_simulate`'s `rest_from_pattern`,
`rest_object`, `rest_bend`, `seam_bend_deg` and `bend_model_from`):

* `pattern`: u, v (metres) per corner of every triangle of `mesh.indices`
  (6 numbers per triangle); `garment()` returns it as `shirt.pattern`.
  Every edge rests at its length in its panel (a seam edge at the mean of
  its two sides), flat inside each panel by default, so the shirt settles
  under its own weight. Triangle meshes only.
* `positions`: a rest shape of the same mesh (x, y, z per vertex): its
  lengths and, by default, its angles; with `pattern`, only its angles,
  so with `pattern` and `bend` `"flat"` or `"start"` they are not used
  (as in `cloth_simulate`).
* `bend`: the rest angles, `"flat"`, `"start"` or `"rest"` (the
  positions'); `seamBendDeg` (with `pattern`): the seams' rest angle,
  positive convex seen from the side the faces face; `bendModelFrom`:
  `"target"` (default) or `"start"` (hinges bent at the start keep the
  dihedral model; refused when the rest angles are the start's and no
  `seamBendDeg` is given).

The rest is checked when the cloth is made (`invalid_argument`, with
`error.field` such as `rest.pattern` or `rest.seamBendDeg`) and adds about
0.5 KiB per vertex to the memory budget. It runs on the GPU backend too.
Through the runtime it gives the same bits as `ClothSim::with_rest`
natively (`REST_HASH` in web/test/cloth.test.mjs and
crates/meshforge-wasm/src/cloth.rs).

## Stiff cloth: caps, hats, structured shapes

Soft garments drape at 8 to 16 substeps; a cap's crown or a hat's brim
must hold its modelled shape, which bending alone cannot do at real-time
substep counts. Shape matching (the same opt-in solver as `cloth_simulate`,
see "Shape matching" in bench-blender/README.md) pulls each vertex toward
the best rigid fit of its neighbourhood, at three cluster sizes:

```js
const cloth = await meshforge.cloth({
  mesh: crown, colliders: [head, bill],
  pins: [{ vertices: bandFront, collider: 1 }], // the band's front, bound to the bill
  preset: "twill",                    // twill, twill_structured and felt turn shape matching on
  shapeStiffness: perVertex,          // a number, or one per vertex (Float32Array or array); 0 = off
  bendScale, stretchScale,            // per-vertex multipliers (a stiffened front panel)
  substeps: 8, stretchIterations: 2,
});
cloth.report().shape_clusters;        // > 0 when it is on (built at the first step)
cloth.report().warnings;              // e.g. shapeRadius set with shape matching off
```

`shapeStiffness` is in 1/s² (3e4 soft twill, 1e5 structured; the presets
set it unless given); `shapeRadius` (metres, default a tenth of the square root of the stiff area) and
`shapeLevels` (1 to 4, default 3) shape the clusters; `solverIterations` repeats the
constraint passes per substep. Per-vertex arrays must have one value per
vertex. Stiff cloth runs on the CPU: a registered `"gpu"` backend, picked
by `auto` or asked for, is passed over and `cloth.fallback` says why (as
natively, where the GPU solver refuses these options). With none of these options the solver and its
output are unchanged.

`cap.js` builds the scene: a six- or five-panel crown (`cap(res)`, 2,161
vertices at res 18), the bill (`bill`), the head form (`head`, a sphere)
and its turn and nod (`pose`, `poseMatrix`), and the options (`capOptions`:
`structured`, `soft`, or `plain` with shape matching off). The demo is
`web/cap.html`; `web/test/cloth-cap-bench.mjs` times it in node.

### Stiff cloth timing (the cap, node, one thread)

`node web/test/cloth-cap-bench.mjs`: the six-panel cap at res 18 (2,161
vertices, 258 shape clusters, 39 band vertices bound to the bill), 72
frames at 24 fps (36 still, then the head turn), twill, 8 substeps,
`stretchIterations` 2; each frame is both collider transforms and
`step(1)`. One default boat VM (4 vCPU AMD EPYC, node 24), sandbox
bx_u3wn7j6m, commit b6118aec (the engine as in this release); the
1-minute load was 0.85 to 0.92 at the start of every run and 0.85 to 1.01
at the end. ms per frame: median of 72 frames, the middle of 3 runs (the
3 runs' range).

| build | structured | soft |
|---|---|---|
| web, shipped (pkg-cloth, wasm-opt -O3, no SIMD) | 14.4 (12.8 to 15.5); mean 15.0 to 19.0 | 12.9 (11.9 to 14.0); mean 14.9 to 18.0 |
| web, same with simd128 (not shipped) | 13.4 (12.1 to 13.7) | 12.8 (12.2 to 13.0) |
| wasm32-wasip1, simd128 (`cloth_cap`) | 10.6 (10.5 to 11.4) | 11.5 (9.9 to 13.3) |
| native, one thread (`cloth_cap`) | 9.1 (7.7 to 10.3) | 8.0 (7.2 to 9.2) |

The median frame fits a 60 Hz budget (16.7 ms) on one thread; the mean
does not always (the turn's frames cost more than the still ones: up to
19 ms mean in one run). Same strain as natively (max 4.2 % structured,
4.4 % soft), no penetrations, 3.0 MB engine memory. At res 24 (3,880
vertices, one run) the shipped build takes 22.1 ms median, 26.8 mean.

## Threads

`scripts/build-wasm.sh cloth-threads` builds the cloth with rayon on Web
Workers (wasm-bindgen-rayon 1.3, Apache-2.0, feature `no-bundler`; nightly
Rust with `rust-src`, `+atomics,+bulk-memory`, `-Z build-std`, a shared
imported memory). The page must be cross-origin isolated (`Cross-Origin-
Opener-Policy: same-origin`, `Cross-Origin-Embedder-Policy: require-corp`)
for `SharedArrayBuffer`, and the cloth must run in a Worker: rayon blocks the
calling thread while it waits, which the page's main thread may not do.
Call `await initThreadPool(n)` from the glue after `init()`. The results are
the same bits for any thread count (checked: the bench's position hashes).

## Timing

Milliseconds per 30 Hz frame, median (p95) of 60 frames after 10 warm-up
frames; the quad-grid shirt (`shirt=grid`: these runs predate the pattern
shirt; the CHANGELOG has the pattern shirt's timing) on the turning form, cotton, stretch iterations 8 unless
noted; headless Chromium 143 in a module Worker. One default boat VM (4
vCPU, 8 GB), sandbox bx_x75esvu9, commit 27bba1f. "Shipped" is the exact
file the release folder serves (web/pkg-cloth/meshforge_cloth_bg.wasm,
opt-level 3 then `wasm-opt -O3`, Binaryen 125, which builds no longer
use; byte-identical to
meshforge-cloth_bg.wasm, sha256 168b6290...). The 1-minute load average
was 0.93 to 0.98 at the start of every run and 0.96 to 1.16 at the end.
Logs: bench-runs/cloth-web-27bba1f/gate.log in the modelii workspace.
Every row gave the same position hash in every build and at 1 and 4
threads, and no vertex inside the form.

| vertices | substeps | shipped, 1 thread | shipped, 4 stretch iterations | threads build, 1 | threads build, 4 |
|---|---|---|---|---|---|
| 3,002 | 8 | 12.1 (15.5) | 9.7 (12.2) | 12.5 (14.7) | 12.1 (14.2) |
| 3,002 | 16 | 21.3 (24.4) | 15.2 (19.1) | 23.2 (26.7) | 21.5 (25.2) |
| 5,866 | 8 | 27.3 (30.9) | 19.8 (22.3) | 33.8 (42.4) | 25.4 (29.1) |
| 5,866 | 16 | 49.5 (54.7) | 32.7 (37.8) | 56.5 (64.2) | 48.0 (54.9) |
| 12,024 | 8 | 54.7 (63.7) | 38.7 (43.9) | 64.8 (71.4) | 46.8 (50.4) |
| 12,024 | 16 | 96.4 (118.8) | 63.4 (69.6) | 102.5 (112.8) | 96.3 (123.4) |
| 19,989 | 8 | 85.5 (93.3) | 61.8 (68.0) | 98.5 (106.0) | 79.8 (102.9) |
| 19,989 | 16 | 148.0 (157.0) | 104.4 (116.6) | 172.9 (189.9) | 152.4 (176.1) |

* 60 fps (16.7 ms per frame), median and p95 inside: the 3k shirt at 8
  substeps (12.1 ms, p95 15.5; 9.7, p95 12.2 with 4 stretch iterations).
  The 3k shirt at 16 substeps with 4 iterations has its median inside
  (15.2 ms) but its p95 over (19.1).
* 30 fps (33.3 ms), median and p95 inside: the 3k shirt at 16 substeps
  (21.3, p95 24.4), the 6k shirt at 8 substeps (27.3, p95 30.9; 19.8 with
  4 iterations). The 6k shirt at 16 substeps with 4 iterations has its
  median inside (32.7 ms) but its p95 over (37.8).
* Cost grows with vertices x substeps: 0.44 to 0.58 microseconds per
  vertex per substep (median, shipped, 8 iterations).
* Threads: 4 threads on the threads build are 7 to 14 % faster than the
  shipped single-thread file at 6k, 12k and 20k vertices with 8 substeps
  (25.4 against 27.3, 46.8 against 54.7, 79.8 against 85.5 ms) and level
  (within 3 %) at 3k and at 16 substeps; the threads build on one thread
  is slower than the shipped file on every row. Too little to need the
  nightly build, shared memory and cross-origin isolation: the
  single-thread build is the one to ship; `threads` stays experimental.
* The VM matters as much as the build: the same shipped solver code timed
  12.1 ms here and 16.8 ms on another default VM one run earlier (3k, 8
  substeps), and a build without wasm-opt 30.4 ms on a third. Compare
  rows within one run; treat absolute numbers as this VM's. The effect
  of wasm-opt alone has not been measured on one VM. In the first run,
  the cloth build at opt-level z (as the full build) was 1.32x slower than
  at opt-level 3, both without wasm-opt.

## Size

wasm bytes after wasm-opt, which builds no longer use (Binaryen 125; -O3
for the cloth builds, -Oz for the others), raw and gzip -9, the same boat run (bx_x75esvu9).

| build | raw | gzip |
|---|---|---|
| full (with cloth) | 4,534,395 | 1,668,187 |
| full without cloth | 4,509,884 | 1,656,679 |
| weights-only | 782,043 | 314,759 |
| weights-lod | 883,081 | 358,106 |
| cloth-only (shipped) | 382,115 | 164,944 |
| cloth-threads | 532,927 | 210,076 |

Cloth adds 25 KB raw and 12 KB gzipped to the full build, so it stays in
`full`; `cloth-only` (165 KB gzipped) is the small build for a page that
needs only cloth. JS: meshforge-cloth_glue.js 19.1 KB (4.7 KB gzip),
meshforge-cloth-core.js 17.8 KB (6.1 KB gzip), meshforge-cloth.js 0.8 KB.
