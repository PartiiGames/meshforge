# meshforge CLI

This page is for agents working in a shell (and the people writing them).
The `meshforge` binary drives the same JSON command API as the Rust library
and the wasm build (`docs/command-api.md`): a batch you write here runs
unchanged in the browser.

Build it with `cargo build --release -p meshforge-cli`; the binary is
`target/release/meshforge`. It is pure Rust with no C dependencies.

## Quickstart

```sh
meshforge ops                                    # every command, its fields, an example
meshforge apply -e '{"op":"create_primitive","kind":"cube","name":"crate"}' -o crate.glb
meshforge preview crate.glb -o crate.png         # look at it
meshforge info crate.glb                         # counts, bbox, skins, attributes
```

To make many small edits, keep the state in a session file:

```sh
meshforge apply --session crate.mfs -e '{"op":"create_primitive","kind":"cube","name":"crate"}'
meshforge apply --session crate.mfs -e '{"op":"select","object":"crate","select":{"faces_facing":[0,1,0]}}'
meshforge apply --session crate.mfs -e '{"op":"extrude","object":"crate","distance":0.1}'
meshforge preview crate.mfs -o crate.png --wireframe
meshforge apply --session crate.mfs -o crate.glb   # write the asset when it looks right
```

## Output and exit codes

* `meshforge apply` always prints **one JSON object on stdout**: the reply of
  `Session::apply_json`, unchanged, except that exported files are written to
  disk and reported as `glb_path` (plus `glb_bytes`) instead of a base64
  blob. Logs (one line per command, warnings) go to **stderr**.
* Every other subcommand prints text by default, or one JSON object with
  `--json`.
* On failure the JSON is `{"ok":false,"error":{"code","message","hint",...}}`,
  with the API's own error fields (`field`, `reason`, `available`, `face`,
  `faces`, ...) and, for a batch, `results` (what succeeded) and
  `failed_index`. stderr shows the same message and a `fix:` line.

| exit | meaning |
|---|---|
| 0 | ok |
| 1 | a command failed, or a file could not be read, decoded or written (`code` says which: `parse`, `face_not_found`, `io`, ...). The JSON error is on stdout. |
| 2 | usage error: unknown flag, bad `--views`, wrong output extension, ... |

Every error says how to fix it. Examples:

```text
error: face 99 does not exist; mesh 'box' has 6 faces (ids 0..5)
  fix: Run 'meshforge apply - --in box.glb' with {"op":"query","object":"box","include":["faces"]} on stdin to list faces, or select by direction instead of ids: {"op":"select","object":"box","select":{"faces_facing":[0,1,0]}}

error: invalid command: unknown variant `extrud`, expected one of `create_primitive`, ...
  fix: did you mean 'extrude'? Valid ops: create_primitive, delete_object, extrude, ...

error: invalid command: unknown field `distanse`, expected one of `object`, `faces`, `distance`
  fix: did you mean 'distance'? Valid fields here: object, faces, distance. ...

error: malformed JSON in <stdin> at line 3, column 11: expected value at line 3 column 11
  {"op": 'query'}
         ^
  fix: JSON strings need double quotes ("), not single quotes
```

## Commands

### apply (alias: run)

```
meshforge apply [FILE|-] [-e JSON]... [--in [NAME=]PATH]... [-o OUT.glb|OUT.obj]
                [--session FILE.mfs] [--dry-run] [--object NAME] [--max-faces N]
                [--preview OUT.png] [--keep-base64]
```

* Commands come from `FILE`, `-` (stdin) and/or `-e '<json>'` (repeatable,
  applied after FILE). Each is one command object or an array; together they
  run as one batch, which stops at the first failure. Earlier commands stay
  applied (and are saved to `--session`); `-o` is not written.
* `--in chair.glb` loads a file first, as object `chair` (the file stem);
  `--in seat=chair.glb` names it `seat`. A glTF with several meshes keeps
  its node names. `.glb`, `.gltf` (with its `.bin`) and `.obj` are read.
* A command that needs `"object"` and leaves it out gets `--object NAME`, or
  the session's only object if there is exactly one. (Asked from the API's
  deserializer, so this works for new ops too.)
* `-o out.glb` writes every object after the batch. `-o out.obj` writes OBJ,
  which keeps quads (no skins or materials).
* `{"op":"export_glb","path":"out/x.glb"}` writes that file; the result has
  `glb_path` and `glb_bytes`. An `export_glb` without `path` has its base64
  elided unless `--keep-base64`.
* `--dry-run` applies everything in memory and adds
  `"dry_run":{"objects":[{"name","counts","bbox"}]}`; nothing is written
  (no `-o`, no export paths, no session save).
* `--max-faces N` sets the session's face budget and stores it in the session
  file. The check itself is done by the core before each op allocates
  (`"code":"budget_exceeded"`); see "Notes".

```sh
meshforge apply crate.json -o out/crate.glb
meshforge apply crate.json --dry-run
cat steps.json | meshforge apply - --session crate.mfs
meshforge apply --session crate.mfs -e '{"op":"extrude","object":"crate","distance":0.1}'
meshforge apply --in model.obj -o model.glb       # convert, no commands
```

Reply (abridged):

```json
{"ok":true,"results":[{"op":"create_primitive","object":"crate","created_objects":["crate"],"counts":{"vertices":8,"edges":12,"faces":6},...}],"glb_path":"out/crate.glb","glb_bytes":1584}
```

### Session files (`.mfs`)

`--session crate.mfs` creates the file if it is missing and updates it after
every successful call. A GLB round trip triangulates (glTF stores triangles),
so the session is meshforge's own format: a JSON log of every state-changing
command (file imports embedded), replayed through the command API on load.
The kernel is deterministic, so replay restores the exact state: quads,
object names, face and vertex ids, selections and the undo/redo history.
`undo` works across calls. `query` and `export_glb` are not logged.

```json
{"format":"meshforge-session","version":1,"meshforge":"0.1.0","max_faces":null,"log":[{"op":"create_primitive","kind":"cube","name":"crate"}, ...]}
```

### preview (alias: render-preview)

```
meshforge preview <file.mfs|file.glb|file.obj> -o OUT.png [--views front,side,top,iso]
                  [--size 512] [--wireframe] [--smooth] [--highlight-selection]
                  [--per-object] [--object NAME]... [--no-labels] [--commands JSON]
```

A CPU software renderer: orthographic views framed on the geometry, flat
shading (or `--smooth`), a rim light, labels, a world-axis gizmo (X red,
Y green, Z blue), tiled into one PNG (2×2 for four views). Views: `front`
(camera on +Z), `back`, `side`/`right` (+X), `left`, `iso`/`three-quarter`,
`top` (+Y), `bottom`. **Red faces are back faces**: flipped normals, or open
geometry seen from inside. `--highlight-selection` colours selected faces
orange (selected vertices yellow); with a `.mfs` the session's selection is
used, or set one with `--commands`. `--per-object` draws one row per object.
Output is deterministic (same input, same PNG bytes). About 25 ms per
512×512 view for 100k triangles (release build).

```sh
meshforge preview crate.mfs -o crate.png
meshforge preview tree.glb -o tree.png --views front,side,top,iso --wireframe --size 512
meshforge preview crate.mfs -o sel.png --highlight-selection --views iso
```

### ops (alias: commands)

Lists every command of the API with its fields and an example. The list comes
from the API itself (`ALL_OPS`, the deserializer's field names) and from
`docs/command-api.md`, so new ops appear without CLI changes.

```sh
meshforge ops               # text
meshforge ops extrude       # one op in detail
meshforge ops --json        # {"commands":[{"op","fields","summary","examples"}],"error_codes":[...],...}
```

### info

```sh
meshforge info chair.glb [--json]
```

```text
chair.glb (glb, 4236 bytes)
  1 object(s): 56 vertices, 162 edges, 108 faces, 108 triangles; 0 material(s)
  bbox min [-0.5000, -0.8750, -0.5000] max [0.5000, 0.9750, 0.5000] size [1.0000, 1.8500, 1.0000]
  'chair': 56 verts, 162 edges, 108 faces (108 tris); 1 shell(s), closed
      attributes: corner[normal, uv0]
  skeletons: none
  morph targets: none
```

JSON fields: `objects`, `totals` (vertices, edges, faces, triangles), `bbox`,
`materials`, `skins`, `skeletons` (name, bones), `joints`, `morph_targets`
(meshforge does not import them), `animations`, `object_details[]` (per
object: counts, `shells`, `boundary_loops`, `boundary_edges`, `closed`,
`attributes`, `skinned`, `max_influences`, `import` repairs:
non-manifold edges cut, vertices split, degenerate faces dropped).

### validate

```sh
meshforge validate prop.glb [--json]
```

Imports the file and lists problems, each with `severity` (error, warning,
info), `kind`, `message` and `fix`: non-manifold geometry cut on import,
degenerate or zero-area faces, isolated vertices, NaN positions, open meshes,
suspicious scale, skin problems (no skeleton, joints out of range, unweighted
vertices, weights not summing to 1), and morph targets/animations that a
meshforge re-export would drop. Exit 1 if there is any error.

```text
fin.obj: valid (0 error(s), 1 warning(s))
  warning: 'fin' is non-manifold: 1 edges were shared by 3+ faces or had inconsistent winding (cut on import), 4 vertices split
      fix: in the source, remove duplicate/internal faces, make face winding (normals) consistent, ...
  info: 'fin' is open: 3 boundary loop(s) (holes or open edges)
      fix: fine for planes, cloth and cards; a solid prop should be closed (fill the holes in the source)
```

### weights

```sh
meshforge weights robot.glb --skeleton-from rig.glb --out robot_skinned.glb [--skin N] [--json]
```

Automatic skin weights (bone heat) for every mesh of the first file, against
the skeleton of a glTF skin in `--skeleton-from` (default: the same file).
Prints the weights report (shells and how each was weighted, unattached
vertices, fallback, timings, warnings) and the number of vertices dominated
by each joint. Without `--out` nothing is written.

### transfer

```sh
meshforge transfer robot_skinned.glb backpack.glb --out backpack_skinned.glb [--exclude-joints antenna_] [--json]
```

Copies skin weights from a skinned source onto every object of the
destination (robust closest-point transfer with inpainting). The output is
bound to the source's skeleton. `--exclude-joints` takes joint-name prefixes
(repeatable or comma-separated).

## Worked example: a chair from a cube

Every step below is a real command run against meshforge 0.1.0.

```sh
# 1. A cube, flattened into a seat (1 x 0.15 x 1).
meshforge apply --session chair.mfs -e '[
  {"op":"create_primitive","kind":"cube","name":"chair"},
  {"op":"transform","object":"chair","target":"object","scale":[1,0.15,1]}
]'

# 2. Look up the vertex ids of the bottom face (the cube's face 2: vertices 0,1,5,4).
meshforge apply --session chair.mfs -e '{"op":"query","object":"chair","include":["faces"]}'
```

`legs.json`:

```json
[
  {"op":"loop_cut","object":"chair","edge":[0,1],"cuts":2},
  {"op":"loop_cut","object":"chair","edge":[0,4],"cuts":2},
  {"op":"select","object":"chair","select":{"faces_facing":[0,-1,0]}},
  {"op":"select","object":"chair","select":{"in_box":{"min":[-0.17,-1,-1],"max":[0.17,1,1]}},"mode":"subtract"},
  {"op":"select","object":"chair","select":{"in_box":{"min":[-1,-1,-0.17],"max":[1,1,0.17]}},"mode":"subtract"},
  {"op":"extrude","object":"chair","distance":0.8},
  {"op":"select","object":"chair","select":{"faces_facing":[0,1,0]}},
  {"op":"select","object":"chair","select":{"in_box":{"min":[-1,-1,-1],"max":[1,1,-0.17]}},"mode":"intersect"},
  {"op":"extrude","object":"chair","distance":0.9}
]
```

```sh
# 3. Two loop cuts split the seat into a 3x3 grid; the four bottom corner
#    cells are extruded down into legs, the back row of the top up into a backrest.
meshforge apply legs.json --session chair.mfs

# 4. Look at it, then write the asset.
meshforge preview chair.mfs -o chair.png --wireframe
meshforge apply --session chair.mfs -o chair.glb
meshforge validate chair.glb
```

stderr of step 3:

```text
[0] loop_cut 'chair'; new faces: 8; new vertices: 8; 16 verts, 28 edges, 14 faces; selection: 0 faces []
[1] loop_cut 'chair'; new faces: 16; new vertices: 16; 32 verts, 60 edges, 30 faces; selection: 0 faces []
[2] select 'chair'; 32 verts, 60 edges, 30 faces; selection: 9 faces [2,12,13,14,15,16,17,18,19]
[3] select 'chair'; 32 verts, 60 edges, 30 faces; selection: 6 faces [2,12,14,15,18,19]
[4] select 'chair'; 32 verts, 60 edges, 30 faces; selection: 4 faces [2,12,14,18]
[5] extrude 'chair'; new faces: 16; new vertices: 16; 48 verts, 92 edges, 46 faces; selection: 4 faces [2,12,14,18]
[6] select 'chair'; 48 verts, 92 edges, 46 faces; selection: 9 faces [3,8,9,22,23,24,25,26,27]
[7] select 'chair'; 48 verts, 92 edges, 46 faces; selection: 3 faces [22,24,26]
[8] extrude 'chair'; new faces: 8; new vertices: 8; 56 verts, 108 edges, 54 faces; selection: 3 faces [22,24,26]
```

If something goes wrong, `{"op":"undo"}` (or `{"op":"undo","steps":3}`)
against the same session steps back.

## Notes

* **Face budget.** Every op predicts its output face count from its
  arguments *before* allocating, failing with
  `{"code":"budget_exceeded","estimated_faces":N,"limit":200000,"field":"segments","hint":"lower segments/rings"}`
  (exit code 1, nothing changed). The default limit is 200000; `--max-faces N`
  (or `{"op":"set_limits","max_faces":N}`) changes it, and the session file
  stores it so later calls (and the replay) use the same limit.
* **Skinning** (`weights`, `transfer`) is not in the JSON command API yet, so
  those subcommands call `meshforge::weights` directly.
* Units are metres, Y is up, the front of a model faces +Z.
