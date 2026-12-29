# GPU cloth (feature `gpu`)

Status: first slice. The cloth solver's substep runs in WGSL compute
shaders through wgpu (Vulkan, Metal, DX12 natively; WebGPU in the browser),
behind the cargo feature `gpu`, off by default. The CPU solver
(`crates/meshforge/src/ops/cloth/`) stays the main, reference and
deterministic path and works on every machine without a GPU.

Code: `crates/meshforge/src/gpu.rs` (device discovery, backend choice),
`crates/meshforge/src/ops/cloth/gpu.rs` (`GpuCloth`),
`crates/meshforge/src/ops/cloth/cloth.wgsl` (the shaders),
`crates/meshforge/tests/cloth_gpu.rs` (GPU against CPU),
`crates/meshforge-bench/src/bin/gpu-cloth.rs` (accuracy and timing),
`crates/meshforge-bench/src/gpu_scene.rs` (the scene).

## 1. What maps well to the GPU

**Stretch, shear and bending.** The CPU solves bending (isometric and
dihedral hinges) by graph colour already: no two constraints of a colour
share a vertex, so a colour is one GPU dispatch (or one barrier-separated
phase) with one thread per constraint and no atomics. That is
Gauss-Seidel *between* colours and fully parallel *within* one, which is
what the CPU computes too, so bending maps one to one.

Stretch and shear are different. The CPU sweeps them in mesh order, block
by block (`stretch_blocks`): within a 256- or 2048-constraint block one
sweep carries a correction along the whole chain, which is why a hanging
sheet does not sag under its own weight with 8 iterations. A chain is
serial by nature. On the GPU stretch is graph-coloured instead (greedy, in
mesh order; 8 to 10 colours on a quad grid with both diagonals), so one
iteration moves a correction about one edge per colour. Options weighed:

- Jacobi (every constraint from the same positions, corrections averaged):
  fully parallel, no colouring, but converges slower still and needs
  atomics or a gather pass; rejected.
- Graph-coloured Gauss-Seidel: no atomics, deterministic on a given
  device, about as fast per iteration as Jacobi. Chosen.
- Chains on the GPU (one thread per block sweeping its chain): keeps the
  CPU's convergence, but a 10k-vertex cloth has ~15 blocks, i.e. 15
  threads busy. Rejected; long-range attachments do the CPU chain's job of
  stopping runaway sag on pinned cloth.

Coloured stretch needs more iterations for the same strain: at the CPU's
8 it is about as converged as the CPU at 6. The GPU therefore runs 1.5x
the CPU's stretch iterations (`gpu_stretch_iterations`: 8 -> 12), which
brings p95 strain to or below the CPU's on the cap scene (§5); stretch is
about half the GPU's work per substep, so this costs roughly 25 % of a
frame. `GpuCloth::set_stretch_iterations` overrides it.

Two ways to run a frame, both measured (§6):

- `OneGroup`: one workgroup of 256 threads runs the whole frame (all 32
  substeps, every colour) in one dispatch, with barriers between phases.
  No dispatch overhead; one GPU core. Meant for small cloth (a cap, a
  sleeve): a few thousand vertices.
- `PerPhase`: one dispatch per phase and colour (about 130 per substep
  with 12 stretch iterations, 4,000 per frame), the whole GPU. For large
  cloth.

Both run the same arithmetic in the same order (they agree within
0.1 mm; the test checks it).

**Collider contact.** Two options:

- A per-window candidate list from the CPU (the CPU's refresh of contact
  planes every 4 substeps): needs the positions on the CPU every window, a
  readback 8 times a frame. Rejected.
- The BVH query on the GPU: the collider (BVH nodes, leaf triangles,
  face/edge/vertex pseudo-normals, vertex velocities) is uploaded, and each
  free vertex walks the tree with a 64-entry stack, exactly as
  `Bvh::closest_point_where`. Chosen. The contact planes, the second
  (crease) plane, the "fresh" test and the full query fallback, crease
  pushes and friction are the CPU's code, line for line.

Moving colliders: the CPU moves the collider and refits its BVH at the
start of every contact window. For the GPU the CPU does the same and
uploads one snapshot per window (8 per frame at 32 substeps; a collider
that does not move this frame is sent once). Bound pins (a collar, a
waistband) are worked out on the CPU per substep (`bound_point`, a few
dozen points) and uploaded with the frame. A rigid collider (a hat on a
head, a mannequin moved as one piece) could send a transform instead of a
snapshot; not done yet (§7).

**Stiffness per region** (`bend_scale`, `stretch_scale`; `cloth_simulate`
`regions`): the CPU sim bakes the scales into each constraint's
compliance when it is built, and the GPU uploads those per-constraint
values, so regions need nothing on the GPU side
(`regions_stiffen_on_the_gpu_like_the_cpu` checks a stiffened strip there
against the CPU).

## 2. What does not map well

**Self-collision.** The CPU's self-collision rebuilds a spatial hash of the
cloth's triangles, excludes rings of neighbours and resolves vertex-face
contacts serially in a fixed order. On the GPU it needs: a uniform-grid
hash rebuilt per window (counting sort, prefix sum), vertex-triangle
candidate lists, and either colouring the contacts each window or a Jacobi
pass with atomics. It is the next slice; `GpuCloth::new` refuses a cloth
with `self_collision` on (`GpuError::Unsupported`), and the command API
runs it on the CPU (`cpu (no gpu path)`).

**Stiff cloth.** Shape matching (`shape_stiffness`, a `twill` or `felt`
preset, a region's `shape_stiffness`), `solver_iterations` above 1,
`chebyshev_rho` and `bend_links` have no GPU kernels yet: `GpuCloth::new`
refuses them (`GpuError::Unsupported`) and `cloth_simulate` runs the call
on the CPU with a warning (`cpu (no gpu path)`), the same bits as
`backend: "cpu"`.

**Determinism.** The CPU gives the same result on every run and thread
count of the same build; between platforms (x86-64, wasm32, ARM) the last
bits can differ. The GPU is not the same bits as the CPU: stretch is coloured
(different order), GPUs fuse multiply-adds and their `atan2`/`sqrt` differ
in the last bits. On one device and driver the GPU path is repeatable (no
atomics, no races), but across devices it is not. So pinned hashes, the
determinism tests and the bench's reference results always force the CPU
(`backend: cpu`, the default).

## 3. Transfer per frame

Every frame (included in the timings):

- up: the frame uniform (48 B); for moving colliders their snapshots per
  window plus the bound pins' positions per substep. Measured on the cap
  scene (head form of 2,976 triangles plus a 12-triangle bill, 8 windows
  per frame): 4.32 MB per frame, whatever the cloth's size. Nothing for
  static colliders after the first frame;
- down: positions and velocities, 32 B per vertex (measured 67,712 B for
  2,116 vertices; 10k vertices: 320 KB),
  so the CPU-side sim keeps speeds, rest detection and the report, and the
  CPU can take over if the GPU fails.

For rendering in the browser the readback can go: three.js's
WebGPURenderer can draw from the same GPUBuffer (positions are vec4 in the
state buffer, normals one extra pass). Rest detection then needs a small
reduction on the GPU. Planned with the wasm slice.

## 4. Backend choice and fallback

`meshforge::gpu::Backend`: `cpu`, `gpu` or `auto`.

- `cpu`: always the CPU, the deterministic path. The default for now (it
  becomes `auto` once a GPU path ships with a measured threshold); tests
  and pinned hashes force it.
- `gpu`: the GPU on any adapter, software ones included (lavapipe runs the
  correctness tests here); the CPU only without an adapter or a GPU path.
- `auto`: the GPU only when all hold: the op (this case of it) has a GPU
  path; the adapter is real hardware, not a software rasteriser (Mesa
  llvmpipe/lavapipe, softpipe, SwiftShader, WARP, or any adapter of type
  `Cpu`); and the job is at or above the size where the GPU measured faster
  with transfer counted (`ops::cloth::gpu::AUTO_MIN_FREE`, free vertices).
  The threshold is `None` until measured on a real GPU, so `auto` stays on
  the CPU until then.

The adapter is requested once per process and cached
(`gpu::shared_device`, failures too); a device that failed is dropped from
the cache and the next call requests a new one. With several adapters real
hardware wins (discrete, then integrated), software last. No surface or
window is ever made: compute only, headless.

What a GPU failure does in `cloth_simulate` (native; tested with injected
faults in `command::tests_cloth` and `ops::cloth::gpu::tests`): the call
does not fail, the CPU runs the cloth, the reply's `cloth.backend` says
`cpu (gpu failed)` (`cpu (gpu failed: device)` if no device could be
opened) and `warnings` says where and why. Covered:

- no device on the adapter (request_device fails). The failure is cached
  for the process (the probe is paid once), so every later `auto` or `gpu`
  call answers `cpu (gpu failed: device)` with the same warning, each time;
- building fails: validation, out of memory or internal errors (error
  scopes for all three), a collider BVH deeper than the shader's 63-level
  traversal stack, or an error outside any scope;
- a frame fails: the same errors in the frame, an error outside any scope
  (wgpu's default handler would panic: meshforge installs its own, which
  counts it on the device; the next call gets a new shared device), the
  device lost, collider data above the storage binding limit (128 MiB by
  default: moving colliders of about 100k triangles at 8 contact windows a
  frame), or positions read back that are non-finite or, for a free vertex,
  past `MAX_COORDINATE` (what the CPU would call unstable). The CPU carries on from the last good frame; a
  moving frame already begun on the GPU is finished on the CPU from the
  same state (no second start of the collider motion).

Errors outside a scope carry no owner: with several sims on one device
(the `GpuCloth` API), such an error stops each sim whose setup or frame was
running when it came (and every sim once the device is lost), not the
others; when sims on several threads overlap, all of those fall back.
In the browser that attribution is best effort: uncaptured errors and the
device loss arrive asynchronously (as events), so one may land after the
frame that caused it and stop the next frame, or another sim's.
After a `StepError::Gpu` the recovery is `GpuCloth::resume_on_cpu` (it also
finishes a moving frame the GPU began; calling it again returns the same
state). That `GpuCloth` runs no GPU frame again (its GPU state holds the
rejected frame), and `into_sim` is refused while a begun frame is pending.

Not covered: a driver that crashes the process or hangs inside a call.
Errors that are the caller's (bad arguments, a cloth that blows up on the
CPU too) are still errors.

Replies: `cloth_simulate` takes `backend` (builds with `gpu`) and its
`cloth.backend` says what ran and why: `gpu`, `cpu`, `cpu (no adapter)`,
`cpu (software adapter)`, `cpu (below size)`, `cpu (no gpu path)`,
`cpu (gpu failed)`, `cpu (gpu failed: device)`. Without the feature neither field exists, so replies,
hashes and the wasm builds are unchanged.

In the browser the same rules apply: no `navigator.gpu` (or no adapter)
means the CPU. The command API is synchronous, and WebGPU is not (mapping
a buffer needs the event loop), so in wasm the GPU path is the async
`GpuCloth` API, not `cloth_simulate`, which answers `cpu (no gpu path)`
there.

## 5. Accuracy

Same metrics as the CPU bench, GPU against CPU on the same scene:
strain p95 and max (mesh edges against rest length), penetrations into the
colliders (count, deepest), crossings (self-intersecting face pairs of the
cloth, `ops::self_intersections`), pin drift, and the shape against the CPU
result (largest and mean vertex distance, a stricter measure than the
Hausdorff distance for the same topology). Bit identity is not expected;
the gate is "no worse than the CPU" on the quality metrics and a shape
difference of the size the CPU's own result moves for a 1 µm nudge of its
start (the `cpu_jitter_1um` row: cloth is chaotic, so that is the floor).

Measured on Luzz with Mesa lavapipe (llvmpipe, LLVM 20.1.2, software
Vulkan: correct, never used for timing), `gpu-cloth compare --frames 60
--mode one` at the branch head. Scene (`gpu_scene.rs`): a 0.3 m square
cloth, its centre patch (9 to 25 pins) bound to a plain ellipsoid head form
that turns ±29° and nods ±9°, a rigid bill (a thin box) in front of the
forehead moving with it; 32 substeps at 30 fps, default cotton. Shape
columns: distance to the CPU result (vertex to vertex, then the surface
Hausdorff distance and mean surface distance, both ways).

| 625 vertices | p95 strain | max strain | pen. | crossings | pin drift | vertex max / mean (mm) | Hausdorff / mean (mm) |
|---|---|---|---|---|---|---|---|
| CPU (8 iterations) | 0.0102 | 0.0533 | 0 | 0 | 0 | | |
| CPU, start nudged 1 µm | 0.0102 | 0.0533 | 0 | 0 | 0 | 0.01 / 0.00 | 0.01 / 0.00 |
| CPU, 6 iterations | 0.0115 | 0.0514 | 0 | 0 | 0 | 5.61 / 1.29 | 5.30 / 0.90 |
| CPU, 16 iterations | 0.0086 | 0.0550 | 0 | 0 | 0 | 9.70 / 2.27 | 8.45 / 1.98 |
| GPU, 8 iterations | 0.0122 | 0.0514 | 0 | 0 | 0 | 6.70 / 1.27 | 6.40 / 1.04 |
| **GPU, 12 (default)** | 0.0084 | 0.0293 | 0 | 0 | 0 | 67.39 / 30.57 | 59.62 / 12.60 |

| 2,116 vertices | p95 strain | max strain | pen. | crossings | pin drift | vertex max / mean (mm) | Hausdorff / mean (mm) |
|---|---|---|---|---|---|---|---|
| CPU (8 iterations) | 0.0203 | 0.0688 | 0 | 0 | 0 | | |
| CPU, start nudged 1 µm | 0.0203 | 0.0688 | 0 | 0 | 0 | 0.01 / 0.00 | 0.01 / 0.00 |
| CPU, 6 iterations | 0.0221 | 0.0576 | 0 | 0 | 0 | 6.19 / 1.53 | 5.03 / 0.80 |
| CPU, 16 iterations | 0.0163 | 0.0675 | 0 | 0 | 0 | 10.10 / 2.12 | 9.54 / 1.45 |
| GPU, 8 iterations | 0.0226 | 0.0787 | 0 | 0 | 0 | 8.76 / 2.47 | 6.48 / 1.24 |
| GPU, 10 iterations | 0.0208 | 0.0772 | 0 | 0 | 0 | 7.24 / 2.27 | 5.39 / 0.98 |
| **GPU, 12 (default)** | 0.0197 | 0.0786 | 0 | 0 | 0 | 6.42 / 1.92 | 5.50 / 0.95 |

The 625-vertex cap is bistable. Its 9 pins hold it loosely, and the
drape settles in one of two places: the CPU at 6, 8 and 16 iterations and
the GPU at 8 and 9 settle in one (centroid z 8.4 to 9.1 mm), the GPU at 10
to 16 in the other (centroid z 5.4 to 5.6 mm, 1.5 mm to the side: the
drape turned a few degrees about the pins). Strain, contacts (140 head and
15 to 17 bill vertices on both), penetrations and crossings are the same
in both; only the shape columns jump. The 2,116-vertex cap (25 pins) has
one state and is what the tests and the shape gates use.

Reading:

- No penetrations, no crossings, bound pins exact, on every row.
- Shape: the GPU result is as far from the CPU's as the CPU's own result
  at 6 or 16 stretch iterations (equally valid settings): within the
  solver's own spread, not beyond it. The 1 µm nudge moves the CPU by
  0.01 mm, so the difference is the solver order, not noise.
- Strain: with the same 8 iterations, coloured stretch is about as
  converged as the CPU's ordered sweeps at 6 (p95 +10 to 20 % over the
  CPU at 8). At the default 12 (1.5x) p95 strain is at or below the CPU's
  on both sizes.
- A sheet hung from two corners with no colliders (`gpu_hanging_sheet`,
  625 vertices, 72 frames): GPU 0.72 mm from the CPU at worst, the CPU at
  16 iterations 1.00 mm from the CPU at 8; p95 strain 0.0029 against
  0.0031.
- A free sheet dropped on a static ball (`gpu_static_sphere_drape`, no
  pins): identical in free fall (0.000 mm after 3 frames), then the folds
  form differently at impact: surface distance mean 6.7 mm (Hausdorff
  38.8 mm) against the CPU's own 6/12-iteration spread of 5.2/3.6 mm
  (40.5/36.0 mm), strain p95 0.0055 against 0.0061, no penetrations. Unpinned impacts are where coloured stretch
  differs most.

The test `crates/meshforge/tests/cloth_gpu.rs` holds these as gates (the
2,116-vertex cap, 30 frames, both GPU modes, plus the static drape and the
hanging sheet): strain p95 at
most 1.25x the CPU's (+0.002), max strain 1.5x (+0.01), penetrations and
crossings at most the CPU's +2, pins within 0.1 mm, surface distance mean
at most 1.5x the CPU's 6-iteration spread (+0.5 mm) and Hausdorff at most
3x (+2 mm); both GPU modes within 0.1 mm of each other.

## 6. Timing

Pending: the timed run on the Mac's Apple GPU (Metal) through macq, in
its GPU night window (build: `cargo build --release -p meshforge-bench
--features gpu --bin gpu-cloth`; run: `scripts/gpu-cloth-mac.sh time
<out>`). About 2k, 5k, 10k and 40k vertices, 32 substeps, transfer
included; CPU on 1 and 4 threads and the GPU in both modes run interleaved
in one process (3 rounds, rotated order; median over rounds of each run's
median frame time), so CPU and GPU see the same machine. The usual "abort
if the 1-minute load is above 1" is off on the Mac, whose night load is 6
to 11 from an open browser: the numbers are taken under that load,
against the usual rule for timing runs, and say so. The load and the GPU's
busy figure are recorded at the start and the end, and every GPU number
carries the label "browser GPU helper active". Lavapipe is never used for timing.

## 6b. Browser check

Headless Chromium (Playwright's build 1223, `chrome-linux64`) on Luzz,
page served from `http://127.0.0.1` (WebGPU needs a secure context;
`about:blank` and `data:` URLs have no `navigator.gpu`), flags
`--enable-unsafe-webgpu` (with or without `--enable-features=Vulkan`):
`navigator.gpu` is there, `requestAdapter()` gives SwiftShader
(`vendor: google`, `architecture: swiftshader`, `isFallbackAdapter: true`,
256 invocations per workgroup, 10 storage buffers per stage; the cloth
shader needs 256 and 4), and a compute dispatch with a readback works. So
headless Chromium can run the GPU cloth's correctness and smoke tests.

### In the browser: the "gpu" cloth backend

The `cloth-gpu` wasm build (`scripts/build-wasm.sh cloth-gpu`: `cloth-only`
plus the wasm crate's `gpu` feature; 801,189 bytes, 314,718 gzipped,
against 618,683 and 248,535 for `cloth-only`: both from one gate build at
a3e96dc3, without wasm-opt, so both shrink when it runs) adds `GpuClothEngine` and `gpu_cloth_choice`.
`web/runtime/meshforge-cloth-gpu.js` registers them as the runtime's "gpu"
cloth backend (`registerGpuCloth(meshforge)`), so a page keeps the
streaming cloth API (`meshforge.cloth({..., backend})`, `setColliderTransform`,
`await cloth.step(1)`, `cloth.positions` / `cloth.normals` as
`Float32Array` views over wasm memory). How it chooses:

- no `navigator.gpu` or no adapter: CPU, reason `cpu (no adapter)`;
  `backend: "gpu"` throws `backend_unavailable` with that reason;
- a software adapter: wgpu 29 maps a browser adapter to an empty name and
  `DeviceType::Other`, so the page decides from JS
  (`adapter.info.isFallbackAdapter`, or SwiftShader / llvmpipe / WARP by
  name) and passes it to `gpu_cloth_choice`: `auto` keeps the CPU
  (`cpu (software adapter)`), `gpu` runs on it (tests);
- `auto` also keeps the CPU below the measured size threshold (free
  vertices, as native; none yet: §6) and for self-collision (no GPU path);
- a GPU failure at setup: `auto` falls back to the CPU, `gpu` throws;
- a GPU failure mid-run (an error, a lost device, a non-finite or
  out-of-range result): `GpuClothEngine` hands the cloth to the CPU
  (`GpuCloth::resume_on_cpu`: from the last good frame, a frame the GPU
  began finished there), the step resolves, and the CPU runs every later
  step. `cloth.backend` (read live) and `report().backend` then say
  `cpu (gpu failed)`, `report().gpu_failure` where and why
  (`frame N: ...`), and `cloth.fallback` gains an entry
  `{backend: "gpu", reason, midRun: true}`. Poses queued meanwhile still
  apply. A cloth that fails on the CPU too still rejects; if the CPU cannot
  even finish the frame the GPU began, the cloth stays at its last good
  frame, `report().dead` says why, and every later step and pose setter
  throws `op_failed` with it (a pose queued before then is dropped: the
  next step rejects with the same error, not `pose_refused`). The headless
  check injects both GPU failures (the device destroyed after a frame, a
  readback rejected) by wrapping WebGPU in an init script. The dead state
  is tested natively (`a_failed_resume_leaves_the_frame_pending`: the
  recovery itself failing) and in the runtime with a stand-in engine; no
  test yet drives the browser engine itself into it (the fault that makes
  the CPU recovery fail exists only in the core crate's unit tests).

While a GPU step runs, `positions`, `normals`, `frame` and `memoryBytes()`
give the last finished frame (as on the CPU between steps;
`memoryBytes()` counts the one CPU-side copy of the solver and the frame's
vertex buffers), and
`report()` the last report computed, or throws `busy` if there is none
yet. `free()` during a step stops it before its next frame (it rejects
with `freed`). In `auto`, the reason the GPU was passed over is in
`cloth.fallback` (the factory throws it).

`lastGpuClothChoice()` returns `{backend, reason, adapter}` of the last
choice. Each frame runs on the GPU and reads positions and velocities back
into wasm memory (the "readback per frame" of v1); the normals are computed
on the CPU after each step.

Check (`node web/test/cloth-gpu-headless.mjs`, headless Chromium 141 with
`--enable-unsafe-webgpu`, SwiftShader; the demo's T-shirt pinned to the
turning dress form, 30 frames, 16 substeps): forced `gpu` against `cpu`:

| shirt | p95 strain gpu / cpu (cpu 6 it.) | max strain gpu / cpu | penetrations | pin drift | gpu-cpu mean / max (mm) | cpu 6 vs 8 it. mean / max (mm) |
|---|---|---|---|---|---|---|
| 1,500 vertices | 0.0119 / 0.0127 (0.0151) | 0.083 / 0.155 | 0 / 0 | 0 | 8.28 / 35.9 | 6.32 / 40.3 |
| 3,000 vertices | 0.0186 / 0.0179 (0.0222) | 0.224 / 0.258 | 0 / 0 | 0 | 8.60 / 136.3 | 8.56 / 156.3 |

The CPU's spread in the check is the larger of its 6- and 12-iteration
results against 8 (the GPU runs 12): on a coarse 800-vertex shirt after 10
frames the GPU is 6.6 / 73.9 mm (mean / max) from the CPU at 8 iterations,
the CPU at 12 is 7.2 / 68.3 mm from it, and the GPU is 4.0 / 27.8 mm from
the CPU at 12.

`auto` on SwiftShader ran the CPU (`cpu (software adapter)`); with
`navigator.gpu` removed, `auto` ran the CPU (`cpu (no adapter)`) and `gpu`
threw `backend_unavailable`. SwiftShader frame times (about 460 and 720 ms
against the CPU's 24 and 40 ms) are not timing.

## 7. Next

In order (each a reviewed slice):

1. **Timing on a real GPU** (Apple GPU, Metal, via macq; §6), then set
   `AUTO_MIN_FREE` and `ONE_GROUP_MAX_FREE` from it. Until then `auto`
   stays on the CPU.
2. **Browser**: done (§6b); next there, the `cloth-gpu` build in the
   Partii release and npm package once the threshold is known.
3. **Less transfer**: rigid colliders (a mannequin moved as one piece, a
   hat on a head) as a transform per window instead of a 0.5 MB snapshot;
   deforming colliders as vertex positions with the normals and BVH refit
   done on the GPU. Keep positions on the GPU for three.js (WebGPURenderer
   reading the same buffer; normals in one more pass) and reduce speeds on
   the GPU, so a frame reads nothing back.
4. **Self-collision** on the GPU (spatial hash, candidate lists, coloured
   or Jacobi contact): needed for shirts that fold on themselves.
5. **Shirt-class scenes** (5 to 20k vertices, bound at the shoulders and
   collar to a moving mannequin) in the bench and the tests.

Licences: wgpu and its dependencies are MIT OR Apache-2.0 apart from a
few permissive transitive ones that come only with the `gpu` feature:
`foldhash` (Zlib), `hexf-parse` (CC0-1.0, via naga), `libloading` (ISC,
the Vulkan loader), `termcolor` (Unlicense OR MIT), the `objc2` crates
(Zlib OR Apache-2.0 OR MIT). Nothing is vendored, so NOTICE is unchanged.
