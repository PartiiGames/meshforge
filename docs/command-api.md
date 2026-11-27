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
* **You do not need ids.** Use `select` to name geometry by direction,
  region or topology (`{"faces_facing":[0,1,0]}` = the upward-facing faces),
  then run edit commands without `faces` / `vertices`; they act on the
  current selection.
* Commands that create faces select the new ones where it makes sense
  (extrude selects the extruded caps), so the next `transform` moves them.
* **Undo** covers every command that changes geometry or objects. `select`
  and `query` are not recorded. Undo restores the selection that went with
  the geometry.
* Stored normals are dropped when geometry changes and are recomputed
  (smooth) on export. Hard edges from an imported file do not survive an
  edit yet.

### What every result contains

| field | when |
|---|---|
| `op` | always |
| `object` | the object acted on |
| `created_objects`, `deleted_objects` | objects added / removed |
| `changed_objects` | objects whose geometry changed (a viewer redraws these) |
| `new_faces`, `new_vertices` | ids created by this command |
| `deleted_faces`, `deleted_vertices` | ids deleted by this command |
| `ids_truncated` | an id list above was cut at 4096 entries (counts stay exact) |
| `moved_vertices` | `transform`: how many vertices moved |
| `counts` | `{vertices, edges, faces}` of `object` afterwards |
| `selection` | `{domain, count, ids}` of `object` afterwards |
| `query`, `glb_base64`, `glb_bytes` | output of `query` / `export_glb` |
| `reverted`, `reapplied` | `undo`: labels of the steps reverted; `redo`: labels of the steps re-applied |
| `history` | `{undo, redo}`: steps available |
| `warnings` | non-fatal notes (repairs on import, ...) |

Fields that do not apply are left out.

## Commands

Every `json` block below is a complete, valid command. Optional fields
show their default in the description.

### create_primitive

Adds an object. `kind`: `cube` (`size` 1), `grid` (`nx` 1, `ny` 1,
`size_x` 1, `size_y` 1; lies in XY facing +Z), `uv_sphere` (`radius` 0.5,
`segments` 16, `rings` 8), `cylinder` along Y (`radius` 0.5, `height` 1,
`segments` 16, `capped` true). `center` moves it (default origin). `name`
defaults to the kind, made unique (`cube`, `cube.1`, ...). Passing a
parameter the kind does not take is an error.

```json
{"op":"create_primitive","kind":"cube","name":"box","size":2}
```

```json
{"op":"create_primitive","kind":"cylinder","name":"pillar","radius":0.25,"height":3,"segments":24,"center":[2,1.5,0]}
```

Result: `{"op":"create_primitive","object":"box","created_objects":["box"],"changed_objects":["box"],"counts":{"vertices":8,"edges":12,"faces":6},"selection":{"domain":"faces","count":0,"ids":[]},"history":{"undo":1,"redo":0}}`

A cube's faces are 0: -Z, 1: +Z, 2: -Y (bottom), 3: +Y (top), 4: -X, 5: +X.
Rather than relying on that, select by direction.

### delete_object

```json
{"op":"delete_object","object":"pillar"}
```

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

Result: `{"op":"select","object":"box","counts":{...},"selection":{"domain":"faces","count":1,"ids":[3]},...}`

### transform

Scales, then rotates (Euler degrees, X then Y then Z), then translates
vertices about a `pivot`: `centroid` (default; mean of the moved vertices),
`bbox_center`, `origin`, or a point `[x,y,z]`. What moves: `faces` (their
vertices) or `vertices` if given, else `target`: `selection` (default; an
error if nothing is selected) or `object`. `scale` is a number or `[x,y,z]`.

```json
{"op":"transform","object":"box","translate":[0,0.5,0]}
```

```json
{"op":"transform","object":"box","target":"object","rotate_deg":[0,45,0],"scale":[1,2,1],"pivot":"origin"}
```

```json
{"op":"transform","object":"box","faces":[3],"scale":0.5}
```

Result adds `moved_vertices`.

### extrude

Region-extrudes faces (default: the face selection) along their normals by
`distance` (negative = inwards). Selects the extruded caps.

```json
{"op":"extrude","object":"box","faces":[3],"distance":0.2}
```

Result: `new_faces` (caps and sides), `new_vertices`, `selection` = caps.

### loop_cut

Inserts `cuts` (default 1, up to 64) edge loops across the ring of quads
through an edge. Name the edge by two vertex ids that are consecutive in a
face (`query` with `"include":["faces"]` lists each face's vertices).

```json
{"op":"loop_cut","object":"box","edge":[0,2],"cuts":2}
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
`merge_distance` (default 0.0001).

```json
{"op":"mirror","object":"box","axis":"x","merge_distance":0.001}
```

### merge_by_distance

Welds vertices closer than `distance`. Restricted to `vertices` if given,
else to the current selection's vertices, else applies to all vertices.

```json
{"op":"merge_by_distance","object":"box","distance":0.0001}
```

### delete_faces

Deletes faces (default: the face selection). Edges left without faces go
too, and so do vertices left without edges unless
`keep_isolated_vertices` is true.

```json
{"op":"delete_faces","object":"box","faces":[3]}
```

Result: `deleted_faces`, `deleted_vertices` (ids of everything removed).

### query

Reads information without changing anything. `include` lists any of:
`counts` (live and slot counts, triangles, shells, boundary loops; 0 loops =
closed), `bbox`, `selection`, `faces` (id, centroid, normal, area, vertex
ids), `vertices` (id, position), `validate`, `objects` (every object and
skeleton). Default: `["counts","bbox","selection"]`, or `["objects"]` when
no `object` is given. `faces` / `vertices` details cover the given ids, else
the selection, else everything, up to `limit` (256).

```json
{"op":"query","object":"box","include":["counts","bbox","faces"],"limit":50}
```

```json
{"op":"query"}
```

Result: `{"op":"query","object":"box","counts":{...},"query":{"counts":{"vertices":8,"edges":12,"faces":6,"triangles":12,"vertex_slots":8,"face_slots":6,"shells":1,"boundary_loops":0},"bbox":{"min":[-1,-1,-1],"max":[1,1,1],"center":[0,0,0],"size":[2,2,2]},"faces":[{"id":0,"centroid":[0,0,-1],"normal":[0,0,-1],"area":4,"vertices":[0,2,3,1]},...]},...}`

### import_gltf

Imports `.glb` or `.gltf` (embedded buffers) given as base64 (a
`data:...;base64,` prefix is fine). Each mesh node becomes an object, each
skin a skeleton. `name` names a single object, or prefixes several
(`name/node`); default: the node names.

```json
{"op":"import_gltf","data":"Z2xURgIAAAA...","name":"hero"}
```

Result: `created_objects`, and `counts` for a single object; `warnings` list
repairs (non-manifold edges cut, vertices split).

### import_obj

Imports Wavefront OBJ text given as base64, as one object (default name
`obj`).

```json
{"op":"import_obj","data":"diAwIDAgMAp2IDEgMCAwCnYgMSAxIDAKdiAwIDEgMApmIDEgMiAzIDQK","name":"quad"}
```

### export_glb

Exports `objects` (default all) with their skeletons as binary glTF.

```json
{"op":"export_glb","objects":["box"]}
```

Result: `{"op":"export_glb","glb_base64":"Z2xURgIAAAA...","glb_bytes":1684,...}`

### undo / redo

Reverts or re-applies the last `steps` (default 1) recorded commands. The
history is bounded (256 steps and about 256 MB of snapshots by default; the
oldest steps are dropped first).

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
copied from the source face. Every id of `object` is renumbered and its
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
Errors: `op_failed` if an operand is open or intersects itself;
`invalid_argument` (field `with`) if the result could exceed the face limit.

## Batches

```json
[
  {"op":"create_primitive","kind":"cube","name":"a"},
  {"op":"select","object":"a","select":{"faces_facing":[0,1,0]}},
  {"op":"transform","object":"a","translate":[0,0.5,0]}
]
```

## Error codes

`meshforge ops --json` (or `meshforge::command::schema::ops_schema()`) gives
every op's fields with types, defaults and ranges, the selector keys and
these codes with their fields, generated from the parser.

| code | meaning |
|---|---|
| `parse` | not JSON, unknown `op`, unknown or missing field, wrong type |
| `unknown_object` | no such object; `available` lists the names |
| `object_exists` | the name is taken |
| `face_not_found`, `vertex_not_found` | a bad id; the message gives the valid range |
| `edge_not_found` | the two vertices are not joined by an edge |
| `empty_selection` | the command needs a selection (or explicit ids) |
| `invalid_argument` | a value is out of range; `field` and `reason` say which |
| `not_implemented` | the op is part of the API but not in this build yet |
| `op_failed` | the kernel refused the edit; `reason` says why |
| `import`, `export` | file decoding / encoding failed |
| `nothing_to_undo`, `nothing_to_redo` | the undo / redo history is empty |
| `internal` | a kernel bug; the command was rolled back |
