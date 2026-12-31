# meshforge command API

This page is for agents (and the people writing them) that drive meshforge
through JSON commands. The same contract works natively
(`meshforge::command::Session::apply_json`) and in the browser
(`meshforge-wasm`, `Session.apply_json`).

## How it works

* A **session** holds named **objects** (polygon meshes) and **skeletons**.
  Each object has its own **selection** (a set of face ids or vertex ids).
* Send one command as a JSON object with an `"op"` field, or several as a
  JSON array (applied in order; it stops at the first failure, and earlier
  commands stay applied).
* Every reply is JSON:
  * success: `{"ok":true,"result":{...}}`, or for an array
    `{"ok":true,"results":[...]}`;
  * failure: `{"ok":false,"error":{"code":"...","message":"...", ...}}`. For
    an array, `results` holds the results that succeeded and `failed_index`
    names the command that failed.
* **A failed command changes nothing.** Read `error.message`: it says what is
  wrong and what to do (for example
  `face 12 does not exist; mesh 'a' has 6 faces (ids 0..5)`).
* Unknown fields are errors, so a misspelled argument never silently falls
  back to a default.

### Conventions

* **Y is up.** The front of a face is the side its normal points to; faces
  are wound counter-clockwise seen from the front. Units are whatever your
  engine uses (glTF assumes metres).
* **Ids are stable.** Face and vertex ids are slot numbers. Deleting never
  renumbers anything, and new elements always get fresh ids, so ids from an
  earlier result stay valid. A fresh primitive or import has ids
  `0..faces-1` and `0..vertices-1`. (If a result ever says
  `"renumbered":true`, old ids are void; query again.)
* **You do not need ids.** Use `select` to name geometry by tag, direction,
  region or topology (`{"tag":"top"}` = the faces tagged top,
  `{"faces_facing":[0,1,0]}` = the upward-facing faces), then run edit
  commands without `faces` / `vertices`; they act on the current selection.
  Name edges with an edge selector instead of vertex pairs
  (`{"edges":"border","of":{"tag":"top"}}` = the top rim). See "Tags".
* Commands that create faces select the new ones where it makes sense
  (extrude selects the extruded caps), so the next `transform` moves them.
* **Undo** covers every command that changes geometry or objects. `select`
  and `query` are not recorded. Undo restores the selection that went with
  the geometry.
* Stored normals are dropped when geometry changes. `export_glb` writes
  normals per its `normals` option (default `object`: the object's shading,
  see "Shading and normals"; for an object never shaded, `auto`: hard edges
  where faces meet at more than 30 degrees, so a crate stays crisp and a
  sphere stays round). `"normals":"keep"` writes the normals of an unedited
  import.
* **Face budget.** Every command that adds faces predicts the face count of
  the object it will produce from its arguments, *before* allocating
  anything. Over the session's `max_faces` (default 200000, see
  `set_limits`) it fails with `budget_exceeded` and changes nothing:
  `{"code":"budget_exceeded","op":"create_primitive","estimated_faces":16777216,"limit":200000,"field":"segments","hint":"lower segments/rings","message":"..."}`.
  Commands that do not add faces (transform, delete, merge, ...) never hit
  it. An object counts with its modifiers: an edit of its mesh that would take
  the whole stack over `max_faces` is refused too (`subdivide` under an `array`
  of 300 multiplies all 300 copies). The faces the modifiers really make
  decide; `estimated_faces` is that count, or an estimate where the work was
  stopped before a stage that would make more than 4 times `max_faces` (at most
  4 million more than it). The `hint` names what helps, the best first: fewer
  copies, fewer levels, taking the modifier off; the `message` adds the higher
  limit. An object that is over already, because the limit was lowered, can
  still be moved, painted, separated or made smaller, but not made larger.
  `decimate` is judged by triangles there: it makes triangles of quads, so
  under an `array` a smaller model can have more faces, also more than
  `max_faces`. It is refused if the triangles do not get fewer, if a stage
  would pass the 4 times above, or if the mesh itself would go over
  `max_faces`.
  Imports are checked from the file header before decoding, and fail
  with `budget_exceeded` (field `data`) too.
* **Session face budget.** `max_total_faces` (default 1000000, at most
  67108864) caps the faces of all objects together, counting each object's
  evaluated modifier stack. A command that would push the total over it
  fails with the same `budget_exceeded`, with `"limit_kind":"total"` (the
  per-object limit says `"limit_kind":"object"`):
  `{"code":"budget_exceeded","op":"duplicate","limit_kind":"total","estimated_faces":6400,"limit":5000,"field":"object","hint":"delete_object or decimate objects you no longer need, or make this one smaller","message":"..."}`.
  An edit counts only the change to its object (subdividing one object
  counts its growth), `join` without `keep_sources` replaces its sources,
  and a command that leaves the total no higher than it was always runs.
* **Coordinate limit** (since 0.5.0). Sizes, radii, distances, offsets, scales and
  positions must be finite and within ±1e9 (`meshforge::MAX_COORDINATE`);
  beyond that `f32` positions lose all precision and products of two of
  them overflow. Most larger arguments are an `invalid_argument` naming
  them (e.g. `size_y`, `center`, `distance`, `noise.frequency`); the rest
  come back as field `result` (below). A command whose
  result would put any coordinate of an object (its mesh or its evaluated
  modifier stack) outside ±1e9, or make one not a number (a scale applied
  twice, many array copies far apart, noise on a huge grid), fails with
  `invalid_argument`, field `result`, and changes nothing:
  `{"code":"invalid_argument","field":"result","valid_range":"every coordinate within -1e9..=1e9","hint":"sizes, offsets, scales and positions are in scene units ...","message":"..."}`.
* **Warnings.** A command that does nothing, or leaves something you
  probably did not want, still succeeds but says so in `warnings`: a
  selection that matched nothing, extruding a whole closed surface, a zero
  distance or amplitude, a merge that merged nothing, an identity
  transform, a mirroring negative scale.

### What every result contains

| field | when |
|---|---|
| `op` | always |
| `object` | the object acted on |
| `created_objects`, `deleted_objects` | objects added / removed |
| `changed_objects` | objects whose geometry changed (a viewer redraws these) |
| `new_faces`, `new_vertices` | ids created by this command |
| `deleted_faces`, `deleted_vertices` | ids deleted by this command |
| `ids_truncated` | an id list above was cut at 50 entries; `id_counts` gives each cut list's full length (e.g. `{"new_faces":80}`) |
| `id_counts` | with `ids_truncated`: the full length of each list that was cut |
| `moved_vertices` | `transform`, `displace`, `shrinkwrap`, `snap_to_surface`, `place`, `align`, `cloth_simulate`: how many vertices moved |
| `counts` | `{vertices, edges, faces}` of `object` afterwards |
| `selection` | `{domain, count, ids}` of `object` afterwards; over 50 ids, `ids` holds the first 50 and `"truncated":true` (`count` stays exact) |
| `stats` | `{tris, vertices, faces, bbox}` of `object` afterwards, all of what export writes: the evaluated stack when `object` has modifiers, and then `cage_tris`, `cage_vertices`, `cage_faces` and `cage_bbox` describe its own mesh (the cage, which edits and selectors act on; `counts` above are the cage's too); for `export_glb` `{tris, vertices, bbox, glb_bytes}` of the file (vertices after splitting at seams and hard edges) |
| `path` | `export_glb`: the `path` you passed (the CLI writes the file there) |
| `hidden` | `set_visibility`: whether `object` is now hidden from export |
| `limits` | `set_limits`: `{max_faces, max_total_faces, total_faces}` |
| `material`, `assigned_faces` | `set_material`: `{name, index, color, metallic, roughness}` plus any texture maps, `emissive`, `alpha_mode`, ... it has, and how many faces got it |
| `text` | `create_text`: `{glyphs, lines, width, height, drawn, missing, font, bevel, bevel_reduced}` |
| `curve` | `curve_create`, `curve_edit`, `query` of a curve object: `{length, spline_count, splines, flat, twist}` |
| `font` | `load_font`: `{name, family, glyphs, units_per_em, cap_height_em, bytes, loaded}` |
| `image` | `load_image` and the `bake_*` ops: `{name, mime, width, height, bytes, uri?, loaded}` |
| `bake` | `bake_*`: `{map, width, height, samples, baked_texels, margin_texels, coverage, occluder_triangles}` plus `mean` (AO, thickness), `misses`, `height_image`, `height_range` (normal) or `scale` (curvature) |
| `lightmap` | `bake_lightmap`: `{images, objects, size, samples, bounces, scene_triangles, max_value}` |
| `texture` | `generate_texture`: `{width, height, seed, tileable, projection, uv_coverage?, images: [{name, map, bytes}], ms}` |
| `painted_corners` | `paint_vertex_colors`: face corners painted |
| `modifiers` | modifier commands: the stack, per-stage reports, evaluated counts |
| `query`, `glb_base64`, `glb_bytes` | output of `query` / `export_glb` |
| `uv` | `uv_unwrap`, `uv_relax`, `uv_lightmap`, `uv_stitch`, `uv_align`: charts, seams and quality numbers |
| `udim` | `uv_udim`: `[{tile, islands, efficiency}]` per tile used |
| `texel` | `uv_texel`: `{layer, resolution, islands, mean, min, max, cv, cv_before}` |
| `seams`, `pins` | `mark_seam` / `uv_pin`: `{changed, total}`: edges (corners) whose flag changed, and how many the object has now |
| `shading` | the shading commands (`shade_*`, `mark_sharp`, `clear_sharp`, `weighted_normals`, `set_normals`, `recalculate_normals`, `flip_normals`): `{changed, flat_faces, smooth_faces, sharp_edges, custom_normals}`, plus `flipped` and `regions` |
| `reverted`, `reapplied` | `undo`: labels of the steps reverted; `redo`: labels of the steps re-applied |
| `history` | `{undo, redo}`: steps available |
| `new_tags` | face tags `object` has now that it did not have before (`extrude`: `["extrude_wall","extruded"]`; a new user tag). `create_primitive` does not list its positional tags (see "Tags") |
| `fit` | `shrinkwrap`: `{target, moved, max_displacement, flipped, flipped_faces, missed}` |
| `cloth` | `cloth_simulate`: `{material, frames, seconds, at_rest, rest_frame, rms_speed, max_strain, p95_strain, max_stretch, max_compression, worst_edges, crossings, pinned, penetrations, max_penetration, target_distance, colliders, moving, pins_bound, pin_drift}` |
| `garment` | `garment` (kinds `tshirt`, `cap`): `{kind, vertices, triangles, pins, spacing, p95_strain, max_strain, panels, waist_inset, crossings, crossings_complete (only when false), neck_stretch}` (`waist_inset`, `crossings`, `crossings_complete`, `neck_stretch`: tshirt; the cap gives `crossings` and `neck_stretch` 0 and leaves `crossings_complete` out), and for `cap` `edges` (`{"panel.edge": [vertex ids]}`) and `cap {pattern_circumference, circumference, band_stretch, seam_stretch, block_height, crown_height, band_radius, band_scale, seams, ripple_rms, ripple_max, ripple_sign_changes, head_top, stand_off, head_gap_mean, head_gap_max, head_contact, back_head_contact, p95_compression, seam_turn_max, roughness_seam, roughness_off_seam, cut_lines}` |
| `shape_keys` | `shape_key_*`: `{keys: [{name, value, relative_to, slider, mute, max_offset, moved_vertices}], blend_max_offset}` (`shape_key_mirror` adds `mirrored`, `unmatched`) |
| `action` | `keyframe`, `sample_action`, `delete_action`, `import_gltf`: `{name, fps, duration, channels, keys, targets, actions}` (`sample_action` adds `time`, `posed`) |
| `constraints` | `constraint_add`, `constraint_set`, `constraint_remove`: `{skeleton, list, order, joints, objects?}` |
| `snap` | `snap_to_surface`: `{target, point, normal, translate, rotation_deg}` |
| `poke_through` | `check_poke_through`: `{against, clean, vertices, inside, max_depth, samples, crossings, crossing_points}` |
| `hull` | `convex_hull`: `{object, hull_vertices, triangles, faces, interior_points}` (`triangles` before `join_triangles`, `faces` after) |
| `placement` | `place`, `align`: `{on, moved}`; `place` adds `gap_closed`, `sink`, `contact_points`, `embed_max`, `missed`, `rotation_deg` |
| `contacts` | `check_contacts`: `{objects, ground, tolerance, contact, intersecting, gap, floating, pairs}` (brief replies leave `pairs` out) |
| `face_groups` | `sweep`, `pipe`: face id ranges `[first, count]` by part: `side`, `inner` (a hollow pipe's inner wall), and on open paths `cap_start`, `cap_end` |
| `objects`, `applied`, `redo` | brief replies only, at the top level: see "Brief replies" |
| `warnings` | non-fatal notes: no-ops (a zero-width bevel, an empty selection), a clamped bevel width, repairs on import, ... |

Fields that do not apply are left out.

### Brief replies

Full results repeat counts, selection, stats and history for every
command, which adds up in a batch. For agent loops, add `"reply":"brief"`
to a command (or set it for the session with
`{"op":"set_limits","default_reply":"brief"}`; the CLI uses brief replies
for every command by default, `--full` or a command's `"reply":"full"`
opting out; the Rust and JS `Session` APIs stay full by default). Then:

* each command's result is **one short line**: `op`, `object`, `"ok":true`,
  `new` / `deleted` (object names), `selected` (a count only, such as
  `{"faces":4}`, when the selection is not empty), `new_tags` (when
  non-empty), `closed`, `warnings`,
  `renumbered`, and the payload the command
  exists for: `query`, `uv`, `edges` (bevel), `limits`, `checkpoints`, `import`, `points`, `path_length`,
  `text`, `font`, `material`, `assigned_faces`, `tagged_faces`, `fit`, `snap`, `poke_through`, `hull`, `shading`, `glb_bytes`, `stl_bytes`,
  `path`, `stats` (`export_glb` only), `reverted`, `reapplied`, `hidden`
  (`set_visibility`; in a batch such a line is dropped, as the `objects`
  summary shows the flag).
  `glb_base64` and `stl_base64` read `"elided: reply full"`: ask with
  `"reply":"full"` for the bytes `face_groups` (sweep, pipe, revolve, loft) is
  left out: select parts by tag; a `points` path over 64 points reads
  `"elided (N): reply full"` (`path_length` stays);
* in a batch, **lines that only echo the request are left out**: a line
  is kept only when it has news, that is `warnings`, a payload (`query`,
  `uv`, `limits`, `checkpoints`, `import`, `points`, `text`, `font`,
  `glb_bytes`, `path`, `stats`, `reverted`, `reapplied`, `tagged_faces`,
  ...), the count of a `select`, `closed: false` or `assigned_faces: 0`.
  A line carrying only `new`, `deleted`, `material`, `assigned_faces`,
  `closed: true`, `new_tags` or (for ops other than `select`) `selected` is
  dropped; `renumbered` (old ids are void) keeps it, and so do `new` /
  `deleted` names the `objects` summary leaves out. Then `"applied":n` counts the commands that ran
  and each kept line carries its `index` in the batch. A batch where every
  line has news keeps them all, without `applied` or indices. Results a
  command asked in full (`"reply":"full"`) are never dropped;
* the reply ends with **one summary per object** the command or batch
  changed, as it is afterwards: `"objects":[{"name","tris","shells",
  "boundary_loops","bbox":[min,max]}]` (of what export writes, so with
  modifiers evaluated; the CLI lists `boundary_loops` only when it is
  above 0, that is for an open object: absent = closed), plus
  `"hidden":true` for an object hidden from export (`set_visibility`), or `{"name","deleted":true}`. An object whose mesh,
  modifiers and visibility did not change (a `query`, a `select`, a `tag`) is left
  out; one made and deleted in the same call is listed as deleted only
  when a command gave it its `"name"`; with nothing changed there is no
  `objects`. Then `redo` when there are steps to redo. The undo depth is
  not in brief replies (full results carry `history`);
* **floats are rounded**: 5 significant digits on a line (`0.96282`), 7 in
  a `query` payload; a box (`bbox`, `cage_bbox`, `bind_bbox`, or `min` /
  `max`) is rounded outwards (min down, max up) to 5 digits of its own
  extent, in a `query` payload too (so a query box reads like the
  `objects` summary's, without `f32` noise such as `0.8999998`; a query
  box's `center` and `size` get the same decimal places): a 1.2 m part at
  x = 12345 reads `12345.0727..12346.2671`; a value is written as an
  integer only when it is whole; a component of a named vector
  (`position`, `normal`, `centroid`, `center`, `size`, `min`, `max`,
  `bbox`, `points`) under 1e-6 reads `0`. Full results keep every digit.
  Because a brief box keeps 5 digits of its own size, a gap or overlap
  smaller than that (a 2 m part's 0.1 mm contact) does not show in it:
  measure contacts with `check_contacts`, or ask `"reply":"full"` / `--full`.

Id lists, counts and selections are left out: chain with selections (an
edit selects its result) or `query` when you need them. A **failed
batch** in a `Session` keeps what ran before the failing command (`undo`
reverts it): its brief reply has the lines, `applied` and `objects` of
that, `failed_index`, the `error` and `"rolled_back": false`. The CLI
saves nothing on failure, so there the batch is rolled back and the
reply is only `failed_index`, the `error` and a `note`. The error keeps `code`, `message`, `field` and the fix in `hint`; a parse
error names the field and lists what it takes once, in `message` (the
parser's `detail` and a `one of ...` `expected` are left out, as they
repeated it). `"reply":"full"` on a command overrides a brief session.

Brief replies stay small however long the batch:

* a batch keeps its **last 50 lines**, plus every line with `warnings`;
  when lines are left out, the list starts with
  `{"truncated":n,"hint":"reply full, or query"}` and each kept line
  carries its `index` in the batch;
* `objects` keeps the **last 32 summaries**, after the same marker;
* each list in a `query` payload (`objects`, `skeletons`, `faces`,
  `vertices`, `selection.ids`) keeps its first 32 entries, and the payload
  gets `"brief_truncated":{"truncated":n,"hint":"reply full, or query"}`;
* a brief `query` is lean: `counts` has `vertices`, `faces`, `triangles`,
  `shells` and `boundary_loops` (no `edges`; `vertex_slots` /
  `face_slots` only when deleted ids leave holes, that is when they differ
  from the live counts; `evaluated` without `edges`), and `bbox` is left
  out when the reply's `objects` summary carries the same box for that
  object (a box that changed after the query stays).

`error` and `warnings` are never cut.

```json
{"op":"create_primitive","kind":"cube","name":"probe","reply":"brief"}
```

Reply (library `Session`): `{"ok":true,"result":{"op":"create_primitive","object":"probe","ok":true,"new":["probe"]},"objects":[{"name":"probe","tris":12,"shells":1,"boundary_loops":0,"bbox":[[-0.5,-0.5,-0.5],[0.5,0.5,0.5]]}]}`

A batch (a single command keeps its line):

```json
[
  {"op":"create_primitive","kind":"cube","name":"step_demo"},
  {"op":"select","object":"step_demo","select":{"faces_facing":[0,1,0]}},
  {"op":"extrude","object":"step_demo","distance":0.5}
]
```

Reply (the CLI's default): `{"ok":true,"results":[{"op":"select","object":"step_demo","ok":true,"selected":{"faces":1},"index":1}],"applied":3,"objects":[{"name":"step_demo","tris":20,"shells":1,"bbox":[[-0.5,-0.5,-0.5],[0.5,1,0.5]]}]}`

The CLI's brief reply is leaner than the library's: it leaves out an
empty `results` list, and an object summary lists `boundary_loops` only
for an open object (absent = closed). The library's brief reply above
would also carry `"boundary_loops":0`. When the call ran a scene-wide
`query` (`"objects":"*"` or a list of names), the CLI does not describe
an object twice: its summary entry drops each field the object's
`query.scene` row already gives with the same value (`bbox`, `tris`,
`shells`), an entry left with only its name is dropped, and `objects` is
left out when no entry remains. So a batch that ends with
`{"op":"query","objects":"*","include":["counts","bbox","closed"]}` replies
with the table alone; a field that changed after the query stays in the
summary. `--full` keeps everything.

A 10-command chair batch (seat, bevel, four legs, back, join) replies in
4,663 bytes in full and 330 bytes brief in the library (about 1,170 vs
80 tokens, estimated as bytes / 4): every line only echoed its command,
so the library's brief reply is `applied`, an empty `results` and the
summary; the CLI's reply leaves out the empty `results` and the closed
objects' `boundary_loops` too, so it is only `applied` and the summary.

## Commands

Every `json` block below is a complete, valid command. Optional fields
show their default in the description.

### create_primitive

Adds an object. `kind`: `cube` (`size` 1, or `[x, y, z]` for a box of
that extent), `grid` (`nx` 1, `ny` 1,
`size_x` 1, `size_y` 1; lies in XY facing +Z), `uv_sphere` (`radius` 0.5,
`segments` 16, `rings` 8), `cylinder` along Y (`radius` 0.5, `height` 1,
`segments` 16, `capped` true), `cone` along Y with the apex up (`radius`
0.5, `height` 1, `segments` 16, `capped` true), `torus` around Y
(`radius` 0.5 to the tube centre, `minor_radius` 0.15 tube radius, below
`radius`; `segments` 24 around Y, `rings` 12 around the tube), `capsule`
along Y (`radius` 0.25, `height` 1 tip to tip, at least 2 x radius;
`segments` 16, `rings` 4 per rounded end). Every shape is centred on its
bounding box and has UVs. `center` moves it (default origin). `name`
defaults to the kind, made unique (`cube`, `cube.1`, ...). Passing a
parameter the kind does not take is an error. Face counts: cube 6, grid
nx x ny, uv_sphere segments x rings, cylinder segments + 2, cone
segments + 1, torus segments x rings, capsule segments x (2 rings + 1),
ico_sphere 20 x 4^(subdivisions - 1), circle 1 (or segments as a fan).

Since 0.6.0: `ico_sphere` (`radius` 0.5, `subdivisions` 2, 1..=10; 1 is the
icosahedron, each step splits every triangle in four and pushes the new
vertices onto the sphere; poles on Y) and `circle` (`radius` 0.5,
`segments` 32 vertices, in XZ facing +Y; `fill` `ngon` (one polygon,
default) or `triangle_fan` (a centre vertex and `segments` triangles)).
A circle is always filled: meshes here hold faces, not loose edges.

```json
{"op":"create_primitive","kind":"cube","name":"box","size":2}
```

```json
{"op":"create_primitive","kind":"cube","name":"plank","size":[1.2,0.05,0.3],"center":[0,0.5,0]}
```

```json
{"op":"create_primitive","kind":"cylinder","name":"pillar","radius":0.25,"height":3,"segments":24,"center":[2,1.5,0]}
```

```json
{"op":"create_primitive","kind":"cone","name":"leaves","radius":0.6,"height":1.4,"segments":8,"center":[0,1.4,0]}
```

```json
{"op":"create_primitive","kind":"torus","name":"tyre","radius":0.4,"minor_radius":0.12,"segments":24,"rings":12,"center":[3,0,0]}
```

```json
{"op":"create_primitive","kind":"capsule","name":"post","radius":0.1,"height":1.2,"segments":12,"rings":3}
```

```json
{"op":"create_primitive","kind":"ico_sphere","name":"pebble","radius":0.2,"subdivisions":3}
```

```json
{"op":"create_primitive","kind":"circle","name":"disc","radius":1,"segments":24,"fill":"triangle_fan"}
```

Result: `{"op":"create_primitive","object":"box","created_objects":["box"],"changed_objects":["box"],"counts":{"vertices":8,"edges":12,"faces":6},"selection":{"domain":"faces","count":0,"ids":[]},"stats":{"tris":12,"vertices":8,"faces":6,"bbox":{"min":[-1,-1,-1],"max":[1,1,1],"center":[0,0,0],"size":[2,2,2]}},"history":{"undo":1,"redo":0}}`

A cube's faces are 0: -Z, 1: +Z, 2: -Y (bottom), 3: +Y (top), 4: -X, 5: +X.
Rather than relying on that, select by tag: every primitive tags its faces
(`top`, `bottom`, `side`, `cap`, `front`, `back`, `left`, `right`; see
"Tags"; the reply does not list them, to stay short).

### rename_object

Renames an object; its geometry, selection, modifiers, materials, tags and
skin stay as they are, and later commands use the new name. Undoable
(`undo` brings the old name back). The new `name` must not be empty, and
no other object may have it (`object_exists`: pick another name);
renaming to the name the object already has changes nothing and adds a
warning. Nothing else holds an object's name: ops that take a second
object (`boolean` `with`, `transfer_weights` `from`, `join`) read it when
they run, and a skinned object keeps its skeleton (the skin names the
skeleton, not the object). A checkpoint keeps the name the object had when
it was made: `restore` brings that name back.

```json
{"op":"rename_object","object":"pillar","name":"column"}
```

Result: `{"op":"rename_object","object":"column","created_objects":["column"],"deleted_objects":["pillar"],"changed_objects":["column"],"counts":{...},...}`
(the new name in `created_objects`, the old one in `deleted_objects`, so
a viewer redraws the object under its new name); brief:
`{"op":"rename_object","object":"column","ok":true,"new":["column"],"deleted":["pillar"]}`.

### set_visibility

(since 0.6.0) Hides an object from export, or shows it again: the per-object switch
Blender calls render visibility. `"hidden":true` leaves the object out of
every `export_*` command (unless it passes `"include_hidden":true`);
`"hidden":false` shows it again. Nothing else changes: a hidden object
stays in the session, its mesh and modifier stack still evaluate, it is
still read as a `boolean` operand (command or modifier), and every other
op works on it as before. So a cutter that a live `boolean` modifier
uses can be hidden: the host still shows the cut, and the export holds
only the host.

```json
{"op":"set_visibility","object":"column","hidden":true}
```

```json
{"op":"set_visibility","object":"column","hidden":false}
```

Result: `hidden` (the flag now) and `changed_objects` with the object
(its geometry is unchanged: it is listed so a viewer can hide or show
it); setting the flag it already has changes nothing, warns and adds no
undo step. Undoable (`undo` restores the flag); checkpoints keep
it. `query` reports it: `"hidden":true` in a one-object query, in each
`query.scene` row and in the `objects` listing (absent when visible); a
brief reply's `objects` summary entry carries `"hidden":true` too.
`rename_object` keeps the flag; `duplicate` and `separate` copy it (a
copy or a piece of a hidden cutter is still a hidden cutter); `join`
makes a hidden object only when every source is hidden. Other ops that
make new objects (imports, generators) make visible ones. The CLI's
`--out` (every format) and `--preview` leave hidden objects out
too. Viewers decide themselves whether to draw hidden objects (the flag
only governs export). Unlike Blender's render visibility, bakes (`bake_*`
occluders and `bake_lightmap`'s scene), `place` and `check_contacts`
still see hidden objects.

### delete_object

```json
{"op":"delete_object","object":"column"}
```

Its transform and shape-key channels go with it (see `keyframe`). An `animal`
also takes along the far version, skeleton and clips it was made with, unless
something else uses them. What you made stays: a skeleton you bound the animal
to, and an action you added for its skeleton or a clip of its own you changed,
both with that skeleton; a warning says so. Undo restores all of it.

### select

Sets the object's selection. `select` holds exactly one of:

| key | selects |
|---|---|
| `faces_facing: [x,y,z]`, optional `within_deg` (10) | faces whose normal is within the angle of the direction |
| `in_box: {min, max}`, optional `domain` (`faces`) | faces whose centroid, or vertices (`"domain":"vertices"`) whose position, is inside the box |
| `faces: [ids]` | these faces |
| `vertices: [ids]` | these vertices |
| `all: true`, optional `domain` (`faces`) | everything |
| `none: true` | nothing |
| `invert: true` | everything not selected (same domain) |
| `grow: n` | n more rings: faces sharing a vertex with the selection / neighbouring vertices |
| `shrink: n` | n rings fewer |
| `tag: name` | faces carrying the tag (see "Tags"), e.g. `{"tag":"top"}` |

`mode` combines a new set with the current one: `replace` (default), `add`,
`subtract`, `intersect` (same domain only).

```json
{"op":"select","object":"box","select":{"faces_facing":[0,1,0],"within_deg":10}}
```

```json
{"op":"select","object":"box","select":{"faces":[0,1]},"mode":"add"}
```

```json
{"op":"select","object":"box","select":{"grow":1}}
```

```json
{"op":"select","object":"box","select":{"in_box":{"min":[-2,0.9,-2],"max":[2,2,2]},"domain":"vertices"}}
```

```json
{"op":"select","object":"box","select":{"tag":"side"}}
```

Result: `{"op":"select","object":"box","counts":{...},"selection":{"domain":"faces","count":1,"ids":[3]},...}`

A `tag` no face carries selects nothing, with a warning listing the tags the
object has; a name that is not a tag at all (`"tops"`) is an
`invalid_argument` (`field` `select.tag`) whose `valid_range` lists them.

### Tags

Faces carry tags: names that say what a face is, so you can select it
without ids or boxes. A face can have several. Tags follow their faces
through every edit: faces split by `subdivide`, `loop_cut`, `bevel` or a
boolean keep their parent's tags, `mirror`, `array`, `merge_by_distance`,
`join` and `duplicate` keep them, and `decimate` keeps them on the faces
that survive. Tags never change geometry or the exported file.

| tag | written by |
|---|---|
| `top`, `bottom` | cube +Y / -Y face; cylinder, cone, capsule ends; sphere and torus faces facing up / down |
| `side` | `create_text`'s walls; cube's four vertical faces; cylinder, cone and capsule walls; sphere and torus faces facing level; `sweep` / `pipe` walls (outer wall of a hollow pipe) |
| `cap` | cylinder and cone end discs, capsule hemispheres, `sweep` / `pipe` end caps |
| `front`, `back`, `left`, `right` | cube faces facing +Z / -Z / -X / +X (the front of a model faces +Z); a grid is `front`; `create_text`'s letter faces (+Z) and their backs (-Z) |
| `extruded` | `extrude`: the caps (they keep their other tags, so an extruded top is still `top`) |
| `extrude_wall` | `extrude`: the new side walls (no other built-in tags) |
| `inset` | `inset`: the inset faces (keeping their tags) |
| `inset_wall` | `inset`: the ring around them (keeping position tags such as `top`) |
| `bevel` | `bevel`: the new strips and corner patches (no other built-in tags); `create_text`'s bevel rings |
| `cut_wall` | `boolean` `difference` / `intersection`: faces that came from `with` (a drilled hole's walls; the cutter's own tags, built-in and user, are dropped). A `union` keeps `with`'s tags. |
| `inner` | `revolve`: sides hidden from outside along the radius (the inside of a mug, bowl or ring); `pipe`: the inner wall of a hollow pipe |
| `cap_start`, `cap_end` | `loft`: the first / last section's cap; `sweep` / `pipe` on an open path: the start / end cap (both also `cap`) |
| `side`, `cap`, `cap_start`, `cap_end` | `helix` tube: the tube wall is `side`; its start and end discs are `cap` plus `cap_start` / `cap_end` |
| `side`, `top`, `bottom`, `cap` | `thread`: the threaded wall is `side`; the end discs are `cap` plus `top` / `bottom` |

`revolve` also writes `side`, and `top` + `cap` / `bottom` + `cap` on its caps. The selector names `cap_top` and `cap_bottom` match faces that are both `cap` and `top` (or `bottom`): a revolved vase's lid, a cylinder's or thread's end disc.

Add your own with `tag` / `untag` (e.g. `handle`; at most 64 per object).
Edit replies list tags the object did not have before in `new_tags`, and
`query` reports `tags` (each tag present with its face count) with
`"include":["tags"]` and each face's `tags` in `faces`. Modifiers keep tags on the faces they
copy or split but do not add op tags (a bevel modifier's strips are not
tagged `bevel`).

```json
[
  {"op":"create_primitive","kind":"cylinder","name":"mug","segments":24},
  {"op":"select","object":"mug","select":{"tag":"top"}},
  {"op":"inset","object":"mug","thickness":0.05},
  {"op":"extrude","object":"mug","distance":-0.8},
  {"op":"bevel","object":"mug","select":{"edges":"border","of":{"tag":"inset_wall"}},"width":0.01}
]
```

**Edge selectors** name edges by rule wherever a command takes edges:
`bevel` and `loop_cut` (`select`) and `uv_unwrap` (`seams_select`).
Exactly one of:

| selector | edges |
|---|---|
| `{"edges":"border","of":<face selector>}` | the outline of a face region (edges with one side in it); without `of`, the current face selection's outline (an error if the selection is vertices). Open boundary edges of the region count too (an open grid's rim is its border). `{"edges":"border","of":{"tag":"top"}}` is a cube's top rim. |
| `{"edges":"between","a":<face selector>,"b":<face selector>}` | edges with an `a` face on one side and a `b` face on the other, the two sides differing (an edge inside a region in both `a` and `b` is not between them): `"a":{"tag":"top"},"b":{"tag":"cut_wall"}` is the rim of a drilled hole |
| `{"edges":"vertical"}`, optional `within_deg` (10) | edges within the angle of the Y axis (a box's upright corners) |
| `{"edges":"horizontal"}`, optional `within_deg` (10) | edges within the angle of the XZ plane (zero-length edges are neither vertical nor horizontal) |
| `{"edges":"boundary"}` | open edges (with one face) |
| `{"sharper_than_deg":30}` | edges whose faces meet at more than 30 degrees |
| `{"all":true}` | every edge |

`of`, `a` and `b` take any `select` key (`{"tag":"top"}`,
`{"faces_facing":[0,1,0]}`, `{"in_box":{...}}`, `{"faces":[3]}`, ...). A bad
key inside names its path (`field` `select.of.tag`).

### transform

Scales, then rotates (Euler degrees, X then Y then Z), then translates
vertices about a `pivot`: `centroid` (default; mean of the moved vertices),
`bbox_center`, `origin`, or a point `[x,y,z]`. What moves: `faces` (their
vertices) or `vertices` if given, else `target`: `selection` (default) or
`object`. Without `target` and with nothing selected (a new object), the
whole object moves and the result carries a warning saying so; an explicit
`"target":"selection"` with nothing selected is an `empty_selection` error. `scale` is a number or `[x,y,z]`;
a 0 on any axis is an `invalid_argument` (it would collapse faces to zero
area; use 0.001 to flatten).

```json
{"op":"transform","object":"box","translate":[0,0.5,0]}
```

```json
{"op":"transform","object":"box","target":"object","rotate_deg":[0,45,0],"scale":[1,2,1],"pivot":"origin"}
```

```json
{"op":"transform","object":"box","faces":[3],"scale":0.5}
```

A whole object that is skinned takes its skeleton along (since 0.7.0; see
"set_transform"), so its poses and actions play in the new place. To edit
the mesh alone, transform its `vertices`.

`proportional` (since 0.7.0; Blender's Proportional Editing) takes the vertices around
along: `{"radius":r}` (default 1) with `falloff` `smooth` (default), `sphere`, `root`,
`inverse_square`, `sharp`, `linear` or `constant`. A vertex at distance
`d < r` from the nearest chosen vertex gets the falloff at `1 - d/r` as its
share of the scale, the angle and the translation. The distance is a
straight line; with `"connected":true` it runs along the surface, so parts
that are near but not joined stay (the way over the faces, not along the
edges: on flat ground both distances agree). The radius, like `translate`
and `pivot`, is in scene space, whatever transform or parent the object
has. A whole object moves as without `proportional`, with a warning.

Each angle of `rotate_deg` is taken times that share, as given, and the
turns follow each other X, Y, Z as always: with 270 degrees a vertex of
share 0.5 turns 135 the same way round. A full turn is not nothing: with
360 the chosen vertices end where they were, but one of share 0.5 has
turned 180.

```json
[
  {"op":"create_primitive","kind":"grid","name":"dune","nx":12,"ny":12,"size_x":4,"size_y":4},
  {"op":"transform","object":"dune","vertices":[84],"translate":[0,0,0.6],"proportional":{"radius":1.5}}
]
```

Result adds `moved_vertices`. Errors: `invalid_argument` for a
`proportional.radius` that is not above 0.

### extrude

Region-extrudes faces (default: the face selection) along their normals by
`distance` (negative = inwards). Selects the extruded caps. Selecting
every face of a closed surface leaves no outline to extrude: nothing
changes and a warning suggests `inset` or a scale. `distance` 0 works (the
caps are meant to be moved next) but warns.

```json
{"op":"extrude","object":"box","faces":[3],"distance":0.2}
```

Result: `new_faces` (caps and sides), `new_vertices`, `selection` = caps.

### loop_cut

Inserts `cuts` (default 1, up to 64) edge loops across the ring of quads
through an edge. Name the edge by two vertex ids that are consecutive in a
face (`query` with `"include":["faces"]` lists each face's vertices), or
give `select`, an edge selector (see "Tags"): every ring of quads its edges
lie on is cut once, so `{"edges":"horizontal"}` on a box cuts both
horizontal rings (a 3 x 3 top with `"cuts":2`) and `{"edges":"vertical"}`
adds horizontal loops around the sides. Give `edge` or `select`. A selector
that matches no edge on a quad ring is a no-op with a warning.

```json
{"op":"loop_cut","object":"box","edge":[0,2],"cuts":2}
```

```json
{"op":"loop_cut","object":"box","select":{"edges":"vertical"},"cuts":1}
```

### subdivide

Catmull-Clark subdivision of the whole object, `levels` 1..=4 (default 1).
Each level multiplies the face count by about 4.

```json
{"op":"subdivide","object":"box","levels":2}
```

### mirror

Mirrors across the plane through the origin normal to `axis` (`x`, `y`,
`z`) and joins the halves, welding vertices on the plane within
`merge_distance` (default 0.0001). The mirrored faces swap their `left` /
`right` tags (`x`), `top` / `bottom` (`y`) or `front` / `back` (`z`).

```json
{"op":"mirror","object":"box","axis":"x","merge_distance":0.001}
```

### merge_by_distance

Welds vertices closer than `distance`. Restricted to `vertices` if given,
else to the current selection's vertices, else applies to all vertices.

```json
{"op":"merge_by_distance","object":"box","distance":0.0001}
```

### smooth

(since 0.6.0) Moves vertices towards the mean of their neighbours (like Blender's
Smooth Vertices): `vertices`, or the vertices of `faces`, else the
selection's vertices, else all. `factor` (0.5, 0..=1) is the share of the
way per pass, `repeat` (1, up to 1000) the passes; `axes` (`"xyz"`) names
the axes that may change. Open-border vertices move along with the rest
unless `pin_boundary`. Plain smoothing shrinks a closed shape;
`preserve_volume` scales the moved part back to its volume after every
pass (like Laplacian Smooth's Preserve Volume), and `taubin` instead
follows each pass with a step back by mu = 1 / (0.1 - 1 / factor)
(Taubin 1995), which removes noise without shrinking. Returns
`moved_vertices`; warns when nothing moved or the volume could not be kept.

```json
{"op":"smooth","object":"pebble","factor":0.5,"repeat":10,"taubin":true}
```

### separate

(since 0.6.0) Moves faces into new objects (Blender's Separate). `by`: `selected`
(default; `faces` or the face selection become one new object), `loose`
(every connected part but the first, in face order, becomes its own
object) or `material` (every material but the lowest index; faces without
one count as lowest). The object keeps the rest; vertices shared by both
sides are copied. New objects are named `name` (default the object's
name) made unique (`rock.1`, `rock.2`, ...) and keep the skeleton, skin
weights, UVs, colours, seams, pose and modifiers, and the
`set_visibility` flag (pieces of a hidden cutter stay hidden). With nothing to split
(one part, one material, or every face chosen) it warns and changes
nothing. One call makes at most 10000 new objects: above that it fails
with `budget_exceeded` (`limit_kind` `objects`, field `by`) before
anything changes.

```json
{"op":"separate","object":"tyre","by":"loose"}
```

```json
{"op":"separate","object":"disc","faces":[0,1],"name":"slice"}
```

### triangulate

(since 0.6.0) Splits faces with more than three corners into triangles: `faces`, else
the face selection, else all. `quad_method`: `beauty` (default: the
diagonal giving the larger smallest angle), `fixed` (corner 0 to 2),
`fixed_alternate` (1 to 3), `shortest_diagonal`, `longest_diagonal`.
`ngon_method`: `beauty` (default: ear clipping, then edge flips towards
wider angles; faces over 4096 corners skip the flips) or `clip` (ear
clipping only). A convex face becomes a fan when every fan triangle has
area (straight corners are kept off the fan's apex); otherwise it is
clipped, so no triangle has zero area, unless the face's outline touches
itself: that needs some. Warns if faces with over four corners are left with
triangles that lie folded over others: most whose outline crosses itself, and
those that touch themselves and have too many corners (over 256, or too much
work, which was not seen up to 128). UVs, colours, weights and seams
carry over; the new triangles are selected when faces were chosen.
Clipping a face costs up to 4 x its corners squared: when the chosen
faces add up to more than 268435456 such steps (one non-convex face of
about 8000 corners) it fails with
`budget_exceeded` (`limit_kind` `triangulate_work`, field `faces`) before
anything changes. Faces that touch themselves can take up to 16777216 steps
more in all, which this does not count.

```json
{"op":"triangulate","object":"post","quad_method":"shortest_diagonal"}
```

### tris_to_quads

(since 0.6.0) Joins pairs of neighbouring triangles into quads, flattest and squarest
pairs first (Blender's Tris to Quads): `faces`, else the face selection,
else all. A pair joins when the angle between its normals is at most
`face_threshold_deg` (40) and every corner of the quad is within
`shape_threshold_deg` (40) of 90 degrees. Pairs are kept apart across UV
seams (`seams`, default true), hard shading edges (`sharp`, true: marked
sharp edges, flat next to smooth faces, hard edges of stored normals), different materials (`materials`, true), and, when asked, where
`uv0` (`uvs`, false) or vertex colours (`colors`, false) differ. Warns
when nothing joined.

```json
{"op":"tris_to_quads","object":"post","face_threshold_deg":20}
```

### symmetrize

(since 0.6.0) Cuts the object at the plane normal to `axis` (`x`) at `offset` (0),
drops one half and replaces it with a mirror copy of the other, welded at
the plane (Blender's Symmetrize). `keep`: `negative` (default, copies -X
onto +X as Blender does) or `positive`. Faces crossing the plane are cut,
their new corners interpolating UVs, colours and weights; vertices within
`merge_distance` (0.0001) of the plane snap onto it and weld. Mirrored
faces keep the tags of the faces they copy (unlike `mirror`, side tags
are not swapped). Fails (field `keep`) when no face reaches into the
kept half.

```json
{"op":"symmetrize","object":"pebble","axis":"x","keep":"positive"}
```

### convex_hull

(since 0.6.0) The exact convex hull (Quickhull with exact orientation tests, so no
point is left outside) of `vertices`, the vertices of `faces`, the
selection's vertices, or all. With `name` the hull goes into a new object
and the source stays; otherwise it replaces the faces made only of the
chosen vertices (all of them when nothing is chosen). Flat neighbouring
triangles are joined into quads like `tris_to_quads` (`join_triangles`
true, `face_threshold_deg` 40, `shape_threshold_deg` 40), as Blender's
Convex Hull does by default. Needs at least 4 points not in one plane.
When it replaces part of an object the hull is a separate shell in it: it
is not welded to the faces that stay (they can cross it). The result's
`hull` field says what was made: `{object, hull_vertices, triangles,
faces, interior_points}` (`triangles` before joining, `faces` after).

```json
{"op":"convex_hull","object":"tyre","name":"tyre_collider"}
```

### remesh

(since 0.8.0) Rebuilds the object as an even grid of quads over the same volume (the voxel
method, Blender's Voxel Remesh): the surface is sampled on a grid of `voxel_size`, the quads'
approximate edge length (it is adjusted a little along each axis, by up to
half a voxel over the whole length, so that the grid fits the bounding box). One clean skin comes out, whatever went in, for
sculpts, kitbashed parts and generated meshes: closed, manifold and facing
outwards. Every vertex and face gets a new id.

- `voxel_size` (required, > 0). A fiftieth of the object's size is a good
  start; halving it makes four times the faces. Details thinner than a voxel
  can break up or vanish. Sharp edges stay sharp on the sides of the
  bounding box; elsewhere they can get a bevel up to a voxel wide.
- `project` (false) then moves every vertex onto the old surface (its
  nearest point), for a closer fit on coarse grids.
- `adaptivity` (0, in 0..=1) then simplifies flat areas into triangles,
  with up to that many voxels of error; a part only a few voxels across can
  shrink to a few triangles.
- Overlapping and self-intersecting parts become their union; parts wholly
  inside another disappear unless they face inwards (a cavity stays). A
  part that is inside out by itself counts as solid.
- Holes are closed: seams whose border edges coincide are not holes; every
  other border loop is covered by a fan to its centre, with a warning that
  counts them. For better covers run `fill` first. A sheet with no
  volume is refused (field `voxel_size`): `solidify` it first.
- Bumps and pits of a single voxel are evened out on parts thicker than
  about three voxels (noise would only add steps); thinner parts, narrow
  gaps and the edges of boxes keep every voxel.
- Vertex colours, other vertex and corner layers, skin weights and shape
  keys are interpolated on the old surface: at each vertex's own point with
  `project`, else within about a voxel of it. Materials, tags and
  other face layers come from the face under each quad. UVs, tangents and
  custom normals belong to the old topology and are dropped (UVs with a
  warning).
- Bounded: over the face limit it fails with `budget_exceeded` and names a
  `voxel_size` that fits; grids over 16,384 voxels long, or needing over
  1 GiB, are refused before they are built (`invalid_argument` on
  `voxel_size`, with a size that fits).

```json
{"op":"create_primitive","kind":"ico_sphere","name":"statue","radius":0.5,"subdivisions":3}
```

```json
{"op":"remesh","object":"statue","voxel_size":0.02,"project":true}
```

### skin_mesh

(since 0.8.0) Creates a mesh of square tubes around a skeleton (Blender's Skin modifier):
`points` (`[[x,y,z],...]`), `edges` (`[[a,b],...]` point indices; default a
chain through the points in order) and half the tube's width: `radius`
(0.25) for all points or `radii`, one per point. Ends get a flat cap at
the point, bends one mitred ring, and points with three or more
edges a closed joint of mostly quads. The tubes are cut along their length
into about square faces; `even: false` leaves one long face per side. `subdivide` (or a live `subdivide`
modifier) makes it smooth: a quick base mesh for a creature or a tree.

With `skeleton: "name"` it also creates that skeleton, a joint `point_<i>`
per point (parents towards the first point of each connected piece), and
weights the mesh to it, ready for `pose`.

The result is closed and manifold. Where an edge is too short, or two edges
too close together, for the radius at a joint, the tubes are narrowed there
(a warning lists the points). Two edges leaving a point less than 2 degrees
apart, repeated edges and points at the same place are refused. Tubes that
run through each other are not merged; `remesh` does that. Not
supported: separate X and Y radii and Blender's branch smoothing.

```json
{"op":"skin_mesh","name":"critter","points":[[0,0,0],[0,1,0],[0.6,1.6,0],[-0.6,1.6,0]],"edges":[[0,1],[1,2],[1,3]],"radius":0.15,"skeleton":"critter_bones"}
```

### spin

(since 0.6.0) Sweeps faces around an axis (Blender's Spin): `faces`, else the face
selection, else all. `axis` ([0,1,0]) through `center` ([0,0,0]),
`angle_deg` (360; the sign turns the other way, right hand about `axis`:
the opposite of Blender's Spin, so Blender's `angle` is our `-angle_deg`),
`steps` (12). Walls are built from the border of the faces in every step
and the faces move to the end, where they stay selected. A loose profile
also gets a start cap and its faces are flipped if needed so the solid
faces out; a full turn of a loose profile joins its last step to the
first (`merge`, true). Vertices on the axis are not copied, so a profile
touching the axis closes like a lathe.

```json
{"op":"spin","object":"slice","axis":[1,0,0],"center":[0,0,-2],"angle_deg":180,"steps":16}
```

### screw

(since 0.6.0) `spin` that also moves `offset` along the axis per turn (Blender's
Screw): `turns` (1; negative turns the other way) with `steps` (12) per
turn, at most 4096 steps in all. Springs, threads and spiral stairs.

```json
{"op":"create_primitive","kind":"circle","name":"coil","radius":0.1,"segments":12}
```

```json
{"op":"screw","object":"coil","offset":0.3,"axis":[0,0,1],"center":[-0.5,0,0],"turns":4,"steps":16}
```

### decimate

Simplifies the object by quadric edge collapse (`meshforge::ops::decimate`).
Give exactly one target: `ratio` (fraction of the triangles to keep, in
(0, 1]), `triangles` (keep at most this many) or `error` (stop when the
collapse error would exceed this fraction of the bounding-box diagonal).
Quads and n-gons are triangulated first; the result is all triangles and
every id changes (the result reports the renumbering like `subdivide`).

UVs, normals, colours and skin weights are carried across; UV seams and open
boundaries only collapse along themselves. Optional: `lock_vertices` (ids
that must not move; their faces are kept), `lock_selection` (also lock the
current selection's vertices, e.g. a selected face or hands region),
`feature_angle` (degrees; sharper edges are kept like seams), `lock_boundary`,
`keep_shells` (never remove a small disconnected piece entirely),
`preserve_seams` (default `true`; `false` lets UV seams move like any edge:
lower shape error, UVs next to a seam may stretch). A `warnings` entry says
if the target could not be reached.

Every collapse is bounded by a measured Hausdorff guard, so the maximum
error stays below Blender's on character meshes. The guard runs at roughly
Blender's speed (0.8-0.9x on the bench sphere on the latest farm node) and is
meant for offline LOD builds; the library's `hausdorff_guard: false`
(quadric only, 4-6x Blender) is the speed path (see
`bench-blender/README.md`).

```json
{"op":"decimate","object":"box","ratio":0.5,"feature_angle":40}
```

For a phone tier: `{"op":"decimate","object":"body","triangles":7700}`.

### delete_faces

Deletes faces (default: the face selection). Edges left without faces go
too, and so do vertices left without edges unless
`keep_isolated_vertices` is true.

```json
{"op":"delete_faces","object":"box","faces":[3]}
```

Result: `deleted_faces`, `deleted_vertices` (ids of everything removed).

### bevel

Rounds or chamfers edges: each edge becomes a strip of `segments` faces
(default 1 = a flat chamfer) shaped by `profile` (0.5 = circular, the
default; 0.25 = straight; towards 1 = boxy), and corners where bevelled
edges meet get a patch of quads. Name the edges with exactly one of:

* `edges`: `[[a,b],...]`, each edge by two vertex ids (as for `loop_cut`);
* `faces`: face ids; the border edges of that face region are bevelled
  (bevelling a face's outline);
* `vertices`: vertex ids; the edges between two of them, or with
  `"affect":"vertices"` the vertices themselves are cut off;
* `select`: an edge selector (see "Tags"): `{"sharper_than_deg":30}`
  (edges whose faces meet at more than 30 degrees), `{"all":true}`,
  `{"edges":"border","of":{"tag":"top"}}` (the top rim),
  `{"edges":"between","a":{"tag":"top"},"b":{"tag":"side"}}`,
  `{"edges":"vertical"}`, `{"edges":"horizontal"}` or `{"edges":"boundary"}`;
* nothing: the current selection (a face selection bevels its border).

`width` (0 to 1000000) is the bevel size, measured per `width_mode`: `offset` (default:
from the old edge along each face), `width` (across the new strip), `depth`
(from the old edge in to the strip) or `percent` (of the neighbouring edge
lengths). `clamp` (default true) shrinks the width where bevels would
overlap, with a warning. Only edges that can meet are shrunk together (a
chain of bevelled edges and the faces between them): a tight spot such as
the tiny facets of a hole's rim clamps that rim, and the other bevelled
edges keep the full width (the warning then says `on 8 of the 16 bevelled
edges`; when clamped parts got different widths, `clamped to as little as
X%`). Only new vertices on a shared edge are compared: offsets that cross
inside one face with no such edge between them (an hourglass-shaped n-gon
bevelled on both sides of a narrow waist) are not clamped. With `"clamp":false` a width past what fits is kept
and the bevels overlap, so the mesh crosses itself; the result then warns
`"clamp is false and the width is 162% of what fits: the bevels overlap, so
the mesh crosses itself (query validate reports self_intersections); use
clamp: true, or width <= 0.4950"`, and `query` `validate` reports the crossings. `harden_normals` (default false) stores normals that
keep the big faces flat-shaded. Open boundary edges cannot be bevelled and
are skipped with a warning. A zero width or a target that matches nothing is
a no-op with a warning, not an error. Original faces keep their ids; the new
faces are selected.

```json
[
  {"op":"create_primitive","kind":"cube","name":"chest"},
  {"op":"bevel","object":"chest","select":{"sharper_than_deg":30},"width":0.05,"segments":3}
]
```

```json
{"op":"bevel","object":"chest","faces":[3],"width":0.02,"segments":2,"profile":0.25}
```

```json
{"op":"bevel","object":"chest","select":{"edges":"border","of":{"tag":"top"}},"width":0.02,"segments":2}
```

Result: `edges` (how many edges the target matched and bevelled, also in
brief replies: check it when a selector may catch more than you meant),
`new_faces` (strips and corner patches), `new_vertices`,
`deleted_vertices` (the bevelled corners), `selection` = new faces,
`warnings`.

### array

Repeats the whole object `count` times (including the original). Linear:
copy *k* is moved by *k* x `offset` (default `[1,0,0]`). Radial: give `axis`
(`"x"`, `"y"`, `"z"` or a direction), `angle_deg` (default 360) and `center`
(default origin); a full turn spaces the copies `360/count` degrees apart, a
partial angle puts the last copy at `angle_deg`. `merge_distance` (default 0
= off) welds coincident vertices where copies touch. The original keeps its
ids; the copies' faces are selected.

Radial copies turn with their position (spokes, a crown's points). With
`"rotate_copies": false` they stay upright: only the object's bounding-box
centre travels around the axis (stool legs, a ring of posts).

Grids: `count2` with `offset2` repeats the whole row (linear or radial) that
many times, and `count3` with `offset3` repeats all rows again: a 2D or 3D
grid of tiles, or radial rings stacked along the axis. Copy
*i + count (j + count2 l)* is row copy *i* moved by *j* x `offset2` + *l* x
`offset3`. `count * count2 * count3` is at most 10000.

```json
{"op":"array","object":"chest","count":3,"offset":[1.5,0,0]}
```

```json
[
  {"op":"create_primitive","kind":"cube","name":"tooth","size":0.2,"center":[1,0,0]},
  {"op":"array","object":"tooth","count":12,"axis":"y","angle_deg":360,"center":[0,0,0]}
]
```

```json
[
  {"op":"create_primitive","kind":"cylinder","name":"leg","radius":0.04,"height":0.6,"center":[0.25,0,0]},
  {"op":"array","object":"leg","count":4,"axis":"y","rotate_copies":false},
  {"op":"create_primitive","kind":"cube","name":"tile","size":0.9},
  {"op":"array","object":"tile","count":4,"offset":[1,0,0],"count2":3,"offset2":[0,0,1]}
]
```

### solidify

Gives a surface thickness: every face gets a reversed copy moved
`thickness` against the normals, and open boundaries are closed with rim
quads (`fill_rim`, default true). `offset` places the wall: -1 grows inwards
(default), 1 outwards, 0 centred on the surface. `even_thickness` keeps the
wall thickness at corners. The inner shell (the new reversed faces) is
selected, whatever was selected before and also after earlier deletes.

```json
[
  {"op":"create_primitive","kind":"grid","name":"sheet","nx":2,"ny":2},
  {"op":"solidify","object":"sheet","thickness":0.05}
]
```

### Modifiers

Every object has a **modifier stack**: an ordered list of operations that
is evaluated on top of the object's mesh without changing it. The preview
and `export_glb` show the evaluated result; edit commands (`extrude`,
`transform`, `select` ids, ...) keep acting on the object's own mesh, the
*cage*. Changing the cage or a modifier re-evaluates only what changed
(each stage is cached). A modifier that fails is skipped (its input passes
through) and the result says why in `warnings` and `modifiers.stages`.

A modifier is a JSON object with a `"type"` and its parameters, plus
optional `"enabled"` (default true). Since 0.6.0: `boolean`, `shrinkwrap`,
`wireframe`, `simple_deform`, `lattice`, `wave`, `weld`, `smooth` and
`cast`.

| type | parameters (defaults) |
|---|---|
| `subdivide` | `levels` (1, up to 4) |
| `mirror` | `axis`; `merge_distance` (0.0001) |
| `bevel` | `width`; `segments` (1), `profile` (0.5), `angle_deg` (all edges; else edges sharper than this), `width_mode` (`offset`), `clamp` (true), `harden_normals` (false) |
| `merge` | `distance` |
| `transform` | `translate` ([0,0,0]), `rotate_deg` ([0,0,0], X then Y then Z), `scale` ([1,1,1]); about the origin |
| `array` | `count`; linear `offset` ([1,0,0]) or radial `axis`, `angle_deg` (360), `center` ([0,0,0]), `rotate_copies` (true); grid `count2`+`offset2`, `count3`+`offset3`; `merge_distance` (0) |
| `solidify` | `thickness`; `offset` (-1), `even_thickness` (false), `fill_rim` (true) |
| `boolean` | `with` (another object), `mode` (`union`, `difference`, `intersection`) |
| `shrinkwrap` | `target` (another object); `mode` (`nearest`, `project`, `nearest_vertex`), `snap` (`on_surface`), `offset` (0); project only: `axis` (each vertex's normal), `positive` (true), `negative` (false), `cull` (`off`), `invert_cull` (false), `limit` (0: none) |
| `wireframe` | `thickness` (0.02); `offset` (0), `even_thickness` (true), `relative_thickness` (false), `replace_original` (true), `boundary` (false) |
| `remesh` | `voxel_size` (required); `adaptivity` (0), `project` (false) |
| `decimate` | exactly one of `ratio`, `triangles`, `error`; `feature_angle` (none), `lock_boundary` (false), `keep_shells` (false), `preserve_seams` (true), `guard` (false) |
| `skin` | `points` (required); `edges` (a chain), `radius` (0.25), `radii` (one per point), `even` (true) |
| `simple_deform` | `mode` (`twist`, `bend`, `taper`, `stretch`); `angle_deg` (45; twist, bend) or `factor` (0.785398; taper, stretch), `axis` (`x`), `limits` ([0,1]), `origin` ([0,0,0]), `origin_rotate_deg` ([0,0,0]), `lock` ([]; taper, stretch) |
| `lattice` | `resolution` ([2,2,2], 2..=64 each), `interpolation` (`bspline`; `linear`, `catmull_rom`, `cardinal`), `bounds_min`/`bounds_max` (the input's bounding box), `points` ([] of `{index:[i,j,k], offset:[x,y,z]}` or `{index, position:[x,y,z]}`), `strength` (1) |
| `curve_deform` | `curve` (a curve object); `axis` (`x`; `y`, `z`, `-x`, `-y`, `-z`), `stretch` (false), `bounds` (false), `radius` (true) |
| `wave` | `height` (0.5), `width` (1.5), `narrowness` (1.5), `speed` (0.25), `time` (0, a frame), `time_offset` (0), `lifetime` (0 = forever), `damping_time` (10), `falloff_radius` (0 = none), `start` ([0,0]), `motion_x`/`motion_y` (true), `cyclic` (true), `along_normals` (false), `normal_axes` (["x","y","z"]) |
| `weld` | `distance` (0.001), `mode` (`all`, or `connected`: only along edges) |
| `smooth` | `factor` (0.5, -10 to 10), `repeat` (1, up to 1000), `axes` (`"xyz"`) |
| `cast` | `shape` (`sphere`, `cylinder`, `cuboid`), `factor` (0.5, -10 to 10), `radius` (0: every vertex), `size` (0: automatic), `size_from_radius` (true), `axes` (`"xyz"`), `center` ([0,0,0]), `cylinder_axis` (`y`) |

`weld`, `smooth` and `cast` follow Blender's Weld, Smooth and Cast
modifiers (measured against Blender 5.0.1). They differ from Blender in these ways:

- `weld` differs from `merge`. In `all` mode it is greedy and not
  transitive: each vertex not yet taken, in id order, takes every free
  vertex strictly closer than `distance`. In `connected` mode the edges
  are visited in meshforge's edge order, and each edge joins the groups
  of its two ends when their means are at most `distance` apart, so a
  chain of short edges merges while its mean stays close (0, 0.1, 0.2,
  0.3, 0.4 in a line at 0.15 give 0.1 and 0.35, as in Blender). Blender
  visits edges in its own order, which can pick different chains on
  meshes built from faces. A merged vertex sits at the mean of its
  group. Faces that collapse are removed. A face that collapses to an
  edge leaves nothing, where Blender keeps a loose edge. Marked seams
  and sharp edges stay marked when their welded ends still share an
  edge (`merge` drops them).
- `smooth` moves every vertex, open borders included, `factor` of the
  way to the mean of its edges' midpoints, all vertices at once, `repeat`
  times. `axes` limits the move. A `factor` outside 0 to 2 grows the
  shape each pass, and a stage whose result is no longer finite fails
  (and passes its input through), as does a cast that overflows.
- `cast` takes vectors from `center` (Blender: the object origin, or a
  control object's location with Use Transform off). `sphere` scales them
  to `size`. `cylinder` does the same across `cylinder_axis` (Blender's
  runs along its local Z; ours defaults to `y`, meshforge's up). `cuboid`
  scales them out to a box with half sides `size`. Each vertex then moves
  `factor` of the way there, along `axes` only.
  - `size` is `radius` when `size_from_radius` holds and `radius` > 0.
    Otherwise it is `size` when that is > 0, or automatic: the mean
    distance from `center` (in 3D, for the cylinder too), and for a cuboid
    the largest coordinate per axis. meshforge sums that mean exactly (in
    f64); Blender sums it in f32, so on large meshes its automatic size
    differs by about 1e-5 relative (1.2808087 against 1.2808252 on a
    98,306-vertex cube).
  - A `radius` > 0 leaves farther vertices where they are. The distance is
    measured across the axis for a cylinder, and as the largest coordinate
    for a cuboid.
- Not offered: vertex groups, Weld's Only Loose Edges, and Cast's control
  object rotation and scale. Blender's Laplacian Smooth and Corrective
  Smooth modifiers are not offered either; the `smooth` command has
  `preserve_volume` and `taubin` for shrink-free smoothing.

A `boolean` modifier is a live boolean: it reads the `with` object as it is
now, after that object's own modifiers, every time the stack is evaluated.
Move, edit or re-stack the operand and the result follows (the reply of a
command that changes an operand lists the objects that use it in
`changed_objects`); the cage and the operand stay editable, and
`apply_modifier` bakes the result. Stages run in stack order, so a mirror
before the boolean mirrors the input only, and a mirror after it mirrors
the cut too. Both meshes must be closed, as for the `boolean` command, and
the result's ids are new. Rules:

- A boolean entry that a command adds, or whose `with` it changes, must
  name another existing mesh object and must not close a cycle (`a`
  cutting with `b` while `b` cuts with `a`, at any depth; disabled
  modifiers count): `add_modifier`, `set_modifier` and `set_modifiers`
  refuse it with an `invalid_argument` naming `modifier.with`. Entries
  already in the stack are not checked again, so a stack read back from a
  reply can always be set again.
- `rename_object` renames the operand in every stack that uses it.
- If the operand is deleted (or removed by `join` without
  `keep_sources`), or is open (has boundary edges), or the stage's input
  is open, the stage passes its input through and
  `modifiers.stages[i].error` says why (`delete_object` and `join` warn
  about each stage that used the object). Renaming an object, or creating
  one under a missing operand's name, can still make a cycle; both stages
  then pass their input through with a "cycle" error. An operand with no
  faces leaves the input unchanged (`union`, `difference`) or empty
  (`intersection`), with a warning.
- The operand is read in bind pose (its `pose` is not applied), like
  `export_glb`'s mesh.
- Face budgets: commands are checked against an estimate in which a
  boolean stage adds the operand's faces, twice its triangles and the cut
  seams, so several cuts add up rather than multiply. An operand edited
  or created so that a stage using it would pass `max_faces` is not read:
  that stage passes its input through with the reason, and the reply
  warns once (undo and redo warn again). On top of the estimate, every
  stage of an object with a boolean modifier is held to `max_faces` as it
  runs: each stage's real output is checked (array, subdivide and the
  others are also predicted from their real input, and a boolean's work
  is capped at 16 x `max_faces`, at least 65,536 triangles; the cap
  stops the boolean's intersection pass as soon as it is passed). A stage
  over it passes its input through with an error, and the reply's
  `warnings` name it, again on each command that edits or rebinds that
  object (an operand change, `set_limits`, undo, redo) while the refusal stands. An operand
  edit that takes the session past `max_total_faces` warns once (not
  again while it stays over).
- The operand object stays in the scene and in `export_glb`; hide it with
  `set_visibility` (it is still read as the operand, and the export holds
  only the host), or leave it out with `export_glb`'s `objects`. A modifier
  command that binds an operand which is not hidden warns once with that
  `set_visibility` command; nothing is hidden for you.
- Cutter faces with no material take the input's main material, as with
  the `boolean` command.

```json
[
  {"op":"create_primitive","kind":"cube","name":"bracket","size":[2,0.2,1]},
  {"op":"create_primitive","kind":"cylinder","name":"bore","radius":0.15,"height":1,"center":[0.5,0,0]},
  {"op":"add_modifier","object":"bracket","modifier":{"type":"boolean","with":"bore","mode":"difference"}},
  {"op":"add_modifier","object":"bracket","modifier":{"type":"bevel","width":0.02,"angle_deg":30}},
  {"op":"transform","object":"bore","target":"object","translate":[0.2,0,0]},
  {"op":"set_visibility","object":"bore","hidden":true}
]
```

A `shrinkwrap` modifier moves every vertex onto another object's surface,
the `target`, read live like a boolean's operand (after its own modifiers,
in bind pose): the same refusals (itself, a missing or hair object, a
cycle through boolean or shrinkwrap modifiers; the error names
`modifier.target`), renames, delete warnings and hidden targets apply,
and the stage limit holds its object to `max_faces` too. Topology and ids
are kept. As in Blender's Shrinkwrap modifier:

- `mode`: `nearest` takes the closest point of the target's surface;
  `project` casts a ray from each vertex along `axis` (`"x"`, `"y"`,
  `"z"` or a vector; without it, the vertex's own normal), forwards with
  `positive`, backwards with `negative` (both: the nearer hit), ignoring
  hits on faces' `front` or `back` sides with `cull` (a culled first hit
  blocks the ray; `invert_cull` swaps the side for the backward ray) and
  rays longer than `limit`; vertices whose rays miss stay, with a warning.
  A vertex already on the target (within 1e-6 of the larger of its size
  and its largest coordinate) stays.
  `nearest_vertex` snaps to the closest target vertex.
- `offset` is kept along the line from the surface point back to the
  vertex, as `snap` says: `on_surface` towards the vertex's original
  position (a vertex already on the surface gets none), `outside_surface`
  towards the target's outside, `above_surface` along the target's smooth
  normal; `inside` leaves vertices at least `offset` inside the target and
  moves the rest to `offset` inside, `outside` the same outside. Inside and
  outside come from the target's face orientation, so the target should
  be closed and consistently wound for those two. `nearest_vertex` has no
  `snap` (its offset is always towards the original position), and the
  project-only fields are refused with other modes.
- Not supported: Blender's Target Normal Project mode, the projection's
  temporary subdivision levels and auxiliary target, and vertex groups.

(Since 0.8.0.) A `remesh` modifier is a live [`remesh`](#remesh), a `decimate`
modifier a live [`decimate`](#decimate) and a `skin` modifier a live
[`skin_mesh`](#skin_mesh); the fields mean the same. They re-evaluate when
the mesh or an earlier modifier changes, so mirror, remesh and decimate can
stack while the cage stays editable. `skin` adds its tubes to the faces it
gets (a separate shell; follow it with `remesh` to merge them) and makes no
skeleton. A remesh over the face limit leaves its input as it was and
reports the error on its stage. `decimate`
leaves out the op's bound on the largest error, which costs several times
the rest; `guard: true` turns it on for the op's exact result.

A `wireframe` modifier turns every face edge into a thin four-sided strut,
as Blender's Wireframe modifier: each vertex gets two shell vertices on its
normal (`thickness` apart; `offset` in [-1, 1] puts the struts inside, -1,
centred, 0, or outside, 1), each face corner one vertex inset into its face
(with `even_thickness` at distance `thickness / 2` from both corner edges,
but at most 5 x `thickness` from the corner on corners sharper than about
11.5 degrees; else along the corner's bisector), and each face edge two quads, so an
edge between two faces becomes a closed tube. `boundary` closes the struts
along open borders; `relative_thickness` scales the thickness at each
vertex by the mean length of its edges; `replace_original` false keeps the
input faces too. The result has exactly `2 x face corners` faces, plus
`2 x boundary edges` with `boundary`, plus the input's faces when they are
kept (4 per edge on a closed mesh), and that is the face budget's estimate.
Vertex layers follow each new vertex's input vertex, UVs are read from the
source face, materials come from the source face. Not supported: crease
edges, material offset and vertex groups.

```json
[
  {"op":"create_primitive","kind":"uv_sphere","name":"core_ball","radius":0.5},
  {"op":"create_primitive","kind":"cylinder","name":"wrap_tube","radius":0.7,"height":0.6,"capped":false},
  {"op":"add_modifier","object":"wrap_tube","modifier":{"type":"shrinkwrap","target":"core_ball","offset":0.01}},
  {"op":"create_primitive","kind":"cube","name":"trellis","size":1,"center":[2,0,0]},
  {"op":"add_modifier","object":"trellis","modifier":{"type":"subdivide","levels":1}},
  {"op":"add_modifier","object":"trellis","modifier":{"type":"wireframe","thickness":0.04}}
]
```

The three **deform modifiers** move vertices and keep the mesh's
topology and ids (stored normals are dropped and recomputed). They follow
Blender's Simple Deform, Lattice and Wave modifiers, measured against
headless Blender 5.0.1 to within float rounding:

- `simple_deform` works in the frame of `origin` and `origin_rotate_deg`
  (the location and XYZ Euler rotation of Blender's origin object; the
  mesh's own frame when absent). `twist` turns about `axis` by `angle_deg`
  across the mesh's extent along it; `bend` bends the mesh around `axis`
  (`x` bends the z extent towards +y, `y` bends z towards +x, `z` bends x
  towards +y) by `angle_deg`; `taper` scales across `axis` by
  `1 + factor * t / range`; `stretch` stretches along it by
  `1 + factor / range` and squashes across it. `t` is the coordinate
  along the axis measured from the origin (so the origin's position
  matters), clamped to the limited range; `range` is that range's
  length (`upper - lower` limit times the extent), and the angle too is
  spread over it. `limits` (fractions of the extent, lower <= upper)
  bound the part that deforms; the rest follows rigidly. `lock` keeps taper's or
  stretch's coordinates on the named axes. A mesh with no extent within
  the limits, or an angle or factor of 0, warns and passes through.
- `curve_deform` lays the mesh along the first spline of a curve object
  (Blender's Curve modifier): the coordinate along `axis`, from the
  scene's origin (Blender: the object's), becomes distance on the curve;
  the other two become offsets to the curve's left and up (`x`: y and z;
  `y`: z and x; `z`: x and y), turned by its tilt and scaled by its point
  radii (`radius`).
  `bounds` measures from the mesh's own start, `stretch` multiplies the
  coordinate by the curve's length; with both, the mesh fills the curve.
  Past an open end it goes on straight; on a cyclic curve it wraps (a
  cyclic Bezier starts at its last point, as in Blender). `curve_edit`
  updates it, renaming the curve too. The mesh needs edge loops along
  `axis` to bend. Example:
  `{"type":"curve_deform","curve":"swoosh","axis":"z","stretch":true,"bounds":true}`.
- `lattice` spans `bounds_min`..`bounds_max` (default: the stage input's
  bounding box, so it follows earlier modifiers) with
  `resolution` points per axis, point `[i,j,k]` resting at
  `min + (max - min) * [i/(u-1), j/(v-1), k/(w-1)]`. Each entry of
  `points` moves one point by `offset`, or to `position`; the rest stay.
  Every vertex moves by the weighted sum of the points' moves, so an
  unmoved lattice changes nothing. `bspline` (Blender's default) smooths
  and does not reach a moved point exactly; `linear`, `catmull_rom` and
  `cardinal` pass through them. Points past the lattice's ends count as
  the end point (Blender's rule too), so vertices outside the bounds move
  with the nearest end layer. On an axis with no extent (a flat
  mesh's default bounds) the mesh sits at the lattice's middle layer and
  every layer rests there (in Blender: a lattice of any thickness centred
  on the flat mesh).
- `wave` lifts vertices along +Z (or along their normals with
  `along_normals`, masked to `normal_axes`) by
  `height * (exp(-(narrowness p)^2) - exp(-(narrowness width)^2))`, where
  `p` is the distance from `start` (circular with both motions, signed
  along one axis with one) minus `speed * (time - time_offset)`; only
  `|p| < width` moves, or with `cyclic` every crest behind the front, one
  every `2 * width`. `falloff_radius` fades it to 0 at that distance;
  after `lifetime` frames it fades over `damping_time` frames. `time` is
  the frame (Blender reads the scene's frame); set it to animate.

```json
[
  {"op":"create_primitive","kind":"cube","name":"bar","size":[0.4,0.4,3]},
  {"op":"subdivide","object":"bar","levels":3},
  {"op":"add_modifier","object":"bar","modifier":{"type":"simple_deform","mode":"twist","axis":"z","angle_deg":180}},
  {"op":"add_modifier","object":"bar","modifier":{"type":"lattice","resolution":[3,3,3],"points":[{"index":[1,1,2],"offset":[0.4,0,0.2]}]}},
  {"op":"add_modifier","object":"bar","modifier":{"type":"wave","height":0.05,"width":0.3,"narrowness":4,"time":12,"along_normals":true}}
]
```

Modifier commands return `modifiers`: `stack` (the definitions; pass them
to `set_modifiers` to restore the stack later), `stages` (per modifier:
`type`, `enabled`, `faces`, `vertices` after it, and any `error` or
`warnings`) and `evaluated` (counts of the final mesh). They are undoable.

### add_modifier

Adds `modifier` at `index` (default: the end).

```json
[
  {"op":"create_primitive","kind":"cube","name":"rounded"},
  {"op":"add_modifier","object":"rounded","modifier":{"type":"bevel","width":0.05,"segments":3,"angle_deg":30}},
  {"op":"add_modifier","object":"rounded","modifier":{"type":"array","count":4,"offset":[1.2,0,0]}}
]
```

### set_modifier

Changes the modifier at `index`: `set` changes only the keys you give
(merged into the current definition and validated as a whole; `type`
cannot change), `modifier` replaces the whole definition, and `enabled`
switches it on or off. Give `set` or `modifier`, not both. A bad key names
itself: `{"code":"parse","field":"set.cont",...}`.

```json
{"op":"set_modifier","object":"rounded","index":0,"set":{"segments":4}}
```

```json
{"op":"set_modifier","object":"rounded","index":0,"modifier":{"type":"bevel","width":0.1,"segments":4,"angle_deg":30}}
```

```json
{"op":"set_modifier","object":"rounded","index":1,"enabled":false}
```

### move_modifier

Moves the modifier at `from` to position `to`.

```json
{"op":"move_modifier","object":"rounded","from":1,"to":0}
```

### set_modifiers

Replaces the whole stack (an empty list clears it), e.g. with a `stack`
saved from an earlier result or `query`.

```json
{"op":"set_modifiers","object":"rounded","modifiers":[{"type":"bevel","width":0.05,"segments":2,"angle_deg":30},{"type":"subdivide","levels":1},{"type":"solidify","thickness":0.02,"enabled":false}]}
```

### remove_modifier

```json
{"op":"remove_modifier","object":"rounded","index":2}
```

### apply_modifier

Bakes a modifier into the object's mesh and removes it from the stack: the
one at `index` (default 0) on its own (if it is not the first, the ones
before it are not baked in; a warning says so), or with `"all":true` the
whole evaluated stack. Ids may be renumbered (`renumbered`); query again.

```json
{"op":"apply_modifier","object":"rounded","index":0}
```

```json
{"op":"apply_modifier","object":"rounded","all":true}
```

### uv_unwrap

UV-unwraps the whole object into a corner UV layer (default `uv0`; glTF
convention, v down) and packs the charts into the unit square. Seams are
corners with different UVs; `export_glb` splits vertices there, so ids do
not change.

* `method`: `auto` (default) cuts the mesh into low-distortion charts
  automatically and also cuts the given `seams`; `seams` cuts only along
  `seams` (plus mesh boundaries; charts that are not disks are still cut);
  `project` groups faces by normal direction and projects each group flat
  (no solve: several times faster than `auto`, with a little more stretch
  and more charts; like Blender's Smart UV Project, but with less stretch).
* `seams`: edges to cut, each as two vertex ids (`[[0,2],[2,3]]`).
* `seams_select`: more edges to cut, by an edge selector (see "Tags"):
  `{"edges":"border","of":{"tag":"cap"}}` cuts a cylinder's rims.
* `keep_seams`: also keep the seams already in `layer` (default false).
* `margin`: gap between charts and to the border, UV units (default 0.005, max 0.2).
  The packer cannot keep a margin of `1 / (1 + sqrt(n))` or more between `n`
  charts (0.075 for 152 charts); a margin it cannot keep is lowered, and a
  warning gives the margin used, which is a margin that works.
* `flatten`: `isometric` (default: least stretch) or `conformal` (least angle distortion).
  With `method: "seams"`, isometric charts that still stretch strongly after
  ARAP get a symmetric-Dirichlet (SLIM) refinement, which evens out their
  worst triangles (since 0.5.0).
* `rotate`: `arbitrary` (default), `ninety` or `none`.
* `max_deviation_deg`: auto-chart tolerance (default 12; smaller gives more, flatter charts).
* `angle_limit_deg`: project charts: the largest angle between the normals
  of faces in one chart (default 66, range (0, 180]). Each face is within
  about half of it of its chart's projection direction, so the worst stretch
  is about `1 / cos(angle_limit_deg / 2)`; smaller gives more charts and
  less stretch.
* `area_weight`: project charts: 0 (default) lets every face count the same
  when choosing projection directions, 1 weights them by area.
* `quality` (since 0.5.0): auto and seam charts. `standard` (default) is fast and no worse
  than Blender's Smart UV Project on stretch (L2 and worst triangle),
  packing efficiency, flips and overlap on every `uv_quality` input except
  one (`cylinder_256x96` packs below Smart UV): it also
  cuts edges sharper than 60 degrees, runs the stretch-minimising (ARAP)
  refinement only on charts whose conformal map stretches noticeably, and
  segments meshes of 2048 faces or more on small patches of faces. `high`
  gives the least stretch and fewest seams (no sharp-edge cuts, ARAP on
  every chart, face-level segmentation) and is slower.
* `layer`: the corner layer to write (`uv0`, `uv1`, ...).
* `use_marked_seams` (since 0.5.0): cut at the object's marked seams (`mark_seam`), in
  every method (default true).
* `use_pins` (since 0.5.0): keep pinned UVs (`uv_pin`) exactly where they are (default
  true). A chart with two or more pinned UVs is flattened around them
  (conformal, then isometric refinement with the pins held), whole: it is
  not split where it folds, the pins decide its shape; a chart with
  one is fitted to its previous UVs (rotation and scale) and moved onto the
  pin. Pinned charts stay where they are; the other charts are packed into
  the unit square as usual (they can overlap pinned charts: pin, then
  re-unwrap the region you are fixing, or unpin to pack everything).

```json
{"op":"uv_unwrap","object":"box","method":"auto","margin":0.01}
```

```json
{"op":"uv_unwrap","object":"box","method":"project","angle_limit_deg":66,"margin":0.005}
```

Result: `uv` = `{layer, charts, seam_edges, flipped, pack_efficiency,
l2_stretch, max_stretch, angle_distortion_deg}`. `flipped` is 0: a chart that
would fold is split. `l2_stretch` is 1.0 for a distortion-free unwrap.
`warnings` says when `layer` already had UVs (replaced, or its seams kept
with `keep_seams`), except for the UVs a primitive was created with:
`create_primitive`'s `uv0` (kept through edits, `duplicate`, and `join` /
`boolean` of primitives) is replaced quietly. Imported UVs and an earlier
`uv_unwrap` still warn. It also warns when `method: "seams"` gave a single chart. The face
count does not change, so `max_faces` never blocks it. With pins, `uv`
also has `pinned_charts` (charts held by pins, not packed).

### mark_seam

(since 0.5.0) Marks UV seams on edges, or clears them with `"clear":true`.
`uv_unwrap` cuts at marked seams in every method; `method: "seams"` cuts
only there (plus boundaries, and charts that are not disks are still cut).
Seams belong to the object: they are kept in the session and undo history,
written to glTF (as `mesh.extras.meshforge_seams`, pairs of vertex indices;
other tools ignore it) and read back on import, and they follow their edges
through edits that keep edge ids (`extrude`, `inset`, `transform`, `loop_cut`
gives both halves of a cut edge the seam, `subdivide` both child edges,
`mirror` gives the mirrored edges the seam, `join` keeps every part's). An
op that rebuilds edges (`boolean`, `decimate`, `bevel`, ...) warns when it
dropped seams, an op that kept an edge but lost its flag says so, and an op
that removes seam edges with their geometry (`delete_faces`) notes how many
went; mark them again where needed. `export_glb` writes the seams of the
mesh it exports: through a modifier stack that rebuilds edges (`bevel`,
`decimate`) the evaluated mesh has none, so the file carries no seams for
that object (apply or remove the modifier first, or export the cage).

Give one of:

* `edges`: edges, each as two vertex ids (`[[0,1],[1,2]]`).
* `select`: an edge selector (see "Tags"): `{"edges":"border","of":{"tag":"top"}}`
  (a cylinder's top rim), `{"sharper_than_deg":60}`, `{"edges":"vertical"}`.
* `from_uv`: a UV layer name: marks the edges where that layer's islands
  meet (seams from islands; for an imported model, or after `uv_unwrap`).
* none: the border of the selected faces, or the edges between selected
  vertices.

```json
{"op":"mark_seam","object":"box","select":{"edges":"border","of":{"tag":"top"}}}
```

```json
{"op":"mark_seam","object":"box","select":{"all":true},"clear":true}
```

Result: `seams` = `{changed, total}`. A warning says when nothing matched or
nothing changed. `query` with `"include":["seams"]` lists them.

### Shading and normals

(since 0.6.0) Shading belongs to the object, as in Blender: faces are flat or
smooth, edges can be marked sharp, and an object can carry custom normals.
Normals blend across every edge except open borders, sharp edges and the
edges of flat faces; each smooth fan takes the corner-angle-weighted mean of
its faces' normals. `export_glb` writes the object's shading by default
(`normals: "object"`); an object no shading command ever touched exports as
before (`auto`, 30 degrees), byte for byte. A command that gives such an
object shading state first marks the edges that auto smooth makes hard as
sharp, so only what it asks for changes look; a command that changes
nothing leaves no state. That freeze is made on the cage: on an object
with modifiers whose evaluated mesh would then look different (a bevel
modifier replaces the frozen edges, subdivide creases them) a partial
change (`mark_sharp`, `shade_*` with `faces`) is refused with a hint; set
every face first (`shade_auto_smooth`, `shade_smooth`, `shade_flat`).
Custom normals (`weighted_normals`,
`set_normals`) are written as they are; a geometry edit drops them (the
flags stay, so the object falls back to its flat faces and sharp edges).
Sharp edges follow their edges like seams (session, undo, `loop_cut`,
`subdivide`, `mirror`, `array`, `join`; `bevel`, `solidify` and a
merged `array` keep the parts of sharp edges they do not replace, as ops
and as modifiers); after an op that rebuilds the
mesh (`bevel`, `boolean`, `decimate`, `merge_by_distance`, ...) an edge
found again at the same two positions keeps its flag, and a warning counts
the ones lost. New edges an op creates are smooth: run
`shade_auto_smooth` or `mark_sharp` again. Sharp edges are written to glTF
as `mesh.extras.meshforge_sharp_edges` (vertex index pairs) and flat faces
as `mesh.extras.meshforge_flat_faces` (`"all"` or triangle indices), and
read back; an exported object also carries `mesh.extras.meshforge_shading`,
so a re-import keeps exporting the same normals. The CLI preview and the
wasm `meshData` (default `normals: "object"`) show the same normals as the
export. Results carry `shading`
`{changed, flat_faces, smooth_faces, sharp_edges, custom_normals}`;
`query` `"include":["shading"]` adds `winding_conflicts` and the sharp
edges.

Faces: `faces` (ids), or `"target":"selection"` (the selected faces);
default the whole object.

* `shade_smooth` (Blender's Shade Smooth): faces smooth, custom normals
  dropped; `keep_sharp_edges` (default true; false clears them, with
  `faces` or `target` only the edges of those faces).
* `shade_flat` (Shade Flat): faces flat, custom normals dropped.
* `shade_auto_smooth` (Shade Smooth by Angle): every face smooth and every
  edge sharper than `angle_deg` (default 30) marked sharp; existing sharp
  edges stay unless `"keep_sharp_edges":false`. It marks once: run it again
  after edits.

```json
{"op":"shade_smooth","object":"box"}
```

```json
{"op":"shade_auto_smooth","object":"box","angle_deg":30}
```

```json
{"op":"shade_flat","object":"box","faces":[0]}
```

`mark_sharp` / `clear_sharp` mark or clear sharp edges (Mark Sharp / Clear
Sharp): one of `edges` (vertex id pairs), `select` (an edge selector),
`from_seams: true` (the marked UV seams), `angle_deg` (edges whose faces
meet at more than this) or, for `clear_sharp`, `all: true`; none: the
border of the selected faces or the edges between selected vertices.
Custom normals still win over sharp edges (a warning says so). Normals an
import brought in without shading state are not exported (such an object
exports `auto`), so `mark_sharp` drops them and the export follows the
sharp edges. On an object without shading state, marking an edge that
auto smooth already shows hard changes nothing, and `clear_sharp` has
nothing to clear: its hard edges come from auto smooth (use
`shade_smooth`).

```json
{"op":"mark_sharp","object":"box","angle_deg":30}
```

```json
{"op":"clear_sharp","object":"box","all":true}
```

`weighted_normals` (the Weighted Normal modifier, applied) stores custom
normals that weigh each face around a vertex by `mode`: `face_area`
(default), `corner_angle` or `face_area_angle`. Faces are ranked by that
value from the largest; values within `threshold` (default 0.01) of their
rank's first value share it. With `weight` w (1..100, default 50) a face of
rank r weighs value * f^r, f = 50/w up to 50 and min(50/w, 2/(w-50)) above:
50 weighs by value alone, higher makes large faces dominate (bevelled
hard-surface models keep flat faces flat), lower favours small ones.
`keep_sharp` (default false) stops the blending at sharp edges and flat
faces. Measured against Blender 5.0.1's modifier as a black box.

```json
{"op":"weighted_normals","object":"box","mode":"face_area","weight":50,"keep_sharp":true}
```

`recalculate_normals` (Recalculate Outside; `"inside":true` for Inside)
makes the winding consistent across each connected region and points it
outwards: positive volume about the region's centre, which also orients
open shells; a flat region keeps the winding of its first face (lowest
id), as Blender does.
Faces that an import or a partial flip cut apart because their winding
disagreed are joined again where two open borders coincide and their
winding conflicts; shells that only touch (consistent winding) stay
separate, and faces dropped as degenerate are warned. `flip_normals` reverses faces
(custom normals turn with them); flipping part of a mesh cuts it along the
edges where the winding now disagrees. Both renumber when a face turns
(`renumbered: true`; flipping every face keeps the numbering) and report
`flipped` (and `regions`).

```json
{"op":"flip_normals","object":"box","faces":[0]}
```

```json
{"op":"recalculate_normals","object":"box"}
```

`set_normals` sets custom normals on the corners of the faces: `direction`
(one vector), or `from_object` (per corner, the other object's normals on
its nearest face, interpolated, so its hard edges stay hard: Blender's Data
Transfer of custom normals, nearest face interpolated; each corner looks
from its vertex nudged a little into its own face), or `"clear":true`
(remove them all). Corners outside `faces` keep what they showed.

```json
{"op":"set_normals","object":"box","direction":[0,1,0],"faces":[0]}
```

```json
[{"op":"create_primitive","kind":"uv_sphere","name":"normal_src","radius":2},
 {"op":"set_normals","object":"box","from_object":"normal_src"},
 {"op":"set_normals","object":"box","clear":true},
 {"op":"delete_object","object":"normal_src"}]
```

### uv_pin

(since 0.5.0) Pins UV corners of a layer (default `uv0`), or unpins them
with `"clear":true`. `uv_unwrap` keeps pinned UVs exactly where they are
(see `use_pins`) and `uv_relax` does not move them: a pinned corner keeps its
stored value bit for bit. Pinned corners of one UV point that hold different
values (an old seam that is no longer a seam) each keep their own value, so
the chart is torn there, and `uv_unwrap` warns: mark a seam along it. Pins are stored as the
corner layer `<layer>_pin` (removed once nothing is pinned); edit the pinned
UVs by hand, then re-unwrap to fit the rest of their charts around them.

* `vertices`: pin every corner at these vertices.
* `all`: every corner (with `clear`: unpin everything).
* neither: the corners of the selected faces, or at the selected vertices.
* `layer`: the UV layer; it must exist to pin.

```json
{"op":"uv_pin","object":"box","vertices":[0,1,2,3]}
```

Result: `pins` = `{changed, total}` (corners).

### uv_stitch

(since 0.5.0) Stitches UV islands together along seam edges: both sides of each edge get
the same UVs (Blender's Stitch). By default the smaller island of each pair
is first moved rigidly (rotation and translation) so the edges line up, then
the points are merged at their midpoint; `"snap_islands": false` only merges
the points (the islands stretch near the seam). The stitched edges' marked
seams are cleared (`"clear_seams": false` keeps them). Edges on a boundary,
already continuous, or joining two mirrored islands are skipped. Where
three or more islands meet at a stitched vertex, all their points there
become one. Pinned UVs (`uv_pin`) never move: an island holding a pin is
never the one moved, and a stitched point with pinned corners takes their
value (pinned corners with different UVs leave that point open, with a
warning).

* `edges` (vertex id pairs) or `select` (an edge selector); neither: the
  border of the selected faces, or the edges between selected vertices.
* `layer`: the UV layer (default `uv0`; must exist).

```json
{"op":"uv_stitch","object":"box","select":{"edges":"border","of":{"tag":"top"}}}
```

Result: `uv` (metrics after) with `stitched_edges` and `moved_islands`, and
`seams` `{changed, total}` (the marked seams cleared).

### uv_align

(since 0.5.0) Aligns UVs. `mode: "rotate"` (default) turns each island so its edges
follow the u and v axes (length-weighted, modulo 90 degrees), keeping its
centre (Blender's Align Rotation). `mode: "straighten"` puts the selected
UV points on one line: the same u (`axis: "u"`), the same v (`"v"`), or
whichever spread is smaller (`"auto"`, default) (Blender's Align); corners
of other faces holding the same UV points move with them, so no seam opens.
Pinned UVs (`uv_pin`) never move: rotate leaves islands holding a pin as
they are, and straighten runs the line through the pinned points (both with
a warning).

* `selected_only`: rotate only the islands of the selected faces (default
  false); straighten acts on the selection (default true; an error if
  nothing is selected).

```json
{"op":"uv_align","object":"box","mode":"rotate"}
```

Result: `uv` (metrics after) with `moved_islands` and `moved_corners`.

### uv_texel

(since 0.5.0) Texel density: how much UV space each island gets per unit of surface,
reported in texels per metre at a texture `resolution` (default 1024).

* `mode`: `measure` (default; changes nothing) reports the islands' area-weighted
  `mean`, `min`, `max` and `cv` (spread: standard deviation / mean, 0 when
  every island has the same density); `equalize` gives every island the mean
  density (Blender's Average Islands Scale); `set` gives every island
  `density` texels per metre.
* `object`, or `objects` for one density across several objects (a prop's
  parts textured at the same scale).
* `layer`: the UV layer (default `uv0`; must exist).

Islands holding a pinned UV (`uv_pin`) keep their density (with a warning);
NaN or infinite UVs are an error, and so is a density that would move UVs
beyond ±1e9. Islands scale about their own centres and are not repacked: run `uv_unwrap`
(or `uv_lightmap`) afterwards if they must not overlap or must fit the unit
square (a warning says so).

```json
{"op":"uv_texel","objects":["box","plank"],"mode":"equalize"}
```

Result: `texel` = `{layer, resolution, islands, mean, min, max, cv,
cv_before}` (after; `cv_before` for equalize / set).

### uv_udim

(since 0.5.0) Packs the islands of a UV layer over UDIM tiles, each island inside one
tile. Tile `1001 + k` covers `u` in `[k % 10, k % 10 + 1]` and `v` in
`[k / 10, k / 10 + 1]` (v up, the UDIM convention; glTF stores v down, so
the stored v of row `r` is in `[-r, 1 - r]`). Islands keep their shape and
their relative sizes, and get rotation and a margin inside their tile.
Every island in every tile is scaled by the same factor (each tile is
packed, then all are brought to the smallest tile's scale: the fullest tile
is filled, the others keep some room), so islands that shared one texel
density still do; run `uv_texel` with `equalize` first to even it out (as
Blender's Average Islands Scale before Pack Islands). Pinned UVs are not kept: every island is packed (with a warning).
NaN or infinite UVs are an error.

* `assign`: `balance` (default) spreads the islands over `tiles` tiles
  (default 4), balancing their area; `keep` packs each island inside the
  tile its centre is in now (Blender's Pack Islands with closest UDIM).
* `margin`: gap between islands and to the tile border, tile units
  (default 0.005, max 0.2).
* `layer`: the UV layer (default `uv0`; must exist).

```json
{"op":"uv_udim","object":"box","tiles":2}
```

Result: `udim` = `[{tile, islands, efficiency}, ...]` (the tiles used) and
`uv` (metrics after; UVs outside the unit square are expected).

### uv_lightmap

(since 0.5.0) Writes lightmap UVs into a second UV layer (default `uv1`): charts that
never overlap, packed into the unit square with a padding in texels at a
lightmap resolution, so a baker writes each texel once and filtering does
not bleed between charts (Blender's Lightmap Pack). `uv0` and other layers
are not touched. glTF export writes `uv1` as `TEXCOORD_1`.

* `layer`: the layer to write (default `uv1`; `uv0` is refused: it holds the
  texture UVs, which `uv_unwrap` writes).
* `resolution`: the lightmap size in texels, 16 ..= 16384 (default 1024).
* `padding`: gap between charts and to the border, texels at `resolution`
  (default 2, max 64).
* `islands`: `auto` (default: automatic low-stretch charts, fewest seams),
  `faces` (one chart per face, like Blender's Lightmap Pack: each face
  laid flat and packed by its bounding rectangle; no stretch, many seams) or `seams` (the marked seams).
* `quality`: `standard` (default) or `high`, as `uv_unwrap`.

```json
{"op":"uv_lightmap","object":"box","resolution":512,"padding":4}
```

Result: `uv` as for `uv_unwrap` plus `padding_px`, the padding kept. When
that many charts cannot keep the padding it is narrowed and a warning says
so (raise `resolution`, or use `islands: "auto"` for fewer charts).

### uv_relax

(since 0.5.0) Relaxes existing UVs towards the 3D shape, island by island (as-rigid-as-possible
iterations with an inversion-free line search; Blender's Minimize Stretch):
less stretch and angle distortion, never a new flipped triangle. Pinned
corners stay; each island keeps its size, and an island without pins keeps
its centre. Islands are the layer's own (faces joined where the UVs agree);
seams and packing do not change.

* `layer`: the UV layer (default `uv0`; must exist).
* `iterations`: most iterations per island (default 20, 1 ..= 1000); an
  island stops early once nothing moves.
* `selected_only`: only the selected faces' UVs move (with a vertex
  selection: faces whose vertices are all selected); default false.

```json
{"op":"uv_relax","object":"box","iterations":30}
```

Result: `uv` as for `uv_unwrap` (after relaxing) plus `relaxed_islands`
and `l2_stretch_before`. Islands may grow into a neighbour's margin when a
squeezed island relaxes; re-pack with `uv_unwrap` if they must not touch.

### query

Reads information without changing anything. `include` lists any of:
`counts` (live and slot counts, triangles, shells, boundary loops; 0 loops =
closed; these are the object's own mesh, whose ids edits use, and for an
object with modifiers `counts.evaluated` adds `{vertices, edges, faces,
triangles}` of the evaluated stack, matching `bbox`), `bbox` (what export writes; for an object with modifiers the
evaluated stack, plus `cage_bbox` for its own mesh; always the bind pose:
a posed object adds `pose` with its rotations and the posed `bbox`,
`volume` and `closed`; an object made by `animal` adds `animal`, its
`species` and the `spec_version` it was made from), `selection`, `faces` (id, centroid, normal, area, vertex
ids, tags), `vertices` (id, position), `validate` (topology, plus
`zero_area_faces` / `degenerate_edges` counts with example ids, and
`self_intersections`: the number of face pairs of one connected shell that
pass through each other (the surface crosses itself), with up to 16
`self_intersection_pairs`; `valid` is false if there are any.
`touching_vertices` counts vertex pairs of one surface (a connected
shell; vertices on a boundary are left out) within the weld tolerance
(1e-6 of the bbox diagonal) that share no edge: the surface pinches onto
itself (a boolean of parts that only touch along a face can leave such a
zero-thickness wall), with up to 16 `touching_vertex_pairs` and a note in
`warnings`; it leaves `valid` true. The count stops at 10000 (or after a
bounded number of tests on a mesh with many vertices in one spot), and
`touching_vertices_capped` is then true: read it as "10000+".
`overlapping_parts` counts pairs from different shells (separate parts
overlapping in one object, normal for kitbashed props), with up to 16
`overlapping_part_pairs` and a note in `warnings`; they leave `valid` true.
On meshes over 20000 triangles an even sample of 20000 is probed and
`self_intersections_sampled` says so), `objects` (every object and
skeleton; a hidden object's entry has `"hidden":true`), `modifiers` (the modifier stack, see above), `tags` (each face
tag present with its face count, `{"side":4,"top":1,...}`), `volume` (or
its synonym `area`: adds `volume`, the enclosed volume, signed so it is
negative when the faces point inwards and meaningful only when closed;
`area`, the surface area; and `closed`, true when there are no boundary
loops; all of what export writes, in bind pose (the posed values are
under `bbox`'s `pose`); `volume` is left out of an open mesh,
and the shells of one object are summed, so overlapping shells count their
shared space twice), `closed` (only `closed`), `valid` (the same as
`validate`), `seams` (since 0.5.0; marked UV seams: `{count, edges, pinned}` with the seam
edges as vertex id pairs and the pinned UV corners per layer that has
pins), `transform` (parent, children, local and world transform,
collections; see "Scene graph"). `faces` entries
also list each face's `tags`. Default: `["counts","bbox","selection"]`, or `["objects"]` when
no `object` is given. `faces` / `vertices` details cover the given ids, else
the selection, else everything, up to `limit` (256).

```json
{"op":"query","object":"box","include":["counts","bbox","faces"],"limit":50}
```

**Scene table.** Without `object` (or with `"objects":"*"` or a list of
names), `query` returns one row per object in `query.scene` (hidden
objects too, with `"hidden":true`): `name` and
what `include` asks for, of what export writes: `bbox` as `[min, max]`,
`counts` as `tris` and `shells`, `volume` (when closed), `area`, `closed`,
`validate` as `valid`, `tags` as each face tag on the object and its face
count (`{}` when it has none). The default is `["bbox","closed"]`;
`selection`, `faces`, `vertices` and `modifiers` need one object. One call
checks a whole build: `["counts","tags"]` lists every asset's parts
(`shells`) and part tags. A brief reply rounds the rows like any query and
keeps the first 32 (then `brief_truncated`). Skeletons have no rows (a
session holding only skeletons gets an empty `scene`): `["objects"]`
without an object lists the objects and skeletons (counts, selection
size).

```json
{"op":"query"}
```

```json
{"op":"query","objects":"*","include":["volume","closed"]}
```

Result for a 2 m cube and an open grid:
`"query":{"scene":[{"name":"box","volume":8,"area":24,"closed":true},{"name":"sheet","area":1,"closed":false}]}`.

```json
{"op":"query","objects":"*","include":["counts","tags"]}
```

Result for a default chair and table: `"query":{"scene":[{"name":"chair","tris":828,"shells":21,"tags":{"backrest":92,"legs":134,"seat":208}},{"name":"table","tris":792,"shells":18,"tags":{"apron":104,"legs":150,"tabletop":182}}]}`.

```json
{"op":"query","object":"chest","include":["modifiers"]}
```

```json
{"op":"query","object":"box","include":["volume"]}
```

Result for the 2 m cube: `"query":{"volume":8,"area":24,"closed":true}`.

Result: `{"op":"query","object":"box","counts":{...},"query":{"counts":{"vertices":8,"edges":12,"faces":6,"triangles":12,"vertex_slots":8,"face_slots":6,"shells":1,"boundary_loops":0},"bbox":{"min":[-1,-1,-1],"max":[1,1,1],"center":[0,0,0],"size":[2,2,2]},"faces":[{"id":0,"centroid":[0,0,-1],"normal":[0,0,-1],"area":4,"vertices":[0,2,3,1]},...]},...}`

### import_gltf

Imports `.glb` or `.gltf` (embedded buffers) given as base64 (a
`data:...;base64,` prefix is fine). Each mesh node becomes an object, each
skin a skeleton. `name` names a single object, or prefixes several
(`name/node`); default: the node names.
A name that is taken gets a number (`wheel.1`): one the session has, or one
several nodes have, which the first in the file keeps (nodes with a mesh come
first, then meshes no node has, then the other nodes and some instance sets,
parents first). `created_objects` lists what they are called.

A file with a node tree (parents above its meshes, empties, cameras,
`KHR_lights_punctual` lights, or `EXT_mesh_gpu_instancing`) keeps it: see
"Scene graph". Nodes that share a mesh become linked duplicates: stored
once, but each on its own to edit (`on_edit` is `single_user`: an edit or a
modifier gives that one a mesh of its own and leaves the others;
`set_linked_edit` with `all` makes edits change every one). Instance
tables become instances. `"keep_nodes":false` flattens it: one plain mesh
object per mesh node, in place. A flat file (every mesh node a root, or
under its skeleton, and none animated away from the origin) reads the same
either way. A node scaled to nothing is flattened with a warning. Flattening
reads an instanced mesh once and warns. Unless flattened, each instance
counts as one face against `max_total_faces`. A file may hold at most
1048576 instances; an instance table without data is refused.

```json
{"op":"import_gltf","data":"Z2xURgIAAAA...","name":"hero"}
```

Result: `created_objects`, and `counts` for a single object; `warnings` list
repairs (non-manifold edges cut, vertices split).

Materials come in as session materials with their factors, texture maps
(base colour, metallic-roughness, normal, occlusion, emissive, with UV set,
`KHR_texture_transform` and sampler), emissive colour and strength, alpha
mode and texture-free extensions (others are dropped with a warning). The
images they use are loaded into the session as the file's own bytes
(named after the glTF image; an image already loaded with the same bytes
is reused), so exporting again writes the same texture bytes. Vertex
colours (`COLOR_0`) come in as the `color0` layer.

An image that cannot be read (a broken data URI or buffer view) costs only
the texture maps using it: they are dropped with a warning, and the rest
of the materials come in. A texture that names both a core image and a
WebP / KTX2 one (`EXT_texture_webp`, `KHR_texture_basisu`) keeps the core
image, the file's own fallback, so a re-export writes only that; WebP- or
KTX2-only textures are kept as they are. AVIF-only textures
(`EXT_texture_avif`) are dropped with a warning.

Since 0.6.0, morph targets come in as shape keys (names from the mesh's
`extras.targetNames`, values from the node's or mesh's `weights`; the
settings meshforge writes in `extras.meshforge_shape_keys`, a muted key's
value among them, are restored),
and animations as actions (see `keyframe`): joint channels in pose space,
`weights` channels as shape-key channels, and transform channels of
unskinned mesh nodes whose parents are not animated and that are scaled
evenly (with `"keep_nodes":false`, only of unparented nodes at the origin);
such a node gets a mesh of its own. The result's `action` lists them. Channels
that drive something not imported are dropped with a warning, and so are
channels whose keys break the rules `keyframe` keeps (times 0..=1000000 s
and increasing, finite values, at most 1048576 keys) and animations past
the session's 1024 actions. Each channel's output must hold exactly what
its path takes per key (3 floats for translation and scale, 4 for
rotation, one per shape key for weights, x3 for cubic), and one import
reads at most 33554432 key floats in all (more channels are left out with
a warning). A primitive with more than 256 morph targets, or a mesh whose
targets would pass 67108864 offsets, is refused (`import_failed`); a target with the wrong vertex count, or
primitives with different target counts, give a warning and zero offsets.

### import_obj

Imports Wavefront OBJ text given as base64, as one object (default name
`obj`).

```json
{"op":"import_obj","data":"diAwIDAgMAp2IDEgMCAwCnYgMSAxIDAKdiAwIDEgMApmIDEgMiAzIDQK","name":"quad"}
```

### export_glb

Exports `objects` (default all) with their skeletons as binary glTF, with
their modifier stacks evaluated (`"apply_modifiers":false` exports the
cages instead). Hidden objects (`set_visibility`) are left out unless
`"include_hidden":true`: by default silently, and when `objects` names
them with a warning; naming only hidden objects (or a default export of
a session whose objects are all hidden) is an `invalid_argument`.

```json
{"op":"export_glb","objects":["box"]}
```

Options: `normals` `object` (since 0.6.0; the default: each object's shading, see "Shading
and normals"; an object never shaded writes `auto`), `auto` (hard edges
sharper than `angle_deg`, default 30), `flat` (faceted), `smooth`, or
`keep` (normals stored by an unedited import). `auto` and `smooth` also
keep sharp edges and flat faces hard. Vertices are split wherever normals or UVs differ, so
hard edges stay hard in any engine. `path` is echoed back in the result:
the core never touches the filesystem, the CLI writes the file there.
Faces with a material (`set_material`) export as one glTF primitive per
material, with PBR `baseColorFactor`, `metallicFactor` and
`roughnessFactor`, plus its texture maps: the images they use are
embedded in the GLB as the bytes that were loaded (external `uri` images
stay references), with samplers and `KHR_texture_transform`; WebP and KTX2
images are written through `EXT_texture_webp` / `KHR_texture_basisu`
(listed as required). Vertex colours export as `COLOR_0`.

```json
{"op":"export_glb","objects":["box"],"normals":"flat","path":"out/box.glb"}
```

```json
{"op":"export_glb","normals":"auto","angle_deg":40}
```

Skinned objects export in bind pose with their skin, whatever their
`pose`. `"pose_clip":true` also writes the pose as a one-key animation
clip named `pose` (time 0, one rotation channel per posed joint; those
joint nodes carry `translation`/`rotation`/`scale` instead of `matrix`),
so three.js (`AnimationMixer`) or Blender show the posed rig. It needs a
posed object among the exported ones (else `invalid_argument`, field
`pose_clip`); objects sharing a skeleton with different poses give a
warning, and the clip uses the first one's (example under `pose`). A
posed joint whose bind is scaled unevenly gets a warning: glTF applies the
clip's rotation after that scale, so viewers show the pose only
approximately.

Skin weights are written 4 per vertex (`JOINTS_0`/`WEIGHTS_0`, what
three.js reads): a vertex with more keeps its 4 largest, rescaled to sum
to 1, and the result warns. `"max_influences":8` (since 0.6.0) writes up to 8
(`JOINTS_1`/`WEIGHTS_1` too); other values are `invalid_argument`.
Either way an unweighted vertex binds fully to joint 0 (glTF needs each
vertex's weights to sum to 1). Only objects with a skeleton that has
joints get weights, so only they count toward the warning. It counts
raw entries: export does not merge a joint listed twice on a vertex (from
an imported file), so such a vertex can lose a real influence to the trim
and is warned; any weight edit merges the repeats first.

Since 0.6.0, shape keys are written as morph targets (`POSITION` and, unless
`"morph_normals":false`, `NORMAL` offsets, as sparse accessors when
only some vertices move; key values as the mesh's
default `weights`; names in `extras.targetNames`). With modifiers applied,
each key goes through the stack (a mirror modifier mirrors it too). The
session's actions are written as glTF animations over the exported
objects and skeletons (`"animations":false` leaves them out): joint and
object `translation` / `rotation` / `scale` channels and one `weights`
channel per object with keyed shape keys (glTF allows one; keys with
different interpolations are merged into a linear channel, with a
warning). LINEAR, STEP and CUBICSPLINE samplers are kept as they are; a
cubic channel with one key is written as STEP. Transform channels of a
skinned object are left out with a warning: glTF ignores a skinned mesh's
own transform, so key its skeleton's joints instead. A muted key is
written with weight 0 and keeps its value in `extras.meshforge_shape_keys`.

Once an object has a place in the scene graph (see "Scene graph"), the file
holds the node tree: parents, empties, cameras and lights
(`KHR_lights_punctual`), collections in `extras`, and each shared mesh once.
A child whose parent is not exported goes to the nearest one that is, in
place. Skinned objects, and objects with an animated transform, are written
as roots in place (an animated linked copy or scatter set with a mesh of its
own; the copies of a set that was stretched lose their shear, with a
warning). Linked
copies that need a mesh of their own (that, or a shear no node can hold)
and animated sets (one mesh each, not one per copy) count against
`max_total_faces`: over it the export is refused. Scatter instances are one node per copy, or with
`"instancing":"gpu"` one node with an `EXT_mesh_gpu_instancing` table (much
smaller; the viewer must support it); over 65536 copies need `gpu`. Otherwise the file is flat, as always.

Hair objects export as `LINES` primitives (see `hair_generate`); the
result's `stats.line_segments` counts their segments.

Result: `{"op":"export_glb","glb_base64":"Z2xURgIAAAA...","glb_bytes":1684,"path":"out/box.glb","stats":{"tris":12,"vertices":24,"bbox":{...},"glb_bytes":1684},...}`

### helix

A helix rising along +Y, starting at `(radius, 0, 0)`: `turns` turns of
`pitch` rise each (default 3 of 0.25 at radius 0.5), the radius scaled
linearly to `radius * taper` at the end (default 1). `handedness` `right`
(default) turns counter-clockwise seen from above while rising, like a
standard screw; `left` the other way. `segments_per_turn` (default 32) sets
the path resolution.

By default a tube of `tube_radius` (0.05) with `tube_segments` (8) is swept
along the helix (rotation-minimising frames, so it does not twist) and
closed with flat caps (`capped`, default true): a spring, a coil, a spiral
handle. The tube must stay clear of the axis (`tube_radius` below the
smallest helix radius) and of the next turn (`2 * tube_radius` below
`pitch`); otherwise the command fails and says which to change. The result
also has `path_length`.

```json
{"op":"helix","name":"spring","radius":0.3,"pitch":0.15,"turns":6,"tube_radius":0.03}
```

With `"output":"path"` no object is made: the result holds the path as
`points` (`[[x,y,z],...]`, start to end, `center` added) and `path_length`,
ready to pass to a sweep as its path. (This tube is a minimal built-in
sweep; it will share the general sweep op's code once that lands.)

```json
{"op":"helix","radius":0.5,"pitch":0.2,"turns":2,"segments_per_turn":16,"output":"path"}
```

### thread

A threaded rod along Y, centred on the origin (a bolt shaft): a closed,
manifold shell whose surface follows a trapezoid screw thread between the
root radius `radius - depth` and the crest `radius` (default 0.25), with
`pitch` (0.1) between crests over `length` (1). `depth` defaults to 0.6 x
pitch. `runout` (default true) fades the thread out over one pitch at each
end, so the ends are plain discs. `segments` (32) vertices around and
`rows_per_pitch` (12) rows per pitch set the resolution; `handedness`
`right` (default) or `left`. Join a head on top for a bolt:

```json
[
  {"op":"thread","name":"bolt","radius":0.1,"length":0.6,"pitch":0.05},
  {"op":"create_primitive","kind":"cylinder","name":"head","radius":0.18,"height":0.1,"segments":6,"center":[0,0.35,0]},
  {"op":"join","objects":["bolt","head"]}
]
```

### import_stl

Imports an STL file (binary or ASCII) given as base64, as one object
(default name `stl`). STL repeats every corner per triangle; corners closer
than `weld_distance` (default 1e-5; 0 = identical corners only) become one
vertex, so the result is a proper half-edge mesh that edit ops, booleans and
UV unwrap can use. `"z_up":true` turns a Z-up file (3D printing, CAD) to
meshforge's Y-up. A binary file whose header starts with `solid` is still
read as binary.

```json
{"op":"import_stl","data":"c29saWQgdApmYWNldCBub3JtYWwgMCAwIDEKb3V0ZXIgbG9vcAp2ZXJ0ZXggMCAwIDAKdmVydGV4IDEgMCAwCnZlcnRleCAwIDEgMAplbmRsb29wCmVuZGZhY2V0CmVuZHNvbGlkIHQK","name":"tri"}
```

The result's `import` block says what was read and repaired:
`{"format":"ascii","triangles":1,"vertices":3,"watertight":false,"degenerate":0,"nonmanifold_edges":0,"split_vertices":0,"boundary_edges":3}`.
Non-manifold input is never rejected: edges used by 3+ triangles or with
flipped winding are cut, shells touching at one vertex are split, and
collapsed triangles are dropped, each counted there and in a warning. A
closed result (`watertight` true) is ready for `boolean`; for an open one try
a larger `weld_distance`.

### export_stl

Exports `objects` (default all) as one binary STL: every face triangulated,
facet normals from the triangles, no materials or UVs. Hidden objects
(`set_visibility`) are left out unless `"include_hidden":true`, as in
`export_glb`. Modifier stacks are
evaluated unless `"apply_modifiers":false`. `"z_up":true` writes Z-up for
slicers and CAD. Posed objects (`pose`) are written in bind pose unless
`"posed":true` (a 3D print of a posed figure). `path` is echoed back; the
CLI writes the file there.

```json
{"op":"export_stl","objects":["tri"],"z_up":true,"path":"out/tri.stl"}
```

Result: `{"op":"export_stl","stl_base64":"bWVzaGZvcmdl...","stl_bytes":134,"path":"out/tri.stl","stats":{"tris":1,"vertices":3,"bbox":{...}},...}`

### export_obj

(since 0.7.0) Exports `objects` (default all) as Wavefront OBJ, one `o` per object, with
polygons kept, UVs (`uv0`), normals as in `export_glb` (`normals`,
`angle_deg`), and face tags as groups (`g`; else the groups an `import_obj`
recorded). When a face has a material, `mtl_base64` holds the library:
colour, opacity, roughness, metalness and emission (textures stay in glTF,
with a warning). `"z_up":true` writes Z-up. Modifier stacks are evaluated
unless `"apply_modifiers":false`; hidden objects are left out unless
`"include_hidden":true`; hair is left out. Names become single OBJ words
(spaces turn into `_`), and equal ones get a suffix (`a_b`, `a_b.1`).
`mtl_name` is the library's file name as the OBJ refers to it
(`my chair.obj` names `my_chair.mtl`): write `mtl_base64` under that name
beside the OBJ. The CLI does, and adds a warning to the result when it
replaces an existing file.

Every linked copy and instance is written out in OBJ, PLY, STL and 3MF, so
more than `max_total_faces` faces together are refused (`budget_exceeded`).

```json
{"op":"export_obj","objects":["box"],"path":"out/box.obj"}
```

Result: `{"op":"export_obj","file_base64":"IyBtZXNo...","file_bytes":412,"path":"out/box.obj","stats":{"tris":12,"vertices":8,"faces":6,"bbox":{...}},...}`

### export_ply

(since 0.7.0) Exports `objects` as one PLY, polygons kept, with normals, UVs (`s`, `t`)
and vertex colours (`red green blue alpha`) when a mesh has them. PLY holds
these per vertex, so a vertex splits where its corners differ. `format` is
`binary` (little-endian) or `ascii`; the other fields are `export_obj`'s.

```json
{"op":"export_ply","objects":["box"],"format":"ascii","path":"out/box.ply"}
```

### import_ply

(since 0.7.0) Imports an ASCII or binary (either byte order) PLY given as base64 as one
object (default name `ply`): polygons, normals, UVs (`s t`, `u v` or
`texture_u texture_v`) and vertex colours; other properties and elements are
skipped. PLY has no per-corner normals, UVs or colours, so writers split
vertices for them; on import, vertices at exactly the same position are
joined again where the faces allow it, and their values become per corner
(UVs that are not finite read as 0). A malformed file is refused (`import`) and a header count is
checked against the data and the face budget before anything is built.
`"z_up":true` turns a Z-up file.

```json
{"op":"import_ply","data":"cGx5CmZvcm1hdCBhc2NpaSAxLjAK...","name":"scan"}
```

### export_3mf

(since 0.7.0) Exports `objects` as a 3MF package for 3D printing: Z-up, in millimetres
(`mm_per_unit`, default 1000: a unit is a metre), one 3MF object each, with
their base colours. Faces without a material take the first material of
their object (3MF colours a whole object or each face). Meshes that are not
closed are written with a warning.

```json
{"op":"export_3mf","objects":["box"],"mm_per_unit":10,"path":"out/box.3mf"}
```

### set_limits

Sets the face budget `max_faces` (1..=16777216, default 200000): the
largest face count one object may reach through any command, and
`max_total_faces` (1..=67108864, default 1000000): the most faces all
objects may have together (evaluated stacks included). Without fields it
only reports the limits and the current `total_faces`. Lowering a limit
below what the session already holds succeeds with a warning, and undo, redo
and restore still go back to it, whatever its size; only one that would make
live `remesh`, `skin` or `decimate` stages grow past `max_total_faces` is
refused until that is raised. Not recorded
in undo history. The CLI's `--max-faces` and `--max-total-faces` set the
same values.

```json
{"op":"set_limits","max_faces":500000}
```

```json
{"op":"set_limits"}
```

```json
{"op":"set_limits","max_total_faces":2000000}
```

Result: `{"op":"set_limits","limits":{"max_faces":500000,"max_total_faces":2000000,"total_faces":1234},...}`

### inset

Shrinks faces (default: the face selection) inside their own outline by
`thickness` (>= 0), joined to the old outline by a ring of quads, then
moves them `depth` along their normals (default 0; negative = into the
surface, for panels and recesses). By default the faces inset together as
one region; `"individual":true` insets each face on its own (a panel per
crate side). Selects the inset faces. A thickness that would fold a face
over itself is an `invalid_argument` whose `valid_range` gives the largest
that fits.

```json
[
  {"op":"create_primitive","kind":"cube","name":"crate"},
  {"op":"select","object":"crate","select":{"all":true}},
  {"op":"inset","object":"crate","thickness":0.08,"depth":-0.03,"individual":true}
]
```

```json
{"op":"inset","object":"crate","faces":[3],"thickness":0.1}
```

### displace

Moves vertices along their normals by seeded fractal noise: rocks,
lumpy foliage, terrain. `noise`: `seed` (0), `amplitude` (0.1, world
units, the peak offset), `frequency` (1, bumps per unit), `octaves` (1,
up to 8; more = finer detail), `lacunarity` (2), `gain` (0.5). Acts on
the whole object, or only on `faces` / `vertices` if given. The noise is
gradient noise with an integer hash, so the same seed gives the same shape
on every run and thread count of the same build; between platforms
(x86-64, wasm32, ARM) the last bits can differ.

```json
{"op":"displace","object":"leaves","noise":{"seed":7,"amplitude":0.08,"frequency":2,"octaves":3}}
```

### set_material

Creates or updates a named material and assigns it. `name` defaults to
the object name; an existing material of that name is reused, and the
`color` / `metallic` / `roughness` you give update it (every face using it
changes). `color` is linear `[r,g,b]` or `[r,g,b,a]` in 0..=1 (new
materials: 0.8 grey, `metallic` 0, `roughness` 0.8). By default every
face of the object gets it; `"target":"selection"` assigns the face
selection, `faces` explicit ids. Materials stay on their faces through
every edit, `duplicate` and `join`.

```json
{"op":"set_material","object":"crate","name":"wood","color":[0.55,0.38,0.2],"metallic":0,"roughness":0.8}
```

```json
{"op":"set_material","object":"crate","name":"panel","color":[0.4,0.27,0.14],"target":"selection"}
```

**Texture maps.** `base_color_texture`, `metallic_roughness_texture`
(roughness in G, metallic in B), `normal_texture` (tangent space, the
glTF / MikkTSpace convention), `occlusion_texture` (R) and
`emissive_texture` each take `{image, uv?, offset?, scale?, rotation_deg?,
rotation?, transform_uv?, wrap_u?, wrap_v?, filter?, min_filter?, strength?}`:
`image` names a `load_image` (or imported) image; `uv` picks the UV set
(0 = `uv0`); `scale` then `rotation_deg` then `offset` transform the UVs
(`KHR_texture_transform`: `"scale":[4,4]` tiles 4 times; `rotation` is the
same angle in radians, glTF's unit, and is what imported textures report,
exactly as in the file); `wrap_u` /
`wrap_v` are `repeat` (default), `clamp` or `mirror`; `filter` `nearest`
suits pixel art; `strength` is the normal map's bump scale or the
occlusion strength (other maps refuse it). Colour maps multiply the
factors, so a textured material usually keeps `color` white.
`anisotropy_texture` (`KHR_materials_anisotropy`: R, G the direction in
the tangent frame mapped from -1..1 to 0..1, B the strength; brushed metal,
hair flow) takes the same keys, with `anisotropy_strength` (0..1; default
1 with a map, else 0) and `anisotropy_rotation` (radians from the tangent).
`clear_textures` removes maps (`["normal"]`). A textured `asset` looks darker
than its `color`, and its `leaves` need their picture: see "Textures" under
`asset`. `emissive` `[r,g,b]` and
`emissive_strength` make it glow; `alpha_mode` `mask` with `alpha_cutoff`
cuts out leaves and fences, `blend` blends; `double_sided` draws both
sides. Values you leave out keep their current value.

Images come from `load_image` (bytes, or an external `uri` as here):

```json
[{"op":"load_image","name":"wood_albedo","uri":"textures/wood_albedo.png"},{"op":"load_image","name":"wood_normal","uri":"textures/wood_normal.png"},{"op":"load_image","name":"wood_orm","uri":"textures/wood_orm.png"}]
```

```json
{"op":"set_material","object":"crate","name":"wood","color":[1,1,1],"base_color_texture":{"image":"wood_albedo"},"normal_texture":{"image":"wood_normal","strength":0.8},"metallic_roughness_texture":{"image":"wood_orm"},"occlusion_texture":{"image":"wood_orm"}}
```

```json
{"op":"set_material","object":"crate","name":"tiles","base_color_texture":{"image":"wood_albedo","scale":[8,8],"rotation_deg":90},"roughness":0.6,"target":"selection"}
```

```json
{"op":"set_material","object":"crate","name":"grille","base_color_texture":{"image":"wood_albedo"},"alpha_mode":"mask","alpha_cutoff":0.4,"double_sided":true,"faces":[0]}
```

Errors: `invalid_argument` (field e.g. `normal_texture.image`) for an image
that is not loaded (the expected value lists the loaded names), a `uv`
above 7, a `strength` on a map that has none, or a map both set and
cleared.

### paint_vertex_colors

Paints vertex colours: linear RGBA per face corner, kept in the `color0`
layer and exported as glTF `COLOR_0` (engines multiply it with the base
colour, or use it for masks and tinting). `color` paints one colour;
`gradient` spreads 2 to 16 `colors` evenly along a line (`from` -> `to`,
`kind` `linear`, the default) or out from a `center` to a `radius`
(`kind` `radial`), clamped past the ends. By default every face is
painted; `faces` paints those faces' corners (sharp borders: neighbours
keep their colours), `vertices` the corners around those vertices, and
`"target":"selection"` the selected faces or vertices. Unpainted corners
are white. `"remove":true` deletes the colours. Colours stay on their
corners through every edit, modifiers, `duplicate` and `join`.

```json
{"op":"paint_vertex_colors","object":"leaves","gradient":{"colors":[[0.25,0.15,0.05],[0.2,0.6,0.15]],"from":[0,0,0],"to":[0,3,0]}}
```

```json
{"op":"paint_vertex_colors","object":"crate","faces":[4],"color":[0.9,0.1,0.1]}
```

```json
{"op":"paint_vertex_colors","object":"box","gradient":{"kind":"radial","colors":[[1,1,1],[0.3,0.3,0.3]],"center":[0,0.5,0],"radius":1.2}}
```

Result: `painted_corners`, plus the usual `counts` / `stats`.

Errors: `invalid_argument` for a missing colour (field `color`), both
`color` and `gradient`, a gradient with fewer than 2 or more than 16
colours, a linear gradient without `from`/`to` (or with `from` equal to
`to`), or a radial one without `center`/`radius`.

### duplicate

Copies an object (geometry, materials, selection, and its `set_visibility`
flag: a copy of a hidden object is hidden) to a new object, `name`
defaulting to the source name made unique (`crate.1`). Optional
`translate`, `rotate_deg`, `scale` and `pivot` transform the copy as
`transform` with `"target":"object"` would. `"linked":true` shares the mesh
instead of copying it (see "Linked duplicates"). A copy keeps the source's
parent and collections. A copy of a skinned object shares its skeleton, as a
garment made from a body should; a copy of an `animal` is a second animal,
with a skeleton, far version and clips of its own (`bo_rig`, `bo_far`,
`walk.1`), named in the reply's `creature`.

```json
{"op":"duplicate","object":"crate","name":"crate2","translate":[1.5,0,0],"rotate_deg":[0,30,0]}
```

### join

Merges two or more `objects` into one object `name` (default: the first
one's name). The parts stay separate shells (nothing is welded) and keep
their materials, UVs and other attributes. The sources are removed unless
`keep_sources` is true. Keys of a source go with it (undo restores them);
those of the first one stay when the result has its name. With one `animal`
among the parts (a collar joined to a dog) the result is that animal; its far
version does not get the other parts, and a warning says so. Two animals make
an ordinary object, also with a warning. The result is hidden (`set_visibility`) only when
every source is.

```json
{"op":"join","objects":["crate","crate2"],"name":"crates"}
```

Result: `created_objects` `["crates"]`, `deleted_objects` (the sources),
`counts` of the result. When some parts have a material and others have
none, `warnings` names the unpainted ones: they stay grey in the joined
object. `set_material` them before joining (a `set_material` on the joined
object without `faces` repaints every part).

### Scene graph

(since 0.7.0) Every object has a place in the scene: a **transform** (position, rotation,
scale), an optional **parent**, and the **collections** it is in. An object
starts as a root with no transform of its own (its origin is the scene's
0, 0, 0), and stays exactly that until a command below touches it: sessions
that never use them export and replay as before.

* Coordinates in every command and query stay in **scene space**: moving a
  parent moves the vertices of the meshes below it.
* The transform follows whole-object moves: `set_transform`, `transform`
  with target `object`, `place`, `align` and `snap_to_surface`. Children
  follow too. Editing some vertices moves neither the transform nor the
  children.
* `query` with `include: ["transform"]` returns `node`: `kind` (`mesh`,
  `linked`, `instances`, `empty`, `camera`, `light`, `hair`), `parent`,
  `children`, `local` (relative to the parent) and `world` as
  `{translate, rotate_deg, quaternion, scale}` (`sheared: true` when a
  turned child of an unevenly scaled parent has a shear these numbers cannot
  hold; the geometry is still exact), `collections`, and for a shared mesh
  `users` and `on_edit`. It works per object and in the scene table.
* `export_glb` writes the node tree and `import_gltf` reads it back.
* Hair objects have no transform and cannot be parented.

```json
{"op":"query","object":"box","include":["transform"]}
```

### parent

(since 0.7.0) Makes `objects` children of `to` (a mesh, an empty, a camera or a light).
They stay where they are; with `"keep_world":false` their current local
transform is read in the new parent's space instead, so they move. A parent
that is one of the children, or is below one of them, is refused
(`invalid_argument`, field `to`).

```json
{"op":"parent","objects":["leg","tile"],"to":"box"}
```

Deleting a parent leaves its children in place without one (with a warning);
renaming it keeps them.

### unparent

(since 0.7.0) Clears the parent of `objects`; they stay in place, or with
`"keep_world":false` move to where their local transform puts them in the
scene.

```json
{"op":"unparent","objects":"leg"}
```

### add_empty

(since 0.7.0) Adds a named transform without geometry (default name `empty`), to group
objects under or turn them about. `translate`, `rotate_deg` and `scale` are
relative to `parent` when it is given.

```json
{"op":"add_empty","name":"cart","translate":[0,0.5,0]}
```

### set_transform

(since 0.7.0) Sets an object's transform; its geometry and everything below it move with
it. `translate`, `rotate_deg` (or `quaternion`) and `scale` that are left out
keep their value. `space` is `local` (relative to the parent, the default)
or `world`. A scale of 0 is refused. (`transform` moves an object by an
amount; this sets the result, so running it twice changes nothing more.)
Scales stay between 1e-30 and 1e30, also after repeated `transform`s.

When a skinned mesh moves this way, or with its parent, its skeleton moves
with it (with a warning naming it), so poses and actions play the same in
the new place. The command is refused when it would stretch or mirror a
skinned mesh, or when an object that does not move uses the same skeleton
(parent them all to one object and move that).
`transform` with target `object`, `place`, `align` and `snap_to_surface` take
the skeleton along too when nothing else uses it. When something else does (a
garment moved over the body it is bound with), only the mesh moves, with a
warning. So does a stretch or mirror, which no skeleton can follow: poses and
actions then no longer fit the mesh. An `animal` always moves
whole, or the command is refused.

An object's transform keys (see `keyframe`) move with it in the same way, so
a wheel under a car keeps spinning about its axle when the car moves. A move
that stretches or mirrors an object whose keys turn or scale it is refused,
naming the object and the action (`delete_action` lifts that). This holds for
every whole-object move, `transform` included, and for animations read from a
file.

```json
{"op":"set_transform","object":"cart","translate":[2,0,0],"rotate_deg":[0,90,0]}
```

### set_origin

(since 0.7.0) Moves an object's origin (the zero of its transform, the point it turns
about in `set_transform`, and its glTF node) without moving its geometry or
its children. `to` is a point in the scene, `centroid` (mean of the
vertices), `bbox_center`, `bottom` (centre of the box's underside) or
`world`. `"reset_axes":true` also sets the rotation and scale to none.

```json
{"op":"set_origin","object":"box","to":"bottom"}
```

A linked duplicate whose origin moves gets a mesh of its own; the others'
origins stay (with a warning).

### collection

(since 0.7.0) Puts `objects` (`"*"` for all) in collection `name`, or takes them out with
`"action":"remove"`. An object can be in several; a collection exists while
it has objects. `query` with `["objects"]` or `["transform"]` lists them, and
glTF keeps them in the node's `extras.meshforge_collections`.

```json
{"op":"collection","name":"props","objects":["box","tri"]}
```

### Linked duplicates

(since 0.7.0) `duplicate` with `"linked":true` makes a copy that **shares** the source's
mesh: stored once in memory (and counted once against `max_total_faces`) and
written once in glTF, however many objects use it. Each has its own
transform, name, parent, collections and selection. `on_edit` says what an
edit of one of them does:

* `all` (default): every object that shares the mesh changes; the reply
  names them.
* `single_user`: the edited one gets a mesh of its own, the others stay.
  This is what copies read by `import_gltf` do. The new mesh counts against
  `max_total_faces`.

Linking a new copy to a `single_user` one (without `"on_edit":"single_user"`),
or scattering it, takes that one out of its old group: it and its new copies
then change together, the old group does not.

Moving a linked object never edits the mesh. A command that would edit two
users of one mesh, or give one modifiers, a skin, shape keys or a pose
while its mesh is shared, is refused with `all`; `make_single_user` first.

### make_single_user

(since 0.7.0) Gives linked duplicates and scatter instances (see `scatter`) an ordinary
mesh of their own; instances become one mesh with every copy.

```json
[
  {"op":"create_primitive","kind":"cube","name":"chair"},
  {"op":"duplicate","object":"chair","name":"chair.1","linked":true,"translate":[1.5,0,0]},
  {"op":"duplicate","object":"chair","name":"chair.2","linked":true,"translate":[3,0,0]},
  {"op":"make_single_user","objects":"chair.2"}
]
```

### set_linked_edit

(since 0.7.0) Changes `on_edit` for every object that shares `object`'s mesh.

```json
{"op":"set_linked_edit","object":"chair.1","on_edit":"single_user"}
```

### scatter

(since 0.7.0) Scatters copies of `objects` over the surface of `on`: points spread at
random by area (`count` in all, or `density` per square unit), or no closer
than `min_distance` (Poisson-disk style; alone, it fills the surface). The
same `seed` gives the same copies, bit for bit, whatever the thread count.
On a surface with custom normals that holds across platforms too; without
them, a copy's rotation can differ in the last bit between native and wasm32
(as the computed corner normals do). `check_contacts` and the bakes read
each copy when they read the whole scene; a set over the face budget is left
out with a warning, or refused when it is named.

* **Where:** `faces`, `tag` or `selected` limit the surface; `vertex_group`
  (a vertex float layer, or a bone's weights) scales the density per vertex.
* **How they stand:** each copy's origin sits on its point with +Y along the
  surface normal; `align_normal` 0 keeps it upright, values between mix.
  `spin_deg` turns it about its own up axis (default anywhere in 0..360),
  `tilt_deg` tilts it, `scale` sizes it, each `[min, max]`; `offset` moves it
  along its up axis. Copies stand on their source's **origin**: a warning
  says when the source stands beside it (`set_origin` with `bottom` fixes
  that).
* **Several objects:** each point picks one, with chances `weights`.

```json
[
  {"op":"create_primitive","kind":"grid","name":"ground","nx":4,"ny":4,"size_x":6,"size_y":6},
  {"op":"transform","object":"ground","target":"object","rotate_deg":[-90,0,0]},
  {"op":"create_primitive","kind":"ico_sphere","name":"rock","radius":0.1},
  {"op":"create_primitive","kind":"cone","name":"bush","radius":0.15,"height":0.4},
  {"op":"scatter","objects":["rock","bush"],"on":"ground","name":"plants","density":4,"min_distance":0.3,"scale":[0.7,1.2]}
]
```

The result is an object of **instances** per source (`name`, or
`name/source` with several): the mesh is stored once, and the source becomes
a linked duplicate of it, so editing the source changes every copy.
(A source with modifiers, a skin or shape keys is copied as it is now.) Instances can be
moved, parented, hidden, exported and deleted like any object, but not
edited; `make_single_user` or `"output":"mesh"` gives one real mesh, within
the face budgets. `instances` in the reply is the number of copies (at most
1048576 in one call).

`query` counts every copy; `faces`, `vertices`, `volume` and `area` need the
copies as one mesh and are refused over `max_faces` (previews and STL, OBJ,
PLY and 3MF exports over `max_total_faces`), and `validate`,
`closed` and `tags` describe the mesh stored once.

### set_camera

(since 0.7.0) Adds a camera, or changes the one called `name` (default `camera`); parts
left out keep their value. It looks along its own -Z axis with +Y up;
`look_at` aims it. `projection` is `perspective` (`fov_deg`, vertical) or
`orthographic` (`height`), with `aspect`, `near` and `far`.

```json
{"op":"set_camera","name":"shot","translate":[3,2,4],"look_at":[0,0.5,0],"fov_deg":40}
```

### set_light

(since 0.7.0) Adds a light, or changes the one called `name` (default `light`): `sun`
(parallel, `intensity` in lux), `point` or `spot` (candela, with `range`,
and for a spot the full cone `angle_deg` and its soft part `blend`). Suns and
spots shine along their own -Z axis; `look_at` aims them.

```json
{"op":"set_light","name":"lamp","kind":"spot","translate":[0,3,0],"look_at":[0,0,0],"intensity":300}
```

Cameras and lights are transforms like empties: `set_transform`, `parent`,
`duplicate`, `rename_object`, `set_visibility` and `delete_object` take them.
glTF holds them as cameras and `KHR_lights_punctual`.

### undo / redo

Reverts or re-applies the last `steps` (default 1) recorded steps. Each
command is one step; a session made with `batch_undo_step` (the browser
runtime's sessions) records a whole batch (a JSON array) as one step,
labelled after its first command (`"create_primitive drill (+2 more)"`). The
history is bounded (256 steps and about 256 MB of snapshots by default; the
oldest steps are dropped first). A step that would make live `remesh`, `skin`
or `decimate` stages grow past a `max_total_faces` lowered since is refused and
changes nothing: raise the limit with `set_limits`, then undo again.

```json
{"op":"undo"}
```

```json
{"op":"redo","steps":1}
```

Result: `reverted` for undo, `reapplied` for redo (labels such as
`"transform box"`), `changed_objects`. With nothing to undo or redo the
error code is `nothing_to_undo` / `nothing_to_redo`.

### boolean

Replaces `object` by `object` `mode` `with`: `union`, `difference` (`object`
minus `with`) or `intersection`. Both objects must be closed (watertight);
`with` is left unchanged (delete it with `delete_object` if it was only a
cutter). The result is closed and manifold, robust to coplanar faces, shared
edges and touching solids (exact arithmetic). Faces the other object does not
cut keep their polygons; cut faces are triangulated. UVs and other corner
layers are interpolated on cut faces, face layers such as `material` are
copied from the source face. Faces of `with` that have no material take
`object`'s most used material, so a drilled hole's walls match the object
(`set_material` on the cutter first to give them their own). Every id of `object` is renumbered and its
selection is cleared.

```json
{"op":"create_primitive","kind":"cube","name":"plate","size":1}
```

```json
{"op":"create_primitive","kind":"cylinder","name":"drill","radius":0.2,"height":2,"segments":24}
```

```json
{"op":"boolean","object":"plate","with":"drill","mode":"difference"}
```

Result: `renumbered: true`, `warnings` when the result is a no-op (e.g.
`"boolean difference: the operands do not overlap; B misses A, so the result
is A unchanged"`, or an intersection of disjoint objects, which is empty).
The exact result is rounded to 32-bit floats, which can leave slivers
(zero-length edges, zero-area faces) where surfaces nearly touch; a
clean-up pass collapses and flips them away, so the result passes
`validate` (`stats` counts `slivers_collapsed`, `slivers_flipped`,
`films_removed`).

Errors: `invalid_argument` with `field` `object` or `with` if that operand
is open (has boundary edges), with a hint: `merge_by_distance` welds
cracks, `solidify` gives a sheet thickness, or rebuild the part from closed
primitives. `op_failed` if an operand intersects itself; `invalid_argument`
(field `with`) if the result could exceed the face limit.
The op also holds a strict bound to `max_faces` while it runs (the
triangles of both operands plus 12 per intersection point): the
intersection pass stops as soon as it is over, so dense, overlapping or
coplanar operands are refused quickly with little memory instead of
computing millions of crossings.

### checkpoint / restore / list_checkpoints / drop_checkpoint

Named save points for trying things: `checkpoint` saves the whole scene
(every object with its selection and modifier stack, skeletons,
materials) under `name`; `restore` puts it back. Use them instead of
counting undo steps: checkpoint, try an edit, look, then keep it or
restore.

* **Cheap.** Objects are shared, not copied: making a checkpoint copies
  one pointer per object, and the first edit of an object afterwards
  copies only that object. `restore` costs nothing for objects that did not
  change since the checkpoint. (100k-triangle numbers: see the cost note
  below.)
* **`restore` is undoable**: it is one undo step, and `undo` returns to
  the scene before the restore. The checkpoint is kept, so you can restore
  it again. If the scene already matches, `restore` changes nothing and
  warns.
* `checkpoint` with an existing name replaces it (with a warning). Making
  and dropping checkpoints is not an undo step.
* **Bounded, never silently evicted.** All checkpoints together may hold
  about 512 MB and at most
  64 checkpoints (`SessionOptions::checkpoint_memory_cap`,
  `max_checkpoints`). Going over fails with `checkpoint_limit` and nothing
  changes; drop one with `drop_checkpoint` and try again.
  The cap counts the **whole scene** each checkpoint holds (geometry,
  attributes, selections and cached modifier outputs), not only what
  changed: an object shared between checkpoints, or still unchanged in the
  live scene, counts once. So a checkpoint of a 100k-triangle scene counts
  about 6 MB even though making it copied nothing.
* `restore` warns when the restored scene is over `max_total_faces`; growth
  of live `remesh`, `skin` or `decimate` stages past it is refused, as by `undo`.
* Checkpoints live in the session (and replay from a CLI `.mfs` session
  file); they are not written to exported files.

```json
{"op":"checkpoint","name":"before_bevel"}
```

```json
{"op":"restore","name":"before_bevel"}
```

```json
{"op":"list_checkpoints"}
```

```json
{"op":"drop_checkpoint","name":"before_bevel"}
```

Result (all four): `checkpoints`:
`{"list":[{"name":"before_bevel","objects":3,"bytes":5120}],"bytes":5120,"memory_cap":536870912,"max_checkpoints":64}`,
where a checkpoint's `bytes` is what only it holds (what `drop_checkpoint`
frees). `restore` also lists `changed_objects`, `created_objects` (objects
the checkpoint has and the scene had lost) and `deleted_objects` (objects
made after the checkpoint).

Errors: `unknown_checkpoint` (`name`, `available`); `checkpoint_limit`
(`limit_kind` `"memory"` or `"count"`, `would_hold`, `limit`, and
`checkpoints` largest first, to pick one to drop).

### tag

Adds a tag to faces (`faces`, default: the face selection), so
`{"tag":name}` selects them later. Use your own names (`handle`, `seat`,
`left_leg`: 1 to 32 of a-z, 0-9, `_` and `-`, starting with a letter) or a
built-in one. Your tags follow their faces like the built-in ones (extrude
walls, subdivided and boolean pieces keep them; `join` keeps each part's).
Result: `tagged_faces` (how many faces gained it) and `new_tags`. At most
64 user tags per object (`invalid_argument`, field `name`, past that).

```json
[
  {"op":"select","object":"plate","select":{"tag":"cut_wall"}},
  {"op":"tag","object":"plate","name":"hole"}
]
```

### untag

Removes a tag from faces (`faces`, default: the face selection). To remove
it everywhere, select `{"tag":name}` first. `tagged_faces` says how many
faces lost it; a name no face carries is an `invalid_argument`.

```json
{"op":"untag","object":"plate","name":"hole"}
```

### sweep

Adds an object: a closed 2D `profile` swept along a 3D `path`. Use it for
railings, sword guards, handles, horns, frames and trims: one command
instead of a chain of extrudes.

- `profile`: the outline `[[x, y], ...]`, 3+ points, either winding (do not
  repeat the first point). x runs across the path, y along `up`. It must
  not cross itself.
- `path`: points `[[x, y, z], ...]` in order. As given it is a polyline with
  mitred corners (the ring at a corner is stretched so the bar keeps its
  thickness). `"smooth": N` rounds it into a Catmull-Rom curve through the
  same points with N samples per segment (centripetal, so no loops or
  cusps). The curve passes through every point, so at a sharp corner it
  bulges a little past it (about a tenth of the shorter leg; the 1 m rail
  below reaches x = 1.10): to keep a corner exact, leave `smooth` off or
  add points either side of it. Repeated points are dropped; a turn over
  175 degrees is an error.
- `closed: true` (or a last point equal to the first) makes a loop: the end
  joins the start with no seam and no caps. A last point equal to the first
  with a `[start, end]` scale or a twist that is not a multiple of 360 stays
  open (with a warning), since those ends cannot meet.
- The profile is carried by rotation-minimizing frames, so it does not spin
  around the path on its own. `up` sets where the profile's +y points at
  the start (default +Y, or +Z if the path starts along Y). `twist_deg` adds
  a twist from start to end (on a closed path, a multiple of 360).
- `scale`: one number, or `[start, end]` for a taper (a horn: `[1, 0.05]`).
- `caps` (default true) closes the ends of an open path: one n-gon each.
- `tight_turns`: where the profile reaches further across a bend than the
  turn radius, neighbouring rings would cross and fold the surface. `clamp`
  (default) shrinks the profile at those points just enough to stop it;
  `warn` keeps the size. Both add a warning naming the path point and the
  fix (smooth the path, space its points out, or make the profile smaller).
  The shrink tapers over 3 rings each side, so the bar narrows into the
  bend instead of notching.
- Not checked: a path that comes back near itself (an S that touches, a
  coil with too little pitch) can make the surface pass through itself.
  `query` `validate` reports self-intersections; keep the path's loops at
  least twice the profile's size apart.

Faces: path segments x `smooth` x profile points, plus 2 caps. The budget
is checked from these numbers before anything is built. UVs: U around the
profile, V along the path; caps mapped flat.

```json
{"op":"sweep","name":"rail","profile":[[-0.03,-0.02],[0.03,-0.02],[0.03,0.02],[-0.03,0.02]],"path":[[0,1,0],[1,1,0],[1,1,1]],"smooth":8}
```

```json
{"op":"sweep","name":"horn","profile":[[0.1,0],[0,0.1],[-0.1,0],[0,-0.1]],"path":[[0,0,0],[0,0.3,0.1],[0.1,0.5,0.4]],"smooth":8,"scale":[1,0.05],"twist_deg":90}
```

Result: `created_objects`, `counts`, `stats`, and `face_groups`, e.g.
`{"side":[0,64],"cap_start":[64,1],"cap_end":[65,1]}` (face ids `first ..
first+count`), so you can `select` `{"faces":[65]}` to inset or extrude an
end. The faces also carry tags: `side` (walls), `cap` plus `cap_start` /
`cap_end` (ends), and `inner` (a hollow pipe's inner wall; its range is
`face_groups.inner`), so
`{"select":{"tag":"cap_end"}}` works without ids. Warnings for dropped
repeated points, an inferred closed path,
`caps` on a closed path, and tight turns.

Errors (`invalid_argument`, each with a hint): `profile` with fewer than 3
distinct points, no area, or crossing edges; `path` with fewer than 2
distinct points (3 when closed) or a turn over 175 degrees (the point is
named); `twist_deg` not a multiple of 360 or a `[start, end]` `scale` on a
closed path; `up` along the path's first segment; `smooth` over 64.

### pipe

Adds an object: a circle of `radius` (`segments` around, default 16) swept
along `path`, like `sweep`. `inner_radius` makes it hollow; the caps are
then rings of quads. Also accepted as `"op":"tube"`. `path`, `closed`,
`smooth`, `scale`, `caps`, `tight_turns`, the result's `face_groups` and the
errors are as for `sweep`. Use it for mug handles, pipe runs, chair frames,
cables and hoops.

```json
{"op":"pipe","name":"handle","path":[[0.5,0.2,0],[0.75,0.2,0],[0.75,0.8,0],[0.5,0.8,0]],"radius":0.04,"segments":12,"smooth":6}
```

```json
{"op":"tube","name":"hoop","path":[[1,0,0],[0,0,1],[-1,0,0],[0,0,-1]],"closed":true,"smooth":8,"radius":0.05,"inner_radius":0.04}
```

Faces: path segments x `smooth` x `segments` (twice when hollow), plus
caps (2 solid, 2 x `segments` hollow). Errors as for `sweep`, plus
`radius` not positive and `inner_radius` not between 0 and `radius`. For
`sweep` with a hole through the library (`ops::sweep`, `inner`), the hole
must have the profile's points in the same order and lie strictly inside
it.

### revolve

Spins a 2D `profile` around an axis into a new object (a lathe; `"op":"lathe"`
works too): vases, mugs, lamp posts, chess pawns, barrels. Each point is
`[r, y]`: `r` is the distance from the axis (>= 0), `y` the position along
it. Options: `segments` (24) steps around; `angle_deg` (360) sweep, below
360 the two ends stay open (warning, `closed: false`); `axis` (`y`; `x` or
`z` lay it down); `closed` (false) when the profile is a loop; `caps`
(true) closes open ends that are off the axis with a flat n-gon (full turns
only); `sharp` (none) lists profile point indices with a hard crease and
stores normals for them (`export_glb` with `"normals":"keep"` writes them;
the default `auto` picks creases by angle); `center` moves the result;
`name` defaults to `revolve`, made unique. When `closed` is not given, a
profile whose last point repeats its first (within 1e-6 of its largest
coordinate; an outline drawn back to its start) loses the repeat, with a
warning: off the axis it is read as closed (`closed` set), on the axis
(r = 0) it stays open, from the axis back to the axis. An explicit
`"closed": false` keeps the old error.

* Points with `r = 0` become a single pole vertex with a triangle fan (no
  degenerate faces). Only the first and last point of an open profile may
  lie on the axis. A closed profile may touch the axis along exactly one
  segment (two consecutive points): that segment collapses.
* The profile's direction does not matter: faces always point out of the
  solid. A profile from the axis back to the axis, or with capped ends, or
  a closed loop, gives a closed manifold.
* Faces carry built-in tags (see `tag`): `side`, `inner` (sides hidden
  from outside along the radius: the inside of a mug, bowl or ring), and
  `top` + `cap` / `bottom` + `cap` on the caps, so `{"tag":"inner"}`,
  `{"tag":"cap_top"}` (a cap facing up the axis), `{"tag":"cap_bottom"}` or
  `{"tag":"cap"}` select them without ids. Tags follow their faces through
  edits (inset faces keep their cap's tags).
* Face count (checked against the budget first): segments x profile
  segments, plus one per cap.
* UVs: sides `u` around, `v` along the profile's length; caps a disk.

```json
{"op":"revolve","name":"vase","profile":[[0,0],[0.3,0],[0.4,0.3],[0.15,0.8],[0.2,1]],"segments":24}
```

```json
{"op":"lathe","name":"cup","profile":[[0,0],[0.4,0],[0.4,1],[0.35,1],[0.35,0.1],[0,0.1]],"segments":32,"sharp":[1,2,3,4],"center":[1.5,0,0]}
```

```json
{"op":"revolve","name":"tyre_ring","profile":[[0.3,0],[0.5,0],[0.5,0.2],[0.3,0.2]],"closed":true,"segments":32,"center":[-1.5,0,0]}
```

Result (vase): `{"op":"revolve","object":"vase","created_objects":["vase"],"closed":true,"counts":{"vertices":97,"edges":192,"faces":97},...}`.
The vase's top end is off the axis, so it is capped; select
`{"tag":"cap_top"}`, then inset and extrude it downwards to hollow it.

Errors (`invalid_argument`, `field` names the point): fewer than 2 points
(3 closed); `r < 0` (`profile[i]`); a repeated point; an interior point on
the axis (split the shape into two revolves and `join` them, or use
r = 0.001); a closed profile touching the axis anywhere but one segment;
a profile that encloses no area with the axis (a flat line such as
`[[0,0],[0.5,0]]`: give it a thickness); an open profile whose last point
repeats the first (use `closed: true`); both open ends off the axis at the
same height with caps on (the caps would overlap: `caps: false` for an
open channel, or `closed: true`); a coordinate beyond 1e6; more than 1024
points; `angle_deg` outside [0.01, 360]; `segments` below 3 on a full turn
or above 4096; a `sharp` index past the end. Caps are tagged by the way they
face: `cap_top` faces up the axis, `cap_bottom` down. A profile whose outline crosses itself is built with a
warning (the surface intersects itself).

### loft

Skins two or more closed cross-sections into a new object: sword blades,
tree trunks, bottles, table legs. `sections` lists them in order; each is
`{points?, y?, offset?, scale?, rotate_deg?}`:

* `points`: the closed outline as `[x, z]` points in the section's plane
  (the last point joins the first by itself). Omitted: the previous
  section's outline, so a taper is one outline plus a `scale` per section.
  The first section must give it.
* `y`: height (default the section's index: 0, 1, 2, ...); `offset`:
  `[x, y, z]` added (bend a trunk sideways).
* `scale`: a number or `[sx, sz]` in the section's plane (default 1; not 0:
  taper to a point with 0.01).
* `rotate_deg`: a number twists the section around Y (degrees); `[rx, ry,
  rz]` (Euler, X then Y then Z) tilts it.

Sections with fewer points are resampled to the largest count by splitting
their longest edges, so corners stay corners. Point 0 of each section joins
point 0 of the next, and every outline is wound the same way first, so the
direction you list points in does not matter, and a mirrored section
(`scale` `[-1, 1]`, `rotate_deg` `[180, 0, 0]`) is turned to match its
neighbour instead of twisting the skin. Faces always point out.
`caps` (true) closes both ends with flat polygons (closed manifold);
`false` leaves a tube open at both ends. `name` defaults to `loft`, made
unique. Faces are tagged `side`, `cap_start` (first section) and `cap_end`
(last section), both caps also `cap`: select them with `{"tag":"cap_end"}`.
Face count (checked against the budget first): points x (sections - 1),
plus 2 caps.

```json
{"op":"loft","name":"blade","sections":[{"points":[[-0.04,0],[0,-0.008],[0.04,0],[0,0.008]],"y":0},{"y":0.7,"scale":0.8},{"y":0.85,"scale":0.05}],"caps":true}
```

```json
{"op":"loft","name":"trunk","sections":[{"points":[[0.3,0],[0.21,0.21],[0,0.3],[-0.21,0.21],[-0.3,0],[-0.21,-0.21],[0,-0.3],[0.21,-0.21]],"y":0,"scale":1.2},{"y":0.3},{"y":1.5,"scale":0.8,"offset":[0.1,0,0]},{"y":2.5,"scale":0.5,"offset":[0.25,0,0],"rotate_deg":[0,0,-10]}]}
```

Result (blade): `{"op":"loft","object":"blade","created_objects":["blade"],"closed":true,"counts":{"faces":10,...},...}`.

Errors (`invalid_argument`, `field` names the section): fewer than 2
sections; a first section without `points`; an outline with fewer than 3
points, a repeated point, or no area (`sections[k].points`); a scale of 0
(`sections[k]`); a section at the same place as the previous one
(`sections[k]`); sections that enclose no volume (`sections`). A key of
the wrong shape is a `parse` error naming it (`sections[2].offset`: offset
takes 3 numbers `[x, y, z]`, not `[x, z]`); its hint shows a correct section.

### animal

(since 0.7.0) A four-legged animal in one call, ready to play: a dog, cat or fox
standing on y = 0 at the origin, facing +z, in metres. One smooth skinned
body with eyes, one material with one 1024 px coat texture, a skeleton, and
the clips `idle` and `walk`. At most 9,600 triangles; a far version with a
quarter of them is made too.

| Field | Kind | Range | Default |
|---|---|---|---|
| `species` | `dog`, `cat`, `fox` | | `dog` |
| `height` | metres at the withers | 0.08 to 3 | dog 0.55, cat 0.28, fox 0.38 |
| `leg_length`, `body_length`, `girth`, `chest_depth`, `neck_length`, `muzzle_length` | shape dial, 0.5 = average | 0 to 1 | 0.5 |
| `head_size` | scale, 1 = unchanged | 0.6 to 1.6 | 1 |
| `eye_size` | scale | 0.7 to 1.5 | 1 |
| `ear_size` | scale | 0.5 to 1.8 | 1 |
| `tail_length` | scale | 0.3 to 1.8 | 1 |
| `tail_curl` | amount, 0 = none | 0 to 1 | per species |
| `ear_shape` | `pointed`, `round`, `floppy` | | per species |
| `coat`, `eye_color` | `#rrggbb` | | per species |
| `coat2` | `#rrggbb` | | by `pattern`: a darker `coat` for `stripes`, `saddle` and `spots`, else pale (version 1: per species) |
| `pattern` | `solid`, `belly`, `saddle`, `patches`, `spots`, `stripes`, `socks`, in `coat2` | | dog and fox `belly` (a dog's back is darker with it, tinted by `coat2`), cat `stripes` |
| `pattern_amount` | amount, 0 = none | 0 to 1 | 1 |
| `seed` | picks the pattern's variation | 0 to 4294967295 | 0 |
| `version` | the look: 2 (since 0.8.0), or 1 for the animals of meshforge 0.7.0 | 1, 2 | 2 |

A number out of range is moved to the nearest end and named in `warnings`.
Unknown fields and names, bad colours and another `version` are errors, with
the allowed values in `expected`. The same meshforge build, fields and seed
give the same bytes; a later release may draw the same fields differently,
under a new `version`. `"version":1` gives the animals of meshforge 0.7.0, to the
bit. Name it in commands you saved with 0.7.0 and replay yourself: without it the
animal has other vertices, numbers and weights, and a later `select` by id picks
other places. A CLI session file does so on its own; in Rust,
`Session::set_replay_070(true)` does too.

It makes four things: the object `name` (default: the species), the hidden
object `<name>_far` with a quarter of the triangles (same coat and skeleton,
so it moves too), the skeleton `<name>_rig`, and the material `<name>_coat`.
In a session with several animals the later clips are called `idle.1`,
`walk.1` and so on; a file with one animal in it always names them `idle`
and `walk`, and one with several keeps the session's names.
The reply's `creature` holds the triangle counts, the session's clip names and
`walk_speed_mps`: move the animal at that speed (times the clip's playback
rate) and its feet do not slide. It is null once the walk is changed or
replaced.

Joints are named by what they do (`pelvis`, `spine.1`, `head`, `elbow.L`,
`ankle.R`...; `.L` is the animal's own left, +x), following "joint roles for
four-legged animals" 1.0. The role is also written to each glTF joint node as
`extras.role` and read back on import, so a renamed joint keeps it.

Exports leave the far version out, as it is hidden. Write it with
`{"op":"export_glb","objects":["rex_far"],"include_hidden":true}`. The CLI's
`make` writes both, and `creature.json` with the joint roles, sizes, height,
clips, walk speed and sources (see [cli.md](cli.md)).

`transform` (the whole object), `set_transform`, `place`, `align`,
`snap_to_surface` and a parent's move take all of the animal along: skeleton,
clips and far version, so it walks the same way in its new place. An even
`scale` also scales `height_m` and `walk_speed_mps` (the reply's `creature`
has the new ones); a stretch or mirror is refused. `duplicate` makes a second
animal. The far version always has the animal's parent, transform and
collections. It goes by its name: a mesh of your own under that name, on the
same skeleton, counts as the far version (moved, copied and deleted with it).

If simplifying stops above the triangle counts here, or the legs cannot
reach the ground where the walk needs them, a warning says that too.

```json
{"op":"animal","species":"dog","leg_length":0.3,"ear_shape":"pointed","coat":"#3b2a22"}
```

### asset

Builds a whole game prop in one call from a few parameters: `chair`,
`table`, `stool`, `barrel`, `crate`, `house`, `fence`, `lamp_post`,
`staircase`, `bridge`, `potion_bottle`, `sword`, `axe`, `shield`, `tree`,
`rock`, `treasure_chest`, `lantern`, `boat`, `market_stall` or `well`. The asset fills `size` (`[x, y, z]` in metres; round parts fit inside it),
stands on y = 0 with its base centre at `center` (default origin), and is
turned by `rotate_deg` about +Y. It is one object made of separate closed
parts (never welded; parts touch or overlap, and no two share a vertex),
with UVs in metres (box projection on flat parts, along the grain on wood,
cylindrical on round ones: one UV unit is one metre, for tiling textures)
and textured materials (see "Textures" below). Since 0.7.0: the kinds
`treasure_chest`, `lantern`, `boat`, `market_stall` and `well`, the shapes
`palm` and `pine`, the fields `open`, `textures` and `far`, and textures at
all (0.6.0 made flat colours). Each
part's faces carry a tag, listed in `new_tags`, so a follow-up edit
selects a part with `{"tag":"legs"}`. An existing session material of the
same name is reused as it is: `set_material` `wood` once and every later
asset uses it. Since 0.8.0 the `staircase`,
`bridge`, `potion_bottle`, `sword`, `axe`, `rock` and `lantern` look different (the
others have not changed); session files that 0.7.0 saved keep the old ones.
Commands you saved with 0.7.0 and replay yourself give the new props: other
shapes, other face and vertex numbers (a later `select` by id picks other
places) and other materials, so a `set_material` for `stone` no longer recolours
a rock, nor one for `metal` a lantern or a sword (the table names today's
materials). There is no `version` field as for `animal`: select by tag, or in Rust
call `Session::set_replay_070(true)`, which gives the props of 0.7.0.
Kind-specific fields on another kind are errors (`field`
names the field; the message lists what the kind takes). Deterministic;
the face count is checked against the budget first. To check every part
of a scene in one call: `{"op":"query","objects":"*","include":["counts","tags"]}`.

| kind | default size | fields | tags (materials) |
|---|---|---|---|
| `chair` | [0.45, 0.9, 0.5] | `seat_height` (half the height; 0.15..0.85 of it), `back` (true; false: a stool, height = seat), `arms` (false; needs back) | `seat`, `legs` (rear legs run up as back posts), `backrest`, `arms` (wood) |
| `table` | [1.6, 0.75, 0.9] | `shape` rect / round (oval when x != z), `apron` (true; rect only), `segments` (32) | `tabletop`, `legs`, `apron` (wood) |
| `stool` | [0.36, 0.45, 0.36] | `shape` round / rect (round), `legs` 3..=6 (3), `rungs` (true), `segments` (32) | `seat`, `legs`, `rungs` (wood) |
| `barrel` | [0.6, 0.9, 0.6] | `hoops` 0..=8 (4), `bulge` 0..=0.5 (0.15: middle radius / end radius - 1), `segments` (32; the hoops and lid use at most 48) | `body`, `lid` (the top cap, also `body`), `hoops` (wood, metal) |
| `crate` | [0.6, 0.6, 0.6] | `braces` (true) | `body`, `frame`, `braces` (wood, wood_dark) |
| `house` | [6, h, 5]: without `size` the height h follows `floors` and the roof; a given `size` needs all three | `floors` 1..=4 (1), `roof` gable / hip / flat (gable), `door` (true, on +Z), `windows` 0..=8 per floor on the front and on the back (2), `chimney` (true) | `walls` (footing and timbers too), `roof`, `door`, `windows` (frames and shutters too), `chimney` (wall, roof, wood, wood_dark, glass, metal, brick, stone) |
| `fence` | [3, 1, 0.08], along x | `panels` 1..=32 (3), `pickets` 0..=16 per panel (4; 0: rails only) | `posts`, `rails` (two per panel), `pickets` (wood_dark, wood) |
| `lamp_post` | [0.5, 3, 0.5] | `segments` (32) | `base`, `pole`, `lamp`, `lamp_cap` (metal, lamp_light: emissive) |
| `staircase` | [1, 3, 3.6], rising towards -Z | `steps` 2..=64 (about 18 cm each), `rails` (true) | `treads`, `stringers`, `posts`, `handrails` (wood, wood_dark); the top is a landing on four braced legs |
| `bridge` | [4, 1.6, 1.4], spanning x | `rails` (true), `arch` 0..=0.8 (0.4; 0: flat) | `planks`, `beams` (the legs' braces too), `posts` (corner legs, and rail posts), `handrails` (two a side) (wood, wood_dark) |
| `potion_bottle` | [0.1, 0.18, 0.1] | `fill` 0 or 0.05..=1 (0.7; 0: empty), `segments` (32) | `bottle` (its neck cord and collar too), `liquid`, `cork` (bottle_glass: alpha 0.24, potion: emissive, cork, brass, leather) |
| `sword` | [0.24, 1, 0.05]: guard width, length, thickness | `segments` (32) | `blade`, `guard`, `grip`, `pommel` (steel, brass, leather) |
| `axe` | [0.3, 0.75, 0.05]: head width, length, thickness | `double` (false: butt at -X, edge at +X) | `handle`, `head` (wood, leather, steel, brass) |
| `shield` | [0.6, 0.6, 0.08], facing +Z | `shape` round / heater / rect (round; round is oval when x != y), `segments` (32) | `board`, `boss`, `rim` (wood, metal) |
| `tree` | [3.4, 4, 3.4] (cone: [2, 4, 2]; palm: [3, 4, 3]) | `shape` round / cone (or pine) / palm (round), `crowns` 1..=8 (4: leaf clusters, or tiers; a palm has 3 + 2 crowns fronds), `seed` (0) | `trunk`, `branches` (round, one per side crown), `leaves`, `coconuts` (palm) (bark, leaves) |
| `rock` | [1, 0.6, 0.8] | `pieces` 1..=6 (1: a boulder; more: a pile), `seed` (0) | `rocks` (rock) |
| `treasure_chest` | [0.8, 0.55, 0.5], lock on +Z | `open` 0..=110 (0: degrees the lid is turned open) | `body`, `lid` (all of the lid, its bands and hasp too), `bands`, `lock` (wood, metal) |
| `lantern` | [0.2, 0.36, 0.2] | | `frame`, `panes`, `candle`, `flame`, `handle` (dark_iron, lantern_glass: alpha 0.3, canvas, flame: emissive, brass) |
| `boat` | [1.3, 0.65, 3.2], bow at +Z | | `hull`, `gunwales`, `seats`, `oars` (wood, wood_dark) |
| `market_stall` | [2.2, 2.3, 1.7], counter at +Z | `seed` (0) | `posts`, `counter`, `awning`, `goods` (wood, wood_dark, canvas, canvas_red, fruit, greens) |
| `well` | [1.6, 2.2, 1.5] | `seed` (0), `segments` (32) | `stones`, `water`, `posts`, `windlass`, `bucket`, `roof` (stone, water, wood, wood_dark, metal, rope, roof) |

`"far":true` (since 0.7.0; for `axe` and `rock` since 0.8.0) builds the version
to draw at a distance: the same outline, size, colours and tags from at most
about a quarter of the triangles (a barrel 796 instead of 3,288). It is built
simply, not cut down: flat boards, fewer steps around, and small parts such as
rivets, straps and hinges left out, with their material if nothing else has it
(a house's `metal`). Only the `rock` is the near one cut down to fewer corners.
It adds no material. `potion_bottle`, `sword`, `boat` and every `tree` but the
palm have none (an error names `far`): `decimate` them. `meshforge make` writes
a far version of every kind.

House: without `size`'s height it is 2.7 m per floor plus the roof (and
chimney); with it, the roof takes 15-50% of the height below the chimney
top and the floors share the walls. Windows too wide for their wall are
narrowed (a warning says so); if they cannot fit, `windows` is the error.

Sword and axe stand on their pommel / handle end with the head up; lay
one down with `transform` (`"rotate_deg":[0,0,90]`). With `rails` the
staircase's and the bridge's heights include the handrails (staircase 0.9
m, at most 30% of the height; bridge 0.9 m, at most 45%). A bridge stands
on its four corner legs; its deck rises by `arch` of its height to the
middle.

Tree, rock, market stall and well vary with `seed`: the same seed always
builds the same mesh (tested to the last bit on x86-64 Linux and wasm32), a
different one another shape with
the same parts, filling the same size. Scatter a forest by giving each tree
its own `seed` and `center`.

A round tree's crown fills the width of its `size`: one broad, lumpy mass, or
in a box less than 0.64 times as wide as it is high (the mean of `x` and
`z`; [2, 4, 2] for one) clumps stacked around a taller one. The crown is
`crowns` overlapping leafy clumps, each in a shell of
leaf cards: closed lenses of six triangles cut out by the texture's alpha
(`alpha_mode` mask), with normals that light the crown as one round shape. A
pine wears three skirts of drooping sprays a tier, and a palm's fronds have
their leaflets, cut out the same way. With `textures` false all three are
bare opaque shapes, with no alpha test (round: 552 triangles instead of
864; pine: 180 instead of 384; palm: the same 1,188, its fronds plain
leaves).

The crown always suits the `leaves` material the tree really gets. If the
session has a `leaves` material already, it is reused as it is: one that
still shows the cut-out leaf atlas gives leaf cards, any other (a flat one,
your own) solid clumps, whatever `textures` says; a warning tells when that
is not what was asked for. A session with no room for the atlas gets solid
clumps too.

A treasure chest's lid turns about its hinge line: along x at the back,
`y` = 0.56 of the height, `z` = -depth / 2 from the base centre. Build it
closed, `separate` the faces tagged `lid`, and turn that object about the
line in the game; or give `open` for a fixed pose (the size stays the closed
chest's).

**Textures.** Most materials come textured: small tiling pictures (128 to 512
px palette PNGs, 5 to 130 KB) for wood, wood_dark, metal, stone,
brick, roof, wall, glass, leather, cork, rock and bark, and one 512 px atlas for
leaves. Others are plain and show only their colour and the vertex colours: among
them `steel` (textured in 0.7.0), `brass`, `dark_iron`, `potion` and
`bottle_glass`. The pictures are session images named `asset_<preset>_<map>`, made once and
used by every later asset; a GLB holds each one once. The pictures are
neutral, so the material's `color` tints them: `set_material` with a new
`color` recolours a textured prop. The pictures' mean is 0.65 (linear), and
vertex colours add tone and shading: about 0.75 to 1 on open faces, 0.55 to
0.7 at the lowest edges (a tree trunk's 0.72), and darker in
the deepest corners (0.58 inside a round crown, 0.42 under a pine's tiers,
0.24 inside a crate, 0.12 inside a chest). The props remade in 0.8.0 use them for
contrast too. Measured by area (the darkest 5% end at, the middle is, the lightest 5% start
at): `wood_dark` of the staircase and the bridge 0.4, 0.45, 0.55 (their
`wood` 0.76, 0.88, 0.97); `steel` of the sword 0.4, 0.62, 1 and of the axe 0.22,
0.42, 0.85; `rock` 0.23, 0.53, 0.77; `potion` 0.27, 0.55, 0.97; `dark_iron` 0.72,
0.88, 1; `brass` mostly 1. So a prop looks darker than the colour you
give: for a textured material divide it by 0.65 to get it back where the vertex
colour is near 1, for a plain one leave it; for a dark part divide by its
middle value as well (channels stop at 1, so nothing gets
lighter than a light grey). For an exact or a white colour drop the picture
too: `"color":[1,1,1],"clear_textures":["base_color"]`; the shading stays.
Not for `leaves`: its picture also cuts the leaves out, and without it a
crown is solid squares. For leaves of an exact colour, and for no shading at
all, build with `"textures":false` in a session that has no such material
yet. An image that has an `asset_...` name but
shows something else is left alone: the asset's own is then called
`asset_..._2`.
`"textures":false` gives flat colours: no images and no vertex colours. It
applies to the materials this call creates; a material that exists is
reused as it is. One exception: a tree that reuses the cut-out `leaves` gets
its leaf cards, and with them the vertex colours of a textured tree.

```json
{"op":"asset","kind":"chair","seat_height":0.45}
```

```json
{"op":"asset","kind":"house","size":[6,5.5,5],"roof":"hip","windows":2,"center":[4,0,0]}
```

```json
{"op":"asset","kind":"fence","size":[6,1.1,0.1],"panels":4,"pickets":6}
```

```json
{"op":"asset","kind":"shield","shape":"heater","size":[0.5,0.7,0.08]}
```

```json
{"op":"asset","kind":"tree","shape":"cone","seed":7,"center":[3,0,-2]}
```

```json
{"op":"asset","kind":"treasure_chest","open":70,"center":[0,0,3]}
```

Result: `new_tags` lists the part tags in build order (`["seat","legs","backrest"]`;
none is a built-in tag name, so `mirror` and edits leave them alone). A
brief reply keeps the line (with `new_tags`, which the next edit selects
by) and the object summary, whose `shells` counts the parts.

Errors (`invalid_argument`, `field` names it): a field the kind does not
take; a size component outside 0.01..10000 (`size[1]`); a largest size
more than 1000 times the smallest (`size`); a `center` component that is
not finite or beyond half the coordinate limit (`center[0]`); a
`rotate_deg` that is not finite or beyond ±36000; a seat height outside
0.15..0.85 of the height, or any `seat_height` with `back` false (the
seat is then the top: set `size`'s y); `arms` without `back`; `apron` on a
round table; a `shape` the kind does not have (heater on a table, cone
on a shield, ...); `hoops`, `bulge`,
`open`, `floors`, `windows`, `segments`, `panels`, `pickets`, `fill`, `legs`,
`steps`, `arch`, `crowns` or `pieces` out of range; windows that do not fit the wall; more
fence panels or pickets than the length can hold (`panels`, `pickets`).

### vehicle

(since 0.7.0) Builds a whole car in one call: a shaped body with wheel arches, sunk
windows, lamps, bumpers, door lines and a blank number plate, and four
wheels with tread and rims. It stands on y = 0, faces +z and has its left
side at +x. It is five closed objects, so a game can turn the wheels:

| Object | What it is |
|---|---|
| `body` | everything but the wheels; its origin is `center`, on the ground |
| `wheel_front_left`, `wheel_front_right` | rotate about x to roll, about y to steer |
| `wheel_rear_left`, `wheel_rear_right` | rotate about x to roll |

Each wheel is a child of the body with its origin at its hub, in the session
and in glTF, in the near and the far version alike. So moving or turning
`body` takes the wheels along, `keyframe` turns a wheel about its axle, and in
three.js `wheel.rotation.x += speed / radius * dt` rolls it. A wheel that is
also steered must turn about y last. In three.js set the order once, as its
default (`"XYZ"`) makes a rolled wheel tumble:

```js
for (const w of [frontLeft, frontRight]) w.rotation.order = "YXZ";
w.rotation.y = steer; // left is positive
w.rotation.x += (speed / radius) * dt;
```

(Elsewhere: a steering node above the wheel that turns about y only.) The
wheel wells leave room for 30 degrees either way at every `wheel_size`.
A wheel with keys of its own is written without its parent, still at its hub:
key the wheels and let the game move the whole car, or key only the body.
With only the body keyed, `sample_action` in the session does not move the
wheels along; in the exported GLB they follow it.

`name` goes before the objects' names (`"taxi"` gives `taxi_body`); without
it a second vehicle in the session is `vehicle2_...`.

| Field | Default | |
|---|---|---|
| `style` | `"car"` | |
| `color` | by `seed`; 0 is red | a name (`"blue"`), `"#rrggbb"` or linear `[r,g,b]` |
| `length` | 4.6 | metres, 0.05 to 100; width and height follow |
| `center` | `[0,0,0]` | middle of its place on the ground |
| `wheel_size` | 1 | factor, 0.75 to 1.35 |
| `cabin_height` | 1 | factor, 0.7 to 1.4 |
| `ride_height` | 1 | factor, 0.7 to 2.5; with a `wheel_size` below 0.92 the body stops coming down earlier, at most at 0.82 (a warning says so) |
| `seed` | 0 | wheel design and default colour |
| `roof_rack`, `spoiler`, `spare_wheel` | `false` | parts to add |
| `far` | `false` | the version for a distance: at most a quarter of the triangles |

Under 10,000 triangles with every part on. Four materials, `paint` (its
colour is the vehicle's), `glass`, `trim` and `lights`, share two session
images, `vehicle` (1024 px) and `vehicle_metal` (256 px). Faces are tagged
by part (`new_tags`, which a `brief` reply keeps): `body`, `roof`, `glass`,
`window_trim`, `headlights`, `taillights`, `reflectors`, `grille`, `plates`,
`mirrors`, `handles`, `wipers`, `aerial`, `exhaust`, `axles`, `wheel_wells`,
`underside`, `roof_rack`, `spoiler`, `spare_wheel`; on the wheels `tyre`,
`rim`, `brake`.
`meshforge make '{"kind":"vehicle","color":"blue"}'` (or `"kind":"car"`)
writes the car and its far version: there `name` only names the files, and `far` is refused.

```json
{"op":"vehicle","name":"car","color":"blue"}
```

```json
{"op":"vehicle","name":"taxi","color":"yellow","roof_rack":true,"wheel_size":1.1,"center":[3,0,0]}
```

### garment

(since 0.6.0) A garment sewn from a pattern, as a new object. `kind`:

* `tshirt`: a crew-neck T-shirt. Front and back panels and two set-in
  sleeves are drawn as smooth 2D outlines (lines and cubic curves: a round
  neckline, armholes, sleeve caps as long as the armholes, a straight hem),
  each meshed into even, near-equilateral triangles whose border follows
  the outline exactly (constrained Delaunay triangulation of a triangular
  lattice, smoothed), and sewn at the shoulders, sides, armholes and
  underarms with the same number of vertices on both edges of each seam,
  so the seams weld vertex to vertex (no open seams, no non-manifold
  edges). The shirt is placed around `form` (default: the built-in dress
  form with its arms) with its shoulder seams on the form's shoulders and
  each sleeve along the form's arm on that side, then relaxed
  towards its pattern lengths (on a coarse copy, so every resolution gets
  the same shape). Sizes in metres; defaults fit the built-in form with a
  little ease. Every piece of the form collides (vertices at the same position are welded first; at most 64 pieces). The piece with the biggest bounding box is the torso. A piece is an arm when it has at least 16 vertices, is at least 6 cm across, sits at least 5 cm off the centre line, points more sideways than down (away from the torso), and starts within 6 cm of the torso at armhole height; each sleeve follows its side's arm (its long axis, kept within 20 degrees up, 45 down and 45 forward or back; a piece with no clear long axis gives 40 degrees down), else starts 40 degrees down. Two arms on one side are refused (`form`), naming them.
* `cap`: a baseball cap crown, sewn from flat panels and shaped on a head
  form. The six-panel draft divides a dome into six curved gores. Each
  band edge measures one sixth of `circumference`, and the dome rises
  `crown_height` above the band. With `panel_count: 5`, one double-width
  front replaces the two front gores. Its top-centre notch is sewn closed
  (`front.notch_r` to `front.notch_l`, the last seam) to shape the crown.
  The lower front stays continuous. Its two hem edges (`band_l`,
  `band_r`) meet smoothly at centre front and together measure one third of
  `circumference`. The cutting line runs across the dart opening.
  The panels' sides are sewn to each other and their tips weld into
  the crown point; their bottoms are the band. Or `pattern`: your own
  panels (see below). The crown takes its shape from the head inside it
  and, when `structured`, from its stiffened front: a soft cap is put on
  the built-in head form (an ellipsoid sized from the band, its top 0.95
  of the band's radius above it) and relaxed to its pattern lengths with
  the head pushing out; a structured one is first blocked on a hat block
  (a half spheroid of the band's radius, as high as the panels' area
  makes it) with its front panels stiffened like `twill_structured`. Both
  then settle on the head by the cloth solver (twill, gravity, the band
  pinned to its ring, no shape matching but the structured front's): a
  structured front stands up off the forehead, a soft crown lies on the
  head. `band_shape` gives the band another shape: `{"oval": [half_x,
  half_z]}` (sideways, front to back) or `{"curve": [[x, z], ...]}` (a
  closed curve round the Y axis, 8..=10000 points, every ray from the axis
  crossing it once), scaled to the pattern's band length
  (`cap.band_scale` says by how much); the head form, the hat block and
  the placement are the round ones carried onto that shape by scaling
  each azimuth's distance from the axis, so an oval band gets an oval
  head. A cap finer than 3000 vertices is shaped and settled at 3000 and
  carried over in pattern space (the shaping's sweep and substep counts
  are tuned there: a 12k-vertex crown shaped at its own resolution caved
  in at the back), so every resolution gets the same crown: the
  3000-vertex crown interpolated inside each coarse triangle, with no
  finer drape or ripple of its own (`settle_frames` is the coarse run's). The result is Y up,
  front +Z, the band at y = 0 (round: the circle of radius
  `cap.band_radius`). Use it as the rest shape: simulate with `preset` `twill` and
  shape matching (`structured`: `shape_stiffness` 1e5 on the front panels,
  `bend_scale` 20 and `stretch_scale` 3 there, 3e4 elsewhere, through
  `regions` on the `front` tag; soft: 3e4 everywhere), pinning `band`.
* `dress_form`: the built-in dress form: a closed torso (elliptical
  sections, no head) facing +Z, from y = 0.9 to about 1.52, centred on
  the Y axis, with two short arm stubs like a shop mannequin's (tapered
  capsules sloping 25 degrees down, reaching x = ±0.35; separate closed
  shells with their roots buried in the torso; list it in
  `cloth_simulate` `union_colliders` to collide with their union). Takes `name` and `arms` (default
  true; false: the torso alone).

The shirt has corner UVs in pattern metres (`uv0`; continuous inside each
panel, broken at the seams), face tags `front`, `back`, `sleeves` and
`shoulders` (the faces along the shoulder seams where they rest on the
form: pin those, `"pin":{"tag":"shoulders"}`, in `cloth_simulate`), and
the reply carries `garment` `{kind, vertices, triangles, pins, spacing,
p95_strain, max_strain, panels, waist_inset, crossings, crossings_complete (only when false), neck_stretch}`: `pins` are the seam vertices themselves
(`"pin":{"vertices":[...]}` holds only those), `spacing` the triangle size
in the pattern, and the strains how far the placed shirt's edges are from
their pattern lengths (0.04 = 4 %), `waist_inset` how far each side seam
came in at the waist (m; `fit`), and `crossings` how many triangle pairs
pass through each other (0 normally: where the placed shirt folds so
sharply under an arm or a sleeve that nearby triangles cross, the fold is
smoothed open after each relaxation; a warning when any are left, naming
the sizes most crossing shirts have: a shallow `armhole_depth`, a short
`length`, a large `chest`), and `neck_stretch` the neckline's length over
its pattern length (0 in a reply from an older version: not reported).
Opening the creases costs at most 39 crossing scans per shirt (13 at
each of 3 steps), each capped at 64 triangle-pair tests per triangle
(about 6 on the shirts measured: about 16 ms at 6k vertices, 0.6 s at 200k,
where the whole shirt takes 5.5 s); a scan that hits the cap ends the step, and `crossings` is then a
lower bound, `crossings_complete` is `false` and a warning says so
(`crossings_complete` is left out when the count is complete, like
`poke_through`'s `complete`; check it before reading `crossings` 0 as
clean). The hem and
cuffs come out within 1 % of their pattern lengths; the neckline is a rib
band, stretched on purpose, and exempt from that bar: the default crew
neck measures 1.15 on the built-in dress forms and 1.09 on a capsule
torso (it is smaller than the form's neck base where its front drops,
and the relaxation settles it there); wider, shallower necklines stretch
less on the dress forms (1.06 at `neck_width` 0.25, `neck_depth` 0.03), but
no size measured comes within 1 %. Above 1.2 a warning says `neck_width`
does not suit the form and names both directions (narrower if the
neckline sits low and wide on the shoulders, wider if it is stretched
round the neck); measured: very wide necklines on a narrow-topped form.

| field | default | |
|---|---|---|
| `target_vertices` | 6000 | about this many vertices, 500..200000 (lands within a few %) |
| `chest` | 1.04 | chest circumference, 0.4..2.5 |
| `length` | 0.54 | from the shoulder beside the neck to the hem, 0.2..1.5 |
| `sleeve_length` | 0.17 | top of the sleeve cap to the cuff, 0.04..0.9 |
| `cuff` | 0.32 | sleeve opening circumference, 0.12..1 |
| `neck_width` | 0.17 | neck opening between the shoulder seams, 0.06..0.4 |
| `neck_depth`, `back_neck_depth` | 0.075, 0.02 | neckline depths below the shoulder line, 0.005..0.3 and 0.005..0.15 |
| `shoulder_width` | 0.38 | straight, shoulder point to shoulder point, 0.15..1 |
| `shoulder_drop` | 0.045 | how far the shoulder seam falls to the shoulder point, 0..0.15 |
| `armhole_depth` | 0.22 | shoulder line to underarm, 0.08..0.6 |
| `cap_height` | 0.08 | sleeve cap height, 0.02..0.25 |
| `fit` | `"boxy"` | waist shaping: `boxy` (straight side seams), `regular` (each side seam curves in up to 1.5 cm at the form's narrowest section, and out again by 60 % of that at the hem) or `slim` (up to 3 cm). The waist is found on the form between the hem and 15 cm below the underarm; nearer the hem than 8 cm the inset shrinks with it, and where the form (plus clearance) leaves less room it comes in only as far as there is room: the reply's `waist_inset` says how far, with a warning when that is less than asked (the default 1.04 m chest on the built-in form gets 1.4 cm of slim's 3). Slim on a short shirt, where the waist sits at that 15 cm limit, shows a defined corner where the side seam meets the armhole (the seam comes back out by up to 3 cm over 15 cm), as a fitted tee does. |

```json
[{"op":"garment","kind":"dress_form"},
 {"op":"garment","kind":"tshirt","form":"dress_form","target_vertices":1500,"chest":1.1}]
```

The cap has corner UVs in pattern metres (`uv0`: each panel in its own flat frame, so the panels' UV islands overlap: good for a tiling fabric texture, not for baking; `uv_unwrap` gives a packed layout), face tags `front` (the front
panels), `crown` (the others), `band` (the faces on the band) and
`panel:<name>` per panel (up to 32 panels; select one in
`cloth_simulate`'s `regions` with `{"tag":"panel:back_l"}` to give that
panel its own bend, stretch or shape stiffness), `pins` = the band loop,
`garment.edges` every pattern edge's welded vertex ids start to end keyed
`panel.edge` (`"back_l.left"`; each edge as meshed, about its length over
`spacing` ids: a few thousand in all on the largest cap; so keys stay
unique, a pattern's panel and edge names may not contain `.`), and
`garment.cap` measures the shaped cap against its
pattern and the head: `pattern_circumference` and `circumference` (the band's length
flat and on the cap), `band_stretch` (`circumference / pattern_circumference - 1`) and `seam_stretch` (over the seams, `sewn / flat - 1` furthest from 0, flat the mean of the seam's two edges; negative: sewn short), `block_height` and `crown_height` (band to the
highest point), per seam `{name: "panel.edge+panel.edge", flat_a, flat_b,
sewn}` (flat and sewn lengths: the two flat lengths match when the pattern
is consistent; the sewn one is shorter by about the crown's compression),
`ripple_rms`, `ripple_max` (m) and `ripple_sign_changes` against the
smooth dome, `head_top` (the head form's top above the band),
`stand_off` (`[height above the band, gap]` from the head along the front
centre line, at heights 0.2, 0.4, 0.6, 0.8 x the band's radius),
`head_gap_mean`, `head_gap_max` (how far the crown is from the head) and
`head_contact` (the share of it within 6 mm of the head), and
`cut_lines`: per panel, its outline plus `seam_allowance`, for cutting.
Measured at 1,500 vertices on a 58 cm head: structured, front stand-off
27 mm at 74 mm above the band; soft, 12 mm, 55 % of the crown within
contact of the head, 6.2 mm mean gap.

The shaped crown is smoothed (the length-only relaxation would leave a
sawtooth along the seams) and then settled on the head with the flat
pattern as the cloth's rest, so the settle gives back the length the
relaxation and smoothing took (`p95_compression`, 95 % of the edges at
most this much short: about 0.02). Over 5 % it comes with a warning
("the crown is held shorter than its pattern: 95 % of its edges are at
most N % shorter"). Also measured: `seam_turn_max` (the largest turn
along a seam line, degrees: about 13 structured, 15 soft),
`roughness_seam` and `roughness_off_seam` (mean umbrella Laplacian along
the normal, m), `back_head_contact` (the share of the non-front panels
within 6 mm of the head: 13 % structured, whose blocked front holds the
crown off the back too; 55 % soft). A seam
turning more than 60° at a point is named in a warning, and so is a
structured cap with no `front` panel (nothing is stiffened).

| field | default | |
|---|---|---|
| `target_vertices` | 3000 | about this many vertices, 500..50000 |
| `circumference` | 0.58 | head circumference, the band's length, 0.3..1 |
| `crown_height` | 0.115, soft 0.095 | band straight up to the crown point, 0.03..0.3 and 0.3..2.5 x the band's radius (a soft cap drafted 0.115 has more cloth than the head and puckers) |
| `panel_count` | 6 | 6 (two front panels, a centre seam) or 5 (one front panel with a top dart) |
| `seam_allowance` | 0.01 | allowance outside the seam line in `cut_lines`, 0..0.03 |
| `structured` | true | front panels stiffened and blocked to stand off the forehead; false: soft, the crown on the head |
| `pattern` | | your own crown, instead of the drafted one (not with `panel_count`, `circumference`, `crown_height`) |
| `band_shape` | round | `{"oval": [half_x, half_z]}` or `{"curve": [[x, z], ...]}` (see above): the band's shape, scaled to its length; refused (`invalid_argument`, field `band_shape`) when not one of those, half axes not positive or more than 4x apart, or a curve that does not go once round the Y axis or whose distance from it varies more than 4x |
| `strict_seams` | false | refuse a pattern whose seams' two edges differ in length by more than 1 %; false: sew them (the difference eased in) and add a warning naming the seam and both lengths |

`pattern` is `{panels: [{name, edges: [{name, points: [[x, y], ...]}]}],
seams: [{a: [panel, edge], b: [panel, edge]}], front: [panel, ...], band: [[panel, edge], ...]}`:
seam lines in metres, each panel's outline closed and counter-clockwise
seen from the cap's outside, each edge starting at the point where the one
before it ended (straight pieces between the points; give curves as many
points). A seam sews edge `a`'s start to edge `b`'s end (two panels side by
side meet with their edges running opposite ways). Every edge not in a
seam is the band, and those edges must chain into one loop, unless `band`
names the band's edges: then they must chain into one loop or one chain,
and the other unsewn edges are free (an opening, such as an arched back:
not pinned, not on the band, not held by the shaping; the cap settles
them under gravity). A chain's ends must be joined by free edges, and the
ring the cap is shaped on is the chain plus the opening's width (the free
edges' extent along x: draw panels with the band along x);
`garment.cap.circumference` then measures the chain plus the opening's
chord, against `pattern_circumference`, the chain plus that width. `front` names
the stiffened panels, and the front centre (+Z) is the middle of their
band. A two-panel crown (two half-dome panels are far from a dome's
gores: this one sews about 20-25 % short and says so in its warnings):

```json
{"op":"garment","kind":"cap","target_vertices":800,"pattern":{
  "panels":[
    {"name":"front","edges":[{"name":"band","points":[[-0.145,0],[0.145,0]]},{"name":"right","points":[[0.145,0],[0.13,0.06],[0.08,0.12],[0,0.16]]},{"name":"left","points":[[0,0.16],[-0.08,0.12],[-0.13,0.06],[-0.145,0]]}]},
    {"name":"back","edges":[{"name":"band","points":[[-0.145,0],[0.145,0]]},{"name":"right","points":[[0.145,0],[0.13,0.06],[0.08,0.12],[0,0.16]]},{"name":"left","points":[[0,0.16],[-0.08,0.12],[-0.13,0.06],[-0.145,0]]}]}],
  "seams":[{"a":["front","right"],"b":["back","left"]},{"a":["back","right"],"b":["front","left"]}],
  "front":["front"]}}
```

```json
{"op":"garment","kind":"cap","circumference":0.57,"crown_height":0.11,"target_vertices":1500}
```

Errors (`invalid_argument`, `field` names it): a size out of range; a
shoulder wider than half the chest less 4 cm (`shoulder_width`); a neck
wider than the shoulders less 6 cm (`neck_width`); an armhole deeper than
the length less 6 cm or shallower than the shoulder drop plus 6 cm
(`armhole_depth`); a neckline deeper than the armhole (`neck_depth`); a
back neckline deeper than 1.5 x the larger of `neck_depth` and 0.02
(`back_neck_depth`); a cap taller than the sleeve less 2 cm, or so tall
for the armhole that the sleeve would be under 6 cm across at the bicep
(`cap_height`); a cuff more than twice the sleeve's width at the bicep
(`cuff`; the cap and the armhole set that width); sizes that make a
panel's outline cross itself (the field that shapes that part:
`neck_depth`, `back_neck_depth`, `armhole_depth`, `shoulder_drop` or
`cap_height`); a chest too small to go round the form (`chest`, with the
least that fits); T-shirt fields with `dress_form` (`kind`); `arms` with
`tshirt` (`arms`). The options
are checked before the face budget, so above about 95,000
`target_vertices` a valid shirt is refused with `budget_exceeded`
(`max_faces`, default 200,000) unless `set_limits` raises it.
`p95_strain` over 0.1 adds a warning: the sizes do not suit the form, and
the shirt starts stretched.

Cap errors: a size out of range, or a `crown_height` outside 0.3..2.5 x
the band's radius (`invalid_argument`, `field` names it); `panel_count`
other than 5 or 6; `pattern` malformed, naming a missing panel or edge,
over 100,000 points in all, a point past 1 m, more seams than pairs of
edges, an edge in two seams, or with `panel_count`, `circumference` or
`crown_height`, or a pattern whose outlines do not close or cross
themselves, whose unsewn edges (or named `band` edges) do not form one
loop (or, named, one chain closed by free edges), or whose area cannot
cover its band as a dome (0.2..4 x the band's radius high) (all
`pattern`, naming the panel and edge); `form` or T-shirt sizes with
`cap`, or cap fields with another kind (`kind`).

### curve_create / curve_edit / curve_to_mesh

(since 0.8.0) A curve object holds splines, not faces: rails, cables, horns, roads,
logos. `curve_to_mesh` makes a mesh of it, a `curve_deform` modifier lays
another mesh along it, and `create_text` with `curve` sets text on it. The
curve stays, so you can move a point with `curve_edit` and make the mesh
again; modifiers follow by themselves.

A curve object undoes, renames, hides, checkpoints, joins collections and
deletes like any other. It has no transform (`curve_edit` with `translate`
moves it), so it takes no parent and is not duplicated or scattered. Mesh
commands refuse it and the exports leave it out with a warning. `query`
lists its splines and lengths. A curve holds at most 1,000,000 path samples
(points x `resolution`).

`curve_create`: `splines` (required), `name` (`curve`, made unique),
`resolution` (12: segments per span), `flat` (false), `twist` (`minimum`).
Each spline:

| Key | Meaning |
|---|---|
| `points` (required) | `[[x,y,z], ...]` |
| `type` | `bezier` (default; smooth through the points), `poly` (straight) or `nurbs` (pulled towards the points) |
| `cyclic` | the end joins the start |
| `handles`, `handles_right` | Bezier handle types, one for all points or one per point: `auto` (default, smooth), `vector` (straight to the neighbour: a sharp corner), `aligned` (turned to lie opposite the other handle, length kept), `free`. `handles` sets both sides, `handles_right` the right side where it differs |
| `left`, `right` | handle positions for `free` and `aligned`, one per point; with only one of them the other mirrors it. Giving either makes the default type `free` |
| `tilt_deg` | turn about the curve, one per point |
| `radius` | size factor, one per point: scales bevel, extrusion and deformed meshes; 0 closes to a tip |
| `weights`, `order`, `endpoint` | NURBS: pull per point (1), order 2..=6 (4 = cubic), reach the end points (true; no effect while `cyclic`) |
| `resolution` | segments per span of this spline |

* `flat`: a 2D curve in the XY plane (z is read as 0). Closed splines are
  filled by `curve_to_mesh`; a loop inside a loop is a hole, a loop in a
  hole is filled again. Outlines that cross or touch are merged, with a
  warning (holes with holes: where two overlap stays open; a hole across
  the outer rim is no hole, it adds to the plate). Too many crossings are
  refused (field `fill`): at the latest when the outlines cut each other
  into more than 20,000 pieces, or cross 524,288 times.
* `twist`: how the cross-section turns along the curve. `minimum` turns as
  little as it can (a cyclic spline spreads the leftover turn evenly);
  `z_up` and `y_up` keep its top towards that axis (roads, ribbons), and
  turn fast where the curve runs along the axis.

`curve_edit`: `object`, then any of `points` (`[{index, position | offset,
left?, right?, handles?, handles_right?, tilt_deg?, radius?, weight?}]` on
spline `spline`, default 0; handles move along with their point, and a
handle placed by hand becomes `free`), `splines` (replaces them all),
`cyclic`, `order`, `endpoint`, `resolution` (on `spline`, or on every
spline when it is left out), `flat`, `twist`, `translate`.

`curve_to_mesh`: `object`, `name` (`<object>_mesh`, made unique) and the
cross-section:

* `bevel_depth` (0): a round tube of this radius with
  `2 x (bevel_resolution + 2)` sides (`bevel_resolution` 4, 0..=64).
* `extrude` (0): a ribbon reaching this far up and down. With
  `bevel_depth`: a slab with rounded edges.
* `profile`: any closed cross-section `[[right, up], ...]` instead, as seen
  looking along the curve; or `profile_object`, a curve object (x right,
  y up), whose open splines make open strips.
* `taper`: a curve object whose height y, over its x extent, scales the
  section along the curve's length; `taper_mode` `override` (default: in
  place of the point radii), `multiply` or `add`.
* `caps` (true) closes the ends of open splines. A closed section with caps
  is always closed: one solid per spline, or, where the scale is 0 at a
  point in the middle, two that meet in a tip there.
* `fill` (`both`): for flat curves, which sides of the closed splines to
  fill (`both`, `front`, `back`), or `none` to sweep them as paths instead.
  `extrude` gives the plate its thickness (2 x `extrude`), `bevel_depth`
  rounds its rim outwards, `offset` moves the outline out (or in).

Faces are tagged `side`, `cap` with `cap_start` / `cap_end`, and on filled
plates `front`, `back`, `side` and `bevel`. UVs are generated: u around the
section, v along the length (both 0..1), planar on the fills.

Differences from Blender: tubes and plates are one closed manifold (its
caps and fills are separate pieces); a scale of 0 makes one tip vertex
(Blender keeps a ring of coincident ones); a taper is read by arc length
(Blender: by point index), and below 0 counts as 0; mitred corners of flat
open curves stop at 4 x the width; `aligned` next to `free` is really
aligned; the first and last ring of a NURBS with `endpoint` false stand
square to the curve (Blender turns them to the line between the control
points); an `auto` handle towards a neighbour in the same place has no
length (Blender: as if the neighbour were 1 away).

```json
{"op":"curve_create","name":"swoosh","splines":[{"points":[[0,0,0],[1,1,0],[2,0,0.5],[3,0,0]],"radius":[1,1,0.7,0.4]}]}
```

```json
{"op":"curve_edit","object":"swoosh","points":[{"index":1,"offset":[0,0.5,0]}]}
```

```json
{"op":"curve_to_mesh","object":"swoosh","name":"swoosh_horn","bevel_depth":0.1}
```

A plate with a hole, 0.2 thick with a rounded rim:

```json
[
  {"op":"curve_create","name":"washer","flat":true,"splines":[
    {"cyclic":true,"points":[[1,0,0],[0,1,0],[-1,0,0],[0,-1,0]]},
    {"cyclic":true,"points":[[0.4,0,0],[0,0.4,0],[-0.4,0,0],[0,-0.4,0]]}]},
  {"op":"curve_to_mesh","object":"washer","extrude":0.08,"bevel_depth":0.02,"bevel_resolution":1}
]
```

Result of the first (with `curve`): `{"op":"curve_create","object":"swoosh","created_objects":["swoosh"],...,"curve":{"length":3.9,"spline_count":1,"splines":[{"type":"bezier","points":4,"length":3.9}],"twist":"minimum"}}`
(up to 16 splines are listed).

Errors: `invalid_argument` names the entry (`splines[0].radius`,
`points[2].index`): lists that are not one entry per point, fields of
another spline type, no surface to make (`bevel_depth`), a flat-only option
on a 3D curve (`fill`, `offset`), or a section that encloses no area
(`profile`); `budget_exceeded` when the mesh would have more faces than
`max_faces`.

### create_text

Adds 3D text for signs, shop fronts, labels and titles: the string,
extruded along Z into closed, manifold solids. The text reads along +X with
Y up; the front faces +Z at `z = depth/2`, the back faces -Z (rotate it
with `transform`, e.g. `"rotate_deg":[-90,0,0]` to lay it flat facing up).
Glyphs come from the built-in font, a blocky geometric face drawn for
meshforge (`A-Z a-z 0-9` and `. , ! ? - + = : ; ' " / ( ) _`), or from a
TrueType font you load with `load_font` (`"font":"<name>"`).
Holes (`o`, `a`, `8`, `A`) are real holes, dots (`i`, `!`, `:`) are
separate shells, overlapping contours in a font are merged (nonzero fill),
and every glyph is closed and manifold.
Glyphs are not merged with each other: when letters touch or overlap
(a tight `letter_spacing`, a script font, a kerning pair), each glyph is
still its own closed solid, so one object holds solids that intersect.
That renders fine; for one clean solid (e.g. for 3D printing), use
`per_glyph` and join the parts with `boolean` `"mode":"union"`.

* `text` (required): `\n` starts a new line, a tab is 4 spaces. A character
  the font lacks is left out (it advances like a space) with a warning.
  At most 10000 characters.
* `size` (1): cap height, the height of a capital letter. Lowercase
  x-height is 5/7 of it, descenders reach 2/7 below the baseline, and
  lines are 11/7 x `size` apart.
* `depth` (0.2): extrusion along Z, centred on z = 0.
* `align` (`center`): each line `left` (starts at x = 0), `center` or
  `right` (ends at x = 0).
* `valign` (`center`): `baseline` (first baseline at y = 0), `top` (first
  cap top at 0), `center` (first cap top to last baseline, centred) or
  `bottom` (last baseline at 0).
* `letter_spacing` (0, -1..=10): extra space between letters as a
  fraction of `size`; negative tightens (below -1/7, letters can touch; a
  warning says so). `line_spacing` (1) scales the line distance.
* `per_glyph` (false): one object per glyph, named `name/0`, `name/1`, ...
  in the order of the drawn characters (the text without whitespace, or
  `text.drawn` when some are missing), so each letter can be moved,
  coloured or animated alone. The names are listed once, in
  `created_objects`. Default: one object.
* `center` ([0,0,0]) moves the laid-out text; `name` defaults to `text`,
  made unique.
* `font` (`builtin`): or the `name` of a `load_font`. `size` is the
  font's cap height (from its OS/2 table, else the height of `H`); its
  own advances and `kern` pairs space the letters.
* `bevel` (0): rounds or chamfers the front and back edges by this width
  (and depth); at most 0.45 x `depth` (wider is narrowed, with a warning).
  Where a glyph's strokes are too thin for it the bevel is narrowed for
  that glyph (`text.bevel_reduced` lists them, with a warning).
  `bevel_segments` (2, 1..=16): rings across it, 1 = a flat chamfer.
  Text is built on a fine grid (7168 steps per cap height in the built-in
  font, 16 per font unit in a loaded one): a
  bevel narrower than one step is left out, and a narrow bevel gets fewer
  rings, so that no two rings fall on the same grid point. Each warns
  (`bevel ... left out on ...`, `bevel_segments N lowered to M`).
* `curve`: set the text along the first spline of this curve object
  (`curve_create`). Each letter keeps its shape, stands with the middle of
  its width on the curve to the left of the curve's direction, and faces
  the curve's up (+Z for a curve in the XY plane). `align` puts each line
  at the curve's start, middle or end, `curve_offset` (0) moves it on, and
  `valign` defaults to `baseline`. Text longer than an open curve goes on
  straight past its ends, with a warning; on a closed one it wraps.
  (Blender squeezes letters in tight bends and past the ends; here the
  spacing always follows the true length.)
* `curve_segments` (8, 1..=64): straight pieces per curve of a loaded
  font's outlines (flat curves get 1). A glyph may have at most 50000
  points once flattened (composite glyphs count every part they use), a
  text's distinct glyphs at most 1000000 points together, and its outlines
  at most a fixed amount of work (about a second of CPU); past any of
  these, the command fails (field `curve_segments`, "too
  complex"), so a damaged or hostile font cannot stall a session.

Every face carries one built-in tag (see "Tags"): `front`, `back`,
`side` or `bevel`, so
`{"select":{"tag":"front"}}` then `set_material` paints the letter faces
and leaves the sides alone. Built-in glyphs without a bevel have caps made
of the font's cells (quads and half-cell triangles); otherwise caps are
triangulated. The object has generated UVs (front and back planar in units
of `size`, sides along each edge). The face count is known
from the text before anything is built (the face budget checks it exactly;
with `per_glyph` all glyphs together count against `max_faces`).

```json
{"op":"create_text","text":"OPEN","name":"sign","size":0.5,"depth":0.1}
```

```json
{"op":"create_text","text":"Bakery\nfresh daily","name":"shopfront","size":0.3,"depth":0.06,"align":"left","valign":"top","center":[-1.5,2.4,0.26]}
```

```json
{"op":"create_text","text":"WIN!","name":"title","per_glyph":true,"letter_spacing":0.1}
```

```json
{"op":"create_text","text":"Gift Shop","name":"plaque","size":0.2,"depth":0.04,"bevel":0.008,"bevel_segments":3}
```

Text on an arch:

```json
[
  {"op":"curve_create","name":"arch","splines":[{"points":[[-1,0,0],[0,0.6,0],[1,0,0]]}]},
  {"op":"create_text","text":"SALOON","name":"arch_sign","size":0.25,"depth":0.05,"curve":"arch"}
]
```

Result (582 bytes): `{"op":"create_text","object":"sign","created_objects":["sign"],"changed_objects":["sign"],"counts":{"vertices":288,"edges":576,"faces":292},"stats":{"tris":568,"vertices":288,"faces":292,"bbox":{"min":[-0.821,-0.25,-0.05],"max":[0.821,0.25,0.05],...}},"text":{"glyphs":4,"lines":1,"width":1.643,"height":0.5,"font":"builtin"},...}`.
`text.drawn` (the drawn characters in order) is sent only when it differs
from the text without whitespace, i.e. when some characters are missing.

Errors: `invalid_argument` (field `text`) for text with nothing to draw
(only spaces, or no character the font has) or over 10000 characters;
(field `size`, `depth`) outside 0.0001..=10000, (field `line_spacing`)
for values that are not > 0;
`object_exists` if `name` (or one of `name/0`, `name/1`, ...) is taken;
`budget_exceeded` (field `text`) when the text has more faces than
`max_faces`; `invalid_argument` (field `font`) for a font that is not
loaded (the hint shows `load_font`), (field `bevel`) for a negative bevel,
(field `letter_spacing`) outside -1..=10; (field `curve_segments`) for a
glyph that is too complex, and (field `font`) for a font whose outlines
make no valid mesh (both name the character).

### load_font

Loads a TrueType font (`.ttf`, or an `.otf` with TrueType `glyf`
outlines) for `create_text`'s `font`. Fonts with CFF (PostScript)
outlines are not supported yet; convert them to TrueType outlines first
(e.g. with fonttools). `data` is the file's bytes, base64; the meshforge
CLI also takes `"path"` and reads the file for you (the library and wasm
never touch files). `name` defaults to `font`; loading a name again
replaces that font (with a warning). Fonts stay in the session and are
not undo steps; a session holds at most 8 fonts of at most 32 MB each
(reusing a name replaces that font). No fonts ship with meshforge: bring
one whose licence lets you use it in your game.

A server that hosts sessions for others must keep refusing `path` (the
library does): only a local tool such as the CLI should turn a path into
`data`, or a client could make the server read its files.

```json
{"op":"load_font","name":"sign","data":"AAEAAAAIAIAAAwAA..."}
```

```json
{"op":"load_font","name":"sign","path":"fonts/MyFont.ttf"}
```

Then `{"op":"create_text","text":"Old Mill","font":"sign","size":0.4,"depth":0.08,"bevel":0.01}`
sets text in it.

Result: `{"op":"load_font","font":{"name":"sign","family":"My Font","glyphs":412,"units_per_em":1000,"cap_height_em":0.7,"bytes":81234,"loaded":["sign"]},...}`

Errors: `invalid_argument` (field `data`) for bytes that are not a font
(WOFF / WOFF2 must be decompressed first) or a font without outlines;
(field `font`) for a font with CFF / CFF2 outlines (the hint says how to
convert it);
(field `path`) when `path` reaches the library instead of the CLI; (field
`name`) for an empty name or `builtin`, or a ninth font; (field `data`)
for data over 32 MB. Builds without the `ttf` cargo
feature answer `unsupported_op`.

### load_image

Loads a texture image for `set_material`'s texture maps: PNG, JPEG, WebP
or KTX2 bytes (base64 `data`; the meshforge CLI also takes `"path"`). The
bytes are kept exactly as given, never decoded or re-encoded, and
`export_glb` embeds them in the GLB. `uri` instead names an external image
(`.png`, `.jpg`, `.webp`, `.ktx2`) that the glTF refers to; nothing is
embedded and the file must sit next to the exported `.glb`. `name`
defaults to `image` (made unique); loading a name again replaces that
image (with a warning; materials using it show the new one). Images stay
in the session and are not undo steps; at most 256 images, 64 MB each,
512 MB in all.

```json
{"op":"load_image","name":"wood_albedo","path":"textures/wood_albedo.png"}
```

```json
{"op":"load_image","name":"wood_normal","data":"iVBORw0KGgoAAAANSUhEUgAA..."}
```

```json
{"op":"load_image","name":"sky","uri":"textures/sky.jpg"}
```

Result: `{"op":"load_image","image":{"name":"wood_albedo","mime":"image/png","width":1024,"height":1024,"bytes":812345,"loaded":["wood_albedo"]},...}`

Errors: `invalid_argument` (field `data`) for bytes that are not PNG,
JPEG, WebP or KTX2, or over the size limits; (field `path`) when `path`
reaches the library instead of the CLI; (field `uri`) for an empty or
`data:` URI or one without an image extension; (field `name`) for a 257th
image.

### generate_texture

Procedural PBR textures, made in the session: seeded and deterministic
(the same recipe and seed give the same texels on every run and thread
count of the same build; between platforms (x86-64, wasm32, ARM) the last
bits can differ), seamless by default, multithreaded. Give a `preset`
(`wood`, `stone`, `brick`, `metal`, `fabric`, `grass`, `dirt`, `rust`,
`tiles`, `marble` at 1024 texels; `wood_grain`, `bark`, `leaves`,
`roof_tiles`, `leather`, `glass`, `plaster`, `iron`, `rock`, `masonry` at
128 to 512, made for small props and new in 0.7.0; `wood` is a floor of planks, `wood_grain`
one board, grain along u) or a `recipe` (below), optionally `size` (1..=4096
texels),
`seed` and `tileable`. The maps are stored as PNG images like
`load_image` images (no undo step; at most 256 images, 512 MB in all):
`<name>_base_color` (sRGB), `<name>_normal` (when the recipe has a
`normal` map; glTF convention) and `<name>_orm` (R ambient occlusion, G
roughness, B metallic: one image for glTF's occlusion and
metallic-roughness maps). `name` defaults to the preset name (else
`texture`); generating the same name again replaces those images. The
material step's arguments (`object`, `target`, `faces`, `material`) are
checked before anything is made; if the material step still fails, the
images are put back as they were. The result's `tileable` is true only
when the maps really tile: a `tileable` recipe that uses wave `rings` or a
`gradient` (which do not repeat) reports false with a warning.

With `object`, it also creates or updates the material `material`
(default: `name`) with those maps and factors 1, and assigns it like
`set_material` (`target`, `faces`; `uv_scale` `[4,4]` repeats the tile 4
times across the UVs). The object needs UVs (`uv0`: primitives have them,
else run `uv_unwrap`); without them the result warns.

`projection` `triplanar` (needs `object` with `uv0`) bakes the maps onto
the object's own UV layout instead of making a tile: each texel takes the
surface point under it, the pattern is evaluated on the three axis planes
through that point (`scale` world units per tile, default 1) and blended
by the surface normal (`sharpness`, default 4), so it runs across UV seams
without a break and does not stretch with the UVs; texels outside the
islands are filled 8 texels out. The normal, AO and wear maps come from
the baked height in UV space (relative to the UV axes). The result adds
`projection` and `uv_coverage` (share of texels inside the islands).

```json
{"op":"generate_texture","name":"rock_skin","preset":"stone","size":256,"object":"box","projection":"triplanar","scale":0.5}
```

```json
{"op":"generate_texture","preset":"wood","size":256,"seed":3,"object":"box","uv_scale":[2,2]}
```

```json
{"op":"generate_texture","name":"tiles","preset":"tiles","size":128}
```

A **recipe** is a list of named scalar `fields` (each a stack of
`layers`, bottom first; a field may use earlier fields), then outputs that
read the fields:

```json
{"op":"generate_texture","name":"rock","recipe":{"size":256,"seed":7,"fields":[{"name":"cells","layers":[{"pattern":{"type":"voronoi","scale":6,"feature":"edge"},"levels":[0,0.12]}]},{"name":"grit","layers":[{"pattern":{"type":"noise","scale":24,"detail":6}}]},{"name":"h","layers":[{"pattern":{"type":"field","name":"cells"},"power":0.5},{"pattern":{"type":"field","name":"grit"},"blend":"overlay","opacity":0.3}]}],"base_color":[{"field":"grit","ramp":[{"pos":0,"color":"#5d5850"},{"pos":1,"color":"#b0a99c"}]}],"roughness":{"field":"grit","ramp":[[0,0.95],[1,0.75]]},"height":{"field":"h","depth":0.015},"normal":{},"ao":{"radius":0.02}}}
```

Patterns (`{"type": ..., ...}`; every value about 0..1; `scale` is cells
across the tile, a number or `[x, y]`, rounded to whole cells when
tileable; `seed` adds to the recipe seed):

* `noise`: `scale` (4), `basis` `perlin` | `simplex`, `fractal` `fbm` |
  `multifractal` | `hybrid` | `ridged` | `hetero`, `detail` (octaves
  1..=16, fractional, 4), `roughness` (0.5), `lacunarity` (2), `offset`
  (1), `gain` (2), `distortion` (domain warp, 0).
* `voronoi`: `scale` (5), `randomness` (1), `metric` `euclidean` |
  `manhattan` | `chebyshev` | `minkowski` (`exponent` 0.5), `feature`
  `f1` | `f2` | `f2_f1` | `edge` (distance to the cell border) | `cell` (a
  random value per cell).
* `wave`: `kind` `bands` | `rings`, `direction` `x` | `y` | `diagonal`,
  `profile` `sine` | `saw` | `triangle`, `scale` (waves across, 5),
  `phase`, `distortion` (in waves), `detail`, `detail_scale`,
  `detail_roughness`.
* `gradient`: `kind` `linear` | `quadratic` | `easing` | `diagonal` |
  `spherical` | `quadratic_sphere` | `radial`, `direction`.
* `brick`: `columns` (4), `rows` (8), `mortar` (fraction of the row
  height, 0.06), `mortar_smooth`, `offset` (0.5), `offset_frequency` (2),
  `output` `mask` (1 on bricks) | `mortar` | `value` (random per brick).
* `checker`: `scale` (8); 1 on even squares.
* `field` (`name`: an earlier field), `constant` (`value`).

Each layer may remap its pattern (`levels` `[lo, hi]` to 0..1 clamped,
then `power`, then scalar `ramp` `[[pos, value], ...]`, then `invert`)
and blends onto the layers below with `blend` `mix` (default) | `add` |
`subtract` | `multiply` | `screen` | `overlay` | `soft_light` |
`difference` | `darken` | `lighten`, `opacity` (1) and `mask` (an earlier
field scaling the opacity per texel).

Outputs: `base_color` is a stack of `{field, ramp: [{pos, color}]}` or
`{color}` layers (colours `"#rrggbb"` or sRGB `[r,g,b]`; ramps blend in
linear light) with `blend`, `opacity`, `mask`; `roughness` and `metallic`
are `{value}` or `{field, ramp?}` (defaults 0.5 and 0); `height`
`{field, depth}` (depth: relief of height 0..1 as a fraction of the tile
width, 0.02) drives `normal` `{strength?}`, `ao` `{radius?, strength?,
directions?, steps?}` (horizon search on the height) and `wear`
`{amount?, radius?, color?, roughness?, metallic?, mask?}` (edge wear on
convex parts of the height).

Result: `{"op":"generate_texture","texture":{"width":1024,"height":1024,"seed":3,"tileable":true,"projection":"tile","images":[{"name":"wood_base_color","map":"base_color","bytes":912345},{"name":"wood_normal","map":"normal","bytes":1204567},{"name":"wood_orm","map":"orm","bytes":402345}],"ms":180.5},"material":{...},"assigned_faces":6,...}`

Errors: `invalid_argument` (field `preset`) for a missing or unknown
preset; (field `recipe`) for a bad recipe (the reason names the bad key or
value); (field `size`) for a side over 4096, more working memory than 2 GB
(512 MB on wasm32: 2048 fits every preset, 4096 does not), more work than
8 x 2^30 units (8 per texel and layer, 1 per AO tap, i.e. `directions` x
`steps` per texel, per wear-blur tap and per triplanar raster test and
margin read; both estimated before anything is allocated), or images over
the session's limits; `face_not_found` for a bad face id in `faces`; (field `object`) for
`material`, `uv_scale`, `target` or `faces` without `object`, `projection` `triplanar` without `object` or on an object without `uv0`; (field `scale`) for `scale`/`sharpness` without triplanar; (field `uv_scale`) with triplanar. Builds
without the `texgen` cargo feature answer `unsupported_op`.

### bake_ao

Bakes ambient occlusion of `object` into a session image (PNG, grey: 1 =
open, 0 = occluded) over its UV set `uv` (default 0, so run `uv_unwrap`
first if the object has no UVs). From every texel whose centre lies in a
UV triangle, `samples` rays (default 64) leave the surface cosine-weighted
around its normal; a ray hitting the object or an occluder within
`distance` (scene units, default 1) darkens the texel. `occluders`
defaults to every other object (`[]`: the object alone). `normals`: `mesh`
(default: the object's own, as export shows it), `smooth` or `flat`.
`margin` (default 16) pads the UV islands outward so mipmaps do not bleed.
The image is stored as `image` (default `<object>_ao`; an image of that
name is replaced) for `set_material`'s `occlusion_texture`, and
`export_glb` embeds it. `size` (default 1024) or `width`/`height` set the
resolution, `bit_depth` 8 (default) or 16 the PNG depth. The same `seed`
gives the same bytes on every run and thread count of the same build;
between platforms (x86-64, wasm32, ARM) the last bits can differ. `denoise`
(0..=8 passes, default 0 = off) runs an edge-aware filter over the
result: it smooths sampling noise but keeps creases, contact edges and
UV islands apart, so 2-4 passes bring a low `samples` bake much closer to
a converged one (judged by PSNR against a converged reference, not
identical); it is deterministic too. After filtering it restores the
brightness the filter dropped: each channel is rescaled by a
geometry-only blur of the input over the result, so the correction is
local (within the filter's reach, 2^passes texels), per channel (no hue
shift) and at most 2x (also clamped to the input's range). On the bench
terrain the mean stays within 0.1% at 4-32 samples. Limit: where the
local mean needs more than 2x, such as sparse bright fireflies on a
near-black background, the map still loses part of that energy (up to
~96% of a firefly on black); use more `samples` there. Like
`load_image`, a bake is not an undo step and does not change the object.

```json
{"op":"bake_ao","object":"box","size":256,"samples":16,"distance":0.5}
```

```json
[{"op":"bake_ao","object":"box","image":"box_ao","size":256,"samples":16,"occluders":["plank"]},{"op":"set_material","object":"box","name":"box_ao_mat","occlusion_texture":{"image":"box_ao"}}]
```

Result: `{"op":"bake_ao","image":{"name":"box_ao","mime":"image/png","width":256,"height":256,"bytes":31842,"loaded":["box_ao"]},"bake":{"map":"ao","width":256,"height":256,"samples":16,"baked_texels":38000,"margin_texels":9100,"coverage":0.58,"mean":0.83,"occluder_triangles":24},...}`

Warns when no texel centre falls in a UV triangle (empty image). Errors:
`unknown_object` (the object or an occluder); `invalid_argument` (field
`uv`) when the object has no such UV set; (`distance`) not > 0; (`size`,
`width`, `height`) outside 1..=16384; (`samples`) outside 1..=65536 or
width x height x samples over 2^34; (`margin`) over 1024; (`bit_depth`)
not 8 or 16; (`image`) empty, or over the session's image limits; (`size`)
when the bake's working memory would pass 2 GB (512 MB in 32-bit wasm)
or its pixels would pass 128 MB, twice the 64 MB image limit (both
checked before baking), or when the encoded PNG passes 64 MB (checked
after encoding; baked maps usually compress well, so an 8192² 8-bit AO
map fits): bake smaller, or at 8 bits. The 2x allowance assumes the `png`
cargo feature (deflate); builds without it write uncompressed PNGs, so
their pre-check refuses pixels over 64 MB (1x). `denoise` raises the
working memory per texel, and the largest square bake is
sqrt(limit / bytes per texel): denoised AO (16 + 112 bytes) is about
2048² in 32-bit wasm and 4096² on 64-bit targets (with the denoise's
earlier 64 bytes, before its energy correction: 2590² and 5181²); a
denoised lightmap (40 + 112 bytes) tops out at about 1879² per object in
32-bit wasm (was 2272²), less when other objects are baked in the same
call. Builds without the `bake` cargo feature answer
`unsupported_op`.

### bake_normal

The high-to-low bake: a normal map of detailed `source` objects (a
sculpt, a dense scan, a boolean-heavy model) on `object`'s UV set `uv`, so
a light model looks detailed. From every texel a ray starts `extrusion`
outside the object (default 1% of its bounding-box diagonal: raise it until
the source fits inside that cage) and runs inward along the object's
normal; the first source surface it hits within `max_distance` (0 =
unlimited) gives the normal stored. `space`: `tangent` (default:
MikkTSpace as glTF, Blender and game engines read it, green up) or
`object`. `samples` (default 1) spreads that many rays over each texel to
smooth edges. A texel whose rays miss keeps the object's own normal and is
counted in `misses` (a warning when over 10%). `height_image` also stores a
16-bit height map: 0.5 on the object's surface, `0.5 ± h / (2 ·
height_range)` for source surfaces `h` outside / inside it (`height_range`
default: the largest height found, reported); both maps are encoded and
checked against the image limits before either is stored, so a refusal
stores neither. Use the normal map as
`set_material`'s `normal_texture`. Like `bake_ao`: `image` default
`<object>_normal`, `size` / `width` / `height`, `margin`, `normals`,
`bit_depth`, `apply_modifiers`; not an undo step.

```json
{"op":"bake_normal","object":"box","source":["plank"],"size":256,"extrusion":0.1,"height_image":"box_height"}
```

Result: `{"op":"bake_normal","image":{"name":"box_normal","mime":"image/png","width":256,"height":256,...},"bake":{"map":"normal","width":256,"height":256,"samples":1,"baked_texels":38000,"margin_texels":9100,"coverage":0.58,"occluder_triangles":12,"misses":30000,"height_image":"box_height","height_range":0.4},...}`

Errors: `unknown_object` (the object or a source); `invalid_argument`
(field `source`) empty or naming the object itself; (`extrusion`,
`max_distance`) negative; (`samples`) outside 1..=256; (`height_image`)
empty or the normal map's own name; (`height_range`) not > 0; and the
`bake_ao` errors for `uv`, `size`, `margin`, `bit_depth`, `image`.

### bake_curvature / bake_thickness

Mask maps for texturing (edge wear, dirt, subsurface), baked into
`object`'s UV set `uv` like `bake_ao` (same `image` default
`<object>_curvature` / `<object>_thickness`, `size` / `width` /
`height`, `margin`, `bit_depth`, `apply_modifiers`; not undo steps).

`bake_curvature` stores the mesh's mean curvature, computed per vertex
(cotangent Laplacian on the welded mesh) and interpolated: `mode`
`signed` (default) maps it to `0.5 + H · scale` (0.5 flat, lighter
convex, darker concave, like Blender's Pointiness), `convexity` keeps
the convex side and `cavity` the concave side (black elsewhere). `scale`
0 (default) picks one so the 99th percentile fills the range; the result
reports the scale used. Curvature follows the mesh's own resolution: bake
from a well-tessellated mesh.

`bake_thickness` sends `samples` (default 64) cosine-weighted rays into
the object from every texel and stores the mean distance to the far side,
capped at `distance` (default 1), over `distance`: 1 = at least that thick
(or open), towards 0 = thin. `seed`, `normals` as in `bake_ao`.

```json
{"op":"bake_curvature","object":"box","size":256,"mode":"convexity"}
```

```json
{"op":"bake_thickness","object":"box","size":256,"samples":16,"distance":0.5}
```

Result: `{"op":"bake_curvature","image":{"name":"box_curvature",...},"bake":{"map":"curvature","width":256,"height":256,"samples":1,"baked_texels":38000,"margin_texels":9100,"coverage":0.58,"occluder_triangles":12,"scale":0.21},...}`

Errors: `invalid_argument` (field `scale`) negative; (`distance`) not
> 0; and the `bake_ao` errors for `uv`, `size`, `samples`, `margin`,
`bit_depth`, `image`.

### bake_lightmap

Bakes lightmaps for a whole scene: the diffuse light each surface
receives, direct from the `lights` plus `bounces` (default 3) indirect
bounces off every other surface, into each object's lightmap UV set `uv`
(default 1: run `uv_lightmap` first). Stored as `<object>_lightmap`
images (16-bit PNG by default), one per baked object (`objects`, default
all; every object still casts shadows and bounces light). The value is
irradiance / π in linear RGB without the surface's own colour (as
Blender's Diffuse bake with Color off): multiply by the base colour when
shading. Surfaces bounce light in their material's base colour (0.8 grey
without a material); emissive materials (`emissive` × `emissive_strength`)
are lights too. Lights use Blender's units: `{"type":"sun","direction":
[x,y,z],"strength":3}` (irradiance in W/m² facing it, `direction` is where
the light travels) and `{"type":"point","position":[x,y,z],"power":100}`
(watts). `samples` (default 64) points per texel (spread over its area, each with direct light and one indirect path), `size` (default 512)
texels per side per object, `margin` (default 4). PNGs clip above 1:
`exposure` scales before writing, and the result's `max_value` reports
the brightest texel. The same `seed` gives the same images on every run and thread count of
the same build; between platforms (x86-64, wasm32, ARM) the last bits can
differ.
`denoise` (0..=8 passes, default 0 = off) runs the same edge-aware filter
as `bake_ao`'s over each lightmap, with the same correction (local, per
channel, at most 2x; the same sparse-firefly limit): on the bench room
the mean lightmap value stays within 0.1% at 4, 8, 16 and 32 samples
(before the correction it dropped by 4.3%, 2.3%, 1.1% and 0.5%, where
the filter rejected fireflies near lights). `lights` takes at most 64 lights.

```json
[{"op":"uv_lightmap","object":"box"},{"op":"bake_lightmap","objects":["box"],"lights":[{"type":"sun","direction":[0.3,0.5,-1],"strength":3},{"type":"point","position":[0,0,3],"power":200}],"size":64,"samples":8,"bounces":2}]
```

Result: `{"op":"bake_lightmap","image":{"name":"box_lightmap",...},"lightmap":{"images":["box_lightmap"],"objects":["box"],"size":64,"samples":8,"bounces":2,"scene_triangles":2400,"max_value":1.12},...}`

Errors: `unknown_object`; `invalid_argument` (field `uv`) when a baked
object has no such UV set; (`lights[i]`) a sun without a direction, a
negative strength or power, a non-finite position or colour; (`size`,
`samples`, `bounces`, `denoise`, `margin`, `exposure`, `bit_depth`) out of range,
or size² × samples × bounces × objects over 2^34.

### create_skeleton / auto_weights / transfer_weights

Rigging: rig a model inside the session, and re-rig it after editing it. A
**skeleton** is a named list of joints; objects bound to one carry skin
weights, and `export_glb` writes them as a glTF skin (three.js, Godot,
Unity and Blender read it). `import_gltf` of a rigged `.glb` keeps its
skeleton, named like the import (`name`, else `skeleton`, made unique);
`query` lists skeletons with their joint counts.

`create_skeleton` makes one from joints `{name, parent?, head, tail?}`,
parents first. `head` is where the joint sits; a joint with children ends
at the child it points to, and a joint without children ends at its
`tail` (a `<name>_end` tip joint is added there; tips never take weight).
Binds have no rotation. Joints named like helpers (`root`, `ik_*`,
`socket_*`) take no weight: the result warns.

```json
{"op":"create_skeleton","name":"leg_rig","joints":[{"name":"thigh","head":[0,1,0]},{"name":"shin","parent":"thigh","head":[0,0.5,0],"tail":[0,0,0]}]}
```

Result: `"skeleton":{"name":"leg_rig","joints":3,"tips":["shin_end"]}`.
A bone of zero length (a `tail` at its own `head`, or a child at its
parent's `head`) is an error. A joint named like a tip marker (a name
ending in `end`, such as `legend`, or a hand finger 4 such as
`LeftHandIndex4`) takes no weight, and the result warns.

`auto_weights` solves bone-heat weights for `objects` together (a body
and its separate parts) against a skeleton: `skeleton` names one in the
session, or inline `joints` make a new one, which `skeleton` names
(default: `skeleton`, made unique). Without either, the session's only skeleton is
used. The objects are bound to the skeleton and earlier weights are
replaced, so run it again after editing (new vertices from `extrude`,
`subdivide` and the like start without weights). Up to 4 influences per
vertex, summing to 1.

With several objects (or one object of several pieces), each piece is
sorted first. Large pieces and pieces that enclose a joint of their own
(hands, a head, trousers around the legs) are solved as the body; a joint
on another piece's surface (a wrist at a sleeve's end cap) belongs to the
piece it sits inside. Those pieces get the same weights as when weighted
alone, unless one hides a bone from another. Small pieces that enclose no
joint (shoes, a collar, buttons) copy the weights of the body surface
nearest them, so they move with it; weighted alone, such a piece is its
own body. A mirror-built figure weights symmetrically.

Each joint's weight stays near its bone: it fades out along the surface
within about one limb radius of the joint's own region, and a joint
gives no weight where its bone cannot be seen through the body (no arm
weight on the torso below the armpit, none from one finger on the next).
Options: `profile` (`default`; `correctives_runtime` for runtimes that
apply pose-driven corrective shapes; `hlab` for the pre-0.4 default,
tuned to MakeHuman's weights, with the hip crease, clavicle and
face passes and no reach cap) and `shoulder_style` (`heat`, or
`correctives`). It is one undo
step (with the skeleton it made). Builds without the `weights` cargo
feature answer `unsupported_op`.

```json
[
  {"op":"create_primitive","kind":"cylinder","name":"arm","radius":0.2,"height":2,"segments":12,"center":[0,1,0]},
  {"op":"loop_cut","object":"arm","select":{"edges":"vertical"},"cuts":7},
  {"op":"create_skeleton","name":"arm_rig","joints":[{"name":"upper","head":[0,0,0]},{"name":"lower","parent":"upper","head":[0,1,0],"tail":[0,2,0]}]},
  {"op":"auto_weights","objects":["arm"],"skeleton":"arm_rig"}
]
```

Brief result line:
`{"op":"auto_weights","object":"arm","ok":true,"skin":{"skeleton":"arm_rig","objects":1,"vertices":108,"weighted":108,"unweighted":0,"max_influences":2,"joints":3,"joints_used":2}}`.
`unweighted` is 0, or a warning says how many vertices will not move. A
full reply adds `skin.detail`: `dominant` (per joint, the vertices whose
largest weight is on it), `objects` (`name`, `vertices`) and
`fallback_used`.

Inline joints, for a quick rig of a new prop (a bending pole):

```json
[
  {"op":"create_primitive","kind":"cylinder","name":"pole","radius":0.05,"height":2,"segments":8,"center":[2,1,0]},
  {"op":"loop_cut","object":"pole","select":{"edges":"vertical"},"cuts":5},
  {"op":"auto_weights","objects":["pole"],"skeleton":"pole_rig","joints":[{"name":"base","head":[2,0,0]},{"name":"top","parent":"base","head":[2,1,0],"tail":[2,2,0]}]}
]
```

`transfer_weights` copies weights from a skinned object (`from`, here
the arm weighted above) onto
`object` (a sleeve, a prop held in a hand, an edited copy) by the closest
source surface, filling the rest by inpainting, and binds it to the same
skeleton. `exclude_joints` lists joint name prefixes the result must not
use (`hair_` on a shirt). Full replies add `matched` and `inpainted`
vertex counts to `skin.detail.objects`.

```json
[
  {"op":"duplicate","object":"arm","name":"sleeve","scale":[1.1,1,1.1],"pivot":[0,1,0]},
  {"op":"transfer_weights","object":"sleeve","from":"arm"}
]
```

```json
{"op":"transfer_weights","object":"sleeve","from":"arm","exclude_joints":["lower"]}
```

Errors: `invalid_argument` with a hint: field `joints` (a parent listed
after its child, missing, or the joint itself; a repeated or empty name;
a zero-length bone; over 1024 joints), `skeleton` (no such
skeleton, a new skeleton's name already taken, several skeletons and none
named, over 1024 joints, or no joint that can take weight), `objects` (empty, repeated, or
an object without faces), `from` (not skinned, or the same object),
`exclude_joints` (a prefix that matches no joint; the hint lists them).
`budget_exceeded` (`"limit_kind":"weights"`) when live vertices x
deforming joints is over 67108864: decimate first, or use fewer joints.

### shrinkwrap / snap_to_surface / check_poke_through

Fitting one object onto another: a garment or hair onto a body, a part onto
a surface. The target is read as export writes it (its modifier stack
evaluated); the object's own vertices move. These commands never add
faces.

`shrinkwrap` moves the object's vertices onto `target`'s surface, plus
`offset` along the target's normal (negative goes inside), keeping the
topology. `mode`: `nearest` (default) takes each vertex's closest surface
point; `project` follows the vertex's own normal line, either way, to the
nearest hit (vertices whose line misses stay, counted as `missed`).
`select` (a selector, see `select`) wraps only those faces' vertices;
without it the whole object wraps (the current selection is not used).
`smooth` (0 to 100 passes) then evens out vertices the wrap bunched up:
each pass moves every wrapped interior vertex halfway to its neighbours'
mean and back onto the offset surface (border vertices of an open object
stay put). The offset follows smooth normals (faces meeting at more than 60
degrees keep their own), so a shell over a body is smooth and one over a box
keeps flat sides; a vertex whose closest point is on an edge or corner of the
target is offset along the direction from that point towards it, so the
shell rounds the target's creases instead of bunching vertices on them or
leaving gaps. Give the tube enough
rings (`loop_cut`) to follow the body between them.

```json
[
  {"op":"create_primitive","kind":"capsule","name":"doll","radius":0.15,"height":0.8,"segments":24,"rings":6,"center":[5,0.4,0]},
  {"op":"create_primitive","kind":"cylinder","name":"jacket","radius":0.12,"height":0.3,"segments":24,"capped":false,"center":[5,0.4,0]},
  {"op":"loop_cut","object":"jacket","select":{"edges":"vertical"},"cuts":5},
  {"op":"shrinkwrap","object":"jacket","target":"doll","offset":0.01,"smooth":2},
  {"op":"check_poke_through","object":"jacket","against":"doll","clearance":0.009}
]
```

Brief result lines:
`{"op":"shrinkwrap","object":"jacket","ok":true,"fit":{"target":"doll","moved":168,"max_displacement":0.040004,"flipped":0}}` and
`{"op":"check_poke_through","object":"jacket","ok":true,"poke_through":{"against":"doll","clean":true,"vertices":168,"inside":0,"max_depth":0,"crossings":0}}`.
`fit` says how many vertices `moved`, the largest move
(`max_displacement`), and how many faces turned over (`flipped`, with up to
8 ids in `flipped_faces` and a warning): a fold where the wrap pulled a
face inside out. `degenerate` (faces left with zero area) and
`self_intersections` (face pairs of the object the wrap made cross) appear,
with a warning, when they are not 0. Fix it with `smooth`, a larger `offset`, or by wrapping
only the part near the body with `select`.

`snap_to_surface` places a whole part: it moves the object so its `anchor`
lands on the closest point of `target`'s surface (plus `offset` along the
normal). `anchor`: `min_y` (default: the centre of the bounding box's
bottom, where a part stands), `center`, `origin` (the world origin, for
parts modelled around it) or a point `[x, y, z]`. `align_normal` also
turns the object about the anchor so its `axis` (default `y`) points along
the surface normal: a hair clump grows out of the scalp, a button lies
flat on a coat. Result: `snap` `{target, point, normal, translate,
rotation_deg}`; for the clump below, brief:
`"snap":{"target":"doll","point":[5.1358,0.67386,0.052687],"normal":[0.91627,0.1848,0.35537],"translate":[-0.11422,-0.016138,-0.047313],"rotation_deg":79.35}`.

```json
[
  {"op":"create_primitive","kind":"cone","name":"clump","radius":0.03,"height":0.12,"segments":8,"center":[5.25,0.75,0.1]},
  {"op":"snap_to_surface","object":"clump","target":"doll","anchor":"min_y","align_normal":true}
]
```

`check_poke_through` reports where `object` (a garment) and `against` (a
body, closed) pass through each other, and changes nothing (no undo step).
Two measures:

* `inside`: garment vertices inside the body, or closer to its surface
  than `clearance` (default 0; pass the `offset` you wrapped with, a little
  less). Inside/outside is decided by the body's surface orientation, so
  the body must be closed (a warning says when it is not). `samples` lists
  the deepest `limit` (default 5, at most 64) as `{vertex, position,
  depth}`, deepest first; `depth` is how far past the allowed surface the
  vertex is, and `max_depth` the largest.
* `crossings`: garment triangles that pass through body triangles (skin
  poking out between garment vertices shows here even when every garment
  vertex is outside). `crossing_points` lists up to `limit` places where
  they cross, spread over all of them. Touching surfaces do not count.
  The count stops after 20 million triangle-pair tests (a huge garment, or
  one large triangle over a dense body): then `"complete":false` and a
  warning say `crossings` is a lower bound.

The garment is read as its own mesh (its cage, so `samples` ids are its
vertex ids), the body as export writes it (modifiers applied).

`clean` is true when both are 0. To fix a dirty fit, `shrinkwrap` again
with a larger `offset` (or `select` the region around the samples), or add
rings so the garment follows the body more closely.

```json
{"op":"check_poke_through","object":"jacket","against":"doll","clearance":0.009,"limit":3}
```

Errors: `invalid_argument` with a hint: `target` / `against` (the object
itself, or an object without faces), `offset` (not finite), `smooth` (over
100), `clearance` (negative), `limit` (outside 1..64); `parse` for an
unknown `mode`, `anchor` or `axis`.

### place / align / check_contacts

Putting parts on other parts, and a check that fails a build with floating
parts. Geometry is read as export writes it (modifier stacks evaluated);
the moved objects' own vertices move. None of these add faces.

`place` drops `object` along `direction` (default `[0,-1,0]`, straight
down) until it rests on `on` (one object or a list: `["bank_l","bank_r"]`).
`contact`:

* `full` (default): the object's base reaches the lowest surface under its
  whole footprint, so no corner floats; where the ground rises, it goes into
  the object (`embed_max` says how deep). For buildings on terrain, props on
  floors, rails on a deck. Exact on triangle meshes: the footprint's
  corners, the surface's vertices inside it and every surface edge crossing
  its outline are measured.
* `first`: stops at the first touch, like a lid set down, or a deck across
  two banks of different height (with `full` a span over a valley would
  drop into it).

`sink` (default 0) then pushes it that much further in: houses on terrain
want a few centimetres so no gap shows at the walls. A negative sink
leaves a gap of that size (a warning says so; `check_contacts` then sees
the part floating unless the gap is within its tolerance).

`full` measures under the footprint's outline (the convex hull of the
base): a table's legs over a dip go down to the dip, so the high side
buries them. When the ground under the footprint rises more than half the
object's height, a warning says so and suggests `"contact":"first"`.
`at` `[x, z]` first moves the centre of `object`'s box there (vertical
directions only). `align_normal` tilts it so its up side follows the
surface under its footprint (a rock on a slope). `with` lists objects moved
(and tilted) the same way: rails riding on their deck.

`snap_to_surface` is the other way to put one part on another: it moves one
anchor point to the *closest* surface point, in any direction (a button on
a curved chest); `place` rests a whole footprint along a direction.

```json
[
  {"op":"create_primitive","kind":"grid","name":"hill","nx":8,"ny":8,"size_x":20,"size_y":20},
  {"op":"transform","object":"hill","target":"object","rotate_deg":[-90,0,0]},
  {"op":"displace","object":"hill","noise":{"seed":3,"amplitude":0.4,"frequency":0.2}},
  {"op":"create_primitive","kind":"cube","name":"cottage","size":[3,2.5,3],"center":[-5,6,-5]},
  {"op":"place","object":"cottage","on":"hill","sink":0.05}
]
```

Result `placement`: `on`, `moved` (the translation), `gap_closed` (how far
it moved to reach the surface, before `sink`; positive: it floated that
high), `sink`, `contact_points` (up to 4: where the base meets the lowest
ground, or the first touch), `embed_max` (`full`: how deep the highest
ground under the footprint goes into it, the sink included), `missed`
(`full`: footprint corners with nothing under them: an overhang, also a
warning) and `rotation_deg` (`align_normal`).

`align` moves `object` (and `with`) along one `axis` so its box's `mode`
side (`min`, `center` (default), `max`) lines up with `to`'s `target_mode`
side (default: the same as `mode`), plus `offset`:

```json
[
  {"op":"create_primitive","kind":"cube","name":"toybox","size":1,"center":[8,0.5,0]},
  {"op":"create_primitive","kind":"cube","name":"toybox_lid","size":[1.1,0.1,1.1],"center":[9,3,1]},
  {"op":"align","object":"toybox_lid","to":"toybox","axis":"y","mode":"min","target_mode":"max"},
  {"op":"align","object":"toybox_lid","to":"toybox","axis":"x"},
  {"op":"align","object":"toybox_lid","to":"toybox","axis":"z"}
]
```

`check_contacts` is the lint that ends a build. It changes nothing (no undo
step). `objects` (default `"*"`, every object; the ground is always
added), `ground` (the terrain object; default the plane y = 0), `tolerance` (default 0.002: surfaces
closer than this touch). Every pair whose boxes come within the tolerance
is one of:

* `contact`: the surfaces are within `tolerance` (a part sunk less than that
  into another counts too);
* `intersecting`: the surfaces cross, or one is inside the other by more
  than the tolerance. Containment needs a **closed** container: an open
  mesh (a terrain sheet, a tube without caps) cannot hold anything
  "inside", so a part within an open mesh's box counts as a gap, with a
  warning;
* `gap`: near boxes, but `distance` apart.

Contact pairs also carry `support` (vertices of either object within the
tolerance of the other; 1 when an edge rests across an edge) and `spread`
(how far apart those points are: 0 for a single point, about the base's
diagonal for a box on a floor). An object floats when no chain of contacts
or intersections links it to the ground (an object whose lowest point is
within the tolerance of y = 0 and whose top is not buried below it, or the
`ground` object): a deck and its
rails hanging together above the banks all float. `floating` lists them:
`{object, gap, below, group, fix}`: how far its group must drop to touch
`below`, the group's base (`group`, on the other members) and, on the base,
a `fix`: a `place` command (with `with` for the group), or `transform`s
down to y = 0.

`require` `{"floating":0}` (or any count, and `"intersecting":n`, where
pairs with the ground do not count) makes the command fail with
`check_failed` when more are found. Put it last in a build batch. CLI
(`meshforge apply`): nothing lands, the session stays as it was until the
check passes. Runtime (`meshforge.js`): the build stays (the reply says
`rolled_back: false`): `s.undo()` it, or run the fixes and check again.
`"min_support": s` (world units, e.g. 0.05) also requires each contact
that holds a part up to spread at least `s` (see `spread` below), so a
part balanced on a single vertex or a sliver floats; intersecting pairs
always hold. An entry of `floating` then names the parts it touches too thinly
in `weak`: the first 100, and `and N more` as the last if there are more.

```json
{"op":"check_contacts","objects":["cottage"],"ground":"hill","require":{"floating":0}}
```

A floating rail fails like this:
`{"code":"check_failed","reason":"1 floating object (allowed 0)","failures":[{"object":"rail_left","problem":"floating","detail":"rail_left floats 0.04 above deck: place it on deck","fix":{"op":"place","object":"rail_left","on":"deck"}}],"message":"check_contacts failed: 1 floating object (allowed 0): rail_left floats 0.04 above deck: place it on deck",...}`.
Run the `fix`, then check again. `failures` lists at most 100; if there are
more, those with a `fix` come first, `failures_total` says how many there are
and the hint that the list is cut.
Result `contacts`: `objects`, `ground`,
`tolerance`, the pair counts `contact`, `intersecting`, `gap`, `floating`,
and in full replies `pairs` (`{a, b, kind, distance, support, spread}`,
the first `limit`, default 64).

Errors: `invalid_argument` with a hint: `on` (the object itself, `"*"`,
an object without faces), `at` (nothing of `on` under the object:
`valid_range` gives the surface's extent; or `at` with a sideways
`direction`), `direction` (zero), `sink` /
`offset` (not finite), `with` (the object or a target), `to` (the object
itself), `tolerance` (negative), `limit` (outside 1..1024).
### pose

Bends a skinned object so you can see the rig work. `rotations` maps
joint names to `[rx, ry, rz]`: Euler angles applied about X, then Y, then
Z, in the joint's own bind frame (for `create_skeleton` joints, whose binds
have no rotation, that is the world axes), about the joint, on top of its
bind pose; children follow. Degrees by default (`"degrees":false`:
radians). Joints not named stay in bind pose. Give `object` for one
object, or `"skeleton":"rig"` instead to pose every object bound to that
skeleton (a body and its clothes) in one undo step; the result's
`pose.objects` lists them.

The pose is stored on the object and is non-destructive: the object's
mesh (the bind pose, which edits and selectors act on) and its weights
do not change. Selectors and edits always use the bind pose, so
`faces_facing`, `in_box`, ids and directions refer to the rest shape, not
the bent one. The preview (CLI `preview`, the browser runtime's buffers),
`query`'s `pose` (with `include` `bbox`), `export_glb`'s `pose_clip` and
`export_stl`'s `posed` show it; everything else (`bbox`, `volume`, the
objects summary, which adds `"posed":true`) stays the bind pose, as plain
`export_glb` writes it.
The posed mesh is linear blend skinning of the evaluated stack
(`p' = sum w_j * posed_j * bind_j^-1 * p`), the same on every run and
thread count of the same build; between platforms (x86-64, wasm32, ARM)
the last bits can differ. A pose is one undo step, it survives edits (it
applies to the edited mesh), and
`"reset":true` returns to the bind pose exactly. `"merge":true` keeps the
joints already posed and sets only the ones given; otherwise the
rotations replace the whole pose. `join` keeps the pose when every part
has the same one (else it warns and the result is in bind pose);
`auto_weights` / `transfer_weights` onto another skeleton clear it, with a
warning.

Bending the arm weighted above at its elbow:

```json
{"op":"pose","object":"arm","rotations":{"lower":[60,0,0]}}
```

Result: `"pose":{"skeleton":"arm_rig","rotations":{"lower":[60,0,0]},"bbox":{...},"bind_bbox":{...},"max_offset":1.02,"volume":0.24,"closed":true}`:
`bbox` is the posed box, `bind_bbox` the rest pose's, `max_offset` the
farthest any vertex moved (0 means the pose moved nothing), and `volume`
/ `closed` the posed mesh's.

```json
{"op":"pose","object":"arm","rotations":{"upper":[0,0,15]},"merge":true}
```

```json
{"op":"export_glb","objects":["arm"],"pose_clip":true,"path":"out/arm_posed.glb"}
```

```json
{"op":"pose","skeleton":"arm_rig","rotations":{"lower":[30,0,0]}}
```

```json
{"op":"pose","skeleton":"arm_rig","reset":true}
```

Warnings: a posed joint that moves no vertex (no weight on it or below
it: tips and helpers; rotate the parent), other objects bound to the
same skeleton that are not in the same pose (pose a body's clothes too,
or pose by `skeleton`), and a pose that cannot show because a modifier
dropped the skin weights (also in `query`).
Errors: `invalid_argument` with a hint: field `object` (not skinned: run
`auto_weights` first; or neither `object` nor `skeleton`), `skeleton`
(both given, no such skeleton, or nothing bound to it), `rotations` (a joint the skeleton does not have:
the hint lists the joints and the nearest names; no joints given; a
non-finite angle), `reset` (with rotations or merge).

### weights_normalize / weights_limit / weights_clean / weights_adjust / weights_mirror / weights_smooth

(since 0.6.0; `weights_adjust` and `weights_mirror` since 0.8.0) Weight editing: Blender's vertex-group tools for a skinned object's
weights (after `auto_weights`, `transfer_weights`, an import, or weights
assigned by hand). A **group** is a joint of the object's skeleton (its
skin weights: at most 8 joints per vertex) or a weight layer
(`vertex_group_add`, below). Each command acts on every vertex, or on the
vertices `select` picks (a selector, as `select` takes; faces pick their
vertices; the current selection is not used), is one undo step, and
returns `weights`: `vertices` (chosen), `changed`, `removed` and `added`
(influences), `skipped` and `capped` when not 0, and for the whole object
afterwards `max_influences`, `unnormalized` (weighted vertices whose
weights do not sum to 1 within 1e-4) and `unweighted`. Results are the
same on every run and thread count of the same build; between platforms
(x86-64, wasm32, ARM) the last bits can differ.

- `weights_normalize`: scales each vertex's weights to sum to 1 (Normalize
  All). `lock` joints keep their weight and the others share what is
  left; a vertex with no unlocked weight, or whose locked weights sum to
  more than 1, stays as it is (`skipped`, with a warning).
- `weights_limit`: keeps each vertex's `limit` largest influences (Limit
  Total; default 4, what glTF holds; ties keep the lower joint index),
  then scales them to sum to 1 (`"normalize":false` keeps them as they
  are, as Blender does).
- `weights_clean`: removes weights at or below `threshold` (Clean), from
  every joint or one `group` (a weight layer's values become 0).
  `keep_single` keeps each vertex's largest weight when all would go;
  `normalize` scales what is left to sum to 1. Vertices left with no
  weight do not follow the skeleton: the result warns.
- `weights_adjust`: Levels, Invert and Quantize, in that order: `(weight +
  offset) x gain` clamped to 0..1, `1 - weight` with `invert`, rounding to
  `steps` equal steps. Without `group` it changes the weights each vertex
  has; with a joint as `group`, a vertex without it counts as 0 (inverting
  fills it), except where 8 other joints leave no place (`skipped`).
  `invert` needs a `group`.
- `weights_mirror`: each vertex takes the weights of the vertex at its
  mirrored position across the scene's plane `axis` = 0 (within `tolerance`), left joints
  becoming right ones by name (`arm_l` / `arm_r`, `hand.L`, `LeftArm`). The
  two sides swap; `from` (`positive` or `negative`) copies that side to the
  other instead and makes the vertices on the plane symmetric. Vertices
  without a partner stay (`unmatched`, warned). `group` mirrors one weight
  layer; joints are always mirrored together.
- `weights_smooth`: each of `repeat` passes sets every chosen vertex's
  weight to `(1 - factor) x its own + factor x the mean of its edge
  neighbours'` (a neighbour without the joint counts 0), all vertices
  from the previous pass. Every joint, or one `group` (the other joints
  stay). Neighbours outside `select` are read, not changed. Smoothing
  every joint keeps a vertex's sum at 1 only where its neighbours sum to 1
  too; smoothing one group changes the sums (run `weights_normalize`
  after, locking that group to keep it). Every joint: a vertex that
  gathers more than 8 joints keeps its 8 largest, scaled to keep its sum.
  One group: it does not enter a vertex that already holds 8 other joints
  (that vertex stays). `capped` counts what the last pass dropped
  (warned).

```json
{"op":"weights_smooth","object":"arm","factor":0.5,"repeat":3}
```

```json
{"op":"weights_limit","object":"arm","limit":2}
```

```json
{"op":"weights_normalize","object":"arm","lock":["upper"]}
```

```json
{"op":"weights_clean","object":"arm","threshold":0.01,"keep_single":true}
```

```json
{"op":"weights_adjust","object":"arm","group":"lower","gain":1.2,"normalize":true}
```

```json
{"op":"weights_mirror","object":"arm","from":"positive"}
```

The arm has 108 vertices, so each result reads `"weights":{"vertices":108,"changed":...,"removed":...,"added":...,"max_influences":2,"unnormalized":0,"unweighted":0}`.

Errors: `invalid_argument` with a hint: `object` (not skinned: weight it
first; a hair object), `lock` (not a joint of the object's skeleton, with
the nearest names; a weight layer), `group` (no such group: the hint lists
the object's groups), `limit` (outside 1..=8), `threshold`, `factor`
(outside 0..=1), `repeat` (outside 1..=1000). Weight edits never add
faces; their work is linear in the vertices. Smooth's is vertices x
`repeat`: over 2^27 (134,217,728) it is `budget_exceeded` on `repeat`
(a `repeat` out of range is `invalid_argument` first, and `factor` 0 does
no passes). Every weight edit first merges a joint listed twice on a
vertex (from a glTF file with `JOINTS_0` = [3, 3, ..], say) into one
influence holding the sum, on every vertex of the object, not only the
chosen ones. On a weight layer, `weights_clean` ignores `keep_single` and
`normalize` (warned).

### vertex_group_add / vertex_group_rename / vertex_group_remove / vertex_group_assign / vertex_group_remove_from

(since 0.6.0) Vertex groups by hand. Every joint of the skeleton an object is bound to
is a group already: `vertex_group_assign` sets its weight on vertices
(`weight`, default 1; `mode` `replace` (default), `add`, at most 1, or
`subtract`, where 0 takes the vertex out of the group). With `skeleton`,
an object that is not skinned yet is bound to that skeleton first, so a
prop can be rigged to one joint without bone heat (when `select` picks no
vertex, nothing is bound, and the result says so). When a layer and a
joint share a name (a layer made before the object was bound), the layer
is the group until it is removed. Other weights are not
rescaled: `weights_normalize` does that (the result warns while weights
do not sum to 1). A vertex already holding 8 joints gives up its smallest
weight when the new one is larger (`capped`), else keeps its weights
(`skipped`); both are warned about.

`vertex_group_add` makes a weight layer: a group no joint deforms, every
weight 0, for masks (hair masks read it as `vertex_group`). Assign, clean,
smooth and remove_from work on it too; normalize and limit leave it
alone. `vertex_group_rename` renames a weight layer (a joint's group is
named by its joint, for every object bound to the skeleton, so renaming
one is refused). `vertex_group_remove` removes a weight layer, or a
joint's weights from the object (the joint stays in the skeleton).
`vertex_group_remove_from` takes the chosen vertices out of `group`, or
out of every joint with `"all":true`.

```json
{"op":"vertex_group_assign","object":"sleeve","group":"lower","weight":0.5,"select":{"in_box":{"min":[-1,1.2,-1],"max":[1,3,1]},"domain":"vertices"}}
```

```json
{"op":"vertex_group_remove_from","object":"sleeve","group":"lower","select":{"in_box":{"min":[-1,1.2,-1],"max":[1,3,1]},"domain":"vertices"}}
```

```json
[
  {"op":"create_primitive","kind":"cube","name":"bracelet","size":0.1,"center":[0,1.5,0.25]},
  {"op":"vertex_group_assign","object":"bracelet","group":"lower","skeleton":"arm_rig"}
]
```

```json
[
  {"op":"vertex_group_add","object":"arm","group":"sleeve_mask"},
  {"op":"vertex_group_assign","object":"arm","group":"sleeve_mask","weight":0.8,"select":{"in_box":{"min":[-1,0,-1],"max":[1,0.6,1]},"domain":"vertices"}},
  {"op":"weights_smooth","object":"arm","group":"sleeve_mask","repeat":2}
]
```

```json
{"op":"vertex_group_rename","object":"arm","group":"sleeve_mask","to":"cuff"}
```

```json
{"op":"vertex_group_remove","object":"arm","group":"cuff"}
```

Result (bracelet): `"weights":{"group":"lower","kind":"joint","vertices":8,"changed":8,"removed":0,"added":8,"max_influences":1,"unnormalized":0,"unweighted":0}`.

Errors: `invalid_argument` with a hint: `group` (no such group, with the
nearest names; a new name that is empty, over 128 bytes, starts with
`shape_key:`, or is a vertex layer or joint already; renaming a joint;
neither or both of `group` and `all`; on an object with no skeleton and no
such layer: pass `skeleton`), `to` (taken), `skeleton` (no such skeleton,
or the object is bound to another one), `weight` (outside 0..=1).

### shape_key_add / shape_key_set / shape_key_apply / shape_key_remove / shape_key_mirror

(since 0.6.0) Shape keys (morph targets, blend shapes) store other shapes of an object's
vertices as offsets from its mesh (the basis). The preview, `query`,
`pose` and export show the blend: basis + each key's value x (key - its
`relative_to` key, default the basis), before the modifier stack. Keys are
vertex layers, so they follow edits: `subdivide` interpolates them,
`transform`, `place` / `align` with surface alignment and
`snap_to_surface` with `align_normal` turn and scale the offsets of the
vertices they rotate or scale, `mirror` reflects them on the mirrored half
(welded seam vertices keep no offset across the plane), `duplicate` copies
the keys, and `join` merges keys by name (parts without a key get zero
offsets; a key whose value, `relative_to`, mute or slider differs from the
same-named key of an earlier part is renamed, e.g. `smile.001`, with a
warning, so no part changes shape). An object holds at most 256 keys, and
`shape_key_add`, `shape_key_mirror` and `join` fail with `budget_exceeded`
(`"limit_kind":"shape_keys"`) when vertex slots x keys would pass
67108864; `import_gltf` refuses such a mesh too.

```json
{"op":"create_primitive","kind":"uv_sphere","name":"puppet","segments":16,"rings":8}
```

```json
{"op":"duplicate","object":"puppet","name":"puppet_smile","scale":[1.2,0.9,1]}
```

```json
{"op":"shape_key_add","object":"puppet","name":"smile","from_object":"puppet_smile","value":1}
```

`shape_key_add` copies the basis (`"from":"basis"`, offsets 0, the default),
the current blend (`"from":"mix"`), or another object's positions
(`from_object`: an object with the same vertices, such as an edited
`duplicate`). `value` is clamped to `slider_min`..`slider_max` (default
0..1, limits -10..10). `shape_key_set` changes `value`, `relative_to` (""
for the basis), the slider, `mute` or the name (`rename`); a relative
cycle is refused (field `relative_to`).

```json
{"op":"shape_key_set","object":"puppet","name":"smile","value":0.5}
```

```json
{"op":"shape_key_add","object":"puppet","name":"blink"}
```

```json
{"op":"shape_key_apply","object":"puppet","name":"blink"}
```

`shape_key_apply` without `name` bakes the current blend into the mesh and
removes every key; with `name` it adds that key's change at value 1 to the
basis and removes it. `shape_key_remove` removes `name` or every key
(`"all":true`) and leaves the basis as it is. `shape_key_mirror` mirrors a
key across the plane `axis` = 0 (default x): each vertex takes the offset
of the vertex at its mirrored position (within `tolerance`, an absolute
distance in scene units, not scaled by the object's size; default
0.0001), the axis component negated, so a left smile becomes a right one;
`new_name` writes it as a new key. Vertices without a partner keep their
offset (counted as `unmatched`, with a warning).

```json
{"op":"shape_key_mirror","object":"puppet","name":"smile","new_name":"smile_right"}
```

```json
{"op":"shape_key_remove","object":"puppet","name":"smile_right"}
```

Result: `shape_keys` `{keys: [{name, value, relative_to, slider, mute,
max_offset, moved_vertices}], blend_max_offset}` (plus `mirrored` and
`unmatched` from `shape_key_mirror`). Each command is one undo step.
Hair objects have no shape keys.

### keyframe / sample_action / delete_action

(since 0.6.0) An action is a named clip of channels, each one property keyed over time:
a joint's `translation`, `rotation` (quaternion) or `scale`, an object's
transform, or a shape key's weight. `keyframe` keys them at `time`
seconds (or `frame` / the action's `fps`, default 24) and makes the
action on first use.

```json
{"op":"keyframe","action":"wave","skeleton":"arm_rig","frame":0,"joints":{"lower":{"euler":[0,0,0]}}}
```

```json
{"op":"keyframe","action":"wave","skeleton":"arm_rig","frame":12,"joints":{"lower":{"euler":[45,0,0]}}}
```

```json
{"op":"keyframe","action":"nod","object":"puppet","time":0.5,"shape_keys":{"smile":1},"transform":{"translation":[0,0.1,0]}}
```

Joint keys are in pose space, as `pose` uses them: in the joint's bind
frame, on top of its bind (identity = bind pose). Each joint entry and
`transform` take `translation`, `rotation` (`[x, y, z, w]`) or `euler`
(degrees, X then Y then Z) and `scale`; parts left out are not keyed.
`object` keys its shape keys and transform, and its skeleton's joints when
`skeleton` is not given.

Transform keys are on top of the mesh, in the object's own frame: they turn
it about its origin (`set_origin`) and along its axes, wherever it was placed
before the first key; identity is where it stands. The frame has the object's
scale too, so a `translation` counts in its units. With uneven scale, or a
mirror, it has only the origin and the axes, and a `translation` counts in
scene units. An object without a transform of its own (see "Scene graph";
a mesh nobody parented or gave a `set_transform` or `set_origin`) uses the
scene's: its keys turn it about 0, 0, 0. All transform keys of an object
share the frame of the first one. It moves with the object (`transform` with
target `object`, `set_transform`, `place`, with its parent, ...), but not
with a later `set_origin`; a key added where the two differ warns.
`interpolation` (`linear`, `step` or `cubic`, a smooth spline with
automatic tangents, glTF's CUBICSPLINE) applies to new channels; a key on
an existing channel with another one is refused. Rotations slerp the
short way. `"remove":true` deletes the named keys at that time
(`"joints":{"knee":{}}` all three parts, `"transform":{}` the transform).

`sample_action` evaluates the action at `time` (or `frame`): every skinned
object bound to an animated skeleton is posed (joints the action does not
key go to bind), shape-key values and object transforms are set. Before
the first key a channel holds its first value, after the last its last.
It is one undo step. `delete_action` removes an action.

```json
{"op":"sample_action","action":"wave","frame":6}
```

```json
{"op":"delete_action","action":"nod"}
```

Result: `action` `{name, fps, duration, channels, keys, targets, actions}`
(`time` and `posed` from `sample_action`; `actions` lists every action),
and `pose` for the first posed object. `query` without `object` lists
`actions`. Renaming an object or shape key moves its channels with it;
deleting an object deletes its channels (with a warning; undo restores them),
so a new object of the same name starts without keys.
`export_glb` writes actions as glTF animations, `import_gltf` reads them.

### constraint_add / constraint_set / constraint_remove / constraint_bake

(since 0.8.0) Rig constraints move joints by rule: a hand reaches a target (`ik`), a
turret follows a joint (`damped_track`), a door stops at its hinge
(`limit_rotation`). They are stored on the object with its pose and run on
top of it whenever it is shown, after its keys or `pose` rotations;
the mesh, the weights and the bind pose never change. `constraint_add`
puts one on `joint` of a skinned `object`, or of every object bound to
`skeleton` (a machine and its cover) in one undo step.

```json
{"op":"constraint_add","skeleton":"arm_rig","joint":"lower_end","constraint":{"type":"ik","target":[0,1.2,0.9],"chain_length":2,"pole":[0,1,-2]},"name":"reach"}
```

`constraint` holds `type`, `influence` (0 to 1, default 1), `mute`, and
the type's own keys (another key is an error):

| type | what it does | keys |
|---|---|---|
| `copy_location` | takes the target's position | `axes`, `invert`, `offset` (adds to its own), `space`, `target_space` |
| `copy_rotation` | takes the target's rotation | `axes`, `invert`, `mix` (`replace`, `add`, `before`, `after`), `space`, `target_space` |
| `copy_scale` | takes the target's scale | `axes`, `power`, `uniform`, `offset` (multiplies its own), `space`, `target_space` |
| `copy_transforms` | takes all three | `mix` (`replace`, `before`, `after`), `space`, `target_space` |
| `limit_location`, `limit_rotation`, `limit_scale` | keeps `x`, `y`, `z` within `[min, max]` (rotation: Euler degrees) | `x`, `y`, `z`, `space` |
| `damped_track` | turns `track_axis` to the target by the shortest way | `track_axis` (default `y`) |
| `track_to` | turns `track_axis` to the target with `up_axis` kept towards `up` | `track_axis`, `up_axis` (default `z`), `up` (default `[0,1,0]`) |
| `stretch_to` | turns `track_axis` to the target and stretches to reach it | `track_axis`, `rest_length` (default: the distance in bind pose), `bulge` (1 keeps the volume, 0 the width) |
| `child_of` | follows the target like a parent | `inverse` (`keep`: the joint stays where it is now; `none`), `use_location`, `use_rotation`, `use_scale` |
| `ik` | turns the `chain_length` joints above it (default 2, 0: up to the root) so that it reaches the target | `chain_length`, `pole` or `pole_object`, `pole_angle`, `limits`, `max_stretch`, `iterations`, `tolerance` |

**Targets.** `target` is a joint of the same skeleton or a world point
(`target_euler` gives the point a rotation); `target_object` is another
object: the centre of its box (an empty, camera or light: its origin), with
its own rotation and scale, carried by its keyed transform. It follows
`rename_object`; `delete_object` warns, and while the object is missing the
constraint does nothing (as it does once the object has lost all its
vertices). Hair and objects without vertices have no place to aim at and are
refused. A key on the target's parent does not carry it in
the session (as with `sample_action`).

**Spaces.** `world`; `pose` (the skeleton's, before the object's own
transform); `local` (relative to the bind pose under the posed parent:
zero when the joint is at rest). The default is `world`, and `local` for
`limit_rotation` and `limit_scale`. When a skinned object is moved with its
skeleton, joint targets, `child_of` and `rest_length` move and scale with
it; points and limits in `world` and `pose` space stay where they are.
A `child_of` object moved together with the rig (both under one parent, say)
moves the joint once. Keys are not merged like that: with the same motion
keyed on both the skinned object and its `child_of` target, the joint makes
it twice, so key only one of the two.

**Order.** A joint is solved after its parent, after the joints its
constraints aim at and after every chain that turns it; one joint's
constraints run in list order (`index` places one). Loops are refused with
the joints that make them, and so are two `ik` chains that share a joint.
The reply's `order` lists the constraints as they run.

**Inverse kinematics.** Put `ik` on the joint that should arrive (the
hand, not the forearm). Two joints without limits are solved in closed
form; longer or limited chains by damped least squares, starting from the
pose, at most `iterations` steps (default 100) or to `tolerance` (default
1e-5 of the chain's length). `pole` is a joint or point the chain bends
towards. `limits` gives Euler ranges in degrees, relative to bind, per
chain joint: `{"knee":{"x":[0,150],"y":[0,0],"z":[0,0]}}` is a hinge.
Without a `pole` a bent chain keeps bending in its own plane; a straight
one bends about the X axis of its first joint (the Y axis when the limb
runs along X), turned with the limb: two arms along +X and -X bend to
opposite sides. So give straight limbs a `pole` to choose the side; a
straight one added without it gets a warning. A target out of reach gives a
straight chain pointing at it, or, with `max_stretch` above 1, joints moved apart up to that factor;
a chain with limits comes as near as it finds within them. The reply has
the `distance` left.

A dog lifts a paw to an empty, which `set_transform` then moves
(`skeleton` takes its far version along; `keyframe` moves objects with a
mesh, so key a small cube instead of an empty):

```json
[
  {"op":"animal","name":"rex"},
  {"op":"add_empty","name":"goal","translate":[0.1,0.2,-0.2]},
  {"op":"constraint_add","skeleton":"rex_rig","joint":"ankle.L","constraint":{"type":"ik","target_object":"goal"}}
]
```

```json
{"op":"constraint_set","skeleton":"arm_rig","name":"reach","set":{"influence":0.8}}
```

`constraint_set` changes only the keys in `set` (the type stays), can
`rename` the constraint and move it to `index`.

glTF has no constraints, and `export_glb` warns while there are some.
`constraint_bake` samples the constrained joints from frame `start`
(default 0) to `end` (default: the last key of `from`) every `step`
frames and writes a plain action with linear joint keys; `from` is the
action they run on (without it, the pose now). Channels that stay at rest
are left out, `from`'s object and shape-key channels are copied, and
`"remove":true` takes the constraints off, so that sampling the new action
does not apply them twice.

```json
{"op":"constraint_bake","skeleton":"arm_rig","action":"wave_reach","from":"wave","remove":true}
```

```json
[
  {"op":"constraint_add","object":"arm","joint":"lower","constraint":{"type":"limit_rotation","x":[0,40]}},
  {"op":"constraint_remove","object":"arm","name":"limit_rotation_lower"}
]
```

Result: `constraints` `{skeleton, list: [{name, joint, constraint,
distance?, iterations?}], order, joints, objects?}`; `joints` has the
world positions now of the constrained joints and their chains. `query`
of an object lists its constraints too. `constraint_bake` returns
`action`. Joints under an unevenly scaled parent can be sheared, which no
action can store: the bake warns with the largest error. A bake of more
than 1,048,576 frames, 4,194,304 joint samples (frames x joints) or
67,108,864 units of work (frames x (joints + 4 x constraints + chain joints
x `iterations`, twice with `limits`), about 10 s) is refused with `budget_exceeded`
(`limit_kind` `bake`, field `end`).
Errors: `invalid_argument` on `constraint.<key>` (or `set.<key>`), with
the joints or keys that would work.

### cloth_simulate

`cloth_simulate` (since 0.5.0) simulates `object` as cloth falling under gravity onto
`colliders`, static or moving (`collider_motion`), with the `pin` vertices
held in place or carried by a moving collider (`pin_to`), and keeps the
final shape: vertices move, topology and ids stay, undo restores the old
shape. The cloth is the object's base mesh (its modifier stack is not
applied to it and stays as it is); colliders are used as they show:
evaluated, and posed if they have a `pose`.
It runs `frames` frames (default 120: 5 s at 24 fps) or, with `until_rest`
(the default), stops once the cloth is at rest (the root-mean-square speed
of its free vertices below 0.01 m/s for three frames in a row). Calling it
again continues from the shape it left.

Since 0.6.0: the presets `twill`, `twill_structured` and `felt`, stiff
shapes (`shape_*`, `solver_iterations`), `regions`, rest shapes
(`rest_from_pattern`, `rest_object`, `rest_bend`, `seam_bend_deg`,
`bend_model_from`), `target_object` and its settings, `union_colliders`,
`self_exclusion`, `untangle`, `check_crossings` and `worst_edges`.

The solver is extended position-based dynamics (XPBD, with many small
substeps): every edge resists stretching, every quad's two diagonals
resist shear, every pair of triangles sharing an edge resists bending. The
stiffness is physical, so a finer mesh of the same cloth hangs the same
way. Units are metres, kilograms and seconds, Y is up. `preset` picks a
fabric: `cotton`, `silk`, `denim`, `leather` and `rubber` are Blender's
cloth presets of those names and `wool` a fabric between Blender's Cotton
and Denim, each measured on Blender (a bending cantilever, a hanging strip,
an in-plane shear panel and a free fall) and matched in our units, so a
preset drapes like Blender's on a mesh of 1 cm edges (Blender's own cloth
gets stiffer as its mesh gets coarser; ours does not). The match holds at
the default 32 substeps (more substeps stiffen stretch and shear), with
known gaps: cotton, wool and leather stretch more than Blender's (by at
most 0.17 percentage points of strain) and leather shears more (1.3x); the tables are in
bench-blender/README.md, "Cloth presets". `jersey` is hand-picked, not
calibrated. A preset sets `density` (kg/m²), `stretch`,
`shear` (N/m), `bend` (N·m) and `damping` (1/s); any of those given
explicitly overrides it. Without a preset the solver's defaults apply
(density 0.15, stretch 5000, shear 500, bend 1e-5, damping 1) and the
result's `material` is `default`. `material` is the older name of
`preset` (give one of the two).
Each free vertex also stays within 110 % of its rest distance (along the
cloth) from its nearest pin (of both, when two are equally near), so a
hanging sheet does not stretch away under its own weight, yet a sheet hung
from two corners still sags between them.
Colliders are other objects' meshes as shown (modifiers applied, posed if
posed); the
cloth keeps `thickness` (default 0.005) from them, with Coulomb `friction`
(default 0.5). A collider should be closed (a body, a ball, a table) or
face the cloth (a floor). Bending is resolved once per substep, so a
stiff fabric on a fine mesh drapes softer with few substeps than with
many (on the 10k-vertex Cusick disc, cotton's drape coefficient is about
0.33 at the default 32 substeps and 0.8 at 128; a limp fabric such as
`bend` 1e-9 converges at the default: 0.09 and 0.11): raise `substeps` when
a stiff drape's exact shape matters more than speed. Weld duplicate vertices first
(`merge_by_distance`): the cloth tears along unwelded seams. Collision is
checked at each substep, not continuously: a fast vertex can pass through
a thin collider between substeps (with `substeps` 1, cloth at 0.4 m/s
crosses a 1 cm plate), so keep the default substeps for thin colliders.
The result is the same on every run and thread count of the same build;
between platforms (x86-64, wasm32, ARM) the last bits can differ.
`self_collision` (default false, opt-in) keeps every vertex
`min(thickness, 0.4 x mean edge)` from the cloth's triangles that are
not within four links of it, with `friction` against them (where a few
long edges or long slivers would stretch the mean edge, a shorter one is
used). Where the cloth has already passed through itself it lets go of
those parts instead of holding the crossing, so the cloth's own forces
can pull them back. It does not keep folds apart completely: on the
benchmark's table cloth it leaves 50 crossing face pairs at the end
against 51 without it (40 against 52 over the last 24 frames), and on its
sphere drape 1,810 against 3,776 (Blender's self-collision: 0 and 648). A fold tighter
than about four edges is left to the bending constraints. The exclusion
counts links, not distance, and there is no edge-edge test: a strap or
tube less than about eight edges around does not collide with itself,
and a narrow strip dropped on its end can keep crossing itself and not
come to rest. Around a vertex joined to many edges (an n-gon's centre, a
cone's apex, a pole) the exclusion is wider where its edges reach (a fan
does not collide with itself) and narrower further out (beyond the
direct neighbours, a vertex's rings stop at 128 vertices). It costs time
where the cloth moves unevenly (with against without, same machine: 1.08
to 1.22x on the benchmark's hang and about 1x on its Cusick disc, measured
before it let go of crossings; about 1.4x on its 20k-vertex table cloth
and 3x on its 40k-vertex sphere drape, indicative: one run each on a
shared machine),
counts as one more collider in the work budget, and takes about 1.8 KB
more per cloth vertex.

`self_exclusion` picks which pairs self-collision leaves out: `rings`
(the default, as above) or `rest`, which leaves out only a vertex's own
triangles and those with a corner nearer than the contact distance at
rest, measured along the cloth's edges at their rest lengths, so a crease
folding one to three edges onto itself is held apart. On the crease
benchmark (`bench-weights --crease`) a T-shirt draped on the dress form
crosses itself at 45 triangle pairs with `rings` and none with `rest`, a
sheet dropped on a sphere 77 and none. A vertex keeps at most 64
candidate triangles, the nearest: where more are within reach (many
layers meeting at one place, or a mesh much finer along one direction
than its contact distance) a layer can still pass through. `rest` costs
more time, charged to the call's budgets: on the crease benchmark
(one boat VM, paired runs, native / wasm) the shirt's drape takes 1.16 /
1.14x the time per frame of `rings`, the sheet's 1.46 / 1.52x; its
candidate lists take no more memory than the rings' on even sheets. A
pair left out by the cap also loses its side history, so a crossing made
while it is out can be held as its side at the next build. With
`self_collision` off, `self_exclusion` does nothing (a warning says so).

`untangle: true` untangles the cloth after the run where it has passed
through itself (`meshforge::ops::cloth::ClothSim::untangle`): in rounds,
the crossing triangle pairs are found, each piercing edge's nearer end is
taken back across the triangle, the region is smoothed (open edges along
the edge only), drawn back towards its rest lengths and pushed out of the
colliders; pins never move, the step keeps its best round, and a step
that gains nothing changes nothing. The reply's `untangle: {before,
before_complete, after, complete, rounds, moved, max_move}` counts
crossing triangle pairs (faces fanned from their first corner, as the
cloth is) before and after, with a warning if any are left.
`check_crossings` counts face pairs instead (faces split as
`triangulate` does, quads along their better diagonal): on a mesh of
triangles both count the same pairs when their scans are complete, and
`crossings.after` equals `untangle.after`; on quads or larger faces they
can differ, and each scan has its own cap (`untangle` at most 64 tests
per triangle). `at_rest`, `rest_frame` and `rms_speed` still describe
the run before the untangle (it stops the vertices it moves, so a later
run starts from rest there). It is a fallback, not a cure: on the crease benchmark
it clears a patch pushed through a folded strip but leaves 14 of the
shirt's 45 crossings after a `rings` drape; `self_exclusion: "rest"`
prevents them. Its scans and passes count in the work budget and its
copies of the cloth in the memory budget.

`look` (since 0.5.0) gives the cloth its rendered and exported look without
changing the simulation, which always runs on the thin base mesh: it puts
a `subdivide` (Catmull-Clark, `subdivide` levels, default 1, at most 3) and
then a `solidify` (`thickness`, default 0.003 m, with rim quads along every
border; `offset` 0, the default, centres the wall on the cloth) at the end
of the object's modifier stack, replacing any trailing `subdivide` and
`solidify` entries, so calling `cloth_simulate` again with a look does not
stack a second one (`{"thickness":0,"subdivide":0}` removes it). `export_glb`
evaluates the stack; its default `auto` normals shade folds smooth where
neighbouring faces meet at under 30 degrees, and sharper creases and the
rims hard. A wall reaching further from the cloth than the collision
`thickness` (`thickness` x (1 + |`offset`|) / 2) is warned about: it may show
inside the colliders. The library's `ops::cloth::apply_look` and
`look_frames` build the same mesh per frame (the topology is the same in
every frame, so the frames can be glTF morph targets: `look_frames_glb`,
feature `face`).

```json
[
  {"op":"create_primitive","kind":"uv_sphere","name":"stool","radius":0.25,"segments":32,"rings":16},
  {"op":"create_primitive","kind":"grid","name":"napkin","nx":20,"ny":20,"size_x":0.8,"size_y":0.8},
  {"op":"transform","object":"napkin","target":"object","rotate_deg":[-90,0,0],"translate":[0,0.3,0]},
  {"op":"cloth_simulate","object":"napkin","colliders":["stool"],"frames":48,"look":{"thickness":0.003,"subdivide":1}}
]
```

**Moving colliders.** `collider_motion` moves listed colliders while the
cloth simulates, for garments on an animated body: per collider, `keys`
`[{frame, rotations?, rotate?, translate?}]` with increasing frames (0 is
the start of the call). `rotations` is a skeleton pose as in `pose`
(joint -> `[rx, ry, rz]` degrees; the collider must be skinned; joints a
key does not name are in bind pose at that key), `rotate` a rigid turn
(Euler degrees about X, then Y, then Z, around `pivot`, default the
origin) and `translate` a rigid move, applied in that order. Every number
is interpolated linearly between keys; the collider holds its first key
before it and its last key after it, and `until_rest` only stops the call
after the last key. Within a frame each collider moves linearly to its
next pose: its contact surface moves with it and friction acts on the
cloth's speed relative to the surface, so the cloth is carried along and
pushed ahead. A moving collider's normals and BVH are refitted at the
start of every contact window (same tree, new boxes; no rebuild): 4
substeps, fewer when the collider would move more than an eighth of its
thickness in that time. Its thickness is its extent across its thinnest
axis (the direction its vertices spread least, so turning it does not
change it), at least twice the cloth's `thickness` (a flat collider,
such as a floor, counts as that thick). Limit: contact holds while a
collider moves at most an eighth of its thickness in one substep (in the
tests, driven into a hanging sheet at 4 m/s, 17 cm a frame: a ball of
radius 10 cm leaves no cloth vertex inside or behind it from 8 substeps,
one of radius 2 cm from 64, a 1 cm plate turned 0 to 60 degrees from
136, the first count inside the limit).
Faster, or thinner, and cloth may pass through: the reply warns with the
number of such frames; raise `substeps`. The thickness is the whole
collider's, so a thin part of a large body (a hand, a sheet-thin cape on
a mannequin) is held less well than the warning assumes. Contact is per
cloth vertex: a collider smaller than the cloth's edges can slip between
vertices. Within a frame every collider vertex moves in a straight line
from its pose at one frame to the next, so a large turn in one frame cuts
across the arc (a 90-degree turn in one frame moves the far side along
the chord, inside the circle it should sweep): key turns of a few
degrees per frame (more frames, or keys closer together). `pin_to` names a collider the `pin` vertices are bound to: each
keeps its closest surface point at frame 0 (barycentric) and its offset
from it in that triangle's frame, and follows the surface exactly, like a
waistband or a collar (`pins_bound`, and `pin_drift`: how far a bound pin
is from its place at the end, 0 unless its triangle collapsed). The reply
warns when a pin sits more than 4x `thickness` off the surface, when pins
are bound to sliver triangles, and when a driver's keys at frame 0 do not
give the pose the collider shows (the simulation starts it at the frame-0 key, so the cloth may start inside it). The
collider objects themselves are not changed: `pose` the body to its last
key to see the cloth on it. `moving` lists the colliders that moved.
`union_colliders` names static colliders made of separate closed shells
that overlap (a `dress_form` with arms): each collides as the union of
its shells, so the faces of an arm's root buried in the torso are not
surface (a point in the torso by the armpit reads inside; without it the
root's faces say outside). Which faces are buried is fixed when the
collider is built, so it is refused for a collider with
`collider_motion` or `pin_to`; a shell wound inside out is a cavity, kept
and never burying (a solid reaching into another shell's cavity is not
merged with it); open shells bury nothing; at most 64 shells. Burial goes
by each face's centre, so it is as exact as the faces crossing where one
shell enters another are small. The reply warns when a listed collider
buried nothing (no closed shells overlap, often a mesh split at its seams
into open pieces: weld it).

**Stiffer parts.** `regions` gives parts of the cloth their own
stiffness: `[{select, bend_scale?, stretch_scale?}]`, each a selector (as
in `select`; faces pick their vertices) and multipliers of `bend` and of
`stretch` and `shear` (0 to 1e6, default 1) for those vertices. A
constraint takes the mean of its vertices' multipliers, so the change
blends over the first ring of edges outside a region of scale `s`: an edge
with one vertex inside gets `(s+1)/2`; a bending hinge (two triangles
sharing an edge) gets `(s+3)/4`, `(s+1)/2` or `(3s+1)/4` with one, two or
three of its four vertices inside, so the bending blend reaches the hinges
of every triangle that touches the region. Where regions
overlap, the later one wins, per multiplier: a later region that sets only
`bend_scale` keeps an earlier region's `stretch_scale`. `stretch_scale` does
not loosen or stiffen the long-range attachments to pins (`attachments`,
`attachment_slack`): those still cap how far a vertex strays from its pin.
At most 64 regions. A cap's buckram-backed front panels:
`"regions":[{"select":{"tag":"front_panels"},"bend_scale":300,"stretch_scale":50}],"substeps":128`.
Multipliers of 1 give the same result as no `regions`, bit for bit. A
region that matches nothing, or sets neither multiplier, is warned about.

**Stiff shapes (hats, caps).** Bending alone cannot hold a modelled shell
(a hat's brim, a cap's crown) at real-time substep counts: past about
bend 1e-4 the per-substep bending constraints are already rigid
(compliance / h² is far below the constraint's stiffness), so more
bending changes nothing and the droop is set by how few Gauss-Seidel
passes reach across the shell (a felt hat droops 46 mm at 32 substeps,
5 mm at 256). `shape_stiffness` (1/s², 0 = off) adds shape matching
(Müller et al. 2005, overlapping clusters as in Rivers and James 2007):
clusters of three sizes (`shape_radius`, default a tenth of the square
root of the stiff area, then 3x and 9x, `shape_levels` 3) each find the rotation that best fits their
modelled shape (Müller et al. 2016's rotation extraction) and pull every
vertex toward the mean of its clusters' goals as one more XPBD
constraint; vertices in contact weigh more in a cluster's centre so a
cap rests on the head instead of sliding, and pinned vertices weigh far
more (in proportion to the cluster's radius in edges), so a region keeps
to its pins. Radii in metres and that pin weight make the result the
same at any mesh density: a cap at 2.2k, 5.1k and 10.6k vertices has the
same front (within 0.3 mm of its model), strain (1 to 2 %) and no
ripples. Measured at 8 substeps, a 10 cm strip clamped at one end (bend
1e-3) drops 3.6 mm at `shape_stiffness` 1e5 and 2.6 mm at 1e7, against
98 mm without; the sag does not keep falling as the stiffness grows (the
stretch and bending passes set it). `regions[].shape_stiffness` sets it
per part; `shape_radius` below one mean edge is raised to it. With shape matching, touching cloth rests between half
and the whole `thickness` from a collider (a stretch sweep and a contact
pass to half the thickness follow each substep's contact pass, so the
strain where it touches does not grow on finer meshes); with
`self_collision` they do not run, and that strain grows about as one
over the edge length. The presets `twill` (3e4), `twill_structured` and `felt` (1e5)
turn it on. With it, 8 substeps hold the shape: a 2.2k-vertex cap
(`examples/cloth_cap.rs`, preset twill, 8 substeps, `stretch_iterations`
2) has its front within 0.3 mm of the modelled shape, strain under 2 %
and no ripples in its back panels (0 curvature sign changes, against
about 290-360 at 32 substeps without it). `solver_iterations` (default 1)
repeats the constraint pass, with a contact pass, within each substep.
A stiff hat without pins on a round head form is balanced like a ball on
a ball: pin its band and bind it to the head (`pin`, `pin_to`) as an app
keeps a hat on.

**Rest apart from the start (garments cut from flat panels).** Without
these fields the cloth rests in the shape it starts in: every edge's rest
length and every hinge's rest angle are measured on the mesh as it is.
`rest_from_pattern: true` rests it at its flat sewing pattern instead: the
corner UVs (`uv0`) are pattern metres, as `garment` writes them, so every
edge rests at its length in its own panel (a seam edge whose two sides
differ at their mean), every triangle's mass and stiffness weights come
from its pattern area, and the strain reported (`max_strain`,
`p95_strain`) is against the pattern. Seams are where the UVs break
(between panels, or a panel sewn to itself, as a sleeve's underarm); the
mesh must be triangles. Inside each panel it is flat at rest by default
(cut cloth), so it settles under its own weight instead of holding the
shape it was placed in; `seam_bend_deg` gives the seams a rest angle
(positive convex seen from the side the faces face, as on a ball).
`rest_object` names an object with the cloth's topology (a `duplicate`
with only its vertices moved) whose shape is the rest: its lengths, and
by default its angles. `rest_bend` picks the rest angles: `flat`, `start`
or `rest_object`. Shape matching and bend links (`bend_links`) keep the
start shape either way. A flat
hinge takes the cheaper isometric bending model, so a flat rest also
costs less per frame (a 1.6k-vertex crown: 24 against 29 ms a frame on
a head, indicative). By default (`bend_model_from: "target"`) every hinge
flat at rest is isometric; `bend_model_from: "start"` picks the model by
the start's angle as well, so a hinge bent at the start but flat at rest
keeps the dihedral model and bends towards flat (more dihedral hinges:
slower per frame). It is refused when the rest angles are the
start's (no rest, or `rest_bend: "start"`) and no `seam_bend_deg` is
given, since both choices then pick the same models. Measured (`examples/cloth_rest.rs`): a T-shirt
sewn from its pattern, pinned at the shoulders and settled on the dress
form (with arms), holds every size along the cloth (front and back width
and length, sleeve width and length) within 0.6 % of the pattern with
`rest_from_pattern`, against up to 1.1 % resting at its placed shape,
and up to 3.9 % when the placement is 4 % too large (0.6 % with the
pattern rest). The rest adds about 0.5 KiB per vertex to the memory
budget.

Ripple measure (`meshforge::ops::cloth::shape_metrics`): per region,
each vertex's offset from 8 rounds of umbrella smoothing of the surface,
along its normal, less that offset smoothed the same way, now minus at
rest (`smooth_residual`, mm: a smooth sag or a rigid move scores 0, a
ripple about its height); and the curvature sign changes along lines of
vertices, counting a change only past 2 /m on each side
(`curvature_sign_changes`). The bench's `cloth-hat sweep` prints both
with droop, strain and ms per frame.

A skirt on a turning, walking body: a tube pinned at its top ring to a
cylinder that turns half a turn and moves 0.6 m in a second.

```json
[
  {"op":"create_primitive","kind":"cylinder","name":"body","radius":0.15,"height":0.8,"segments":32},
  {"op":"create_primitive","kind":"cylinder","name":"skirt","radius":0.16,"height":0.4,"segments":32,"capped":false,"center":[0,0.1,0]},
  {"op":"loop_cut","object":"skirt","select":{"edges":"vertical"},"cuts":15},
  {"op":"cloth_simulate","object":"skirt","colliders":["body"],"pin":{"in_box":{"min":[-1,0.29,-1],"max":[1,1,1]},"domain":"vertices"},"pin_to":"body",
   "collider_motion":[{"object":"body","keys":[{"frame":0},{"frame":24,"rotate":[0,180,0],"translate":[0.6,0,0]}]}],"frames":36,"until_rest":false}
]
```

A table cloth: a 1.6 m sheet over a round table.

```json
[
  {"op":"create_primitive","kind":"cylinder","name":"table","radius":0.5,"height":0.8,"segments":64,"center":[0,0.4,0]},
  {"op":"create_primitive","kind":"grid","name":"cloth","nx":120,"ny":120,"size_x":1.6,"size_y":1.6},
  {"op":"transform","object":"cloth","target":"object","rotate_deg":[-90,0,0],"translate":[0,0.81,0]},
  {"op":"cloth_simulate","object":"cloth","colliders":["table"],"frames":240}
]
```

Result: `"cloth":{"material":"default","frames":104,"seconds":4.3333,"at_rest":true,"rest_frame":102,"rms_speed":0.0081381,"max_strain":0.2511,"p95_strain":0.0086273,"pinned":0,"penetrations":0,"colliders":["table"]}`:
`max_strain` / `p95_strain` are how far edges stretched past their rest
length (0.01 = 1 %), `penetrations` the cloth vertices left inside a
collider (0 when clean, with the deepest as `max_penetration`). The
reply also carries `max_stretch`, `max_compression` and `worst_edges`
(left out of the line above): `max_stretch` and `max_compression` are the most positive and most
negative edge strain (`length / rest - 1`; `max_strain` is the larger
magnitude of the two), and `worst_edges` says where: the `worst_edges`
edges (default 0: the list is left out; 0..=1024) furthest from their
rest length, largest `|strain|` first, each `{a, b, rest, length,
strain}` with `a`, `b` its vertices.

The solver computes `rms_speed` from free vertices' RMS displacement
between frame endpoints divided by frame duration. This ignores contact
corrections that cancel within a frame. After three consecutive frames
below the rest threshold, `at_rest` becomes true and `rest_frame` gives
the first frame of that run. Faster motion clears both indicators.
The default `until_rest: true` uses this test, as does Rust's
`ClothSim::run_until_rest`. For reproducible garment generation,
`ClothSim::run(frames, true, colliders)` still tests final substep
velocities. Switching that method to frame displacement changed the
generated cap's pinned geometry hash. Its stopping frame can therefore
differ from the report's first rest frame plus two.

At base stretch stiffness of at least 10,000 N/m, a final p95 absolute
strain above 10% triggers a convergence warning. Try more substeps,
pin attachments or shape stiffness. This heuristic does not account
for the applied load.

`check_crossings: true` checks whether the cloth passes through itself,
before and after the run: `crossings: {before, after, new, new_exact,
before_pairs, after_pairs, complete}`, the counts of face pairs that
cross, how many cross after the run that did not before (`new`; exact
when `new_exact`, else a lower bound: each scan keeps its first 65,536
pairs to compare), and the first 16 of each (sorted, lower face first),
with a warning if the run made new ones. Two faces cross when an edge of
one of their triangles passes through the interior of a triangle of the
other, decided by sign tests with an error bound
(`meshforge::ops::cloth::crossings`; a BVH over the triangles; a face's
own triangles are not compared). Triangles sharing an edge are not
tested; triangles sharing one vertex are (a fold through a neighbour
counts); touching and coplanar overlap are not counted. Each scan tests at most 16,777,216 triangle pairs and visits at
most 4 times that many (a face's own triangle pairs are visited but not
tested), charged to the call's work budget, with its memory to the
memory budget; if one stops there, `complete` is false, the counts are lower bounds and a
warning says so. When `new` is 0 but not exact (both scans finished, but
one kept only its first 65,536 pairs), a warning says the check cannot
tell whether the run made new crossings; at the cap only the cap warning
is given. On the default 5,937-vertex `garment` T-shirt (11,680
triangles) one scan takes about 10 ms (boat VM bx_pq6y8ka3 at 841f057, 4 CPUs, 1-minute load 0.99 at the timed start); that shirt, as
placed, already crosses itself (76 face pairs, the first listed at
the shoulders).

`target_object` pulls the cloth weakly onto a surface: a fixed outside
shape the garment must sit in (an approved hat silhouette, a styled
skirt), while the cloth's own lengths, bending and contacts decide how
it folds and creases there. Each substep, as a force before the cloth's
constraints (they answer it within the substep) and the contact pass
(colliders keep the last word), every free
vertex within `target_max_dist` (default 0.05 m) of the surface is
drawn towards its closest point there by a critically damped spring
along that direction, integrated implicitly, so motion along the
surface is not damped and folds still slide and form. It is stable while
`target_strength` x the substep (1 / (fps x substeps)) stays under about
0.2 (the default 20 at 24 fps needs 5 substeps; 200 needs 42); past that
the reply warns with the substeps to use. `target_strength` is its rate `r` (1/s; stiffness
r², damping 2r per unit mass; 0 turns it off): a vertex left alone
closes its gap with time constant 1 / r, and under gravity alone it
hangs g / r² short of the surface (25 mm at the default 20, 4 mm at 50);
`target_regions` `[{select, weight}]` scale it per part (0..=1000;
later regions win where they overlap; at most 64). The surface is the
object as shown (modifiers applied), either side out. The reply adds
`target_distance {mean, p95, max}`: how far the free vertices ended
from it (m). It is charged to the budgets as one more collider. It runs on
the CPU only (with `backend` `gpu` or `auto` the CPU runs the call).

A curtain pinned along its top edge (the grid stands in the xy plane):

```json
[
  {"op":"create_primitive","kind":"grid","name":"curtain","nx":40,"ny":40,"size_x":1,"size_y":1,"center":[0,1.5,0]},
  {"op":"cloth_simulate","object":"curtain","preset":"denim","pin":{"in_box":{"min":[-1,1.95,-1],"max":[1,3,1]},"domain":"vertices"}}
]
```

Warnings: `pin` matched nothing, nothing holds the cloth (no colliders
and no pins: it only falls), still moving at the last frame (run it
again, or raise `frames` or `damping`), vertices left inside a collider
(raise `substeps` or `thickness`), a vertex that moved more than half
the `thickness` in one substep (it may pass through a thin collider:
raise `substeps` or `thickness`), edges stretched over 25 %.
Errors: `invalid_argument` with a hint: field `object` (no faces),
`colliders` (the cloth itself, no faces, or more than 16; a name listed
twice counts once), `collider_motion` (a collider not listed or listed
twice, no keys or over 4096, frames not increasing, a non-finite or huge
number, `rotations` on a collider that is not skinned or naming a joint
its skeleton does not have), `pin_to` (not a listed collider, or no
`pin`), `target_object` (the cloth itself or no faces),
`target_strength`, `target_max_dist` or `target_regions` (out of range, more
than 64 regions, or given without `target_object`), `union_colliders` (not a listed collider, one that moves with
`collider_motion` or `pin_to`, or more than 64 shells), `frames` (0 or over 100000),
`substeps` (0 or over 256), `density`, `stretch`, `shear`, `bend`,
`damping`, `thickness`, `friction`, `fps`, `gravity` (out of range);
`unknown_object` for a collider that does not exist; `budget_exceeded`
(`limit_kind` `cloth`) when vertices x (1 + colliders, + 1 with
`self_collision`, + 1 with `target_object`) x frames x substeps (plus the colliders' and the target's triangles,
128 per vertex with `self_collision`, and each moving collider's
triangles x frames x substeps for its refits) is over 2^28
(simulate fewer frames per call: the cloth keeps its shape between calls;
field `frames`, or `check_crossings`, `self_exclusion` or `untangle`
when that extra's work is the largest part, and the hint names each
extra's work and how to leave it off),
or (`limit_kind` `cloth_memory`; field `object` or `colliders`, whichever
needs more) when the estimated heap (768 bytes per cloth vertex, 1792
more with `self_collision`, 28 more per vertex and collider, 448 per
collider triangle) is over 1 GiB. A rest apart from the start adds 512
bytes per cloth vertex (any of `rest_object`, `rest_from_pattern`,
`rest_bend`, `seam_bend_deg`), `check_crossings` adds its two scans
of the cloth's triangles, `self_exclusion` `rest` 2,048 bytes per cloth
vertex (and work per vertex and substep) and `untangle` its scans and
128 bytes per cloth vertex; when any is given and the total is over,
the field is the larger extra's (the rest field given, `self_exclusion`,
`untangle` or `check_crossings`), and the hint names each extra and its
size;
`op_failed` if the simulation blows up, or if `self_collision` meets parts of
the cloth that lie in each other (nothing changed): more than 256 pairs of a
vertex and a near triangle for each free (unpinned) vertex, but at least
16,777,216 and at most 67,108,864 in all. Two layers on each other have about
50 a vertex, however fine the cloth is; a very uneven mesh has more where it is
fine, as the search distance follows the mean edge. The limit is the same on
every platform; in the threaded browser build, whose memory ends at 1 GiB, a
large heap can run out of memory before it. Move the parts apart, simulate them one at a time, use fewer
vertices, or leave `self_collision` off.

### hair_generate / hair_interpolate

Hair and fur as strands (curves) rooted on any mesh, like a Blender hair
curves object. A **hair object** holds strands, not faces: it takes
`hair_*` ops, `query`, `export_glb`, `rename_object`, `delete_object`,
checkpoints and undo; mesh ops (and naming it as another op's operand)
answer `invalid_argument` with a hint.

`hair_generate` grows straight **guide** strands along the smooth normal
of a mesh (Blender's Generate Hair Curves). Give `count` (exact, default
1000) or `density` (strands per square unit of surface), a `seed`,
`length` (default 0.1), `length_random` (0..1: lengths fall in
`[length x (1 - length_random), length]`) and `points` per strand
(2..1024, default 8). Roots are spread evenly: each triangle gets its
area's share of the count rounded up or down, and roots inside a
triangle follow a low-discrepancy sequence, so there are no random
clumps or bald patches. Restrict where hair grows with `faces`, `tag`,
`"selected":true` (the surface's face selection) and `vertex_group` (a
vertex float layer, or a bone of the surface's skeleton: its skin
weights scale the density, like a Blender vertex group); `min_distance`
drops roots closer than that to an earlier one (Poisson-disk style).
`radius` / `tip_radius` set each strand's width (default 0.0005 tapering
to 0). Painted image maps: `density_texture` keeps each root with the
probability the map gives at its UV and `length_texture` scales lengths
(see "Texture groom maps" below).

```json
{"op":"create_primitive","kind":"uv_sphere","name":"head","radius":0.1,"segments":32,"rings":16}
```

```json
{"op":"hair_generate","object":"head","name":"guides","count":300,"length":0.15,"points":8}
```

```json
{"op":"hair_generate","object":"head","name":"fuzz","density":40000,"length":0.02,"length_random":0.4,"points":4,"seed":7}
```

Result: `"hair":{"kind":"guides","strands":300,"points":2400,"points_per_strand":8,"surface":"head","length":[0.15,0.15,0.15],"radius":[0.0005,0.0],"colored":false}`
plus `stats.bbox` of the strands.

`hair_interpolate` adds a hair object of **child** strands from a guide
hair object (Blender's Interpolate Hair Curves), rooted on the guides'
surface with the same mask fields (and `density_texture`). Each child blends the shapes of its
`guides` nearest guides (default 4; 1 copies the nearest guide) with
weights that fall to zero smoothly as a guide leaves the neighbour set,
so child shapes change continuously across the surface; a child on a
guide's root copies that guide. `follow_normal` (default true) turns
each guide's shape to the surface normal at the child's root;
`part_by_islands` (default true) blends only guides on the child's own
mesh island (two ears, separate eyebrows). `points` resamples (default:
the guides'). Children blend width and melanin from their guides (and
take `color` from the nearest one); `radius` / `tip_radius` override
the width. Default `count`: 10 per guide.

```json
{"op":"hair_interpolate","object":"guides","name":"hair","count":20000,"guides":4}
```

Result: `"hair":{"kind":"children","strands":20000,...,"guides":"guides"}`.

Export: `export_glb` writes each hair object as a node whose mesh has
one `LINES` primitive (mode 1): `POSITION`, an index pair per segment,
per-point `_RADIUS` (glTF allows application attributes starting with
`_`; viewers ignore them), and when set `_MELANIN`, `_MELANIN_REDNESS`
and `COLOR_0`. The node's `extras.meshforge_curves` holds `curves`,
`points`, `points_per_curve`, `kind` and `surface`. three.js's
GLTFLoader shows it as `LineSegments`. `export_stl` skips hair. A hair
object made by these ops is replayed with the session like any other.

Budget: hair counts points, not faces: at most 33,554,432 points per hair
object and 67,108,864 for the session, checked from the arguments before
anything is allocated (`budget_exceeded` with `limit_kind` `hair_points`
or `hair_points_total`, and `estimated_faces` counting points).

Errors: `invalid_argument` for a hair object as the surface (or a mesh
as the guides), a mask that leaves no faces with area (field `faces`), an
unknown `vertex_group` (the reason lists the float layers), count and
density both given, `points`, `length`, `length_random`, `guides`,
`min_distance` or a radius out of range; `object_exists` for a taken
`name`; `empty_selection` for `selected` without a face selection.

### Grooming: hair_trim / hair_smooth / hair_straighten / hair_clump / hair_frizz / hair_curl / hair_comb / hair_set_attributes

Each grooms one hair object in place (one undo step), the headless
counterparts of Blender's hair node groups (Trim, Smooth, Straighten,
Clump, Frizz, Curl) and its comb brush. Roots never move, and point
counts never change except in `hair_curl`, which subdivides first
(`subdivision`, default 1: each strand of m points gets (m - 1) x
(subdivision + 1) + 1, at most 1024). Every op takes the mask fields `faces`, `tag`, `selected`,
`vertex_group` and `texture` (an image map, see "Texture groom maps")
on the hair's surface: each strand gets the strength
of its root (a vertex group's or map's weight blends, e.g. "longer fur
on the back only"). Ops with `preserve_length` restore every segment's length
afterwards, so they change shape, not length. Random parts are seeded:
the same command gives the same strands. Results carry the `hair`
summary.

Note: grooming guides after `hair_interpolate` does not change the
children (there is no live link): groom guides first, then interpolate,
or groom the children.

`hair_trim` sets lengths: `length` (replace) or `factor` (scale), with
`random` shortening (0..1). The shape is kept up to the cut and a longer
target extends the tip; the new length is exact.

```json
{"op":"hair_trim","object":"hair","length":0.05,"random":0.3}
```

`hair_smooth` (`iterations`, `weight`, `amount`, `lock_tips`) relaxes
kinks. `hair_straighten` matches Blender's Straighten Hair Curves as
measured on 5.0.1: every point moves toward the root by `amount` times
the `shape` profile, then segment lengths are restored, so with shape 0
nothing changes and a shape straightens the tip part harder; `"mode":
"line"` pulls toward the straight root-to-tip line instead. `shape`
everywhere follows Blender's hair node groups: 0 acts evenly, 0.5 grows
linearly from the root, 1 only at the tip, negative values reverse it.

```json
{"op":"hair_smooth","object":"hair","iterations":20}
```

```json
{"op":"hair_straighten","object":"hair","amount":0.5,"shape":0.5}
```

`hair_clump` pulls strands onto clump centres, more toward the tip
(`factor`, `shape`; `tip_spread` keeps tips apart): children onto the
guides they came from (the default), onto another hair object's strands
(`guides`), or onto centres picked among the strands themselves: one
per occupied cube of side `guide_distance` (seeded).

```json
{"op":"hair_clump","object":"hair","factor":0.8,"tip_spread":0.002}
```

`hair_frizz` (`distance`, `shape`, `cumulative`, `seed`) adds random
offsets matched to the statistics of Blender's Frizz Hair Curves
(cumulative offsets add up point by point, so, as in Blender, strands
with more points wander further). `hair_curl` matches Blender's Curl
Hair Curves as measured: strands are subdivided (`subdivision`, default
1), then each coils around its own line, or with `guide_distance` around
its guide's line (strands sharing a guide share its coil, sampled at
their own arc length), with `radius`, `frequency` (Blender's: 3 x
frequency turns per unit length), the radius ramping up over `start`,
`factor`, `factor_start` / `factor_end`, and a seeded phase per strand
(`random_offset`).

```json
{"op":"hair_frizz","object":"hair","distance":0.004,"seed":2}
```

```json
{"op":"hair_curl","object":"hair","radius":0.006,"frequency":10,"subdivision":1}
```

`hair_comb` lays strands along `direction` (default down, `[0,-1,0]`),
or along a direction field: `field` names a vertex vector layer of the
surface, sampled at each root (a flow map). The direction is laid onto
the surface plane at the root, plus `lift` (default 0.2) times the
normal so hair does not lie inside the surface; `amount` and `shape`
set how far segments turn. Lengths never change. `direction_texture`
combs along a flow map painted in the surface's UV layout instead (see
"Texture groom maps").

```json
{"op":"hair_comb","object":"hair","direction":[0,-1,0.3],"amount":0.8}
```

`hair_set_attributes` sets per-strand attributes (with a mask, a strand
of strength w moves w of the way to the new value, so a `vertex_group`
works as a painted width or colour map): `radius` / `tip_radius`
(the width taper), `melanin` (0 blond/white to 1 black) and
`melanin_redness` (red tint), each with a seeded per-strand variation
(`melanin_variation`, `redness_variation`), or a linear RGB `color`
override (`clear_color` removes it). `export_glb` writes them as
`_RADIUS`, `_MELANIN`, `_MELANIN_REDNESS` and `COLOR_0`; children made
afterwards by `hair_interpolate` blend them from their guides.

```json
{"op":"hair_set_attributes","object":"hair","radius":0.0006,"tip_radius":0.0001,"melanin":0.7,"melanin_variation":0.1}
```

Errors: `invalid_argument` for a mesh as `object`, a value out of its
range (the field and range are named), `length` with `factor`, `guides`
with `guide_distance`, `direction` with `field`, `color` with
`clear_color`, an unknown `field` or `vertex_group`, clumping without
centres (field `guides`), a mask on hair whose surface was deleted.

### hair_stroke: brushes and painted maps

Drawing hair on a surface, for fur and animals, the way Blender's curves
sculpt brushes do it, but as data: `hair_stroke` takes a polyline of
points on (or near) the surface, given as `points` (positions) or
`surface_points` (`{"face": f, "weights": [...]}`, one weight per face
corner), a `radius` and a `falloff` (`smooth`, `linear`, `constant`), and
a `strength`. Each strand's strength is the falloff of its root's
distance to the line; the comb direction is the line's direction. The
mask fields `faces`, `tag`, `selected`, `vertex_group` and `texture` limit any brush
but `select` to the strands rooted there (a vertex group scales the
strength), like Blender's curve selection; `add` and `density` also grow
new strands only there. One stroke is one undo step
and is deterministic.

| `brush` | does | fields |
|---|---|---|
| `comb` | lays strands along the stroke (lengths kept) | `lift` |
| `snake_hook` | drags strand points along the stroke path: points within `radius` of the moving brush follow it, lengths kept, roots fixed (2+ points) | |
| `grow_shrink` | scales lengths by `factor` at full strength | `factor` (1.5) |
| `cut` | cuts strands under the brush to `length` | `length` |
| `pinch` | pulls tips toward the line (lengths kept) | |
| `puff` | raises strands toward the surface normal (lengths kept) | |
| `smooth` | smooths strands | `iterations` (5) |
| `slide` | slides strands along the surface by the stroke's last point minus its first (each by its root's strength); roots snap to the surface, strands keep their shape and turn with the normal | |
| `delete` | removes strands under the brush | |
| `add` | adds `count` strands under the brush, shaped from their nearest strands (or straight, `length` and `strand_points`, on empty hair) | `count`, `seed` |
| `density` | thins strands closer than the target spacing, then fills sparse spots, toward `density` roots per unit area | `density`, `seed` |
| `select` | selection paint: paints the surface's vertex group `paint_group` (created at 0) toward `value` by the stroke's strength at each vertex; pass it as `vertex_group` to other brushes and hair ops; `stroke.touched` counts painted vertices | `paint_group`, `value` (1; 0 deselects) |

```json
{"op":"hair_stroke","object":"hair","brush":"comb","points":[[0,0.1,0.05],[0,0,0.1]],"radius":0.04}
```

```json
{"op":"hair_stroke","object":"hair","brush":"add","points":[[0.05,0.05,0.05]],"radius":0.03,"count":200,"seed":1}
```

```json
{"op":"hair_stroke","object":"hair","brush":"select","paint_group":"mane","points":[[0,0.5,0],[0,0.4,-0.3]],"radius":0.1}
```

```json
{"op":"hair_stroke","object":"hair","brush":"comb","vertex_group":"mane","points":[[0,0.5,0],[0,0.3,-0.3]],"radius":0.3}
```

Result: `"stroke":{"touched":512,"added":0,"removed":0}` plus the `hair`
summary; a stroke that touches nothing warns.

Painted maps drive the groom without strokes: every hair op takes
`vertex_group` (a vertex float layer, or a bone's skin weights) as a
per-strand strength at the roots, and `hair_generate` takes
`vertex_group` as a density map and `length_group` as a length map, so
"long fur on the back, short on the face" is a vertex group: grow with
`length_group`, trim with `vertex_group`, set width or melanin with
`hair_set_attributes` and a `vertex_group`, comb along a `field`.
Image maps painted in the surface's UV layout do the same through
`texture`, `density_texture` and `length_texture` (below).

Errors: `invalid_argument` for points and surface_points together (or
neither), a surface point whose weights do not match its face's corners,
`cut` without `length`, `density` without `density`, `select` without
`paint_group` (or with a mask, naming a layer that is not a vertex
float layer, or naming a bone of the surface's skeleton, whose skin
weights the layer would hide), `snake_hook` or `slide` with a one-point stroke, a value out
of range; `budget_exceeded` (`hair_points`) when `add` or `density` would
pass the hair point cap.
### hair_cards

Game hair cards from a hair object: the strands are clustered into card
strips that follow each clump (its centreline out to the 90th length
percentile, its spread across), at several levels of detail. Each level
is a new mesh object `<name>_lod<k>` (`lod0` finest; default name
`<object>_cards`); a coarser level's cards are merges of finer ones, so
each card of `lod1` covers exactly the strands of the `lod0` cards it
replaces. `cards` gives the count per level, finest first (default: three
levels, strands / 25 capped at 2000, then a third and a ninth);
`max_segments` caps the rows per card per level (default `[10, 6, 4]`;
rows go where the clump bends, so straight clumps use fewer).

Every card is a strip of quads with `uv0` in one cell of an
`atlas_grid` (default `[8, 2]` columns x rows): `u` across the card,
`v` from the root at the top of the cell to the tip at its bottom; cards
pick a cell by their width-to-length class, so similar cards share a
texture. Normals face away from the surface (the hair object's surface
mesh, when it still exists); the mesh also carries a `tangent` corner
layer (exported as glTF `TANGENT`) along `+u`, with the bitangent sign in
the glTF / MikkTSpace convention (bitangent toward decreasing `v`), so the
bitangent runs along the strand, tip to root: the axis anisotropic hair
shaders use for the highlight. Edits that recompute normals drop the
tangents (and the transform modifier turns them with the mesh).
Render the cards double-sided with an alpha texture.

Cards suit hair that clumps (scalp hair, manes, tails): on the bench's
clumped grooms the finest level covers 93-99 % of the strands' silhouette
(IoU 0.92-0.96). Short fur that does not clump is what `hair_fur` (shells
and fins) is for: on the hair-look fur groom (70,000 strands, 0.014-0.026
long, on a creature) the default cards reach IoU 0.854 with 30,426
triangles (0.510 at `lod2`) and shells + fins at the `hair_fur` defaults
0.943 with 197,904 (16 layers over the 10,416-triangle body); at half the
strands, 0.782 against 0.899 (silhouette only: shells use a tiling
texture, not the groom's strands, so they come out the same at either
density). More cards help at a proportional triangle
cost: `cards` sets the count per call (5,834 cards on that groom, one per
12 strands: IoU 0.934 with 85,980 triangles) and the default stays
strands / 25 capped at 2000 (bench-blender/README.md "Hair-card alpha").

`bake` (an object; `{}` uses the defaults) bakes that texture from the
strands: each atlas cell from the strands of up to 6 of its cards, seen
through each card's own frame. It adds three PNG images, `<name>_color`
(base colour with per-strand variation, alpha = coverage),
`<name>_flow` (the strand direction in the card's tangent frame, measured
in the card's own width and length, as a `KHR_materials_anisotropy` map:
red along the tangent, green along the bitangent; a cell shared by several
levels holds the finest level's directions) and `<name>_data` (R depth above the card,
G root-to-tip, B a per-strand id, A coverage: for custom shaders; it stays
in the session and is not exported, since glTF has no slot for it), and
one material `<name>` on every level: white base colour times the colour
map, `alpha_mode` `mask` at `alpha_cutoff` (default 0.3), double sided,
roughness 0.6, the flow as its anisotropy map. Keys: `size` (atlas pixels,
default `[1024, 512]`, each side 16..4096, at most 8 Mi pixels, and at
least 16 pixels per `atlas_grid` cell),
`color_variation` (default 0.15), `seed`, `alpha_cutoff`, `alpha`.
`alpha` says how a cell's alpha combines its cards: `union` (default) is
the coverage of all their strands together, which keeps an alpha-tested
card's silhouette but overstates its opacity (on the bench grooms mean
coverage error 0.183, bias +0.18 too opaque); `coverage` is one card's
mean coverage (error 0.104 on the same grooms), accurate for blending, and
makes the material `alpha_mode` `blend` with no cutoff (`alpha_cutoff` is
refused with it). Alpha-tested at 0.3 or 0.5, `coverage` cards lose part
of their silhouette (bench-blender/README.md "Hair-card alpha"). `undo` removes
the objects and the material; the images stay loaded, like `load_image`'s.

```json
{"op":"hair_cards","object":"hair","cards":[600,200,60],"bake":{"size":[1024,512]}}
```

Result: `"hair_cards":{"strands":20000,"skipped":0,"objects":["hair_cards_lod0","hair_cards_lod1","hair_cards_lod2"],"cards":[600,200,60],"triangles":[7212,1504,352],"atlas_grid":[8,2],"material":"hair_cards","images":["hair_cards_color","hair_cards_flow","hair_cards_data"]}`.

Budget: the face prediction is the sum over levels of cards x
max_segments x 2 (an upper bound). Errors: `invalid_argument` for a mesh
as `object`, an empty or increasing `cards` list, more than 8 levels,
`max_segments` outside 1..64, `atlas_grid` outside 1..4096, a negative
width, a `bake.size` or `bake.alpha_cutoff` out of range, `bake.alpha_cutoff`
with `bake.alpha` `coverage`; `op_failed` when
the baked images would exceed the session's image limits.

### hair_fur

Fur on any mesh as shells and fins, the real-time technique for short,
dense hair (animals, plush, moss, velvet). Two new objects:

- `<name>` (default `<object>_fur`, made unique): `layers` (default 16,
  1..64) copies of the surface, layer `k` pushed out along the smooth
  vertex normals to `length * (k + 1) / layers` (default length 0.02) and
  drooping by `gravity * length * f^2` along -Y at height fraction `f`
  (default gravity 0.3). All layers sample one tiling **shell texture**
  whose alpha is each hair's height (0 between hairs); layer `k` has its
  own material `<name>_layer<k>` with `alpha_mode` `mask` at cutoff
  `(k + 0.5) / layers`, so a hair shows up to its own height and the fur
  thins towards the tips. Single sided, roughness 0.8.
- `<name>_fins` (unless `fins` is false): one quad per edge of the
  triangulated surface, standing along the edge's normal, `length` tall,
  with a side-view **fin texture** (`<name>_fins` material, mask at 0.3,
  double sided), so the silhouette reads as fur where shells are seen
  edge-on. `fin_min_angle_deg` keeps only edges whose faces meet at more
  than that angle (border edges always count).

UVs: the mesh's `uv0` times `uv_scale` (default 4; the textures repeat),
else a box projection of the positions times `uv_scale`; fins run `u` along
the edge and `v` from root (0) to tip (1). The source is the object's own
mesh (its modifiers are not applied). `texture` sets the generated images
`<name>_shell` (`size` x `size`, default 256, 16..2048) and `<name>_fin`
(`size` x `size/2`): `density` (fraction of shell texels holding a hair,
default 0.5), `length_random` (default 0.3), `color` (linear RGB, default
`[0.35, 0.25, 0.15]`), `seed`. `undo` removes the objects and materials;
the images stay loaded, like `load_image`'s.

```json
[{"op":"create_primitive","kind":"uv_sphere","name":"ball"},
 {"op":"hair_fur","object":"ball","layers":16,"length":0.03,"texture":{"size":128,"color":[0.4,0.28,0.16]}}]
```

Result of `hair_fur`: `"hair_fur":{"objects":["ball_fur","ball_fur_fins"],"layers":16,"cutoffs":[0.03125,0.09375,...,0.96875],"triangles":[3584,672],"materials":["ball_fur_layer0",...,"ball_fur_layer15","ball_fur_fins"],"images":["ball_fur_shell","ball_fur_fin"]}`.

Budget: the face prediction is layers x the triangulated faces plus two
per edge of the triangulation (an upper bound). Errors: `invalid_argument`
for a hair object as `object`, `layers` outside 1..64, a `length` or
`uv_scale` that is not positive, `gravity` outside 0..1,
`fin_min_angle_deg` outside 0..180, a `texture` key out of range;
`op_failed` for a mesh without faces or with non-finite positions, faces
that can't be turned into fur geometry (repeated or degenerate triangles:
no objects are made), or when the textures would exceed the session's
image limits.

### Texture groom maps

A groom map is an image painted in the hair surface's UV layout, like a
texture on the density, length or selection input of Blender's hair node
groups. Load it with `load_image` (PNG: grey, RGB, palette, with or
without alpha, 1 to 16 bits; not interlaced; at most 4096 x 4096
texels), then pass `{"image": name, "channel": "r"|"g"|"b"|"a"|"luma",
"uv": 0..7, "invert": bool}` (defaults: luma, uv 0, false; a grey
image answers r, g and b with its grey value, an image without alpha
answers a with 1). Each
strand root reads the map at its UV (the face corners' UVs of its
triangle blended by the root's barycentric weights), bilinear and
repeating outside 0..1, as stored (no sRGB conversion: a painted 0.5
is 0.5).

| field | on | effect |
|---|---|---|
| `density_texture` | `hair_generate`, `hair_interpolate` | each sampled root is kept with probability = value (seeded per root, before `min_distance`), so `count` / `density` give the number before the map (a half-white map keeps about half) |
| `length_texture` | `hair_generate` | scales each strand's length by the value (0 gives a short stub); with `length_group`, both apply |
| `texture` | every grooming op and `hair_stroke` (not `select`) | strength per strand, multiplying the other masks; `add` and `density` grow new strands with probability = value |
| `direction_texture` | `hair_comb` (instead of `direction` / `field`; takes `image` and `uv` only) | a flow map: red is the flow along +u (right in the image), green up the image (-v), each stored as 0.5 + 0.5 x component (the usual flow-map encoding); the direction is turned onto the surface with the root triangle's UV axes (each normalised, so stretched UVs do not bend it). (0.5, 0.5), 8-bit 127 or 128, leaves a strand alone |

Load a map from a file (`"path"`, read by the CLI) or inline as base64
PNG `data`; here a 2 x 1 grey map (dark left, white right) and a 1 x 1
flow map pointing right:

```json
{"op":"load_image","name":"fur_density","data":"iVBORw0KGgoAAAANSUhEUgAAAAIAAAABCAAAAADRSSBWAAAAC0lEQVR42mNw+A8AAYIBQDpIoLQAAAAASUVORK5CYII="}
```

```json
{"op":"load_image","name":"fur_flow","data":"iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAIAAACQd1PeAAAADElEQVR42mP439AAAASBAgC7qZxcAAAAAElFTkSuQmCC"}
```

```json
{"op":"hair_generate","object":"head","name":"fur","count":3000,"length":0.03,"density_texture":{"image":"fur_density"},"length_texture":{"image":"fur_density","channel":"r"}}
```

```json
{"op":"hair_clump","object":"fur","guide_distance":0.02,"factor":0.7,"texture":{"image":"fur_density","invert":true}}
```

```json
{"op":"hair_comb","object":"fur","direction_texture":{"image":"fur_flow"},"amount":0.8}
```

Errors: `invalid_argument` with field `<field>.image` for a missing or
unknown image, an external URI, a non-PNG image, a map over 4096 x 4096
texels or a corrupt PNG, and `<field>.uv` for a UV set out of range or
missing on the surface (unwrap it first). The size limit is read from
the PNG's own header (IHDR, which must be its first chunk; `load_image`
refuses a PNG where it is not) before any image data is inflated.
Without the `png` feature the maps answer `unsupported_op`.
### bisect

(since 0.6.0) Cuts the whole object along a plane, like Blender's Bisect. `normal`
(required, non-zero) points to the "outer" side; `point` (default the
origin) is any point on the plane. Every edge whose ends lie on opposite
sides is split where it crosses (UVs, colours and skin weights are
interpolated), and every face across the plane is split along it.
`clear_inner` deletes the part behind the plane (against the normal),
`clear_outer` the part in front; with exactly one of them, `"fill":true`
closes each cut loop with one face (an annulus, where loops nest, and a
loop that touches itself, where the plane passes a saddle, are
triangulated). Where parts of the kept side touch only at one vertex, each
part gets its own copy of it, so the result stays closed. Fill faces are
tagged `cap` and selected. Vertices within `threshold` (default 0.0001,
Blender's default) of the plane count as on it, so a plane through
existing vertices splits nothing there. `threshold` is a distance in scene
units, whatever the object's size: lower it for objects smaller than about
0.01 (a centimetre), where 0.0001 is a visible part of the shape.

```json
{"op":"bisect","object":"vase","point":[0,0.4,0],"normal":[0,1,0],"clear_outer":true,"fill":true}
```

```json
{"op":"bisect","object":"box","normal":[0.3,1,0.2]}
```

Warnings: a plane that misses the object (nothing changed), `fill`
without exactly one cleared side (nothing filled), faces that could not be
split (too far from flat, or lying in the plane with threshold 0), and cut
loops left open: those that could not be filled without folds (the outline
crosses itself, where the object passes through itself, or lies on top of
itself), and those that run into a hole the object already had. Faces not
split and folds in an object that does not pass through itself happen
mostly with threshold 0 and a plane through existing vertices, where
rounding decides on which side a vertex falls. A cap that cannot be
checked for folds, because its concave outlines are too long (from about
8,000 to 11,000 vertices on, depending on the shape, all loops together)
or it has edges closer together than rounding, is made with a warning.
Rounding grows with the largest coordinate, so a tiny shape far from the origin (0.02 wide at height
10,000, say) can overlap itself unnoticed: move it nearer the origin
before cutting. Separate loops are not checked against each other: where separate
parts overlap, so do their caps.
Errors: `invalid_argument` for a zero or non-finite `normal`, a `point`
outside ±1e9, or a `threshold` outside 0..=1e9.

### edge_slide

(since 0.7.0) Slides edges along the edges beside them without changing the topology,
like Blender's Edge Slide. `edges` (vertex-id pairs; default the
selection's edges, for a face selection its border) form chains or closed
loops, at most two edges at a vertex. `factor` 1 takes the chain onto the
neighbour loop on the positive side, -1 onto the one on the other side,
0.5 half way. The positive side is the one towards `toward`; without it,
left of the first edge seen from outside. `even` keeps one distance to
the positive neighbour (`flipped`: the negative one), so the chain takes
that loop's shape. `clamp` (default true) stops at the neighbours.
UVs, colours, skin weights and shape keys stay where they are on the
surface (`correct_uv`, default true), on each side of a UV seam by itself.
Colours stay in the range of the corners they come from, and a vertex
keeps its integer layers. `toward` is a direction in scene space, whatever
transform or parent the object has.

```json
[
  {"op":"create_primitive","kind":"grid","name":"panel","nx":4,"ny":4,"size_x":4,"size_y":4},
  {"op":"edge_slide","object":"panel","edges":[[2,7],[7,12],[12,17],[17,22]],"factor":0.5,"toward":[1,0,0]}
]
```

Result adds `moved_vertices`. Warnings: vertices with no face on that side
(they stay). Errors: `invalid_argument` for `edges` (none, or more than two
at a vertex), `factor` (outside ±1000), `toward` (zero) and `flipped`
without `even`; `edge_not_found`.

### vertex_slide

(since 0.7.0) Slides vertices along one of their edges, like Blender's Vertex Slide.
Either `vertices` (default the selection's) with `toward`: each takes its
edge pointing most that way; or `edges` as `[vertex, end]` pairs. `factor`
0.5 goes half way to the edge's other end. `even` moves every vertex the
same distance (`factor` times the first one's edge length); `clamp` and
`correct_uv` as in `edge_slide`. An end that slides too does not matter:
every vertex goes along its edge as it was.

```json
[
  {"op":"create_primitive","kind":"cube","name":"wedge"},
  {"op":"vertex_slide","object":"wedge","edges":[[2,0],[6,4]],"factor":0.3}
]
```

Result adds `moved_vertices`. Errors: `invalid_argument` for `vertices` or
`toward` (missing, or given with `edges`), `edges` (a vertex with two
ends) and `factor`; `edge_not_found`.

### knife

(since 0.9.0) Cuts faces along a line of points, like Blender's Knife. Without
`direction` the line runs over the surface: every point is moved to the
nearest surface point, and between two points the cut goes straight on
over the faces. With `direction` the line is projected as if drawn in that
view, onto the visible faces, or with `"through":true` onto every layer.
Crossed edges are split and crossed faces divided; the line may pass
through vertices, run along edges, turn inside faces and cross itself
(`threshold`: how close counts as on; default 5 millionths of the size).
It is never less than four rounding steps of the mesh's coordinates, about
0.00005 at 100 from the origin and 0.015 at 30,000; what counts is where the
vertices are in the scene, which moving the object changes.
A part of a face thinner than about eight times that may merge with the line.
Without `through`, each piece of the line within a face is cut whole or not
at all: a cut does not stop where something in front begins. Of an open line
a piece is each straight stretch, and its middle must be in sight. Of a
closed line, or a cutter's outline, a piece runs from the face's outline (or
where the line crosses itself) to the next such place, bends included, and
is cut if at least half its length is in sight. The faces inside are selected
if at least half of each, as large as it looks, is in sight, but not a part
that goes on outside the line where a hidden piece was not cut. Both are measured
at some places: between 40% and 60% in sight it can go either way. Subdivide
first where that is too coarse.
An end inside a face is trimmed back to the last crossing; with
`"ends":"extend"` it is carried straight on to the face's outline, and
with `"join"` it stays where it is, joined to the outline by a helper edge.
A stretch drawn there and back that hangs on the rest by one end (such as the
way to a drawn point from which the line returns the same way) parts nothing
and is left out, with a warning.
`closed` joins the last point to the first and selects the faces inside
(over the surface: the smaller side; a line with less on one side than its
length times about six times `threshold` is refused, as it runs there and
back, is all at one place or follows the object's border). A closed line inside one face cuts
a hole in it, joined to the face's outline by helper edges, since a face
has one outline. New vertices interpolate UVs, weights and shape keys;
faces keep their material.

```json
[
  {"op":"create_primitive","kind":"cube","name":"crate"},
  {"op":"knife","object":"crate","points":[[-0.2,0.5,-0.2],[0.2,0.5,-0.2],[0,0.5,0.2]],"closed":true}
]
```

```json
{"op":"knife","object":"crate","points":[[-1,0.1,0],[1,0.2,0]],"direction":[0,0,-1],"through":true}
```

Result: `edges` along the line (new and existing), `new_vertices`,
`new_faces`. Warnings: nothing cut; loose ends trimmed; stretches drawn there and back
left out; how many parts are
narrower than the snapping distance (slivers), with the remedy (for a small
mesh far from the origin: move it nearer, cut, move it back); and by how
much the surface of a bent face moved, if over 1% of the object's size: such
a face is drawn as triangles, and its parts may be split into others, so
`triangulate` it first to keep its surface; and in how many places it is
not clear how the line goes on (as where faces seen edge-on join its pieces in
more ways than one), so that a piece may be missing. A mesh so far from the origin that the
rounding of its coordinates is an eighth of the snapping distance or more, and
that distance over a thousandth of its size, is warned of with every cut, with how
far off its points can be, in scene units: move it to the origin, cut, move it back. Errors: `invalid_argument` for `points` (fewer than 2, 3 when
closed, over 65536, a closed line round nothing, a way over the surface that runs into an open
border, or a line crossing faces over 1,048,576 or itself over 262,144
times; also over about 10,000 separate outlines in one face, fewer if they
are tangled or have loose ends to join: the steps a cut may take are limited,
to a few seconds, and counted, so the same cut is refused everywhere), `direction` (zero), `through` without `direction`, `threshold`.

### knife_project

(since 0.9.0) Cuts an object along another object's outline seen along `direction`,
like Blender's Knife Project: an open cutter's border edges, a closed
one's silhouette. `through` cuts every layer instead of only the visible
one (piece by piece, each if at least half its length is in sight, as in `knife`). The faces inside the outline are selected (ready to extrude, tag or
delete) and the cutter stays.

```json
[
  {"op":"create_primitive","kind":"cube","name":"door","size":[1,2,0.1]},
  {"op":"create_primitive","kind":"cylinder","name":"window","radius":0.3,"height":1,"segments":24},
  {"op":"transform","object":"window","target":"object","rotate_deg":[90,0,0]},
  {"op":"knife_project","object":"door","cutter":"window","direction":[0,0,-1],"through":true}
]
```

Result as for `knife`. Errors: `object_not_found`; `invalid_argument` for
`cutter` (the object itself, nothing to see from there, an outline narrower
than the snapping distance, or one over
65536 edges or as complex as `knife` refuses), `direction` and `threshold`.

### bridge

(since 0.6.0) Joins two open boundary loops with a band of faces, like Blender's Bridge
Edge Loops. Name the loops by a vertex on each (`"loops":[a, b]`), or leave
it out when the object has exactly two open loops. With `faces` (or, when
neither is given and the object does not have exactly two open loops, the
face selection), the faces must form two separate regions, each a patch
inside the surface with a one-loop outline: both are deleted (with their
inner vertices) and the two holes are bridged, as Blender's Bridge Edge
Loops does with faces selected (a tunnel through a box, a handle). The band is oriented
like the faces beside the first loop, so a tube cut in two closes again
with outward normals. Loops with the same vertex count get quads, paired at
the rotation with the least summed distance (`twist` shifts it); `cuts`
adds that many rings between them. Loops of different sizes are zipped by
arc length into triangles (quads between cut rings). The band is selected. Its corners take the UVs (and other corner
values) of the faces beside the loops, edge by edge, so each side of a UV
seam keeps its own; corners on cut rings interpolate between the two
loops'.

(since 0.7.0) `chains` joins two open runs of border edges instead of whole loops, each
given by its two end vertices (the shorter way round), or by more of its
vertices in order to say which way. `interpolation` shapes the cut rings:
`linear` (default) is straight, `path` leaves each loop along its axis (an
elbow between two pipe ends), `surface` goes on in the direction of the
faces beside the loops; `smoothness` (default 1: circular arcs where they
fit) sets how far they swing. `profile` grows the rings by that share of
their size in the middle (0.5: half as big again; below 0 pinches them),
rising as `profile_shape` says (the falloffs of `transform`'s
`proportional`). `"merge":true` welds the two loops (equal vertex counts)
instead, at `merge_at` (default 0.5: half way; 0 the first, 1 the second).

```json
[
  {"op":"create_primitive","kind":"cylinder","name":"cuff","capped":false},
  {"op":"bridge","object":"cuff","cuts":3}
]
```

```json
[
  {"op":"create_primitive","kind":"cylinder","name":"collar","capped":false,"segments":12},
  {"op":"bridge","object":"collar","loops":[0,12],"twist":1}
]
```

```json
[
  {"op":"create_primitive","kind":"cube","name":"block","size":2},
  {"op":"subdivide","object":"block","levels":2},
  {"op":"select","object":"block","select":{"in_box":{"min":[-0.4,-5,-0.4],"max":[0.4,5,0.4]}}},
  {"op":"bridge","object":"block","cuts":2}
]
```

```json
[
  {"op":"create_primitive","kind":"grid","name":"belt","nx":6,"ny":2,"size_x":6,"size_y":2},
  {"op":"bridge","object":"belt","chains":[[0,14],[6,20]],"cuts":6,"interpolation":"surface"}
]
```

Errors: `invalid_argument` for `loops` (a vertex not on an open loop, both
on one loop, or neither loops nor a face selection while the object has
other than two open loops), `faces` (given with `loops`; not two regions;
a region touching an open edge, ringing a hole or touching itself) and
`cuts` (above 64, or with `merge`), `chains` (fewer than two vertices, not
on one border, out of order or a whole loop; with `twist`), `merge` (loops
of different sizes), `merge_at`, `smoothness` and `profile`;
`face_not_found` for a face id that is not alive.

### fill

(since 0.6.0) Closes open boundary loops with faces, like Blender's Make Face (one
n-gon per loop, the default) or Fill (`"mode":"triangles"`, with `beauty`,
default true, flipping diagonals towards even triangles), or with a fan
of triangles around a new vertex at the mean of each loop
(`"mode":"fan"`, Blender's Make Face then Poke). `loops` names a vertex
on each loop to fill; without it every open loop is filled. With `ngon`
and `triangles`, a loop lying in the plane of a larger loop and inside
it (no edge touching its outline) is filled together with it, as a hole
in the face around it. A loop in an outline's plane that crosses it, or
lies inside it touching it (a shared vertex, say), is left open with a
warning, and so are that outline and its holes, since the caps would
overlap. This includes a loop that touches the outline only through the
outline itself (its vertices, or along its edges) but runs inside it
between them, and a copy of the outline; one that only meets it from
outside, at a vertex or along an edge, is fine (contact means exact
shared positions: a vertex set on a slanted outline edge is rounded off
it and counts as inside, leaving both open, or outside);
every other loop is filled along its own normal (each rim of an open tube gets
its own cap). `fan` fills every loop on its own. `triangles` refuses
(field `mode`) a loop over 2048 vertices; use `ngon` or `fan` there. An
outline with holes inside it is triangulated, taking time that grows
with the square of its vertices; past about 8000 vertices in all it is
left open, with a warning, as are all loops if there are too many to
sort into outlines and holes. New faces copy the material of the face beside them and
are selected. Their corners take the UVs (and other corner values) of the
faces around the loop, edge by edge (as Make Face does); a fan's centre
corners take the mean of the loop's.

```json
[
  {"op":"create_primitive","kind":"cylinder","name":"planter","capped":false},
  {"op":"fill","object":"planter","loops":[0],"mode":"triangles"}
]
```

```json
[
  {"op":"create_primitive","kind":"cylinder","name":"jar","capped":false},
  {"op":"fill","object":"jar","mode":"fan"}
]
```

Warnings: no open loops (nothing changed); loops that could not be
filled. Errors: `invalid_argument` for a vertex not on an open loop.

### grid_fill

(since 0.6.0) Fills one open loop with a grid of quads, like Blender's Grid Fill. The
loop needs an even number of vertices `n`; it is split into four sides of
`span`, `n/2 - span`, `span` and `n/2 - span` edges, starting `offset`
vertices along the loop, and the inside is a smooth (Coons) patch between
the sides: flat for a flat loop. `span` defaults to a quarter of the loop
(a square grid on a round hole). `loop_vertex` picks the loop; without it
the object must have exactly one open loop. The grid is selected. Corners
on the loop take the UVs of the faces around it; inner corners blend
them like the positions (a UV seam that crosses the hole is not kept
inside it).

```json
{"op":"grid_fill","object":"planter","span":4}
```

Errors: `invalid_argument` for an odd loop, fewer than 4 vertices, or a
`span` of 0 or at least half the loop, and for `loop_vertex` (not on an
open loop, or missing while the object has several loops).

### dissolve

(since 0.6.0) Removes edges or vertices and merges the faces around them, like
Blender's Dissolve Faces / Edges / Vertices. Give one of:

* `faces` (default: the face selection): every connected group of them
  becomes one face over the group's outline; inner vertices go.
* `edges` (vertex-id pairs): the faces on both sides of each edge merge.
* `vertices` (default when the selection is vertices): the faces around
  each vertex merge into one face without it; a vertex with only two
  edges is taken out of its faces' outlines instead (its edges join). On
  an open border the border then runs straight past it.

What happens to the layers: a merged face keeps the corners of the
outline it is made of, so UVs, corner colours and custom normals stay as
they were on every corner that remains (no new UVs are made, so a merged
face that spans a UV seam keeps the seam on its outline); corners at
removed vertices go with them. The merged face takes the face layers
(material) of the lowest-id face of its group. Removed vertices take
their vertex layers and skin weights with them; vertices that stay keep
theirs (shape-key offsets included). Where a two-edge vertex goes, its
two edges join into one, which is a marked UV seam (a sharp edge) when
both were; sharp edges that remain stay sharp. Merged faces are selected. A group
whose outline is not a single
loop (a ring around a hole) and vertices where separate groups of faces
touch are left as they were, with a warning.

```json
[
  {"op":"create_primitive","kind":"grid","name":"floor","nx":4,"ny":4,"size_x":4,"size_y":4},
  {"op":"dissolve","object":"floor","faces":[5,6,9,10]}
]
```

```json
{"op":"dissolve","object":"floor","vertices":[0]}
```

Errors: `invalid_argument` for more than one of faces, edges, vertices
or an empty list; `edge_not_found` for a pair that is not an edge.

### limited_dissolve

(since 0.6.0) Merges neighbouring faces that are flat to within `angle_deg` (default 5)
and removes two-edge vertices that lie within that angle of a straight
line, like Blender's Limited Dissolve: a subdivided box becomes a box of
6 faces again, flat areas of scans and boolean results become single
faces. Open boundary edges are never dissolved (Blender's "All
Boundaries" off); straight two-edge vertices go wherever they are, on
open boundaries too. Layers are kept as `dissolve` keeps them. (Since 0.7.0) `delimit`
lists borders to keep: `material`, `seam`, `sharp` (sharp edges and the
borders of flat-shaded faces), `uv` (where UVs or colours differ between
the two sides); a straight vertex where such a border ends, or where a UV
border bends, stays too. `normal` is accepted and always holds: faces
that share an edge here always agree on their outside.

```json
[
  {"op":"create_primitive","kind":"grid","name":"slab","nx":8,"ny":8,"size_x":2,"size_y":2},
  {"op":"limited_dissolve","object":"slab","angle_deg":5}
]
```

```json
[
  {"op":"create_primitive","kind":"grid","name":"mosaic","nx":4,"ny":4,"size_x":2,"size_y":2},
  {"op":"mark_seam","object":"mosaic","edges":[[2,7],[7,12],[12,17],[17,22]]},
  {"op":"limited_dissolve","object":"mosaic","delimit":["seam","material"]}
]
```

Errors: `invalid_argument` for an `angle_deg` outside 0..=180; `bad_json`
for an unknown `delimit` name.

## Batches

```json
[
  {"op":"create_primitive","kind":"cube","name":"a"},
  {"op":"select","object":"a","select":{"faces_facing":[0,1,0]}},
  {"op":"transform","object":"a","translate":[0,0.5,0]}
]
```

## Error codes

`meshforge ops --all` (or `meshforge::command::schema::ops_schema()`) gives
every op's fields with types, defaults and ranges, the selector keys and
these codes with their fields, generated from the parser.

| code | meaning |
|---|---|
| `parse` | not JSON, unknown `op`, unknown or missing field, wrong type; `field` is the full path of the bad key (`noise.seed`, `modifier.count`, `select.max_angle_deg`) and `expected` its type (`int`, `number[3]`, or for an unknown modifier type `one of subdivide, mirror, ...`; a number outside the field's bound adds it: `"expected":"int, count >= 1"` for `"count":-3`): `{"code":"parse","field":"noise.seed","expected":"int","message":"invalid command: noise.seed: invalid type: string \"x\", expected u32 (expected int)"}` |
| `unknown_object` | no such object; `available` lists the names |
| `object_exists` | the name is taken; `free_name` is one that is free (`"crate.1"`, `"crate.2"`, ...) |
| `face_not_found`, `vertex_not_found` | a bad id; the message gives the valid range |
| `edge_not_found` | the two vertices are not joined by an edge |
| `empty_selection` | the command needs a selection (or explicit ids) |
| `invalid_argument` | a value is out of range; `field` and `reason` say which, `valid_range` what is accepted (from the field's own bound where it has one: `set_modifier` `"set":{"count":-1}` gives `"field":"set.count","reason":"must be a whole number with count >= 1, got -1","valid_range":"count >= 1"`), `hint` what to do |
| `budget_exceeded` | the command (or import) would make more than `max_faces` faces in one object (`"limit_kind":"object"`), or with `"limit_kind":"total"` push all objects past `max_total_faces`; `estimated_faces`, `limit`, `field` (the argument to lower) and `hint`; nothing was allocated. `auto_weights` / `transfer_weights` use `"limit_kind":"weights"`: live vertices x deforming joints over a fixed cap of 67108864 (`estimated_faces` holds that product). `separate` uses `"limit_kind":"objects"` (objects it would create, cap 10000) and `triangulate` `"limit_kind":"triangulate_work"` (corner steps of non-convex faces, cap 268435456) |
| `not_implemented` | the op is part of the API but not in this build yet |
| `unsupported_op` | this meshforge build was compiled without the cargo feature the op needs (`boolean` needs `boolean`, `uv_unwrap` needs `uv`, `decimate` needs `decimate`); `op`, `feature` and `hint` say which; nothing changed |
| `op_failed` | the kernel refused the edit; `reason` says why |
| `check_failed` | a check's `require` was not met (`check_contacts`); `reason` says what, `failures` lists `{object, problem, detail, fix}` per object (`fix`: a ready command or batch), at most 100, any with a `fix` first: `failures_total` is there when it is cut and says how many there are; nothing changed, and a batch that ends in the check changes nothing either |
| `import`, `export` | file decoding / encoding failed |
| `unknown_checkpoint` | no checkpoint has that name; `available` lists them |
| `checkpoint_limit` | a new checkpoint would go over the checkpoint memory cap (`"limit_kind":"memory"`) or count (`"count"`); `would_hold`, `limit`, `checkpoints` (largest first); nothing changed, drop one with `drop_checkpoint` |
| `nothing_to_undo`, `nothing_to_redo` | the undo / redo history is empty |
| `internal` | a kernel bug; the command was rolled back |
