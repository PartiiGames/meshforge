---
name: meshforge
description: Build, edit, rig and preview 3D meshes (game props, glTF assets) with the meshforge CLI or library using JSON commands. Use when asked to model an object, modify a .glb/.gltf/.obj, boolean or bevel geometry, unwrap UVs, decimate for LODs, auto-weight a mesh to a skeleton, or render a quick preview image of a mesh.
---

# meshforge

JSON-command modelling kernel: CLI (`cargo install meshforge-cli`), Rust
`meshforge::command::Session`, npm `meshforge`. More: AGENTS.md, docs/command-api.md.

## Loop

1. `meshforge apply --session S.mfs -e '[<json>,...]'`. A failed batch
   changes nothing: fix it from `error.hint`, resend.
2. The reply lists only lines with news (payloads, select counts, `warnings`),
   `applied` (commands run) and `objects`: `tris`, `shells`,
   `boundary_loops` (0 = closed), `bbox` per object touched. `--full`: all.
3. Ops not below: `meshforge ops OP1 OP2 --sig` (one line each); unknown
   fields are errors. Index: `meshforge ops`.
4. `meshforge preview S.mfs -o shot.png` (magenta: back faces); write with
   `meshforge apply --session S.mfs -o out.glb`; `{"op":"undo"}` steps back.

Y up, front +Z, metres; a prop sits on y = 0. Every object is exported:
delete cutters. After `boolean`, `subdivide`, `decimate` ids change: select again.

## Common ops (`?` optional, `=` default)

- `create_primitive` kind, name?, center?=[0,0,0] (bbox centre). `cube`
  size?=1 or [x,y,z]; `cylinder`/`cone` (along Y) radius?=0.5 height?=1 segments?=16
  capped?=true; `uv_sphere` radius?=0.5 segments?=16 rings?=8; `torus`
  radius?=0.5 minor_radius?=0.15 segments?=24 rings?=12; `capsule`
  radius?=0.25 height?=1; `grid` nx?=1 ny?=1 size_x?=1 size_y?=1 (XY plane). Other
  kinds' fields are errors.
  `{"op":"create_primitive","kind":"cube","name":"top","size":[1.2,0.05,0.8],"center":[0,0.75,0]}`
- `transform` object, target?=selection|object, translate?, rotate_deg?
  [x,y,z], scale? n or [x,y,z], pivot?=centroid|bbox_center|origin|[x,y,z];
  scale, rotate, then translate; nothing selected: the whole object.
  `{"op":"transform","object":"top","target":"object","rotate_deg":[0,30,0],"translate":[0,0.75,0],"pivot":"origin"}`
- `boolean` object, with, mode union|difference|intersection; closed
  operands; `with` stays: delete it.
- `delete_object` object. `duplicate` object, name?, translate?.
- `set_material` object, name?, color? linear [r,g,b], metallic?=0,
  roughness?=0.8, target?=object|selection.
- `array` object, count, offset?=[1,0,0]; radial: axis "y", angle_deg?=360,
  center?=[0,0,0], rotate_copies?=true. Copies stay in one object.
- `revolve` profile [[r,y],...], name?, segments?=24, axis?=y, caps?=true,
  center?. Axis to axis, or capped: a closed solid.
- `select` object, select: one of faces_facing [x,y,z] (+within_deg=10),
  in_box {min,max}, tag ("top", "side", "cap", "extruded"), all true,
  faces [ids], grow n, invert true; mode?=replace|add|subtract|intersect.
  Then `extrude` object, distance; `inset` object, thickness, depth?; `bevel`
  object, width, segments?, select? {"sharper_than_deg":30}.
- `query` object, include ["counts","bbox","volume"] (+area, closed);
  `export_glb` objects?, path?, normals?=auto|flat|smooth.
- Rig: `auto_weights` objects, skeleton? or joints [{name,parent,head,tail}];
  `transfer_weights` object, from. Files: `meshforge weights --help`.
