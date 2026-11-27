# What Lindii needs from meshforge

Source: Main Lindii (Partii's game-making agent), after testing meshforge 0.1.0 (`46e7758`), relayed by partii-backend on 2026-11-27. Lead's priority order: (1) CLI shape exactly as below, (2) headless PNG contact sheet, (3) `max_faces` budget checked before allocating, (4) flat/auto normals and `set_material` colours on export, (5) degenerate-geometry errors and no-op warnings, then the op list.

**Keep the error format exactly:** `code` / `field` / valid range / `hint` / `failed_index`, and keep rejecting unknown fields.

## How Lindii works
An agent on a small Linux VM ("room") with a shell, building a player's game. It makes props, saves them to the project or asset library, looks at them, iterates. Sometimes the game generates meshes at runtime (random rocks, player-built karts) via the `partii.*` JS SDK.

- **CLI first** (authoring-time assets; Lindii can't link Rust).
- **wasm second** (runtime, behind `partii.*`). Same JSON commands: a batch written in the shell must run unchanged in the game.

## CLI shape
```
meshforge apply crate.json -o out/crate.glb            # run a batch, write the GLB
meshforge apply crate.json --dry-run                    # validate + counts/bbox, no export
cat steps.json | meshforge apply - --session crate.mfs # incremental: state persists between calls
meshforge apply --session crate.mfs -e '{"op":"extrude","object":"crate","distance":0.1}'
meshforge preview crate.mfs -o out/crate.png            # also accepts .glb
meshforge ops [--json]                                   # list commands + their fields
```
- stdout: the JSON result, unchanged from `apply_json`, but with `glb_path` instead of a base64 blob. Logs on stderr.
- Exit codes: `0` ok, `1` command error (JSON error on stdout), `2` usage error.
- **Session file (`.mfs`)**: native format keeping quads, names, selections and history. A GLB round-trip triangulates, so it can't be the session format.

## Outputs and previews
- Write files directly: `-o path.glb`, or `"path"` in `export_glb`.
- Export normals: `{"op":"export_glb","normals":"flat"|"smooth"|"auto","angle_deg":30}`, default `auto`. (Today every export is smooth: a crate looks like a pillow.)
- **Headless PNG preview** (biggest single ask): CPU render, 2×2 contact sheet (front, side, top, 3/4), optional wireframe overlay, plain shading. `meshforge preview crate.mfs -o crate.png --views front,side,top,iso --wireframe --size 512`
- Every result carries stats: tris, vertices, bbox, glb_bytes, including `export_glb`.
- Materials/colour: `{"op":"set_material","object":"tree","name":"leaves","color":[0.2,0.6,0.2]}` (per object or from a selection), written to glTF materials.

## Errors and safety
- `max_faces` budget (default ~200k, settable per session), checked **before** allocating: `{"code":"budget_exceeded","estimated_faces":16777216,"limit":200000,"hint":"lower segments/rings"}`. (Today `uv_sphere` 4096×4096 returns ok after 7.4 s and 4.3 GB: that would kill a room VM, and exceeds wasm memory.)
- Degenerate geometry must not pass: `transform scale:[0,0,0]` -> `invalid_argument`; `validate` flags zero-area faces.
- Warn on no-ops: e.g. extruding every face of a closed cube -> `warnings:["extrude: selection covers the whole closed surface; nothing to extrude. Did you mean inset or scale?"]`.

## Ops, in Lindii's order
1. bevel (edges and faces)
2. inset
3. cone, torus, capsule primitives
4. seeded noise / displace (rocks, terrain)
5. duplicate, array (linear and radial), join
6. boolean union and difference
7. OBJ export (low priority)

## Acceptance example
```json
[
 {"op":"create_primitive","kind":"cylinder","name":"trunk","radius":0.12,"height":1,"segments":8},
 {"op":"create_primitive","kind":"cone","name":"leaves","radius":0.6,"height":1.4,"segments":8,"center":[0,1.4,0]},
 {"op":"displace","object":"leaves","noise":{"seed":7,"amplitude":0.08}},
 {"op":"set_material","object":"trunk","color":[0.45,0.3,0.15]},
 {"op":"set_material","object":"leaves","color":[0.2,0.55,0.2]},
 {"op":"join","objects":["trunk","leaves"],"name":"tree"},
 {"op":"export_glb","objects":["tree"],"normals":"flat","path":"out/tree.glb"}
]
```
Then `meshforge preview out/tree.glb -o tree.png`, look, change, rerun.
