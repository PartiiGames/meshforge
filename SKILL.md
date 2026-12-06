---
name: meshforge
description: Build, edit, rig and preview 3D meshes (game props, glTF assets) with the meshforge CLI or library using JSON commands. Use when asked to model an object, modify a .glb/.gltf/.obj, boolean or bevel geometry, unwrap UVs, decimate for LODs, auto-weight a mesh to a skeleton, or render a quick preview image of a mesh.
---

# meshforge

JSON-command modelling kernel driven by a CLI session. More: AGENTS.md;
any op's fields: `meshforge ops OP` (unknown fields are errors).

## Loop

`meshforge apply --session S.mfs -e '[<json>,...]'`. A failed batch changes
nothing: fix it from `error.hint`. Replies: lines with news, `applied`, and
`objects` (`tris`, `shells`, `bbox`; `boundary_loops` only if open).
Look: `meshforge preview S.mfs -o v.png`. Y up, front +Z, metres, props on
y = 0. After `boolean`, `subdivide`, `decimate` ids change: select again.

## Common ops (`?` optional, `=` default)

- `asset` kind chair|table|barrel|crate|house: a whole prop, closed parts
  on y = 0. size? [x,y,z] = its bbox, center? (base), rotate_deg?; chair
  seat_height? back? arms?; table shape? rect|round; barrel hoops?=4;
  house floors? roof? gable|hip|flat windows?=2. Parts are tags
  (`{"tag":"legs"}`): `meshforge ops asset`.
  `{"op":"asset","kind":"house","size":[6,5.5,5]}`
- `create_primitive` kind cube|cylinder|cone|uv_sphere|torus|capsule|grid,
  name?, center? (bbox centre); cube size? n or [x,y,z]; round ones
  radius?=0.5 height?=1 segments?=16, along Y.
  `{"op":"create_primitive","kind":"cube","name":"top","size":[1.2,0.05,0.8],"center":[0,0.75,0]}`
- `transform` object, translate?, rotate_deg? [x,y,z], scale?,
  pivot?=centroid|origin|[x,y,z]: the selection, else the whole object.
- `boolean` object, with, mode union|difference|intersection (closed
  operands; delete `with` after). `delete_object` object; `duplicate`
  object, name?, translate?; `set_material` object, name?, color? [r,g,b].
- `array` object, count, offset?; radial: axis "y". `revolve` profile
  [[r,y],...] (closed axis to axis). `pipe` path [[x,y,z],...], radius.
- `select` object, select {faces_facing [x,y,z] | in_box {min,max} | tag |
  all}; then `extrude` distance, `inset` thickness, `bevel` width.
  `{"op":"select","object":"top","select":{"faces_facing":[0,1,0]}}`
- `query` object or objects "*", include [counts,bbox,volume,closed,tags].
- `auto_weights` objects, joints [{name,parent,head,tail}]; `pose` object,
  rotations. `place` object, on, at? [x,z]. Every object exports: delete
  cutters.
