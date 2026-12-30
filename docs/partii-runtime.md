# meshforge in Partii games (runtime)

For Lindii and other agents writing Partii games. meshforge is a modelling
kernel (Rust compiled to wasm, CPU only, MIT OR Apache-2.0). In a game it
builds and edits meshes while the game runs and hands them to three.js.
This page documents **meshforge 0.8.0**.

<!-- Every js block on this page runs, in order, as one module in a headless
Chromium test (node web/runtime/test/jam-headless.mjs). It fails on any
ok:false reply outside blocks marked "fails on purpose", a name a block did
not declare, a console.log(...) // value comment that does not match, or a
commented console.log that never ran. -->

## Changes in 0.8.0 (upgrading from 0.7.1)

From an older version, read every "Changes in ..." part from yours up.

New: curves (`curve_create`, `curve_edit`, `curve_to_mesh`, the
`curve_deform` modifier, `create_text` with `curve`), rig constraints and
inverse kinematics (`constraint_add`, `constraint_set`, `constraint_remove`,
`constraint_bake`), `weights_adjust` and `weights_mirror`, voxel `remesh`,
`skin_mesh`, and `remesh`, `decimate` and `skin` as modifiers. No command,
field or JavaScript name was removed. What can break a 0.7.1 game:

* **`animal` makes another animal:** other shape, face and vertex numbers and
  weights. `version: 1` gives the one of 0.7.1.
* **Seven `asset` kinds are other models:** `staircase`, `bridge`,
  `potion_bottle`, `sword`, `axe`, `rock` and `lantern`. Select by tag, not by
  id. Materials have other names: the rock's is `rock` (was `stone`), the
  lantern's `dark_iron` and `brass`, the axe's `steel` and `brass`, the sword's
  guard `brass` (all were `metal`), the handrails' `wood` (was `wood_dark`).
* **There is no switch for the old looks and rules** in the browser: a list of
  commands you saved and replay gets today's.
* **`import_gltf` gives every node its own name.** Where nodes share a mesh,
  0.7.1 mixed them up. `created_objects` lists the names.
* **An edit counts with the modifiers on the object:** `subdivide` under a
  large `array` can now be refused with `budget_exceeded`. The hint names the
  object and what to change.
* **`cloth_simulate` with `self_collision`** ends with an error when parts of
  the cloth lie in each other, instead of taking memory without end.
* **`check_contacts`** lists at most 100 failures; `failures_total` has the
  number if there are more.
* **Faces with corners in line, or whose outline touches itself,** no longer
  get a reversed triangle, so results on such faces can differ.
* **`toThree` tries a picture again** that failed to load, after 1 second and
  then more and more rarely, at most once a minute.
* **The full build starts faster** and takes less memory.
* **Versions:** `info.version` and `info.crateVersion` are both `"0.8.0"`.

## Changes in 0.7.1 (upgrading from 0.7.0)

One fix, nothing to change in a game:

* **`apply_modifier`** needed much more memory than its result. Its reply
  also gave wrong sizes in `stats`: those of a model with the modifiers
  applied twice. Models and exported files were always right.
* **Versions:** `info.version` and `info.crateVersion` are both `"0.7.1"`.

## Changes in 0.7.0 (upgrading from 0.6.0)

From an older version, read every "Changes in ..." part from yours up.

New: a ready-made car (`vehicle`) and a dog with skeleton, idle and walk
(`animal`); five more `asset` kinds, and `far: true` for a simple version of
most props and of the car; parents, empties and collections (`parent`,
`add_empty`, `set_transform`, `set_origin`, `collection`), linked copies
(`duplicate` with `linked`), `scatter`, cameras and lights; `edge_slide`,
`vertex_slide`, `transform` with `proportional`, more `bridge` options;
`export_obj`, `export_ply`, `import_ply`, `export_3mf`. No command, field or
JavaScript name was removed. What can break a 0.6.0 game:

* **Bigger download:** the full wasm is about 2.4 MB gzip (7.7 MB;
  0.6.0: 2.1 MB gzip, 5.9 MB). The weights-only one is 0.31 MB gzip, the
  cloth-only one 0.32 MB.
* **`asset` props are textured.** The same call now builds another mesh (a
  default barrel has 3,288 triangles, was 1,724) with images and vertex
  colours. `textures: false` gives flat colours, not the old shapes.
* **`toThree` draws what the glb shows:** textures, vertex colours, cut-outs,
  glow and double-sided faces, which 0.6.0 left out. Textures appear when they
  are decoded; `meshforge.texturesReady(mesh)` waits for them. A see-through
  material no longer writes depth, and `alpha_mode` `opaque` ignores alpha.
  For the plain look: `{ material: { map: null, vertexColors: false } }`.
* **A round tree is wider:** its default `size` is `[3.4, 4, 3.4]`, was
  `[2, 4, 2]`. Check your face budgets too: props have more faces.
* **`import_gltf` keeps the node tree:** a file with parents, empties,
  cameras, lights or shared meshes gives those objects as well, so
  `created_objects` can be longer. `keep_nodes: false` gives the flat result.
* **Keys and skeletons follow the object.** Moving a whole object takes its
  transform keys along, and a skinned mesh takes its skeleton along; both
  stayed behind in 0.6.0. Stretching or mirroring an object whose keys turn
  or scale it is refused. Drop any command you sent to move them by hand.
* **Deleting an object deletes its transform and shape-key keys** too, and so
  does `join` for the objects it joins (a warning says so).
* **`dissolve`** takes out vertices on an open border, and keeps the UVs there.
* **`bisect` with `fill`** closes more cuts, and leaves a cut open with a
  warning where the cap would overlap itself.
* **A hair object** named in fields such as `occluders`, `colliders` or
  `target_object` is refused; it counted as an empty mesh.
* **Versions:** `info.version` and `info.crateVersion` are both `"0.7.0"`.

## Changes in 0.6.0 (upgrading from 0.5.0)

New: cloth frame by frame on a moving body (`meshforge.cloth()`, and
`meshforge-cloth.js`, a small cloth-only build), garments sewn from
patterns (`meshforge.garment()`, `garment`), shape keys and animation
(`shape_key_*`, `keyframe`, `sample_action`; morph targets and animations
in glTF), mesh editing (`bisect`, `bridge`, `fill`, `grid_fill`,
`dissolve`, `limited_dissolve`, `smooth`, `separate`, `triangulate`,
`tris_to_quads`, `symmetrize`, `convex_hull`, `spin`, `screw`), shading
(`shade_*`, `mark_sharp`, `weighted_normals`, `set_normals`, ...), nine
more modifiers (`boolean`, `shrinkwrap`, `wireframe`, `simple_deform`,
`lattice`, `wave`, `weld`, `smooth`, `cast`), weight editing (`weights_*`,
`vertex_group_*`), `set_visibility`, and `ico_sphere` and `circle`
primitives. `preview`, `check` and `make` are commands of the CLI, not of
the runtime. No command, field or JavaScript name was removed. What can
break a 0.5.0 game:

* **Bigger download:** the full wasm is about 2.1 MB gzip (5.9 MB; 0.5.0:
  1.6 MB gzip, 5.0 MB). The weights-only one is about 0.29 MB gzip (0.31
  before), the cloth-only one about 0.31 MB.
* **glTF morph targets are imported** as shape keys, and animations as
  actions; both were ignored. A model with them exports them again
  (`export_glb` `animations: false` leaves the actions out), and a file
  with more than 256 targets on a primitive is refused.
* **Cloth stops at rest by another test:** `cloth_simulate` with
  `until_rest: true` (the default) can stop on a different frame, with
  slightly different positions. For a fixed length set `frames` and
  `until_rest: false`.
* **Normals default to `object`** in `export_glb`, `exportGlb` and
  `meshData`: the object's own shading. An object no shading command
  touched looks as before (`auto`).
* **`export_glb` warns** when it writes only the 4 largest joint influences
  of a vertex that has more. `max_influences: 8` writes up to 8.
* **A boolean over its work limit** is refused before or during the
  intersection, not after it, with the same `budget_exceeded`.
* **The `asset` bridge** has another shape: its planks rest on the beams.
* **Versions:** `info.version` and `info.crateVersion` were both `"0.6.0"`.

## Changes in 0.5.0 (upgrading from 0.4.0)

New: cloth (`cloth_simulate`: fabric presets, pins, static and moving
colliders, opt-in self-collision, a rendered `look`), texture and light
bakes (`bake_ao`, `bake_normal`, `bake_curvature`, `bake_thickness`,
`bake_lightmap`), procedural textures (`generate_texture`), PBR texture
maps on materials (`set_material` textures, `load_image`), vertex colours
(`paint_vertex_colors`), UV editing (`mark_seam`, `uv_pin`, `uv_relax`,
`uv_stitch`, `uv_align`, `uv_texel`, `uv_udim`, `uv_lightmap`), hair
(`hair_generate`, grooming, `hair_stroke`, `hair_cards`, `hair_fur`) and
whole props in one call (`asset`). What can break a 0.4.0 game:

* **`uv_unwrap` default layouts changed:** the default `quality`,
  `standard`, is faster than `high` and cuts charts differently, so UVs made with the
  default differ from 0.4.0. `quality: "high"` gives the 0.4.0 layout.
  That is not always the 0.3.1 layout, because 0.4.0 changed the packer: in
  our check a cylinder kept its 0.3.1 layout and a torus did not. If a
  0.3.1 game has a texture painted for a layout made at run time, keep the
  finished `.glb` with its UVs, or stay on 0.3.1.
* **Coordinate limit:** sizes, radii, distances, offsets, scales and
  positions must be within ±1e9 (`invalid_argument` naming the field), and
  a command whose result would put a coordinate outside ±1e9 or make one
  NaN fails with `invalid_argument`, field `result`, and changes nothing.
* **Brief `query` boxes are rounded** like the `objects` summary's (only
  with `reply: "brief"`; runtime replies stay full by default).
* **Bigger download:** texture generation adds about 67 KB gzip to the
  full wasm.
* **Versions:** `info.version` and `info.crateVersion` were both `"0.5.0"`.

## Changes in 0.4.0 (upgrading from 0.3.1)

New: `pose` (bend a rigged object), placement (`place`, `align`,
`check_contacts`), fitting (`shrinkwrap`, `snap_to_surface`,
`check_poke_through`), `rename_object`, a scene `query`
(`objects: "*"`), and faster shape ops (lathe, sweep, helix, text,
arrays). What can break a 0.3.1 game:

* **`auto_weights` default output changed:** each joint's weight now stays
  local (a reach cap along the surface plus bone visibility), so weights
  differ from 0.3.1. `profile: "hlab"` gives the 0.3.1 result exactly.
* **`{"op":"query"}` with no object** returns the scene table
  (`query.scene`, one row per object); `include: ["objects"]` gives the old
  object/skeleton listing.
* **Brief `query` replies are leaner:** `counts` drops `edges`, and a
  `bbox` already in that reply's `objects` summary is left out.
* **`uv_unwrap` packing changed** for wide margins and many charts, and
  some layouts differ from 0.3.1 (a torus in our check).
* **Limits:** `create_text` `size`/`depth` must be 0.0001 to 10000;
  bevel `width` 0 to 1000000.
* **`revolve`** reads a profile whose last point repeats the first as
  closed (on the axis: dropped, profile stays open).
* **Versions:** `info.version` and `info.crateVersion` were both `"0.4.0"`.

## Changes in 0.3.1 (upgrading from 0.3.0)

New: rigging commands (`create_skeleton`, `auto_weights`,
`transfer_weights`; see `docs/command-api.md`), cube `size: [x, y, z]`,
`query` `include: ["volume"]` (area, closed, volume) and `"valid"`. What
can break a 0.3.0 game:

* **Brief replies changed shape** (only with `reply: "brief"` or
  `default_reply: "brief"`; runtime replies stay full by default). Floats
  are rounded (5 digits; 7 in `query`; boxes outwards); `objects` lists
  only objects the call changed (none after a `query` or `select`); in a
  batch, lines that only echo the request are dropped, `applied` counts
  the commands that ran and each kept line has its `index`; `undo` (the
  undo depth) is gone. Fix: compare floats with a tolerance, read sizes
  from `query`, find lines by `index`.
* **A failed brief batch keeps what ran before the failing command** and
  says `rolled_back: false` (see "Short replies"). Fix: `s.undo()` it if
  you want none of it.
* **`transform` with nothing selected** (no `target`, `faces` or
  `vertices`) moves the whole object and warns, where it failed with
  `empty_selection`.
* **Versions:** `info.version` and `info.crateVersion` were both `"0.3.1"`.

## Changes in 0.3.0 (upgrading from 0.2.0)

New ops: see "New in 0.3.0". What can break a 0.2.0 game:

* **bevel's `select` is an `EdgeSelector`** (meshforge.d.ts; also
  `loop_cut`'s `select` and `uv_unwrap`'s `seams_select`): exactly one of
  `sharper_than_deg`, `all: true` or `edges` (see "Tags and edge
  selectors"). 0.2.0 JSON (`{ sharper_than_deg: 30 }`, `{ all: true }`)
  still works; a bad selector (no key, two keys, `all: false`) now fails
  with `parse` (was `invalid_argument`), `field` `"select"`. Fix: type
  selectors as `EdgeSelector` and handle `parse`.
* **Versions:** `info.version` and `info.crateVersion` were both `"0.3.0"`.
* **Bigger download:** the full wasm is 1.09 MB gzip (0.2.0: 892 KB); load it once at start-up.
* **Runtime replies stay full** (only CLI batches went brief; see "Short replies"),
  with one exception: a parse error leaves out `detail` (the parser's text)
  and an `expected` that lists the allowed values, as `message` carries both.

## Runtime or CLI?

* **Runtime (this page):** geometry that changes while someone plays:
  building toys, level editors, procedural props, cutting holes, LODs.
* **CLI (`meshforge apply`, docs/cli.md):** props you can make once,
  offline: ship the .glb (no wasm download for players), and preview and
  check it there.

## Import and init

Partii hosts each release in its own folder,
`https://api.partii.games/_partii/meshforge/<version>/`: `meshforge.js` (the
API, full build) and `meshforge-weights.js` (weights-only, see the last
section), plus the files they load, `meshforge.d.ts` (types for every
command and reply) and `PIN.json` (sha256 and size of every file). The
import map maps the bare specifier `"meshforge"` to a release's
`meshforge.js`. Partii's import map has `three` but **no `three/addons/`**
(no OrbitControls or GLTFLoader; see `examples/partii-jam/game.js`).

**Pinning a version:** the folder name is the pin. A version folder never
changes (it is served `immutable`) and there is no `latest` alias, so a game
keeps its version until you change the URL; to upgrade, change the folder,
read "Changes in ..." above and re-test. Check at start-up which one you
got (`meshforge.version` is known before `init()`; `info.crateVersion` is
the Rust crate inside, the same for 0.8.0):

```js
import * as THREE from "three";
import meshforge from "meshforge";

const info = await meshforge.init(); // fetches and compiles the .wasm once; safe to call again
console.log(info.version, info.crateVersion); // "0.8.0" "0.8.0"
console.log(meshforge.version === "0.8.0"); // true
```

The import-map entries Partii uses:

```text
"meshforge": "https://api.partii.games/_partii/meshforge/0.8.0/meshforge.js",
"meshforge-weights": "https://api.partii.games/_partii/meshforge/0.8.0/meshforge-weights.js"
```

### If init fails

A failed static `import` takes the whole game down. If the game can run
without live modelling, import dynamically and fall back to prebuilt .glb
files; `init()` rejects with `init_failed` and can be retried.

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
array) and returns the reply. **It never throws on a bad command:** check
`ok`; a failed command changes nothing. All commands: `docs/command-api.md`,
`meshforge.schema()`, `meshforge.d.ts`.

```js
const s = meshforge.session({ maxFaces: 5000, maxTotalFaces: 20000 }); // phone budgets, see "Budgets"
const r = s.apply({ op: "create_primitive", kind: "cube", name: "crate", size: 1 });
if (!r.ok) throw new Error(`${r.error.message} (${r.error.hint})`);
console.log(r.result.counts); // {vertices: 8, edges: 12, faces: 6}
```

**Undo:** `s.undo()` / `s.redo()`; **a batch (`s.apply([...])`) is one undo step**.

## The 10 commands you will use most

Y is up; place shapes with `center`. `select` picks geometry by
direction, region or tag, and edits act on the selection. **Check `ok` on
every call:** `check` below throws so a mistake shows at once.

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

A boolean's walls take the cutter's material, or the target's if the cutter has none.

## Checking what you made

The runtime has **no preview**: check with numbers. `query` returns counts,
the bounding box and a validation report; replies can carry `warnings`.

```js
const reply = check(s.apply({ op: "query", object: "crate", include: ["counts", "bbox", "validate"] }));
const q = reply.result.query;
console.log(q.validate.valid, q.counts.boundary_loops, q.counts.triangles); // true 0 348
console.log(q.bbox.size.map((x) => +x.toFixed(2))); // [1, 1.1, 0.99]
console.log(reply.result.warnings ?? []); // []
```

`validate.valid` false, open boundary loops on a closed prop, or a box of
the wrong size mean: stop and fix the commands.

End a build with the contact lint, so no part floats (a bridge, its rails
and a house must stand on something; `place` puts them there). Unlike the
CLI, where a failed batch lands nothing, the runtime keeps what ran before
the failing check (`rolled_back: false`): `s.undo()` it, or run each
failure's `fix` and check again.

```js
// This block fails on purpose: a rail floats 4 cm above its deck.
const site = meshforge.session({ maxFaces: 5000 });
const lint = { op: "check_contacts", require: { floating: 0 } };
const built = site.apply([
  { op: "create_primitive", kind: "cube", name: "deck", size: [4, 0.2, 1.5], center: [0, 0.1, 0] },
  { op: "create_primitive", kind: "cube", name: "rail", size: [4, 0.5, 0.05], center: [0, 0.49, 0.7] },
  lint,
]);
console.log(built.error.code); // "check_failed"
for (const f of built.error.failures) if (f.fix) site.apply(f.fix);
console.log(site.apply(lint).ok); // true
site.free();
``` For props made ahead of
time, use the CLI (`meshforge preview`, `meshforge validate`).

## New in 0.3.0

### The new ops at a glance

Shape ops (`helix` to `create_text`) make new, tagged, closed objects
(unless `caps: false` or a partial `revolve`) and check the face budget
first. Geometry ops are one undo step each; `load_font` and checkpoints are
not. All fields: `meshforge.schema()` or `docs/command-api.md`.

| op | makes | key fields |
|---|---|---|
| `tag` / `untag` | your own face tags | `object`, `name`, `faces` |
| `array` | row, grid or ring of copies | `count`, `offset`; `count2`/`offset2`, `count3`/`offset3`; ring: `axis`, `angle_deg`, `rotate_copies` |
| `helix` | a spring, or a path | `radius`, `pitch`, `turns`, `tube_radius`; `output: "path"` |
| `thread` | a threaded rod along Y | `radius`, `length`, `pitch`, `depth` |
| `sweep` | an outline along a path | `profile` `[[x,y]]`, `path` `[[x,y,z]]`, `closed`, `smooth`, `twist_deg`, `scale` |
| `pipe` (`tube`) | a rod or hollow tube | `path`, `radius`, `inner_radius`, `smooth` |
| `revolve` (`lathe`) | a profile spun round an axis | `profile` `[[r,y]]`, `segments`, `angle_deg`, `axis` |
| `loft` | a skin over sections | `sections: [{ points, y, scale, offset, rotate_deg }]` |
| `create_text` | 3D letters | `text`, `size`, `depth`, `bevel`, `align`, `font`, `per_glyph` |
| `load_font` | a TrueType font | `name`, `data` (base64) |
| `import_stl` / `export_stl` | STL (base64) | `data` / `objects`, `z_up` |
| `export_obj` / `export_ply` / `import_ply` / `export_3mf` | other files (base64) | `objects`, `z_up`, `mm_per_unit` / `data` |
| `parent` / `add_empty` / `set_transform` / `set_origin` / `collection` | scene graph | `objects`, `to`, `translate`, `rotate_deg`, `scale` |
| `scatter` | copies over a surface | `objects`, `on`, `count`, `density`, `min_distance`, `seed` |
| `set_camera` / `set_light` | cameras and lights for glTF | `translate`, `look_at`, `fov_deg` / `kind`, `intensity` |
| `checkpoint` / `restore` / `list_checkpoints` / `drop_checkpoint` | save points | `name` |

The examples below run in one session with phone budgets.

```js
const p = meshforge.session({ maxFaces: 5000, maxTotalFaces: 20000 });
```

### Tags and edge selectors: name faces, not ids

Faces carry **tags** that follow them through edits: `top`, `bottom`,
`side`, `front`, `back`, `left`, `right`, `cap`, `extruded`,
`extrude_wall`, `inset`, `inset_wall`, `bevel`, `cut_wall` (a hole's
walls), `inner`, `cap_start` / `cap_end`, and `cap_top` / `cap_bottom` (both
`cap` and `top` / `bottom`). Select with `{ tag: "top" }`; add your own with
`tag`; `query` `include: ["tags"]` counts them.

**Edge selectors** (`bevel`, `loop_cut`, `uv_unwrap` seams), exactly one
of: `{ edges: "border", of: <face selector> }`, `{ edges: "between", a, b }`,
`{ edges: "vertical" | "horizontal", within_deg? }`, `{ edges: "boundary" }`,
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

`array` with `axis` makes a ring (`rotate_copies: false`: stool legs). Springs and bolts:

```js
check(p.apply({ op: "helix", name: "spring", radius: 0.1, pitch: 0.05, turns: 5, tube_radius: 0.01, center: [3, 0, 0] }));
check(p.apply({ op: "thread", name: "bolt", radius: 0.05, length: 0.3, pitch: 0.03, segments: 16, rows_per_pitch: 6, center: [3.5, 0.15, 0] }));
check(p.apply({ op: "create_primitive", kind: "cylinder", name: "head", radius: 0.08, height: 0.06, segments: 6, center: [3.5, 0.33, 0] }));
check(p.apply({ op: "join", objects: ["bolt", "head"] }));
```

### Example: a sign (create_text, load_font, loft)

`create_text`'s built-in blocky font has A-Z a-z 0-9 and basic
punctuation; letters face +Z, `size` is the capital height.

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

Your own font: `load_font` takes a **TrueType** font (`.ttf`, or `.otf`
with TrueType outlines) as base64 `data`. None ship with meshforge: use
one whose licence lets you ship it.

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

**CFF (PostScript) fonts** (most `.otf`) are refused; convert them to
TrueType (e.g. with fonttools) or pick a `.ttf`.

```js
// This block fails on purpose: a font with CFF outlines is refused.
const cff = p.apply({ op: "load_font", name: "fancy", data: toBase64(await fetchBytes("assets/fancy-cff.otf")) });
console.log(cff.ok, cff.error.code, cff.error.field); // false "invalid_argument" "font"
console.log(cff.error.hint.includes("convert with fonttools")); // true
```

### STL in and out

`export_stl` returns a binary STL as base64; `import_stl` reads binary or
ASCII STL and welds it into an editable mesh. `z_up: true` converts for
3D printing and CAD.

```js
const stl = check(p.apply({ op: "export_stl", objects: ["vase"] })).result;
const stlBytes = Uint8Array.from(atob(stl.stl_base64), (c) => c.charCodeAt(0)); // e.g. to download
console.log(stlBytes.length === stl.stl_bytes); // true
const back = check(p.apply({ op: "import_stl", name: "vase_copy", data: stl.stl_base64 })).result;
console.log(back.import.watertight, back.import.triangles === stl.stats.tris); // true true
check(p.apply({ op: "delete_object", object: "vase_copy" }));
```

### Short replies

`reply: "brief"` on a command (or `{ op: "set_limits", default_reply:
"brief" }` for the session) makes each command answer in one short line,
and the reply end with a summary per object changed (`tris`, `shells`,
`boundary_loops`, `bbox`; floats rounded, boxes outwards). A failed brief
batch keeps what ran before the failing command and says
`rolled_back: false` (`s.undo()` reverts it); `check` works on both;
base64 payloads are elided (use `exportGlb()` for bytes).

```js
const lamp = [
  { op: "create_primitive", kind: "cylinder", name: "lamp", radius: 0.05, height: 0.6, segments: 12, center: [5, 0.3, 0] },
  { op: "select", object: "lamp", select: { tag: "top" } },
  { op: "extrude", object: "lamp", distance: 0.1 },
];
const full = check(p.apply(lamp));
check(p.undo());
const brief = check(p.apply(lamp.map((c) => ({ ...c, reply: "brief" }))));
console.log(brief.objects[0].name, brief.objects[0].shells, brief.objects[0].bbox); // "lamp" 1 [[4.95, 0, -0.05], [5.05, 0.7, 0.05]]
console.log(JSON.stringify(brief).length * 4 < JSON.stringify(full).length); // true
```

### Checkpoints: try an edit, keep it or go back

`checkpoint` saves the whole scene by name; `restore` brings it back (one
undo step; the checkpoint stays). Cheap (unchanged objects are shared) and
bounded (512 MB, 64; over fails with `checkpoint_limit`). Use them instead
of counting undo steps.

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

An unknown name fails with `unknown_checkpoint` (`available` lists the names).

### The schema, for tool definitions

`meshforge.schema()` returns every op with its typed fields (type,
required, default, range, enum, doc), an example and a summary, plus the
selector, edge selector, modifier and error-code tables.

```js
const schema = meshforge.schema();
const revolveSpec = schema.ops.find((o) => o.op === "revolve");
console.log(revolveSpec.fields.filter((f) => f.required).map((f) => f.name)); // ["profile"]
console.log(schema.edge_selector.edges_rules); // ["border", "between", "vertical", "horizontal", "boundary"]
```

JSON Schema or GBNF for tool definitions: `meshforge ops --format json-schema|gbnf` (CLI, docs/cli.md).

## Show it in three.js

`meshData` returns indexed triangles (normals as in a glb export, grouped
by material, modifiers applied; `unknown_object` throws). `toThree` makes a
`THREE.Mesh` with one material per group, from the THREE you pass in: a
`MeshStandardMaterial`, a `MeshBasicMaterial` for an unlit material, or a
`MeshPhysicalMaterial` for one with extension factors (clearcoat, sheen, ...). The mesh looks like the same object exported with `exportGlb()` and
loaded with GLTFLoader: textures, leaf cut-outs and blending, vertex colours,
double-sided faces and glow included (since 0.7.0; before, plain colours
only). Two differences: a face without a material is light grey, where
GLTFLoader shows its white metal, and KTX2 images are not decoded.
Positions are in the scene, not in the object's own frame: to turn a
`vehicle`'s wheels about their hubs, use the nodes of the GLB.

Light the scene from every side, or faces seen from below render black: a `HemisphereLight` with a light ground colour (e.g. `0xe6ebf5, 0x8c8a84`), a sun, a soft fill `DirectionalLight` from below and behind, and for metals an environment (`RoomEnvironment` through `PMREMGenerator`, where `three/addons/` is available), as `examples/partii-jam/game.js` and `web/app.js` do.

```js
const scene = new THREE.Scene();
let crateMesh = meshforge.toThree(THREE, s.meshData("crate"));
scene.add(crateMesh);

// After more edits, update the same mesh in place (old geometry and materials are disposed):
check(s.apply({ op: "select", object: "crate", select: { faces_facing: [0, 1, 0] } }));
check(s.apply({ op: "extrude", object: "crate", distance: 0.05 }));
meshforge.toThree(THREE, s.meshData("crate"), { mesh: crateMesh });
```

**Textures** are decoded in the background: `toThree` returns at once with
plain colours (a cut-out or see-through material stays hidden), and each
material gets its textures when they are ready. `texturesReady(mesh)` waits
for that, say before a loading screen goes away or a screenshot is taken. It
never rejects; `failed` lists images that could not be read (one at a URL is
asked for again by a later `toThree` that needs it, at the earliest 1 second
after it failed; that wait doubles with each failure, up to 60 seconds, and no
request is made without a call). Later calls with
the same images have their textures at once: each image file leaves wasm
once, is decoded once and is shared by all meshes, and an image you replace
under the same name shows on the next refresh (`toThree(..., { mesh })`): the
old picture stays until the new one is decoded.

**Cloning:** await `texturesReady(mesh)` before you clone its materials. A
clone made earlier gets no textures, except the base colour picture of a
cut-out or see-through material.

```js
const props = meshforge.session({ maxFaces: 5000 });
check(props.apply({ op: "asset", kind: "barrel", name: "barrel", center: [2, 0, 0] }));
const barrelMesh = meshforge.toThree(THREE, props.meshData("barrel"));
scene.add(barrelMesh);
const textures = await meshforge.texturesReady(barrelMesh);
console.log(textures.loaded > 0, textures.failed.length); // true 0

// Your own material options win over the object's: this one is drawn without pictures.
const plain = meshforge.toThree(THREE, props.meshData("barrel"), { material: { map: null, vertexColors: false } });
props.free(); // the meshes stay
```

Where images cannot be decoded (Node), or if you pass a hand-picked THREE
without `Texture`, `Source`, `Vector2`, `SRGBColorSpace` or the wrap and filter
constants, `toThree` still works, without textures (`failed` says why). For your own renderer, `meshData` carries it all: `materials[i].gltf`
is the glTF material, its texture indices point into `textures`, those into
`images` (`bytes`: the PNG or JPEG file, shared between calls, so do not
change or transfer it), and `colors`, `tangents` and `extraUvs` are vertex data.

**Picking a face:** `mesh.userData.triFaces[hit.faceIndex]` is the
meshforge face id. With modifiers, pick on `s.meshData(name, { cage: true })`.

```js
const ray = new THREE.Raycaster(new THREE.Vector3(0, 5, 0), new THREE.Vector3(0, -1, 0));
crateMesh.updateMatrixWorld();
const hit = ray.intersectObject(crateMesh)[0];
const faceId = crateMesh.userData.triFaces[hit.faceIndex];
check(s.apply({ op: "extrude", object: "crate", faces: [faceId], distance: 0.05 }));
```

## Heavy work in a Worker

Big booleans, bevels, decimate and auto-weights can take longer than a
frame. `meshforge.worker()` runs the same API in a Worker, every method
returning a Promise; write `await` everywhere and the code works on both.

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

The worker starts as a same-origin `blob:` module, so it works from Partii's shared origin; if a CSP blocks `blob:` workers, `worker()` rejects with `worker_error`: use the main-thread API.

## Dispose what you are done with

The garbage collector frees neither meshforge memory nor three.js GPU
buffers. Dispose a removed mesh's geometry and materials (`toThree(..., {
mesh })` does it when it replaces them; textures go with the last material
that uses them, so do not dispose those yourself), `s.free()` sessions (using one
afterwards throws `freed`), `mf.terminate()` workers. Wasm memory never
shrinks but freed memory is reused; `meshforge.memoryBytes()` shows leaks.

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

Sessions cap faces per object (`maxFaces`, default 200000) and in all
(`maxTotalFaces`, default 1000000). Going over fails **before** allocating,
with `budget_exceeded`, and changes nothing. **On phones** use `{ maxFaces:
5000, maxTotalFaces: 20000 }` (faces, not triangles: read `stats.tris`).
Bad options throw `invalid_argument`; they never fall back silently.

```js
// This block fails on purpose: it shows the budget error.
const small = meshforge.session({ maxFaces: 2000 });
const b = small.apply({ op: "create_primitive", kind: "uv_sphere", name: "huge", segments: 256, rings: 128 });
console.log(b.ok, b.error.code, b.error.limit, b.error.limit_kind, b.error.field); // false "budget_exceeded" 2000 "object" "segments"
console.log(b.error.hint); // "lower segments/rings; or raise the limit (2000) with meshforge.session({ maxFaces: N }), or s.apply({\"op\":\"set_limits\",\"max_faces\":4000}) before this command"
console.log(small.limits()); // {maxFaces: 2000, maxTotalFaces: 1000000, totalFaces: 0}
small.free();

try {
  meshforge.session({ max_faces: 10 });
} catch (err) {
  console.log(err.code, err.error.hint.startsWith("did you mean 'maxFaces'?")); // "invalid_argument" true
}
```

## Errors

Failed replies carry `error.code` (`ErrorCode` in meshforge.d.ts),
`message`, and when they apply `field`, `valid_range`, `reason`, `expected`
and `hint` (what to do instead, often with an example). **Read `error.hint`
first**; nothing changed. In a batch, `failed_index` names the failed
command; the ones before it stayed applied.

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

Calls that return data throw `MeshforgeError` (`code`, `error`):
`unknown_object`, `invalid_argument`, `freed`, `not_initialized`,
`init_failed`.

```js
// This block fails on purpose: exportGlb throws for a name that does not exist.
try {
  s.exportGlb("nope");
} catch (err) {
  console.log(err instanceof meshforge.MeshforgeError, err.code); // true "unknown_object"
}
```

## Performance

Timings for 0.3.0 in headless Chromium: docs/releases/0.3.0.md, "Runtime
performance" (`node web/runtime/test/jam-headless.mjs` prints them).

Tips: batch commands in one `apply([...])` call; call `meshData` once per
frame at most, only for objects in `changed_objects`; reuse the mesh with
`toThree(THREE, data, { mesh })`; keep budgets low; `s.free()` sessions you
are done with.

## Cloth: a garment on a moving body

`meshforge.cloth()` (since 0.6.0) simulates a garment frame by frame for a
live preview: give it the garment mesh, the colliders it rests on (a
mannequin or a body, closed triangle meshes) and pins (vertices held in
place, or bound to a collider's surface, like a collar on a mannequin).
Then, each frame, move the colliders and `step()`. `positions` and
`normals` are `Float32Array` views (x, y, z per vertex, in the garment's
vertex order) straight into the solver's memory, valid until the next
step: copy them into your `BufferGeometry` (`attr.array.set(...)`, one
memcpy) and set `needsUpdate`. `meshforge-cloth.js` is the same API in a
small cloth-only build (no sessions). Units are metres, kilograms and
seconds; Y is up.

```js
import meshforge from "meshforge";

await meshforge.init();
// A 30 cm square of cloth (11 x 11 vertices, 100 quads), 2 cm above a 20 cm box.
const n = 11;
const positions = [];
const indices = [];
for (let j = 0; j < n; j++) for (let i = 0; i < n; i++) positions.push(-0.15 + 0.03 * i, 0.12, -0.15 + 0.03 * j);
for (let j = 0; j + 1 < n; j++) for (let i = 0; i + 1 < n; i++) indices.push(j * n + i, (j + 1) * n + i, (j + 1) * n + i + 1, j * n + i + 1);
const corner = (k) => [k & 1 ? 0.1 : -0.1, k & 2 ? 0.1 : -0.1, k & 4 ? 0.1 : -0.1];
const sides = [[0, 4, 6, 2], [1, 3, 7, 5], [0, 1, 5, 4], [2, 6, 7, 3], [0, 2, 3, 1], [4, 5, 7, 6]];
const box = { positions: [0, 1, 2, 3, 4, 5, 6, 7].flatMap(corner), indices: sides.flatMap(([a, b, c, d]) => [a, b, c, a, c, d]) };

const cloth = await meshforge.cloth({
  mesh: { positions, indices, faceSizes: new Array(100).fill(4) },
  colliders: [box],
  pins: [{ vertices: [60], collider: 0 }], // the centre rides on the box
  preset: "cotton",
  substeps: 8,
  fps: 30,
});
console.log(cloth.backend, cloth.vertexCount, cloth.indices.length); // "cpu" 121 600
for (let f = 1; f <= 30; f++) {
  // The box turns about Y: its pose at the end of this frame, a column-major
  // 4x4 (THREE.Matrix4.elements works as is).
  const a = 0.03 * f;
  cloth.setColliderTransform(0, [Math.cos(a), 0, -Math.sin(a), 0, 0, 1, 0, 0, Math.sin(a), 0, Math.cos(a), 0, 0, 0, 0, 1]);
  await cloth.step(1);
  // In a game: geometry.attributes.position.array.set(cloth.positions), the
  // same for normals, then needsUpdate = true on both.
}
const report = cloth.report();
console.log(cloth.frame, cloth.positions.length, report.penetrations, report.pins_bound); // 30 363 0 1
cloth.free();
```

Options: `preset` (`cotton`, `silk`, `denim`, `leather`, `rubber`, `wool`,
`jersey`; `meshforge.clothPresets()` lists their numbers), or `density`,
`stretch`, `shear`, `bend`, `damping` over it; `substeps` (default 32) and
`fps` (default 24): the cost of a frame grows with `substeps` x vertices;
`thickness` (0.005 m), `friction` (0.5), `gravity`, `selfCollision`
(off) and `selfExclusion` (`"rings"`, the default, or `"rest"`: creases
held apart, slower; CPU only). `await cloth.untangle({maxRounds: 40})`
untangles a cloth that has passed through itself (CPU only; resolves to
`{before, after, moved, ...}`, crossing triangle pairs before and after;
bad options, too many rounds and a cloth whose untangle would pass the
cloth memory cap (field `mesh`) reject with `invalid_argument`).
Colliders are triangles (no `faceSizes`). `setColliderTransform`
takes an affine matrix (last row 0, 0, 0, 1); `setColliderPose(i,
positions)` takes a deformed body instead. `step(k)` runs k frames (at
most 100000) with the colliders moving linearly to their new pose
(`step(k, (frame, cloth) => ...)` reads each one); a `step()` called while
another is running waits for it, and a pose set after a `step()` call
applies after that step (in call order). Every pose is checked at the
call (`invalid_argument`). Should a backend still refuse a pose, the error
is `pose_refused`, whose `collider` is the refused collider's index: thrown
at the call when the pose applies directly (no step queued or running);
when it was queued, the next `step()` rejects with it (`others` lists any
more refused for that step) and the other colliders' poses still apply.
`step()` checks `frames` and `onFrame` first: a bad call rejects with
`invalid_argument` and keeps the refusal for the next `step()`. The garment's seams must be welded
(shared vertices), and its faces must form a clean surface: a mesh the
builder would repair (split vertices, drop degenerate faces, or cut an
edge between faces wound against each other) is refused
(`invalid_argument`).
Indices must be whole numbers (`1.5` or `NaN` is refused, not rounded).

`cloth.report()` gives the run so far: frames, rest, speeds, strain
(`max_strain`, `p95_strain`, and signed `max_stretch` / `max_compression`
with `worst_edges`, empty unless asked for), pins and penetrations.
`cloth.report({ worstEdges: 8, crossings: true })` lists the 8 edges
furthest from their rest length (`{a, b, rest, length, strain}`,
largest `|strain|` first) and adds `crossings: {count, pairs, complete}`:
the triangle pairs of `cloth.indices` (triangle `t` is indices
`3t..3t+3`) passing through each other now (triangles sharing an edge
are not tested; coplanar overlap is not counted), the first 16 pairs;
`complete` is false if the scan stopped at its cap: `crossingTests`
tested pairs, default 1,048,576 (at most about 80 ms on the worst
layouts; 1..16,777,216). About 13 ms on a 6k-vertex shirt (both measured in
node, boat VM bx_pq6y8ka3 at 841f057, 4 CPUs, 1-minute load 0.99 at the timed start).

`backend`: `"auto"` (the default) picks the best solver available, `"cpu"`
the wasm solver, `"gpu"` a GPU solver once one is in the build (until then
it throws `backend_unavailable`); `cloth.backend` says which one runs,
and `cloth.fallback` (also in `report()`) lists the backends `"auto"`
passed over and why. `step()` returns a promise so a GPU backend fits the
same calls.

A garment to simulate: `meshforge.garment({ kind: "tshirt", targetVertices: 6000, form })`
returns a T-shirt sewn from a pattern (front, back, two set-in sleeves;
smooth outlines, welded seams, even triangles) placed around `form` (a
closed triangle mesh facing +Z, centred on the Y axis; default: the
built-in dress form): pass `{ positions, indices }` as `mesh` and `pins` as
`pins: [{ vertices: shirt.pins, collider: 0 }]`. Sizes (metres): `chest`,
`length`, `sleeveLength`, `cuff`, `neckWidth`, `neckDepth`,
`backNeckDepth`, `shoulderWidth`, `shoulderDrop`, `armholeDepth`,
`capHeight`. `render` carries per-panel vertices with pattern UVs and the
distance to the hem, cuffs and neckline, for drawing folded hems
(web/cloth/look.js); `report` the vertex count and how far the placed
edges are from their pattern lengths. The same shirt is the `garment`
command in sessions.

To rest the shirt at its cut lengths instead of the slightly strained
shape it is placed in, add `rest: { pattern: shirt.pattern }` to
`cloth()` (as `cloth_simulate`'s `rest_from_pattern`): every edge rests at
its length in its pattern panel, flat inside each panel, so it settles
under its own weight. `seamBendDeg` gives the seams a rest angle;
`rest.positions` (x, y, z per vertex) gives a rest shape of the same mesh
instead; `bend` (`"flat"`, `"start"`, `"rest"`) picks the rest angles and
`bendModelFrom` (`"target"`, `"start"`) the bending model. The rest is
checked when the cloth is made (`invalid_argument`, `error.field` such as
`rest.pattern`) and adds about 0.5 KiB per vertex to the memory budget.

Speed and the demo page (a T-shirt on a turning dress form, presets,
substeps, ms per step): web/cloth.html and web/cloth/README.md.

## Characters: the weights-only build

For skinning only, import `meshforge-weights.js` (a third of the
download; `session()` throws `not_in_build`). Weights calls take glb bytes
and return `{ok, ..., glb}`; the full build has them too.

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

Load the result with GLTFLoader from your game's own dependencies. These
calls are heavy: run them in `meshforge.worker()` (`await mf.autoWeights(...)`).
