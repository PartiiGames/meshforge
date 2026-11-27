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

## Build

```sh
scripts/build-wasm.sh    # -> web/pkg/meshforge_wasm.js + meshforge_wasm_bg.wasm
node --test web/test/*.test.mjs
```

The script checks that the wasm-bindgen CLI matches the crate (pinned to
`=0.2.122`), builds with the `release-wasm` profile (opt-level z, LTO,
panic=abort), runs `wasm-bindgen --target web`, then `wasm-opt -Oz` when it
is on PATH.

## Size

Measured 2026-11-27 (rustc stable, wasm-bindgen 0.2.122, Binaryen 125),
including the command API, glTF/OBJ import/export, the meshopt decoder,
the edit ops (v0.1.0 adds them plus the faer-based solver used by weights):

| stage | bytes |
|---|---|
| after wasm-bindgen | 1,190,746 |
| after wasm-opt -Oz (shipped) | 541,578 |
| shipped, gzip -9 | 214,196 |
