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
(the engine interface is in `web/runtime/meshforge-cloth-core.js`); `auto`
then tries it first and falls back to the CPU when it resolves `null`.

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
8 GB), sandbox bx_7hzh8rf6, commit f29ba2a, builds without wasm-opt (none
on the VM). The 1-minute load average was 0.93 to 1.00 at the start of
every run and 0.99 to 1.74 at the end (the 4-thread runs load the VM
themselves). Logs: bench-runs/cloth-web-f29ba2a/gate.log in the modelii
workspace. Every row gave the same position hash in every build and at 1
and 4 threads, and no vertex inside the form.

| vertices | substeps | cloth build, 1 thread | threads build, 1 | threads build, 4 | cloth, 4 stretch iterations |
|---|---|---|---|---|---|
| 3,002 | 8 | 30.4 | 27.5 | 28.5 | 25.2 |
| 3,002 | 16 | 49.4 | 51.8 | 49.3 | 40.8 |
| 5,866 | 8 | 56.6 | 69.0 | 60.7 | 46.6 |
| 5,866 | 16 | 96.0 | 123.1 | 124.7 | 77.2 |
| 12,024 | 8 | 108.6 | 140.0 | 119.1 | 89.8 |
| 12,024 | 16 | 192.7 | 237.8 | 226.0 | 147.4 |
| 19,989 | 8 | 181.3 | 219.3 | 180.8 | 144.7 |
| 19,989 | 16 | 319.0 | 415.4 | 389.8 | 238.7 |

* 60 fps (16.7 ms) is not reached at any of these sizes on this CPU path.
  30 fps (33.3 ms) is reached by the 3k shirt at 8 substeps (30.4 ms, p95
  31.8; 25.2 ms with 4 stretch iterations). Cost grows with vertices x
  substeps: 1.0 to 1.3 microseconds per vertex per substep.
* Threads do not pay on this VM: the threads build is 1.0x to 1.3x slower
  than the plain build on one thread (atomics, a shared memory), and 4
  threads bring it back to about the plain build's time, not below. The
  plain single-thread build is the one to ship; `threads` stays
  experimental.
* opt-level 3 for the cloth build: the same build at opt-level z (as the
  full build) took 126.7 ms (5,866 vertices, 16 substeps) against 96.0 ms
  (1.32x), and the full build 129.4 ms.

## Size

wasm bytes, raw and gzip -9. Without wasm-opt: the boat VM above. With
`wasm-opt -Oz` (Binaryen 125): Luzz, the same commit.

| build | raw | gzip | raw, wasm-opt | gzip, wasm-opt |
|---|---|---|---|---|
| full (with cloth) | 5,042,390 | 1,583,923 | 4,533,679 | 1,668,218 |
| full without cloth | 5,013,075 | 1,573,465 | 4,509,755 | 1,656,189 |
| cloth-only, opt-level 3 (shipped) | 413,259 | 168,904 | 380,460 | 164,484 |
| cloth-only, opt-level z | 335,466 | 125,184 | 301,857 | 128,125 |
| cloth-threads, opt-level 3 | 574,219 | 215,036 | 529,685 | 209,760 |

Cloth adds about 24 to 29 KB raw and 10 to 12 KB gzipped to the full
build, so it stays in `full`; `cloth-only` (165 KB gzipped) is the small
build for a page that needs only cloth. JS: meshforge-cloth_glue.js 18.9
KB (4.6 KB gzip), meshforge-cloth-core.js 11.7 KB (4.1 KB gzip).
