# meshforge in Partii games (runtime)

For Lindii and other agents writing Partii games. meshforge is a modelling
kernel (Rust compiled to wasm, CPU only, MIT OR Apache-2.0). In a game it
builds and edits meshes while the game runs and hands them to three.js.

Every `js` block on this page runs, in order, in a headless Chromium test
(`node web/runtime/test/jam-headless.mjs`), as one module.

## Runtime or CLI?

* **Runtime (this page):** geometry that changes while someone plays:
  building toys, level editors, procedural props, cutting holes, painting,
  LODs, re-skinning a character's outfit in the browser.
* **CLI (`meshforge apply`, docs/cli.md):** props you can make once, offline.
  Ship the .glb and load it with three's GLTFLoader. That costs players no
  wasm download and no start-up time.

## Import and init

Partii's import map gives games the bare specifier `"meshforge"` (a
versioned, immutable URL on the shared origin; the .wasm sits next to it).

```js
import * as THREE from "three";
import meshforge from "meshforge";

const info = await meshforge.init(); // fetches and compiles the .wasm once; safe to call again
console.log(info.version, info.initMs);
```

The import-map entry for local testing (see `examples/partii-jam/index.html`):

```text
"meshforge": "https://api.partii.games/_partii/meshforge/0.2.0-rc.1/meshforge.js"
```

## Sessions and commands

A session holds named objects. `s.apply(command)` runs one command (or an
array of commands) and returns the reply. **It never throws on a bad
command:** check `ok`. A failed command changes nothing. The full command
list is in `docs/command-api.md`; `meshforge.schema()` returns it as JSON,
and `meshforge.d.ts` types every command.

```js
const s = meshforge.session({ maxFaces: 50000 });
const r = s.apply({ op: "create_primitive", kind: "cube", name: "crate", size: 1 });
if (!r.ok) throw new Error(r.error.message);
console.log(r.result.counts); // {vertices: 8, edges: 12, faces: 6}
```

## The 10 commands you will use most

Y is up. `select` names geometry by direction or region, and then edit
commands act on the selection, so you rarely need face ids.

```js
// 1. create_primitive: cube, grid, uv_sphere, cylinder, cone, torus, capsule
s.apply({ op: "create_primitive", kind: "cylinder", name: "post", radius: 0.1, height: 1, segments: 16 });

// 2. select + 3. extrude: pull the crate's top up into a lid
s.apply({ op: "select", object: "crate", select: { faces_facing: [0, 1, 0] } });
s.apply({ op: "extrude", object: "crate", distance: 0.1 });

// 4. transform: moves the selection (or the whole object with target "object")
s.apply({ op: "transform", object: "post", target: "object", translate: [1, 0, 0] });

// 5. inset: a panel on the front face
s.apply({ op: "select", object: "crate", select: { faces_facing: [0, 0, 1] } });
s.apply({ op: "inset", object: "crate", thickness: 0.1, depth: -0.03 });

// 6. bevel: round the crate's hard edges
s.apply({ op: "bevel", object: "crate", select: { sharper_than_deg: 60 }, width: 0.03, segments: 2 });

// 7. boolean: drill a hole (both objects must be closed)
s.apply([
  { op: "create_primitive", kind: "cylinder", name: "drill", radius: 0.15, height: 3, segments: 24 },
  { op: "transform", object: "drill", target: "object", rotate_deg: [90, 0, 0] },
  { op: "boolean", object: "crate", with: "drill", mode: "difference" },
  { op: "delete_object", object: "drill" },
]);

// 8. set_material: colours are linear RGB(A), 0..1
s.apply({ op: "set_material", object: "crate", name: "wood", color: [0.55, 0.38, 0.2], roughness: 0.8 });
s.apply({ op: "set_material", object: "post", name: "metal", color: [0.6, 0.6, 0.65], metallic: 1, roughness: 0.3 });

// 9. add_modifier: non-destructive (subdivide, array, mirror, bevel, solidify, ...)
s.apply({ op: "add_modifier", object: "post", modifier: { type: "array", count: 4, offset: [0.3, 0, 0] } });

// 10. undo / redo: every geometry command is undoable
s.apply({ op: "create_primitive", kind: "torus", name: "oops" });
s.undo();
console.log(s.objects()); // ["crate", "post"]
```

Other handy ones: `duplicate`, `join`, `mirror`, `subdivide`, `uv_unwrap`,
`decimate`, `query` (counts, bbox, faces, validate), `export_glb`.

## Show it in three.js

`meshData` returns indexed triangles with the same normals as a glb export
(hard edges over `angleDeg` stay sharp), grouped by material, modifiers
applied. `toThree` turns that into a `THREE.Mesh` with one
`MeshStandardMaterial` per group. meshforge does not import three: pass
yours in.

```js
const scene = new THREE.Scene();
let crateMesh = meshforge.toThree(THREE, s.meshData("crate"));
scene.add(crateMesh);

// After more edits, update the same mesh in place (old geometry and materials are disposed):
s.apply({ op: "select", object: "crate", select: { faces_facing: [0, 1, 0] } });
s.apply({ op: "extrude", object: "crate", distance: 0.05 });
meshforge.toThree(THREE, s.meshData("crate"), { mesh: crateMesh });
```

**Picking a face:** a raycast hit's `faceIndex` is a triangle;
`mesh.userData.triFaces[faceIndex]` is the meshforge face id to pass to
`faces: [id]`. With modifiers on, pick on `s.meshData(name, { cage: true })`
so the ids match the editable mesh.

```js
const ray = new THREE.Raycaster(new THREE.Vector3(0, 5, 0), new THREE.Vector3(0, -1, 0));
crateMesh.updateMatrixWorld();
const hit = ray.intersectObject(crateMesh)[0];
const faceId = crateMesh.userData.triFaces[hit.faceIndex];
s.apply({ op: "extrude", object: "crate", faces: [faceId], distance: 0.05 });
```

## Heavy work in a Worker

Booleans on big meshes, bevels, decimate and auto-weights can take longer
than a frame. `meshforge.worker()` runs the same API in a module Worker;
every method returns a Promise (`meshforge.createWorker()` is the same
call). Write `await` everywhere and the same code
works on both (awaiting a plain value is fine).

```js
const mf = await meshforge.worker();
const ws = await mf.session();
await ws.apply([
  { op: "create_primitive", kind: "uv_sphere", name: "ball", segments: 64, rings: 32 },
  { op: "create_primitive", kind: "cube", name: "cutter", size: 1 },
  { op: "transform", object: "cutter", target: "object", translate: [0.6, 0.6, 0] },
  { op: "boolean", object: "ball", with: "cutter", mode: "difference" },
]);
const ballMesh = meshforge.toThree(THREE, await ws.meshData("ball"));
scene.add(ballMesh);
const glb = await ws.exportGlb("ball"); // Uint8Array, e.g. to save
mf.terminate();
```

The worker works when meshforge is served from another origin (Partii's
shared origin): browsers refuse a cross-origin worker URL, so it starts as a
same-origin `blob:` module that imports the worker script by its absolute
URL (CORS) and gets the absolute wasm URL in a message. If a page's CSP
blocks `blob:` workers, use the main-thread API.

## Budgets

Each session caps faces per object (`maxFaces`, default 200000) and for all
objects together (`maxTotalFaces`, default 1000000). A command that would go
over fails **before** allocating anything, with `budget_exceeded`, and
changes nothing. Pick budgets that fit your game; lower is safer on phones.

```js
const small = meshforge.session({ maxFaces: 2000 });
const b = small.apply({ op: "create_primitive", kind: "uv_sphere", name: "huge", segments: 256, rings: 128 });
console.log(b.ok, b.error.code, b.error.limit, b.error.hint); // false "budget_exceeded" 2000 "lower segments/rings"
console.log(small.limits()); // {maxFaces: 2000, maxTotalFaces: 1000000, totalFaces: 0}
```

## Errors

Failed replies carry `error.code` (see `ErrorCode` in meshforge.d.ts),
`message` (what is wrong and what to do), and, when they apply, `field` (the
argument at fault), `range` and `hint`. Fix the argument and try again;
nothing changed. For a batch, `failed_index` says which command failed and
the ones before it stayed applied.

```js
const e = s.apply({ op: "extrude", object: "crate", faces: [9999], distance: 0.1 });
console.log(e.ok, e.error.code, e.error.message);

const batch = s.apply([
  { op: "create_primitive", kind: "cube", name: "a" },
  { op: "extrude", object: "nope", distance: 1 },
]);
console.log(batch.failed_index, batch.error.code); // 1 "unknown_object"
```

Calls that return data instead of a reply throw `MeshforgeError` (with
`code` and `error`): `exportGlb` on a bad name, `meshData` with a bad
option, and anything before `init()`.

```js
try {
  s.exportGlb("nope");
} catch (err) {
  console.log(err instanceof meshforge.MeshforgeError, err.code); // true "unknown_object"
}
```

## Performance

Measured 2026-11-27 in headless Chromium 141 (Playwright 1.56, SwiftShader)
on Sterling's Mac (Apple silicon), meshforge 0.2.0-rc.1 served
cross-origin from a local server; `node web/runtime/test/jam-headless.mjs`
prints these `PERF` lines; ranges are two runs. Over a real network, add
the download.

| what | number |
|---|---|
| download, full build | `meshforge_bg.wasm` 1.73 MB raw, 664 KB gzip; JS 44 KB raw, 10 KB gzip |
| download, weights-only build | `meshforge-weights_bg.wasm` 672 KB raw, 269 KB gzip |
| `import` + `init()`, cold cache, localhost | 8-16 ms (`init()` itself 5-10 ms) |
| `s.apply()`, 1000 cubes, create + transform, one call each | 28,000-39,000 commands/s |
| same, 1000 transforms in one `apply([...])` batch | 36,000-72,000 commands/s |
| `meshData` 50k-triangle sphere, `normals: "auto"` / `"smooth"` | 25-41 ms / 15-20 ms |
| `toThree` of that | 1-6 ms |
| `exportGlb` of that | 37-54 ms (1.1 MB) |
| worker: sphere (64x32) minus cube, boolean incl. create | 10-12 ms |
| worker: decimate the 50k glb to 25% | 244-380 ms; main thread meanwhile: worst frame gap 21-23 ms |

Tips: batch commands in one `apply([...])` call; call `meshData` once per
frame at most, only for objects in `changed_objects`; reuse the mesh with
`toThree(THREE, data, { mesh })`; keep budgets low; `s.free()` sessions you
are done with.

## Characters: the weights-only build

For skinning (no modelling), import `meshforge-weights.js`, about a third
of the full download. Same API; `session()` throws `not_in_build`. Weights
calls take glb bytes and return `{ok, ..., glb}` (the skinned glb), or
`{ok: false, error}`. The full build has these calls too.

```js
import weights from "meshforge-weights";

await weights.init();
// bodyGlb: the mesh to skin; rigGlb: any glb with a skin (its skeleton is used).
const skinned = weights.autoWeights(bodyGlb, rigGlb);
console.log(skinned.ok, skinned.joints, skinned.glb.length);
// Copy a body's weights onto a garment or prop worn with it:
const worn = weights.transferWeights(skinned.glb, garmentGlb, {});
console.log(worn.ok);
// LODs need the full build: meshforge.decimate(glb, { ratio: 0.5 }).
const lod = meshforge.decimate(skinned.glb, { ratio: 0.5 });
console.log(lod.ok, lod.glb.length < skinned.glb.length);
```

Load the result with three's GLTFLoader (`loader.parse(glb.buffer, "", onLoad)`).
These calls are heavy: in a game, run them through `meshforge.worker()`
(`await mf.autoWeights(bodyGlb, rigGlb)`).
