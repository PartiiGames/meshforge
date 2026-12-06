---
name: meshforge
description: Build, edit, rig and preview 3D meshes (game props, glTF assets) with the meshforge CLI or library using JSON commands. Use when asked to model an object, modify a .glb/.gltf/.obj, boolean or bevel geometry, unwrap UVs, decimate for LODs, auto-weight a mesh to a skeleton, or render a quick preview image of a mesh.
---

# meshforge

JSON-command modelling kernel driven by a CLI session. More: AGENTS.md.

## Loop

1. `meshforge apply --session S.mfs -e '[<json>,...]'`. A failed batch
   changes nothing: fix it from `error.hint`, resend. `{"op":"undo"}` undoes.
2. Replies list only news (payloads, select counts, `warnings`), `applied`
   and `objects`: `tris`, `shells`, `bbox` per changed object, plus
   `boundary_loops` only when it is open (absent = closed).
3. Other ops: `meshforge ops OP1 OP2`; index: `meshforge ops`. Unknown
   fields are errors.
4. Look: `meshforge preview S.mfs -o v.png`. Magenta hatch = inside-out
   faces (`back_faces_visible` 0 when clean). `--style beauty`: a clean
   render; `--skeleton`: bones.

Y up, front +Z, metres; props sit on y = 0. After `boolean`, `subdivide`,
`decimate` ids change: select again.

## Common ops (`?` optional, `=` default)

- `asset` kind chair|table|barrel|crate|house: a whole prop in one call,
  closed parts on y = 0, UVs, materials. size? [x,y,z] = its bbox,
  center? (base), rotate_deg?. chair seat_height? back?=true arms?;
  table shape?=rect|round apron?; barrel hoops?=4 bulge?=0.15; crate
  braces?; house floors?=1 roof?=gable|hip|flat door? windows?=2 (per
  floor, front + back) chimney?. Parts are tags: chair seat legs backrest
  arms, table tabletop legs apron, barrel body lid hoops, crate body frame
  braces, house walls roof door windows chimney.
  `{"op":"asset","kind":"house","size":[6,5.5,5]}`
- `create_primitive` kind, name?, center?=[0,0,0]. `cube`
  size?=1 or [x,y,z]; `cylinder`/`cone` (along Y) radius?=0.5 height?=1 segments?=16
  capped?=true; `uv_sphere` radius?=0.5; `torus` radius?=0.5 minor_radius?=0.15;
  `capsule` radius?=0.25 height?=1; `grid` nx?=1 ny?=1 size_x?=1 size_y?=1 (XY).
  `{"op":"create_primitive","kind":"cube","name":"top","size":[1.2,0.05,0.8],"center":[0,0.75,0]}`
- `transform` object, target?=selection|object, translate?, rotate_deg?
  [x,y,z], scale? n or [x,y,z], pivot?=centroid|bbox_center|origin|[x,y,z];
  nothing selected: the whole object.
  `{"op":"transform","object":"top","target":"object","rotate_deg":[0,30,0]}`
- `boolean` object, with, mode union|difference|intersection; closed
  operands; `with` stays: delete it.
- `delete_object` object. `duplicate` object, name?, translate?.
- `set_material` object, name?, color? linear [r,g,b], target?=object|selection.
- `array` object, count, offset?=[1,0,0]; radial: axis "y", angle_deg?=360,
  rotate_copies?=true.
- `revolve` profile [[r,y],...], name?, segments?=24, axis?=y, caps?=true,
  center?. Axis to axis, or capped: closed.
- `select` object, select: one of faces_facing [x,y,z], in_box {min,max},
  tag ("top","side","cap"), all true, faces [ids], grow n, invert true;
  mode?=replace|add|subtract|intersect.
  `{"op":"select","object":"top","select":{"faces_facing":[0,1,0]}}`
  Then `extrude` object, distance; `inset` object, thickness, depth?; `bevel`
  object, width, segments?, select? {"sharper_than_deg":30} or
  `{"op":"bevel","object":"top","select":{"edges":"border","of":{"tag":"top"}},"width":0.02}`
- `query` object or objects "*", include [counts,bbox,volume,closed,
  validate,selection,tags].
- `pipe` path [[x,y,z],...], radius, name?, inner_radius?,
  smooth? n.
- `export_glb` path?, objects?.
- Rig: `auto_weights` objects, skeleton? or joints [{name,parent,head,tail}];
  `transfer_weights` object, from; `pose` object, rotations {"knee":[60,0,0]}
  or reset.
- Fit: `shrinkwrap`/`snap_to_surface` object, target; `check_poke_through`
  object, against.
- `place` object, on, at? [x,z], sink?, contact?=full|first;
  `align` object, to, axis, mode?/target_mode?.
- Finish: `{"op":"check_contacts","require":{"floating":0}}` (ground: terrain).
  All objects export: delete cutters, helpers.
