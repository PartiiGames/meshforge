---
name: meshforge
description: Build, edit, rig and preview 3D meshes (game props, glTF assets) with the meshforge CLI or library using JSON commands. Use when asked to model an object, modify a .glb/.gltf/.obj, boolean or bevel geometry, unwrap UVs, decimate for LODs, auto-weight a mesh to a skeleton, or render a quick preview image of a mesh.
---

# meshforge

meshforge is a CPU-only modelling kernel driven by JSON commands. The same
commands work in the `meshforge` CLI, in Rust (`meshforge::command::Session`)
and in JavaScript (npm `meshforge`). Full guide: AGENTS.md; reference:
docs/command-api.md and docs/cli.md.

## Setup

```sh
meshforge --version || cargo install meshforge-cli
```

## Loop

1. `meshforge ops` once: every op, typed fields, defaults, ranges, examples.
   Unknown fields are errors; never guess a field name.
2. Keep state in a session file and send small batches:
   `meshforge apply --session NAME.mfs -e '<json command or array>'`.
3. Select by meaning, then edit the selection:
   `{"op":"select","object":"o","select":{"faces_facing":[0,1,0]}}` then
   `{"op":"extrude","object":"o","distance":0.2}` (the new caps are selected).
4. Read the reply: `ok`, `counts`, `stats.bbox`, `selection.count`,
   `warnings`. Batches reply brief by default (one line per command plus an
   `objects` summary: `tris`, `shells`, `boundary_loops`, `bbox`); `--full`
   gives every field. On `"ok":false`, nothing changed: follow `error.hint`.
5. Look: `meshforge preview NAME.mfs -o shot.png` (4 views; magenta hatching
   = back faces, should be 0 on a closed prop). Open the PNG and check it.
6. Fix with `{"op":"undo"}` rather than stacking corrections.
7. Write: `meshforge apply --session NAME.mfs -o out.glb`, then
   `meshforge validate out.glb --text`.

## Rules of thumb

- Y up, front faces +Z, metres. A prop sits on y = 0.
- Build from closed primitives (cube, cylinder, uv_sphere, cone, torus,
  capsule); `boolean` needs closed operands.
- Bevel hard edges (`"select":{"sharper_than_deg":30}`) for a finished look;
  `set_material` with a linear `color` per part.
- Budgets: 200k faces per object, 1M per session by default; a
  `budget_exceeded` error names the `field` to lower. Phone games: about 5k
  faces per object.
- After `boolean`, `subdivide` or `decimate` ids are renumbered: select again.
- Skinning: `meshforge weights model.glb --skeleton-from rig.glb -o out.glb`;
  `meshforge transfer skinned.glb item.glb -o item_skinned.glb`.
  In a session (re-rig after edits): ops `create_skeleton`, `auto_weights`, `transfer_weights`.

## Example: a crate with a recessed lid

```sh
meshforge apply --session crate.mfs -e '[
  {"op":"create_primitive","kind":"cube","name":"crate"},
  {"op":"bevel","object":"crate","select":{"sharper_than_deg":30},"width":0.04,"segments":2},
  {"op":"set_material","object":"crate","name":"wood","color":[0.55,0.38,0.2]},
  {"op":"select","object":"crate","select":{"faces_facing":[0,1,0]}},
  {"op":"inset","object":"crate","thickness":0.1,"depth":-0.05}
]'
meshforge preview crate.mfs -o crate.png
meshforge apply --session crate.mfs -o crate.glb
```
