---
name: meshforge
description: Build, edit, rig and preview 3D meshes (game props, glTF assets) with the meshforge CLI or library using JSON commands. Use when asked to model an object, modify a .glb/.gltf/.obj, boolean or bevel geometry, unwrap UVs, decimate for LODs, auto-weight a mesh to a skeleton, or render a quick preview image of a mesh.
---

# meshforge

JSON-command modelling kernel, driven through a CLI session. More: AGENTS.md.

## Loop

1. `meshforge apply --session S.mfs -e '[<json>,...]'`. A failed batch
   changes nothing: fix it from `error.hint`, resend. `{"op":"undo"}` steps back.
2. Replies list only news (payloads, select counts, `warnings`), `applied`
   and `objects`: `tris`, `shells`, `boundary_loops` (0 = closed), `bbox`
   per changed object.
3. Ops not below: `meshforge ops OP1 OP2` (one line each); unknown fields
   are errors. Index: `meshforge ops`.
4. Look: `meshforge preview S.mfs -o v.png`. Magenta hatch = inside-out
   faces (`back_faces_visible` 0 when clean). `--style beauty`: a clean
   presentation render (no hatch, no depth cue).

Y up, front +Z, metres; a prop sits on y = 0. Every object is exported:
delete cutters. After `boolean`, `subdivide`, `decimate` ids change: select again.

## Common ops (`?` optional, `=` default)

- `create_primitive` kind, name?, center?=[0,0,0]. `cube`
  size?=1 or [x,y,z]; `cylinder`/`cone` (along Y) radius?=0.5 height?=1 segments?=16
  capped?=true; `uv_sphere` radius?=0.5; `torus` radius?=0.5
  minor_radius?=0.15; `capsule`
  radius?=0.25 height?=1; `grid` nx?=1 ny?=1 size_x?=1 size_y?=1 (XY).
  `{"op":"create_primitive","kind":"cube","name":"top","size":[1.2,0.05,0.8],"center":[0,0.75,0]}`
- `transform` object, target?=selection|object, translate?, rotate_deg?
  [x,y,z], scale? n or [x,y,z], pivot?=centroid|bbox_center|origin|[x,y,z];
  nothing selected: the whole object.
  `{"op":"transform","object":"top","target":"object","rotate_deg":[0,30,0],"pivot":"origin"}`
- `boolean` object, with, mode union|difference|intersection; closed
  operands; `with` stays: delete it. `tidy` object merges flat triangle
  fans (imports) into clean polygons; booleans do it already.
- `delete_object` object. `duplicate` object, name?, translate?.
- `set_material` object, name?, color? linear [r,g,b], target?=object|selection.
- `array` object, count, offset?=[1,0,0]; radial: axis "y", angle_deg?=360,
  rotate_copies?=true.
- `revolve` profile [[r,y],...], name?, segments?=24, axis?=y, caps?=true,
  center?. Axis to axis, or capped: closed.
- `select` object, select: one of faces_facing [x,y,z] (+within_deg=10),
  in_box {min,max}, tag ("top","side","cap"), all true,
  faces [ids], grow n, invert true; mode?=replace|add|subtract|intersect.
  `{"op":"select","object":"top","select":{"faces_facing":[0,1,0]}}`
  Then `extrude` object, distance; `inset` object, thickness, depth?; `bevel`
  object, width, segments?, select? {"sharper_than_deg":30} or
  `{"op":"bevel","object":"top","select":{"edges":"border","of":{"tag":"top"}},"width":0.02}`
- `query` object, include: list of counts, bbox, volume (adds area, closed),
  closed, validate, selection, tags. Bboxes: in `objects`.
  Final check: `{"op":"query","objects":"*","include":["volume","closed"]}`
- `pipe` path [[x,y,z],...], radius, name?, inner_radius?,
  smooth? n.
- `export_glb` path?, objects?.
- Rig: `auto_weights` objects, skeleton? or joints [{name,parent,head,tail}];
  `transfer_weights` object, from.
- Fit: `shrinkwrap` object, target, offset?; `snap_to_surface` object, target,
  align_normal?; `check_poke_through` object, against.
