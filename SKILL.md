---
name: meshforge
description: Build, edit, rig and preview 3D meshes (game props, glTF assets) with the meshforge CLI or library using JSON commands. Use when asked to model an object, modify a .glb/.gltf/.obj, boolean or bevel geometry, unwrap UVs, decimate for LODs, auto-weight a mesh to a skeleton, or render a quick preview image of a mesh.
---

# meshforge

JSON-command modelling kernel. More: AGENTS.md; any op's fields:
`meshforge ops OP`.

## Fastest path

1. Make: `meshforge make '{"kind":"barrel"}' -o out` (kinds: `asset`
   below, `car` (`vehicle`; its `style`: truck, bus, ...), `dog`, `cat`, `fox` (`animal`); else `{"name":"lamp","commands":[...]}`): GLB, far version,
   picture, check result. `make` makes the far version and writes the files
   by itself: no `far`, no `export_*` (an error) in a recipe.
2. Look at the PNG. Wrong? Edit the recipe, redo.
3. Exit 3: follow each `fix`. Exit 1: nothing written, see `error.hint`.
   Any file: `meshforge check F.glb`.

## Step by step

`meshforge apply --session S.mfs -e '[<json>,...]'`. A failed batch changes
nothing. `-o out.glb` exports. Look: `meshforge preview S.mfs -o v.png`
(magenta = inside out). Y up, front +Z, metres, props on y = 0. `boolean`,
`subdivide`, `decimate` change ids: select again.

## Common ops (`?` optional, `=` default)

- `asset` kind chair|table|stool|barrel|crate|house|fence|lamp_post|staircase|bridge|potion_bottle|sword|axe|shield|tree|rock|treasure_chest|lantern|boat|market_stall|well (seed?):
  a whole textured prop (`textures:false`: flat), closed parts on y = 0; size? [x,y,z] = its bbox, center?
  (base), rotate_deg?. Fields and part tags (`{"tag":"legs"}`):
  `meshforge ops asset`. `{"op":"asset","kind":"house","size":[6,5.5,5]}`
- `vehicle` style?=car|pickup|van|bus|truck|sports|tractor, color?
  "red"|"#rrggbb", length? (car 4.6), wheel_size?, cabin_height?,
  ride_height?, seed?, roof_rack?, spoiler?, spare_wheel?: a textured one
  facing +Z: `body` and its children `wheel_front_left` ... with their
  origins at the hubs. `{"op":"vehicle","color":"blue"}`
- `animal` species dog|cat|fox: a finished character (skin, coat
  texture, skeleton, idle and walk, far version). Dials 0..1, 0.5 =
  average: leg_length?, body_length?, girth?, muzzle_length?...; coat?,
  pattern?: `meshforge ops animal`. `{"op":"animal","species":"dog","leg_length":0.3}`
- `create_primitive` kind cube|cylinder|cone|uv_sphere|torus|capsule|grid,
  name?, center? (bbox centre); cube size? n or [x,y,z]; others radius?,
  height?, segments?, along Y.
  `{"op":"create_primitive","kind":"cube","name":"top","size":[1.2,0.05,0.8],"center":[0,0.75,0]}`
- `transform` object, target?=selection|object, translate?, rotate_deg?
  [x,y,z], scale?, pivot?=centroid|bbox_center|origin|[x,y,z].
- `boolean` object, with, mode union|difference|intersection (closed
  operands; delete `with` after). `delete_object` object; `duplicate`
  object, name?, translate?; `set_material` object, name?, color? linear [r,g,b].
- `array` object, count, offset?; radial: axis "y". `revolve` profile
  [[r,y],...] (closed axis to axis). `pipe` path [[x,y,z],...], radius.
- `select` object, select {faces_facing [x,y,z] | in_box {min,max} | tag |
  all true}, mode?=replace|add|subtract|intersect; then `extrude`
  distance, `inset` thickness, `bevel` width.
  `{"op":"select","object":"top","select":{"faces_facing":[0,1,0]}}`
- `query` object, include [counts,bbox,volume,closed,tags]; or objects "*",
  a table: include [counts,bbox,volume,closed,tags].
- `auto_weights` objects, joints [{name,parent,head,tail}]; `pose` object,
  rotations. `place` object, on, at? [x,z]. Every object exports: delete
  cutters. Finish: `{"op":"check_contacts","require":{"floating":0}}`.
