# meshforge in Partii games (runtime)

For Lindii and other agents writing Partii games. meshforge is a modelling
kernel (Rust compiled to wasm, CPU only, MIT OR Apache-2.0). In a game it
builds and edits meshes while the game runs and hands them to three.js.

Every `js` block on this page runs, in order, in a headless Chromium test
(`node web/runtime/test/jam-headless.mjs`), as one module. The test fails if
any call returns `ok: false` (except in blocks marked "fails on purpose"), if
a block uses a name it did not declare, or if a `console.log(...) // value`
comment does not match what the call printed.

## Changes in 0.2.0-rc.2 (upgrading from rc.1)

If a game was written against 0.2.0-rc.1, these changes can break it. Each
comes with a one-line fix. The full list is in CHANGELOG.md.

* **`meshData()` / `exportGlb()` of a missing name throw** `MeshforgeError`
  `unknown_object` (rc.1 returned `null`). Fix: check first,
  `if ((await s.objects()).includes(name)) ...`, or wrap the call in
  `try { ... } catch (err) { if (err.code !== "unknown_object") throw err; }`.
* **Bad session options throw** `invalid_argument` (`0`, `-1`, `2.5`,
  `"5000"`, or an unknown key such as `max_faces`); rc.1 silently used the
  defaults. Fix: pass positive whole numbers with the camelCase names,
  `meshforge.session({ maxFaces: 5000, maxTotalFaces: 20000 })`.
* **`meshforge.version` / `info.version` are the release** (`"0.2.0-rc.2"`),
  no longer the crate version. Fix: read `info.crateVersion` if you wanted
  the crate's (`"0.1.0"`).
* **A batch `apply([...])` is one undo step.** Code that undid a batch with
  `{ op: "undo", steps: N }` now undoes too much. Fix: undo a batch with one
  `{ op: "undo" }`, and drop any grouping of your own.
* **Error field `range` is now `valid_range`.** Fix: read
  `r.error.valid_range` on a reply (`err.error.valid_range` on a thrown
  `MeshforgeError`), and show `error.hint`, which almost every error now has;
  other new fields: `reason`, `expected`, `detail`, `limit`, `limit_kind`,
  `estimated_faces`.
* **Boolean walls take the cutter's material**, or the target's most-used
  material when the cutter has none (rc.1 made them default grey). Fix:
  delete any code that repainted the walls after a boolean; give the cutter
  a material if you want the walls a different colour.
* **New thrown codes** to expect in `catch`: `not_initialized`,
  `init_failed`, `freed`, `worker_error`, `terminated`, `not_supported`,
  `not_in_build`. Fix: switch on `err.code` and read `err.error.hint`.

New, nothing to fix: `meshforge.memoryBytes()`; `meshforge.version` is
readable before `init()`; phone budgets `maxFaces: 5000`,
`maxTotalFaces: 20000` (see "Budgets"). Still true: Partii's import map has
no `three/addons/` (no OrbitControls, no GLTFLoader).

## Runtime or CLI?

* **Runtime (this page):** geometry that changes while someone plays:
  building toys, level editors, procedural props, cutting holes, painting,
  LODs, re-skinning a character's outfit in the browser.
* **CLI (`meshforge apply`, docs/cli.md):** props you can make once, offline.
  Ship the .glb and load it with three's GLTFLoader. That costs players no
  wasm download and no start-up time, and you can preview and check the
  result there (see "Checking what you made").

## Import and init

Partii's import map gives games the bare specifier `"meshforge"` (a
versioned, immutable URL on the shared origin; the .wasm sits next to it).
Partii's import map has `three` but **no `three/addons/`** (no
OrbitControls, no GLTFLoader from addons): write your own drag-to-turn, as
`examples/partii-jam/game.js` does.

```js
import * as THREE from "three";
import meshforge from "meshforge";

const info = await meshforge.init(); // fetches and compiles the .wasm once; safe to call again
console.log(info.version, info.crateVersion); // "0.2.0-rc.2" "0.1.0"
```

**Versions:** `info.version` (and `meshforge.version`, known before
`init()`) is the release, the folder in the URL (`0.2.0-rc.2`).
`info.crateVersion` is the version of the meshforge Rust crate inside it
(`0.1.0`); releases before 0.2.0-rc.2 reported only that one, as `version`.

The import-map entry for local testing (see `examples/partii-jam/index.html`):

```text
"meshforge": "https://api.partii.games/_partii/meshforge/0.2.0-rc.2/meshforge.js"
```

### If init fails

A static `import` that fails (network, CSP, an old browser) takes the whole
game down with it. If the game can run without live modelling, import
meshforge dynamically and fall back to prebuilt .glb files. `init()` rejects
with a `MeshforgeError` whose `code` is `"init_failed"`, and can be called
again to retry.

```js
let live = null; // the meshforge API, or null: use prebuilt .glb files
for (let attempt = 1; attempt <= 2 && !live; attempt++) {
  try {
    const m = (await import("meshforge")).default;
    await m.init();
    live = m;
  } catch (err) {
    console.warn(`meshforge init attempt ${attempt} failed:`, err.code ?? err.message);
  }
}
if (!live) {
  // Load the prebuilt .glb files with three's GLTFLoader instead.
}
console.log(live === meshforge); // true
```

## Sessions and commands

A session holds named objects. `s.apply(command)` runs one command (or an
array of commands) and returns the reply. **It never throws on a bad
command:** check `ok` on every call. A failed command changes nothing. The
full command list is in `docs/command-api.md`; `meshforge.schema()` returns
it as JSON, and `meshforge.d.ts` types every command.

```js
const s = meshforge.session({ maxFaces: 5000, maxTotalFaces: 20000 }); // phone budgets, see "Budgets"
const r = s.apply({ op: "create_primitive", kind: "cube", name: "crate", size: 1 });
if (!r.ok) throw new Error(`${r.error.message} (${r.error.hint})`);
console.log(r.result.counts); // {vertices: 8, edges: 12, faces: 6}
```

**Undo:** `s.undo()` / `s.redo()` step back and forward. A single command is
one step; **a batch (`s.apply([...])`) undoes as one step**, so one player
action written as one batch is one undo.

## The 10 commands you will use most

Y is up. Place new shapes with `center`. `select` names geometry by
direction or region, and then edit commands act on the selection, so you
rarely need face ids. **Check `ok` on every call: a size that doesn't fit
(an inset wider than its face, a bevel wider than its edges) fails without
throwing.** `check` below throws so a mistake shows up at once; a game would
show `error.message` and `error.hint` instead.

```js
const check = (r) => {
  if (!r.ok) throw new Error(`${r.error.code}: ${r.error.message} Fix: ${r.error.hint}`);
  return r;
};

// 1. create_primitive: cube, grid, uv_sphere, cylinder, cone, torus, capsule; `center` places it
check(s.apply({ op: "create_primitive", kind: "cylinder", name: "post", radius: 0.1, height: 1, segments: 16, center: [1, 0, 0] }));

// 2. select + 3. extrude: pull the crate's top up into a lid
check(s.apply({ op: "select", object: "crate", select: { faces_facing: [0, 1, 0] } }));
check(s.apply({ op: "extrude", object: "crate", distance: 0.1 }));

// 4. transform: moves, turns or scales the selection (or the whole object with target "object")
check(s.apply({ op: "transform", object: "post", target: "object", rotate_deg: [0, 0, 10] }));

// 5. inset: a panel on the front face (thickness must fit inside the face)
check(s.apply({ op: "select", object: "crate", select: { faces_facing: [0, 0, 1] } }));
check(s.apply({ op: "inset", object: "crate", thickness: 0.04, depth: -0.03 }));

// 6. bevel: round the crate's hard edges
check(s.apply({ op: "bevel", object: "crate", select: { sharper_than_deg: 60 }, width: 0.03, segments: 2 }));

// 7. boolean: drill a hole (both objects must be closed). One batch, so one undo step.
check(s.apply([
  { op: "create_primitive", kind: "cylinder", name: "drill", radius: 0.15, height: 3, segments: 24 },
  { op: "transform", object: "drill", target: "object", rotate_deg: [90, 0, 0] },
  { op: "boolean", object: "crate", with: "drill", mode: "difference" },
  { op: "delete_object", object: "drill" },
]));

// 8. set_material: colours are linear RGB(A), 0..1
check(s.apply({ op: "set_material", object: "crate", name: "wood", color: [0.55, 0.38, 0.2], roughness: 0.8 }));
check(s.apply({ op: "set_material", object: "post", name: "metal", color: [0.6, 0.6, 0.65], metallic: 1, roughness: 0.3 }));

// 9. add_modifier: non-destructive (subdivide, array, mirror, bevel, solidify, ...)
check(s.apply({ op: "add_modifier", object: "post", modifier: { type: "array", count: 4, offset: [0.3, 0, 0] } }));

// 10. undo / redo: every geometry command is undoable
check(s.apply({ op: "create_primitive", kind: "torus", name: "oops" }));
check(s.undo());
console.log(s.objects()); // ["crate", "post"]
```

Other handy ones: `duplicate`, `join`, `mirror`, `subdivide`, `uv_unwrap`,
`decimate`, `query` (counts, bbox, faces, validate), `export_glb`.

**Booleans and materials:** the walls a boolean cuts take the cutter's
material. A cutter with no material (like the drill above) gives them the
target's main material, so the hole matches the crate. To colour the walls
differently, `set_material` on the cutter before the boolean.

## Checking what you made

The runtime has **no preview and no back-face check**: you cannot see the
result from your code. Check it with numbers instead: `query` returns (under
`result.query`) the counts, the bounding box and a validation report, and every reply can carry
`warnings` (a no-op boolean, an unclamped bevel, overlapping parts).

```js
const reply = check(s.apply({ op: "query", object: "crate", include: ["counts", "bbox", "validate"] }));
const q = reply.result.query;
console.log(q.validate.valid, q.counts.boundary_loops, q.counts.triangles); // true 0 348
console.log(q.bbox.size.map((x) => +x.toFixed(2))); // [1, 1.1, 0.99]
console.log(reply.result.warnings ?? []); // []
```

`validate.valid` false (its `errors` say why), open boundary loops on a prop that
should be closed, or a
bounding box that is not the size you meant are signs to stop and fix the
commands. For anything you can make ahead of time, build it with the CLI
(`meshforge apply`), look at it there (`meshforge preview` renders a PNG
contact sheet; `meshforge validate` checks the file), and ship the .glb.

## Show it in three.js

`meshData` returns indexed triangles with the same normals as a glb export
(hard edges over `angleDeg` stay sharp), grouped by material, modifiers
applied. It throws `MeshforgeError` `unknown_object` for a name that does
not exist. `toThree` turns that into a `THREE.Mesh` with one
`MeshStandardMaterial` per group. meshforge does not import three: pass
yours in.

```js
const scene = new THREE.Scene();
let crateMesh = meshforge.toThree(THREE, s.meshData("crate"));
scene.add(crateMesh);

// After more edits, update the same mesh in place (old geometry and materials are disposed):
check(s.apply({ op: "select", object: "crate", select: { faces_facing: [0, 1, 0] } }));
check(s.apply({ op: "extrude", object: "crate", distance: 0.05 }));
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
check(s.apply({ op: "extrude", object: "crate", faces: [faceId], distance: 0.05 }));
```

## Heavy work in a Worker

Booleans on big meshes, bevels, decimate and auto-weights can take longer
than a frame. `meshforge.worker()` runs the same API in a module Worker;
every method returns a Promise (`meshforge.createWorker()` is the same
call). Write `await` everywhere and the same code
works on both (awaiting a plain value is fine).

```js
const mf = await meshforge.worker();
const ws = await mf.session({ maxFaces: 5000 });
check(await ws.apply([
  { op: "create_primitive", kind: "uv_sphere", name: "ball", segments: 32, rings: 16 },
  { op: "create_primitive", kind: "cube", name: "cutter", size: 1, center: [0.6, 0.6, 0] },
  { op: "boolean", object: "ball", with: "cutter", mode: "difference" },
]));
const ballMesh = meshforge.toThree(THREE, await ws.meshData("ball"));
scene.add(ballMesh);
const glb = await ws.exportGlb("ball"); // Uint8Array, e.g. to save
await ws.free();
mf.terminate();
```

The worker works when meshforge is served from another origin (Partii's
shared origin): browsers refuse a cross-origin worker URL, so it starts as a
same-origin `blob:` module that imports the worker script by its absolute
URL (CORS) and gets the absolute wasm URL in a message. If a page's CSP
blocks `blob:` workers, `worker()` rejects with `worker_error`: use the
main-thread API.

## Dispose what you are done with

meshforge memory is not freed by the garbage collector on its own, and
three.js GPU buffers are not either:

* when you remove a mesh from the scene, call `mesh.geometry.dispose()` and
  `dispose()` on each of its materials (`toThree(..., { mesh })` does this
  for you when it replaces a mesh's contents);
* call `s.free()` on a session you are done with, and never use it again
  (it throws `MeshforgeError` `freed`);
* call `mf.terminate()` on a worker you are done with.

Measured in headless Chromium (see "Performance"): 300 sessions, each with a
512-face sphere, that were never freed grew wasm memory by 7.7 MB, which
never shrinks; freed after use, the same 300 sessions grew it by 0 MB,
because freed memory is reused. `meshforge.memoryBytes()` reports the wasm
memory, to check for leaks while you test.

```js
scene.remove(ballMesh);
ballMesh.geometry.dispose();
for (const m of ballMesh.material) m.dispose();

const scratch = meshforge.session({ maxFaces: 5000 });
check(scratch.apply({ op: "create_primitive", kind: "cube", name: "tmp" }));
scratch.free();
try {
  scratch.apply({ op: "query" });
} catch (err) {
  console.log(err.code); // "freed"
}
```

## Budgets

Each session caps faces per object (`maxFaces`, default 200000) and for all
objects together (`maxTotalFaces`, default 1000000). A command that would go
over fails **before** allocating anything, with `budget_exceeded`, and
changes nothing.

**On phones,** keep each prop under about 5k triangles and a session around
20k in all: `meshforge.session({ maxFaces: 5000, maxTotalFaces: 20000 })`,
as the examples above do. (`maxFaces` counts faces; a quad is one face and
two triangles, so read `stats.tris` in a reply for the triangle count; with
modifiers it counts what you see, the evaluated stack, and `stats.cage_tris`
the mesh you edit.)
Bad options throw `MeshforgeError` `invalid_argument` with a hint (`0`,
`-1`, `2.5`, or an unknown key such as `max_faces`); they never fall back to
the defaults silently.

```js
// This block fails on purpose: it shows the budget error.
const small = meshforge.session({ maxFaces: 2000 });
const b = small.apply({ op: "create_primitive", kind: "uv_sphere", name: "huge", segments: 256, rings: 128 });
console.log(b.ok, b.error.code, b.error.limit, b.error.limit_kind, b.error.field); // false "budget_exceeded" 2000 "object" "segments"
console.log(b.error.hint); // "lower segments/rings; or raise the limit (2000) with meshforge.session({ maxFaces: N }), or s.apply({\"op\":\"set_limits\",\"max_faces\":N}) before this command"
console.log(small.limits()); // {maxFaces: 2000, maxTotalFaces: 1000000, totalFaces: 0}
small.free();

try {
  meshforge.session({ max_faces: 10 });
} catch (err) {
  console.log(err.code, err.error.hint.startsWith("did you mean 'maxFaces'?")); // "invalid_argument" true
}
```

## Errors

Failed replies carry `error.code` (see `ErrorCode` in meshforge.d.ts) and
`message` (what is wrong), plus, when they apply, `field` (the argument at
fault), `valid_range` (what is accepted), `reason`, `expected` (the type a
field takes), and usually `hint`: what to do instead, often with an example
command (parse errors too: "did you mean 'size'? ... Example: ..."). **Read
`error.hint` first.** Fix the argument and try again; nothing changed. For a
batch, `failed_index` says which command failed, the message starts with
"command N (op) failed", and the commands before it stayed applied.

```js
// This block fails on purpose: it shows the error replies.
const e = s.apply({ op: "create_primitive", kind: "cube", name: "box2", sise: 1 });
console.log(e.ok, e.error.code, e.error.hint.split("?")[0]); // false "parse" "did you mean 'size'"

const batch = s.apply([
  { op: "create_primitive", kind: "cube", name: "a" },
  { op: "extrude", object: "nope", distance: 1 },
]);
console.log(batch.failed_index, batch.error.code, batch.error.message.split(":")[0]); // 1 "unknown_object" "command 1 (extrude) failed"
check(s.undo()); // the batch's first command stayed applied; one undo removes it
```

Calls that return data instead of a reply throw `MeshforgeError` (with
`code` and `error`, the same shape as above): `exportGlb` and `meshData` on
a bad name (`unknown_object`), a bad option (`invalid_argument`), a freed
session (`freed`), anything before `init()` (`not_initialized`), and a
failed `init()` (`init_failed`).

```js
// This block fails on purpose: exportGlb throws for a name that does not exist.
try {
  s.exportGlb("nope");
} catch (err) {
  console.log(err instanceof meshforge.MeshforgeError, err.code); // true "unknown_object"
}
```

## Performance

Measured 2026-11-27 in headless Chromium 141 (Playwright 1.56, SwiftShader)
on Sterling's Mac (Apple silicon), meshforge 0.2.0-rc.2 served
cross-origin from a local server; `node web/runtime/test/jam-headless.mjs`
prints these `PERF` lines; ranges are two runs. Over a real network, add
the download.

| what | number |
|---|---|
| download, full build | `meshforge_bg.wasm` 1.75 MB raw, 672 KB gzip; JS 50 KB raw, 14 KB gzip |
| download, weights-only build | `meshforge-weights_bg.wasm` 672 KB raw, 269 KB gzip |
| `import` + `init()`, cold cache, localhost | 9-10 ms (`init()` itself 5-7 ms) |
| `s.apply()`, 1000 cubes, create + transform, one call each | 31,000-40,000 commands/s |
| same, 1000 transforms in one `apply([...])` batch | 49,000-64,000 commands/s |
| `meshData` 50k-triangle sphere, `normals: "auto"` / `"smooth"` | 24-29 ms / 14 ms |
| `toThree` of that | 0.4-3 ms |
| `exportGlb` of that | 39-40 ms (1.1 MB) |
| worker: sphere (64x32) minus cube, boolean incl. create | 9 ms |
| worker: decimate the 50k glb to 25% | 272-276 ms; main thread meanwhile: worst frame gap 18-20 ms |
| 300 sessions with a 512-face sphere each | never freed: +7.7 MB wasm memory; freed after use: +0 MB |

Tips: batch commands in one `apply([...])` call; call `meshData` once per
frame at most, only for objects in `changed_objects`; reuse the mesh with
`toThree(THREE, data, { mesh })`; keep budgets low; `s.free()` sessions you
are done with.

## Characters: the weights-only build

For skinning (no modelling), import `meshforge-weights.js`, about a third
of the full download. Same API; `session()` throws `not_in_build`. Weights
calls take glb bytes and return `{ok, ..., glb}` (the skinned glb), or
`{ok: false, error}`. The full build has these calls too.

**Only skin clothed characters or props.** A character you pass to
`autoWeights` must keep at least its base clothing layer; never skin, show
or export a bare body.

```js
import weights from "meshforge-weights";

await weights.init();
// Your game's own files (any URL): fetch them as bytes.
const load = async (url) => new Uint8Array(await (await fetch(url)).arrayBuffer());
const characterGlb = await load("assets/character.glb"); // the mesh to skin: a clothed character or a prop
const rigGlb = await load("assets/rig.glb"); // any glb with a skin: its skeleton is used
const scarfGlb = await load("assets/scarf.glb"); // something worn with the character

const skinned = check(weights.autoWeights(characterGlb, rigGlb));
console.log(skinned.ok, skinned.joints, skinned.glb.length > 0); // true 3 true
// Copy the character's weights onto a garment or prop worn with it:
const worn = check(weights.transferWeights(skinned.glb, scarfGlb, {}));
console.log(worn.ok); // true
// LODs need the full build: meshforge.decimate(glb, { ratio: 0.5 }).
const lod = check(meshforge.decimate(skinned.glb, { ratio: 0.5 }));
console.log(lod.ok, lod.glb.length < skinned.glb.length); // true true
```

Load the result with three's GLTFLoader (`loader.parse(glb.buffer, "", onLoad)`;
in Partii, get GLTFLoader from your game's own dependencies, as
`three/addons/` is not in the import map). These calls are heavy: in a game,
run them through `meshforge.worker()` (`await mf.autoWeights(characterGlb, rigGlb)`).
