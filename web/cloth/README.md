# Cloth in the browser

`meshforge.cloth()` streams a cloth simulation to three.js: a garment on
moving colliders, stepped frame by frame, its positions and normals read in
place from the wasm memory. The demo (`web/cloth.html`) puts a T-shirt on a
turning, swaying dress form.

* `garment.js`: the test garment and form, generated (no assets): an
  abstract dress form (a torso of elliptical sections, no head or arms)
  and a T-shirt of two quad panels, front and back, sewn (shared vertices)
  along the sides, the shoulder line and under the sleeves; open at the
  hem, the neck and the sleeve ends. `tshirt({targetVerts})` picks the grid
  spacing for about that many vertices; `pins` are the shoulder line and
  collar, bound to the form. `formMatrix(t)` is the form's motion (a turn
  of up to 30 degrees, a tilt and a sway, period 4 s).
* `app.js`: the demo page (fabric, size, substeps, play/pause, ms per step).
  `?build=full` runs it on the full build, `?build=threads` on the threads
  build (see below).
* `bench.html`, `bench.js`, `bench-worker.js`: ms per frame in a Worker,
  driven by `web/test/cloth-headless.mjs bench`.

```sh
scripts/build-wasm.sh cloth                           # web/pkg-cloth
node --test web/test/cloth.test.mjs                   # API tests (node)
node web/test/cloth-headless.mjs shot cloth.png       # a still of the demo (Chromium)
node web/test/cloth-headless.mjs bench sizes=3000,6000,12000,20000 substeps=8,16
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

Milliseconds per 30 Hz frame (median of 60 after 10 warm-up frames; the
shirt on the turning form, cotton, stretch iterations 8 unless noted), in
headless Chromium 143 in a module Worker. One default boat VM (4 vCPU,
8 GB), sandbox bx_eq82cntz, commit 6e020e7. "Shipped" is the exact file
the release folder serves (web/pkg-cloth/meshforge_cloth_bg.wasm, opt-level
3 then `wasm-opt -O3`, Binaryen 125; byte-identical to
meshforge-cloth_bg.wasm, sha256 83d60c2f...). The 1-minute load average
was 0.93 to 0.99 at the start of every run and 0.97 to 1.33 at the end
(the 4-thread run loads the VM itself). Logs:
bench-runs/cloth-web-6e020e7/gate.log in the modelii workspace. Every
row gave the same position hash in every build and at 1 and 4 threads,
and no vertex inside the form.

| vertices | substeps | shipped, 1 thread | shipped, 4 stretch iterations | threads build, 1 | threads build, 4 |
|---|---|---|---|---|---|
| 3,002 | 8 | 16.8 | 13.8 | 17.4 | 20.0 |
| 3,002 | 16 | 30.2 | 22.9 | 31.6 | 32.5 |
| 5,866 | 8 | 36.4 | 27.8 | 40.8 | 36.8 |
| 5,866 | 16 | 63.2 | 46.6 | 76.1 | 71.1 |
| 12,024 | 8 | 71.4 | 54.3 | 82.6 | 63.0 |
| 12,024 | 16 | 125.5 | 91.7 | 165.0 | 125.6 |
| 19,989 | 8 | 117.4 | 91.1 | 148.3 | 108.5 |
| 19,989 | 16 | 206.7 | 150.1 | 247.4 | 206.0 |

* 60 fps (16.7 ms): the 3k shirt with 4 stretch iterations at 8 substeps
  (13.8 ms, p95 17.2); at 8 iterations it is just over (16.8 ms).
* 30 fps (33.3 ms): the 3k shirt up to 16 substeps (30.2 ms; 22.9 with 4
  iterations) and the 6k shirt at 8 substeps with 4 iterations (27.8 ms).
  Cost grows with vertices x substeps: 0.6 to 0.7 microseconds per vertex
  per substep.
* Threads do not pay on this VM: 4 threads on the threads build reach the
  plain single-thread build's time at 12k and 20k vertices and are slower
  below. The single-thread build is the one to ship; `threads` stays
  experimental.
* An earlier run (another default VM, commit f29ba2a, the same builds
  without wasm-opt) was 1.5x to 1.8x slower on every row (30.4 ms for 3k
  at 8 substeps, 319.0 for 20k at 16): wasm-opt and the VM both differ, so
  that ratio is not wasm-opt's alone. The same cloth build at opt-level z
  (as the full build) was 1.32x slower than opt-level 3 in that run.

## Size

wasm bytes after wasm-opt (Binaryen 125; -O3 for the cloth builds, -Oz
for the others), raw and gzip -9, the same boat run.

| build | raw | gzip |
|---|---|---|
| full (with cloth) | 4,534,232 | 1,668,309 |
| full without cloth | 4,509,884 | 1,656,679 |
| weights-only | 782,043 | 314,759 |
| weights-lod | 883,081 | 358,106 |
| cloth-only (shipped) | 381,583 | 164,733 |
| cloth-threads | 532,391 | 209,815 |

Cloth adds 24 KB raw and 12 KB gzipped to the full build, so it stays in
`full`; `cloth-only` (165 KB gzipped) is the small build for a page that
needs only cloth. JS: meshforge-cloth_glue.js 18.9 KB (4.7 KB gzip),
meshforge-cloth-core.js 14.2 KB (5.0 KB gzip), meshforge-cloth.js 0.8 KB.
