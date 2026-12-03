# meshforge in Partii games (runtime)

For Lindii and other agents writing Partii games. meshforge is a modelling
kernel (Rust compiled to wasm, CPU only, MIT OR Apache-2.0). In a game it
builds and edits meshes while the game runs and hands them to three.js.
This page documents **meshforge 0.3.0**.

Every `js` block on this page runs, in order, in a headless Chromium test
(`node web/runtime/test/jam-headless.mjs`), as one module. The test fails if
any call returns `ok: false` (except in blocks marked "fails on purpose"), if
a block uses a name it did not declare, or if a `console.log(...) // value`
comment does not match what the call printed.

## Changes in 0.3.0 (upgrading from 0.2.0)

New: face tags and edge selectors, `array` grids, `helix`, `thread`,
`sweep`, `pipe`, `revolve`, `loft`, `create_text`, `load_font`, STL import
and export, checkpoints, brief replies (see "New in 0.3.0" below). Things
that can break a 0.2.0 game, each with its fix:

* **bevel's `select` is an edge selector now.** In 0.2.0 it was an object
  with two optional keys, `{ sharper_than_deg?: number, all?: boolean }`;
  in 0.3.0 it is `EdgeSelector` (meshforge.d.ts), a union of exactly one
  of `{ sharper_than_deg }`, `{ all: true }` or `{ edges: "border" |
  "between" | "vertical" | "horizontal" | "boundary", ... }`. The same
  type is `loop_cut`'s `select` and `uv_unwrap`'s `seams_select`. JSON that
  worked in 0.2.0 (`{ sharper_than_deg: 30 }`, `{ all: true }`) still works.
  A bad selector (none of the keys, two of them, `all: false`) now fails
  with code `parse` (was `invalid_argument`), `field` `"select"`. Fix: type
  your selectors as `EdgeSelector`, and switch on `parse` too.
* **Versions:** `info.version` and `info.crateVersion` are both `"0.3.0"`.
* **The full build is bigger:** `meshforge_bg.wasm` is 5.2 MB raw, 1.09 MB
  gzip (0.2.0: 4.2 MB, 892 KB), mostly the new shape and font code. Load it
  once, while the game starts (see "If init fails").
* **Runtime replies stay full by default.** Only the CLI switched batches to
  brief replies; in the runtime, ask for them (see "Short replies").

Upgrading from a 0.2.0 release candidate: see CHANGELOG.md, [0.2.0].

## Runtime or CLI?

* **Runtime (this page):** geometry that changes while someone plays:
  building toys, level editors, procedural props, cutting holes, painting,
  LODs, re-skinning a character's outfit in the browser.
* **CLI (`meshforge apply`, docs/cli.md):** props you can make once, offline.
  Ship the .glb and load it with three's GLTFLoader. That costs players no
  wasm download and no start-up time, and you can preview and check the
  result there (see "Checking what you made").


## Import and init

Partii hosts each release in its own immutable folder,
`https://api.partii.games/_partii/meshforge/<version>/`. For 0.3.0:

| file | what |
|---|---|
| `meshforge.js` | the API, full build: `import meshforge from "meshforge"` |
| `meshforge-weights.js` | the same API, weights-only build (see the last section) |
| `meshforge-core.js`, `meshforge_glue.js`, `meshforge-weights_glue.js`, `meshforge-worker.js` | loaded by the two above |
| `meshforge_bg.wasm`, `meshforge-weights_bg.wasm` | the wasm (fetched by `init()`) |
| `meshforge.d.ts` | types for every command and reply |
| `PIN.json`, `SHA256SUMS` | version, git commit, sha256 and size of every file |
| `partii-runtime.md` | this guide, as it was at release |
| `index.html` | a three.js preview page over the same wasm |

The import map maps the bare specifier `"meshforge"` to a release's
`meshforge.js`; the .wasm is found next to it. Partii's import map has
`three` but **no `three/addons/`** (no OrbitControls, no GLTFLoader from
addons): write your own drag-to-turn, as `examples/partii-jam/game.js` does.

**Pinning a version:** the folder name is the pin. Files in a version folder
never change (they are served `immutable`), and there is no `latest` alias,
so a game keeps the version in its import map until you change it. To
upgrade, change the folder, read "Changes in ..." above, and re-run your
game. Check at start-up which one you got:

```js
import * as THREE from "three";
import meshforge from "meshforge";

const info = await meshforge.init(); // fetches and compiles the .wasm once; safe to call again
console.log(info.version, info.crateVersion); // "0.3.0" "0.3.0"
console.log(meshforge.version === "0.3.0"); // true
```

`meshforge.version` is known before `init()`. `info.version` is the
release (the folder name); `info.crateVersion` is the meshforge Rust crate
inside it (the same for 0.3.0).

The import-map entries, for local testing (see `examples/partii-jam/index.html`):

```text
"meshforge": "https://api.partii.games/_partii/meshforge/0.3.0/meshforge.js",
"meshforge-weights": "https://api.partii.games/_partii/meshforge/0.3.0/meshforge-weights.js"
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

## New in 0.3.0

### The new ops at a glance

The shape ops (`helix` to `create_text`) make new, tagged objects, closed
unless you ask for open ends (`caps: false`, a partial `revolve`), and check
the face budget before allocating anything. Every geometry op is one undo
step; `load_font` and making or dropping checkpoints are not. Fields,
defaults and ranges: `meshforge.schema()` or `docs/command-api.md`.

| op | makes | key fields |
|---|---|---|
| `tag` / `untag` | your own face tags | `object`, `name`, `faces` (default: the selection) |
| `array` | copies: a row, grid or ring | `count`, `offset`; grid `count2`/`offset2`, `count3`/`offset3`; ring `axis`, `angle_deg`, `center`, `rotate_copies` (false: copies stay upright) |
| `helix` | a spring (or only a path) | `radius`, `pitch`, `turns`, `tube_radius`, `taper`; `output: "path"` returns `points` for `sweep` / `pipe` |
| `thread` | a threaded rod along Y | `radius`, `length`, `pitch`, `depth`, `segments`, `rows_per_pitch` |
| `sweep` | a 2D outline carried along a 3D path | `profile` `[[x,y],...]`, `path` `[[x,y,z],...]`, `closed`, `smooth`, `twist_deg`, `scale` (or `[start, end]`), `caps` |
| `pipe` (`tube`) | a round rod or hollow tube along a path | `path`, `radius`, `inner_radius`, `segments`, `smooth`, `closed` |
| `revolve` (`lathe`) | a profile spun round an axis | `profile` `[[r,y],...]`, `segments`, `angle_deg`, `axis`, `sharp` |
| `loft` | a skin over cross-sections | `sections: [{ points, y, scale, offset, rotate_deg }]`, `caps` |
| `create_text` | 3D letters | `text`, `size` (cap height), `depth`, `bevel`, `align`, `valign`, `font`, `per_glyph`, `center` |
| `load_font` | a TrueType font for `create_text` | `name`, `data` (base64) |
| `import_stl` / `export_stl` | STL in / out (base64) | `data`, `weld_distance`, `z_up` / `objects`, `z_up` |
| `checkpoint` / `restore` / `list_checkpoints` / `drop_checkpoint` | named save points | `name` |
| `reply: "brief"` on any command; `set_limits` `default_reply` | short replies | |

The examples below run in one session with phone budgets.

```js
const p = meshforge.session({ maxFaces: 5000, maxTotalFaces: 20000 });
```

### Tags and edge selectors: name faces, not ids

Every face a primitive or a 0.3.0 op makes carries **tags** that say what it
is: `top`, `bottom`, `side`, `front`, `back`, `left`, `right`, `cap`
(cubes, cylinders, cones, spheres), `extruded` / `extrude_wall`, `inset` /
`inset_wall`, `bevel`, `cut_wall` (a boolean's hole walls), `inner`,
`cap_start` / `cap_end` (sweep, pipe, loft), and `cap_top` / `cap_bottom`
(a face that is both `cap` and `top` / `bottom`). Tags follow their faces
through every edit. Select with `{ tag: "top" }` wherever a face selector
goes; add your own names with `tag`. `query` with `include: ["tags"]`
counts them.

**Edge selectors** name edges by rule, for `bevel` and `loop_cut`
(`select`) and `uv_unwrap` (`seams_select`). Exactly one of:
`{ edges: "border", of: <face selector> }` (a region's outline),
`{ edges: "between", a: <face selector>, b: <face selector> }`,
`{ edges: "vertical" }` / `{ edges: "horizontal" }` (optional
`within_deg`, default 10), `{ edges: "boundary" }` (open edges),
`{ sharper_than_deg: 30 }`, `{ all: true }`.

```js
// This block fails on purpose: an edge selector takes exactly one key.
check(p.apply({ op: "create_primitive", kind: "cube", name: "probe", size: 0.2, center: [-2, 0, 0] }));
const twoKeys = p.apply({ op: "bevel", object: "probe", select: { sharper_than_deg: 30, all: true }, width: 0.01 });
console.log(twoKeys.ok, twoKeys.error.code, twoKeys.error.field); // false "parse" "select"
check(p.apply({ op: "delete_object", object: "probe" }));
```

### Example: a vase (revolve, tags, bevel by rule)

```js
// [r, y] points: r is the distance from the Y axis. r = 0 at the start closes the bottom.
check(p.apply({ op: "revolve", name: "vase", profile: [[0, 0], [0.3, 0], [0.4, 0.3], [0.22, 0.8], [0.25, 1]], segments: 24 }));
// Hollow it: the lid face is tagged cap_top. Inset it, push it down, round the rim.
check(p.apply({ op: "select", object: "vase", select: { tag: "cap_top" } }));
check(p.apply({ op: "inset", object: "vase", thickness: 0.06 }));
check(p.apply({ op: "extrude", object: "vase", distance: -0.85 }));
check(p.apply({ op: "bevel", object: "vase", select: { edges: "border", of: { tag: "inset_wall" } }, width: 0.008, segments: 2 }));
check(p.apply({ op: "set_material", object: "vase", name: "clay", color: [0.7, 0.35, 0.2], roughness: 0.9 }));
const vase = check(p.apply({ op: "query", object: "vase", include: ["validate", "tags", "counts"] })).result.query;
console.log(vase.validate.valid, vase.counts.boundary_loops, vase.tags.extruded, vase.tags.inset_wall); // true 0 1 24
```

### Example: a fence (pipe, array grid, sweep)

```js
// Posts: one cylinder, then a grid of 5 x 2 copies.
check(p.apply({ op: "create_primitive", kind: "cylinder", name: "post", radius: 0.04, height: 1, segments: 12, center: [0, 0.5, 0] }));
check(p.apply({ op: "array", object: "post", count: 5, offset: [0.5, 0, 0], count2: 2, offset2: [0, 0, 1.5] }));
// A rail along the posts' tops that turns the corner, rounded with smooth.
check(p.apply({ op: "pipe", name: "rail", path: [[0, 1, 0], [2, 1, 0], [2, 1, 1.5], [0, 1, 1.5]], radius: 0.03, segments: 12, smooth: 6 }));
// A flat board along the bottom: a rectangle swept along a path.
check(p.apply({ op: "sweep", name: "plank", profile: [[-0.01, -0.06], [0.01, -0.06], [0.01, 0.06], [-0.01, 0.06]], path: [[0, 0.2, 0], [2, 0.2, 0], [2, 0.2, 1.5], [0, 0.2, 1.5]] }));
const fence = check(p.apply({ op: "query", object: "post", include: ["counts"] })).result.query;
console.log(fence.counts.shells); // 10
```

`array` with `axis` makes a ring instead (`rotate_copies: false` keeps
copies upright, like stool legs). `helix` and `thread` make springs and
bolts:

```js
check(p.apply({ op: "helix", name: "spring", radius: 0.1, pitch: 0.05, turns: 5, tube_radius: 0.01, center: [3, 0, 0] }));
check(p.apply({ op: "thread", name: "bolt", radius: 0.05, length: 0.3, pitch: 0.03, segments: 16, rows_per_pitch: 6, center: [3.5, 0.15, 0] }));
check(p.apply({ op: "create_primitive", kind: "cylinder", name: "head", radius: 0.08, height: 0.06, segments: 6, center: [3.5, 0.33, 0] }));
check(p.apply({ op: "join", objects: ["bolt", "head"] }));
```

### Example: a sign (create_text, load_font, loft)

`create_text` has a built-in blocky font (A-Z a-z 0-9 and basic
punctuation). The letters face +Z, are `size` tall (a capital) and `depth`
deep, and are tagged `front`, `back`, `side` (and `bevel`).

```js
check(p.apply({ op: "create_primitive", kind: "cube", name: "board", size: 1, center: [0, 1.2, 0] }));
check(p.apply({ op: "transform", object: "board", target: "object", scale: [1.4, 0.5, 0.06] }));
check(p.apply({ op: "create_text", name: "word", text: "OPEN", size: 0.25, depth: 0.04, bevel: 0.005, center: [0, 1.2, 0.04] }));
check(p.apply({ op: "set_material", object: "word", name: "paint", color: [0.95, 0.8, 0.2] }));
// A tapered post: two square sections, the top one smaller.
check(p.apply({ op: "loft", name: "signpost", sections: [{ points: [[-0.05, -0.05], [0.05, -0.05], [0.05, 0.05], [-0.05, 0.05]], y: 0 }, { scale: 0.6, y: 0.95 }] }));
const word = check(p.apply({ op: "query", object: "word", include: ["bbox"] })).result.query;
console.log(word.bbox.size.map((x) => +x.toFixed(2))); // [0.82, 0.25, 0.04]
```

Your own font: `load_font` takes a **TrueType** font (`.ttf`, or an `.otf`
with TrueType outlines) as base64 `data`; then `create_text` with `font`.
No fonts ship with meshforge: use one whose licence lets you ship it in your
game. Fonts are not undo steps; a session holds up to 8.

```js
const fetchBytes = async (url) => new Uint8Array(await (await fetch(url)).arrayBuffer());
const toBase64 = (bytes) => {
  let bin = "";
  for (let i = 0; i < bytes.length; i += 0x8000) bin += String.fromCharCode(...bytes.subarray(i, i + 0x8000));
  return btoa(bin);
};
const font = check(p.apply({ op: "load_font", name: "sign", data: toBase64(await fetchBytes("assets/sign.ttf")) })).result.font;
console.log(font.family, font.loaded); // "Syncopate" ["sign"]
check(p.apply({ op: "create_text", name: "title", text: "Mill", font: "sign", size: 0.2, depth: 0.03, center: [0, 1.6, 0] }));
```

Fonts with **CFF (PostScript) outlines** (most `.otf` files) are refused
with `invalid_argument`, `field` `"font"`, and a hint: convert the font to
TrueType outlines first (for example with fonttools), or pick a `.ttf`.

```js
// This block fails on purpose: a font with CFF outlines is refused.
const cff = p.apply({ op: "load_font", name: "fancy", data: toBase64(await fetchBytes("assets/fancy-cff.otf")) });
console.log(cff.ok, cff.error.code, cff.error.field); // false "invalid_argument" "font"
console.log(cff.error.hint.includes("convert with fonttools")); // true
```

### STL in and out

`export_stl` returns one binary STL (triangles, no materials) as base64 in
`result.stl_base64`; `import_stl` reads binary or ASCII STL from base64 and
welds the corners into an editable mesh (`result.import.watertight` says
whether it came out closed). `z_up: true` on either converts for 3D-printing
and CAD tools.

```js
const stl = check(p.apply({ op: "export_stl", objects: ["vase"] })).result;
const stlBytes = Uint8Array.from(atob(stl.stl_base64), (c) => c.charCodeAt(0)); // e.g. to download
console.log(stlBytes.length === stl.stl_bytes); // true
const back = check(p.apply({ op: "import_stl", name: "vase_copy", data: stl.stl_base64 })).result;
console.log(back.import.watertight, back.import.triangles === stl.stats.tris); // true true
check(p.apply({ op: "delete_object", object: "vase_copy" }));
```

### Short replies

Full replies repeat counts, ids, the selection and stats for every
command. Add `reply: "brief"` to a command (or set it for the session with
`{ op: "set_limits", default_reply: "brief" }`) and each command answers in
one short line (`op`, `object`, `ok`, `new` / `deleted`, `selected` as a
count, `new_tags`, `warnings`, and the payload such as `query` or `text`),
and the reply ends with one summary per object it touched: `tris`,
`shells`, `boundary_loops` and the bounding box, rounded. Errors are always
full. `ok`, `error` and `failed_index` sit where they do in full replies,
so `check` works on both. `glb_base64` / `stl_base64` read `"elided:
reply full"`: use `exportGlb()` or `reply: "full"` for the bytes.

```js
const lamp = [
  { op: "create_primitive", kind: "cylinder", name: "lamp", radius: 0.05, height: 0.6, segments: 12, center: [5, 0.3, 0] },
  { op: "select", object: "lamp", select: { tag: "top" } },
  { op: "extrude", object: "lamp", distance: 0.1 },
];
const full = check(p.apply(lamp));
check(p.undo());
const brief = check(p.apply(lamp.map((c) => ({ ...c, reply: "brief" }))));
console.log(brief.results.map((x) => x.op), brief.objects[0].shells, brief.objects[0].bbox); // ["create_primitive", "select", "extrude"] 1 [[4.95, 0, -0.05], [5.05, 0.7, 0.05]]
console.log(JSON.stringify(brief).length * 4 < JSON.stringify(full).length); // true
```

### Checkpoints: try an edit, keep it or go back

`checkpoint` saves the whole scene under a name, `restore` puts it back (as
one undo step; the checkpoint stays), `list_checkpoints` lists them and
`drop_checkpoint` frees one. They are cheap (unchanged objects are shared,
not copied) and bounded (about 512 MB and 64 checkpoints; going over fails
with `checkpoint_limit` and changes nothing). Use them instead of counting
undo steps.

```js
check(p.apply({ op: "set_limits", default_reply: "brief" })); // every reply short from here on
check(p.apply({ op: "create_primitive", kind: "cube", name: "chest", size: 0.6, center: [6, 0.3, 0] }));
check(p.apply({ op: "checkpoint", name: "plain_chest" }));
// Try a big round bevel ...
const tryRound = check(p.apply({ op: "bevel", object: "chest", select: { all: true }, width: 0.2, segments: 4 }));
console.log(tryRound.objects[0].tris > 100); // true
// ... too soft for a chest: go back and bevel only the upright corners.
check(p.apply({ op: "restore", name: "plain_chest" }));
const kept = check(p.apply({ op: "bevel", object: "chest", select: { edges: "vertical" }, width: 0.03, segments: 2 }));
console.log(kept.objects[0].tris, kept.objects[0].boundary_loops); // 44 0
console.log(check(p.apply({ op: "list_checkpoints" })).result.checkpoints.list.map((c) => c.name)); // ["plain_chest"]
check(p.apply({ op: "drop_checkpoint", name: "plain_chest" }));
p.free(); // done with this session (see "Dispose what you are done with")
```

`restore` of a name that does not exist fails with `unknown_checkpoint`;
its `available` lists the names there are.

### The schema, for tool definitions

`meshforge.schema()` returns every op with its typed fields (name, type,
required, default, range, enum, doc), an example and a summary, plus the
selector, edge selector, modifier and error-code tables. Use it to check a
command before sending it, or to list the ops for a model.

```js
const schema = meshforge.schema();
const revolveSpec = schema.ops.find((o) => o.op === "revolve");
console.log(revolveSpec.fields.filter((f) => f.required).map((f) => f.name)); // ["profile"]
console.log(schema.edge_selector.edges_rules); // ["border", "between", "vertical", "horizontal", "boundary"]
```

For a model's tool definition or constrained decoding, the CLI prints the
same schema as JSON Schema (2020-12) or as a llama.cpp GBNF grammar
(`meshforge ops --format json-schema`, `meshforge ops revolve --format
json-schema`, `meshforge ops --format gbnf`; see docs/cli.md). Generate it
once with the CLI of the same version, and ship the file with your agent.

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
512-face sphere, that were never freed grew wasm memory by 9.0 MB, which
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

Measured in headless Chromium 143 (Playwright 1.57, SwiftShader) on a
12-thread Intel Xeon E-2236 Linux server, meshforge 0.3.0 (the hosted
files) served cross-origin from a local server;
`node web/runtime/test/jam-headless.mjs` prints these `PERF` lines; ranges
are two runs. 0.2.0 on the same machine: single calls 16,800-18,600/s,
300 unfreed sessions +7.7 MB, every other row within 10% of 0.3.0. Over a
real network, add the download.

| what | number |
|---|---|
| download, full build | `meshforge_bg.wasm` 5.2 MB raw, 1.09 MB gzip; JS 50 KB raw, 14 KB gzip |
| download, weights-only build | `meshforge-weights_bg.wasm` 1.38 MB raw, 342 KB gzip |
| `import` + `init()`, cold cache, localhost | 37 ms (`init()` itself 31 ms) |
| `s.apply()`, 1000 cubes, create + transform, one call each | 14,700-15,400 commands/s |
| same, 1000 transforms in one `apply([...])` batch | 28,400-29,600 commands/s |
| `meshData` 50k-triangle sphere, `normals: "auto"` / `"smooth"` | 34 ms / 22 ms |
| `toThree` of that | 1-3 ms |
| `exportGlb` of that | 49 ms (1.1 MB) |
| worker: sphere (64x32) minus cube, boolean incl. create | 21 ms |
| worker: decimate the 50k glb to 25% | 1.25 s; main thread meanwhile: worst frame gap 17 ms |
| 300 sessions with a 512-face sphere each | never freed: +9.0 MB wasm memory; freed after use: +0 MB |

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
