# meshforge-wasm

wasm-bindgen bindings for meshforge. JavaScript gets the same JSON command API
as native Rust (`docs/command-api.md`) plus a JSON-free fast path for
previews.

```js
import init, { Session } from './pkg/meshforge_wasm.js';
await init();                       // node: initSync({ module: bytes })
const s = new Session();
const reply = JSON.parse(s.apply_json('{"op":"create_primitive","kind":"cube","name":"box"}'));

const b = s.mesh_buffers('box', true);   // undefined if no such object
const positions = b.positions();         // Float32Array, xyz per render vertex
const normals = b.normals();             // Float32Array
const uvs = b.uvs();                     // Float32Array or undefined
const indices = b.indices();             // Uint32Array (0..n in flat mode)
const triFaces = b.tri_faces();          // Uint32Array, face id per triangle
b.free();
s.selection('box');                      // Uint32Array of selected ids
s.selection_domain('box');               // "faces" | "vertices"
s.selected_vertex_positions('box');      // Float32Array
s.object_names();                        // string[]
```

`mesh_buffers(object, flat)`: `flat = true` gives one render vertex per
triangle corner with face normals and UVs (faceted look, exact per-face
colours); `flat = false` gives one render vertex per mesh vertex with smooth
normals and no UVs. Each `MeshBuffers` getter moves its array out, so read
each once.

Indexed render data with export-quality normals (vertices split at hard
edges and UV seams, as `export_glb` writes them), grouped by material:

```js
const s = Session.with_limits(50000, 0);         // max_faces, max_total_faces (0 = default)
const d = s.render_data('box', 'auto', 30, false); // normals auto|flat|smooth|keep, angle, cage
d.positions(); d.normals(); d.uvs(); d.indices(); d.tri_faces();
d.groups();                                      // Uint32Array: start, count, material per group
JSON.parse(d.materials_json());                  // [{name, color, metallic, roughness}]
ops_schema_json();                               // the command schema
```

### Lean modelling build

Run `scripts/build-wasm.sh core` and import from `web/pkg-core/meshforge_core.js`
in the example above. This opt-in build keeps sessions, preview buffers,
primitives, bevel, subdivision, modifiers, built-in text and GLB I/O.
It omits the optional Boolean, UV unwrap, skin weight, decimation, TTF,
baking, PNG and texture generation features and the streaming cloth bindings.
Parse `ops_schema_json()` and check `unavailable_ops` for disabled commands
and their required features. Use the default full package for the complete
runtime API.

Games should use the wrapper in `web/runtime/meshforge.js` instead
(`docs/partii-runtime.md`).

## Weights (glb in, glb out)

In the full build and the small `weights-only` build:

```js
import init, { auto_weights_glb, transfer_weights_glb, decimate_glb, build_info } from './pkg-weights/meshforge_weights.js';
await init();
build_info();                                        // "0.1.0 weights,gltf"

// Skin every mesh in body.glb to the skeleton of rig.glb (or pass an empty
// Uint8Array to use body.glb's own skin). Options: {"skin": 0}.
const r = auto_weights_glb(bodyBytes, rigBytes, '');
if (!r.ok()) console.error(JSON.parse(r.report_json()).error);   // {code, message, hint}
const skinned = r.glb();                             // Uint8Array, read once
r.free();

// Body weights onto a garment. Options: {"exclude_joints": ["hair"]} (name prefixes).
const t = transfer_weights_glb(skinned, garmentBytes, '');
const garment = t.glb();

// weights-lod and full builds only: LOD tiers, weights kept.
// Options: exactly one of {"ratio":0.5}, {"triangles":5000}, {"error":0.001}; "lock_boundary".
const lod1 = decimate_glb(skinned, '{"ratio":0.5}').glb();
```

Each call returns a `GlbResult`: `ok()`, `report_json()` (`{"ok":true,...}`
with per-object stats, or `{"ok":false,"error":{"code","message","hint"}}`)
and `glb()`.

## Cargo features

Mirror meshforge's (see `crates/meshforge/README.md`): `command`, `weights`,
`decimate`, `uv`, `boolean`, `bevel`, `modifiers`, `gltf`; `full` (default)
is all of them plus `cloth`; `weights-only` = `weights`; `weights-lod` =
`weights` + `decimate`; `cloth-only` = `cloth` (the streaming `ClothEngine`,
see web/cloth/README.md). `threads` (experimental, nightly only) adds
rayon on Web Workers to the cloth solver through wasm-bindgen-rayon.
`gpu` (experimental, off by default) adds `GpuClothEngine`: the cloth on
WebGPU through wgpu, registered as the "gpu" cloth backend by
web/runtime/meshforge-cloth-gpu.js (docs/gpu-cloth.md).

## Build

```sh
scripts/build-wasm.sh            # full, weights, lod and cloth, then a size table
scripts/build-wasm.sh full       # web/pkg/meshforge_wasm.js + meshforge_wasm_bg.wasm
scripts/build-wasm.sh weights    # web/pkg-weights/meshforge_weights.js + _bg.wasm
scripts/build-wasm.sh lod        # web/pkg-weights-lod/meshforge_weights_lod.js + _bg.wasm
scripts/build-wasm.sh cloth      # web/pkg-cloth/meshforge_cloth.js + _bg.wasm (opt-level 3)
scripts/build-wasm.sh cloth-threads  # web/pkg-cloth-threads/... (nightly + rust-src)
scripts/build-wasm.sh cloth-gpu      # web/pkg-cloth-gpu/... (cloth + gpu; experimental)
node --test web/test/*.test.mjs  # uses the full build
```

The script checks that the wasm-bindgen CLI matches the crate (pinned to
`=0.2.122`), builds with the `release-wasm` profile (opt-level z, LTO,
panic=abort; the weights builds use copies of it, `release-wasm-weights` and
`release-wasm-lod`, so the caches stay apart; these two link the cdylib only,
which enables fat LTO, the others the rlib too), runs `wasm-bindgen --target
web`. The files are used as they come out of it; no optimiser runs after it.
The script sets the compiler's flags itself (`scripts/release-env.sh`), and cargo
takes them from one place only: `rustflags` in a cargo config file do not apply
to these builds, those in `RUSTFLAGS` or `CARGO_ENCODED_RUSTFLAGS` do.

## Size

The release check allows the full build 7,450,000 bytes (`MAX_WASM_BYTES` in
`scripts/release-check.sh`). In 0.7.1 it was 7,658,406 bytes (2,404,129
gzipped), weights-only 796,123 (309,701); the sizes of a release are in its notes
on GitHub.

The split by feature below was measured on 2026-11-27 (0.1.x, M-series Mac, rustc
1.98, wasm-bindgen 0.2.122, Binaryen 125), after `wasm-opt -Oz`, which builds no longer use:

| build | features | bytes | gzip -9 |
|---|---|---|---|
| full | everything | 1,540,076 | 591,021 |
| weights-only | mesh core, glTF, auto/transfer weights | 654,600 | 262,344 |
| weights-lod | weights-only + decimate | 715,921 | 288,449 |

What each feature costs in the full build (full minus that feature, gzip -9):
`command` (with the bevel and modifiers it needs) 304 KB, `weights` 70 KB,
`uv` 42 KB, `boolean` 35 KB, `decimate` 23 KB. In the weights builds,
`decimate` costs 26 KB gzip. By `twiggy` on the pre-wasm-opt binaries (name
section excluded): in the full build the command layer is the largest piece
(`command` 257 KB, of which the serde-derived `command::types` is 153 KB, plus
`serde_json` 144 KB: about 23 % of 1.78 MB); in the weights-only build it is
faer + gemm + pulp (the sparse Cholesky, 195 KB, about 25 % of 0.79 MB), then
`io::gltf` (45 KB), `weights::heat` (31 KB) and `weights::transfer` (19 KB).

History: 0.1.0 (no weights bindings) was 214 KB gzip; by 2026-11-27 the
same feature set plus booleans, UV, bevel/modifiers and the new ops was
492 KB.
