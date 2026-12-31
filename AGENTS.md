# Driving meshforge as an agent

This file is for AI agents (and the people writing them) that build or edit 3D
meshes with meshforge. It covers the loop, budgets, errors and a complete
example. Contributors to this repository: see "Working on meshforge" at the end.

## Pick an interface

| you have | use | state between calls |
|---|---|---|
| a shell | the `meshforge` CLI (`cargo install meshforge-cli`) | a session file: `--session NAME.mfs` |
| Rust | `meshforge::command::Session::apply_json` | the `Session` value |
| JavaScript (browser or node) | `web/runtime` (the npm package is coming soon) (`meshforge.session().apply(...)`) | the session object |

All three take the same JSON commands and give the same replies, so a batch
that works in one works in the others. Reference: [docs/command-api.md](docs/command-api.md);
CLI details: [docs/cli.md](docs/cli.md).

## The loop

1. **Know the commands.** "Common ops" below covers a typical prop with
   exact field names. For anything else, `meshforge ops OP1 OP2` prints
   one line of fields, types and defaults per op plus an example;
   `meshforge ops OP` one op short (summary, fields, defaults, an example);
   `--long` the full detail; plain `meshforge ops` an index of every op. Use the field names exactly: unknown fields are errors, never silently
   ignored.
2. **Make or load an object.** `create_primitive` (cube, grid, uv_sphere,
   cylinder, cone, torus, capsule), or `--in file.glb` / `import_gltf`.
3. **Select, then edit.** Select by meaning, not by id:
   `{"faces_facing":[0,1,0]}` (the upward faces), `in_box`, `grow`, `invert`,
   or `{"all":true}`. Edit commands without explicit ids act on the selection,
   and commands that create faces select them (extrude selects the caps, so the
   next `transform` moves them).
4. **Read every reply.** Check `ok`, then `warnings` (a no-op, an empty
   selection, a clamped width: "this did less than you think"). CLI replies
   are brief by default: a line only for commands with news (a payload such
   as `query`, a `select` count, `warnings`; a single command keeps its
   line), `applied` (how many commands ran) and a final `objects` summary
   (`tris`, `shells`, `bbox`; `boundary_loops` only when open, so absent
   means closed) of every object changed;
   floats to 5 significant digits. Pass `--full` (or
   `"reply":"full"`) when you need every line, counts and ids.
5. **Look.** `meshforge preview file.mfs -o shot.png` renders front, side, top
   and iso views into one PNG. This default `debug` style is for checking:
   back faces are hatched magenta; the reply's `back_faces_visible` should
   be 0 for a closed, correctly wound prop, and a depth cue darkens far
   surfaces and outlines depth jumps. `--highlight-selection` shows what is
   selected. For a picture to show someone, `--style beauty` draws back
   faces in their material colour, with soft key + fill + sky lighting,
   anti-aliasing and no depth cue (the reply still counts back faces).
6. **Undo instead of patching.** `{"op":"undo"}` (or `"steps":N`) returns to
   the last good state, selection included.
7. **Ship.** `export_glb` (or `-o file.glb` on the CLI), then
   `meshforge validate file.glb` (exit 1 on errors, each with a fix).

Conventions: Y is up, the front of a model faces +Z, units are metres, faces
wind counter-clockwise seen from the front. Ids are stable: deleting never
renumbers; a reply with `"renumbered":true` (boolean, subdivide, decimate)
voids old ids, so select again.

## Common ops

`?` optional, `=` default. Everything else: `meshforge ops OP` (short).

| op | fields |
|---|---|
| `asset` | `kind` `chair`\|`table`\|`barrel`\|`crate`\|`house`: a whole prop, closed parts on y = 0 with UVs and materials. `size?` [x,y,z] (its bbox), `center?` (base), `rotate_deg?`. chair `seat_height?`, `back?`=true, `arms?`; table `shape?`=`rect`\|`round`, `apron?`; barrel `hoops?`=4, `bulge?`=0.15; crate `braces?`; house `floors?`=1, `roof?`=`gable`\|`hip`\|`flat`, `door?`, `windows?`=2 per floor front and back, `chimney?`. Each part is a tag (`{"tag":"legs"}`): see `meshforge ops asset`. |
| `vehicle` | A textured vehicle facing +Z, `style?`=`car`\|`pickup`\|`van`\|`bus`\|`truck`\|`sports`\|`tractor`: `body` and its children `wheel_front_left`, `wheel_front_right`, `wheel_rear_left`, `wheel_rear_right`, each with its origin at its hub (rotate about x to roll). `color?` name\|`"#rrggbb"`, `length?` (car 4.6), `wheel_size?`, `cabin_height?`, `ride_height?` (factors), `roof_rack?`, `spoiler?`, `spare_wheel?`, `seed?`, `name?`. `{"op":"vehicle","color":"blue"}` |
| `animal` | `species` `dog`, `cat` or `fox`: a finished character facing +Z: skinned body, coat texture, skeleton `NAME_rig`, clips `idle` and `walk`, hidden far version `NAME_far`. Dials 0..1, 0.5 = average: `leg_length?`, `body_length?`, `girth?`, `muzzle_length?`, ...; `coat?` `"#rrggbb"`, `pattern?`, `seed?`, `name?`: see `meshforge ops animal`. `{"op":"animal","species":"dog","leg_length":0.3}` |
| `create_primitive` | `kind`, `name?`, `center?`=[0,0,0] (bbox centre). `cube`: `size?`=1, or [x,y,z] for a box. `cylinder`, `cone` (along Y): `radius?`=0.5, `height?`=1, `segments?`=16, `capped?`=true. `uv_sphere`: `radius?`=0.5, `segments?`=16, `rings?`=8. `torus`: `radius?`=0.5, `minor_radius?`=0.15, `segments?`=24, `rings?`=12. `capsule`: `radius?`=0.25, `height?`=1 tip to tip. `grid`: `nx`, `ny`, `size_x`, `size_y` (1 each; XY plane). Another kind's field is an error. |
| `transform` | `object`, `target?`=`selection`\|`object`, `translate?`, `rotate_deg?` [x,y,z], `scale?` n or [x,y,z], `pivot?`=`centroid`\|`bbox_center`\|`origin`\|[x,y,z]. Scale, rotate, then translate. With nothing selected (a new object) the whole object moves, with a warning. |
| `boolean` | `object`, `with`, `mode` `union`\|`difference`\|`intersection`. Both closed; `with` stays (delete a cutter). |
| `delete_object` | `object` |
| `duplicate` | `object`, `name?`, `translate?`, `rotate_deg?`, `scale?` |
| `set_material` | `object`, `name?`, `color?` linear [r,g,b(,a)], `metallic?`=0, `roughness?`=0.8, `target?`=`object`\|`selection` |
| `array` | `object`, `count`, `offset?`=[1,0,0]; radial: `axis` (`"y"`), `angle_deg?`=360, `center?`=[0,0,0], `rotate_copies?`=true. Copies stay in the object. |
| `revolve` | `profile` [[r,y],...], `name?`, `segments?`=24, `axis?`=`y`, `caps?`=true, `center?`. Axis to axis, or capped: closed. |
| `select` | `object`, `select`: one of `faces_facing` [x,y,z] (+`within_deg`=10), `in_box` {min,max}, `tag` (`top`, `side`, `cap`, `extruded`, ...), `all` true, `faces` [ids], `grow` n, `invert` true; `mode?`=`replace`\|`add`\|`subtract`\|`intersect` |
| `extrude`, `inset`, `bevel` | on the selection: `distance`; `thickness`, `depth?`=0; `width`, `segments?`=1, `select?` {"sharper_than_deg":30} |
| `query` | `object?`, `include?` [`counts`, `bbox`, `selection`, `faces`, `tags`, `volume` (adds volume, area, closed), `closed`, `validate`, ...] |
| `export_glb` | `objects?` (all), `path?`, `normals?`=`auto`\|`flat`\|`smooth`\|`keep` |

```json
[{"op":"create_primitive","kind":"cube","name":"top","size":[1.2,0.05,0.8],"center":[0,0.75,0]},
 {"op":"create_primitive","kind":"cylinder","name":"leg","radius":0.03,"height":0.75,"center":[0.5,0.375,0.3]},
 {"op":"array","object":"leg","count":2,"offset":[-1,0,0],"count2":2,"offset2":[0,0,-0.6]},
 {"op":"set_material","object":"top","name":"wood","color":[0.55,0.36,0.18]},
 {"op":"set_material","object":"leg","name":"wood"}]
```

## Budgets

Every command predicts the face count it will produce *before* allocating.
Over the limit it fails with `budget_exceeded` and changes nothing:

```json
{"ok":false,"error":{"code":"budget_exceeded","op":"create_primitive","estimated_faces":16777216,"limit":200000,"limit_kind":"object","field":"segments","hint":"lower segments/rings"}}
```

Defaults: 200,000 faces per object, 1,000,000 for the whole session. Change
them with `{"op":"set_limits","max_faces":N,"max_total_faces":M}` or the CLI's
`--max-faces` / `--max-total-faces`. For phone games stay near 5,000 faces per
object. Lower the `field` the error names rather than raising the limit.

## Errors

A failed command changes nothing. The reply is
`{"ok":false,"error":{"code","message","hint",...}}`; in a batch, `results`
holds what succeeded and `failed_index` the command that failed (earlier
commands stay applied). Act on `hint`. The codes you will meet most:

| code | what to do |
|---|---|
| `parse` | `field` is the bad key's full path and `expected` its type; fix the JSON (check `meshforge ops`) |
| `unknown_object` | `available` lists the names |
| `face_not_found`, `vertex_not_found`, `edge_not_found` | query or select again; the message gives the valid range |
| `empty_selection` | select something first, or pass ids |
| `invalid_argument` | `field`, `reason` and `valid_range` say what is accepted |
| `budget_exceeded` | lower `field` (see above) |
| `op_failed` | the kernel refused the edit; `reason` says why (e.g. a boolean operand that is open: `merge_by_distance` or `solidify` first) |

CLI exit codes: 0 ok, 1 a command or file failed (JSON error on stdout),
2 usage error. Logs go to stderr; stdout is always one JSON object for
`apply`, `info`, `validate` and `ops`.

## A complete example (shell)

```sh
meshforge apply --session crate.mfs -e '[
  {"op":"create_primitive","kind":"cube","name":"crate"},
  {"op":"bevel","object":"crate","select":{"sharper_than_deg":30},"width":0.04,"segments":2},
  {"op":"set_material","object":"crate","name":"wood","color":[0.55,0.38,0.2]}
]'
meshforge apply --session crate.mfs -e '{"op":"select","object":"crate","select":{"faces_facing":[0,1,0]}}'
meshforge apply --session crate.mfs -e '{"op":"inset","object":"crate","thickness":0.1}'
meshforge apply --session crate.mfs -e '{"op":"extrude","object":"crate","distance":-0.05}'
meshforge preview crate.mfs -o crate.png
meshforge apply --session crate.mfs -o crate.glb
meshforge validate crate.glb --text
```

More: the worked chair in [docs/cli.md](docs/cli.md), the props in
[docs/img/hero.json](docs/img/hero.json), and the browser runtime guide
[docs/partii-runtime.md](docs/partii-runtime.md) (sessions, three.js,
workers, phone budgets).

## Rigging

Skin weights are JSON commands: `create_skeleton`, `auto_weights`,
`transfer_weights` and `pose` (see docs/command-api.md). They are also
available from the CLI (`meshforge weights
model.glb --skeleton-from rig.glb -o skinned.glb`, `meshforge transfer
skinned.glb backpack.glb -o backpack_skinned.glb`), the library
(`meshforge::weights::{auto_weights, transfer_weights}`) or the runtime
(`meshforge.autoWeights`, `meshforge.transferWeights`). Weights are
edited like Blender's vertex groups: `weights_normalize`, `weights_limit`,
`weights_clean`, `weights_adjust`, `weights_mirror`, `weights_smooth` and `vertex_group_assign` /
`vertex_group_remove_from` (a joint is a group; `vertex_group_add` makes a
weight layer; `vertex_group_assign` with `skeleton` rigs a prop to one
joint). `constraint_add` puts live constraints on joints (`ik`, `copy_*`,
`limit_*`, `damped_track`, `track_to`, `stretch_to`, `child_of`);
`constraint_bake` turns them into a keyframed action before a glTF export.

## Working on meshforge

- Rust workspace: `crates/meshforge` (library), `meshforge-cli`,
  `meshforge-wasm`; `meshforge-bench` and `meshforge-lab` are not published.
- Before a change lands: `cargo test`, `cargo clippy --all-targets -- -D warnings`,
  `scripts/check-features.sh` (every feature set, native and wasm32).
- Every new `Command` variant needs a budget arm in
  `crates/meshforge/src/command/budget.rs` (the compiler enforces it) and a
  section in `docs/command-api.md`; then run `scripts/pack-docs.sh`, which packs
  it for the CLI crate (a test checks that the two match).
- In `Session::dispatch` an arm of 7 or more lines goes into a method,
  `#[inline(never)] fn op_<name>(&mut self, op, tx, cmd)` (without `op` or `tx`
  if it doesn't use them), and the longer methods an arm calls get
  `#[inline(never)]` too. Otherwise the browser build becomes one huge
  function that engines compile slowly; `scripts/wasm-functions.mjs`, run by
  `scripts/release-check.sh`, limits the largest one.
- Licences: MIT/Apache-2.0 compatible only, recorded in `NOTICE`. Blender is
  GPL: never copy, port or read its source; benchmark it only as an external
  program.
- Test data: only synthetic and CC0 inputs are in the repository.
