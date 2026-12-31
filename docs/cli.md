# meshforge CLI

This page is for agents working in a shell (and the people writing them).
The `meshforge` binary drives the same JSON command API as the Rust library
and the wasm build (`docs/command-api.md`): a batch you write here runs
unchanged in the browser.

Install it with `cargo install meshforge-cli` (or build it from the
repository with `cargo build --release -p meshforge-cli`; the binary is
`target/release/meshforge`). It is pure Rust with no C dependencies. The npm
package (coming soon) will run the same CLI as WebAssembly (`npx meshforge ...`,
single-threaded, without the experimental subcommands).

## Quickstart

```sh
meshforge make '{"kind":"barrel"}' -o out        # a finished prop: GLB, far version, picture, check result
meshforge ops --text                             # every op name; then: meshforge ops OP [OP...] (short; --long: in full)
meshforge apply -e '{"op":"create_primitive","kind":"cube","name":"crate"}' -o crate.glb
meshforge preview crate.glb -o crate.png         # look at it
meshforge info crate.glb                         # counts, bbox, skins, attributes (JSON; --text for humans)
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
* `info`, `validate`, `check`, `make` and `ops` also print one JSON object by default; pass
  `--text` for a human-readable version. (`--json` is still accepted.)
* `preview`, `weights` and `transfer` print text by default, or one JSON
  object with `--json`.
* Every output path (`-o`, `export_glb` `"path"`, `--preview`, `--session`)
  gets its missing directories created; stderr says `created directory ...`.
* On failure the JSON is `{"ok":false,"error":{"code","message","hint",...}}`,
  with the API's own error fields (`field`, `reason`, `available`, `face`,
  `faces`, ...) and, for a batch, `results` (what succeeded) and
  `failed_index`. stderr shows the same message and a `fix:` line.

| exit | meaning |
|---|---|
| 0 | ok |
| 1 | a command failed, or a file could not be read, decoded or written (`code` says which: `parse`, `face_not_found`, `io`, ...). The JSON error is on stdout. |
| 2 | usage error: unknown flag, bad `--views`, wrong output extension, ... |
| 3 | `check` and `make` only: the model was read (or made and written), but failed a check. The result is on stdout. |

A call that is ended by a bug in meshforge replies in the same form (code
`internal`), and so does, on Unix, one that is refused memory by the system
(`ulimit -v`, a container that says no; code `too_much_work`) or aborted. Such
a call may have written files by then, and the one it was writing may be
incomplete; the hint says so. The session file is saved last and replaced in
one step: with `--session` every error reply has `session_saved` (unless the command line
itself is wrong, exit code 2: then nothing has run), and after `false` the
file is what it was before the call. (Two ends have no reply: a process that
the system kills outright, and one whose main thread has no room left for its
stack, which ends with SIGSEGV. So a tool should treat an empty stdout as a
failure too.)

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
meshforge apply [FILE|-] [-e JSON]... [--in [NAME=]PATH]... [-o OUT.glb|.obj|.ply|.stl|.3mf]
                [--session FILE.mfs [--no-session-backup] [--no-session-lock]] [--dry-run] [--object NAME] [--max-faces N]
                [--max-total-faces N] [--preview OUT.png [--wireframe] [--highlight-selection] [--style debug|beauty]]
                [--keep-base64] [--brief | --full]
```

* Commands come from `FILE`, `-` (stdin) and/or `-e '<json>'` (repeatable,
  applied after FILE). Each is one command object or an array; together they
  run as one batch, which stops at the first failure. **A failed batch saves
  nothing**: the `--session` file is left as it was (the reply has
  `"session_saved":false`) and `-o` is not written, so fix the failing
  command and run the batch again. (`results` still shows what the commands
  before `failed_index` returned.)
* `--in chair.glb` loads a file first, as object `chair` (the file stem);
  `--in seat=chair.glb` names it `seat`. A glTF with several meshes keeps
  its node names. `.glb`, `.gltf` (with its `.bin`), `.obj`, `.ply` and `.stl`
  (binary or ASCII, through `import_stl` with its defaults: corners welded
  within 1e-5, axes kept) are read.
* A command that needs `"object"` and leaves it out gets `--object NAME`, or
  the session's only object if there is exactly one (empties, cameras and
  lights beside the only mesh do not count). (Asked from the API's
  deserializer, so this works for new ops too.)
* `-o out.glb` writes every object after the batch (`export_glb` with its
  defaults: `normals` `object`, each object's own shading) and adds
  `glb_path`, `glb_bytes`, `triangles`, `vertices` (glTF vertices, split at
  hard edges and UV seams) and `bbox` to the reply. `-o out.obj` writes OBJ,
  which keeps quads (no skins or materials); `-o out.stl` writes binary STL
  (`export_stl` with its defaults: evaluated stacks, axes kept);
  `-o out.ply` and `-o out.3mf` run `export_ply` / `export_3mf`. These report `out_path`,
  `out_bytes`, `triangles`, `vertices` and `bbox`. The GLB `bbox` is the
  evaluated modifier stacks (what the file holds); OBJ holds each object's
  own mesh (the cage, modifiers not written; stderr notes it), so its `bbox`
  is the cages'.
* `{"op":"export_glb","path":"out/x.glb"}` writes that file; the result has
  `glb_path`, `glb_bytes` and the export's `stats`. An `export_glb` without `path` has its base64
  elided unless `--keep-base64`. `export_stl` with a `path` works the same
  way, reporting `stl_path` and `stl_bytes`, and so do `export_obj` (its
  `.mtl` goes beside it, as `mtl_path`), `export_ply` and `export_3mf`
  (`file_path`, `file_bytes`).
* `{"op":"load_font","name":"sign","path":"fonts/MyFont.ttf"}` reads the
  font file and sends its bytes as `data`, so `create_text` can use
  `"font":"sign"` (a session file logs the bytes, so replays need no file).
* `--dry-run` applies everything in memory and adds
  `"dry_run":{"objects":[{"name","counts","bbox"}]}` (plus `cage_bbox`, and
  `counts.evaluated` with the evaluated stack's counts, for objects with
  modifiers, see "Notes"); nothing is written
  (no `-o`, no export paths, no session save).
* `--max-faces N` sets the session's per-object face budget and
  `--max-total-faces N` the budget for all objects together; both are stored
  in the session file. The check itself is done by the core before each op
  allocates (`"code":"budget_exceeded"`, imports with `--in` included); see
  "Notes".
* **Every reply is brief by default** (batches since 0.3.0, a single
  command since 0.3.1; pass `--full` for the old shape): in a
  batch, a short line only for commands with news (warnings, a payload
  such as `query`, a `select` count), with its `index`, and `"applied"`
  counting the commands that ran; a single command keeps its one short
  line (`result`); then a final `"objects"` summary of every object
  changed (`tris`, `shells`, `bbox`, and `boundary_loops` only when an
  object is open; unchanged objects are left out; an empty `results` list
  is left out too), floats rounded (5 significant digits, 7 in a `query`,
  boxes outwards), see "Brief replies" in `docs/command-api.md`. Payloads stay: `query` (lists capped
  at 32 entries, with a marker), `export_glb`'s `glb_path`, `undo`'s
  `reverted`. A brief reply leaves out the undo depth and the `--session`
  path (errors too). `--full` (or `"reply":"full"` on one command) gives
  every field: counts, selection, stats, ids, `history`, and the `session`
  path. `--brief` is the default and kept for compatibility. `--full` also
  overrides a session file saved with `default_reply` brief. `export_glb` always gets its bytes, so the CLI can
  write `glb_path`. A failed batch replies only `failed_index`, a `note`
  and the `error` (`code`, `message`, `field`, `hint`): the CLI saves
  nothing on failure (the session file and `-o` are untouched), so what
  ran before it is not listed (`--full` lists it).
* `--preview OUT.png` also renders the contact sheet with `preview`'s
  defaults: material colours, export shading, depth cue, no wireframe and no
  selection highlight. Add `--wireframe` and/or `--highlight-selection` to
  show them, `--no-materials` for a shape-only grey pass. The reply says
  what was drawn and how many back faces are visible (see `preview`):
  `"preview":{"path":"p.png","width":1024,"height":1024,"shading":"auto","angle_deg":30,"highlight":false,"wireframe":false,"depth_cue":true,"materials":true,"back_faces_visible":10,"back_face_pixels":202306,"back_faces_by_view":[{"view":"front","count":2,"pixels":70560},{"view":"side","count":2,"pixels":70560},{"view":"top","count":0,"pixels":0},{"view":"iso","count":6,"pixels":61186}]}`
  (that is a red box whose top was extruded inwards, `distance` -0.4; a clean
  box gives 0 in every view). Visible back faces also print a `warning:` on
  stderr.

```sh
meshforge apply crate.json -o out/crate.glb
meshforge apply crate.json --dry-run
cat steps.json | meshforge apply - --session crate.mfs
meshforge apply --session crate.mfs -e '{"op":"extrude","object":"crate","distance":0.1}'
meshforge apply --in model.obj -o model.glb       # convert, no commands
meshforge apply --in part.stl -o part.glb         # STL in (welded), glTF out
```

Reply (abridged):

```json
{"ok":true,"applied":2,"objects":[{"name":"crate","tris":12,"shells":1,"bbox":[[-0.5,-0.5,-0.5],[0.5,0.5,0.5]]}],"glb_path":"out/crate.glb","glb_bytes":1716,"triangles":12,"vertices":24,"bbox":{"min":[-0.5,-0.5,-0.5],"max":[0.5,0.5,0.5],"center":[0,0,0],"size":[1,1,1]}}
```

### Session files (`.mfs`)

`--session crate.mfs` creates the file if it is missing and updates it after
every successful batch that changes something, atomically (a temp file renamed over it). A failed
batch leaves it untouched, and so does one that only looks (`query`, `list_checkpoints`,
exports), unless it sets a limit. A missing session is only created once
something was logged: a mistyped `--session typo.mfs` with a failing or
read-only command creates no file (stderr says so). A GLB round trip triangulates (glTF stores triangles),
so the session is meshforge's own format: a JSON log of every state-changing
command (file imports embedded), replayed through the command API on load.
The kernel is deterministic, so replay restores the exact state: quads,
object names, face and vertex ids, selections and the undo/redo history.
`undo` works across calls. `query` and `export_glb` are not logged. To
check a whole build in one call, `{"op":"query","objects":"*","include":["volume","closed"]}`
returns a row per object (see "query" in `docs/command-api.md`).

**Calls at the same time.** Calls that will change a file take turns, from
reading it to replacing it: each starts from what the one before saved. The
turn comes first: until then a call has done nothing. It waits up to 30 seconds,
long enough for a queue of ordinary calls, which take milliseconds. If another
call (a long cloth simulation) is still working then, it ends with exit code 1,
code `session_busy` and `"session_saved":false`, and has run and written
nothing: try again later. The long call keeps its work. Calls that only look
(`query`, `-o`, `--dry-run`, `info`, `preview`) do not wait and hold nobody up.

A call also replaces the file only if it still is the one it read. Otherwise
it ends with code `session_changed`, the file keeps what is in it, and you run
the call again. With turns that happens only to all but one of several calls that make
the same new file at once, or when another program or an older meshforge
wrote the file. (meshforge 0.8.0 and older replaced the file whatever had become
of it, and so dropped the other calls' commands.)

The turn is a lock on the session file (`flock`), on Linux and macOS, which the
system releases when the call ends, however it ends. If you serialise your calls
with `flock` on the session file itself, meshforge would wait for you: pass
`--no-session-lock`, and only the check is left. (Better lock another file: each save
puts a new file in the session's place, so whoever waits for the old one and
whoever opens the new one can both go on.) On Windows there is no
lock: only the check is left, and two calls that save at the very same moment can
overwrite each other. Send one call per file at a time there.

On a network drive it depends on the drive. NFS gives the lock only for a file you may write.
A Windows share (SMB) that would keep the call out of its own file, and any drive without locks,
leave only the check, and two calls that save at the very same moment can still
overwrite each other: send one call per file at a time there. The same goes for two calls that
make the same new file on a drive without hard links (FAT, some network drives). We have not tested
network drives.

On Linux and macOS a saved file keeps its mode (0600 stays 0600), and its owner
and group if you may set them; otherwise it is yours, and your group may do only what
everyone may. The copy below gets the same. Access lists (ACLs) are not kept, so with
one the file's group may come to more than it had.

**A copy for older versions.** The first change to a file of 0.7.1 or older
raises its format (below), and those versions cannot open it any more. So that call
keeps the file as it was, as `crate.mfs.v1.bak` beside it, and the reply says
`"session_backup":"crate.mfs.v1.bak"`. It never replaces a file: when that
name is taken by something else, the copy is `crate.mfs.v1-2.bak` and so on. If it cannot be made
the call ends (code `io`, `"session_saved":false`) and the session is
untouched. `--no-session-backup` saves without it. To go back, copy it
to a name that ends in `.mfs`; what was done since is only in the newer file.
meshforge never deletes these copies. `query` without an `object` and
`info` say which format a file has, as `session_format`.

**Older files open.** Every session file that meshforge 0.6.0 could save opens
in later versions, with the same objects, faces, ids, bounds, materials and
animations (since 0.7.0; `tests/sessions_060.rs` checks files that 0.6.0
wrote). So does every file 0.7.0 and 0.7.1 could save (`tests/sessions_070.rs`). A file of a version before 0.6.0 opens as 0.6.0 opened it. Where a
later version changed what a command does or refuses, the commands 0.6.0 logged
replay by its rules: an object's transform keys and skeleton stay where they are when it is
moved, stretched or deleted, an `asset` is the prop 0.6.0 built, `dissolve` and
`limited_dissolve` treat open borders as they did, and `import_gltf` is flat.
(`bisect` is the exception: it follows today's rules, which close some cuts
that 0.6.0 left open and leave open some caps that overlapped. If a file went
on to edit the faces of such a cut, it may open differently, or not at all.) Commands you
add follow today's rules. The file's `log_060` says how many commands at the
start of the log are old ones; a file without it was written by 0.6.0 or older,
or by a development build before 0.7.0. `log_070` says the same of 0.7.0 and 0.7.1, whose
`import_gltf` mixed up the names of nodes that share a mesh: its commands keep
the names they gave, so that later ones find their objects. An `animal` of
those files keeps its look too: one logged without a `version` is version 1 there,
the same animal to the bit, and a new one is logged with its `version`. The
props that look different since 0.8.0 (`staircase`, `bridge`, `potion_bottle`,
`sword`, `axe`, `rock`, `lantern`) keep their look of 0.7.0 there, with its faces and
materials; one you add to such a file is today's. `flip_normals` and
`recalculate_normals` there keep a seam or sharp edge that a turned part cuts in
two on one of its halves at most, as they did up to 0.7.1, and
`cloth_simulate` has no limit on the parts of a cloth that lie in each other. Commands there that
work on triangles (`boolean`, `decimate`, `uv_unwrap`, `scatter` and others) also
split a face with corners in line, or whose outline touches itself, as they did, where one triangle could come
out reversed, and so do the modifiers they read or apply. Modifiers that are still on an object, and
what is drawn and exported, follow today's rule. So the evaluated and the exported
model can differ from what 0.7.1 made of the file in one case: a face with corners in
line, or whose outline touches itself, that came out with a reversed triangle. The stored meshes are the same.
An edit there may take an object's modifiers over `max_faces`, which is refused
since 0.8.0. A session
you go on with keeps each command's own rules.

A file without `log_070` is format 1, and all its commands count as 0.7.x's or
older. The other way round is not promised: an older meshforge may not open a
file that a newer one saved. A file becomes format 2 with the first command it
logs since 0.8.0, and 0.7.0 refuses it from then on, also after `undo` (which
is logged too): "session format version 2, this meshforge reads 1". The call that raises it
keeps a copy (above). Queries leave it format 1.

Loading replays the whole log; that is fast for props (milliseconds for a
few hundred commands). Snapshots every N steps (to skip the replay) are
planned once the core can serialize a `Session` (objects, selections and the
undo stack); the format's `version` field will mark the change.
`meshforge info crate.mfs` reports the session's objects (counts, bbox,
selection), limits (`max_faces`, `max_total_faces`, `total_faces`) and
history. An object with modifiers also gets `modifiers`: the `stack`, per
stage counts (`stages`) and the `evaluated` counts (vertices, edges, faces,
triangles) next to the cage counts; `totals` adds `evaluated_faces` and
`evaluated_triangles`. `--text` prints `modifiers: array -> evaluated
(exported) 40 verts, 30 faces (60 tris); the counts above are the cage`.

```json
{"format":"meshforge-session","version":2,"meshforge":"0.8.0","max_faces":null,"max_total_faces":null,"log_060":0,"log_070":0,"log":[{"op":"create_primitive","kind":"cube","name":"crate"}, ...]}
```

### preview (alias: render-preview)

```
meshforge preview <file.mfs|file.glb|file.obj> -o OUT.png [--views front,side,top,iso]
                  [--size 512] [--wireframe] [--shading object|auto|flat|smooth|keep [--angle-deg N]]
                  [--highlight-selection] [--cage] [--no-depth-cue] [--no-materials] [--uv [LAYER]]
                  [--style debug|beauty] [--per-object] [--object NAME]... [--no-labels]
                  [--commands JSON] [--pose JSON] [--skeleton] [--weights JOINT]
```

**Hair.** Hair objects (`hair_generate`, `hair_interpolate`) are drawn as
strands with the CPU strand renderer (fibre shading from each strand's
melanin or colour and width, shadows), in the tile's framing, hidden
behind the meshes and shadowed by them, in both styles. A session with
only hair objects renders too.

**Two styles.** `--style debug` (the default) is for checking a model, and
is what agents should look at while building: back faces hatched, a depth
cue, view-relative lighting; everything below describes it.
`--style beauty` is for showing a finished model (a review sheet, a judge,
a thumbnail): no hatch (back faces are drawn in their material colour, lit
from the side the camera sees), a key light from the upper left, a fill
from the camera and a sky/ground hemisphere ambient (a face turned towards
the camera never reads black), every material map (below), 2×2 supersampling,
no depth cue. Its JSON reply has the same fields, `"style":"beauty"` and
`"depth_cue":false`; `apply --preview OUT.png --style beauty` renders the
same way. Back faces are still counted
(`back_faces_visible`, ...) the same way, only not drawn. Use the debug
style to find inside-out faces; a beauty sheet hides them. **Transparency:**
the beauty style blends faces whose alpha is below 1 (glass at 0.3, or a
`blend` material's texture) over what is behind them, back to front after every opaque face, so
a candle shows through a lantern's panes; they hide nothing, so back faces
behind them still count. The see-through faces' own back faces are not
counted in beauty (flipped glass would read as normal glass there); the
debug style draws them opaque, so flipped or open glass is hatched and
counted like any other face.

A CPU software renderer: orthographic views framed on the geometry, a rim
light, labels, a world-axis gizmo (X red,
Y green, Z blue), tiled into one PNG (2×2 for four views). Views: `front`
(camera on +Z), `back`, `side`/`right` (+X), `left`, `iso`/`three-quarter`,
`top` (+Y), `bottom`. Faces are drawn in their **material colour**
(`set_material` base colour, times the lighting); faces without a material
stay grey. **Textures** (since 0.6.0) are drawn in both styles, as a game would: the base
colour map (UV set, `KHR_texture_transform`, repeat / clamp / mirror,
nearest or smooth) times the material's colour and the vertex colours, with
mipmaps and up to 8× anisotropic filtering, so a tiling texture does not
shimmer when small. `mask` materials are cut out at `alpha_cutoff`; `blend`
ones are see-through in beauty and cut out at half their alpha in debug.
Beauty adds the normal, roughness/metallic, occlusion and emissive maps.
PNG, JPEG and WebP are read. A texture that cannot be drawn (damaged, KTX2,
outside the file, or the object has no such UV set) is listed in the reply's
`warnings` and on stderr, and the faces keep the plain material colour.
`--no-materials`, `--weights` and the selection highlight draw without
textures. A **depth cue** keeps stacked parts apart in the flat views
(top, front, ...): faces farther from the camera fade toward the
background, and a dark outline is drawn where the depth jumps (a lid seen
from above on a larger crate); a surface that is merely steep (a roof
slope or a seat seen at a grazing angle) is continuous, so it is not
outlined. `--no-depth-cue` turns it off.
**Back faces are hatched magenta and black**, on any material: the
diagonal stripes read as an inside-out part even when it is painted red.
The back of a `double_sided` material (a leaf card) is drawn as it is, and
not counted. They mean flipped
normals (an inward extrusion's walls, a mirrored part), or open geometry
seen from inside. A back face lying exactly on a front face wins the tie,
so it shows as clean stripes, not flicker; on a silhouette edge (where a
back face meets a front face of the same surface, and the two tie exactly)
the front face wins, so a closed mesh shows no specks along its outline or
where parts touch. The reply counts them:
`"back_faces_visible"` is the number of back-facing triangles with real
visible area after the depth test, summed over the views (a triangle seen
in two views counts twice); `"back_face_pixels"` is those triangles'
visible pixels; `"back_faces_by_view"` gives `[{"view","count","pixels"}]`
per tile (with `"object"` under `--per-object`). Real area: the triangle
owns at least 4 interior pixels at the default 512 px tile (scaled with
the tile's area, at least 1), an interior pixel being one whose 8
neighbours are back-face pixels too. That leaves out the specks a closed
mesh shows along its silhouettes (a nearly edge-on triangle behind the rim
winning a pixel or a 1-2 px sliver), which the hatch may still draw. A closed,
consistently wound prop (box, sphere, torus, a kart of boxes and
cylinders, a solidified bowl: its inner wall faces the camera) has 0; an
inward extrusion's walls or an open bowl without thickness seen from above
(the inside of its outward skin) count; the text output and `apply
--preview`'s stderr warning add "N visible back faces (P px)" only then. `--no-materials` draws every face grey (shape only).
`--highlight-selection` colours selected faces
orange (selected vertices yellow); with a `.mfs` the session's selection is
used, or set one with `--commands`. `--per-object` draws one row per object.
Output is deterministic (same input, same PNG bytes). About 25 ms per
512×512 view for 100k triangles (release build).

**Shading matches the export.** By default the sheet shades with the
normals a plain `export_glb` writes (`auto`: hard edges where faces meet at
more than 30 degrees, smooth elsewhere), so a crate looks crisp and a
sphere round, as in the game. `--shading flat` shows every facet,
`smooth` and `keep` (normals stored by an unedited import) match the
export options of the same name, and `--angle-deg N` changes the `auto`
threshold. A model file (`.glb`/`.gltf`/`.obj`) whose objects all carry
normals is drawn with **the file's own normals** (`keep`), so an asset
exported with `"normals":"flat"` previews faceted, as the game shows it;
pass `--shading auto` (or `flat`, `smooth`) to recompute them instead.
If any stored normal is NaN or zero length, the file's normals are not
used (the default is the export's `auto`, and `--shading keep` falls back to
`auto` for that object). The
JSON reply (`--json`) says what was used:
`"shading":"auto","angle_deg":30` (or `"shading":"keep"`).

**Modifiers are drawn evaluated**, as `export_glb` writes them (its
`apply_modifiers` default): an object with an `array` modifier shows every
copy. `--cage` draws the objects' own meshes instead (the cage that edit
commands and selection ids refer to); selection highlighting only applies
to the cage, so an object with modifiers shows its selection with `--cage`.
The reply says `"modifiers":"evaluated"` or `"cage"`.

**Rigs.** A posed object (the `pose` op) is drawn in its pose. `--pose
'{"knee":[60,0,0]}'` poses every drawn skinned object for this preview
only (joint name -> `[rx, ry, rz]` Euler degrees about X, then Y, then Z,
in the joint's frame; the session is not saved), so an agent can check a
rig bends without changing anything. `--skeleton` draws the joints (dots)
and bones (lines) over the mesh, in the pose, seen through the surface;
skeletons no drawn object is bound to (made with `create_skeleton`, before
`auto_weights`) are drawn in bind pose, to check the joints sit inside the
mesh. `--weights JOINT` colours skinned faces by that joint's weight: blue
0, cyan, green, yellow, red 1 (materials are ignored). All three work
with every view and shading. The reply adds `"posed"` (the objects drawn
in a pose), `"skeleton":true` and `"weights":"JOINT"` when used.

```sh
meshforge preview crate.mfs -o crate.png
meshforge preview tree.glb -o tree.png --views front,side,top,iso --wireframe --size 512
meshforge preview creature.mfs -o bend.png --pose '{"knee_l":[50,0,0]}' --skeleton
meshforge preview creature.mfs -o weights.png --weights knee_l --views side
meshforge preview crate.mfs -o sel.png --highlight-selection --views iso
meshforge preview crate.mfs -o uv.png --uv --object crate
```

**UV layout.** `--uv` (layer `uv0`, or `--uv uv1`) draws the UV layout
instead of 3D views, one tile per object: the unit square with a quarter
grid, every face filled in its chart's colour, chart borders (seams) dark,
inner edges faint, and faces with mirrored UVs red. UVs are drawn as stored
(glTF convention: v down, so the image reads like the texture). The reply
lists the charts per object: `"uv":"uv0","objects":[{"object":"crate","layer":"uv0","charts":4}]`.
An object without the layer fails with `no_uv_layer` and a `uv_unwrap`
hint.

### make

```
meshforge make RECIPE -o DIR        # RECIPE: a .json file, inline JSON, or - (stdin)
meshforge make - -o DIR --agent     # for a tool that passes on an AI agent's recipes
```

(since 0.6.0) One recipe in, one finished model out. The recipe is a kind of the `asset`
command with its fields, `{"kind":"tree","seed":7,"size":[3,4,3]}`; `car`
or `vehicle`, with the fields of the `vehicle` command, `{"kind":"car","color":"blue"}`; `dog`, `cat`, `fox`,
or `animal` with a `species`, with the fields of the `animal` command,
`{"kind":"dog","leg_length":0.3}` (cars and animals since 0.7.0; it took `cat` and `fox` too, but lists them only since 0.8.0); or any commands, `{"commands":[...]}`. All take three optional keys:

* `name`: the file name (letters, digits, `-`, `_`; others become `_`).
  Default: the kind, or `model`. A name with no letter a-z or digit, or
  one that ends in `_far`, is refused. It also names the object of an
  `asset`; the objects of a `vehicle` keep their plain names (`body`,
  `wheel_front_left`, ...).
* `budget`: `prop`, `vehicle`, `animal` (see `check`; default `prop`, for a
  car or an animal by `kind` its own), or limits of your
  own: `{"triangles":800,"bytes":200000,"texture":512,"materials":1}`. A car
  and a dog in one model need about `{"triangles":20000,"bytes":4000000}`.
* `seed`: given to every command that takes one.

A recipe names no file: `load_image` and `load_font` take base64 `data` only
(`path` and `uri` are refused, code `file_access`, and so is an imported
file whose images are outside it), and an `export_*` command is refused
with the same code (`failed_index` says which; 0.6.0 skipped it): `make`
writes the model itself. The only files written are those below. This
is not a sandbox: to run recipes written by strangers, also run `make` as a
user, or in a container, that can reach nothing it should not.

Its work is limited. Over any of these it exits 1 (code `too_much_work`, or
`budget_exceeded` for faces) with a hint, and writes nothing:

| what | at most |
|---|---|
| faces | 200,000 per object, 400,000 in all, every linked copy and instance counted (`set_limits` is refused) |
| images it makes (`generate_texture`, `bake_*`, `hair_fur`, `hair_cards`, an `animal`'s coat, a `vehicle`'s paint) | 33,554,432 pixels in all: two of 4096 x 4096. With `--agent` 2048 x 2048 each, and 16,777,216 pixels in all: sixteen of 1024 x 1024 |
| all images of the model | 100,663,296 pixels in all |
| `bake_*` | 134,217,728 samples in all: a 1024 image at 128 each (a lightmap: times 1 + `bounces`, and times its objects) |
| time | 60 seconds; `--max-seconds N` changes it (once the files are written and fixes are being tried: exit 3, files kept) |
| memory | 2 GB resident, 900 MB with `--agent` (measured on Linux only) |

An error's `message` and `hint` speak of what a recipe can change: fewer or
simpler parts, fewer segments, smaller images, two recipes instead of one.
They do not name `set_limits` or an option of the command line, except in
the error for a recipe that has a `set_limits`. The list of ops in the error
for an unknown one leaves out those a recipe cannot use.

`--agent` is for a tool that runs `make` for an AI agent. The files, the
exit codes and the keys of the result are the same. What differs:

* `budget` is a name (`prop`, `vehicle`, `animal`); limits as an object are
  refused (code `recipe`, `field` `budget`), and no `fix` suggests them.
* Images are smaller (see the table), so that what is allowed fits into the
  memory limit; a texture `recipe` with very many fields is refused at a
  big size.
* No bytes of files in the recipe: `load_image`, `load_font`, every
  `import_*` and any `data:...;base64,...` text are refused (code
  `raw_data`, with the `field`). `generate_texture` makes images, and
  `create_text` has a font of its own.
* The memory limit is 900 MB, so that a tool that ends processes at 1 GB
  gets the reason (code `too_much_work`) instead of a dead process. It is
  measured every few milliseconds, so the peak can be somewhat higher.
* If the system refuses memory before that (`ulimit -v`, on Unix), the reply
  is an error of the same kind instead of an abort. The work has a stack of
  8 MB of its own, so that this holds for the stack too. Most other aborts
  (a full stack, no memory for a thread, a bug) are answered on Unix as well,
  with the code `internal` instead of `too_much_work`. An abort before the
  recipe is read, or while the reply is being written, can still end without
  a whole reply: a tool should treat that as a failure too. Address space
  (`VmPeak`) is more than memory in use: see that such a limit leaves room.
* Hints do not refer to `meshforge ops`, which the agent cannot run.

Give the recipe on stdin or in a file the tool wrote, not as an argument:
an argument that is not JSON is taken for a file name.

`make` has not been checked in the WebAssembly (WASI) build of the CLI, the
one `npx meshforge` runs. It starts a thread, so it probably does not work
there: use a native binary.

It writes `NAME.glb`; `NAME_far.glb`, the same model with at most a quarter
of the triangles, or 300 when a quarter is less; `NAME.png`, four textured views; and `NAME.json`, the result, which
is also printed.

A model with one animal in it also gets `creature.json`: joint roles, clips,
height, walk speed (null when the recipe deleted, changed or replaced the walk), materials,
texture size, and the triangles and bytes of both GLBs. With a car or other
parts in the recipe, triangles, bytes, materials and texture size are those
of the whole file; height, joints and clips are the animal's. Height and
walk speed follow the animal when it is scaled as a whole, but not when its
vertices are scaled by hand. The result's
`creature` holds the same. The file name is always `creature.json`, so give
each animal a folder of its own; no model can be named `creature`. With several animals in one model there is
none, and a warning says so. A `creature.json` left by an earlier animal of
the same `name` is not deleted when something else takes its place: a
warning names it.

The far version of most kinds is built simply (`"far":true` of `asset` and
`vehicle`; a recipe with `far` is refused, as `make` writes both),
an `animal` brings its own (also when the recipe goes on to move it as a
whole or delete a clip),
that of the other kinds and of commands is the model simplified: UVs,
materials and skin are kept, and the same checks of shape pass; there parts
touch when they are within 1% of the model's size, and a part or the model
may be moved by up to 2% of it to touch or to stand on the ground (the size
is the diagonal of the bounding box). A check that the model itself fails is
not repaired in the far version, so the two keep matching.
A model simplified this way keeps its nodes: every object, empty, camera and
light has the same name, parent, place and animation in both files, so a
wheel turns about the same point. Objects that share a mesh share the
simpler one. The mesh of a `scatter` set whose source is not in the file is
not simplified.

Each failed check's `fix` says what is wrong. When it also gives commands
or a field to change, `make` has built that, the check passes with it and no other check
gets worse: commands to add (`Run {...} then {...}`); for a kind, the field to
change (`lower "panels" to 23 or fewer`) or, when no field helps, a whole
recipe to send instead, the same model as `commands` with the repair added.
It is words only when nothing `make` tried works, when it would take more
than 12 commands, when no field of the kind can lower what is over its
limit (nothing is tried then), for an `animal` over its budget (its triangles and
texture have one size: raise the budget, or send the recipe it gives for a
simpler one), when simplifying would visibly bend the shapes, or when
new UVs would move an image that is already on the object. Fixes are tried
after the files are written, for at most 20 seconds. If a trial fails
or goes over a limit above, the files stay, the exit code is still 3 and
the fixes are words.

Every kind passes every check as it comes. (For `vehicle` our tests cover its
smallest and largest `length` and all ends of its other sliders together.) For the `asset` kinds our tests
also change one thing at a time: each field to both ends of its range and halfway, each side to
half and double, and all sides to 1 cm up to 10 km. These fail:

* a fence of more than 23 `panels`, a potion bottle of more than 89
  `segments` and a shield of more than 122: over the triangle budget;
* a tree made into a cube of 1 km or more: its far version loses its shape
  when simplified.

A few pairs of extremes fail too, such as a house of 2 floors and 8
`windows` a side, or a barrel of 8 `hoops` and 67 `segments`; the fix then
names a value that passes.

| exit | meaning |
|---|---|
| 0 | made, and every check passed |
| 3 | made, all four files written, but a check failed (`failed`; each has a `fix`). A far version over its target counts. |
| 1 | the recipe or one of its commands is wrong: `{"ok":false,"error":{...}}`, nothing written |
| 2 | usage error, nothing written |

### check

```
meshforge check FILE [--budget prop|vehicle|animal] [--max-triangles N] [--max-bytes N]
                [--max-texture N] [--max-materials N] [--text]
meshforge check --schema            # JSON Schema of the result
```

(since 0.6.0) Is the model ready for a game? Takes what `info` takes. Exit 0: every check
passed; 3: one failed; 1: the file cannot be read; 2: usage error.

`check` has no time limit yet (`make` has): a file built to be slow can keep
it busy for a long time. Do not run it unattended on files from strangers
without a time and memory limit of your own around it. Linked copies and
instances count, and are checked, one by one; a model that draws more than
20,000,000 faces with them is refused (`too_much_work`).

| budget | triangles | bytes | texture side | materials |
|---|---|---|---|---|
| `prop` (default) | 5,000 | 1,000,000 | 1,024 | any |
| `vehicle` | 10,000 | 2,000,000 | 1,024 | any |
| `animal` | 10,000 | 2,000,000 | 1,024 | 1 |

| check | fails when |
|---|---|
| `triangles`, `file_size`, `texture_size`, `material_count` | over the limit |
| `textures_readable` | an image is damaged or outside the file |
| `uvs` | more than 1% of the surface has no UVs, or squashed ones (`value` is the share) |
| `materials` | triangles without a material |
| `floating` | parts that touch nothing which stands, directly or through others. Parts that touch or overlap pass, in one object or several. |
| `ground` | the lowest point is not at y = 0 (within 0.5% of the model's size, at least 5 mm) |
| `open_surfaces` | parts with holes; double-sided, `mask` and `blend` materials may be open |
| `inside_out` | closed parts whose faces point inwards |
| `finite` | positions, normals or UVs that are NaN or infinite |
| `skin_weights`, `skin_influences` | skinned vertices whose weights do not sum to 1, or with more than 4 joints |
| `far_triangles` | `make` only: the far version has more triangles than its target, or fails a check of shape that the model passes |

The result of `check` and `make` has one shape; every key is always there
(`null` when it does not apply), and `schema_version` changes if a key ever
does:

<!-- check-schema -->
```json
{
  "$schema": "https://json-schema.org/draft/2020-12/schema",
  "title": "meshforge check / make result",
  "type": "object",
  "additionalProperties": false,
  "required": ["schema_version", "ok", "name", "budget", "triangles", "bytes", "far", "failed", "checks", "warnings", "creature", "files"],
  "properties": {
    "schema_version": {"const": 2},
    "ok": {"type": "boolean", "description": "Every check passed (exit 0); false: exit 3."},
    "name": {"type": "string"},
    "budget": {"enum": ["prop", "vehicle", "animal", "custom"], "description": "custom: a limit was given by hand."},
    "triangles": {"type": "integer"},
    "bytes": {"type": "integer", "description": "Size of the .glb (or of what a .mfs would export)."},
    "far": {
      "type": ["object", "null"],
      "description": "make: the far version. null for check.",
      "additionalProperties": false,
      "required": ["triangles", "target", "bytes"],
      "properties": {
        "triangles": {"type": "integer"},
        "target": {"type": "integer"},
        "bytes": {"type": "integer"}
      }
    },
    "failed": {"type": "array", "items": {"type": "string"}, "description": "Ids of the failed checks."},
    "checks": {
      "type": "array",
      "description": "Always the same ids, in this order.",
      "items": {
        "type": "object",
        "additionalProperties": false,
        "required": ["id", "ok", "value", "limit", "fix"],
        "properties": {
          "id": {"enum": ["triangles", "file_size", "texture_size", "textures_readable", "uvs", "materials", "material_count", "floating", "ground", "open_surfaces", "inside_out", "finite", "skin_weights", "skin_influences", "far_triangles"]},
          "ok": {"type": "boolean"},
          "value": {"type": ["number", "null"], "description": "Measured; null: does not apply to this model (then ok is true)."},
          "limit": {"type": ["number", "null"], "description": "Largest value that passes (ground: largest distance from y = 0); null: no limit."},
          "fix": {"type": ["string", "null"], "description": "What to do, when it failed."}
        }
      }
    },
    "warnings": {"type": "array", "items": {"type": "string"}},
    "creature": {
      "type": ["object", "null"],
      "description": "make: for a model with one animal, what creature.json holds. Else null.",
      "additionalProperties": false,
      "required": ["file", "bytes", "roles_version", "species", "spec_version", "seed", "roles", "triangles", "materials", "texture_px", "height_m", "clips", "walk_speed_mps", "far", "sources"],
      "properties": {
        "file": {"type": "string", "description": "The .glb it is about, in the same folder."},
        "bytes": {"type": "integer"},
        "roles_version": {"type": "string"},
        "species": {"type": "string"},
        "spec_version": {"type": "integer"},
        "seed": {"type": "integer"},
        "roles": {"type": "object", "description": "Joint role to node name, e.g. \"ankle.L\": \"ankle.L\"."},
        "triangles": {"type": "integer"},
        "materials": {"type": "integer"},
        "texture_px": {"type": ["integer", "null"], "description": "Longest side of the largest image; null: no image."},
        "height_m": {"type": "number", "description": "At the withers."},
        "clips": {"type": "array", "items": {"type": "string"}, "description": "The clips in the file that move its skeleton, as the file names them."},
        "walk_speed_mps": {"type": ["number", "null"], "description": "Move it at this speed and its feet do not slide; null: its walk clip is gone, or no longer the one it was made with."},
        "far": {
          "type": "object",
          "additionalProperties": false,
          "required": ["file", "triangles", "bytes"],
          "properties": {
            "file": {"type": "string"},
            "triangles": {"type": "integer"},
            "bytes": {"type": "integer"}
          }
        },
        "sources": {
          "type": "array",
          "items": {
            "type": "object",
            "additionalProperties": false,
            "required": ["what", "from", "licence"],
            "properties": {
              "what": {"type": "string"},
              "from": {"type": "string"},
              "licence": {"type": "string"}
            }
          }
        }
      }
    },
    "files": {
      "type": ["object", "null"],
      "description": "make: what was written. null for check.",
      "additionalProperties": false,
      "required": ["glb", "far_glb", "png", "json", "creature"],
      "properties": {
        "glb": {"type": "string"},
        "far_glb": {"type": "string"},
        "png": {"type": "string"},
        "json": {"type": "string"},
        "creature": {"type": ["string", "null"], "description": "creature.json, for an animal; else null."}
      }
    }
  }
}
```

A pass, `meshforge make '{"kind":"barrel"}' -o out`:

<!-- make-pass -->
```json
{
  "schema_version": 2,
  "ok": true,
  "name": "barrel",
  "budget": "prop",
  "triangles": 3288,
  "bytes": 273992,
  "far": {"triangles": 796, "target": 822, "bytes": 134804},
  "failed": [],
  "checks": [
    {"id": "triangles", "ok": true, "value": 3288, "limit": 5000, "fix": null},
    {"id": "file_size", "ok": true, "value": 273992, "limit": 1000000, "fix": null},
    {"id": "texture_size", "ok": true, "value": 512, "limit": 1024, "fix": null},
    {"id": "textures_readable", "ok": true, "value": 0, "limit": 0, "fix": null},
    {"id": "uvs", "ok": true, "value": 0.0, "limit": 0.01, "fix": null},
    {"id": "materials", "ok": true, "value": 0, "limit": 0, "fix": null},
    {"id": "material_count", "ok": true, "value": 2, "limit": null, "fix": null},
    {"id": "floating", "ok": true, "value": 0, "limit": 0, "fix": null},
    {"id": "ground", "ok": true, "value": 0.0, "limit": 0.0062, "fix": null},
    {"id": "open_surfaces", "ok": true, "value": 0, "limit": 0, "fix": null},
    {"id": "inside_out", "ok": true, "value": 0, "limit": 0, "fix": null},
    {"id": "finite", "ok": true, "value": 0, "limit": 0, "fix": null},
    {"id": "skin_weights", "ok": true, "value": null, "limit": null, "fix": null},
    {"id": "skin_influences", "ok": true, "value": null, "limit": null, "fix": null},
    {"id": "far_triangles", "ok": true, "value": 796, "limit": 822, "fix": null}
  ],
  "warnings": [],
  "creature": null,
  "files": {"glb": "out/barrel.glb", "far_glb": "out/barrel_far.glb", "png": "out/barrel.png", "json": "out/barrel.json", "creature": null}
}
```

A fail (exit 3), a lamp post with a moth in the air beside it,
`meshforge make '{"name":"lamp","commands":[{"op":"asset","kind":"lamp_post","name":"lamp"},{"op":"create_primitive","kind":"uv_sphere","name":"moth","radius":0.03,"center":[0.5,2.6,0]}]}' -o out`:

<!-- make-fail -->
```json
{
  "schema_version": 2,
  "ok": false,
  "name": "lamp",
  "budget": "prop",
  "triangles": 1668,
  "bytes": 147320,
  "far": {"triangles": 416, "target": 417, "bytes": 89992},
  "failed": ["materials", "floating"],
  "checks": [
    {"id": "triangles", "ok": true, "value": 1668, "limit": 5000, "fix": null},
    {"id": "file_size", "ok": true, "value": 147320, "limit": 1000000, "fix": null},
    {"id": "texture_size", "ok": true, "value": 256, "limit": 1024, "fix": null},
    {"id": "textures_readable", "ok": true, "value": 0, "limit": 0, "fix": null},
    {"id": "uvs", "ok": true, "value": 0.0, "limit": 0.01, "fix": null},
    {"id": "materials", "ok": false, "value": 224, "limit": 0, "fix": "triangles without a material (in moth): give them one. Run {\"op\":\"set_material\",\"object\":\"moth\",\"name\":\"paint\",\"color\":[0.5,0.3,0.15],\"target\":\"object\"}"},
    {"id": "material_count", "ok": true, "value": 2, "limit": null, "fix": null},
    {"id": "floating", "ok": false, "value": 1, "limit": 0, "fix": "nothing holds these up: 'moth': a part of 224 triangles, 0.06 x 0.06 x 0.06 m, centred at [0.5,2.6,0.0]. Move each until it touches, or connect it. Run {\"op\":\"transform\",\"object\":\"moth\",\"target\":\"object\",\"translate\":[-0.3121,0.0975,0.0]}"},
    {"id": "ground", "ok": true, "value": 0.0, "limit": 0.0157, "fix": null},
    {"id": "open_surfaces", "ok": true, "value": 0, "limit": 0, "fix": null},
    {"id": "inside_out", "ok": true, "value": 0, "limit": 0, "fix": null},
    {"id": "finite", "ok": true, "value": 0, "limit": 0, "fix": null},
    {"id": "skin_weights", "ok": true, "value": null, "limit": null, "fix": null},
    {"id": "skin_influences", "ok": true, "value": null, "limit": null, "fix": null},
    {"id": "far_triangles", "ok": true, "value": 416, "limit": 417, "fix": null}
  ],
  "warnings": [],
  "creature": null,
  "files": {"glb": "out/lamp.glb", "far_glb": "out/lamp_far.glb", "png": "out/lamp.png", "json": "out/lamp.json", "creature": null}
}
```

### ops (alias: commands)

Shows the commands of the API, generated from the core's schema
(`meshforge::command::schema::ops_schema()`), which its tests check against
the parser: every op, every field the parser accepts with its type,
whether it is required, default, range and allowed values; the full
`select` selector; every error code with its fields. Prose and extra
examples come from `docs/command-api.md`.

```sh
meshforge ops               # index: every op name, grouped (about 0.9 KB; JSON {"ops":{group:[names]},"aliases":{...},"usage":...})
meshforge ops revolve       # one op, short (about 0.7 KB): summary, fields with types and defaults, an example
meshforge ops transform boolean revolve   # several ops: signatures, one line of fields, types and defaults per op, then an example
meshforge ops extrude --long              # one op in full (JSON; "select" adds the selector schema, modifier ops the modifier types)
meshforge ops transform boolean --long    # several ops in full: {"commands":[...]}, in the order asked
meshforge ops extrude --sig               # one op as a signature
meshforge ops --sig         # every op as a signature (about 11 KB)
meshforge ops --all         # the whole API: {"commands":[...],"selector":{...},"modifier":{...},"error_codes":[...],"types":{...},...} (takes no op names)
meshforge ops --text        # any of the above as plain text (--all --text: the full list for humans)
meshforge ops --format json-schema          # JSON Schema (2020-12) of one command or a batch
meshforge ops extrude --format json-schema  # one op's schema
meshforge ops --format gbnf                 # GBNF grammar (llama.cpp) for constrained decoding
```

A signature reads `op: field: type, field?: type = default, ...`: `?`
marks an optional field, an enum lists its values in place of the type
(`mode: union|difference|intersection`), and `select` / bevel-style ops add
one line with the selector's keys. One op named gets the short form: its
summary, signature, the defaults that depend on another field
(create_primitive's `radius` and `segments` per `kind`) and an example,
`{"signatures":[{"op","summary","sig","defaults"?,"example"}],"more":...}`,
a few hundred bytes (`ops revolve`: about 0.75 KB, was 5.5 KB in full).
For an agent: the index once (or the common ops in SKILL.md), then
`meshforge ops A B` for the ops it needs in one call (signatures) or
`meshforge ops OP` for one; `--long` when a field's exact meaning, range
or the errors matter. Op aliases (`lathe`,
`tube`) resolve to their op.

`--format json-schema` and `--format gbnf` are generated
(`meshforge::command::schema_export`) from the same tables as `--all`'s
JSON, never written by hand; the core's tests check that every example in
`docs/command-api.md` validates against both. They print the document
itself (no `"ok"` key). The JSON Schema lists every key of every op (other
keys are invalid), types, enums, defaults, numeric ranges, the modifier and
selector objects, and the `reply` key every command takes. The grammar has
the same keys and types but expects each object's keys in schema order
(`op`, then the fields as `meshforge ops` lists them, then `reply`), as
GBNF has no unordered sets; it does not check numeric ranges.

Size (tokens estimated as bytes / 4): JSON Schema about 40.8 KB (about
10,200 tokens), GBNF about 19.2 KB (about 4,800 tokens), the default
`ops_schema` JSON (`ops --all`, without the docs' prose) about 42.6 KB (about 10,700 tokens). The largest ops are
`create_primitive`, `bevel` and `uv_unwrap` (about 2.3 to 2.6 KB of schema
each); most are 300 to 1,000 bytes.

One entry:

```json
{"op":"extrude","summary":"Region-extrudes faces along their normals by distance (negative = inwards) and selects the extruded caps.","fields":[{"name":"object","type":"string","required":true,"doc":"Object name."},{"name":"faces","type":"int[]","required":false,"doc":"Face ids (non-empty). Default: the object's current face selection."},{"name":"distance","type":"number","required":true,"doc":"Distance along the normals; negative extrudes inwards."}],"example":{"op":"extrude","object":"box","faces":[3],"distance":0.2},"examples":[...]}
```

Types: `string`, `number`, `int`, `bool`, `number[3]`, `int[]`, `int[2]`,
`string[]`, `int[2][]`, `modifier`, `modifier[]` (see `"modifier"`), `number | number[3]`, `string | number[3]`, `number[3|4]`,
`object` (keys under `fields`), `base64`, `selector` (see `"selector"`).
`range` is `{"min","max","min_exclusive"}`.

### info

```sh
meshforge info chair.glb [--text]
meshforge info crate.mfs [--text]      # a session: its objects, selections and history
```

With `--text`:

```text
chair.glb (glb, 4236 bytes)
  1 object(s): 56 vertices, 162 edges, 108 faces, 108 triangles; 0 material(s)
  bbox min [-0.5000, -0.8750, -0.5000] max [0.5000, 0.9750, 0.5000] size [1.0000, 1.8500, 1.0000]
  'chair': 56 verts, 162 edges, 108 faces (108 tris); 1 shell(s), closed
      attributes: corner[normal, uv0]
  skeletons: none
  morph targets: none
```

JSON fields (the default output): `objects`, `totals` (vertices, edges, faces, triangles), `bbox`
(what export writes: with modifiers, the evaluated stacks), `cage_bbox` (only
when some object has modifiers: the objects' own meshes),
`materials`, `skins`, `skeletons` (name, bones), `joints`, `morph_targets`
(meshforge does not import them), `animations`, `object_details[]` (per
object: counts, `shells`, `boundary_loops`, `boundary_edges`, `closed`,
`bbox` and `cage_bbox` (null without modifiers), `animal` (species and
`spec_version` of one made by `animal`, else null),
`attributes`, `skinned`, `max_influences`, `import` repairs:
non-manifold edges cut, vertices split, degenerate faces dropped;
`selection`: domain and count). For a `.mfs`, also `session`
(`session_format`, `logged_commands`, `max_faces`, `history`).

### validate

```sh
meshforge validate prop.glb [--text]      # also takes a .mfs
```

Imports the file and lists problems, each with `severity` (error, warning,
info), `kind`, `message` and `fix`: non-manifold geometry cut on import,
degenerate or zero-area faces, zero-length edges, isolated vertices, NaN
positions, open meshes, faces of one connected surface passing through each
other (`self_intersection`, an error: an unclamped bevel, a folded inset, an
over-thick solidify; the fix names `clamp`, `boolean` and solidify
`thickness`), separate parts of one object overlapping (`overlapping_parts`,
a warning: normal for kitbashed game props, the file stays valid; boolean
union them only if they must be one watertight surface), vertices of one
surface touching without sharing an edge (`touching_vertices`, a warning:
the surface pinches onto itself, typically a zero-thickness wall left by a
boolean of parts that only touch along a face; fine for rendering, but tools
that weld by distance count non-manifold edges there), broken connectivity
(`invalid_topology`, a meshforge bug: report the file),
suspicious scale, skin problems (no skeleton, joints out of range, unweighted
vertices, weights not summing to 1), and morph targets/animations that a
meshforge re-export would drop. Exit 1 if there is any error. With `--text`:

```text
fin.obj: valid (0 error(s), 1 warning(s))
  warning: 'fin' is non-manifold: 1 edges were shared by 3+ faces or had inconsistent winding (cut on import), 4 vertices split
      fix: in the source, remove duplicate/internal faces, make face winding (normals) consistent, ...
  info: 'fin' is open: 3 boundary loop(s) (holes or open edges)
      fix: fine for planes, cloth and cards; a solid prop should be closed (fill the holes in the source)
```

A box bevelled with `"width":0.8,"clamp":false`, exported and validated:

```text
block.glb: INVALID (1 error(s), 0 warning(s))
  error: 252 face pairs of one connected surface of 'block' pass through each other (e.g. faces [[12,15],[12,16],...])
      fix: an unclamped bevel or a folded inset does this: redo it with clamp: true or a smaller width. Parts welded into one surface that overlap: boolean union them instead. A solidify thicker than the gaps folds the inner shell: use a smaller thickness. query {"include":["faces"],"faces":[ids]} shows where those faces are
```

A crate with a smaller lid box overlapping it, joined into one object (exit 0):

```text
crate.glb: valid (0 error(s), 1 warning(s))
  warning: 8 face pairs of separate parts of 'crate' overlap (e.g. faces [[6,14],[6,15],...])
      fix: fine for games (overlapping kitbashed parts render correctly); boolean union them if they must be one watertight surface (3D printing, booleans, solidify)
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

Every step below is a real command run against meshforge 0.1.0. No vertex
or face ids are needed: the cube's faces are tagged (`top`, `bottom`,
`front`, ...; see "Tags" in `docs/command-api.md`), and edges are named by
rule.

`chair.json`:

```json
[
  {"op":"create_primitive","kind":"cube","name":"chair"},
  {"op":"transform","object":"chair","target":"object","scale":[1,0.15,1]},
  {"op":"loop_cut","object":"chair","select":{"edges":"horizontal"},"cuts":2},
  {"op":"select","object":"chair","select":{"tag":"bottom"}},
  {"op":"select","object":"chair","select":{"in_box":{"min":[-0.17,-1,-1],"max":[0.17,1,1]}},"mode":"subtract"},
  {"op":"select","object":"chair","select":{"in_box":{"min":[-1,-1,-0.17],"max":[1,1,0.17]}},"mode":"subtract"},
  {"op":"extrude","object":"chair","distance":0.8},
  {"op":"select","object":"chair","select":{"tag":"top"}},
  {"op":"select","object":"chair","select":{"in_box":{"min":[-1,-1,-1],"max":[1,1,-0.17]}},"mode":"intersect"},
  {"op":"extrude","object":"chair","distance":0.9}
]
```

```sh
# 1. A cube flattened into a seat (1 x 0.15 x 1); one loop_cut with
#    "edges":"horizontal" cuts both horizontal rings, so the seat is a 3x3
#    grid; the four bottom corner cells are extruded down into legs, the
#    back row of the top up into a backrest.
meshforge apply chair.json --session chair.mfs

# 2. Look at it, then write the asset.
meshforge preview chair.mfs -o chair.png --wireframe
meshforge apply --session chair.mfs -o chair.glb
meshforge validate chair.glb --text
```

stderr of step 1 (with `--full`; the default brief reply prints only the
lines with news, without counts or ids):

```text
[0] create_primitive 'chair'; created: chair; 8 verts, 12 edges, 6 faces; selection: 0 faces []
[1] transform 'chair'; moved 8 vertices; 8 verts, 12 edges, 6 faces; selection: 0 faces []
[2] loop_cut 'chair'; new faces: 24; new vertices: 24; 32 verts, 60 edges, 30 faces; selection: 0 faces []
[3] select 'chair'; 32 verts, 60 edges, 30 faces; selection: 9 faces [2,8,9,14,15,16,17,18,19]
[4] select 'chair'; 32 verts, 60 edges, 30 faces; selection: 6 faces [2,8,14,15,18,19]
[5] select 'chair'; 32 verts, 60 edges, 30 faces; selection: 4 faces [2,8,14,18]
[6] extrude 'chair'; new tags: extrude_wall, extruded; new faces: 16; new vertices: 16; 48 verts, 92 edges, 46 faces; selection: 4 faces [2,8,14,18]
[7] select 'chair'; 48 verts, 92 edges, 46 faces; selection: 9 faces [3,12,13,22,23,24,25,26,27]
[8] select 'chair'; 48 verts, 92 edges, 46 faces; selection: 3 faces [3,12,13]
[9] extrude 'chair'; new faces: 8; new vertices: 8; 56 verts, 108 edges, 54 faces; selection: 3 faces [3,12,13]
```

Before tags this took three calls: create and flatten the cube, `query`
its faces to look up vertex ids, then two loop cuts named by vertex pairs
(`"edge":[0,1]`, `"edge":[0,4]`) and the rest of the batch. The commands
shrink from 892 to 778 bytes and the replies the agent reads from 5520 to
4172 bytes (full replies), in one call instead of three, for the same chair (the test
`chair_example_with_tags_matches_the_id_version` checks it).

If something goes wrong, `{"op":"undo"}` (or `{"op":"undo","steps":3}`)
against the same session steps back.

## Experimental commands

`face-corner-metrics`, `hair-cards`, `hair-metrics`, `hair-synth`,
`hair-bench` and `hair-coverage` serve one character pipeline (heads and
hair cards). They are hidden from `meshforge --help`, may change in any
release, and are built only with the `experimental` cargo feature (on by
default; `cargo install meshforge-cli --no-default-features` leaves them out).
`meshforge <command> --help` still documents each; see
[face-corner-target.md](face-corner-target.md) and
[hair-coverage.md](hair-coverage.md).

`hair-look` (the CPU strand renderer on five seeded test grooms, with an
export for Blender) and `hair-ops` (grooming steps on `MFH1`/`MFHC` curve
files) drive the hair score in `bench-hair-look/`, which compares meshforge
hair against Blender Cycles and Blender's hair node groups (method in
`bench-blender/README.md`, "Hair score"). Same status: hidden, experimental.

## Notes

* **Face budget.** Every op predicts its output face count from its
  arguments *before* allocating, failing with
  `{"code":"budget_exceeded","estimated_faces":N,"limit":200000,"limit_kind":"object","field":"segments","hint":"lower segments/rings"}`
  (exit code 1, nothing changed). The default limit is 200000; `--max-faces N`
  (or `{"op":"set_limits","max_faces":N}`) changes it, and the session file
  stores it so later calls (and the replay) use the same limit. The session
  as a whole has `max_total_faces` (default 1000000; `--max-total-faces N`);
  going over it says `"limit_kind":"total"` (the per-object limit says
  `"limit_kind":"object"`). A file imported with `--in`
  that is too big fails the same way, with `fix:` naming the flag to raise.
* **Error fields.** A malformed command names the bad key by its full path
  and the type it takes: `{"code":"parse","field":"noise.seed","expected":"int",...}`,
  and stderr says `fix: 'noise.seed' takes int. ...`. A number outside the
  field's bound says the bound: `{"op":"array","count":-3}` gives
  `"field":"count","expected":"int, count >= 1"`, and
  `set_modifier` `"set":{"count":-1}` gives
  `{"code":"invalid_argument","field":"set.count","reason":"must be a whole number with count >= 1, got -1","valid_range":"count >= 1"}`.
  An unknown modifier type lists the modifier types (`subdivide, mirror, bevel, ...`).
* **Bounding boxes.** `bbox` everywhere (`info`, result `stats`, `query`,
  `--dry-run`, `-o` replies) is what export writes: for an object with a
  modifier stack, the evaluated mesh. Such objects also report `cage_bbox`,
  the box of their own mesh, which edits and selectors (`faces_in_box`, ...)
  act on. A radial fence (one 0.2 post at x=2, `array` count 8 around Y)
  reports `"bbox":{"min":[-2.1,-0.1,-2.1],"max":[2.1,0.1,2.1],...}` and
  `"cage_bbox":{"min":[1.9,-0.1,-0.1],"max":[2.1,0.1,0.1],...}`.
  Result `stats` counts follow the same rule: `tris`, `vertices`, `faces`
  are what export writes (the fence: 96 tris, 64 vertices, 48 faces) and
  `cage_tris`, `cage_vertices`, `cage_faces` the post itself (12, 8, 6).
  The result's `counts` and `query` `counts` stay the cage's (their ids
  are what edits take); `query` adds `counts.evaluated` for the stack.
* **Skinning** subcommands (`weights`, `transfer`) call `meshforge::weights`
  directly; the same work is also available as JSON commands
  (`create_skeleton`, `auto_weights`, `transfer_weights`).
* **Memory (native Linux builds).** The CLI keeps freed heap pages for reuse
  (glibc `mallopt`, the same policy as Blender's jemalloc), so repeated ops
  do not fault their arrays in again; a long session stays near its peak
  resident memory. Since 0.5.0: `MESHFORGE_MALLOC_RETAIN=0` keeps glibc's defaults;
  `MESHFORGE_REPORT_RSS=1` prints `rss_end_kib` and `rss_peak_kib` on stderr
  at exit (not for `make --agent`, which ends right after its reply). See
  bench-blender/README.md "Allocator".
* Units are metres, Y is up, the front of a model faces +Z.
