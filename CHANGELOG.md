# Changelog

All notable changes to meshforge are listed here: the crates (`meshforge`,
`meshforge-cli`, `meshforge-wasm`), the npm package and the browser runtime
folders Partii hosts at `/_partii/meshforge/<version>/`. The format follows
[Keep a Changelog](https://keepachangelog.com/en/1.1.0/); versions follow
[Semantic Versioning](https://semver.org/). From 0.2.0 on, the crates, the
npm package and the runtime share one version; the runtime release
candidates below carried crate version `0.1.0` (`info.crateVersion`).

For game code written against rc.1, the short upgrade guide is
"Changes in 0.2.0-rc.2" at the top of [docs/partii-runtime.md](docs/partii-runtime.md).

## [Unreleased]

### Added

- `apply --session` keeps a copy of a file of 0.7.1 or older before the first
  change, which raises it to a format those versions cannot open:
  `FILE.mfs.v1.bak`, named in the reply as `session_backup`. If the copy
  cannot be made, the call ends and the session is untouched;
  `--no-session-backup` saves without it.
- `session_format` in `info` and in the reply to a `query` without an
  `object`: the format of the `--session` file.

### Fixed

- Two `apply` calls on one session file at the same time: the one that saved
  last dropped what the other had saved, without a word. On Linux and macOS
  they now take turns. A call waits up to 30 seconds for its turn; if another is still working
  then, it ends with the error `session_busy` and has done nothing. One that
  finds the file changed after all ends with `session_changed` and saves
  nothing. `--no-session-lock` is for callers who lock the session file
  themselves. On Windows there are no turns, only that last check: send one
  call per file at a time (docs/cli.md, "Session files").
- The temporary file of a session save has a name nobody has. A file left
  behind by a call that was killed is never written to.
- A session file keeps its mode when it is saved (Unix), and its owner and
  group where the caller may set them. One that somebody had made private
  (0600) used to become a file with the default mode, usually readable by
  everyone. The copy (`.v1.bak`) is as private as the session (ACLs
  aside). New files get the default mode as before.
- Every error of `apply --session` has `session_saved`, also one that ends the
  call before the session is opened (a wrong command line aside). Memory refused
  while a file is read gives `too_much_work`, not `io`.

### Changed

- An `apply --session` that logs nothing (only `query`, `list_checkpoints`,
  exports) and sets no limit leaves the session file as it is, to the byte. It
  used to write it again, with the version of the program, `log_060` and the
  old defaults of a few commands filled in; the first change does that now.

## [0.8.0] - 2026-12-31

### Added

- **Voxel remesh** (`remesh`, op and modifier; library
  `ops::voxel_remesh`): any mesh rebuilt as an even grid of quads over the
  same volume, closed and manifold. Overlapping parts become their union,
  holes are closed (with a warning), a flat sheet is refused. Vertex
  colours, weights, shape keys, materials and tags carry over
  (approximately without `project`), UVs do not.
  Optional projection onto the old surface and adaptive simplification.
  Against Blender 5.0.1: with projection it lies further from the input than
  Blender's (largest distance 0.782 against 0.742% of the size) and has 3%
  fewer faces; on fine grids over noise it has more faces (7% at 700,000).
- **`skin_mesh`** and the `skin` modifier (`ops::skin_mesh`): square tubes
  with closed joints around a skeleton of points and edges, one radius per
  point; the op can also make the skeleton and the weights. X/Y radii and
  branch smoothing are not supported. Joints are built by other rules than
  Blender's, so face counts differ (10% fewer on the benchmark's creature).
- **`decimate` modifier**: edge collapse as a live stage of the stack.
  Stacks with a `remesh`, `decimate` or `skin` stage keep every stage
  within `max_faces`, as stacks with a boolean do. Its result lies further from the
  input than Blender's (1.158 against 0.970% at a tenth of the faces).
  Such stacks count by their real faces in the session total; a command
  (undo, redo and restore too) that makes live ones grow past `max_total_faces`
  is refused, and so is taking off the last such stage when it alone kept
  the rest of the stack below `max_faces`.
- Voxel remesh, the live `decimate` and skin add about 0.3 MB to the program
  (Linux x86-64) and 0.1 MB to the full wasm.
- New determinism pin `modifiers/remesh`; every existing pin is unchanged.
- Library: `Session::share_pictures` and `command::Pictures`. Sessions that
  share one paint a texture of `asset`, `vehicle` or a `preset` of
  `generate_texture` once between them, with the same results. It holds up to
  16 MB until it is dropped; triplanar bakes and textures from a `recipe` of
  your own are not shared.
- **Rig constraints and inverse kinematics** (`constraint_add`,
  `constraint_set`, `constraint_remove`; library `meshforge::constraints`):
  copy location / rotation / scale / transforms, limit location / rotation
  / scale, damped track, track to, stretch to, child of, and `ik`, on the
  joints of a skinned object, with influence, world / pose / local space
  and joint, point or object targets. They run on top of the pose in
  dependency order; loops are refused by name. Two-joint `ik` is closed
  form with a pole; longer chains take per-joint angle limits and optional
  stretch. A straight limb without a pole gets a warning. Out of reach, a
  chain without limits is straight, and one with limits comes as near as it
  finds.
- **`constraint_bake`** samples constrained joints over a frame range into
  a plain keyframed action, which exports to glTF. `export_glb` warns when
  live constraints would be lost.
- **`weights_adjust`** (levels, invert, quantize) and **`weights_mirror`**
  (swap or copy the sides of a symmetric mesh, left joints becoming right
  ones by name); library `skin_edit::{adjust_weights, mirror_weights,
  mirror_layer, flip_joint_name}`.
- New determinism pins `rig/constraints`, `rig/weights_mirror` and
  `rig/weights_swap`; every existing pin is unchanged.
- **Curves**: curve objects made of Bezier (auto, vector, aligned and free
  handles), poly and NURBS splines (weights, order, endpoint, cyclic), with
  tilt and radius per point and minimum, Z-up or Y-up twist
  (`curve_create`, `curve_edit`; library: `meshforge::curve`).
- **`curve_to_mesh`**: round bevel, extrude, custom profiles, taper, caps,
  and filled plates with holes from flat curves; closed manifold results
  with UVs along the length and face tags.
- **`curve_deform` modifier**: lays a mesh along a curve object, live, as
  Blender's Curve modifier (all six axes, stretch, bounds).
- **Text on a curve**: `create_text` takes `curve` and `curve_offset`.
  Rust: `ModifierKind` has a new variant `CurveDeform`, `Operand` a new
  variant `Curve`, `Command` the three commands, and `Command::CreateText`
  the two fields: a `match` or literal that names them all needs them.
  Constraints and curves add about 0.8 MB to the program (Linux x86-64) and
  0.4 MB to the full wasm.
- **`query` and `meshforge info` say which version an animal is**: `animal`
  holds its `species` and `spec_version`. Rust: `QueryOutput` has the new
  field `animal`, so a literal that names every field needs it.
- `Command::from_json(&serde_json::Value)` reads a command from JSON in
  memory without serde's buffered copy: the same values, refusals and error
  texts as `Deserialize`, which stays as it was. Only numbers differ, and only
  if another crate turns on serde_json's `arbitrary_precision` (see its docs).
- Rust, further new parts that a `match` or literal which names everything
  needs: `Command` has a variant for every command above, `ModifierKind` also
  `Remesh`, `Decimate` and `Skin`; `QueryOutput` and `ObjectPose` have
  `constraints`, `CommandResult` `constraints` and `curve`, `WeightsInfo`
  `unmatched`, `SceneRow` and `ObjectSummary` `splines`.

### Changed

- **Self-collision has a limit on memory.** `cloth_simulate` with
  `self_collision` (and `ClothSim`) ends with an error that says so once parts
  of the cloth lie in each other: more than 256 pairs of a vertex and a near
  triangle for each free vertex (at least 16,777,216, at most 67,108,864 in
  all). Until now it took memory until the system stopped it. Two layers have
  about 50 a vertex, however fine the cloth is (more in the fine parts of a
  very uneven mesh); no pair is left out to stay below the limit. It can take many seconds to get there. Session files that
  0.7.1 and older saved have no such limit (`Session::set_replay_070`).
- **`check_contacts` lists at most 100 failures.** With `require`, a scene
  of many objects in each other got a reply that grew with the square of their
  number (71 MB for 1,000). `failures` now holds 100 at most; if there are
  more, those with a `fix` come first, `failures_total` says how many there are
  and the hint says that the list is cut. Up to 100, the reply is what it was. The same holds for
  its warnings about open objects and for `weak`, and the memory it needs grows
  with the objects, not with their pairs; the time still grows with the pairs. Rust: `CommandError::CheckFailed` has
  the new field `failures_total`.
- **An edit counts with the modifiers on the mesh, by the faces they really
  make.** `subdivide` (or any other edit) of a mesh whose modifier stack would
  then be over `max_faces`, or take the session over `max_total_faces`, is
  refused with `budget_exceeded` and changes nothing. Before, only the mesh
  itself was counted: three levels under an `array` of 300 made 9.5 million
  faces and took 1.4 GB. An object that is over already can be made smaller or
  separated. Modifiers that read no other object are built up to a bound on
  the memory and their real faces counted, where an estimate from the mesh
  decided before: too low for a `bevel` by angle after `solidify`, and so high
  for a plain `bevel` that stacks were refused that fit. The same for one entry
  baked with `apply_modifier`. `total_faces` gives
  the real count for them too. Session files of 0.7.1 and older open as they
  were, and what they hold counts as before until it is changed; a program
  that runs its own list of such commands needs `Session::set_replay_070`.
  Editing a session of many objects with modifiers is faster too, as the count
  of the others is kept: with 200 of them, an `extrude` takes 0.86 instead of
  2.68 ms, and 1,000 mixed commands 629 instead of 1,043 ms (medians of 9 runs
  each on one VM).
  A refusal for this has a hint that names the object and what to change; as
  before, `field` is `modifier` for the commands that set modifiers. Those
  commands check their other arguments first now: a wrong `index` is said
  before the size. `decimate` makes triangles of quads: more faces with the
  modifiers are accepted if the triangles get fewer (not if the mesh itself
  would go over `max_faces`, or a stage far over it). The `bytes` of a checkpoint count what the stacks have
  built, which is now something else at times: they can be higher or lower
  than before for the same commands.
- `undo`, `redo` and `restore` may take the last `remesh`, `skin` or `decimate`
  stage off a stack whatever is left of it: it was accepted once.
- The full browser build starts faster and takes less memory: from the file to
  the result of a first small job 26.7 instead of 36.5 ms, and the process at
  94 instead of 174 MB after a small and a medium job (Node 24, medians of 15
  rounds, old and new in turn on one VM). Repeated jobs take the same time.
  The download is 0.4% larger with brotli (1,802,042 to 1,809,424 bytes) and
  0.3% smaller with gzip (2,444,664 to 2,438,254); the unpacked file goes from
  7,473,106 to 7,319,366. The program is 0.2 MB smaller (19.4 MB, Linux
  x86-64) and as fast as before. Results, replies and error texts are the same.
- The limits of the release check are now 7,450,000 bytes for the full wasm
  and 19,450,000 for the program, and there is a new one: no function of the
  full wasm may be over 150,000 bytes (`scripts/wasm-functions.mjs`; the
  largest was 466,155, now 78,954).
- `scripts/build-wasm.sh` and `scripts/npm-package.sh` no longer run `wasm-opt`
  when they find it: the result depended on the machine. The releases since
  0.5.0 were made without it.
- The wasm files no longer hold paths of the machine that built them: panic
  messages name a dependency's file as `/cargo/registry/...`. The same holds
  for the programs in the release archives; `scripts/release-binaries.sh` drops
  an archive that holds such a path and fails.
- `meshforge make` paints the textures of a ready-made kind, a car or a
  `preset` of `generate_texture` once for a model, its far version and the
  fixes it tries (not those of a `recipe` of your own, nor `triplanar` ones).
  The files are the same.
- The preview and the picture of `make` are drawn faster: a pixel is shaded
  once, for the face that is seen there, and only pixels inside a triangle's
  rows are looked at. The pictures are the same to the byte.
- **A smaller program**: the command reference that `meshforge ops` prints from
  is packed inside it and unpacked only when it is asked for: 217,296 bytes
  less (Linux x86-64). What `ops` prints is unchanged.
- **`animal`: better looking animals, as `"version":2`, the new default.** The
  cat and the fox have shaped lids, a mouth and hollow ears like the dog's own,
  with their own proportions; all three have a new coat with clean borders.
  `"version":1` still gives the animals of 0.7.0, to the bit, and session files
  that 0.7.0 saved open with them. Rust: `ANIMAL_SPEC_VERSION` is 2, and
  `AnimalSpec::new` gives version 2; set `version` to 1 for the old look. In
  version 2 the default `coat2` goes by `pattern`.
- **`asset`: seven better looking props.** The `staircase` has a landing on
  four stout legs, solid rails and a baluster on every tread, the `bridge`
  bent handrails, a lower rail and braces, the `potion_bottle` is filled to
  the glass, the `sword` and `axe` have ground edges on dark steel, the axe
  brass inlays and straps down its handle too, the `rock` is bedded stone,
  broken off in ledges, and the `lantern` is dark iron with a brass ring.
  Sizes and tags are as they were, and so are the fields, but that `axe` and
  `rock` now take `far` like most kinds. Materials: the handrails of the `staircase` and
  the `bridge` are `wood` instead of `wood_dark`, the sword has `brass`
  for `metal`, the axe `steel` and `brass`, the rock `rock` for `stone`, the
  lantern `dark_iron` and `brass` for `metal`. Session files that 0.7.0 saved
  keep the props they had, to the bit. Both looks together add 0.08 MB to the
  program and 0.04 MB to the wasm.
- **`make` can suggest the simpler version of a prop.** Where a ready-made kind
  is over its budget and simplifying it does not get there, the fix now offers
  the version meant for a distance, if the kind has one, and says that it is
  that.
- **`make` offers `"kind":"cat"` and `"kind":"fox"`** beside `"dog"`, now that
  they look as good.
- **A smaller program: commands are read straight from the JSON** instead of
  through serde's buffered copy of it. What is accepted, what is refused and
  every error text stay the same, and saved sessions open as before. A Rust
  program gets the smaller size too (about 2.7 MB) if it reads its commands through
  `Session` or `Command::from_json` and not through `Deserialize`.
- **A smaller program: the sparse solver no longer brings faer's dense
  kernels along**, about 3 MB that weights and UV unwrapping never ran. Their
  results are the same bits, and the public `LltAnalysis::new` still lets
  faer choose. `scripts/size-check.sh`, part of the release check, fails if
  the kernels come back or the program outgrows its limit, and the release
  check has a limit for the full browser wasm as well.
- NOTICE carries the licence of the AMD ordering inside faer and the notices
  inside libm, and `scripts/licenses.mjs` now fails on a licence file in a
  dependency that neither its Cargo.toml nor NOTICE names.
- **Session files (`.mfs`) are format 2** once they hold a command of this
  version, with a new field `log_070`; meshforge 0.7.0 and older refuse them.
  Files of 0.6.0 and 0.7.0 open as they were, and each command in them keeps
  the rules of the version that ran it. One that is only queried stays format
  1, which 0.7.0 opens. New for that: `Session::set_replay_070` (cargo feature
  `replay-060`).
- **Programs that keep their own logs of commands** and replay them through
  `Session` or the wasm build get the new import names. In Rust,
  `set_replay_070(true)` replays with those of 0.7.0; the wasm build has no
  such switch, so there correct the names in the log.
- **They also get the new animals**, as does a script that you run again: an
  `animal` without a `version` has another shape, other face and vertex
  numbers and other weights than in 0.7.0, so a later `select` by id picks
  other places. **What to do:** write `"version":1` into those commands. In
  Rust `set_replay_070(true)` does the same; for the wasm build `"version":1`
  is the only way.
- **Those seven props change in logs and scripts that you run again**, through
  `Session` or the wasm build: `staircase`, `bridge`, `potion_bottle`, `sword`,
  `axe`, `rock` and `lantern` have other shapes and other face and vertex
  numbers than in 0.7.0, so a later `select` by id picks other places. They
  have other materials too: a `set_material` for `stone` no longer recolours a
  rock (now `rock`), nor one for `metal` a lantern (`dark_iron`, `brass`) or a
  sword (`steel`, `brass`). There is no `version` field as `animal` has. **What
  to do:** select by tag, which has not changed, and name the new materials;
  in Rust `set_replay_070(true)` gives the props of 0.7.0.
- Rust: `ops::triangulate::TriangulateResult` has the new public field
  `folded` (breaking for code that writes or matches it without `..`).

### Fixed

- `query` with `validate` (`ops::self_intersections`) counts crossing faces
  without a list of all pairs once that would have over 8 million entries (1
  million in the 32-bit wasm builds; a pair of faces can have several) or there
  is no memory for it: its memory then follows the mesh. Up to there it is as
  fast as before; just above it takes up to 2.5 times as long, and 1.3 times
  for 2,000 cubes in each other (4.8 to 6.1 s, with 115 instead of 264 MB). The
  numbers and examples are the same.
- **Commands end with a reply when memory runs out or they panic.** Refused memory (on Unix:
  `ulimit -v`, a container that says no) and aborts ended `apply` and the others
  with an empty stdout, and a panic with exit 101. Now it is the usual JSON
  error, exit 1, with a hint that says what may have been written; with
  `--session` it has `session_saved`, and after `false` the session file is as
  it was. (`make --agent` had this already.) One case is left: where the limit
  leaves the main thread's stack no room to grow, the system ends the process
  with SIGSEGV and there is no reply.
- `make` no longer says "meshforge has a bug" where the system gives it no
  threads: the error is `too_much_work` and says what to allow.
- Library and browser runtime: after a refused command on an object that a
  checkpoint holds, a `restore` of that checkpoint made an undo step although
  nothing had changed. A session replayed from its accepted commands lacked
  that step, so a later `undo` could leave another scene there. The program
  and its session files were not affected: a call stops at a refused command.
- A boolean modifier added again after its operand had changed was measured
  against the limits by the operand as it was when the modifier was removed.
  It could be refused although it fits, or accepted although it takes the
  session past `max_total_faces`. Sessions of 0.7.x still open as they were.
  A program that replays a list of commands it kept from 0.7.1 itself can
  meet the new refusal: turn on `set_replay_070` (feature `replay-060`) for
  them.
- `hair_fur` failed with an internal error on an object whose UVs agree at a
  corner but differ along the edges beside it, as on a plain cube: such a
  vertex now gets one copy per group of faces in each shell layer
  (`hair_cards::fur::shells`). Fur that worked before is the same.
- `hair::HairCards::to_mesh` and `to_scene`: where a card's winding turns
  between two rows, the mesh has copies of the vertices there, and those had
  no UVs, normals or weights. They now carry the vertex's own.
- `animal`: should the skin ever have a vertex that the builder must copy, the
  copy now keeps its place instead of jumping to the origin. No animal known
  has one, and all of them are the same to the bit.
- `look_frames_glb`: corners at a vertex that the builder has to copy, as on
  a closed pillow of two quads, had the UV (0, 0). They keep their own.
- **A face with corners in line could get a reversed triangle** (an L-shaped
  floor plan, a quad with a corner on one of its sides), and so did most faces
  whose outline touches itself (two parts that meet at a corner): a diagonal
  passed through a corner, or outside the face. It showed as a flipped or
  doubled piece, and `boolean` left holes without a word. A flat face whose
  outline does not cross itself is now split without one, in what is drawn and
  exported, by every command that works on triangles and by `triangulate`;
  faces that were split right are split the same. An outline that touches
  itself needs some triangles without area, which `query` with `validate`
  counts as `zero_area_faces` once they are faces, and which can still leave holes in
  a `boolean`. Exceptions: quads that are bent, or that lie so far from the
  origin that rounding bends them, `beauty` on bent faces, polygons that take
  more work to split than the limit allows (outlines that touch themselves and
  need triangles without area: all with more than 256 corners, and a few from
  about 128 on),
  and quads that `triangulate` cuts by a `fixed` or a `shortest` or `longest`
  diagonal as told. `triangulate` now warns if it leaves folded triangles in
  faces with over four corners (`TriangulateResult::folded`).
  Session files that 0.7.1 and older saved open with the meshes they held
  (`Session::set_replay_070`). Only the evaluated and exported model can differ
  from 0.7.1, and only where such a face is still there or is read by a modifier
  that is still on an object: it is split by the new rule.
- `boolean` warns if its result has holes. It can still leave some where it cuts
  a side of a flat face that has a corner between two others on it (a bar with a
  point halfway along an edge). `query` (`validate`) and
  `meshforge check` (not of glTF, which has triangles) warn of
  faces that are left with triangles folded over others: most whose outline
  crosses itself, and large ones that touch themselves.
- Turning faces so that a seam or a sharp edge ends up on two pairs of faces
  (`recalculate_normals`, `flip_normals`): both copies of the edge keep the
  mark. Up to 0.7.1 at most one did, and joining them again could lose it. So
  seams, normals and unwraps after such a step can differ in a script that you
  run again; session files that 0.7.1 and older saved open as they were
  (`Session::set_replay_070`).
- `meshforge make` of a dog, cat or fox takes 1.12 to 1.27 times as long as in
  0.7.1, not 1.46 to 1.58 times (medians of five runs, Linux x86-64, 4 cores),
  and 1.03 to 1.06 times with `"version":1`, the animals of 0.7.0. Part of it:
  the distance function no longer tests for bent ears in its innermost loop.
  Every animal is the same to the bit.
- Browser runtime: `toThree` tries an image at a URL again if it failed to
  load before, at the earliest 1 second after the failure; that wait doubles
  with each failure, up to 60 seconds, and nothing is asked for without a
  call. Until now it stayed plain while any mesh used it. The first
  failure is still the only one written to the console, and `texturesReady`
  reports each.
- `meshforge make --agent` under a limit on address space (`ulimit -v`) could
  still end in SIGSEGV without a reply, when the main thread's stack had no
  room to grow. The work now runs on a stack of its own that is set aside
  before it starts. On Unix most other aborts, such as a full stack, are
  answered too: an error with the code `internal` and exit code 1, or the
  model as it was written before the fixes were tried. An abort before the
  recipe is read, or while the reply is being written, can still end without
  a whole reply.
  All threads now share one heap there: small models take about half the
  address space (a chair 120 MB, was 240) and no more memory than before.
- `import_gltf` with a node tree gave nodes that share a mesh each other's
  names, so that a command for `body` could edit `left`. Now every node keeps
  the name it has in the file. **What to do:** a script that edited `left`
  through the name `body`, or used `body.1`, now uses the file's own names;
  read `created_objects` to see what an import made. Files in which no nodes
  share a mesh get the names 0.7.0 gave them, but for these:
  - A changed or made-up name no longer takes the name of a node, or of a mesh
    no node has, that is called so (also with `keep_nodes` false). Of nodes `a`, `a`, `a.1` the
    second is now `a.2`; a node without a name, called as its mesh, gets a
    number if another node has that name, also where it has the only mesh: of
    a node `Chair` over a node without a name with the mesh `Chair`, the first
    now stays `Chair`. So names of nodes without a name, and numbers, can
    differ, and two made-up names can swap theirs (`node1.1`, `node1.2`).
  - An instance set whose name is taken gets the next number (`row.1`;
    it was `row.2`), and its place in the list of objects can differ.
  - With `name`, a node or a mesh no node has whose name is `""`, and a node
    without a name whose mesh is called `""`, is `name/object` or `name/node`,
    not `name/`.

  Where one mesh is on several nodes and `name` is given, all are called
  `name/node`; the first used to be `name`. An object of that name stops the
  import only if something in the file would be called just `name`.
- `import_gltf` of a file whose only mesh is that of an instance set always
  gives the set's `object` and `counts` in its reply, as for any file with one
  object. 0.7.0 left them out if the set is called otherwise than the mesh (or
  its first copy) or, with `name`, if the file has other nodes.

### Tests

- Session files that the released 0.7.0 saved open as they were
  (`tests/sessions_070.rs`), as those of 0.6.0 do.
- `make.py` of both takes only the released program, by its SHA-256.

## [0.7.1] - 2026-12-30

0.7.0 with one fix. Release notes:
[docs/releases/0.7.1.md](docs/releases/0.7.1.md).

### Fixed

- `apply_modifier` needed much more memory than its result, and its reply gave
  the size (`stats`) as if the modifiers were applied twice; fixed. The baked
  mesh is the same as before.

## [0.7.0] - 2026-12-28

Release notes, with what can break an upgrade:
[docs/releases/0.7.0.md](docs/releases/0.7.0.md). "The same bits" and
determinism pins describe tests on x86-64 Linux and wasm32, not a promise
for other platforms. The smooth normals in an exported GLB can differ in the
last bits even between those two.

### Added

- **New op `vehicle`: a ready-made car** as five objects, `body` and its
  children, the four wheels, with sliders for length, wheels, cabin and ride
  height, a colour, and a roof rack, a spoiler and a spare wheel to add. Each
  wheel's origin is its hub, in the session and in glTF, near and far, so it
  can be rolled, steered and keyed as it is.
  `meshforge make '{"kind":"car"}'` (or `"vehicle"`) writes it with its far version.
- **Browser runtime: `toThree` draws an object like its exported glb.**
  Textures (base colour, metalness and roughness, normal, occlusion, glow,
  anisotropy) with their sampling and UV transforms, cut-outs and blending,
  vertex colours, double-sided faces, tangents, further UV sets and the
  factors of the glTF material extensions three.js knows. 0.6.0 passed on
  colour, metalness and roughness only.
  - `meshData` has new fields: `colors`, `tangents`, `extraUvs`, `textures`,
    `images`, and `materials[i].gltf`, the glTF material as the exporter
    writes it. An image file is copied out of wasm once per session, also
    from the worker.
  - `toThree` still returns at once; textures appear when decoded, and
    `meshforge.texturesReady(mesh)` waits for them. Meshes share textures; one
    is disposed with the last material that uses it.
  - Changed output for games written for 0.6.0: painted vertex colours,
    textures, glow and `double_sided` now show, a see-through material no
    longer writes depth (as in GLTFLoader), and `alpha_mode` `opaque` ignores
    alpha. An unlit material is a `MeshBasicMaterial` and one with extension
    factors a `MeshPhysicalMaterial`, no longer a `MeshStandardMaterial`.
    `toThree(THREE, data, { material: { map: null, vertexColors: false } })`
    draws without pictures and vertex colours.
  - For library users: `io::gltf::surface` (what the exporter writes for a
    mesh's surface and materials) and `Session::export_materials` are public.
- **`animal`: a four-legged animal in one call** (`ops::creature`): a dog
  with shape dials, ear shapes, coat colours and seven
  patterns. One smooth skinned body (at most 9,600 triangles) with one
  1024 px coat texture, a skeleton named by joint role, weights, `idle` and
  `walk` clips whose planted feet do not slide at `walk_speed_mps`, and a
  hidden far version with a quarter of the triangles. `species` also takes
  cat and fox, which do not look as good yet. A file with one animal names
  its clips `idle` and `walk`, however many the session has. Moving, turning
  or evenly scaling an animal takes its skeleton, clips and far version along;
  `duplicate` makes a second animal. New determinism pin `ops/animal`.
- **`meshforge make '{"kind":"dog"}'`** (or `"animal"`): the animal, its own
  far version, a picture, the check result with the `animal` budget, and
  `creature.json` (joint roles, clips, sizes, walk speed, as the written files
  have them).
- **`meshforge make --agent`**, for tools that run `make` for an AI agent:
  `budget` by name only, no bytes of images, fonts or models in the recipe
  (new error code `raw_data`), a memory limit of 900 MB with an error that
  says so (2 GB without the option), images of at most 2048 x 2048 pixels,
  sixteen of 1024 x 1024 in all, and hints that only speak of the recipe. If
  the system refuses memory before that (`ulimit -v`), the reply is still an
  error with exit code 1 (on Unix).
- **Better-looking `asset` props, textured by default, and five new
  kinds.** Every kind is rebuilt with chamfered boards, joined parts and
  slight variation: a barrel of separate staves with a sunk lid and
  curved hoops; trees with a flared trunk, branches that end inside the
  crown, leaf cards over a dark clump, and a third shape (`"shape":
  "palm"`; `"pine"` is a new name for `cone`); a house with a stone
  footing, timbers, framed windows, shutters and a tiled roof. New kinds:
  `treasure_chest` (its lid is a tagged part on a hinge line; `open` turns
  it), `lantern`, `boat`, `market_stall` and `well`. Materials come with
  small neutral palette PNGs (`asset_*` images, made once per session and
  shared by every asset) that the material's colour tints.
  - `"textures":false` gives flat colours (no images, no vertex colours).
  - Calls, kinds, fields and sizes (but a round tree's) are unchanged; the meshes, face and
    part counts are not (a default chair has 828 triangles, was 72), and
    a rect or heater shield now has a `rim` tag too.
  - Every kind passes `meshforge make`'s checks: parts really touch what
    holds them. A barrel's hoops and lid use at most 48 `segments`.
  - Changed for existing calls, `"textures":false` too: a rock's facets have
    UV seams, so `decimate` stops at about 70 to 100 triangles on it (0.6.0:
    a rock had 80 to begin with; now 320, and its far version has 300). New
    parts bring materials to kinds that had none of them: `wood_dark`
    (table, fence, house), `metal` (house), `leather` (potion bottle, axe).
    Otherwise the flat look keeps every material name and colour.
  - Textured only: `steel` (the edges of sword and axe) and `brick` (the
    chimney) are new names, and `bottle_glass`, `potion` and `lamp_light`
    have deeper colours. `set_material` colours look darker on a textured
    prop: see "Textures" in the command docs for exact colours.
  - A tree's crown follows the `leaves` material it gets: leaf cards for
    the cut-out atlas, solid clumps for any other `leaves` in the session.
  - **A round tree is wider by default:** `size` is now [3.4, 4, 3.4], was
    [2, 4, 2], so a recipe that leaves `size` out gets a broad crown and
    needs more room. `"size":[2,4,2]` gives the narrow tree; pines keep
    [2, 4, 2]. An explicit `size` at least 0.64 times as wide as it is tall
    (mean of x and z) gets the broad crown too: [3,4,3] does, [2.5,4,2.5]
    does not.
  - A palm is [3, 4, 3] by default.
  - `generate_texture` gains ten presets: `wood_grain`, `bark`, `leaves`,
    `roof_tiles`, `leather`, `glass`, `plaster`, `iron`, `rock`, `masonry`.
  - `"far":true` builds a simple version for a distance: the same outline,
    size and colours from about a quarter of the triangles; small parts, and
    a material only they have (a house's `metal`), are left out. 15
    kinds and the palm have one (chair, table, stool, barrel, crate, house,
    fence, lamp post, staircase, bridge, shield, treasure chest, lantern,
    market stall, well).
  - New determinism pins `asset/kinds`, `asset/narrow_tree`, `asset/far` and
    `asset/textures`; no existing pin changed.
- **`meshforge make`'s far version**:
  - The far version of a kind is the simple one the generator builds, where
    it has one: a simplified house, crate, barrel or chest lost its windows
    or tore its boards and hoops. A test compares every kind's two versions
    from eight sides at 64 pixels.
  - A far version that simplifying left with a sliver turned round, a part
    hanging or a corner in the ground is repaired, where nothing moves by
    more than 2% of the model's size (its bounding box's diagonal). What the
    model has too stays: a room seen from inside, a lamp hung in the air.
- **Scene graph.** `parent` / `unparent` (keeping the world transform or
  not; cycles refused), `add_empty`, `set_transform`, `set_origin` and
  `collection`; `query` with `transform` gives local and world transforms.
  `export_glb` writes the node tree and `import_gltf` keeps it
  (`"keep_nodes":false` flattens). Sessions without scene commands or
  actions, and flat files without animations, export and import byte for byte
  as in 0.6.0. `parent` and
  `set_transform` take a skinned mesh's skeleton along, or refuse the move
  when something else uses it.
- **Linked duplicates.** `duplicate` with `"linked":true` shares the mesh:
  stored once, written once in glTF. `on_edit` (`all` or `single_user`,
  `set_linked_edit`) says what an edit does; `make_single_user` unlinks.
- **Scatter.** `scatter` spreads copies over a surface, at random by area or
  Poisson-disk, seeded and deterministic (see its docs for wasm32), with density from
  vertex groups, tags or a selection, and align, spin, tilt and scale ranges.
  Instances by default (plain glTF nodes, or `"instancing":"gpu"` for
  `EXT_mesh_gpu_instancing`), or one real mesh.
- **Cameras and lights.** `set_camera` and `set_light`, in glTF as cameras
  and `KHR_lights_punctual`, both ways.
- **Files.** `export_obj` (MTL, UVs, normals, groups), `export_ply` and
  `import_ply` (ASCII and binary, normals, UVs, colours), `export_3mf`. The
  CLI reads `.ply` and writes `.ply` and `.3mf`.
- **`meshforge make` and `check` with node trees.** The far version keeps
  every node's name, parent, place and animation, and
  objects that share a mesh share the simpler one. Linked copies and instances are counted and
  checked one by one, and `make` counts them against its face limit. `check`
  refuses a model that draws more than 20,000,000 faces with its copies
  (`too_much_work`). `Session::part_report` sees the copies too.
- **Edge slide and vertex slide** (`edge_slide`, `vertex_slide`;
  `ops::{edge_slide, vertex_slide}`): slide chains, loops or single
  vertices along the edges beside them with factor, even, flipped and
  clamp; UVs, colours, weights and shape keys stay in place on the surface.
- **Proportional editing** (`transform` with `proportional`;
  `ops::{proportional_weights, proportional_transform, Falloff}`): radius,
  seven falloffs, and connected-only distance measured over the surface.
  Each vertex takes its share of every angle as given (270 degrees at half
  weight turn it by 135, 360 by 180).
- **Bridge**: open edge chains (`chains`), curved bands (`interpolation`
  path or surface with `smoothness`), `profile`, `merge`, and cuts between
  loops of different sizes.
- **`limited_dissolve` takes `delimit`** (normal, material, seam, sharp, uv;
  `ops::limited_dissolve_with`).
- **Joint roles in glTF**: `Bone::role` is written to joint nodes as
  `extras.role` and read back. Files without roles are unchanged.
- `import_gltf` reads the transform animations of more nodes: unskinned mesh
  nodes and instance sets anywhere in the scene under parents that stay still
  (0.6.0: only nodes without a parent and at the origin). Such a node
  gets a mesh of its own. Animations of empties and under animated parents
  are still left out, with a warning.

### Changed

- **`schema_version` of the results of `make` and `check` is 2** (was 1). Two
  new keys, always there: `creature` (what `creature.json` holds, for a model
  with one animal; else null) and `files.creature` (its file name or null).
  Nothing was removed or renamed; `check` always gives `creature: null`.
- **`asset` props are textured by default.** The same call as in 0.6.0 gives
  another mesh, session images (`asset_*`), vertex colours and a bigger GLB
  (a default barrel 274 KB, was 59 KB). `"textures":false` gives flat colours
  without images, not the old shapes.
- **Behaviour change: an `export_*` command in a recipe of `make` is an
  error** (`file_access`, with the command's name and `failed_index`; nothing
  is written). 0.6.0 skipped it with a warning.
- **Behaviour change: `make` refuses the name `creature`** for every model:
  its `NAME.json` would be `creature.json`, the file that describes an animal.
- **Behaviour change: `import_gltf` keeps the node tree by default.** A file
  with parents, empties, cameras, lights, shared or instanced meshes now
  gives those objects too, and shared meshes come in as linked duplicates,
  stored once. Editing one of those, or giving it a modifier, still changes
  only that one, as in 0.6.0 (`on_edit` is `single_user`; `set_linked_edit`
  changes it). Links made with `duplicate` change together.
  `"keep_nodes":false` gives the old flat result. In the CLI, a command
  without `object` still means the only mesh, whatever empties are around it.
- **Behaviour change: an object's transform keys move with it.** In 0.6.0,
  `transform` of a whole object moved its vertices and left its transform keys
  acting about the scene's origin. Now every whole-object move (`transform`
  with target `object`, `set_transform`, `place`, a parent's move) takes the
  keys along, exactly, also between keys and in glTF. A stretch or mirror of
  an object whose keys turn or scale it, which 0.6.0 allowed, is refused and
  names the object and the action, also when the animation came from a file;
  `delete_action` lifts that.
- Transform keys of an object with a transform of its own (parented, placed
  with `set_transform`, given an origin, or read with its node) act about its
  own origin and axes, so a wheel placed on a hub and then keyed turns there.
  Objects without one use the scene's origin, as in 0.6.0.
- **Behaviour change: deleting an object deletes its transform and shape-key
  keys**, with a warning, and so does `join` for its sources (the first one's
  stay when the result has its name); undo restores them. In 0.6.0 they
  stayed, and a new object of that name got them.
- **Behaviour change: a skinned mesh moved as a whole takes its skeleton
  along** (`transform` with target `object`, `place`, `align`,
  `snap_to_surface`), so its actions play in the new place. In 0.6.0 the
  skeleton silently stayed behind. It still stays, now with a warning, when
  another object uses it too, and under a stretch or mirror, which a skeleton
  cannot follow. (An `animal` is moved whole or not at all.)
- **Behaviour change: more fields refuse a hair object.** `occluders`,
  `colliders`, `union_colliders`, `pin_to`, `rest_object`, `target_object`,
  `from_object`, `form` and `guides` of ops that work on meshes now answer
  `invalid_argument` ("NAME is a hair object; OP works on meshes"). 0.6.0 took
  a hair object there for an empty mesh.
- **Changed output: `dissolve` takes out border vertices with three or more
  edges** (`dissolve` with vertices, `ops::dissolve_verts`): it left a vertex
  on an open border where it was; now the faces around it merge and the
  border runs past it. The warning (`DissolveResult::skipped`) counts each
  vertex that stays once.
- **Changed output: dissolving at an open border keeps UVs** (`dissolve`
  with faces, edges or vertices, `limited_dissolve` and their `ops`): where
  the outline of a merged face ran along an open border, its corners there
  came back with UV (0, 0) and all other corner values zeroed, and border
  seams and sharp marks were lost. They now keep what they had, as the
  docs always said. Topology, positions and faces away from open borders
  are unchanged. The pin `edit/ops` moved for this.
- **`make`: errors and warnings no longer give advice a recipe cannot
  follow** (`set_limits`, `--max-faces`, `--in`, reading a `query`'s answer; the
  error for a `set_limits` in the recipe still names it, and one for a
  mistake in a `query` speaks of queries).
  Its search for fixes no longer tries fields that cannot help, so a kind
  that is over its budget whatever its fields say is answered sooner.
  Everywhere: a hint for `budget_exceeded` offers to raise the face limits
  only when faces are what is over (not for hair points, cloth work, shape
  keys and the like).
- CLI: a write with `-o` that is over the face budget fails with the code
  `budget_exceeded` (was `export`); the exit code is still 1.
- Replies: `query`'s `objects` listing and `meshforge info` have a new key
  `kind`, and `parent` and `collections` where set. Objects without a mesh
  (empties, cameras, lights) and instance sets have their own short form in
  the `objects` summary of a brief reply.
- Changed: a glTF accessor without a `bufferView` that stands for more than
  2^24 numbers is refused (0.6.0 filled up to 2^28 with zeros).
- Slower than Blender 5.0.1 on the same VM (bench-blender/README.md, phase
  `scene-io`): moving a tree of 1,000 objects with meshes of their own 0.35x
  and of 2,000 linked objects 0.81x, `export_ply` 0.52x. Random scatter,
  instances made real and `export_obj` tie; Poisson scatter 2.95x,
  `import_ply` 2.92x and glTF tree export 15.4x are faster.

### Fixed

- **Fixed: `generate_texture` stopped the browser runtime** (a wasm trap; the
  session was unusable afterwards), since 0.5.0: it read a clock browsers'
  wasm doesn't have. Its result's `ms` is 0 there.
- **Session files (`.mfs`) of 0.6.0 open as they were**, and files of older
  versions as 0.6.0 opened them. The commands they hold replay by 0.6.0's
  rules where this version changed what a command does or refuses (transform
  keys, skeletons, `asset`, `dissolve`, `limited_dissolve`, `import_gltf`, hair objects
  as operands), also after this version has added to the file and saved it
  (`log_060` in the file; "Session files" in `docs/cli.md`). The exception is `bisect`: its cuts
  follow this version's rules (next entry), so a file that went on to edit the
  faces of a cut that is capped differently now may open differently, or not
  at all.
  - Files saved by development builds between 0.6.0 and this version have no
    `log_060`, so all of their commands replay by 0.6.0's rules.
- **Fixed: `bisect` with `fill` closes cuts whose loops touch**: a plane through a
  saddle vertex (a tilted cut through a ring, say) gives loops that meet
  at that vertex, and they were left open, with a warning. They are now
  rejoined there and filled; where the kept side only holds together at
  that point, each part gets its own copy of the vertex. Cuts that only
  graze the surface, and caps over faces already lying in the plane, close
  too. Caps are now checked for folds: a loop whose cap would lie on top
  of itself (the object passes through itself there, say) stays open, with
  a warning, and counts in `BisectResult::unfilled_loops`. A cut loop that
  runs into a hole the mesh already had is still left open, but now it is
  counted and warned about too (`loops_into_holes`). A sharp edge at a
  copied vertex is no longer reported as dropped. Limits: a cap that
  cannot be checked, because its concave outlines are too long
  (from about 8,000 to 11,000 vertices on, depending on the shape, all
  loops together) or it has edges closer together than
  rounding, is made with a warning (`unchecked_caps`); rounding grows with
  the largest coordinate, so a tiny shape far from the origin (0.02 wide at
  height 10,000, say) can overlap itself unnoticed; separate loops are not checked against each
  other, so parts that overlap still get overlapping caps; and with
  `threshold` 0 a plane through existing vertices can still leave loops
  open or faces unsplit, with a warning. The check costs time, most
  on long concave outlines: a whole cut with a cap of 1,000 vertices takes
  about 1.2 ms instead of 0.1 ms, one of 8,000 vertices 64-70 ms instead of
  0.9 ms. With a convex cap a cut takes about 10 % longer, and a sphere of
  131,072 faces cut with a cap of 612 vertices about 20 % (6.0 ms instead
  of 5.2 ms). Where cut loops share a vertex, `bisect` works on a second
  copy of the mesh for a moment, which adds the size of the mesh to its
  peak memory. The `fill` command is
  unchanged.
- A refused `bridge` leaves the mesh exactly as it was; `ops::bridge_faces`
  put the faces back under new ids and lost their seams and sharp marks.
- glTF import checks accessor counts against their buffers before
  allocating.
- A `triangulate` over its work limit suggests `bisect`; it named a command
  that does not exist.
- Builds with the `gpu` feature: the command schema lists `cloth_simulate`'s
  `backend`, which the parser already took.

### For library users (breaking for exhaustive matches and struct literals)

Commands sent as JSON are not affected. No public item was removed. Matches
need the new arms (or `..`), literals the new fields (`None`, `false`, or
`..Default::default()` where the type has it).

- `command::Command`, new variants: `AddEmpty`, `Animal`, `Collection`,
  `EdgeSlide`, `Export3mf`, `ExportObj`, `ExportPly`, `ImportPly`,
  `MakeSingleUser`, `Parent`, `Scatter`, `SetCamera`, `SetLight`,
  `SetLinkedEdit`, `SetOrigin`, `SetTransform`, `Unparent`, `Vehicle` and
  `VertexSlide`. New fields: `Transform` (`proportional`), `Bridge` (`chains`,
  `interpolation`, `smoothness`, `profile`, `profile_shape`, `merge`,
  `merge_at`), `LimitedDissolve` (`delimit`), `ImportGltf` (`keep_nodes`),
  `ExportGlb` (`instancing`), `Duplicate` (`linked`, `on_edit`) and `Asset`
  (`open`, `textures`, `far`).
- Other `command` types: `QueryItem` has the variant `Transform`,
  `AssetKindArg` the five new kinds and `ShapeArg` `Palm`. New fields:
  `CommandResult` (`creature`, `node`, `instances`, `file_bytes`,
  `file_base64`, `mtl_base64`, `mtl_name`), `QueryOutput` (`node`), `SceneRow`
  (`node`), `ObjectSummary` (`kind`, `parent`, `collections`), `PartIssue`
  (`faces`) and `PartReport` (`cavities`). `ObjectPose` has a new private
  field: build it with `..Default::default()`.
- `ops`: `AssetKind` has five new variants (`ALL` has 21 entries, was 16),
  `AssetShape` has `Palm`, `AssetParams` the fields `open`, `far`, `textured`
  and `solid_leaves`. `BisectResult` has `loops_into_holes` and
  `unchecked_caps`. `BridgeOptions` has `curve`, `smoothness`, `profile`,
  `profile_shape` and `merge` and is no longer `Eq`; `BridgeResult` has
  `merged`; `BridgeError` has `MergeCounts`, `Chain` and `NotFinite`.
- `Bone` has the field `role`; `io::gltf::ExportOptions` has `tree` and
  `instancing`.
- `command::hints::HintEnv` has three new methods with defaults (`more`,
  `sees_replies`, `offers`).
- `SessionObject::mesh` is empty for a linked duplicate or
  a scatter set (use `stored_mesh`, or `world_mesh(op, max_faces)`, which
  builds the copies within a limit); `Session::preview_buffers` and
  `display_mesh` give `None` for a set over the budget
  (`Session::check_copies` gives the error).
- `meshforge-wasm`: `mesh_buffers`, `cage_buffers`, `render_data` and
  `selected_vertex_positions` throw for such a set. In Rust the first two
  return `Result<Option<MeshBuffers>, JsError>` and the last
  `Result<Vec<f32>, JsError>`.
- New: `Session::set_replay_060` behind the cargo feature `replay-060`, which
  replays command logs that 0.6.0 recorded.

## [0.6.0] - 2026-12-27

Release notes, with what can break an upgrade:
[docs/releases/0.6.0.md](docs/releases/0.6.0.md). Two notes for reading this
list. "Pinned hash unchanged" and "the same bits" describe tests on x86-64
Linux and wasm32; they are not a promise for other platforms, where the last
bits can differ. "OUTPUT CHANGE" on stiff cloth, caps, T-shirts and garments
is against earlier states of the main branch: these features are new since
0.5.0, so no released output changed.

- **`meshforge preview` draws textures** (both styles, sessions and model
  files): base colour maps with their UV transform, wrap modes and filter,
  times the material and vertex colour, with alpha cut-outs and blending.
  `--style beauty` also uses the normal, roughness/metallic, occlusion and
  emissive maps, and a material's metallic and roughness factors. Mipmaps
  and anisotropic filtering keep tiling textures from shimmering when
  small. PNG, JPEG and WebP; a texture that cannot be read is named in
  `warnings`, never drawn as silent grey. Faces of double-sided materials
  no longer count as visible back faces.
- **`meshforge check FILE --budget prop|vehicle|animal`**: is a model ready
  for a game? One JSON answer with a fixed list of checks (triangles, file
  and texture size, UVs, materials, floating parts, ground, holes,
  inside-out parts, NaN, skin weights), each with its value, limit and fix.
  Exit 3 when a check fails. `check --schema` prints the JSON Schema.
- **`meshforge make RECIPE -o DIR`**: from `{"kind":"barrel"}` or
  `{"commands":[...]}` to a GLB, a far version with a quarter of the
  triangles, a textured picture and the check result, in one call; nothing
  changes on disk when it fails. A recipe names no file, and its work is
  limited (faces, image pixels, bake samples, 60 seconds, 2 GB). The
  repairs a failed check suggests were tried first: the check passes with
  them.
- **`asset` bridge**: an arched deck's planks now rest on its beams (one
  curved beam a side; they hovered over straight ones), and very large
  bridges stand on their end posts.
- **Every command a hint suggests now parses.** A selector wrapped in
  `faces` (`"faces":{"tag":"hoops"}`) is answered with the form that works,
  `"select":{"tag":"hoops"}`, and no hint has `...` or `N` inside a command.
- New in the library: `Session::part_report` (connected parts: floating,
  open, inside out) and `Session::image`.
- **Known limits.** `check` has no time limit yet, so do not run it
  unattended on files from strangers. `make`'s memory guard works on Linux
  only. `make` has not been checked in the WebAssembly (WASI) build of the
  CLI, which `npx meshforge` runs, and probably does not work there, because
  it starts a thread. For a model of several objects `make` offers
  `decimate` as a fix only if every object simplifies well, so it sometimes
  gives words where a command would do. `bisect` with `fill` can leave a
  cut loop open when the plane passes exactly through existing vertices or
  lies on flat faces; the reply warns when it does. In rare cases the cap can
  overlap itself, and nothing warns about that.
- **Changed (breaking for exhaustive matches and struct literals), the rest
  of the list**: `Command` has 42 new variants; `ModifierKind`,
  `ExportNormals`, `NormalsArg`, `PrimitiveKind` and `QueryItem` have new
  variants too. New public fields: `ObjectPose` (`joints`, `transform`),
  `PoseInfo` (`keyed_joints`), `ClothInfo` (`backend`, `crossings`,
  `max_compression`, `max_stretch`, `target_distance`, `untangle`,
  `worst_edges`), `CommandResult` (`action`, `garment`, `hull`, `shading`,
  `shape_keys`, `weights`) and `QueryOutput` (`actions`, `shading`,
  `shape_keys`). No public item was removed.
- **`cloth_simulate` warns when stiff cloth has not converged**: with
  `stretch` of 10,000 N/m or more, a 95th-percentile strain above 10% gives a
  warning that names what to raise (`ClothReport::high_strain`).
- New in the library: `ClothSim::run_until_rest` (stops as `cloth_simulate`
  does) and `ClothOptions::euclidean_tethers` (off by default: straight,
  taut tethers to the nearest pin instead of attachments along the surface).
- **Dependencies**: the CLI now always includes `image-webp` and adds
  `zune-jpeg`, to read textures for the preview (recorded in `NOTICE`).
- **Docs correction**: `uv_unwrap` `quality: "high"` gives the 0.4.0 layout,
  which can differ from 0.3.1's (0.4.0 changed the packer): in our check a
  torus differed and a cylinder did not.
- **Docs correction**: generated textures, bakes, lightmaps and cloth are the
  same on every run and thread count of the same build, not on every machine
  as the command reference said: between platforms (x86-64, wasm32, ARM) the
  last bits can differ. Smooth normals in exported GLBs can also differ in
  the last bits between native and wasm32.

- **Faster shrinkwrap project and nearest** (output bit-identical; every
  pinned hash unchanged): the projection's BVH walk tests both children
  of a node in one 4-lane pass (x86_64 and aarch64; a ray with a NaN, an
  infinite origin or an axis-parallel direction keeps the one-box test),
  tests a leaf's triangles together and does not re-test a popped node
  while the best hit is unchanged; the target is built beside the input's
  vertex normals, without face normals a projection on the surface with
  no culling never reads; the nearest search measures both children's
  boxes in one pass. Against headless Blender 5.0.1 on one VM (5 paired
  rounds each side, Blender's 10 samples pooled): project 0.81x -> 1.21x
  (23.5 -> 15.8 ms; Blender 19.1 ms) and nearest 1.16x -> 1.29x (67.9 ->
  60.9 ms; Blender 78.8 ms), the branch winning 5 of 5 rounds on both.
  Ratios vary by machine: the entry below measured 0.96x for the same
  main code on another VM. Peak memory: project 5.0 vs Blender's 8.4 MiB
  (the box pairs add 0.4 MiB); nearest 4.5 vs Blender's 4.0 MiB, higher
  than Blender's and unchanged by this work.
- **Faster simple-deform bend and twist, and shrinkwrap project**
  (output bit-identical; every existing pinned hash unchanged): bend and
  twist reuse each ring's sine and cosine and scan their range in
  parallel; the shrinkwrap target builds its BVH in parallel (same tree
  at any thread count), builds vertex normal tables only for the snap
  modes that read them, and writes results in place. Against headless
  Blender 5.0.1 on the same VM: bend 0.87x -> 1.43x, twist 0.78x ->
  1.27x, shrinkwrap project 0.76x -> 0.96x (still slower), and project
  now peaks at 4.9 vs Blender's 8.1 MiB. Two new determinism pins
  (`modifiers/wrap_project`, `modifiers/deform_zero`) cover the new paths.
- **Drape rows in the Blender bench** (bench only; the library is
  unchanged and every pinned hash with it): five `cloth` cases of phase
  `drape-s1`. A ring poncho on the CC0 MakeHuman body (at Blender collision quality 2 and 5), a cape on a
  synthetic box robot, a square cloth on a table, and a hard pose (cloth
  caught in a 4 mm gap between two surfaces). New input generators
  `annulus`, `box` and `obj_zup` on both sides. `bench-quality` gets two
  opt-in judged checks: cloth/collider crossing pairs
  (`quality.body_crossings`) and at rest within the run
  (`quality.at_rest`). The new `drape-pics` binary writes each side's
  rest result as a GLB for `meshforge preview` (bodies only as a grey
  stand-in wearing the CC0 base layer). See bench-blender/README.md,
  "Drape rows".

- **Read an evaluated modifier stack without building it**
  (`ModifierStack::evaluate_view`, `evaluate_view_until`,
  `EvaluationView`, `MeshView`): when the last stages only move vertices,
  the view is their positions over the shared topology of the last stage
  that changed it (or the base), with `mesh_view()` for counts, bounds,
  face and vertex normals and triangles, and `to_mesh()` / `into_mesh()`
  for the same mesh `evaluate` returns. The view borrows the stack and the
  base, so neither can be edited while it lives. `evaluate` and
  `Evaluation` are unchanged. New `io::stl::export_stl_views` /
  `export_stl_views_to` and `command::preview_buffers_view` write the same
  bytes from a view as from the built mesh. The session uses the view for
  `export_stl` (API and CLI), the preview buffers (`mesh_buffers` in the
  wasm bindings), `query` counts, bbox, stats and `closed`, the reply
  summary and the stack report; `export_glb` builds the evaluated mesh once
  instead of copying it out of the cache. The wave along normals and the
  shrinkwrap projecting along vertex normals now also run on positions
  (their vertex normals computed from the input's topology and positions,
  the same bits). Outputs, exports and every determinism pin are unchanged.
  The bench's one-stage modifier rows now time `evaluate_view` (Blender's
  rows time the evaluated depsgraph without `to_mesh()`); `"result":
  "mesh"` in `op_params` or `MESHFORGE_EVAL_RESULT=mesh` times `evaluate`
  as before.

- **Drape show-through** (bench only; the library is unchanged): the
  opt-in `quality.layers` key reports, the same on both sides, the share
  of the garment's area where the layer under it (the CC0 base layer on
  the poncho rows) shows through or lies closer than the clearance. A new
  row `cloth_drape_body_poncho_5k_cq5_layer` (phase `drape-s1b`) makes the
  base layer a collider as well as the body. The `bench-weights --drape`
  lab runs the poncho and cape one setting at a time (native and wasm).

- **Drape plan row** (bench only; the library is unchanged): the case
  `cloth_drape_body_poncho_5k_cq5_plan` (phase `drape-s1c`) runs our
  side as a 1.6k proxy at 64 substeps with rest exclusion and the base
  layer's p95 offset as clearance, and places the 5.3k poncho on it at the
  end (`op_params.meshforge.plan`); Blender's side is the cq5 scene. Not
  yet Blender's equal: compression is worse (p95 7.72 % vs 2.09 %, from
  the follow; the relax that fixes it is not in the row); show-through is
  not like for like (ours keeps a 13 mm clearance from the base layer;
  Blender with the layer as a collider gets 0.5 %); the neckline is wide
  and does not gather like Blender's (11.5 vs 7.7 cm radius); coarse
  proxies miss box edges. `bench-weights --drape s1c` is the lab.

- **Bench inputs on a fresh clone**: `meshforge-bench` now makes every
  input the selected rows read before the first case (untimed): the
  written inputs (`weights_body`, textured and animated GLBs, hair-card
  strands) into `$MESHFORGE_BENCH_INPUTS` or a per-build folder under
  `.cache/bench-inputs/`, and the `param_set` subset through
  `fetch_param_subset.py` (sha256-pinned). `--ensure-inputs` does only that;
  `blender_bench.py` uses it when `MESHFORGE_BENCH_INPUTS` is not set, and
  fetches `param_set` itself. A missing input now stops the run with exit 2
  and the reason. Before, rows such as `uv_lightmap_pack` and the
  `weights_*_body` rows failed when a script ran the bench without
  `bench_lib.sh`. Inputs are unchanged (same files, same bytes), so earlier
  numbers stay comparable.

- **Move-only modifier stages no longer copy the whole mesh.** A stage that
  only moves vertices (simple_deform, lattice, smooth, cast, a wave that
  does not move along vertex normals and a shrinkwrap that does not project
  along them) now writes a new positions buffer over its input's mesh; a
  later stage that changes topology, or the evaluation's result, builds the
  mesh once (its large arrays copied in parallel with `rayon`). Results,
  warnings, errors and every determinism pin are unchanged. A chain of
  three such stages on a 102k-vertex bar evaluates in about 3 ms instead of
  10 ms and no longer holds a whole mesh per stage in the cache.
  `ModifierStack::cached_meshes` now lists only the stages that hold a mesh
  of their own. `Mesh` and the edit ops are untouched.

- **Weld, Smooth and Cast modifiers** (`{"type":"weld","distance":0.001}`,
  `{"type":"smooth","factor":0.5,"repeat":10}`,
  `{"type":"cast","shape":"sphere","factor":1}`), new stack stages that
  follow Blender's modifiers of the same names, measured against Blender
  5.0.1 as a black box. Like every stage they are also one-shot edits
  through `apply_modifier`.
  - `weld` has two modes. `all` merges vertices strictly closer than
    `distance`, greedily in id order (not transitive, unlike `merge`).
    `connected` merges only along edges: in edge order, an edge joins the
    groups of its ends while their means are at most `distance` apart, so
    chains of short edges merge as in Blender. Each merged vertex sits at its group's
    mean, collapsed faces are removed, and marked seams and sharp edges
    stay marked when their ends still share an edge. Mode `all` keeps
    O(n) memory for any distance (no list of close pairs). It reuses merge
    by distance's grid and face rebuild (`ops::merge` exposes both inside
    the crate; merge's results are unchanged, and a mesh with a
    non-finite position is now left as it is instead of panicking).
  - `smooth` moves each vertex (open borders too) `factor` of the way to
    the mean of its edges' midpoints, `repeat` times, on the `axes` given.
    That is `smooth_vertices` at half the factor; the stage has its own
    loop with the neighbours taken from the edge list (`modifiers::smooth`).
  - `cast` moves vertices towards a sphere, a cylinder (along
    `cylinder_axis`, default `y`) or a cuboid about `center`, with
    Blender's `factor`, `radius`, `size` (0 = automatic),
    `size_from_radius` and axis mask. The automatic size is summed in f64;
    Blender's f32 sum differs by about 1e-5 relative on large meshes.
  - Smooth and cast stages skip the whole-mesh validation after the
    stage (they only move vertices) and check only that every position is
    still finite: a smooth with a factor outside 0..2 over many passes, or
    a cast with a huge size, fails and passes its input through.
  - Library: `modifiers::weld`, `WeldMode`, `modifiers::smooth`, `modifiers::cast`,
    `CastOptions`, `CastShape`, `ModifierKind::{Weld, Smooth, Cast}`.
  - Not offered: vertex groups, weld's only-loose-edges, cast's
    control-object rotation and scale, and the Laplacian and Corrective
    Smooth modifiers.
- **Shrinkwrap and wireframe modifiers.** `{"type":"shrinkwrap","target":"body","offset":0.01}`
  moves every vertex onto another object's surface, read live after that
  object's own modifiers, as Blender's Shrinkwrap modifier: `mode`
  `nearest` (closest surface point), `project` (rays along `axis` or the
  vertex normal, `positive` / `negative`, `cull`, `invert_cull`, `limit`)
  or `nearest_vertex`, and `snap` `on_surface`, `inside`, `outside`,
  `outside_surface` or `above_surface` for where `offset` goes. The target
  is bound like a live boolean's operand (cycles refused, renames follow,
  delete warns, hidden targets still read, undo). `{"type":"wireframe"}`
  turns face edges into four-sided struts as Blender's Wireframe modifier
  (`thickness` 0.02, `offset`, `even_thickness`, `relative_thickness`,
  `replace_original`, `boundary`); it makes exactly 2 faces per face
  corner (+2 per boundary edge with `boundary`, + the input's faces when
  kept), which is also its face-budget estimate. Library:
  `modifiers::wireframe`, `modifiers::shrinkwrap_to`. Board rows
  `shrinkwrap_nearest_sphere`, `shrinkwrap_project_sphere`,
  `wireframe_grid_64`, `wireframe_cube_32`.
  Message change for booleans too: the cycle refusal and the cycle stage
  error now say "through its (own) boolean or shrinkwrap modifiers" (was
  "boolean modifiers"); error codes and fields are unchanged.
- **Deform modifiers: `simple_deform`, `lattice`, `wave`** (like Blender's
  Simple Deform, Lattice and Wave; also usable once with `apply_modifier`).
  `simple_deform` twists, bends, tapers or stretches along `axis` in the
  frame of `origin` and `origin_rotate_deg` (Blender's origin object),
  with `limits` and, for taper and stretch, `lock`. `lattice` is a
  free-form deformation by `resolution` points per axis (2..=64) spanning
  `bounds_min`..`bounds_max` (default: the input's bounding box), moved
  with `points: [{index:[i,j,k], offset|position}]`, with B-spline
  (default), linear, Catmull-Rom or cardinal blending and `strength`.
  `wave` raises travelling crests along +Z or the normals at frame
  `time` (height, width, narrowness, speed, start, falloff, lifetime,
  cyclic). All three keep the topology and ids. Checked vertex by vertex
  against headless Blender 5.0.1 on 46 fixtures
  (`testdata/blender/deform_fixtures.json`, from
  `bench-blender/deform_fixtures.py`). Library: `modifiers::simple_deform`,
  `modifiers::lattice_deform`, `modifiers::wave`, and
  `ModifierKind::{SimpleDeform, Lattice, Wave}`. Board rows
  `deform_twist_bar`, `deform_bend_bar`, `deform_lattice_sphere`,
  `deform_wave_grid`. The schema gains the `int[3]` and `lattice_point[]`
  types.
  The stage cache key hashes meshes in parallel pieces (faster for every
  modifier stack; the key is only compared in memory).
- **Boolean work cap bounds the intersection pass.** `BooleanOptions::max_faces`
  (the `boolean` command's `max_faces`, and the modifier stack's work cap
  of 16 x `max_faces`, at least 65,536 triangles) used to be checked only
  after the intersection pass, whose point count can grow toward
  `tris(A) x tris(B)` on dense, overlapping or near-coplanar operands. Now
  the operands' triangle counts are checked before any work, and the pass
  stops as soon as its point records push the strict bound (triangles of
  both operands plus 12 per record) over the limit, so memory stays
  bounded, and so does time for triangle pairs that make points. Pairs
  whose boxes overlap but that do not cross make no points and are not
  counted, so they can still cost about `tris(A) x tris(B)` exact tests.
  The refusal is deterministic (it counts only records really found, so it
  refuses exactly when the full pass would, with or without rayon and on
  wasm); every refusal from the pass reports as `estimated_faces` the
  smallest strict bound above the limit, a lower bound on the real one.
  Results are bit-identical
  whenever the cap is not hit; with no limit the pass is unchanged.
- **Hide objects from export** (`{"op":"set_visibility","object":"cutter","hidden":true}`,
  like Blender's per-object render visibility): `export_glb` and
  `export_stl` leave hidden objects out (a warning when `objects` names
  some; `invalid_argument` when every object to export is hidden), and
  `"include_hidden":true` exports them too. A hidden object is still a
  boolean operand (command and live modifier) and its stack still
  evaluates, so a host cut by a hidden cutter exports alone with the cut.
  `query` shows `"hidden":true` (one object, `query.scene` rows, the
  `objects` listing), and so does a brief reply's `objects` summary.
  Undo, redo and checkpoints keep the flag; `rename_object` keeps it,
  `duplicate` copies it, `join` is hidden only when every source is.
  Visibility is not a geometry change: hosts that use the object as an
  operand are not re-read. A modifier command that binds a visible
  operand warns once with the `set_visibility` command to hide it (it
  never hides anything itself). Exports of sessions without hidden
  objects write the same bytes as before. The CLI's `--out` (`.glb`,
  `.stl`, `.obj`) and `--preview` leave hidden objects out too (the `.stl`
  file stays byte-equal to `export_stl`); with every object hidden they
  refuse with a hint that says so. Bakes, `place` and `check_contacts`
  still see hidden objects (unlike Blender's render visibility).
- **Changed (breaking for struct literals and exhaustive matches):**
  `Command::ExportGlb` and `Command::ExportStl` gained the field
  `include_hidden` (add `include_hidden: None`); `Command` gained the
  variant `SetVisibility` (exhaustive `match`es need an arm);
  `SceneRow`, `QueryOutput`, `CommandResult` and `ObjectSummary` gained
  the public field `hidden` (`ObjectSummary` has no `Default`: add
  `hidden: false`; the others can use `..Default::default()`), and
  `SessionObject` gained the public field `hidden` (read it; objects are
  made by the session).
- **Live boolean modifier** (`{"type":"boolean","with":"cutter","mode":"difference"}`
  in `add_modifier`, `set_modifier`, `set_modifiers`): a non-destructive
  union, difference or intersection with another object, read as it is
  now (its own modifiers applied), evaluated in stack order like the other
  modifiers (a mirror before it mirrors the input only, after it the cut
  too). Moving or editing the operand re-evaluates the object on the next
  command, from the boolean stage on (the operand's content is part of the
  stage cache key), and the reply lists the object in `changed_objects`;
  undo and redo do the same. `rename_object` renames the operand in every
  stack (undoable). Refused with `invalid_argument` on `modifier.with`
  (`set.with`, `modifiers[i].with`) when a command adds a boolean entry
  or changes its `with`: the object itself, a missing or hair object, and
  cycles at any depth (disabled entries count); entries already in the
  stack are not checked again. A deleted or open operand, a cycle made
  later by a rename or a new object, or an open stage input, makes the
  stage pass its input through with the reason in
  `modifiers.stages[i].error`; `delete_object` and `join` (without
  `keep_sources`) warn about each stage that used the object. Operands are
  read in bind pose. An empty operand leaves the input as it is (union,
  difference) or empty (intersection). Face budgets add a boolean stage's
  operand's faces, twice its triangles and the seam faces (several cuts add up); an
  operand edit that would take a host past `max_faces` makes that host's
  stage pass its input through, with a warning (once; again on undo and
  redo), and a rebind that takes the session past `max_total_faces` warns
  (once, not again while it stays over). Every stage of a stack with a
  boolean is also held to `max_faces` as it runs
  (`ModifierStack::set_face_limit`: each stage's real output is checked,
  other stages are also predicted on their real input, and a boolean's
  work is capped at 16 x `max_faces`, at least 65,536 triangles); a
  stage refused this way is listed in the reply's `warnings`, again on
  each command that edits or rebinds that object (an operand change,
  `set_limits`) while the refusal stands (library:
  `modifiers::is_limit_refusal`). An object loses the limit when its last
  boolean goes. Rebinding after a command skips hosts and operands whose
  state is unchanged (a nested host's stamp includes its limit); every
  host a command rebinds is evaluated for the coordinate check. Library: `ModifierKind::Boolean`,
  `BooleanModifierMode`, `ModifierStack::set_operand` / `set_operand_from` /
  `Operand` (bindings are derived state like the stage cache); `ModifierKind::apply` alone
  refuses a boolean (no operand). Exact and watertight, as the `boolean`
  command; the stage strips stored normals like subdivide. New
  determinism case `modifiers/boolean` (native, wasm32, with and without
  rayon). Bench rows `modstack_*`: the stack mirror, solidify, bevel,
  array, subdivide, boolean difference against Blender's modifiers on the
  evaluated depsgraph (bench-blender/README.md): one default boat VM, 4
  threads, 4.8x and 4.4x faster than Blender 5.0.1, less than half its
  peak memory, the same shape (Hausdorff 1.3e-5 % of the diagonal, closed
  both).

- **AO references stored, not rebuilt** (bench harness): the converged AO
  references (`bake_ao_terrain_1k_ref`: 1024², 4096 samples; and
  `bake_ao_terrain_2k_ref`: 2048², 1024 samples; seed 1, both sides,
  Blender 5.0.1, built on a default 4 vCPU boat VM at 0d8d3ab) are assets of
  the GitHub prerelease `bench-refs-ao-1`, and their sums are listed in
  `bench-blender/refs/SHA256SUMS`. The new `bench-blender/refs/fetch.sh`
  downloads them, checks them with `sha256sum -c` and prints the
  `MESHFORGE_BENCH_REFS` line; `run_farm.sh` and `run_mac.sh` call it for
  the references the selected rows need (`BENCH_FETCH_REFS=0` turns it
  off), so boards judge the AO rows without the 37-minute rebuild.
  `bake_ao_terrain_1k_ref` is now `"status": "reference"` like the 2k one,
  so a full `cases-bake.json` sweep no longer rebuilds it. Rebuild
  only when the case input, the Blender version or the sample count
  changes (`bench-blender/refs/README.md`).
- **Weight editing** (`weights_normalize`, `weights_limit`,
  `weights_clean`, `weights_smooth`, `vertex_group_add`,
  `vertex_group_rename`, `vertex_group_remove`, `vertex_group_assign`,
  `vertex_group_remove_from`; library `meshforge::skin_edit`): Blender's
  vertex-group tools on skin weights, so a body weighted by `auto_weights`
  can be cleaned up and an object rigged by hand without Blender.
  Normalize All with locked joints (a vertex whose weight is all locked,
  or locked over 1, stays and is warned about), Limit Total (default 4,
  renormalized unless `"normalize":false`; ties keep the lower joint),
  Clean (at or below a threshold, `keep_single`, one group or all,
  optional renormalize), Smooth (`(1 - factor) x own + factor x
  neighbour mean` per pass, every joint or one group, within a selection;
  more than 8 joints on a vertex keep the 8 largest with their sum).
  A group is a joint of the object's skeleton or a weight layer (a float
  vertex layer no joint deforms, also read by the hair masks).
  `vertex_group_assign` replaces, adds or subtracts a weight and, with
  `skeleton`, binds an unskinned prop to a joint. Every op takes a
  `select` selector, is one undo step, and replies `weights` (changed,
  removed, added, and the object's `max_influences`, `unnormalized`,
  `unweighted` afterwards; kept in brief replies). Serial, fixed-order f64
  sums: tests pin the same bits on x86-64 and wasm32, with and without rayon
  (determinism case `rig/weights`). Blender rows `weights_*` on the bench
  (`bench-blender/rig_weights_bench.py`). The CLI's ops index has a `rig`
  group. Every weight edit first merges a joint listed twice on a vertex
  (a glTF file with `JOINTS_0` = [3, 3, ..]) into one influence, on the
  whole mesh, not only the selection. Smoothing
  one group does not push it into a vertex that already holds 8 other
  joints. `weights_smooth` work (vertices x repeat) is capped at 2^27.
- **`export_glb` `max_influences`**: 4 (default, as before: what three.js
  reads) or 8 (adds `JOINTS_1`/`WEIGHTS_1`). A vertex with more skin
  influences than the file holds keeps its largest, rescaled, and the
  result now warns (it was silent). The warning counts only objects with
  a skeleton that has joints, and counts raw entries (export does not merge
  a repeated joint, so the trim can drop a real influence). Unweighted
  vertices bind fully to joint 0 with 8 as with 4 (glTF needs weights to
  sum to 1).

- **AO bake rows judged again** (bench harness): `bake_ao_terrain_2k` is now
  judged like the 1k rows, by PSNR against Blender's converged bake of the
  same input (`bake_ao_terrain_2k_ref` in `cases-bake.json`: 2048², 1024
  samples, seed 1, `"status": "reference"`, run only when named). One
  default boat VM (4 vCPU, 4 threads each side, Blender 5.0.1), both
  references rebuilt in the same job: ours / Blender's PSNR against the
  reference 35.48 / 35.25 dB (`bake_ao_terrain_1k`), 39.55 / 35.25 dB
  (`bake_ao_terrain_1k_denoised`, ours 8 samples + denoise), 35.41 / 35.19
  dB (`bake_ao_terrain_2k`), all within tolerance; the two sides' references
  agree 58.93 dB (1k, 4096 samples) and 50.13 dB (2k).

- **Dissolve of many two-edge vertices is linear** (`dissolve` with
  vertices, `ops::dissolve_verts`, the straight-vertex step of
  `limited_dissolve`): the check that every face keeps 3 corners visited
  a face once per candidate vertex on it and walked the whole face each
  time, so dissolving half the corners of a 50000-gon took about 1.25e9
  corner visits. Each face around the candidates is now checked once (one
  pass, which gives the same result as the old repeat-until-stable
  loop). `Mesh::add_face` checks loops over 32 corners for a repeated
  vertex by sorting a copy instead of scanning every earlier corner (the
  same error, and the same first repeat, as before). Results are the same
  bit for bit: element ids, loop order, positions and the counts in
  `DissolveResult` match main on every timed case, and the pinned edit
  hashes hold. Paired timing, both builds in one default 4 vCPU boat VM
  (main 0d8d3ab against this change, median of 3 runs, two rounds): half
  the corners of a 20000 / 50000 / 100000-gon 387 / 2399 / 9882 ms to
  0.7 / 1.7 / 3.3 ms; a 20000-gon down to a triangle 742 to 0.6 ms;
  every corner of a 50000-gon asked for (nothing can go) 4749 to 1.0 ms;
  9279 two-edge vertices between merged 8 x 8 blocks of a 400 x 400 grid
  11.7 to 6.5 ms; `limited_dissolve` of a flat 500 x 500 grid 57.0 to
  48.4 ms.
- **UV segmentation memory** (`uv::unwrap` auto charts, `uv::lightmap_pack`
  with auto islands): slimmer segmentation tables, the same UVs bit for bit
  (17 UV bench cases compared with main at 1 and 4 threads, native). Face
  adjacency entries are packed to 12 bytes (neighbour face and shared edge
  length; a `(u32, f64)` pair took 16); the per-region patch subsets of
  large meshes share the whole mesh's face-to-patch map instead of one
  face-sized array each; the seed order is freed once the patches are
  built. Live heap at the peak, one default boat VM, main 13553c4 against
  this change: `uv_lightmap_pack` 16.2 to 14.7 MiB at 1 thread (16.9 to
  15.4 at 4), `uv_unwrap_pack` 10.3 to 9.2 MiB at 1 thread; bench memory
  (extra peak RSS) `uv_lightmap_pack` 21.2 to 20.1 MiB at 4 threads. Rows
  whose peak is the LSCM solve (`uv_unwrap_pack_high`, the 4k and 8k
  spheres) move by 0.1 MiB or less in live heap; their RSS moves within
  run-to-run noise (about 0.3 MiB). Speed unchanged within run-to-run
  noise (paired main vs branch rounds on default boat VMs).
- **Edit follow-ups** (`fill`, `dissolve`, `grid_fill`):
  - `fill` grouping now catches a loop that touches a coplanar outline
    only through the outline's vertices or along its edges (collinear
    contact) with no vertex strictly inside and no proper crossing: each
    edge is split at the outline vertices on it and the middle of each
    piece is placed. A piece inside the outline (a chord between its
    vertices, say), or a loop lying all along it (a copy), leaves both
    loops and the outline's group open with the overlap warning; contact
    from outside stays fine (only edges that make contact are split, so
    long shared runs stay cheap). This was the documented limitation.
    Contact means exact shared positions (within 1e-9 of the outline's
    size): a vertex set on a slanted outline edge is rounded off it by f32
    and counts as inside (both left open) or outside.
  - Sharp edges: dissolving two or more neighbouring vertices of a sharp
    chain together (each with just the chain's two sharp edges) now counts
    the joined sharp edge as carried, with no false "dropped sharp edges"
    warning; the chain's creases are still reported when its two ends
    already shared an edge (that edge is not their join), when the run
    branches, or when an end of the chain is removed too. Runs are found
    with a union-find (union by size, path halving), linear for long
    chains in any vertex order.
  - Test: `grid_fill` keeps non-key float layers a convex blend of the rim
    (a mask stays in its range) while `shape_key:*` layers get the Coons
    weights.
- **UV memory** (`uv::unwrap`, `uv::lightmap_pack`): less peak memory, the
  same UVs bit for bit (17 UV bench cases compared with main at 1 and 4
  threads). The packer writes packed UVs into the charts' own arrays (no
  second copy per chart); `lightmap_pack` with `faces: true` packs from flat
  per-face arrays with shared triangle fans and boundary rings (no small
  vectors per face); an auto or seam chart frees its wedge positions and
  boundary loops once it is laid out (positions are rebuilt from the mesh
  for the flip count; charts that pinned corners will re-flatten keep
  them); wedge positions are allocated to their exact count; patch
  segmentation keeps no per-face perimeters or centroids; and the box
  packer keeps its best width instead of a copy of its placements. Bench
  memory (extra peak RSS during the op, one default boat VM, 4 threads,
  main 8a0a8fc against this change): `uv_lightmap_pack_faces` 31.4 to
  10.1 MiB (Blender 12.1-12.6 on the same VMs), `uv_lightmap_pack` 23.5 to
  21 MiB, `uv_unwrap_pack` 25.1 to 23.9 MiB; the other auto-unwrap rows
  move by 0.1-0.5 MiB (their peak is the concurrent LSCM factorizations
  and the segmentation, unchanged). Project mode is unchanged.
- **`bisect`** (command, `ops::bisect`): cut an object along a plane, like
  Blender's Bisect: crossing edges and faces are split on the plane (UVs,
  colours and skin weights interpolated), `clear_inner` / `clear_outer`
  delete a side, `fill` closes each cut loop with one n-gon (nested loops,
  e.g. a cut through a ring, are triangulated), tagged `cap` and selected;
  a cut loop that runs into a hole the mesh already had stays open.
  Vertices within `threshold` (default 0.0001, Blender's) count as on the
  plane. Bench rows `bisect_sphere_fill`, `bisect_cube_cut`.
- **`bridge`** (command, `ops::bridge_loops`): join two open boundary loops
  with a band of faces, like Blender's Bridge Edge Loops: equal loops get
  quads at the closest rotation (`twist` shifts it; loops over 512
  vertices compare 256 sampled pairs per rotation) and `cuts` straight
  rings between them; unequal loops are zipped by arc length into quads and
  triangles. With `faces` (or the face selection when the object does not
  have exactly two open loops; `ops::bridge_faces`), two face regions are
  deleted and their holes bridged, as Blender does with faces selected (a
  tunnel, a handle); regions that are not two one-loop patches inside the
  surface are refused with the mesh unchanged. Band corners take the UVs
  of the faces beside the loops edge by edge (each side of a seam keeps
  its own), cut rings interpolate. Bench rows `bridge_sphere_band`,
  `bridge_faces_cube`.
- **`fill`** (command, `ops::fill_holes`, `ops::fill_fan`): close open
  loops with one n-gon each (Make Face), triangles with beauty flips
  (Fill; loops inside others stay holes) or `mode: "fan"`, triangles
  around a new vertex at each loop's mean (Make Face then Poke). A loop in
  the plane of a larger one (every vertex within 1e-4 of its size) and
  inside it (one vertex strictly inside, no edge touching its outline) is
  filled with it as a hole; one in its plane crossing it, or inside it
  touching it, is left open with that outline's whole group (a warning:
  the caps would overlap; also a loop that touches the outline only
  through its vertices or along its edges but runs inside it, and a copy
  of the outline); every
  other loop is filled along its own
  normal, so both rims of an open tube, both faces of an opening through
  a thin panel (tapered or not) and holes spread around a curved surface
  each get their own cap. Loops are matched through grids, so thousands
  of holes group quickly; if the grouping's work runs out no loop is
  filled (a warning), so no hole is ever capped over. An outline with its
  holes gets 64 n^2 triangulation steps (up to about 8192 vertices in
  all; larger ones are left open with a warning), and `mode: "triangles"`
  is refused (field `mode`) for loops over 2048 vertices
  (`ops::MAX_TRIANGULATED_LOOP`). The face budget counts each loop's vertices plus 2. New
  corners take the UVs and colours of the faces around the loop (as Make
  Face does), also for bisect's cap and grid fill; a fan centre or grid
  inside blends them. **`grid_fill`** (command, `ops::grid_fill`): a quad
  grid over one even loop (Coons patch between four sides of `span` and
  `n/2 - span` edges), like Blender's Grid Fill. Bench rows
  `fill_ngon_open_sphere`, `fill_beauty_open_sphere`,
  `fill_fan_open_sphere`, `grid_fill_open_sphere` (input generator
  `uv_sphere_cut`).
- **`dissolve`** (command, `ops::dissolve_faces` / `dissolve_edges` /
  `dissolve_verts`): merge connected faces into one face over their
  outline, merge the faces on both sides of edges, or remove vertices
  (fans merge; two-edge vertices leave their faces' outlines); UVs stay on
  their corners. **`limited_dissolve`** (command, `ops::limited_dissolve`):
  merge faces flat to within an angle and drop straight two-edge vertices
  (a refused merge is not rescanned until one of its regions grows; a
  joined edge is a seam, or sharp, when every edge it replaces was).
  Remaining corners keep their UVs and colours, merged faces the lowest
  face's material, removed vertices take their layers and weights with
  them (command docs, "What happens to the layers"). Bench rows
  `dissolve_faces_grid`, `dissolve_edges_grid`, `dissolve_verts_grid`,
  `limited_dissolve_cube`, `limited_dissolve_terrain`.
- New vertices of these edit ops (bisect's cut, bridge rings, a fan
  centre, a grid fill's inside) interpolate the vertex layers, so
  shape-key offsets stay aligned (a grid fill's inside takes the same
  Coons weights for its shape-key offsets as for its positions; other
  layers keep a convex blend); split edges stay sharp
  and surviving sharp edges keep their flag. The sharp-edge carry no
  longer warns about an edge an op split (its ends joined by sharp edges
  through new vertices: bisect, loop cut, subdivide) or two sharp edges a
  dissolve joined into one (not when their ends already shared an edge).
- These edit ops have a determinism case (`edit/ops` in
  `tests/determinism.rs` and `bench-weights --det-hash`: the same bits
  native and wasm32, with and without rayon) and a fuzz target (`cut`:
  bisect, fills, bridges and dissolves on small primitives; the budget
  predictors are upper bounds, refusals leave the mesh unchanged).
- **Shape keys, keyframes and actions; morph targets and animations in glTF** (new; the GLB of a scene without shape keys or actions is unchanged apart from JSON key order (the BIN chunk byte for byte), pinned by a golden test, and every pinned hash is unchanged). Shape keys: `meshforge::shape_keys` (offsets from the basis stored as vertex layers `shape_key:<name>`, so they follow edits; `ShapeKey {name, value, relative_to, slider_min, slider_max, mute}`; `blend` / `blend_into`, blocked and parallel with rayon, the same bits with or without it; `mirror_map` / `mirror_offsets` match vertices by mirrored position) and the commands `shape_key_add` (from the basis, the current mix, or another object with the same vertices), `shape_key_set` (value, relative key, slider, mute, rename), `shape_key_apply` (one key, or the whole blend into the basis), `shape_key_remove` and `shape_key_mirror`; each is one undo step, and the preview, `query`, `pose` and export show the blend before the modifier stack. Animation: `meshforge::anim` (`Curve` in glTF's layout with LINEAR, STEP and CUBICSPLINE, automatic cubic tangents, shortest-arc slerp; `Action`, `Channel`, `Target`, `Trs`) and the commands `keyframe` (joints in pose space, object transforms, shape-key weights, at a time or frame; remove keys), `sample_action` (poses every skinned object on an animated skeleton, sets shape-key values and object transforms; one undo step) and `delete_action`; renaming an object or a shape key moves its channels. `Scene` gains `actions` and `Object::shape_keys`. glTF: export writes shape keys as morph targets (`POSITION` and `NORMAL` offsets, sparse accessors when that is smaller, default `weights`, `extras.targetNames` plus `extras.meshforge_shape_keys` for the settings glTF has no place for), evaluated through the modifier stack, and actions as animations (TRS and `weights` channels; animated joints get TRS nodes); `export_glb` takes `animations` and `morph_normals`; `ExportOptions::morph_normals`; `ExportStats` counts targets and channels. Import reads them back (`gltf::import_full` also returns warnings); `import_gltf` replies `action`. `query` lists `shape_keys` (object) and `actions` (scene); `pose` replies `keyed_joints` when an action posed it.
- **Changed (breaking for struct literals):** `Scene` gained the public field `actions`, `Object` gained `shape_keys`, `ExportStats` gained `morph_targets`, `animation_channels`, `skipped_channels`, `resampled_weight_channels`, `nonuniform_animated_joints` and `skinned_object_channels`, and `ExportOptions` gained `morph_normals`: code that builds them with a struct literal must add the fields (or use `..Default::default()`, `Scene::new` and `Scene::add_object`).
- **Changed:** importing a glTF mesh with morph targets now gives the object shape keys (named from `extras.targetNames`, values from the default `weights`, muted values and other settings from `extras.meshforge_shape_keys`); before, targets were ignored. A file with more than 256 targets on a primitive is refused, and unreadable targets or animation channels (bad times, too many keys, non-finite values) are skipped with a warning. `transform`, `place` / `align` (surface alignment) and `snap_to_surface` (`align_normal`) now turn and scale shape-key offsets with their vertices, `mirror` reflects them on the mirrored half (welded seam vertices keep no offset across the plane), `duplicate` copies the keys, and `join` merges keys by name (zero offsets on parts without a key; a key whose settings differ from an earlier part's is renamed, e.g. `smile.001`, with a warning). `join` and glTF import refuse more than 2^26 shape-key offsets (vertex slots x keys), and animation import reads at most 2^25 key floats in all, checking each output's size against its path. `separate` gives each piece the object's keys, `spin` and `screw` turn each copy's offsets with it, and `convex_hull` of a whole object removes its keys with a warning (a partial hull keeps them and warns that the hull part has zero offsets). Morph-target normal offsets use the same shading as the exported normals (sharp edges, flat faces), so a key that moves nothing writes zero normal offsets. Export leaves out transform channels of skinned objects with a warning (glTF ignores a skinned mesh's own transform), and writes a one-key cubic channel as STEP.
- **Shading and normals commands** (opt-in: an object no shading command touched exports the same bytes as before; every pinned hash is unchanged). Faces can be flat or smooth (face layer `sharp_face`), edges can be marked sharp (`Mesh::set_sharp`, `is_sharp`, `sharp_edges`; they follow their edges like UV seams through compaction, `join`, `loop_cut`, `subdivide`, `mirror` and `array`, live in sessions and undo, and are written to glTF as `mesh.extras.meshforge_sharp_edges` and read back), and an object can carry custom normals in its corner `normal` layer. Normals blend across every edge except open borders, sharp edges and the edges of flat faces (`ops::corner_normals_with(mesh, mode, hard)`, `ops::shaded_corner_normals`, `ops::shading_normals`). New JSON commands: `shade_smooth`, `shade_flat`, `shade_auto_smooth` (Shade Smooth by Angle, static), `mark_sharp` / `clear_sharp` (edge ids, an edge selector, `from_seams`, `angle_deg`, `all`, or the selection), `weighted_normals` (`ops::weighted_normals`: face area, corner angle or both, `weight` 1..100, `threshold`, `keep_sharp`; measured against Blender 5.0.1's Weighted Normal modifier as a black box), `recalculate_normals` (`ops::recalculate_normals`: consistent winding per connected region, outwards by signed volume, closed and open meshes; `inside`), `flip_normals` (`ops::flip_faces`) and `set_normals` (`ops::set_custom_normals`: one `direction`, `from_object` (`ops::nearest_surface_normals`, the nearest face's normals interpolated) or `clear`); all take `faces` or `"target":"selection"`. Results carry `shading`; `query` `include: ["shading"]` adds `winding_conflicts` and the sharp edges. `export_glb`'s `normals` has a new default, `object`: the object's own shading (its custom normals if it has them, else its flat faces and sharp edges), which is `auto` (30 degrees) bit for bit when no shading command ran; `auto` and `smooth` also honour sharp edges and flat faces. `ExportNormals::Object(angle)`. Starting shading state never changes the look: on an object without it (shown as auto smooth at 30 degrees) the first change marks the edges auto smooth makes hard as sharp (`ops::ensure_shading`, `ops::auto_hard_edges`), and a command that changes nothing leaves no state (`clear_sharp` with nothing marked, `mark_sharp` on edges auto smooth already shows hard, `set_normals` `clear` without custom normals), so the export stays byte-identical; a `shade_*` that changes no face keeps custom normals. The freeze is made on the cage, so on an object with modifiers a partial first change (`mark_sharp`, `shade_*` with `faces`) runs only if the evaluated mesh keeps its look bit for bit, and is refused otherwise (a bevel modifier replaces the frozen edges, subdivide creases them) with a hint to set every face first. Every auto smooth and sharp-by-angle test uses the same cosine (libm `cosf`, so native and wasm32 agree). The modifier stage cache key now includes sharp edges and seams (marking a sharp edge on an object with modifiers re-evaluates them). Flat faces round-trip glTF as `mesh.extras.meshforge_flat_faces`. Edits carry sharp edges (followed by vertex, or at the same two positions after a rebuild: `bevel`, `boolean`, `decimate`, `merge_by_distance`) and warn about the ones lost; `bevel`, `solidify` and a merged `array` (ops and modifiers) keep the stretches of sharp edges they do not replace. `separate`, `symmetrize` and `spin` keep sharp edges like seams; `tris_to_quads` (`sharp`, default true) also keeps pairs apart across sharp edges and between flat and smooth faces; brief replies keep `shading`. `mark_sharp` drops normals an import brought in without shading state (they were not exported) and warns when custom normals override the sharp edges. `recalculate_normals` / `flip_normals` weld only open borders that coincide with conflicting winding (shells that only touch stay separate) and warn about dropped degenerate faces; `set_normals` `from_object` transfers per corner, keeping the source's hard edges. The CLI preview (`--shading object`, the default) and the wasm `meshData` (`normals: "object"`, the default) show the export's normals (`ops::effective_normals`). `ops::shade_auto_smooth` / `shade_auto_smooth_normals` share one face-normal pass, and the parallel corner normals keep neither a per-half-edge direction table nor a per-half-edge fan table (same bits, less memory); `flip_faces` of a whole object reverses it in place in one pass over the half-edges, and `shade_smooth` / `shade_flat` of a whole object without shading state write the new face layer directly. A geometry edit drops custom normals (the flags stay).

- **Wave-2 edit ops (Blender parity): smooth, separate, triangulate, tris to quads, symmetrize, convex hull, spin, screw; ico sphere and circle primitives** (new; nothing existing changes, every pinned hash is unchanged). Each is a library function and a JSON command with undo, budget, schema page and CLI listing. `ops::smooth_vertices` / `smooth`: Laplacian smoothing (factor, repeat, axis locks, pinned borders), `preserve_volume` (scales the moved part back to its volume each pass) and `taubin` (lambda/mu passes, Taubin 1995: no shrinking). `ops::split_parts`, `split_loose`, `split_by_material` / `separate` (`by`: `selected`, `loose`, `material`; new objects keep skeleton, weights, UVs, seams, pose and modifiers; names in one pass, linear in the part count; at most 10000 new objects per call, else `budget_exceeded` with `limit_kind` `objects`). `ops::triangulate_faces` / `triangulate` (quads: beauty, fixed, fixed alternate, shortest or longest diagonal; n-gons: ear clipping, or ear clipping plus Lawson flips up to 4096 corners; fans only when every fan triangle has positive area (apex kept away from straight corners), so collinear corners never give zero-area triangles; convex rings whose f32 corners wobble around straight (a finely divided circle n-gon), which used to be ear-clipped, now fan from a clean apex: their output changes, for the better; ear clipping keeps per-corner ear flags and re-tests only the clipped ear's neighbours, at most 4 m² steps; `ops::triangulate_work` and a `triangulate_work` budget refuse huge non-convex n-gons before running) and `ops::tris_to_quads` / `tris_to_quads` (normal and shape thresholds, flattest pairs first; seams, sharp edges, materials, UVs and colours as delimits). `ops::symmetrize` / `symmetrize` (clip at the plane with interpolated layers, mirror, weld). `ops::convex_hull`, `convex_hull_mesh_vertices` / `convex_hull` (exact Quickhull on Shewchuk's orient3d and orient2d via the `robust` crate, MIT OR Apache-2.0, recorded in NOTICE; replaces the chosen part or makes a new object; joins flat triangle pairs into quads by default; a replaced part is a separate shell, not welded; the new `hull` result field reports `{object, hull_vertices, triangles, faces, interior_points}`). `ops::spin` / `spin` and `screw` (sweep faces around an axis in steps, with offset per turn for screws; start and end caps, full-turn joins, on-axis vertices welded; caps, flips and joins decided per connected group of the faces; seams kept on flipped sweeps; the angle is right-handed about the axis, the opposite sign of Blender's Spin). `Mesh::ico_sphere(radius, subdivisions)` and `Mesh::circle(radius, segments, triangle_fan)`; `create_primitive` kinds `ico_sphere` (`subdivisions`) and `circle` (`fill`). The edit ops rebuild through a shared polygon-soup builder (`ops::rebuild`) that carries every vertex, corner and face layer, skin weights and seams. New determinism case `edit/wave2`. Blender comparison rows (`bench-blender/edit_b_bench.py`, `crates/meshforge-bench/src/edit_b.rs`): `smooth_noisy_sphere`, `separate_loose_cubes`, `triangulate_sphere`, `tris_to_quads_grid`, `symmetrize_noisy_sphere`, `convex_hull_noisy_sphere`, `spin_profile_half`, `ico_sphere_8`, `circle_fan_64k`.

- **Faster, bounded rest exclusion; `self_exclusion` and `untangle` in `cloth_simulate` and the browser runtime** (the ring exclusion, the default, is unchanged bit for bit; every pinned hash, `cloth/crease` included, is unchanged). With `SelfExclusion::Rest`, self-collision now finds its candidate lists at half a contact edge of margin (`REST_MARGIN_EDGES`; two with the rings; a push is still capped at two), so the lists are short and rebuilt more often, and keeps at most 64 candidate triangles a vertex, the nearest at each build (`SELF_REST_CANDIDATES`), so memory and work are bounded on any mesh. On the crease benchmark (`bench-weights --crease`, one boat VM, native and wasm32-wasip1 paired, 1-minute load at most 1.00 at each timed start) the rest exclusion's drape took 149.3 -> 76.5 ms a frame on the dress-form T-shirt (wasm 194.9 -> 93.3; the rings 65.7 / 81.9: 1.16 / 1.14x) and 69.0 -> 34.6 on the sheet over a sphere (wasm 81.1 -> 46.3; rings 23.7 / 30.4: 1.46 / 1.52x), with the same crossings on every case (shirt and sheet 0, capsule shirt and sleeve 0, the slumped tube 21,081) and the same final positions on all but the dress-form shirt (its max strain 0.2421 -> 0.2420). Its memory: 845 to 1,045 bytes per vertex on sheets, a crushed sphere and a strap (the rings 1,045 to 2,425), 2,201 on a capped 4000-segment cone (a vertex at the cap), within `CLOTH_SELF_REST_BYTES_PER_VERTEX` now on every case measured. Where more than 64 triangles are within reach of a vertex (many layers meeting, or a mesh far finer along one direction than its contact distance) the farther ones are not contacts until the next build. Self-collision's solve also caches each triangle's normal within a substep and skips pairs well off the plane early (same bits); the cache costs memory with either exclusion, the rings included (positions unchanged): about 60 to 130 bytes per vertex more at the peak on the measured cases (rings 1,426 to 1,480 on the sheets, 2,426 on the crushed sphere, 998 on the 6000-gon, 1,045 on the strap), still within `CLOTH_SELF_BYTES_PER_VERTEX`. A pair the cap leaves out loses its side history, so a crossing made while it is out can be kept as its side at the next build. `cloth_simulate` takes `self_exclusion` (`rings` | `rest`) and `untangle: true` (after the run; reply `cloth.untangle {before, before_complete, after, complete, rounds, moved, max_move}` and a warning if crossings are left), both charged to its work and memory budgets (`budget::self_rest_work`, `self_rest_bytes`, `untangle_bytes`; a memory or work refusal names `self_exclusion`, `untangle` or `check_crossings` when theirs is the largest extra, and its hint says how to leave it off). With `untangle`, `at_rest`, `rest_frame` and `rms_speed` still describe the run before it (the untangle stops the vertices it moves, which a later run starts from), so a settled drape is not reported, or warned about, as still moving; `self_exclusion` with `self_collision` off warns that it does nothing. The browser runtime's `meshforge.cloth()` takes `selfExclusion` and its cloth has `untangle(opts)` (camelCase options, queued after the steps called before it; CPU backend only), with types. The wasm engine's `untangle` is refused (field `mesh`) when its copies would take the cloth past the memory budget. `ClothSim::untangle` now also resets `run`'s substep rest count when it moves the cloth.

- **Cloth creases that do not pass through themselves** (opt-in; the defaults are unchanged, bit for bit, and every pinned hash is unchanged): `ClothOptions::self_exclusion` picks which vertex-triangle pairs self-collision leaves out. `SelfExclusion::Rings` (the default) is the four-link exclusion as before, which cannot see a crease folding one to three edges onto itself. `SelfExclusion::Rest` leaves out only a vertex's own triangles and those with a corner nearer than the contact distance at rest, measured along the mesh edges at their rest lengths (the rest-state exclusion of Bridson, Fedkiw and Anderson 2002), so it works with a pattern rest and a folded start. On the crease benchmark (`bench-weights -- --crease`, the same code native and wasm32-wasip1) it removes every crossing where the ring exclusion leaves them: the T-shirt on the dress form with arms in hatlab's light jersey, 45 crossing pairs to 0, and a sheet dropped on a sphere, 77 to 0 (all scans complete; 36 of the shirt's 45 crossings were triangles 0 to 1 links apart). It costs time: self-collision has each vertex's nearby triangles in its candidate list, about 2.3 to 2.7x the ms per frame on those cloths (shirt 64 to 163 ms native and 87 to 201 ms wasm, sheet 27 to 70 ms native and 35 to 85 ms wasm; one boat VM, paired runs). `ClothSim::untangle(mesh, colliders, &UntangleOptions)` (or `untangle_triangles` over a triangle list) and the free `ops::cloth::untangle(positions, triangles, pinned, rest, colliders, &UntangleOptions)` untangle a cloth that has passed through itself after a drape: in rounds, the crossing triangle pairs are found, each piercing edge's nearer end is taken back across the triangle, the region is smoothed (hems and cuffs along the boundary only) and drawn back towards its rest lengths and pushed out of the colliders; pins never move, the step keeps its best round, and the `UntangleReport` gives the crossings before and after. The moved vertices stop, the cloth is no longer at rest and self-collision starts afresh; a step that gains nothing changes nothing (bit for bit), and non-finite positions or rests are refused. It is a fallback, not a cure: it clears a patch pushed through a folded strip, but after the ring-exclusion drapes it leaves 14 of the shirt's 45 crossings and 58 of the sheet's 77 (no strain added); `SelfExclusion::Rest` is the fix. A tube standing on end that slumps into a crumple crosses itself in thousands of pairs either way (28,426 with rings, 21,081 with rest), mostly layers more than eight links apart. Budgets: the rest exclusion adds `CLOTH_SELF_REST_BYTES_PER_VERTEX` (2,048) per vertex to the memory estimate (`budget::self_rest_bytes`; measured in tests/cloth_sim_alloc.rs with the old candidate list alive during a rebuild: 1,033 to 1,675 bytes per vertex above the ring exclusion on sheets, a crushed sphere and a strap; a capped 4000-segment cone, its rim vertices 40x closer than its contact edge, takes 13,961 and is not covered) and `CLOTH_SELF_REST_WORK` (5) per vertex and substep plus its rings to the work estimate (`budget::self_rest_work`); `UntangleOptions::work` estimates an untangle (its scans, each at most `tests_per_triangle` tests per triangle, and every round's passes). In wasm: `ClothEngine` takes `self_exclusion` (`"rings"` or `"rest"`, charged in its memory and work checks) and has `untangle(options_json)` (refused on `max_rounds` past `MAX_CLOTH_WORK`); `cloth_simulate` and the browser runtime's `meshforge.cloth()` take both too (see the entry on `self_exclusion` and `untangle` above).
- **Cloth rest: per-face length scale, edge-length tables, lengths-only rests and zero-rest bending** (opt-in; without them every build is unchanged, bit for bit, and every pinned hash is unchanged): `ClothRest::length_scale` (`with_length_scale`, one factor in `[0.25, 4]` per face slot) multiplies every rest length after the metric (and its `SeamLength` rule): an edge of one face and a face's shear diagonals take that face's factor, an edge between two faces the mean `0.5 * (s1 + s2)`, so a region cut smaller (a shirt's underside) holds its lengths while its masses, areas, hinge weights, rest angles, bend links, shape-matching shape and self-collision contact size stay as they were; stretch, shear, the long-range attachments and `ClothSim::report`'s strain use the scaled lengths (the free `strain_report` measures the mesh's own lengths, so it does not see them). `RestMetric::EdgeLengths` (`ClothRest::from_edge_lengths`) gives every mesh edge's rest length from a table (missing, repeated or non-edge pairs are refused as `rest.edge_lengths`), with areas, masses and hinge weights from the start shape (it forces `LengthsOnly`; a zero length drops that edge's stretch but keeps it in the attachment graph at length 0). `ClothRest::measures: RestMeasures::{Rest, LengthsOnly}`: `LengthsOnly` takes only the lengths from a `Positions` or `Panels` rest. `RestBend::Zero`: hinges picked and modelled by the start shape (flat ones isometric, bent ones dihedral), every dihedral hinge resting at 0. `from_edge_lengths(table).with_bend(RestBend::Zero)` builds the same masses and constraints, bit for bit, as the 413ef025 build with per-edge lengths read from a table and zero rest angles (a test replays that build). `EdgeLengths`, `LengthsOnly` and `Zero` are Rust API only. In wasm only `length_scale` exists, as a trailing optional argument of the engine's `ClothEngine::set_rest` (one per triangle of `indices`, triangle meshes only; existing calls are unchanged); the JS runtime (`meshforge.cloth`'s `rest`) and the JSON commands (`cloth_simulate`) do not expose any of them yet. A `ClothState` restores only into a sim with the same scaled lengths.
- **Garment on a moving body** (new, provisional: the API may change in a minor release): `meshforge::ops::garment::walker`. `CapsuleBody` (an abstract mannequin of separate overlapping closed shells: torso with neck, upper arms, forearms, thighs, shins and a trapezius bridging neck and shoulders, so a shirt has no divot between trapezius and shoulder; `BodyParams` for height, chest, waist, shoulder width, arm girth and shoulder inset), `Motion` (`Still`, `Sway`, `Walk`; whole cycles return to the same pose exactly), `run_loop` (settle, ramp in, run `cycles` cycles and keep the last as one seamless loop, with per-frame reports and `LoopClosure`), `tshirt_for` / `tshirt_on` (a shirt sized to the body and sewn around its arms; any point left inside the body is lifted 1 mm (`LIFT_CLEARANCE`) outside, the shirt is refused if one finds no way out within `MAX_LIFT`, and a shirt with nothing inside is unchanged), `knit_jersey()` (light knit cloth settings) and the constants `SHIRT_EASE`, `SHIRT_HEM_FLARE`, `REST_ARM_DEG`, `STILL_PERIOD_S`, `MAX_TOTAL_FRAMES`, `MAX_KEPT_POINTS`. Nothing else changes: `GARMENT_HASH` and every pinned hash are unchanged.
- **Cloth shape and state** (opt-in; the solver is unchanged, bit for bit): `ClothSim::set_positions(positions, velocities)` puts a cloth in a given shape, `ClothSim::velocities()`, and `ClothSim::state()` / `ClothSim::restore(&ClothState)` save and restore everything that carries from frame to frame, so a restored sim steps on bit for bit (a state from another cloth, other options or another `ClothOptions::target` is refused). `strain_report(rest, positions, n_worst)` returns a `StrainReport` (max, p95, stretch, compression, worst edges), the strain `ClothSim::report` gives, without building a sim.
- **T-shirt A-line hem**: `TshirtParams::hem_flare` (default 0, unchanged shirt; 0..=0.15) runs each side seam out straight from the underarm to the hem. Rust API only for now; not in the garment command or runtime.
- **`cloth_walk` example** (`cargo run --release --example cloth_walk`): a T-shirt on the capsule body standing still, swaying or walking in place; prints one JSON line (closure, strain, penetrations, timing with the load check) and with `--out` writes the kept cycle and the body per frame for playback.
- **Decimate** uses less peak memory with the Hausdorff guard on a million-triangle UV sphere: about 54–57 MiB from a shared guard fan and smaller sort entries, then about 48 MiB more by sharing input positions by index in the guard walks. Collapse order and output hashes are unchanged.
- **Faster cloth contact on creased colliders** (output unchanged, bit for bit): the second-plane search skips collider BVH subtrees whose face-normal bounds rule out every triangle. Measured per frame on wasm (node): walking shirt 66.3 to 55.8 ms, fine cap 40.0 to 35.4 ms, small cap 14.7 to 12.2 ms. A collider keeps about 14 B more per triangle for the bounds (`ClothCollider::memory_bytes`, about 138 to 152 B per triangle).
- **Faster cloth stretch solve** (output unchanged, bit for bit): independent stretch constraints in long blocks now run interleaved; node wasm walking shirt about 56.6 → 53.2 ms per frame, fine cap about 36.4 → 34.6 ms (same boat VM, paired runs).
- **Lower UV memory use.** Unwrap shares corner indices across charts and stores fewer per-triangle solver indices. Projection reuses face area storage. Packed UVs are unchanged.
- **Cloth rest in the browser** (opt-in; without a rest the runtime's cloth is unchanged, so every pinned hash is unchanged): `meshforge.cloth({..., rest: {pattern, positions, bend, seamBendDeg, bendModelFrom}})` and the wasm `ClothEngine::set_rest(options_json, pattern, positions)` (before the first step) give a cloth a rest apart from its start shape, as `ClothSim::with_rest` and `cloth_simulate`'s `rest_from_pattern` / `rest_object` / `rest_bend` / `seam_bend_deg` / `bend_model_from`: `pattern` is u, v per corner of every triangle (flat arrays), `positions` a rest shape. `meshforge.garment()` (and `GarmentMesh::pattern`) now returns the shirt's `pattern` for it. The rest is checked when it is set (each refusal names its field, e.g. `rest.pattern`), counted in the memory budget (about 0.5 KiB per vertex) and used on the GPU backend too. New `ClothRest::validate(&mesh)`: the checks `with_rest` makes, without a build. A rest set through the runtime gives the same bits as `ClothSim::with_rest` natively (`REST_HASH`, pinned in crates/meshforge-wasm/src/cloth.rs and web/test/cloth.test.mjs).
- Shape matching now sums cluster goals per vertex in the same order, saving 16 bytes per membership at a cost of extra per-slot storage. On a 4,687-vertex cap with all panels stiff, wasm solver storage fell from 5,091,432 to 3,941,691 bytes. Sparse stiff regions can use more memory.
- **Cloth target pull** (opt-in; without it, or at strength 0, the solver is unchanged, bit for bit): `ClothOptions::target: Option<ClothTarget { positions, triangles, strength, max_dist, weights }>` draws a cloth weakly onto a surface, so a garment settles inside a fixed outside shape while its own lengths, bending and contacts make its folds. Each substep, as a force before the constraints (they answer it within the substep) and the contact pass (colliders keep the last word), every free vertex within `max_dist` of the surface is pulled towards its closest point there by a critically damped spring along that direction, integrated implicitly: rate `r = strength · weight` (1/s), stiffness `r²` and damping `2r` per unit mass, so a vertex left alone closes its gap with time constant `1 / r`, and motion along the surface is not damped. Stable while `strength x substep` stays under about 0.2 (a 40 cm sheet held at 60 1/s and 16 substeps of 1/24 s and folded through at 200; at 64 substeps it held); `cloth_simulate` warns past it with the substeps to use. It is a force like any other: under gravity alone a vertex held only by the pull hangs `g / r²` short of the surface (25 mm at 20, 4 mm at 50, 0.25 mm at 200). `ClothReport::target_distance` (`TargetDistance {mean, p95, max}`, over the free vertices). `cloth_simulate` takes `target_object` (any object, as shown), `target_strength` (default 20), `target_max_dist` (default 0.05 m) and `target_regions` (`[{select, weight}]`, at most 64), replies `target_distance`, and charges the target as one more collider in its budgets; CPU only (the GPU engine refuses it; `backend` `gpu` or `auto` runs such a call on the CPU). Tested with no collider and no gravity: a 20 cm sheet drawn onto a 30 cm ball comes down steadily (never rising more than 0.1 mm) and keeps some of its flatness at the weak default (mean 1.5 mm from the surface, the centre 3.3 mm inside, strain under 1 %), 0.5 mm at 60 1/s; a 40 cm sheet, which cannot lie flat on the ball, keeps folds standing up to 30 mm off it with low strain (p95 0.5 %); a sheet over a flat target under gravity hangs `g / r²` below it; deterministic run to run and on 1 or 4 threads. Where the target is also a collider the cloth stops a contact thickness off it.
- **Caps on any band shape**: `cap_from_pattern_on(pattern, structured, target_vertices, &BandShape)` with `BandShape::{Round, Oval {half_x, half_z}, Curve(points)}` (`Round` is `cap_from_pattern`, bit for bit). The shape is scaled to the pattern's band length (`Cap::band_scale`) and band points are spaced evenly along it; the head form, the hat block and the placement are the round ones carried onto it by scaling each azimuth's distance from the axis. The `garment` command's `band_shape` (`{"oval": [a, b]}` or `{"curve": [[x, z], ...]}`, 8..=10000 points round the Y axis) and the reply's `garment.cap.band_scale`. Measured on a six-panel crown pattern (not in the repository) with a 95 x 110 mm oval band (eased seams, structured, 3k vertices): crown height 110.2 mm for 110.0, the outside surface 1.1 mm from theirs on average (p95 3.0, front panels 0.7 / 1.3). A band shape is checked before any meshing (`BandShape::validate`): an oval's half axes, and a curve's distance from the axis, must stay within 4x.
- **Cap panels and edges by name** (`garment` command, kind `cap`): a face tag `panel:<name>` per panel (up to 32 panels), so `cloth_simulate`'s `regions` give one panel its own bend, stretch or shape stiffness (`{"select":{"tag":"panel:back_l"},"bend_scale":5}`), and `garment.edges`: every pattern edge's welded vertex ids, start to end, keyed `panel.edge` (about the edge's length over `spacing` ids each). The tshirt reply has no `edges`. A pattern's panel and edge names may not contain `.` (refused on `pattern`), so no two `garment.edges` keys can be the same.
- **Cap openings**: `CapPattern::band` (`with_band`; the command pattern's `band: [[panel, edge], ...]`) names the band's edges; without it every unsewn edge is the band, as before. Named, they must chain into one loop or one chain; the other unsewn edges are free: not pinned, not on the band, not held by the shaping (the head settle hangs them under gravity). A chain's ends must be joined by free edges (the opening): the ring the cap is shaped on is the chain plus the opening's width (the free edges' extent along x), and the hat block's area counts the opening's. Tested with an arched back opening (90 x 55 mm) cut from the two back panels: the band is the chain round the front, only the arch's two feet are on it, the arch stands free at the back, and the ring measures within 3 % of the pattern's.
- **Fixed: structured caps above about 3000 vertices caved in at the back** (seam turn 129°, 79 % of the back on the head at 12k vertices). The shaping's relaxation sweeps and the settle's substeps are tuned at 3000 vertices and do not scale with the mesh; a finer cap is now shaped at 3000 vertices and carried over in pattern space (as the T-shirt is), so it is the same crown (12k against 3k: crown height, seam turn, back contact and surface within test tolerances). A cap above about 3000 vertices is the 3000-vertex crown interpolated inside each coarse triangle (kept off the head, not settled again): it has no finer drape or ripple of its own, and its `settle_frames` is the coarse run's.
- **Caps settle at their pattern's rest**: the head settle runs with the flat pattern as the cloth's rest (`ClothSim::with_rest`, the panels' lengths, flat inside each panel) instead of the shaped start, so it gives back the length the relaxation and smoothing took (seams from 3.5..8.6 % short to 2.6..3.4 %, p95 compression 0.14 to 0.02 on the default cap); `Cap::cloth_rest()` gives that rest for wearing it. This changes every cap, at any resolution: on the head the crown is no longer held short against it, so it sits looser. At 1,500 vertices the structured cap's back contact goes from 0.47 to 0.13, the soft cap's head contact from 0.93 to 0.55 and its mean gap from 3 to 6.2 mm. CAP_HASH and the cap position hash change (re-pinned).
- **Cloth bending model by the start** (opt-in; the default is unchanged, so every pinned hash is unchanged): `ClothRest::bend_model` / `with_bend_model(BendModel::Start)` and `cloth_simulate` `bend_model_from: "start"` pick each hinge's model by the start's angle (or `shape`'s) as well as the rest angle, so under a flat rest a hinge bent at the start keeps the dihedral model and bends towards flat instead of turning isometric (`BendModel::Target`, the default). Measured on the default T-shirt (2,970 vertices, form with arms, pattern rest, flat bend, 36 frames): placed, worst size 0.58 % both, strain p95/max 1.1/27.1 % both, 0 crossings both; inflated 4 %, worst size 0.59 % target vs 0.54 % start, 0.7/24.3 vs 0.7/24.2 %, crossings 45 vs 50. Not better everywhere, so the default stays `target`. `bend_model_from` is refused when the rest angles are the start's (no rest, or `rest_bend: "start"`) and no `seam_bend_deg` is given. New determinism case `cloth/rest_start` (pinned, same on native and wasm32).
- **Cloth stops at rest by frame displacement** (OUTPUT CHANGE, cloth simulation): The default `cloth_simulate` setting `until_rest: true` now tests RMS speed between frame endpoints. Contact corrections can cancel within a frame, so simulation may stop on a different frame and return different positions. The documented tablecloth still stops at frame 104 with rest from frame 102, but its reported RMS speed changes from 0.0077391 to 0.0081381 m/s. Rust `ClothSim::run` retains the final-substep test to preserve generated cap geometry.
- **Lean wasm modelling package.** Enable the opt-in `meshforge-wasm` feature `core` with default features disabled or run `scripts/build-wasm.sh core` for sessions, previews, modelling and GLB I/O. The default JS API is unchanged.
- **Smaller wasm packages.** Linking only the cdylib for weights and LOD enables fat LTO and saves 32,914 bytes on weights and 32,416 bytes on LOD with Node gzip level 9. The build skips wasm-opt 108 because it breaks externref initialization.
- **Lower memory use.** Command processing and GLB export avoid redundant copies. Cloth uses fewer temporary allocations, saving two 64 KiB pages in the medium wasm example. Output hashes are unchanged.
- **Faster UV unwrap** (output unchanged, every pinned hash unchanged): UV unwrap stores only the lower triangle of each chart system, reuses patch and boundary traversal work, and skips quadratic solves when a triangle cannot limit the ARAP step.
- **Five-panel caps** now have one continuous front with a V-shaped dart sewn closed at the crown. Both sides match their neighbours, and the dart replaces the upper part of the six-panel centre seam. The six-panel draft is unchanged. The front's curved hem is drawn in the flat pattern (its two hem edges, `band_l` and `band_r`, meet smoothly at centre front and measure a third of the band) and is sewn into the band like any other band edge, so it composes with `band_shape`: an oval or curved band places the sewn band, hem included, on that shape (tested on a 95 x 110 mm oval).
- **Fixed: garment objects now get `uv0`.** `garment` meant to store each garment's pattern as corner UVs (pattern metres) but the layer was the wrong length and was silently dropped, so garment objects had no UVs; they now carry `uv0` and `export_glb` writes it as `TEXCOORD_0`. Positions, topology and `GARMENT_HASH` are unchanged.
- **Cloth rest apart from the start shape** (opt-in; without a rest the solver is unchanged, bit for bit: the pinned determinism hashes and `GARMENT_HASH` are unchanged). `ClothSim::with_rest(start, &ClothRest, pins, opts)`: `ClothRest { metric: Start | Positions | Panels(RestPanels), bend: Start | Flat | Rest | Shape | Hinges, seam_bend, shape }`; `RestPanels::from_sewn(&Sewn)` rests every edge at its length in its panel (seams: `SeamLength::Mean`, `First` or `Second`), flat inside panels, with an optional seam angle; a rest that does not fit the mesh is refused (`BadOption("rest.metric" | "rest.bend" | "rest.seam_bend" | "rest.shape", ...)`, naming the field at fault). `cloth_simulate` takes `rest_from_pattern` (the corner UVs as pattern metres, as `garment` writes them), `rest_object`, `rest_bend` (`flat`, `start`, `rest_object`) and `seam_bend_deg`; the budget adds `CLOTH_REST_BYTES_PER_VERTEX` (512). Measured (`examples/cloth_rest.rs`, dress form with arms): a T-shirt settled on the dress form keeps its sizes within 0.6 % of the pattern (1.1 % resting at its placed shape; 0.6 % against 3.9 % from a placement 4 % too large). New determinism case `cloth/rest`.
- **T-shirt neck stretch** (reporting; the shirt is unchanged, but the reply has one new field and a new warning above 1.2): `Garment::neck_stretch`, `garment.neck_stretch` and the runtime's `report.neck_stretch` give the neckline's length over its pattern length (`garment.neck_stretch` 0 in a reply means not reported: an older version). The hem and cuffs come out within 1 % of their pattern; the neckline is a rib band, stretched on purpose, and exempt from that bar. Measured on the default shirt: 1.15 on the built-in dress forms, 1.09 on a capsule torso (the crew neck is smaller than the form's neck base where its front drops, and the relaxation settles it there; with no form it relaxes to 1.00). Wider, shallower necklines stretch less on the dress forms (1.06 at `neck_width` 0.25, `neck_depth` 0.03), but no size measured comes within 1 %. A new warning above 1.2 (`NECK_STRETCH_WARNING`; e.g. a 0.32 m neckline on the capsule, 1.34) says `neck_width` does not suit the form and names both directions (narrower if the neckline sits low and wide on the shoulders, wider if it is stretched round the neck): the stretch alone does not say which. A placement that puts the neckline on a ring at its pattern length was tried: it is placed at 0.99 but relaxes back to 1.08, and it moved the cuffs on the form with arms past 1 %, so it was not kept.
- **T-shirt crossings** (OUTPUT CHANGE for shirts that crossed themselves; the default shirt on the built-in form with arms had none, so `GARMENT_HASH` and the web pins are unchanged): the relaxation that settles a placed shirt has no cloth-on-cloth contact, and where spare fabric has nothing under it (a sleeve on an armless form, past the end of an arm, under the arm) it folded so sharply that nearby triangles passed through each other (every crossing measured was a crease: the two triangles 1 to 3 edges apart; placement itself never crossed). After the coarse relaxation, after the transfer to the fine mesh and after the fine relaxation, the creases are now opened: up to 12 rounds of one crossing scan and, around the crossing triangles only, 4 smoothing passes, 4 passes back towards the pattern lengths and a push out of the form (asking every piece of the form again until none pushes, at most 4 rounds, as the relaxation does), then one more scan to count what is left; hems, cuffs and the neckline are not smoothed (smoothing pulls an open edge in), but the pull back and the push move them like any other vertex (leaving them out there left 7 crossings on the capsule's default shirt). Cost: at most 13 scans per untangle and 3 untangles per shirt; each scan is `ops::cloth::crossings_triangles_capped` with at most 64 triangle-pair tests per triangle (about 6 on the shirts measured) and the first 4,096 pairs kept; a scan that stops at its cap ends the step, and `Garment::crossings` is then a lower bound, with a warning and `crossings_complete` false (`Garment::crossings_complete`; the command's `garment.crossings_complete` and the runtime's `report.crossings_complete` are present only when false, like `poke_through`'s `complete`, so an older reply reads complete). Measured locally (not load-gated): a scan takes about 16 ms on the default 6k-vertex shirt and 0.6 s on a 200k-vertex shirt on the armless dress form (6 tests per triangle there too; the whole shirt takes 5.5 s, of which about 1.2 s is the 2 scans of the full mesh when nothing crosses there). `Garment::crossings`, `garment.crossings` and the runtime's `report.crossings` say how many pairs are left, counted after the last round's moves, with a warning when any are that names the sizes most crossing shirts in the option sweep have (a shallow `armhole_depth`, a short `length`, a large `chest`; `self_collision` is not suggested: it skips triangles within 4 links, and these creases are 1 to 3 edges apart). Default shirt (crossing pairs before -> after): armless dress form 76 -> 0, with arms 0 -> 0, a capsule torso 114 -> 0 (counted with the capped scan's 1-ring rule) (tested, with hem and cuff loops within 1 % of the pattern and within 0.5 % of before: at most 0.32 %); p95 strain 0.040 -> 0.044 armless, 0.039 unchanged with arms, 0.036 -> 0.037 capsule; between 0 and about +190 ms per shirt (local runs, not load-gated). Over 27 moderate random sets per form: shirts crossing 26 -> 10 armless, 12 -> 1 with arms, 26 -> 11 capsule. The full option sweep (160 sets, built-in form, extreme sizes included) still has 29 of 54 shirts crossing (36,153 pairs, counted after the last round; 1,000 sets: 108 of 276): held as a test bound so it cannot grow; the goal is 0. Most crossing shirts there have a shallow `armhole_depth` (crossing in 50 of the 69 sewn sets with the shallowest quarter, 12 of 69 in the deepest), a short `length` (46 vs 23) or a large `chest` (39 in the largest quarter, 23 to 27 in the others); `sleeve_length` matters less (34 vs 24) and `cuff` not at all. The default shirt on the armless dress form is now pinned too (`garment/armless` in tests/determinism.rs: native, no-rayon and wasm32), since the untangle step moves it. Tried and dropped: vertex repulsion in the relaxation (16x the relaxation time, and the creases are inside its excluded ring) and a hinge limit (cuts crossings about 60 % but changes sleeve and cuff lengths up to 5 %). Probes (ignored tests): `crossings_before_and_after`, `crossings_over_the_option_space`, `write_crossing_stills`.
- **Cloth strain with location** (report only; the solver and every pinned hash are unchanged): `ClothReport` gains `max_stretch` (most positive edge strain, `length / rest - 1`), `max_compression` (most negative) and `worst_edges` (`EdgeStrain {a, b, rest, length, strain}`, largest `|strain|` first, ties in vertex order); `ClothSim::report` lists `WORST_EDGES` (8), `ClothSim::report_worst(colliders, n)` any number. `cloth_simulate` replies with `max_stretch` and `max_compression` always and lists `worst_edges` only when asked (`worst_edges`, default 0, 0..=1024; replies stay short); the browser `cloth.report()` has the same fields (`worst_edges` empty), and `cloth.report({worstEdges, crossings})` picks the count (wasm `report_json_with`, CPU and GPU engines). `max_strain` and `p95_strain` are computed as before.
- **Cloth crossing check**: `ops::cloth::crossings(mesh)` (face pairs) and `ops::cloth::crossings_triangles(positions, tris)` (triangle pairs) list the pairs of a surface that pass through each other, sorted: the crate's BVH as broad phase, and an edge of one passing strictly through the other's interior decided by `orient3d` signs in `f64` with Shewchuk's error bound (an uncertain sign counts as touching), so the answer is deterministic and has no false positives. Triangles sharing an edge are not tested; triangles sharing one vertex are, by the edge of each opposite it, so a fold through a neighbour counts; touching and coplanar overlap are not counted. `crossings_capped(mesh, max_tests, keep)` and `crossings_triangles_capped` bound the work (at most `max_tests` pairs tested, and 4 times that many box overlaps visited: overlaps found, `j > i`, not BVH tree nodes walked) and memory (the first `keep` pairs stored; all counted) and return `Crossings {count, pairs, tests, visits, complete}`; the mesh forms never compare a face's own triangles. About 10 ms a scan on the default 5,937-vertex garment T-shirt (11,680 triangles), against 60 ms for one frame of its simulation at 32 substeps (boat VM bx_pq6y8ka3 at 841f057, 4 CPUs, 1-minute load 0.99 at the timed start). `cloth_simulate` `check_crossings: true` replies `crossings {before, after, new, new_exact, before_pairs, after_pairs, complete}` (the first 16; `new` counts pairs crossing after that did not before, a lower bound unless `new_exact`), warns if the run made new ones, that it cannot tell when `new` is 0 but not exact, or that a scan hit its cap (`complete` false: 16,777,216 tested pairs or 4x that many visits), and charges both scans to the call's work and memory budgets; `cloth.report({crossings: true})` adds `crossings {count, pairs, complete}` (triangle pairs of `indices`; `crossingTests` caps the scan, default 1,048,576 tested pairs, at most about 80 ms on the worst layouts). The default T-shirt as placed on the built-in dress form crosses itself at 76 face pairs (the first listed at the shoulders); the 68 of them sharing no vertex are the ones the crate's `self_intersections` finds.
- **`cloth` cargo feature** of `meshforge`: `--no-default-features --features cloth` builds `ops::cloth` (with `ops::fit` and `ops::garment`) and nothing else (rlib 11.7 MB, vs 12.8 MB for `decimate`, the smallest build with cloth before). In `default`, so nothing changes for default builds; `weights`, `command`, `boolean` and `decimate` still build cloth too. `gpu` now turns on `cloth` instead of `decimate`, and the wasm crate's `cloth` feature uses `meshforge/cloth`: the cloth-only wasm keeps every function and is 84 bytes smaller after wasm-bindgen (generic instances are shared differently once the crate's feature set changes; same exports, same glue).
- **Caps sewn from flat patterns** (`meshforge::ops::garment::{cap, cap_pattern, cap_from_pattern, CapParams, CapPattern, Cap, CapMeasure, CapHead, SOFT_CROWN_HEIGHT, COMPRESSION_WARNING, SEAM_MISMATCH_TOLERANCE, SEAM_TURN_WARNING}`; the `garment` command's `kind: "cap"`): a six- or five-panel baseball cap crown drafted from the head circumference (default 0.58 m) and crown height (default 0.115 m structured, 0.095 m soft) as the gores of a dome (each panel's width at a height is its share of the dome's circumference there, as globe gores are drawn; its height rises halfway between the sinusoidal gore's and the true-length-sides gore's, measured best of the three: crown height 0.1136 m for 0.115 asked, p95 strain 0.022, ripple at most 1.5 mm, against 0.1206 m, 0.032 and 3.1 mm sinusoidal), seam allowance as a parameter (`CapPattern::cut_lines`, the cutting lines), sewn with `sew_panels` (the six tips weld into the crown point; no new sewing code), shaped by what holds a real crown up: the head inside it and, when `structured`, the stiffened front. Soft: put on a head form (`CapHead`, an ellipsoid sized from the band, its top 0.95 of the band's radius above it) and relaxed to pattern lengths with the head pushing out. Structured: first blocked on a hat block (a half spheroid of the band's radius, as high as the panels' area makes it) with the front panels given `twill_structured`'s bending and stretch. Both then settle on the head with the cloth solver (twill, gravity, band pinned, no shape matching but the structured front's). Measured against the pattern and the head: band circumference, crown height, every seam's flat and sewn length, strain, compression, seam turn and roughness, ripple against the smooth dome, the front's stand-off from the forehead, the crown's (and the non-front panels') distance from the head and share on it. The relaxation to pattern lengths has no bending term, so spare cloth folded into a sawtooth along the seams (30-70° turns between 4.5 mm segments); the relaxed crown is smoothed (Taubin λ/μ across the surface, 20 passes) before the solver takes it as its rest. Its price, until the solver's rest is apart from its start shape: the crown is held shorter than its pattern (`p95_compression`, 95 % of the edges at most this much short: soft about 10 %, structured about 14 %; the seams are sewn short by about as much), and a cap over 5 % says so in its warnings. On a structured cap only the stiffened front keeps the blocked shape: the other panels are put back on the head and relaxed there. Measured (3,000 vertices, 58 cm head): structured 0.113 m high, front 26 mm off the head 74 mm above the band, seams turning at most 30° (one kink on the centre back seam), roughness 0.31 / 0.17 mm on / off the seams, ripple at most 1.9 mm; soft 0.091 m, 5 mm, 22°, 0.14 / 0.12 mm, 1.1 mm (before the smoothing: 50° and 70°, 0.63 / 0.20 and 0.93 / 0.65 mm). Any seam turning more than 60° at a point is named in the warnings (`SEAM_TURN_WARNING`). Off the head (on a table, no pins, settled under gravity with the wearing options): structured loses 1.3 % of its crown height, soft 1.8 %: the soft cap does not settle like fabric yet, because the solver takes its bending rest from the start shape (the shape on the head). The settled shape is the rest shape for wearing it (`Cap::cloth_options`: the web cap demo's structured and soft setups). Seams whose two edges differ by more than 1 % are sewn (eased) with a warning naming the seam and both lengths (`Cap::warnings`, the command's `warnings`; `CapPattern::seam_mismatches`, `check_seams`), or refused with `strict_seams: true` (`BadOption("strict_seams")`). Custom patterns drop in: `cap_from_pattern` takes any crown (closed outlines, seams, the unsewn edges one loop: the band), and the command's `pattern` takes panels of named polyline edges (metres, at most 100,000 points in all) and seams by panel and edge name (points within 1 m, at most one seam per two edges); what is wrong with a pattern is `invalid_argument` on `pattern`, naming the panel and edge (a fault in shaping the sewn cap stays `op_failed`), and `cap_from_pattern` and `CapPattern::seam_mismatches` refuse a malformed one (`BadPattern`) instead of panicking; a fault in shaping after sewing (the solver, the head form or the block) is the new `GarmentError::Shape(stage, why)` (`GarmentError` is now `#[non_exhaustive]`); a custom pattern whose sewn panels do not make a valid mesh is `BadPattern` (checked once on the placed crown, before shaping; a non-finite shaped position is `Shape`). The reply's `garment.cap` also gives `band_stretch` and `seam_stretch` (size against the pattern; `seam_stretch` is the seam whose `sewn / flat - 1` is furthest from 0). Caps get `uv0` like the T-shirt (their pattern, metres, each panel in its own frame so the islands overlap: for tiling, not baking; `export_glb` writes `TEXCOORD_0`). The drafted pattern's panel count is the command's `panel_count` (6 or 5). The reply's `garment.cap` adds `back_head_contact`, `p95_compression`, `seam_turn_max`, `roughness_seam` and `roughness_off_seam`. A structured cap with no front panel is warned about. New example `cap_pattern` (the cap worn on the same head form with its rigid bill bound to the front of the band, settle, turn and nod; `support/cap_scene.rs` gains `bill_r` for a band of any radius, `bill` unchanged). The T-shirt's output is unchanged (its sewing level, relaxation and render data now take panels and seams; `garment_hash_is_pinned` holds).
- OUTPUT CHANGE (Changed (output); stiff cloth, shape matching only): touching stiff cloth now rests between half and the whole `thickness` from a collider (was the whole), from the contact pass to half the thickness after the sweep below. The sweep draws a vertex the contact pass pushed back along its push by at most half the thickness, and a contact pass to half the thickness follows it, so the sweep does not leave vertices inside a collider (6ed3ddf left 3 vertices inside a 3 mm bar under a strip pulled at 20 g; now 0), and friction counts only the part of the contact pass's push the sweep leaves (about 90 % on the cap; the cap's numbers do not change). Not with `self_collision`: there the sweep does not run and the strain where the cloth touches a collider still grows on finer meshes.
- OUTPUT CHANGE (Changed (output); stiff cloth, shape matching only): stiff cloth now looks the same at any mesh density. A cap that held its shape at 2.2k vertices rippled, stretched and drooped at 5k and more (structured six-panel cap, 8 substeps: strain 4.2 / 11.7 / 20.8 %, front droop 1.6 / 5.0 / 8.7 mm at 2.2k / 5.1k / 8.4k vertices); now 0.9 / 0.8 / 1.1 % and 0.23 / 0.24 / 0.25 mm, with no back-panel ripples, 1.4 % and 0.23 mm at 10.6k, and frame time still linear in vertices. Causes and fixes: pinned vertices weigh `PIN_WEIGHT · r / e` times their mass in a cluster's fit (was a fixed 1e3, so the pins' share of a fit fell with the edge length and the crown turned down about its pinned band more on finer meshes); the default `shape_radius` is a tenth of the square root of the stiff vertices' area, in metres (was 4 mean edges, so the clusters shrank with the mesh; the same 23 mm on the 2.2k cap); shape matching runs first in each constraint iteration, then stretch and bending (was last); and with shape matching one more stretch sweep follows the contact pass (contact's fixed push otherwise landed on one edge, as strain in proportion to 1 / edge); then the attachment limits and a second contact pass to half the thickness, so the sweep never leaves a vertex inside a collider or past its attachment (a pass to the full thickness put the strain back; not run with self-collision). Default cloth, and stiff cloth without shape matching (`solver_iterations` alone), are unchanged bit for bit (determinism and shirt hashes, `tests/cloth_stiff_moving.rs` plain and iterations hashes); the two shape-matching hashes there are new. To get the old cluster sizes back, set `shape_radius` explicitly (4 mean edges, e.g. 0.022 on the test strip). A coarse mesh with large clusters for its size softens: the 10 cm test strip clamped at one end drops 3.6 mm at 1e5 (2.2 before) and 2.6 mm at 1e7 (1.6). New test `tests/cloth_stiff_res.rs` (the cap at 2.2k and 5.1k vertices: no ripples, strain at most 6 %, front within 1 mm, the two within 0.5 mm). Example `cloth_cap` also prints `back_changes_spaced(_worst)`: sign changes on lines and stencils thinned to the 2.2k cap's density, since a one-edge stencil counts ever smaller bumps on finer meshes (12 µm at 5.1k vertices).
- **Stiff cloth in the browser** (opt-in): `meshforge.cloth()` takes `shapeStiffness` (a number, or one value per vertex as a Float32Array or array; 0 turns it off), `shapeRadius`, `shapeLevels`, `solverIterations`, and per-vertex `bendScale` and `stretchScale`; the presets `twill`, `twill_structured` and `felt` (refused before) run and turn shape matching on. `report()` adds `shape_clusters` and `warnings`; `clothPresets()` lists the new presets with their `shape_stiffness`. Stiff options run on the CPU (the GPU engine has no shape matching): with `backend: "auto"` or `"gpu"` the cloth runs on the CPU engine and `fallback` says why, as natively. Without these options the engine's output is unchanged (bit for bit; checked on the shirt). New demo `web/cap.html` (a six- or five-panel cap on a turning, nodding head form, structured, soft or plain), its scene in `web/cloth/cap.js`, and `web/test/cloth-cap-bench.mjs` (ms per frame in node, one thread). Timing (web/cloth/README.md, one default boat VM, node, one thread, the 2,161-vertex cap at 8 substeps): 14.4 ms per frame median structured, 12.9 soft (native one thread 9.1 and 8.0).
- The browser cloth engine applies `cloth_simulate`'s budgets (the estimates moved to `meshforge::ops::cloth::budget`: `estimate_bytes`, `estimate_work`, `MAX_CLOTH_BYTES`, `MAX_CLOTH_WORK`): a cloth estimated past 1 GiB is refused at `cloth()` (field `mesh`, `shapeLevels` or `colliders`) instead of aborting the wasm instance at its first step, and a `step(k)` past the work budget is refused before any frame runs, with or without `onFrame` (`invalid_argument`, field `frames`: step fewer frames per call; engines expose `checkWork(frames)`). `bendScale` and `stretchScale` take one value per vertex only: a single number is refused (only `shapeStiffness` also takes one number). Engine errors now name the option as JS spells it (`shapeLevels`, `bendScale[3]`), not the engine's JSON key; a per-vertex array of the wrong length (empty included) is refused, and NaN or Infinity options get a JS-side message.
- `cloth_simulate`: the hint for a non-finite cloth vertex no longer blames a transform (transforms and the importers refuse non-finite vertices): "the object has a non-finite vertex position: rebuild it or restore it from a checkpoint".
- **Stiff cloth: shape matching, solver iterations, stiff presets** (opt-in; with every new option off the solver is unchanged, bit for bit: the four pinned determinism hashes are unchanged). `ClothOptions::shape_stiffness` (per vertex, 1/s², empty = off), `shape_radius`, `shape_levels`: overlapping shape-matching clusters at three sizes (Müller, Heidelberger, Teschner and Gross 2005; Rivers and James 2007; rotations by Müller, Bender, Chentanez and Macklin 2016) pull the cloth toward its modelled shape as one more XPBD constraint, so hats and caps hold their shape at 8 substeps; `solver_iterations` repeats the constraint and contact passes within a substep (bending then keeps its XPBD multipliers). `chebyshev_rho` (Wang 2015) and `bend_links` (Choi and Ko 2002 style flexion links) are there for comparison and did not help (bench-blender/README.md "Stiff cloth"); `chebyshev_rho` needs `solver_iterations` of 3 or more and is refused below. `cloth_simulate` gains `solver_iterations`, `shape_stiffness`, `shape_radius`, `shape_levels` and `regions[].shape_stiffness`; new presets `twill` (0.25 kg/m², stretch 20000, shear 150, bend 2e-5, shape 3e4), `twill_structured` (0.4, 60000, 1500, 4e-4, shape 1e5) and `felt` (0.45, 30000, 11500, 3e-3, shape 1e5), from published fabric data (not Blender); `presets::SHAPE_PRESETS`, `shape_stiffness_of`. A 2.2k-vertex cap at 8 substeps with preset twill: strain 4.3 %, front within 1.7 mm of its modelled shape, 0 curvature sign changes in the back panels (32 substeps of the old soft twill: 33 %, 22 mm, 360). New `ops::cloth::shape_metrics` (ripple height and curvature sign changes per region, rigid-fit deviation, crease angles). Bench `cloth-hat sweep` (hat, six- and five-panel caps: ripple, droop, strain, ms per frame per setting) and `--bind-band`; example `cloth_cap --five` (five-panel cap with a folded front panel). Budgets: `cloth_simulate`'s work counts `solver_iterations` and one more pass per shape-matching level, and its memory estimate adds 128 bytes per vertex for the stiff state and 1,536 per vertex per shape level (a vertex is in at most 32 clusters of a size, and a level's arrays are sized exactly; 757 bytes per vertex plus one u32 per level at the membership cap; measured peaks are under half the estimate). `ClothSim::new` (and so `cloth_simulate`) refuses a mesh with a non-finite rest position (`BadOption("mesh")`; `cloth_simulate` names the field `object`, valid range "finite vertex positions"; small behaviour change: such a cloth used to be accepted, and with an explicit `shape_radius` its cluster build was quadratic). A `shape_radius` below one mean rest edge is raised to it (a tiny radius made the cluster build quadratic and formed no cluster). With the `gpu` feature's `backend: "gpu"` (or `auto` picking the GPU) these options have no GPU path: the call runs on the CPU with a warning (`cpu (no gpu path)`), the same bits as `backend: "cpu"`. Warnings: shape matching asked for but no cluster formed (or no stiff vertex is free); `shape_radius` or `shape_levels` with shape matching off; memberships capped (more than 32 clusters of a size on a vertex).
- Garments sewn from patterns: `meshforge::ops::garment` (`tshirt`, `tshirt_pattern`, `sew_panels`, `dress_form`), the `garment` command (`kind` `tshirt` or `dress_form`) and `meshforge.garment()` in the browser runtime (full and cloth-only builds). A T-shirt is front, back and two set-in sleeves drawn as lines and cubic curves (crew neckline, armholes, sleeve caps solved to the armholes' length); each panel is meshed into even, near-equilateral triangles whose border follows the outline exactly (a triangular lattice, Bowyer-Watson Delaunay with the outline's edges recovered by flips, Lawson flips and smoothing; own code, no new dependency); seams are sampled at the same count on both sides and welded vertex to vertex (no open seams, no non-manifold edges). Sizes: chest, length, sleeve length, cuff, neckline width and depths, shoulder width and drop, armhole depth, cap height; `target_vertices` 500..200000 (lands within 5 %). The shirt is placed around a form (default: the built-in dress form) with its shoulder seams on the form's shoulders and relaxed towards its pattern lengths on a coarse copy (at most 1,500 vertices), which is then carried to the full mesh, so every resolution starts from the same shape (p95 edge strain about 4 % at 3k, 6k, 12k and 20k vertices). Size: the generator is in the cloth-only build too (a product needs it there): meshforge-cloth grows from 381,583 to 525,958 bytes (164,733 to 224,317 gzip-9, about +60 KB) after wasm-opt (boat gate at 09f5f84; the full build grew about 39 KB gzip at ff32484, before the checks). Of that, about 47 KB gzip is the generator as first written and about 12 KB the input checks added in review (outline checks, the bounded meshing paths, the size estimate, the messages): built side by side without wasm-opt, cloth-only went from 217,848 to 229,298 bytes gzip-9 with them, and libm's sine and cosine cost nothing measurable (229,816 with the standard library's). The cloth demo (web/cloth.html) uses it in place of the quad-grid shirt, drawn by web/cloth/look.js with two shells, folded rims and bands at the hem, cuffs and neckline. Deterministic: the same options give the same result on every run of the same build, and tests pin the same bits on x86-64 and wasm32 (the placement and the built-in form use `libm` sine and cosine; the default shirt's position hash is pinned in both). Checked, not trusted: every outline is checked for zero-length pieces, crossings, touches and fold-backs before meshing (`BadPattern` naming the edges), a pattern estimated over 4,000,000 vertices is refused before any meshing, a welded mesh with any edge in three or more triangles is refused, and every open edge gets at least three pieces; T-shirt sizes that would give a sleeve under 6 cm across at the bicep (`cap_height`), a cuff wider than twice the bicep (`cuff`) or a self-crossing outline (the field that shapes it) are refused as bad options; a seeded sweep over the option space (160 sets per test run; 1,000 when checked) finds every accepted set sewn into one manifold shirt with four openings. A shirt starting with p95 strain over 0.1 comes with a warning (command `warnings`, runtime `report.warnings`); the runtime's `report.band` echoes `band`. Boundary recovery walks each point's star instead of scanning the mesh, and the lattice inside test looks only at each row's segments: the same bits, about 25 % faster at 6k vertices. The form's depth grid is at most 513 x 513 cells whatever the form's size; a box-shaped form (flat top) measures.
- Dress form arms: `dress_form_arm(side, segments)` and `dress_form_with_arms(segments)` (two short arm stubs like a shop mannequin's: tapered capsules from inside the torso sloping `ARM_ANGLE_DEG` = 25 degrees down, reaching x = ±0.35; separate closed shells); the `garment` command's `dress_form` has them by default (`arms: false` for the torso alone; its face budget follows `arms`) and `tshirt` without a form uses them, so the default shirt changes (pinned hash 23a83a99c5366092). `ClothCollider::union` / `ClothCollider::new_union` (new; `ClothCollider::new` and `from_triangles` are unchanged) build a static collider that is the union of a mesh's overlapping closed shells: triangles whose centre is inside another solid shell (an arm's buried root) are not judged against, so a point inside the torso by the armpit reads inside (tested; the plain collider reads it 15 mm outside). A shell wound against the whole is a cavity: kept, never burying, and a point in it reads outside (tested on a hollow box, and a solid box inside the hollow is kept). Overlapping shells are found by sort and sweep on their boxes; each shell is compacted to its own vertices and gets a collider of its own only while it is tested (cavities are kept while needed); at most `MAX_UNION_SHELLS` = 64 shells (8000 overlapping boxes are refused at once; 64 all overlapping build in well under a second, tested). The whole's orientation comes from its closed shells only (an open shell's volume depends on the origin; tested with a large open quad far away, both windings). Errors are `UnionError` (`#[non_exhaustive]`, a `std::error::Error`: no triangles, index out of range, too many shells); a budget refusal with union colliders says what they are charged and suggests decimating them; `ClothCollider::buried_triangles` says how many were left out. Which triangles are buried is fixed when it is built, so it is for static forms. `cloth_simulate` `union_colliders` (new, optional) lists the colliders to build that way (refused for one with `collider_motion` or `pin_to`, with hints; the memory estimate charges its triangles twice and the work estimate 64 queries per triangle; a warning with a weld hint when one buried nothing, tested). `tshirt` welds a form's vertices at the same position (a glTF mesh split at its seams is one piece; tested: the same shirt), refuses more than 64 pieces ("weld it first"), and splits it into pieces that all collide: the torso is the piece with the biggest bounding box; a piece is an arm only when it has 16+ vertices, is 6 cm+ across, sits 5 cm+ off the centre line, its surface's principal axis (area-weighted, pointing away from the torso; 40 degrees down when no axis is 1.5x the next) is more sideways than down, and its near end is inside the torso or within 6 cm of it at armhole height; the axis is kept within 20 degrees up, 45 down and 45 forward or back; two arms on one side are refused, naming them. Tested with legs, a head, a button, a seam-split form, a second arm, a hanging arm and a ball. The relax asks every piece again after a push until none pushes (at most 4 rounds), so a point pushed out of an arm does not stay in the torso (tested: no vertex inside the torso, every unpinned one at least 6 mm off it). The cloth demo shows the arms (`formArm`, `joinMeshes` in web/cloth/garment.js, one collider each; `?arms=0` without) and draws at 2x the CSS resolution: the light and dark specks along seams and folds were sub-pixel aliasing (not the two shells crossing: tinting the inner shell showed it through in 0 to 1 isolated pixels per view), counted on the side view's body (same view, arms) 16 at 1:1 and 0 at 2x, on the seam close-up 39 and 2; the hem's cover-stitch rows fade where finer than a pixel.
- T-shirt `fit` (`TshirtParams::fit`, `Fit`; command and runtime option `fit`): `boxy` (straight side seams, the default), `regular` and `slim` (each side seam curves in up to 1.5 / 3 cm at the form's waist and out again by 60 % of that at the hem; the placement scales each row's tube by its width). The waist is found on the form: its narrowest section between 2 cm above the hem and 15 cm below the underarm (on the built-in form 17 cm above the default hem); nearer the hem than 8 cm the inset shrinks with it, and both insets shrink until every row of the seam clears the form with the tube's clearance (on the built-in form the default 1.04 m chest leaves room for 1.43 cm, so `slim` comes out like `regular` there; at 1.12 m both get their full inset). `Garment::waist_inset` (command `garment.waist_inset`, runtime `report.waist_inset`) says how far it came in, and a warning says when that is more than 1 mm less than the fit asks (`Garment::warnings`; tested). A shaped shirt that still meets the form at some height is refused naming `fit` (a backstop: the shrinking above keeps it from happening on the forms tested). Slim on a short shirt (waist at the 15 cm limit, as on the built-in form) has a defined corner under the armpit where the seam comes back out to the armhole: kept, as a fitted tee has one (checked symmetric left and right within 1 mm, not cloth caught under the arm stub). Measured on the built-in form, chest 1.12, 3k vertices: the shirt's mean radius around the waist 0.168 m boxy, 0.161 regular, 0.154 slim; p95 strain 0.038 / 0.038 / 0.038; no bump in the side profile (largest rise then fall, smoothed over 3 cm: 5.1 mm boxy, from its drape; 2.4 mm regular; 0.4 mm slim). The option sweep (now with a random fit) stays clean.
- **GPU cloth, experimental, off by default** (cargo feature `gpu` of `meshforge`; turns on `cloth`; pulls in wgpu 29, MIT OR Apache-2.0, whose dependency tree is listed in NOTICE; needs Rust 1.87+ when on). Without the feature nothing changes: replies, the pinned determinism hashes and the default build are the same (the `cloth_simulate` frame loop and `step_frame_moving` compile as before: the full wasm's code is the same size, every function included). New module `meshforge::gpu`: the backend choice (`Backend` `auto` / `cpu` / `gpu`, `decide`, `Decision`, `Reason`, `AdapterSummary`), `GpuDevice` (adapter and device for compute only, no window or surface; software rasterisers such as llvmpipe/lavapipe, SwiftShader and WARP are flagged), `shared_device` (native, cached; a failed device is replaced) and `block_on`. New module `meshforge::ops::cloth::gpu`: `GpuCloth`, the CPU solver's substep in WGSL (graph-coloured stretch and shear at 1.5x the CPU's iterations, isometric and dihedral bending, long-range attachments, BVH contact with crease planes and friction, moving colliders per contact window, pins bound to colliders), one-workgroup and per-phase modes; self-collision stays on the CPU. Not bit-identical to the CPU; held to the CPU's quality metrics on lavapipe (strain, penetrations, crossings, pin drift, shape within the CPU's own iteration spread; docs/gpu-cloth.md). `cloth_simulate` takes `backend` (default `cpu`; `auto` stays on the CPU until a size threshold is measured on a real GPU) and its reply's `cloth.backend` says what ran and why; any GPU failure (setup or frame, including errors wgpu would otherwise panic on, a lost device, and non-finite or out-of-range results) falls back to the CPU with a warning; `GpuCloth::resume_on_cpu` is the recovery for API callers (idempotent; a failed `GpuCloth` runs no more GPU frames; `into_sim` returns a `Result`, refused while a begun moving frame is pending; a frame whose future is dropped before it ends counts as failed; `resume_on_cpu` on a healthy sim switches it to the CPU for good). In the browser (wasm feature `gpu`, `scripts/build-wasm.sh cloth-gpu`): `GpuClothEngine` and `gpu_cloth_choice`, and web/runtime/meshforge-cloth-gpu.js registers the "gpu" cloth backend for `meshforge.cloth()` (WebGPU; a software adapter only when asked for by name); a GPU failure mid-run hands the cloth to the CPU from the last good frame (`cloth.backend`, now read live, and `report().backend` "cpu (gpu failed)", `gpu_failure`, a `cloth.fallback` entry with `midRun`); reads during a GPU step give the last finished frame (`report()` throws the new error code `busy` if none was computed yet). `ClothSim::free_count` is public (free, unpinned vertices). Bench binary `gpu-cloth` (meshforge-bench feature `gpu`). No speed claims yet.
- **Cloth stiffness per region** (`cloth_simulate` `regions`: `[{select, bend_scale?, stretch_scale?}]`; `ClothOptions::bend_scale` and `ClothOptions::stretch_scale`, per-vertex multipliers, empty by default): a hinge's bending stiffness is `bend` times the mean of its four vertices' scales, an edge's or diagonal's `stretch` / `shear` times the mean of its two; for a structured cap's buckram-backed front panels on a soft crown. Later regions win per multiplier; at most 64 regions (`MAX_CLOTH_REGIONS`); a region that matches nothing or sets neither multiplier is warned about; `stretch_scale` does not scale the long-range attachments to pins. `ClothSim` keeps no copy of the scale vectors after setup. Without scales (or with scales of 1) the solver is unchanged, bit for bit (pinned hashes `cloth/drape`, `cloth/self`, `cloth/moving` unchanged). Example `cloth_cap` (six-panel crown sewn to a rigid bill: front band bound to the bill with `bind_pins`, head turn and nod). Docs: stiff shells (hats, structured crowns) need 128-256 substeps (measured on a felt hat: brim droop 46 / 27 / 10 / 5 mm at 32 / 64 / 128 / 256 substeps).
- Cloth in the browser: `meshforge.cloth(opts)` (web/runtime) streams the cloth solver frame by frame: a garment (welded quads or triangles), colliders that move by a matrix (`setColliderTransform`) or a deformed pose (`setColliderPose`), and pins held in place or bound to a collider's surface; `await step(k)` moves the colliders linearly over k frames; `positions` and `normals` are `Float32Array` views into the wasm memory for three.js; `report()` gives strain, speed, contacts and pin drift. `backend: "auto" | "cpu" | "gpu"` with `registerClothBackend` so a GPU solver slots in without API changes (`backend_unavailable` until one is registered); `cloth.backend` says which one runs and `cloth.fallback` (also in `report()`) why `"auto"` passed others over; `"auto"` tries only `"gpu"` among registered names. Steps run one after another; indices are checked, not coerced; a mesh the builder would repair (split vertices, dropped faces, edges cut between faces wound against each other) is refused; collider matrices must be affine (last row 0, 0, 0, 1 within 1e-5); poses and steps apply in call order; a pose the backend still refuses gives `pose_refused` (`error.collider` is the collider's index): thrown at the call when it applies directly; when queued, the next `step()` rejects with it (`error.others` lists any other colliders refused for that step) while the other poses apply. The wasm side is `ClothEngine` (crates/meshforge-wasm, feature `cloth`, in `full`); bit-identical to driving `ClothSim` natively. New builds: `cloth-only` (`scripts/build-wasm.sh cloth`, opt-level 3 and wasm-opt -O3, 165 KB gzip; the full build grows about 12 KB gzip), shipped as meshforge-cloth.js in the Partii folder and npm (`meshforge/cloth`); `threads` (experimental, nightly: rayon on Web Workers via wasm-bindgen-rayon 1.3, Apache-2.0; NOTICE lists its crates), not shipped: on a 4-vCPU VM 4 threads were at most 14 % faster than the plain single-thread build. Demo web/cloth.html (a procedural T-shirt on a turning dress form); timing harness web/test/cloth-headless.mjs; numbers in web/cloth/README.md (median ms per frame, one thread, one 4-vCPU VM: the 3k shirt 12.1 at 8 substeps and 21.3 at 16; 6k 27.3 and 49.5; 20k 85.5 and 148.0; absolute numbers vary by about 1.4x between VMs).

## [0.5.0] - 2026-12-15

- OUTPUT CHANGE (Changed (output); cloth, concave creases only): cloth in a concave crease of a collider (a leg against a belly, an arm against a side) is held out of both faces. A vertex in contact keeps a second contact plane per collider: the closest surface within the same reach that faces away from the first by more than 60° (normals' dot product under 0.5, `collide::SECOND_PLANE_COS`) and that the vertex is in front of. The two pushes are solved together (the smallest move meeting both); where the faces nearly face each other (less than 30° apart, a slot narrower than twice the contact distance) each gets half its shortfall, so the vertex settles in the middle; a vertex moves at most 3.9x its deeper shortfall. Friction and surface velocity act per plane, as with stacked colliders. Before, the one plane (the closest point, which alternates between the two faces) pushed a vertex off one face and into the other: on the procedural dog's coat (cloth-garment `dog_coat`, 32 substeps) one vertex ended a frame 3.5 mm inside the dog where its front leg meets its belly while the leg swung back; now none, on any frame. Where no second face is in reach the result is unchanged, bit for bit: the four pinned determinism hashes are unchanged, and so are the plate-probe sweep (inside, through and flagged frames for every case). Cost: one more closest-point query per vertex in contact at each plane refresh (every 4 substeps), only on triangles facing away; measured counts (luzz, 2 threads): the dog about 860 extra queries per refresh (1,833 free vertices) and 1.3 vertices with a second plane per substep, the ball 11 per refresh and none found, the skirt 512 per refresh and none found. New tests: a strip in a V crease that closes from 60° to 40° (fails before: a vertex 0.5 mm inside a face at frame 27), and the joint push's bounds.
- OUTPUT CHANGE (Changed (output); cloth, small cloths only): a cloth with fewer than 12,288 stretch constraints (about a 55 x 55 grid) sweeps its stretch constraints in blocks of 256 instead of 2048, the blocks of a colour round-robin on one thread (each block in its own order, so the same partition gives the same bits either way). The smaller blocks change the Gauss-Seidel order, so small cloths' results change; larger cloths are unchanged, bit for bit. Re-pinned determinism hashes `cloth/drape`, `cloth/self` and `cloth/moving` (`cloth/fan` unchanged). Measured on one default boat VM, 4 threads, main 78424c85 against 258a888b: the cloth-moving ball 350-359 ms to 176-177 ms (now 0.60-0.64x Blender's time, was 1.2-1.3x on that VM; still no vertex inside or behind the ball; most self-crossings at a frame end 44 to 49, last frame 1 to 0, self-collision off as in Blender's scene), the skirt 311-314 ms to 246-249 ms (0.62-0.66x Blender's, all quality counts 0 before and after); the four cloth board rows give bit-identical output, verdicts unchanged, times within run-order noise (an ABBA re-run on a second VM shows no slowdown). Where the line sits: blocks of 256 were faster up to a 60 x 60 grid and slower from 70 x 70. Tables: bench-blender/README.md "Stretch blocks".
- Cloth stretch sweep, follow-up (same output, bit for bit): a small cloth whose 256-constraint blocks each need a colour of their own (a scattered vertex order, such as a shuffled or imported garment, or a fan) sweeps the 2048-constraint blocks instead: the order, and so the bits, are the same, with less bookkeeping per colour (a shuffled 64 x 40 skirt was 6 % slower with the short blocks, now level with the 2048-block code (78424c85): 2,537 ms against 2,559, median, on one boat VM). A colour holding one block is swept directly. Both sweeps share one XPBD update. After the small-cloth OUTPUT CHANGE entry above (blocks of 256 under 12,288 stretch constraints), `presets_match_blender` still passes (figures at 78424c85 against fed8ab96): tensile strips, cantilevers and fall damping are unchanged for every preset (cotton strain 0.2592 % before and after), the shear drops move by up to 4.5 % (leather 0.1424 to 0.1488 mm, 0.8 % under its 0.15 mm cap), and a 30 x 30 sheet pinned at two corners sags 1.845 % before and 1.829 % after (bench-blender/README.md "Stretch blocks").
- Bench (cloth rows): crossing face pairs are also reported as the mean (min, max) over each side's last 24 frames, next to the end frame's count, which jumps by 2x from frame to frame while folds slide. Both sides write `<case>.tail.f32` (ours from an untimed re-run of the deterministic simulation, checked against the timed result; Blender's from the positions it already reads each frame, outside the timed frame_set (the per-frame time), on the dumped repeat only, never in the memory pass); bench-quality's summary shows `(last 24: mean ours / Blender)` and `metrics.self_intersections_tail`. The verdict is unchanged (end frame).
- **Cloth self-collision, opt-in** (`cloth_simulate` `self_collision`, default false; `ClothOptions::self_collision`, default false; off, the solver is unchanged): every free vertex stays `min(thickness, 0.4 x mean edge)` from the cloth's triangles that are not within four stretch or shear links of it, on the side it is on, with Coulomb `friction` (vertex-triangle PBD contacts after the constraint pass). Candidates come from a hashed grid of triangle centroids, cell by cell (triangles much larger than the cells sit on coarser levels, at most 27 cells each), and are kept in a list rebuilt only once the vertices' motions since the last build spread by more than the search margin; same result on any thread count (new pinned hash `cloth/self`, a strip piling onto itself). Excluding only two links made the contacts crumple sharp creases (table cloth, measured at fe275a7 before the friction, air-drag and bending calibrations: 191 crossing face pairs with two links, 10 with four; with four links at c99de59: 109). The exclusion counts links (every direct neighbour, then at most 128 more vertices, so n-gons, cones and poles stay bounded), and there is no edge-edge test: straps or tubes under about eight edges around do not collide with themselves, a narrow strip dropped on its end can keep crossing itself, and around a high-valence vertex the exclusion is wider where its edges reach (a fan does not collide with itself) and narrower beyond. A push is at most the contact distance plus the search margin, and a vertex more than that past the plane is never thrown across: if it was already there when the substep began, it is not a contact. The work budget counts self-collision as one more collider when it is on. **It does not yet do its job on the benchmark: with it on, our cloth crosses itself more than without it** (same commit 4e9048c, local, quality only, judged against Blender's c99de59 meshes: table cloth 109 crossing face pairs on against 51 off, sphere drape 7,176 against 3,776; logs bench-runs/parity-cloth-onoff-4e9048c), so it stays off by default (as in Blender) until it crosses less. It costs time where the cloth moves unevenly (with against without on one boat VM at fe275a7, two rounds; off: one run each: hang 1.22x / 1.08x, Cusick 0.98x / 0.99x, table cloth 1.09x / 1.06x, sphere drape 2.39x / 2.34x). Memory estimate: 768 bytes per cloth vertex (was 512, which was below `ClothSim::new`'s measured 621-639 peak on 80x80 sheets) plus 1280 with self-collision (measured peaks in all, per vertex: 1114-1144 on the same sheets draped over a ball, 1777 on a 64x32 UV sphere crushed on the ball, 875 on a 6000-gon, 1023 on a capped 4000-segment cone, 836 on a 1 cm sheet with a 1 km strap triangle), tests/cloth_sim_alloc.rs. The contact distance and the candidate search scale with the mean rest edge, taken as at most 1.5 median edges and 1.5 vertex spacings (sqrt(2 x median triangle area)), so a few very long edges or long slivers do not widen them; candidate memory grows with how much of the cloth is in contact. Bench case param `meshforge.self_collision`; the Blender side now turns on its self-collision too (`use_self_collision`, `self_distance_min` = our contact distance by the same formula, `self_friction` 5, recorded in `extra.self_collision_settings`), and `compare.py` fails a board whose two self distances differ by more than 1 % or where only one side collides with itself. Bench rows at c99de59, both sides with self-collision (boat, two default VMs, 4 threads, Blender 5.0.1; Blender n = 1: one run per row, no warmup, no repeats, no 4x reference run; ours the median of three): `cloth_hang_2pin_10k` 3.93x, `cloth_cusick_10k` 4.36x, `cloth_tablecloth_20k` 6.00x, `cloth_drape_sphere_40k` 6.77x, all four "worse" (bracketed, not counted), ours / Blender: the hang on p95 strain (3.05 % / 1.89 %); Cusick on its nodes (0 / 13, more than 4 apart), its fold depth (2.4 / 5.4 mm, under half) and p95 strain (1.44 % / 0.92 %); the table cloth on self-intersecting pairs (109 / 0) and end speed (0.027 / 0.009 m/s); the sphere on self-intersecting pairs (7,176 / 648) and shape (Hausdorff 15.1 % of the diagonal from Blender's, over the row's 12 % limit). Max resident set, ours / Blender: 19.7 / 493.5, 17.1 / 492.2, 31.4 / 485.4, 66.9 / 981.6 MiB. Blender's self-collision takes its table cloth from 21-24 s to 46 s and its sphere from 252 s to 786 s (against the af293b5 rows). The bench runs self-collision on both sides whatever the library default (`meshforge.self_collision` false turns ours off). Rows in bench-blender/README.md ("Rows at c99de59"); logs: bench-runs/parity-cloth-selfon-c99de59.
- `cloth_simulate` takes `preset` (`cotton`, `silk`, `denim`, `leather`, `rubber`, `wool`; `jersey` stays hand-picked): Blender's cloth presets of those names (wool: between Blender's Cotton and Denim), measured on Blender 5.0.1 as a black box (cantilever bending, hanging-strip stretch, in-plane shear, free-fall damping) and matched in our units on 1 cm meshes at the default 32 substeps (known gaps: cotton, wool and leather stretch up to 0.17 percentage points more, leather shears 1.3x more). A preset now also sets `damping`. Explicit `density`, `stretch`, `shear`, `bend`, `damping` override it. `material` is kept as the older name of `preset` (both at once is refused). The presets are public as `meshforge::ops::cloth::presets` (`FabricPreset`, `fabric_preset`, `FABRIC_PRESETS`). Calibration tables: bench-blender/README.md "Cloth presets".
- BEHAVIOUR CHANGE (`cloth_simulate`): the named presets have new, calibrated values, much limper than the old hand-picked ones (cotton `bend` 1.22e-8 N·m instead of 1e-5), and set `damping` (0.08 to 1.6 /s) instead of leaving it at 1. With no preset the solver defaults apply as before (density 0.15, stretch 5000, shear 500, bend 1e-5, damping 1, the old cotton), but the result's `material` reads `default` instead of `cotton`. To keep the old look, omit `preset` (old cotton) or pass the old values explicitly (`density`, `stretch`, `shear`, `bend`; `damping` 1): silk 0.06, 2000, 200, 1e-6; denim 0.4, 20000, 2000, 1e-4; leather 0.8, 50000, 5000, 1e-3; jersey is unchanged.
- API CHANGE (Rust, `meshforge::command::ClothMaterial`): `params()` (density, stretch, shear, bend) is replaced by `preset()`, which returns a `FabricPreset` (adds `damping` and `name`). New variants `Rubber` and `Wool`; the enum is now `#[non_exhaustive]`, so matches outside the crate need a wildcard arm.
- Cloth on moving and deforming colliders. `ClothCollider::new_moving` keeps a collider that can move; `ClothSim::step_frame_moving` steps a frame with a new pose per collider (`None` holds it). Each contact window starts with the colliders at their pose at that moment (refitted BVH via `Bvh::refit`, no rebuild, and new normals); the contact planes then move with the surface velocity through the window, and friction acts on the cloth's speed relative to the surface, so cloth is carried along and pushed ahead. The window is 4 substeps, shorter when a collider would move more than an eighth of its thickness in it (its extent across its thinnest principal axis, so turning it does not change it, and at least twice the cloth's thickness, so a flat floor is not flagged; `ClothCollider::half_size`); frames where a collider moves more than that in one substep are counted (`ClothSim::fast_collider_frames`) and the command warns: contact may fail there. A collider that is held (no motion) costs O(1) per frame. `ClothSim::bind_pins` binds pinned vertices to a moving collider's surface (barycentric, with the offset in the triangle's frame along its longest edge; duplicates bound once; `pin_binding_report` gives the largest offset and the pins on sliver triangles); they follow it exactly. A bound pin whose collider is not given, or a binding to a triangle the collider lacks, is an error or ignored, never a panic. Static colliders are unchanged, bit for bit; a held moving collider matches a static one bit for bit. Command `cloth_simulate` gains `collider_motion` (keys per collider: `rotations` of its skeleton's joints, skinned like `pose`, or a rigid `rotate` about `pivot`, plus `translate`; linear between keys; refused when pivot, size (three times it for a skinned collider, a heuristic screen) and translate together pass `MAX_COORDINATE`) and `pin_to`; the reply gains `moving`, `pins_bound` and `pin_drift`, and warns on fast colliders, pins far off the surface or on slivers, and frame-0 keys that differ from the shown pose. Behaviour change: colliders are built from the object as shown, posed if it has a pose (before: its rest shape with modifiers). Tests, driven into a hanging sheet at 4 m/s (17 cm a frame): a ball of radius 10 cm leaves no vertex inside or behind it at 8 and 16 substeps, one of radius 2 cm at 64, 1 cm at 128, a 1 cm plate turned 0 to 60 degrees at 136 (the first count inside the limit; 128 is flagged), and every faster case is flagged; a floor moving 1 mm a frame is not; a tube skirt pinned to a cylinder turning 180°/s and moving 0.6 m/s stays on; pinned determinism hash `cloth/moving` (native and wasm32). Table against Blender: bench-blender/README.md "Cloth on moving colliders".
- Dev-only: proptest pinned below 1.12 (`>=1, <1.12`, locked at 1.11.0) to keep `cargo check --all-targets` on the 1.85 MSRV; proptest 1.12 needs Rust 1.88. No change to the library or its dependencies.
- Faster `bake_ao` on x86-64 CPUs with AVX2, same output bits: the AO ray loop is compiled for baseline x86-64 and for AVX2 and picked at run time (new dependency `multiversion` 0.8, MIT OR Apache-2.0, whose macro generates the unsafe code for the CPU dispatch; meshforge's handwritten source has none and keeps `forbid(unsafe_code)`; release builds stay baseline x86-64; wasm32 and other targets keep one copy). Size cost: about +17 KB on the native CLI (16.0 MB) and +7 KB on each wasm build. No FMA, so every build gives the same bits; a pinned AO hash checks native and wasm32. Lane masks are also packed with one multiply per 8 lanes. Measured on one boat VM (8 CPUs, 4 threads, median of 5 alternating rounds, each a median of 5): AO 1024² terrain 3188 ms to 2523 ms (1.26x), 2048² 17266 ms to 14166 ms (1.22x); head faster in all 10 pairs.
- Faster `bake_normal`: its linear BVH quantises triangle centroids on the bounding cube (one Morton scale for all axes; a per-axis scale stretched a terrain's thin height axis to 10 bits and split it as often as the wide ones) and cuts ranges of at most 16 triangles into full leaves of 4 (about 15 % fewer packets and nodes). Closest-hit queries on a 2M-triangle terrain with 1M short rays: 98-112 ms to 79-90 ms; on a long thin 2M-triangle tube 86-94 ms to 57-66 ms (4 threads, boat xlarge, build time unchanged). Bench rows (one VM, 5 alternating rounds, 1-minute load 2.0-2.5 on both sides, median of the rounds' medians): `bake_normal_terrain_1k` 235 to 195 ms, `_object` 225 to 190 ms; paired with Blender on that VM 3.12x / 3.18x (main 2.77x / 2.62x). Output: where a ray meets two triangles at the same distance (an edge) the tree's order can pick the other one; on the bench rows one texel of 1,048,576 in `bake_normal_terrain_1k` differs in its last float bits (0.0000 degrees apart) and `_object` is identical, and the quality metrics against Blender (mean, p95, max angle) and the 8-bit PNGs of both rows are unchanged. Only `bake_normal` builds this linear tree: AO, thickness, curvature and lightmap bakes build the SAH tree (`Bvh4::new`) and are unchanged.
- Lightmap light pick at bounce vertices (bakes with 3 or more lights; follow-up to the OUTPUT CHANGE below, small output change for those bakes): the pick and its scale run in f64 in two passes over the lights, and the scale is the picked interval's real width, so it matches the pick under rounding. A light with a tiny (subnormal) weight picked at u = 0 no longer turns a texel into NaN (it gives 0 when its weight is below f32 rounding of the total); a light whose contribution overflows f32 is left out of the pick (documented). Bakes with at most 2 lights are unchanged, bit for bit (pinned-hash test). Tests: tiny-weight pick is finite; unshadowed picks equal the every-light irradiance.
- OUTPUT CHANGE (bakes with 3 or more lights): `bake_lightmaps` (and the `bake_lightmap` command) traces one shadow ray at each bounce vertex instead of one per light. The light is picked with probability proportional to its unshadowed irradiance there (point: intensity x cos / r²; sun: irradiance x cos), and its contribution is divided by that probability, so the estimate stays unbiased. The bake point still traces every light. The pick is seeded per bounce like the bounce direction, so a bake stays deterministic per seed, but its texels differ from before. Test: over 32 seeds x 64 paths the image mean matches the every-light estimator within 0.5 % (measured +0.02 %). Bench, one boat xlarge VM, 4 threads, single-VM numbers, against Blender's 16384-path references: classroom 1k (8 lights) 86.7 s to 37.9 s at 128 paths (PSNR 18.92 to 18.88 dB; Blender 42.0 s, 18.85 dB) and 11.0 s to 5.4 s at 16 paths (17.49 to 17.26 dB; Blender 5.7 s, 15.48 dB). With at most `ALL_LIGHTS_AT_BOUNCES_MAX` (2) lights, bounce vertices still trace every light and the output is bit-identical to before (test pins the hash of a 2-light bake): on the room 1k (2 lights) picking one saved no time and lost 0.2-0.3 dB at equal paths. Table: bench-blender/README.md "Light sampling at bounce vertices".
- Bench `meshforge-bench`: the bake rows' mean statistic (`extra.mean_ao`) now averages channel 0 of the baked texels. For RGB bakes (the room lightmap rows) it paired the first third of the colour values with the per-texel mask, so the value was wrong; single-channel bakes (AO, curvature, thickness) are unchanged. Only this extra statistic changes: timings, PSNR and the quality metrics (read from the raw outputs) are unaffected.
- Faster `bake_ao` and `bake_normal`, same output bits. AO traces each texel's samples as fans of up to 64 rays that share the origin: the rays walk the tree together, each node's boxes are loaded once for all of them, and the origin-only parts of the slab and Möller–Trumbore tests are computed once; every ray's answer is the single-ray answer bit for bit (tested on a torus bake, and against single rays with NaN, infinite, zero and subnormal direction lanes on 16k-triangle trees). The 4-wide linear BVH (the normal bake's source tree) builds its top once and the subtrees as parallel jobs appended once, instead of copying subtrees at every parallel level (same tree for any thread count). Single boat xlarge VM each, 4 threads, every call load-checked, medians of 3 against main dbbb826e: gate eb77a0c AO 1k 3.74 s to 2.87 s (1.30x), AO 2k 17.57 s to 13.40 s (1.31x), normal 1k 278 ms to 234 ms (1.19x); gate a2b89b1 AO 1k 3.45 s to 2.82 s (1.22x), normal 1k 259 ms to 211 ms (1.23x).
- Bench `compare.py`: a converged reference read from `$MESHFORGE_BENCH_REFS` that `bench-blender/refs/SHA256SUMS` does not list now makes the row "no claim" too, with a WARNING (references made in the same run may stay unlisted); the board's footer lists the rows held out for an unverified reference.
- OUTPUT CHANGE: the edge-aware `denoise` (AO, lightmap) restores the brightness its value weight drops. After the à-trous passes each channel of each texel is scaled by the ratio of a geometry-only blur of the input over the same blur of the result (per channel, so no hue shift; ratio clamped to 0.5-2, then to the input's per-channel range). The correction is local (within the filter's reach, 2^passes texels) and at most 2x: where the local mean needs more, such as sparse bright fireflies on a near-black background, part of the energy is still lost (up to ~96% of a firefly on black). Bench, re-measured at 0aead47 against main 44bb62f0 (boat xlarge, 4 threads): room lightmap mean bias at 4 / 8 / 16 / 32 samples -0.1% / -0.0% / +0.0% / +0.0% (was -4.3% / -2.3% / -1.1% / -0.5%), PSNR against Blender's 16384-path reference 18.36 / 21.10 / 23.54 / 25.81 dB (was 14.96 / 18.65 / 21.71 / 23.91); terrain AO mean within 0.1% at 4-32 samples (was +1.0% / +0.3% / +0.1% / +0.1%). Cost, one VM, 3 base/head pairs, every call started at 1-minute load at or below 1, median of the 3 runs' median_ms: denoised 1k lightmap (16 samples) 3.58 s to 3.82 s (+7%), denoised 1k AO (8 samples) 0.92 s to 1.24 s (+34%); the per-run spread is wide (lightmap head 3.22-3.97 s, base 3.26-3.59 s). Working-memory budget for denoise 64 to 112 bytes per texel. Largest square size = floor(sqrt(limit / bytes per texel)), where bytes per texel is what `check_memory` charges: AO 16 (`BYTES_PER_TEXEL_1CH`) + denoise, lightmap 40 (`BYTES_PER_TEXEL_LIGHTMAP`) + denoise. In 32-bit wasm (limit 512 MiB): denoised AO 512 MiB / (16 + 64) B → 2590² before, 512 MiB / (16 + 112) B → 2048² now; denoised lightmap 512 MiB / (40 + 64) B → 2272² before, 512 MiB / (40 + 112) B → 1879² now, per object (less when other objects in the call keep their images). 64-bit (2 GiB): denoised AO 5181² before, 4096² now.
- Hair cards docs (`hair_cards` command and `hair_cards` module): cards suit hair that clumps; for short fur that does not clump, `hair_fur` (shells and fins) is recommended. On the hair-look fur groom: default cards IoU 0.854 (30,426 triangles), cards at one per 12 strands via `cards` 0.934 (85,980), shells + fins at the `hair_fur` defaults 0.943 (197,904); half density 0.782 / 0.859 / 0.899. The default card count is unchanged. Bench: `hair-alpha-eval --fur [--cards ...]`. Table: bench-blender/README.md "Hair-card alpha".
- Hair cards: a card keeps its length when the even stride of strands it samples skips every strand that reaches it: the strand that sets the length is sampled as one more line (OUTPUT CHANGE on such cards; before, the length was capped at the sampled strands'). Curly lod2 IoU 0.799 -> 0.800, half-density fur lod2 0.467 -> 0.468; the pinned hash tests are unchanged. Test: the card reaches its 90 % length.
- Hair cards: a card is no longer longer than the strands it samples (OUTPUT CHANGE for `hair_cards::cards_from_strands` on some cards). A card took its length from all its strands (the `length_percentile` length) but its shape from an even stride of at most 32 of them (48 on coarser levels); when the longest strands were the skipped ones, its last rows had no strands and ran to the origin, across the model (a 1.71 long card on 0.05 hair). The length is now capped at the longest sampled strand. Opaque-card IoU against the strands (`hair-alpha-eval --geom`): half-density short groom lod0 0.785 -> 0.943, curly lod2 0.640 -> 0.799, half-density fur lod2 0.474 -> 0.467 (its broken card had lain over fur); every other level of the ball and the ten hair-look inputs is unchanged. Test: a card whose longest strands are skipped by the stride stays on its strands. Bench: `hair-alpha-eval --geom` (IoU, coverage and precision per level). Table: bench-blender/README.md "Hair-card alpha".
- Hair cards: opt-in coverage alpha for blended materials. `hair_cards::bake::BakeOptions::alpha` (`hair_cards::bake::CardAlpha`; new public field: struct literals need it or `..Default::default()`) and command `hair_cards` `bake.alpha` (`command::HairCardsBake` gains the public field `alpha`, `command::HairCardsAlpha`): `union` (default, unchanged output: the alpha map hash is the same as before) is the coverage of all the strands of the cards baked into a cell, which keeps an alpha-tested card's silhouette but overstates its opacity (+0.18 bias on the 50k ball); `coverage` is the mean of each card's own coverage, accurate for blending (mean coverage MAE over the ball and five hair-look grooms 0.183 -> 0.104, half-density held-out grooms 0.248 -> 0.128), and the command makes the material `blend` (`bake.alpha_cutoff` is refused with it). Alpha-tested at 0.3 / 0.5, `coverage` cards lose silhouette, so `union` stays the default. Per-groom table: bench-blender/README.md "Hair-card alpha". Tests: pinned alpha hashes of both modes, and on four grooms coverage never above union per texel, equal with one card per cell, other maps unchanged. Bench: `hair-alpha-eval` (silhouette IoU at three cutoffs and coverage MAE with controls, on several grooms at once).
- Bench reference policy: every row judged against a converged reference whose sha differs from `bench-blender/refs/SHA256SUMS` makes no claim, raw rows included (bracketed, with a WARNING); rebuilt references count again once their sums are committed. When `bench-quality` cannot read `SHA256SUMS` (e.g. `--cases` outside the repo) it says so and the row makes no claim, instead of the check doing nothing. A reference not listed in the sums is noted as not verified.
- Bakes up to 8K: the PNG pre-check before baking now refuses only maps whose pixels pass 128 MB (twice the 64 MB image limit); smaller ones are baked, and the encoded PNG's real size is checked against 64 MB when it is stored (after baking). The 2x allowance needs the `png` feature; without it PNGs are stored uncompressed and the pre-check stays at 1x (64 MB of pixels). A normal bake with `height_image` now encodes and checks both maps before storing either (a refused height map no longer leaves the normal map stored). 8192² 8-bit AO, curvature and thickness maps and 4096² 16-bit normal maps are no longer refused up front (the old worst-case bound, about 1.1x the pixel bytes, refused them); 8192² 16-bit grey maps pass the pre-check and fit when they compress at least 2:1.
- UV unwrap, automatic charts (OUTPUT CHANGE for meshes of 16,384 faces or more, standard quality): the Lloyd rounds of the patch-level segmentation flood 2, 4 or 8 regions in parallel (recursive bisection of the patch centroids, balanced by face count; the count depends only on the face count, never on threads). Each chart is seeded in every region it covers, with the same proxy everywhere; the piece holding its deepest patch is kept and a global pass continues the flood from there, so charts still cross region borders. A vertex whose angle defect is over the limit and whose faces lie in more than one region is never left inside one chart: when the combined regions would close it, the patches outside its lowest region go back to the global flood. The first growth, merge and smoothing stay global. Meshes under 16,384 faces are unchanged byte for byte, and outputs are identical at 1 and 8 threads. The per-patch tables are built in parallel chunks (same output). `uv_unwrap_pack` (UV sphere 256x128): 1.16x faster than before (ratio of medians over 3 boat VMs, 5 paired rounds each at 1-minute load 1 or lower, 4 threads; per-VM 1.13x to 1.16x; the median of the paired per-round ratios is 1.15x, per-VM 1.14x to 1.23x), 1.30x Blender's Smart UV Project (per-VM 1.19x to 1.32x); 8 charts, max stretch 1.10 (was 1.12, Blender 1.59), flips 0, pack 59.8% (was 65.4%, Blender 56.6%). `uv_lightmap_pack`: same speed as before (per-VM 0.97x to 1.03x), 7.20x Blender's Lightmap Pack (per-VM 6.63x to 7.37x); pack 46.1% (was 50.6%, Blender 40.1%), 1433 charts (was 1449), max stretch 1.47 (was 1.48, Blender 9.44). Pack efficiency is the trade: on the 12 meshes of 16,384+ faces in the `uv_quality` sets it moves by -6.0 to +9.0 points against before (about -1 point on average): `cc0_body_full` 51.0% -> 45.0% (Blender 25.5%) is the largest drop, `uv_sphere_362x181` 59.5% -> 68.5% (Blender 54.2%) the largest gain. Pack stays above Blender's on every row where it was before; `cylinder_256x96` was already below it and stays there (72.8% -> 72.1%, Blender 77.0%). Stretch and flips stay within Blender's everywhere (the largest max-stretch increase is `uv_sphere_512x256`, 1.17 -> 1.29, Blender 1.57; flips 0). Re-pinned: `cube_sphere74`, `sphere256x128`, `torus256x128`; new pins `cube_sphere52` (one region) and `cube_sphere105` (8 regions), on every target.
- UV unwrap: identical layouts on wasm32 and x86 for the same input mesh (bug fix; the cause was already on main; the `sin`/`cos` primitives such as `uv_sphere` still build slightly different meshes per target). The UV code's sin/cos/acos/atan2 (vertex angle defects, plane fits, angle limits) now come from the portable `libm` crate instead of the platform libm, whose last bits differ between targets, and chart systems always use faer's simplicial Cholesky (its AUTO setting picked the supernodal path, whose dense kernels depend on CPU features, for the largest charts). Cost on large single charts (median over 3 boat VMs, 4 threads): a 99,856-face single-chart dome solves 2.12x slower than with AUTO (per-VM 1.89x to 2.15x), `uv_sphere_512x256` automatic charts 1.18x slower (1.06x to 1.18x); `uv_sphere_256x128` and smaller, where AUTO already chose simplicial, have no cost (0.97x to 1.01x). Found by the new 8-region pin `cube_sphere105`, which hashed differently on wasm32. Every `uv_*` bench output and every x86 pin is unchanged by this fix.
- `meshforge::bake::bake_vertex_curvature`: a non-finite value at one vertex now reads as 0 at that vertex only; before, it blanked the whole triangle to flat (0).
- Bench lightmap rows are judged against 16384-path references (`bake_lightmap_room_1k_ref16k`, seeds 1 and 2 on both sides): ours and Blender's agree 33.98 dB (PSNR at peak 1; the 4096-path pair agreed 28.5 dB), so the denoised lightmap row now claims matched PSNR (ours 21.71 dB vs Blender's 11.94 dB against Blender's reference, mean bias -1.1%); the raw row stays within tolerance (13.51 vs 11.94 dB). Reference cases have `"status": "reference"` and run only when named with `--case`; `bench-quality` also reads references from `$MESHFORGE_BENCH_REFS/<side>/`, and when a reference is missing it leaves the row unjudged and names the missing file. Every reference it reads is hashed (`metrics.reference_check`: path, source run/env, sha256, the committed sum); a sha that differs from `bench-blender/refs/SHA256SUMS` is noted, blocks a denoised matched-PSNR claim and is a WARNING on the board; references read from different places (run dir vs `$MESHFORGE_BENCH_REFS`) are noted; a reference of the wrong size or unreadable leaves the row unjudged ("reference size mismatch: <path>") instead of "differs". The reference files are not committed; `bench-blender/refs/` holds their SHA-256 sums and the rebuild command.
- Bench `compare.py`: the memory geometric mean counts only rows whose speed counts (judged, no board kind, output counts match); unjudged, "differs", mismatched and withheld rows are bracketed in the memory table too (an unjudged sweep printed a memory mean over 2 unjudged rows). When a row has no explicit board kind, a result's own `denoise` field (now written by `meshforge-bench`) decides whether it is denoised; the cases files fill it in only when a result lacks it, and an explicit board kind always wins. The fuzz `seeds` example skips only dotfiles and README files under `fuzz/regressions/` and fails on stray files, nested folders and broken symlinks.
- Bench `compare.py`: every denoised case (params with `denoise` > 0) is a denoised row. The denoised sweep rows in cases-bake.json (`bake_ao_terrain_1k_dn3_*`, `bake_lightmap_room_1k_dn3_*`) now carry `"board": "denoised_matched_psnr"`, and a denoised case without a board kind is treated as one, so these rows no longer reach a sweep board's geometric mean. Tests: every denoised case has a denoised board kind; `--cases` replaces the default cases files; "(repeated edits)" rows never reach the geometric-mean line.
- `bake_curvature` (`meshforge::bake::bake_vertex_curvature`, vertex values, automatic scale): a subnormal value no longer makes the reported scale infinite. The automatic scale 0.5 / p99(|value|) is capped at the largest finite f32, so the reported scale is always finite and above 0 (found twice by the bake fuzz target; both inputs are kept in `fuzz/regressions/bake/` and seed the bake corpus via `cargo run --example seeds`).
- Lightmap bakes converge (OUTPUT CHANGE for `bake_lightmap`): each bounce of a path now samples its own Sobol dimension pair (the sample index shuffled per bounce key: Burley 2020's hash-based nested uniform scramble), where before the footprint and every bounce shared one index under different XOR scrambles, so a path's bounces were correlated and a texel's estimate settled on a seed-dependent value (two seeds of the bench room at 4096 paths agreed only 10.6 dB, Blender's 27.9 dB). A two-surface test (`seeds_converge_with_samples`, which prints its numbers) checks that seed-to-seed PSNR grows by more than 9 dB from 64 to 1024 paths (printed on boat: 14.86 -> 25.18 dB; the old sampler, 93b9234 with the same test added: 10.58 -> 11.50 dB, test fails); on the bench room two seeds at 4096 paths now agree 29.7 dB (Blender 27.9 dB) and ours agrees with Blender's reference 28.5 dB (was 13.6). Cost: within run-to-run noise (+1% and +6% in two load-checked A/Bs on two VMs, 4 threads, mean of 3 medians each: 11.32 vs 11.41 s and 11.08 vs 11.72 s; the old sampler alone ranged 10.2-12.0 s over the six load-checked base calls of those A/Bs, gate logs bench-runs/bake-followups-9c94855 and bake-followups-4737d11); an earlier "no measurable cost" A/B and paired rows ran after the 1-minute load had risen above 1 and are withdrawn. `bake_lightmap_room_1k` is judged again and is within tolerance at 8 to 64 paths (64: 13.46 vs 11.90 dB against Blender's reference, peak 1); the denoised row stays "no claim" (references agree 28.5 dB, under the 30 dB the board asks). AO, thickness, curvature and normal bakes (2D integrals) are unchanged. Bench `compare.py`: "(repeated edits)" rows follow the same bracket rules; board kinds fall back to cases.json / cases-bake.json when a result lacks them.
- `lightmap_pack` with `islands: faces` reports the triangles of non-planar faces that fold when laid flat in their own plane (`flipped` and an "N triangles flipped" warning; before, it reported 0). Found by the `uv_unwrap` fuzz target from the new single-face seed. The count goes through the stored f32 UVs, so it equals what `measure` finds. The single-face fallback keeps its LSCM layout even where it folds (it collapsed to one point when that layout folded).
- UV unwrap with pins (OUTPUT CHANGE for charts with two or more distinct pinned UVs): such charts skip the free flattening and go straight to the pinned solve, which replaced that layout anyway. A pinned chart that folds under free LSCM is no longer bisected into pieces (the pinned solve keeps it whole, as Blender does); the free layout is made only if the pinned solve fails. `uv_pin_reunwrap` bench input: 633 charts (was 814; Blender 633), flips 1029 (was 1042; Blender 1889), L2 stretch 27.17 (was 27.47; Blender 3438), max stretch 22,765 (was 1,602; Blender 14.1 M), which sits on 4 triangles the artist's UVs already crush (input max 29,122); p99 stretch 5.9 (was 125; input 5.5), triangles stretched over 100: 444 (was 1,043; input 409). Faster: on the boat bench (4 threads, one VM) ours went from about 41 ms (ff4bd72 gate) to 23.05 ms, about 1.8x (Blender 175.5 ms there). If the pinned solve fails, the chart keeps its free LSCM layout fitted to the pins (even where it folds) with a warning, instead of collapsed UVs. Charts with no pin or one pin are unchanged.
- UV unwrap: nested bisection of one chart is bounded at 64 levels; deeper levels run on a worklist (same pieces, same order, same layouts bit for bit), so a badly unbalanced bisection cannot overflow the stack (wasm without threads has a 1 MiB main stack). Tests: a 20,000-level one-face-at-a-time split on a 1 MiB stack, and worklist vs nested on a real chart. The deep-bisection timing test now asserts that 4 or 8 threads take at most 1.5x the one-thread time (on 4+ CPUs). Fuzz: a `uv_unwrap` seed that reaches the single-face fallback (a twisted pentagon, also a unit test).
- UV unwrap retries charts that do not flatten cleanly per chart, in parallel with the other charts, instead of in global rounds (the bisected pieces are built without relabelling the mesh until the end; the pieces of each bisection run in parallel too, joined in piece order, so a single chart that splits many times keeps using every thread). Same layouts bit for bit (the `uv_*` bench outputs are identical); faster where artist islands fold (`uv_pin_reunwrap`, `uv_seams_*`: 181 splits over up to 13 rounds before).
- UV packing of many seam or lightmap charts (the fast raster packer) uses half the texels per chart: about a third less layout time. Pack efficiency: `uv_seams_conformal` 54.1% (was 56.2%; Blender 52.5%), `uv_seams_min_stretch` 54.2% (was 56.6%; Blender 39.8%), `uv_lightmap_pack` 50.6% (was 46.3%; Blender 40.1%).
- UV unwrap is faster on many-chart inputs. For seam charts (`charts: seams`, 128 charts or more) the fast raster packer lays out its first strategy at three widths in one parallel round instead of refining the width in a chain (ordinary margins only; `uv_seams_conformal` packs 56.2% vs 55.4%, `uv_seams_min_stretch` 56.6% vs 54.2%); project charts keep the chain. `uv_lightmap_pack` (`islands: auto`) with 512 or more charts now uses the fast raster packer: lower pack efficiency for a much cheaper pack (`uv_lightmap_pack`, 1449 charts: 46.3%, was 54.8%; Blender's Lightmap Pack 40.1%); `uv_unwrap` with automatic charts is unchanged. Chart systems with at most 32 unknowns are factored densely (plain scalar code, same on every target) instead of through the sparse ordering and analysis. The pinned UV hashes are unchanged.
- Texture groom maps for hair: an image painted in the surface's UV layout (PNG from `load_image`, read through `uv0`..`uv7`, a channel or the luma, optionally inverted) sampled at each strand root. `hair_generate` / `hair_interpolate` take `density_texture` (each root kept with probability = value, seeded per root, before `min_distance`) and `hair_generate` `length_texture` (scales lengths); every grooming op and `hair_stroke` take `texture` as a per-strand strength (`add` and `density` grow new strands by it). `hair_comb` takes `direction_texture`: a flow map (red along +u, green up the image, 0.5 = none) turned onto the surface with each root triangle's UV axes. Deterministic for any thread count. `load_image` refuses a PNG whose first chunk is not IHDR. Library: `io::png::decode` / `decode_with_limit` (PNG decoder: every colour type, 1-16 bits, interlaced refused; IHDR must be the first and only header and the texel limit is checked against it before inflating; sizes in 64-bit, so wasm32 refuses instead of wrapping; compressed data capped by what the image needs; zlib inflate by miniz_oxide behind the new default feature `png`), `io::image::Raster` (bilinear repeat sampling; channels by role: grey answers r, g, b; a missing alpha reads 1), `strands::RootTexture` (values and flow directions at roots), `DistributeOptions::density_texture`, `GenerateOptions::length_texture`, `brush::StrokeMask::texture` (new public fields: struct literals need them or `..Default::default()`).
- Hair score (`bench-hair-look/`, method in `bench-blender/README.md`): numeric comparison of meshforge hair against Blender 5.0.1 on the same grooms. Geometry: the same input curves through `meshforge hair-ops` (hidden, experimental) and Blender's bundled hair node groups, compared by chamfer, Hausdorff p95, paired point distance, tangent agreement, length and curvature distributions (KS, W1), clump spread, root-density evenness and voxel IoU. Images: the same groom, camera and lights in the CPU strand renderer and in Cycles, compared by FLIP, SSIM, PSNR, coverage IoU, orientation-field error and mean colour, with Blender's own seed-to-seed floor and the speed per view.
- CPU strand renderer closer to Cycles on the hair score (mean FLIP 0.127 -> 0.120 locally): hair shadow lookups start 0.5 mm towards the light instead of 2 mm (direct light now matches Cycles' direct-only renders within ~5 % on four of five grooms instead of 1.3-1.8x too bright), and the multiply scattered light uses a Poisson count of the fibres crossed, reaches the lit surface layer too, and keeps dark hair's saturated brown (it came out bluer and whiter than Cycles). Rows of tiles no longer wait for each other (one barrier per row of tiles left ~3/4 of a 16-core VM idle; views were 2-4x slower than at the hair-score merge).
- `meshforge preview` keeps memory bounded on very large grooms: past 2M strand points over all hair objects it draws an evenly spread subset of the strands (every k-th, widened by sqrt(k)), the same subset every time (a session near the 2^26-point cap previewed with several GB per view before).
- `meshforge preview` draws hair objects: their strands through the CPU strand renderer (melanin or colour and width per strand), in each tile's framing, hidden behind and shadowed by the meshes; a session of only hair objects renders too.
- CPU strand renderer (`meshforge-cli` `render::strands`, used by the hidden `hair-look` command): camera-facing tapered ribbons, a physically based fibre model (Kajiya-Kay baseline; Marschner R/TT/TRT with d'Eon longitudinal and Chiang near-field azimuthal lobes, melanin absorption), deep opacity map shadows, ambient dome occlusion, approximate multiple scattering, per-sample fragment compositing with coverage and a tent filter. Multiple scattering by dual scattering (Zinke et al. 2008) with per-material precomputed fibre attenuations; tiled rendering with a per-tile shading cache for thin strands. Deterministic, parallel by tiles. Hair cards (`CardSet`: triangles, root-to-tip UVs, alpha texture) render with the same fibre model, blend with their coverage and cast deep-opacity shadows. Thin strands average the fibre over 12 offsets (4 aliased the azimuthal lobes into broad shading bands against Cycles), with M_p and the azimuth computed once per light; the ambient dome covers the whole sphere (12 directions), so hair and meshes are lit from below like Cycles' uniform world. One diffuse bounce off the meshes: each dome map keeps its first opaque surface's lit radiance, and hair or skin looking at a mesh in a dome direction receives that surface's light (from the antipodal map, attenuated by the hair in between) instead of none. Two dome-facing surface layers per texel, so a point behind the first surface (fur under a body, hair below the head) still sees the next one. Renders rows of tiles in parallel (peak memory: the sub-sample buffer plus the tiles in flight, at most about one more buffer); output identical for any thread count. Dome maps store only faces whose counter-clockwise normal faces the dome, so inverted or back-facing single-sided surfaces give no bounce light. `hair-look` checks `--ss` (1-4) and size x ss. Fibre functions credited to pbrt-v3 (BSD-2-Clause) in NOTICE.

### Changed (output)

- Cloth self-collision (`self_collision`, opt-in) lets go where the cloth has passed through itself, instead of holding the crossing in place (OUTPUT CHANGE with `self_collision` on; off, nothing changes). A pair found again at a list rebuild keeps its side (a new pair takes the side it is on); a vertex already more than the contact distance (was: distance plus margin) behind a triangle when the substep began is not a contact; and every 16 substeps, and before the first build, the cloth's edges through its own triangles are found, the cloth is cut along them, and pairs touching every piece but the largest are not enforced until that region is gone, then take the side they are on (the global intersection analysis of Baraff, Witkin and Kass 2003, without their push back: pushing crossed vertices back, even by a tenth of the contact distance per substep, crossed more). Which part went through is told by size only: where a closed curve encloses most of a piece, the rest is released instead. Same farm job for every row (eb963204, k2n11-vin, 4 threads, one run each, shared host), crossing face pairs at the end frame / mean of the last 24, off / on before / on now: table cloth 51 / 52.4, 109 / 123.7, 50 / 39.8 (10.3 s, 12.1 s, 14.1 s); sphere drape 3,776 / 3,912.8, 7,176 / 7,208.5, 1,810 / 1,802.0 (60.3 s, 159.4 s, 181.4 s). So it now crosses less than before on both and less than off on both over the last 24 frames (the table's end frame is about even), at 1.14x to 1.16x the time of before, but still more than Blender's self-collision (0 and 648). The memory estimate with self-collision rises from 1280 to 1792 bytes per cloth vertex (the old candidate list is kept while the new one is found; the crossing search's bins are sized exactly, at most 27 per triangle; measured peaks per vertex in all, with and without rayon: 1320 to 1377 on 80x80 sheets over a ball, 2337 on a 64x32 UV sphere crushed on it, 921 to 929 on a 6000-gon, 1087 on a capped 4000-segment cone, 944 on a sheet with a 1 km strap; farm gate 70900c24), so `cloth_memory` (1 GiB) takes 20 % fewer self-colliding vertices (2560 bytes each in all, was 2048). Pinned hash `cloth/self` re-pinned (the same on native, with and without rayon, and wasm32). Rows and logs: bench-blender/README.md, "Self-collision after selfcol-skip".
- Vertex normals (`Mesh::vertex_normals`, `ops::vertex_normals`): when most faces reach across more vertices than a chunk of the kernel owns (subdivided meshes), each vertex's one-ring is gathered instead (OUTPUT CHANGE in the last bits on such meshes; ordered meshes such as grids, UV spheres and tori are unchanged). Against an f64 reference on the subdivided cloth drapes the error is the same as before (Cusick 99.99th percentile 2.0e-4 vs 2.3e-4 degrees; sphere drape 96 vs 98 vertices over 0.01 degrees, all at near-cancelling folds).
- **`meshforge ops OP` is short by default** (fewer agent tokens per
  lookup): one op prints its summary, its signature (fields, types,
  defaults), the defaults that depend on another field (create_primitive's
  `radius`, `segments`, `rings` per `kind`; asset's `size` per kind;
  defaults named in prose such as thread's `depth`, sweep's `up`, query's
  `include`), the kinds a kind-specific field belongs to
  (`seat_height?: number (chair)`), the selector keys when it takes one,
  and an example, as
  `{"signatures":[{"op","summary","sig","defaults"?,"example"}],"more":...}`.
  `ops revolve` is about 0.75 KB (was 5.5 KB in full),
  `ops create_primitive` about 1.1 KB (was 5.2 KB). `--long` gives the full
  entry (the entry itself, as `ops OP` did before). Several ops still print
  signatures (now with a `"more"` key), `--long` full entries
  (`{"commands":[...]}`); `--sig` and `--all` are unchanged.
- **Brief `query` boxes are rounded like the `objects` summary's** (5
  significant digits of the box's extent, outwards; `center` and `size`
  to the same decimals), so `f32` noise such as `0.8999998` or `4.049999`
  no longer shows in a brief `query` payload (library, wasm and CLI
  brief replies). Other query values keep 7 digits; full replies keep
  every digit. A gap or overlap below a box's 5 digits (0.1 mm on a 2 m
  part) does not show in it: use `check_contacts` or `--full`.
- **CLI: a scene-wide `query` is not repeated in the `objects` summary**
  (stdout of `meshforge apply` without `--full`): an object the call's
  `query.scene` table shows drops from its summary entry every field the
  row gives with the same value (`bbox`, `tris`, `shells`); an entry left
  with only its name is dropped, and so is an empty `objects`. A
  16-object fence batch ending with a scene query replied in about half
  the bytes. The library and the wasm runtime replies are unchanged.
- **CLI brief replies are leaner** (stdout of `meshforge apply` without
  `--full`): an empty `results` list is left out, and an object summary
  lists `boundary_loops` only when the object is open (absent = closed).
  Fewer tokens per agent call; `--full`, the library and the wasm runtime
  replies are unchanged.
- **OUTPUT CHANGE (`uv_unwrap` / `uv::unwrap`, default `standard` quality,
  auto charts, meshes from 2048 faces):** patch segmentation now
  starts at 2048 faces (was 4096), patches hold 12 to 32 faces (was 16 to
  32) and the patch angle scales with the mesh: three times the
  75th-percentile angle between neighbouring faces, clamped to 5 to 12
  degrees (was a fixed 5). On coarse meshes the fixed 5 degrees was below
  the angle between neighbours, so patches held about 3 faces. Layouts of
  meshes below 32,768 faces (patch size), and of coarser ones at any size (neighbouring faces
  more than about 1.7 degrees apart: patch angle), change: still no worse than
  Blender's Smart UV Project on every `uv_quality` input (`cylinder_256x96`
  packs 72.8% instead of 71.8%). `quality: "high"` is unchanged. One pinned
  hash (`torus256x128`, patch path) was re-pinned.
- UV unwrap: ARAP now stops once the proposed move of every UV point is under
  0.1% of the chart's size (still at most 12 iterations). Layouts can differ
  slightly from 0.4.0; two torus pack hashes were re-pinned.
- **OUTPUT CHANGE (`uv_unwrap` / `uv::unwrap`, auto and seam charts):** a
  new `quality` option (`UnwrapOptions::quality`, `UvQuality`; command field
  `quality`). The default, `standard`, is about 1.6x faster on the benchmark
  sphere and no worse than Blender's Smart UV Project on L2 and max stretch,
  pack efficiency, flips and overlap on the `uv_quality` inputs (one known
  exception, `cylinder_256x96` packing): it cuts edges sharper than 60
  degrees, runs ARAP only on charts whose LSCM map has a worst-triangle
  stretch above 1.3, segments meshes of 2048 faces or more on patches of
  12 to 32 faces, and packs few charts with a wider search on a smaller
  raster (every base strategy width-refined up to 64 charts; more placement
  orders and a width sweep up to 5). `quality: "high"` gives the same charts, flattening and packing as
  before. Existing UV layouts made with the default change; pass
  `quality: "high"` for the previous ones. CLI session files log the
  quality each `uv_unwrap` ran with, so they replay the same after a future
  default change; sessions saved by 0.4.0 or earlier (no `quality` field)
  replay as `high`, so their layouts do not change. `UnwrapOptions` has a new public field (struct literals
  need `..Default::default()`).

### Added

- **Cloth look** (`cloth_simulate` `look`; `meshforge::ops::cloth::{ClothLook, apply_look, look_frames}`, `look_frames_glb` with feature `face`): a simulated cloth rendered and exported with thickness (solidify with rim quads), Catmull-Clark subdivision and smooth shading with hard rims, built from the existing subdivide, solidify and corner-normal ops after the simulation (which is unchanged). In the command API it is a subdivide and a solidify modifier at the end of the stack. Per frame the output topology is fixed, so animated cloth exports as glTF morph targets (one per frame; no weight clip yet). Default normals are smooth across the cloth and flat on the rims (`LookNormals::SmoothShells`; `Auto(angle)` as in `export_glb`). Against Blender's Subsurf + Solidify + Smooth by Angle 30° (one boat default VM, 4 threads, 3 alternating rounds, meshforge 0304669), like for like with our `Auto(30)` normals (the command path plus `export_glb`): hang 1.26x, Cusick 1.34x, table 1.34x, sphere 1.28x; with the default library normals (`SmoothShells`, no angle test) 1.60x-2.21x. Table in bench-blender/README.md "Cloth look".
- **Cloth simulation** (`cloth_simulate`; `meshforge::ops::cloth`): a mesh
  simulated as cloth with extended position-based dynamics (small substeps):
  stretch, shear and bending in physical units (N/m, N·m) with fabric
  presets (`cotton`, `silk`, `denim`, `leather`, `jersey`), gravity,
  damping, pins (any selector) with long-range attachments, and collision
  with static meshes (BVH, pseudo-normal signed distance, friction). Runs a
  number of frames or until the cloth comes to rest; the same result on any
  thread count, native or wasm (hashed on both, with and without rayon).
  Bounded per call (vertices x (1 + colliders) x frames x substeps, at most
  16 colliders; `budget_exceeded` with `limit_kind` `cloth`). Penetration
  reports count any depth inside a closed collider. New bench rows against Blender 5.0.1's cloth modifier:
  `cloth_hang_2pin_10k`, `cloth_drape_sphere_40k`, `cloth_cusick_10k`
  (ISO 9073-9 drape coefficient and nodes), `cloth_tablecloth_20k`, judged
  per side on penetrations, self-intersections, edge strain, pins and speed
  at the last frame; the hang row also on its shape against Blender's
  (Hausdorff at most 10%) and the Cusick row on its drape coefficient
  (within 0.05 of Blender's). The rows run Blender's bending: its bending
  length, measured with a Peirce cantilever (c³ ≈ 0.022·s·h³/m for bending
  stiffness s, edge length h, vertex mass m), sets ours (B = ρ·g·c³). The
  Cusick row also judges compression, node count (within 4) and fold depth
  (at least half of Blender's). Pins equally near a vertex both attach; 8
  stretch sweeps per substep by default. Long-range attachments allow 10 %
  past the rest distance (`attachment_slack`): at 0 they made the cloth
  inextensible away from its pins, so a sheet hung from two corners could
  not sag between them. The rows also run Blender's shear, measured
  black-box with an in-plane shear panel and matched by our own solver on
  the same test (`shear = 4.3·ρ·S_B·h/m`), and the hang row judges the sag
  of its top edge (within 3 points of Blender's); the sphere and table
  cloth rows judge their shape (Hausdorff at most 12 %). `cloth_simulate`
  warns when a vertex moves more than half the `thickness` in one
  substep, skips constraints too soft to matter (instead of a NaN), skips
  zero-area collider triangles, counts the colliders' evaluated triangles,
  and refuses calls whose estimated heap is over 1 GiB (`limit_kind`
  `cloth_memory`, `field` naming the larger share; 448 bytes per collider
  triangle, measured at the collider's build peak). In the bench, a cloth
  result that is not finite no longer stops the quality step: Blender's
  makes the row "invalid", ours alone "worse"; a converged run that is not
  finite makes it "worse" when it is ours and "invalid" when it is
  Blender's (a dump whose vertex count, faces or corners differ from the
  input's is an error before either).

- **Triplanar texture bakes.** `generate_texture` `projection`
  `triplanar` (with `scale`, world units per tile, and `sharpness`) bakes
  the recipe onto the object's own `uv0` layout from its surface: no
  seams or stretching across UV islands, 8-texel margin fill; result adds
  `projection` and `uv_coverage`. Library: `texture::generate_triplanar`
  (`Surface`, `SurfaceOptions`, `SurfaceTextures`).

- **`generate_texture`** command: procedural PBR textures from a
  `preset` or a `recipe` (`size` up to 4096, `seed`, `tileable`), stored
  as session images `<name>_base_color`, `<name>_normal`, `<name>_orm`
  (occlusion-roughness-metallic, one image for both glTF slots) like
  `load_image` images; with `object` it also creates the material with
  those maps (factors 1, optional `uv_scale`) and assigns it like
  `set_material`. Result `texture` `{width, height, seed, tileable,
  images, ms}`. Builds without `texgen` answer `unsupported_op`; the full
  wasm build has it.

- **Procedural textures (library, feature `texgen`, on by default).**
  `texture::generate(&Recipe)` makes seeded, deterministic, seamless PBR
  maps: base colour, roughness, metallic, height, normal (glTF
  convention), ambient occlusion (horizon search on the height) and an
  edge-wear mask (height convexity), multithreaded with `rayon` (texels do
  not depend on the thread count). A recipe is JSON: named scalar fields
  made of pattern layers (`noise`: Perlin or simplex with fBm /
  multifractal / hybrid / ridged / hetero-terrain sums and domain warp;
  `voronoi`: F1, F2, F2-F1, edge distance, cell value with Euclidean,
  Manhattan, Chebyshev or Minkowski distance; `wave` bands/rings with
  sine/saw/triangle profiles and noise distortion; `gradient`; `brick`;
  `checker`; earlier fields; constants), each with levels, power, ramp and
  invert, blended with mix/add/subtract/multiply/screen/overlay/soft
  light/difference/darken/lighten, opacity and a field mask; colour ramps
  in linear light from sRGB stops. `tileable` (default) rounds cell counts
  so every lattice wraps. Ten presets (`texture::presets`: wood, stone,
  brick, metal, fabric, grass, dirt, rust, tiles, marble);
  `texture::png` packs the maps for `io::png_encode` (8-bit sRGB /
  linear, 16-bit height, glTF occlusion-roughness-metallic pack);
  `texture::maps` has the height-derived maps and a seam metric;
  `texture::cost` estimates a call's peak memory and work before it runs
  (`generate_texture` refuses past 2 GB, 512 MB on wasm32, or 8 x 2^30
  work units, counting AO taps, wear blur and triplanar rasterizing). No
  new dependency (`texgen` turns on `png`). wasm: the full (default)
  build grows by 237,728 B raw / 66,954 B gzipped (4,784,631 vs
  4,546,903 B; 1,499,631 vs 1,432,677 B gz) against main c9886fb. Bench rows
  `tex_*` (bench-blender `TexBake`: the same recipe as a Cycles node tree,
  baked; `tex_quality.py` compares the images).
- UV seams, pins and relax (parity track `parity-uv`, slice 1):
  `mark_seam` (mark or clear seams by edge ids, an edge selector, the
  selection's border, or from a UV layer's islands), `uv_pin` (pin or unpin
  UV corners) and `uv_relax` (as-rigid-as-possible relaxing of existing UVs,
  island by island; never adds flipped triangles; keeps pins and island size;
  Blender's Minimize Stretch). `uv_unwrap` cuts at marked seams in every
  method (`use_marked_seams`, default true) and keeps pinned UVs exactly
  (`use_pins`, default true): a chart with two or more pins is flattened
  around them, a chart with one is moved onto it, pinned charts are not
  packed. Seams are stored on the mesh (`Mesh::set_seam`, `seam_edges`),
  follow their edges through compaction, loop cuts and subdivision, are
  undoable, and round-trip through glTF (`mesh.extras.meshforge_seams`); an
  op that rebuilds edges warns when it dropped seams. Pins are the `I32`
  corner layer `<layer>_pin` (`uv::set_pins`, `uv::pin_layer`). `query`
  `"include":["seams"]` lists seams and pinned corners. Library:
  `uv::relax`, `UnwrapOptions::{use_marked_seams, use_pins}`,
  `UnwrapReport::pinned_charts`, `UvError::MissingLayer` (code that builds
  `UnwrapOptions`, `UnwrapReport` or `UvInfo` field by field needs
  `..Default::default()`; `UvError` matches need the new arm).
- `uv_unwrap` `method: "seams"` (standard quality) with 128 or more charts
  packs with the fast raster search (no bounding-rectangle fallback): about
  as tight as the thorough search (814 artist charts: 55.4% vs 54.8%) and
  several times cheaper. Layouts of such unwraps change (OUTPUT CHANGE).
- `uv_unwrap` `method: "seams"` with `flatten: "isometric"`, standard quality
  (OUTPUT CHANGE; `quality: "high"` unchanged):
  charts whose ARAP layout still has a worst-triangle stretch above 2 are
  refined with SLIM (symmetric Dirichlet, Rabinovich et al. 2017;
  `uv/slim.rs`), inversion-free and only while the energy drops. On the
  `uv_seams_min_stretch` row the worst stretch fell from 13.9 to 2.3
  (Blender's Minimum Stretch: 11.2), flips stay 0.
- `uv_stitch` and `uv_align` commands, `uv::stitch` / `uv::align`
  (parity-uv slice 2): stitch islands along seam edges (smaller island moved
  rigidly onto the other, points merged exactly, the edges' marked seams
  cleared; mirrored pairs skipped), rotate islands to the axes, straighten
  UV points onto a line (corners holding the same point move with it).
  Three or more islands meeting at a stitched vertex become one point there
  (no stitched edge reopens, with or without `snap_islands`). Pins are
  respected: pinned UVs never move (stitch moves the unpinned island and
  takes the pinned value; align skips pinned islands and runs the
  straighten line through pinned points), with warnings. SLIM's 2x2 SVD,
  align's rotation and the packer's rectangle rotation use no platform
  trigonometry, so seam-mode layouts are pinned on wasm32 too. Stitch
  merges islands with a union-find (2,500 one-face islands: near linear,
  was quadratic). The UV edit commands (relax, lightmap, stitch, align,
  texel, udim) have budget arms (an object over the face budget is
  refused), and stitch, align, texel and udim reject NaN or infinite UVs
  (`UvError::NonFinite`).
- `uv_texel` command and `uv::{texel_density, texel_density_all,
  set_texel_density}`: measure texel density (texels per metre at a
  resolution; mean, min, max, spread), equalise it across islands
  (Blender's Average Islands Scale) or set it to a target, on one object or
  several together; islands holding a pinned UV keep their density
  (warned); a density that would move UVs beyond ±1e9 is an error. Bench
  row `uv_texel_equalise`.
- `uv_udim` command and `uv::pack_udim`: pack UV islands over UDIM tiles
  (1001, 1002, ...), each island inside one tile, balancing area over N
  tiles or keeping each island's tile (Blender's closest-UDIM packing).
  Islands keep their relative sizes with one scale for every tile (every
  tile brought to the smallest tile's scale), so one texel density stays
  one; pinned UVs are moved (reported, warned).
  Bench row `uv_udim_pack` (its input islands are shrunk into their tiles;
  headless Blender packs everything into 1001: see bench-blender/README.md).
- `uv_lightmap` command and `uv::lightmap_pack` (parity-uv): lightmap UVs
  into a second layer (default `uv1`, exported as `TEXCOORD_1`), charts that
  never overlap with a padding in texels at a lightmap resolution; islands
  `auto` (low-stretch charts), `faces` (one per face, as Blender's Lightmap
  Pack: each face laid flat, rectangles packed, no solve) or `seams`. `UnwrapReport::margin` gives the
  margin the packer kept.
- Benchmark: UV parity rows `uv_seams_conformal`, `uv_seams_min_stretch`,
  `uv_pin_reunwrap`, `uv_relax` and `uv_lightmap_pack` against Blender's Unwrap (Conformal,
  Minimum Stretch, with pins) and Minimize Stretch, on 20 CC0 / CC BY parts
  of the Mesh Parameterization Benchmark with their artist seams
  (`param_set` input; fetched at bench time by
  `bench-blender/fetch_param_subset.py`, never committed).
- **Hair strands** (`meshforge::strands`, always built, no dependencies):
  curves rooted on any mesh, Blender hair-curves style. A flat,
  documented data model (`Curves`: offsets, positions, roots on surface
  triangles, guide index, per-strand `width` [root, tip], `melanin`,
  `melanin_redness`, `color`). Root sampling by count or density, seeded,
  masked by faces and per-vertex weights, stratified so density is even,
  optional minimum spacing; `generate` (straight guides along the
  surface normal, auto-smooth corner normals so a box's faces get
  straight hair); `interpolate` (children blend their nearest guides with
  modified Shepard weights, follow the surface normal, keep to their mesh
  island; width and melanin blend too); metrics (root-density evenness,
  child-to-guide deviation, lengths, root offset). Deterministic and
  thread-count independent; no trigonometry, so native and wasm agree.
- Commands `hair_generate` and `hair_interpolate`: hair objects (strands,
  no faces) take part in undo, checkpoints, `query` (a `hair` summary),
  scene tables (`strands`), `rename_object`, `delete_object` and
  `export_glb`; mesh commands refuse them with a hint. Masks: `faces`,
  `tag`, `selected`, `vertex_group` (a vertex float layer or a bone's skin
  weights). Their own point budget (`budget_exceeded`, `limit_kind`
  `hair_points` / `hair_points_total`).
- glTF export of polylines (`io::gltf::LineSet`, `ExportOptions::lines`):
  one `LINES` primitive per hair object with `_RADIUS`, and when set
  `_MELANIN`, `_MELANIN_REDNESS` and `COLOR_0`; `extras.meshforge_curves`.
- Fuzz target `strands`; `command_batch` checks hair objects too.
- **Hair grooming** (`meshforge::strands::groom`, commands `hair_trim`,
  `hair_smooth`, `hair_straighten`, `hair_clump`, `hair_frizz`,
  `hair_curl`, `hair_comb`, `hair_set_attributes`): headless counterparts
  of Blender's Trim / Smooth / Straighten / Clump / Frizz / Curl hair node
  groups and its comb brush. Roots never move, point counts never change (except `hair_curl`, which subdivides),
  `preserve_length` restores segment lengths; per-strand strength from a
  face / tag / selection / vertex-group mask at the roots; clump onto
  guides, another hair object or centres picked by `guide_distance`; comb
  along a direction or a vertex vector field (flow map); per-strand width
  taper and melanin / redness / colour with seeded variation. Seeded and
  thread-count independent; curl uses `libm`.
- **Grooming matched to Blender's hair node groups** (measured on 5.0.1 as
  a black box, from its manual's parameter meanings and test strands, not
  its node trees): `shape` everywhere follows Blender's Shape (0 even, 0.5
  linear from the root, 1 only at the tip, negative reversed; range
  -1..=1, was -5..=5); `straighten` pulls toward the root then restores
  lengths, as Blender (new `mode: line` keeps the old root-to-tip line);
  `frizz` offsets have Blender's measured size and point-to-point
  correlation, cumulative offsets scaled by the profile at each point;
  `curl` subdivides (`subdivision`, default 1), coils each strand around
  its own or its guide's line (`guide_distance`), sampled at the strand's
  arc length, Blender's frequency (3 x frequency turns per unit length),
  start ramp and per-strand phase (`random_offset`; replaces
  `random_phase` and `preserve_length`); `clump` samples the centre at the
  same arc fraction; guide maps keep guides at least `guide_distance`
  apart (`groom::guide_map`). Clump and frizz read their profile from a
  table and reuse per-worker buffers.
- Fuzz fix: root spacing grids no longer overflow on huge cell indices.
- Strand ops (generate, interpolate, grooming, curl) return an error instead
  of non-finite coordinates when inputs near the float range overflow
  (fuzz, strands target).
- **Drawing hair on a surface** (`meshforge::strands::brush`, command
  `hair_stroke`): the agent-friendly counterpart of Blender's curves
  sculpt brushes. A stroke is a polyline of surface points (`points`, or
  `surface_points` as face + corner weights) with a radius, a falloff and a
  strength; brushes `comb`, `grow_shrink`, `cut`, `pinch`, `puff`,
  `smooth`, `delete`, `add` (new strands shaped from their neighbours) and
  `density` (thin, then fill toward a target density). One undo step,
  deterministic; adding strands is checked against the hair point budget.
- More hair brushes (`hair_stroke`): `snake_hook` (points near the moving
  brush follow it along the path, lengths kept, roots fixed), `slide`
  (roots slide along the surface by the stroke's displacement and snap
  to it; strands keep their shape and turn with the normal) and `select`
  (selection paint: paints a surface vertex group, `paint_group` toward
  `value`, one undo step on the surface). Every brush but `select` takes
  the mask fields `faces`, `tag`, `selected` and `vertex_group`, so a
  painted selection limits later strokes as in Blender (`add` and
  `density` grow new strands only inside the mask). Library:
  `brush::stroke_masked` + `StrokeMask`, `brush::paint_vertex_weights`,
  `Brush::{SnakeHook, Slide}`. Fuzz target `strands` covers them.
- Painted maps: `hair_generate` `length_group` (a vertex group scales
  lengths: long fur on the back, short on the face); a mask on
  `hair_set_attributes` now blends (a strand of strength w moves w of the
  way), so a vertex group is a painted width or melanin map. New schema
  types `number[]` and `surface_point[]` (JSON Schema, GBNF, d.ts).
- **Bake denoise (opt-in)**: `bake_ao`'s `denoise` (0..=8 passes,
  default 0 = off; `AoOptions::denoise`) runs an edge-aware à-trous filter
  over the bake, guided by each texel's surface position and normal and a
  local noise estimate, so creases, contact edges and UV islands stay
  apart. Deterministic for any thread count. Default bakes are unchanged.
  Bench: sweep rows `bake_ao_terrain_1k_dn3_s{4,8,16,32}` and the board
  row `bake_ao_terrain_1k_denoised` (labelled "denoised, matched PSNR vs
  Blender's converged reference", outside the geometric mean; cases take
  `meshforge_params`, merged over `op_params` on our side only).
  `bake_lightmap` takes the same `denoise` (`LightmapBakeOptions::denoise`);
  bench sweep rows `bake_lightmap_room_1k_dn3_s{4,8,16,32}` and board row
  `bake_lightmap_room_1k_denoised`. The filter is not exactly
  energy-preserving: on the bench rows the mean shifts by +0.3% (AO, 8
  samples) and -4.3%, -2.3%, -1.1%, -0.5% (lightmap, 4, 8, 16, 32
  samples); the board prints this bias beside each denoised row. The bench
  board (`compare.py`) counts a row in the mean only when its quality
  verdict is "match" or "within tolerance".
- **Faster bakes**: AO, thickness and lightmap rays run on a 4-wide BVH
  (collapsed from the SAH tree, 4-triangle packets); the SAH BVH build
  scans and gathers in parallel (the same tree); the normal bake borrows a
  single source mesh instead of copying it. Traversal stacks spill to the
  heap instead of skipping nodes on very deep trees. The normal bake traces a linear
  (Morton) 4-wide BVH: much quicker to build over a dense source, 1.36x /
  1.45x faster in total on `bake_normal_terrain_1k` (`_object`).
- **Lightmap bake** (`bake_lightmap` command, `bake::bake_lightmaps`): a
  scene's diffuse lighting (irradiance / π, linear RGB, without albedo:
  Blender's Diffuse bake with Direct + Indirect, Color off) into each
  object's lightmap UV set (uv1 from `uv_lightmap`), one 16-bit PNG per
  object. Sun and point lights in Cycles units, emissive materials,
  material base colours for bounces, next-event estimation plus
  cosine-weighted paths of fixed bounces; deterministic per seed. New
  schema type `light[]`. Bench row `bake_lightmap_room_1k` (generator
  `room`: a 4 x 4 x 3 room open on one side with a box, per-quad lightmap
  tiles on both sides) against Cycles' Diffuse bake, judged against
  Blender's 4096-path reference; sweep in `cases-bake.json`. At most 64
  lights; the ray limit counts size² x samples x (bounces + 1) x (lights +
  1) per object and, like the PNG size and image count, is checked before
  any mesh is built. Objects bake, encode and drop their float image one
  at a time (`bake::bake_lightmaps_each`; `bake_lightmaps`, which keeps
  every image, budgets their sum), and the PNGs are stored only when all
  of them fit the session's image limits, so a refusal stores none. A
  listed object without triangles gets a warning.

- `hair_cards` (always built): hair cards from strands.
  `cards_from_strands` / `cards_from_curves` cluster any strand set (top-down
  2-means tree; levels of detail are cuts of one tree, so coarse cards cover
  exactly the strands of the fine cards they replace) into card strips that
  follow each clump's centreline and spread, with rows where the clump bends,
  atlas UVs (cells by width-to-length class, root at the cell top), outward
  normals and glTF tangents (strand direction = bitangent, for anisotropic
  hair shading). Default: three levels (`strands / 25` cards capped at 2000,
  then a third and a ninth). `hair_cards::silhouette::compare` reports the
  silhouette IoU and coverage of cards against the strands.
- `hair_cards::fur`: fur on any mesh as shells (layers pushed out along
  smooth normals with gravity droop, one tiling fur texture whose alpha is
  hair height, per-layer alpha cutoffs) and fins (one quad per edge, or
  only edges sharper than an angle, with a side-view hair texture);
  `shell_texture` / `fin_texture` make the textures.
  `silhouette::compare_layers` measures any set of alpha-tested layers
  against strands (shells + fins on a ball vs 20,000 strands of the same
  length: IoU 0.94 at 256 px, test `fur_shells_and_fins`).
- `hair_cards` speed: one pass per split (hyperplane assignment with the
  halves' error from running sums), split direction from 2-means on at
  most 256 members seeded by the farthest pair, 6 feature samples, the tree
  grown on a stride of big strand sets with the rest sent down its planes,
  all levels' strips in one parallel pass and fewer samples on coarse
  levels (single-thread instructions per 50k-strand call 1.8 G -> 0.9 G).
  Then: one prepare pass over the strands (points checked, length and
  features together; no table of cumulative lengths), fixed-width feature
  rows, the tree's planes in one flat table walked 8 strands at a time,
  dot products and distances in six partial sums (f32 distances to rank
  members), strands reordered by leaf so every card of every level is one
  contiguous range, per-thread scratch buffers, and quantiles without
  selection. Coarse levels take their shape from 48 strands (was 32);
  silhouette IoU 0.941 / 0.910 / 0.890 (was 0.941 / 0.907 / 0.888).
- Command `hair_cards`: game hair cards from a hair object, one mesh
  object per level of detail (`<name>_lod0` finest) with `uv0`, normals and
  tangents; result `hair_cards` (objects, cards and triangles per level).
  Face budget predicted from the arguments (sum over levels). Schema, docs,
  d.ts, tests and a `hair_cards` fuzz target (library: arbitrary strand
  sets and options, level nesting, determinism, bake and silhouette).
- `hair_cards::bake`: card textures baked from the strands into the
  atlas (each cell from up to 6 of its cards, through each card's own
  frame): alpha coverage, depth above the card, root-tip gradient, per-strand
  id, flow (strand direction in UV space) and base colour with per-strand
  variation (sRGB, colour bled into empty texels); packed as base colour +
  alpha, data (depth, root-tip, id, alpha) and flow maps.
  `silhouette::compare_textured` applies the alpha at a cutoff. Cards now
  keep their width towards the tip (taper limit, and strand tips that end
  near a row count towards its width).
- `hair_cards` `bake`: card textures baked from the strands into three
  session images (`<name>_color` base colour + alpha, `<name>_flow` strand
  flow, `<name>_data` depth / root-tip / id / alpha) and one material on
  every level (colour map, `alpha_mode` mask at `alpha_cutoff` 0.3, double
  sided, the flow as its anisotropy map), so exported cards carry their
  textures. Keys `size`, `color_variation`, `seed`, `alpha_cutoff`.
- Tangents (`attr::TANGENT`) follow edits: removed wherever stored normals
  are dropped and by mirror, turned (with the bitangent sign flipped on a
  mirror) by the transform modifier and with array copies; glTF export
  leaves out a tangent layer that is not all unit vectors with w = +-1.
  Hair cards use the glTF / MikkTSpace bitangent sign (toward decreasing v).
  The baked flow map measures directions in the card's own width and length
  and is encoded along tangent / bitangent; bakes run only the cells cards
  use, and a grid finer than 16 pixels per cell is refused.
- Tangents: the merge modifier drops them when it welds vertices, and glTF
  export makes each tangent orthogonal to the normal it writes
  (Gram-Schmidt; a unit tangent already across its normal is written as
  stored), so recomputed, flat or auto normals can't leave a skewed
  `TANGENT`. A tangent parallel to its normal is replaced, at that vertex
  only, by a direction across the normal; `export_glb` warns with the count
  (`ExportStats::fallback_tangents`).
- Command `hair_fur`: fur on any mesh as shells and fins. Makes `<name>`
  (every shell layer in one mesh, layer `k` on its own material
  `<name>_layer<k>`: `alpha_mode` mask at `(k + 0.5) / layers` over one
  tiling shell texture whose alpha is hair height) and `<name>_fins` (one
  quad per edge, side-view fin texture, double sided); images
  `<name>_shell` and `<name>_fin` are generated (`texture`: `size`,
  `density`, `length_random`, `color`, `seed`). Options `layers`, `length`,
  `gravity`, `uv_scale`, `fins`, `fin_min_angle_deg`. Result `hair_fur`
  (objects, layers, cutoffs, triangles, materials, images); face budget
  predicted from the mesh (layers x triangles + two per triangulated edge).
  Faces that can't be turned into fur geometry are an `op_failed` error
  (no empty objects). Library: `FurShells::mesh` (all layers in one mesh) and
  `layer_of_vertex`. Schema, docs, d.ts, tests; `command_batch` fuzzing
  takes `hair_fur` with a texture of at most 128 px.
- One PNG encoder: `bake` maps (`BakeImage::to_png`, `bake::encode_png`)
  now go through `io::png_encode` (new `encode_depth` for 16-bit, IDAT
  split below the chunk limit, `worst_case_bytes`); bake's own
  fixed-Huffman encoder is gone. The pixels are identical; the files differ
  (Sub row filter and miniz deflate instead of Paeth and fixed Huffman) and
  are usually smaller. Builds without the `png` feature now write bake PNGs
  uncompressed (stored deflate blocks). `encode_png` refuses images wider
  or taller than 65,536 px (bakes are capped at 16,384).
- `KHR_materials_anisotropy` in glTF export and import
  (`io::gltf::Material::{anisotropy_texture, anisotropy_strength,
  anisotropy_rotation}`), and `set_material` `anisotropy_texture`,
  `anisotropy_strength`, `anisotropy_rotation` (`clear_textures`
  `anisotropy`).
- `io::png_encode::encode`: 8-bit grey / RGB / RGBA PNG; deflate-compressed
  with the `png` feature (miniz_oxide, now on by default; one feature shared
  with the PNG decoder `io::png`), stored blocks without it.
- glTF export writes `TANGENT` from a `tangent` (`Vec4`) layer when the mesh
  also has normals and UVs (`attr::TANGENT`).
- Benchmark row `hair_cards_50k` (strands to cards vs Blender's ribbon per
  strand; input `strands_ball`, bench-blender/README.md "Hair").
- `hair_cards` speed: each card loads one word of every member strand
  before walking them (the strands are scattered through the input, so the
  cache misses overlap instead of stalling each walk), and the tree
  computes up to 128 pending splits together (was 32); the tree is freed
  while the strips are built, each level's strips as it is assembled, and
  the level buffers are sized up front. Same output.
- Benchmark rows `hair_cards_bake_50k_ss4` (the strands baked onto the
  finest card level's atlas vs a Cycles EMIT bake, selected to active, of
  the strands as tubes onto the same cards, read from an input GLB that
  `meshforge-bench --write-inputs` writes; Blender supersampled 4x per side
  and box-averaged; quality: the cards textured with each side's coverage
  vs the strands, silhouette IoU at two cutoffs) and its 1x row
  `hair_cards_bake_50k`, both board value `reference` (bracketed, out of
  the geometric mean, no claim: Blender bakes every card sharing an atlas
  cell in turn, not a careful-user setup), and
  `hair_fur_ball` (quality only: `hair_fur`'s shells and fins vs the
  strands Blender's Generate Hair Curves grows; bench-blender/README.md
  "Hair").
- Benchmark row `hair_cards_bake_50k_careful`, the hair-card bake's speed
  claim row: Blender's active object is the cards our bake uses, up to 6
  per atlas cell (new `op_params.blender_cards_per_cell`, written by
  `meshforge-bench --write-inputs`), every strand as a tube, 4x
  supersampled. Setup from a probe of cards per cell, supersample, tube
  sides, cage and strand culling (`op_params.blender_strands`: `all`,
  `members`, `near`) (bench-blender/README.md "Hair-card bake"). Each bake
  row's quality verdict is against its own Blender output on silhouette IoU
  (alpha cutoffs 1/255, 0.3 and 0.5), worded "no worse on silhouette IoU".
  Coverage accuracy is reported, not judged (`compare_opacity`, below),
  beside opaque-card and flat-grey controls. Both sides count the coverage
  map's texels as the bake's output counts. The row is marked
  `"board": "coverage_caveat"`: compare.py brackets it and keeps it out of
  the speed and memory means, since the claim is made separately in the
  README with its caveat; every row with a board kind is now also left out
  of the memory mean.
- `hair_cards::silhouette::compare_opacity` and `silhouette::Opacity`:
  alpha-blended card opacity against the strands' fractional coverage
  (mean absolute error and bias, per pixel and for the mean), over one
  pixel mask shared by every texture compared (strands or card geometry).
  A flat 50 % alpha scores well on it, so it cannot rank bakes by itself.
- **Curvature and thickness bakes** (`bake_curvature`, `bake_thickness`;
  `bake::vertex_mean_curvature`, `bake_vertex_curvature`,
  `bake_thickness`): mean curvature per vertex (cotangent Laplacian, mixed
  Voronoi areas) baked signed (0.5 flat, like Blender's Pointiness),
  convexity or cavity, automatic or given scale; thickness from
  cosine-weighted rays into the surface (mean capped distance). Bench rows
  `bake_curvature_torus_1k` (judged by correlation with the torus's
  analytic mean curvature, against Blender's Pointiness EMIT bake) and
  `bake_thickness_torus_1k` (against an AO-inside EMIT bake, reported).
- **Normal and height bake, high to low** (`bake_normal` command,
  `bake::bake_normal`): normals of detailed source objects onto an object's
  UV set, tangent space (MikkTSpace as glTF and Blender read it, green up;
  the per-texel frame is inverted exactly) or object space, cage
  `extrusion` and `max_distance` like Blender's selected-to-active bake,
  optional footprint samples, misses counted (they keep the object's own
  normal), optional 16-bit height map. New dependency `bevy_mikktspace`
  (Zlib AND (MIT OR Apache-2.0), no dependencies) behind `bake`. Bench rows
  `bake_normal_terrain_1k` (tangent) and `_object` against Cycles' NORMAL
  bake (selected to active), judged by the angle to Blender's normals and,
  in object space, to the analytic surface normal.
- **Ambient-occlusion bake** (`bake_ao` command, `meshforge::bake`, cargo
  feature `bake`, in the defaults and the full wasm): ray-traced AO into an
  object's UV set (cosine-weighted rays on the crate BVH, a scrambled Sobol
  sequence per texel, distance-limited, other objects occlude by default),
  "extend" edge padding, stored as a session PNG (8 or 16 bit) for a
  material's `occlusion_texture` and embedded by `export_glb`. The same seed
  gives the same bytes on every machine and thread count; with `rayon`,
  bands of rows bake in parallel. Working memory (2 GB native, 512 MB on
  32-bit wasm) and the worst-case PNG size are checked before baking. Also
  a dependency-free PNG encoder and masked PSNR/SSIM (`bake::metrics`). Bench rows `bake_ao_terrain_1k` /
  `_2k` against Cycles' AO bake, and `bench-blender/cases-bake.json` (sample
  sweep + converged references) for time at matched PSNR.

- **PBR texture maps and vertex colours.** `set_material` takes
  `base_color_texture`, `metallic_roughness_texture`, `normal_texture`,
  `occlusion_texture` and `emissive_texture` (`{image, uv, offset, scale,
  rotation_deg | rotation (radians, exact), wrap_u, wrap_v, filter, min_filter,
  strength}`, written with
  samplers and `KHR_texture_transform`), `clear_textures`, `emissive`,
  `emissive_strength` (`KHR_materials_emissive_strength`), `alpha_mode`,
  `alpha_cutoff` and `double_sided`. New `load_image` loads PNG, JPEG, WebP
  or KTX2 bytes (kept as they are, never re-encoded) or names an external
  URI; `export_glb` embeds the images its materials use. `import_gltf`
  brings materials in with their texture maps and images, so a round trip
  keeps texture bytes identical (the CLI reads `load_image` / `load_font`
  paths with a bounded read, so devices and pipes cannot exceed the size
  limit); an unreadable image only drops the maps
  that use it (with a warning). New `paint_vertex_colors` paints the
  `color0` corner layer (exported as `COLOR_0`) with a colour or a
  linear / radial gradient, on faces, vertices or the selection. Library:
  `io::gltf::{Image, TextureRef, Sampler, TextureTransform, AlphaMode,
  MaterialSet, read_material_set}`, `ExportOptions::images`, new
  `Material` fields, `io::image::sniff`, `ops::paint_vertex_colors`.
- **`asset` kinds `tree` and `rock`, seeded:** a low-poly tree (`shape`
  round: a trunk, branches and `crowns` leaf clusters; `cone`: a pine of
  `crowns` stacked cones) and a rock or rock pile (`pieces`), varied by
  `seed` (the same seed always builds the same mesh on a given platform,
  filling the same size with the same parts). Materials `bark`, `leaves`, `stone`.
- **`asset` kinds: `stool`, `fence`, `lamp_post`, `staircase`, `bridge`,
  `potion_bottle`, `sword`, `axe`, `shield`** (14 kinds in all), with the
  same rules as the first five (fills `size`, stands on y = 0, separate
  closed parts with no shared vertices, metre UVs, materials reused by
  name, a tag per part, deterministic, budget-checked). New fields:
  `panels`, `pickets` (fence), `fill` (potion bottle), `double` (axe),
  `legs`, `rungs` (stool), `steps` (staircase), `rails` (staircase,
  bridge), `arch` (bridge); `shape` takes `heater` (shield) besides `rect`
  and `round` (table, stool, shield). New materials: `lamp_light` and
  `potion` (emissive), `bottle_glass` (alpha 0.35), `cork`, `leather`.
  A brief reply keeps each `asset` line with its `new_tags` (the part
  tags the next edit selects by).
  Kernel: `AssetKind`'s new variants, `AssetShape` (replaces the
  unreleased `TableShape`), `AssetMaterial::emissive`.
- **Scene `query` reports `tags`:** `{"op":"query","objects":"*","include":["counts","tags"]}`
  gives every object's face tags and their face counts in its row (the
  same map as the one-object `tags`), so one call checks the parts of
  every asset in a scene.
- **`asset` command:** a whole game prop in one call, from a few validated
  parameters with defaults: `chair` (seat height, backrest, arms),
  `table` (rect / round, apron), `barrel` (hoops, bulge), `crate`
  (braces) and `house` (floors, gable / hip / flat roof, door, windows,
  chimney). It fills `size`, stands on y = 0 at `center`, turns by
  `rotate_deg`; it is made of separate closed parts (no shared vertices,
  so they stay separate when welded by position), with UVs in metres and
  materials (an existing session material of the same name is reused),
  and every part's faces carry a tag (`seat`, `legs`, `roof`, ...; never a
  built-in tag name, so `mirror` and edits keep them) for
  follow-up edits. Round parts default to 32 segments (smooth enough for a
  prop, and what most "round" rules ask for). Deterministic; budget-checked; fuzz target `asset`.
  Kernel: `ops::asset`.

- `io::stl::export_stl_to(meshes, z_up, writer)` streams a binary STL to any
  `Write` (the CLI writes `.stl` this way); `stl_triangles` /
  `stl_triangles_checked` count the records first; `import_stl_owned(Vec<u8>)`
  frees the file bytes before the mesh is built.
- `StlError::InvalidMesh` (a face with fewer than 3 corners, or a record count
  that does not match the header). Code that matches every `StlError` variant
  needs a new arm.
- Blender board: peak memory per op on both sides (fresh process per op,
  allocator and kernel peak reset first) and footprint rows (installed size,
  download, idle and small-job RSS); helix and text now compare like with like.

### Performance

- Faster `corner_normals` with `rayon` on more than one thread (`Smooth`, `Auto`; also `export_glb`'s default `auto` normals), same output bits: each edge's smooth/hard test is made once, each fan is walked once (from a chain's start, where the incoming edge is hard or open, or a closed ring's vertex) and its weights summed in half-edge order, and each half-edge direction is normalised once (a corner's second edge is the exact reverse of its previous one), fans in parallel. Linear in the corners, also at high-valence poles. Single-threaded and wasm builds (no `rayon`, or one thread) keep the old whole-mesh union-find, its speed and its memory. Tests: the parallel version bit for bit against the union-find on closed, open, creased, bow-tie, pinched (two closed rings at one vertex), n-gon, solidified and 3,000-segment pole meshes at seven angles; a timing guard (one thread, alternating) on a 20,000-segment pole and a 400x400 grid.
- Solidify faster with the same output: it hands the builder its edge pairing and, when every edge is paired (rims on, or a closed input), numbers the half-edges directly; inputs the builder would cut or split take the old path. Same mesh bit for bit (test on fixed and random meshes; the four cloth look outputs hash the same before and after this part). On the cloth look meshes, the solidify step ran 2.1x-2.8x faster (local, shared box, alternating rounds); rows in bench-blender/README.md "Cloth look".
- `extrude_faces` touches less memory: it grows the mesh arrays at most once
  per call, by the larger of what it adds and 1/8 of their length (amortised,
  so repeated small extrudes on one mesh rarely reallocate), instead of
  doubling them, and keeps its lookups to the region (a sorted border table
  and region-ordered face normals instead of one slot per half-edge and per
  face). Output unchanged. Op memory on the 263k-vertex benchmark grid
  (boat.dev xlarge): 10.2 MiB before; with glibc's defaults 5.5 MiB; under the
  shipped CLI's allocator setting (below) 21.6 MiB, because the grown
  half-edge array is copied inside the heap instead of remapped (Blender:
  78 MiB).
- CLI (native Linux/glibc builds): keeps freed heap pages for reuse
  (`mallopt`: trim threshold 64 MiB, heap blocks up to 32 MiB, heap grown
  64 MiB at a time), as Blender's jemalloc does. Short ops no longer fault
  their arrays in again on every call: across the benchmark 0.88x of the
  time (geomean), e.g. array_linear 0.46 -> 0.15 ms, helix_spring 0.32 ->
  0.21 ms, subdivide_cc_sphere64_l2 0.72 -> 0.34 ms on one boat.dev VM.
  Idle and small-job memory are unchanged; a long session keeps more resident
  (167-188 vs about 100-115 MiB for a 61-op session).
  `MESHFORGE_MALLOC_RETAIN=0` keeps glibc's defaults. macOS, Windows, wasm and
  the library crate are unchanged. meshforge-bench uses the same setting (the
  same source file), so the benchmark measures what the CLI ships.
- New release-check step `session-rss`: a 61-op CLI session must end under
  224 MiB resident (`scripts/session-rss.sh`; `MESHFORGE_REPORT_RSS=1` makes
  the CLI print its resident and peak memory at exit).
- meshforge-bench: `hostprobe` prints a host's page-fault, thread wake-up and
  parallel-fill costs (to tell host effects from code effects).
- `array`: repeats the finished copy 0 instead of rebuilding a soup of all
  copies, and merges only vertices that can meet. Byte-identical.
- `import_stl`: fused parse + weld with an open-addressing table (parallel
  with rayon, same numbering); the shared half-edge builder has a fast path
  for clean soups. Byte-identical.
- `export_stl`: streams, peak memory 18 -> about 1 MiB on the 261k-triangle
  bench file. Byte-identical.
- Decimate with the guard: collapse loop on a pool thread, contiguous
  neighbour lists, parallel BVH build (identical tree), lazy validity, plan
  reuse. Byte-identical (hashes pinned in tests/decimate_determinism.rs).
- UV unwrap: lookup tables, packed heap keys, parallel setup and chart
  building; chart scratch freed after the unwrap.
- wasm builds drop the name and producers sections (about half the size:
  3.1 MB raw, 1.0 MB gzip); the CLI binary is stripped.

- `helix_tube` builds every tube (open and capped, either way round)
  straight from its grid: no face soup, no general builder, only O(ring)
  scratch beyond the mesh. Output is byte-identical (360 helix cases plus
  edge cases and mirrored tubes checked against the general builder).
  Local A/B (relative only, loaded box): open `helix_spring` about 3x
  faster, capped about 2.3x; op peak memory about 4.9 to 2.5 MiB (open)
  and 3.7 to 2.5 MiB (capped), which is the finished mesh itself.

### Fixed

- `io::gltf::write_primitive`: a morph target that moves every vertex no longer claims 0 inside its POSITION accessor's min/max (glTF validators reported ACCESSOR_MIN_MISMATCH / MAX_MISMATCH); 0 is included only when the sparse list leaves some vertex out.
- Benchmark `hair_cards_bake` rows (Blender side): the strand tubes were
  built Y-up while the glTF importer turns the cards Z-up, so every card sat
  rotated 90 degrees about X away from its strands; Blender's numbers on
  these rows before the fix were wrong. The tubes are now built in
  Blender's space, with an untimed check that fails the case unless the
  median distance from a card vertex to the nearest strand point is under
  a quarter of the cage and a quarter of the same distance with the swap
  undone.

- Boolean: a union whose operands meet through a loop narrower than the
  clean-up tolerance (a corner of one solid barely piercing the other, so
  the intersection curve is a needle) no longer keeps a zero-length edge.
  Collapsing the loop's last short edge would pinch it, so the clean-up
  now cuts the neck: the two sides close up separately and the result is
  two closed shells that touch. Found by the `random_transforms` property
  test; other inputs give the same output as before.
- Boolean clean-up after a neck cut: the short edges still left are tried
  again as ordinary collapses (a cut can make them legal, including edges
  whose faces moved to the cut's vertex copy), and a neck is only cut while
  its edge is still within the tolerance. Lattice-snapped cases that keep a
  zero-length edge or zero-area face drop from about 45 to about 16 in
  20000.

- Hair (review fixes): `hair_curl` is checked against the hair point
  budgets before any work (it subdivides, so it counts its object's points
  after the curl against the 32 Mi per object and the 64 Mi session total)
  and refuses a `subdivision` that would give a strand more than 1024
  points (`invalid_argument`, field `subdivision`). Hair budget errors say
  "strand points", not faces. Frizz's per-point random key no longer
  overlaps between strands with many points (frizz output changes for the
  same seed). Thinning by a tiny `min_distance` (generate) or a huge
  `density` (density brush) no longer goes quadratic: spacings under 1e-6
  of the roots' extent skip thinning. `hair_trim` respaces each strand in
  linear time. Mesh commands also refuse a hair object passed as
  `against`, `on` or a nested object name. Adding strands to a set with
  mixed point counts is budgeted with its longest strand.
- `decimate`: a polygon whose triangulation put a third triangle on an edge
  (a diagonal that is already an edge of the mesh, e.g. a polygon with two
  corners at the same position) made the rebuild cut the mesh there, before
  any collapse: a closed input came back with holes, or a shell split in
  two. Such polygons are now split another way (a fan from another
  corner). Valid meshes are unaffected; no output changes otherwise.
  Found by the `decimate` fuzz target.
- `decimate` (Hausdorff guard), `weights` BVH closest-point queries: a
  triangle with a zero-length edge gave 0/0 (a NaN point) in that edge's
  region, so an eroding shell next to zero-area triangles was charged an
  infinite error (`DecimateResult::max_error` = inf). Zero-length edges now
  fall through to the other regions, and the guard measures a zero-area
  triangle by its edges. Only results that were NaN change.
- `auto_weights_with`: a mesh or skeleton more than about 1.8e19 from the
  other overflowed squared distances in `f32`, so no vertex was bound and
  every row was left empty (a debug assertion; in release the rows were
  filled from joint 0, deforming or not). Coordinates beyond
  `weights::MAX_COORDINATE` (1e9) are now an error
  (`WeightsError::PositionTooLarge` / `JointTooLarge`; command `auto_weights`:
  `invalid_argument` on `positions`), rows the reach cap cannot fill take
  their nearest deforming bone, and the nearest-bone fallback starts from
  the first deforming bone instead of joint 0. Found by the `command_batch`
  fuzz target.
- Commands: lengths, offsets, scales and positions far out of range made
  non-finite geometry or a panic (a `create_primitive` grid of `size_y`
  2.9e38 panicked in `Mesh::grid`; one of 1e22, rotated and displaced,
  came back all NaN). Sizes, radii, distances, offsets, scales, positions
  and the noise frequency, lacunarity and gain of `displace` must now be
  within ±1e9 (`meshforge::MAX_COORDINATE`); larger ones are an
  `invalid_argument` naming the field, with a hint. A command whose result
  would put any coordinate of an object (mesh or evaluated modifier stack)
  outside ±1e9 or make one NaN now fails with `invalid_argument`, field
  `result`, and changes nothing (only live vertices are checked; the redo
  stack and, in a batch, the commands before it are kept, as for any
  failed command). See "Coordinate limit" in
  docs/command-api.md. Found by the `command_batch` fuzz target.

## [0.4.0] - 2026-12-04

### Performance

- Faster 0.3.0 shape ops, with byte-identical output (same vertex, face and
  half-edge order and the same attributes; 94 cases checked against the
  previous build, plus equivalence proptests). Median of 14 paired
  before/after runs, `meshforge-bench --threads 4`, boat.dev xlarge
  (16 vCPU, shared hardware; job ab-5 at 88f2b7c against 9204e21):
  `array_linear` 3.7x, `array_radial` 2.2x, `array_linear_merge` 1.5x,
  `revolve_vase` 3.4x, `helix_spring` 2.0x, `text_ttf` 2.1x,
  `sweep_pipe_knot` 1.7x. Other bench cases are unchanged (0.94x-1.06x,
  within noise).
  - array builds one copy and repeats its half-edges with shifted ids
    instead of rebuilding every copy;
  - revolve, sweep, helix and text build from flat corner buffers (no
    `Vec` per face) and compute ring sin/cos once; revolve's corner
    normals are only computed when they are kept;
  - mesh builder: one walk per closed vertex fan;
  - merge by distance: 5 sorted neighbour walks instead of 13;
  - text: strip index for side windings (capped at 8 entries per piece),
    grid for the ear test.
- `text_ttf` a further 1.90x on top of that, byte-identical output
  (content hashes of 256 text builds equal: TrueType and built-in font,
  curve segments 1-64, bevels, per-glyph). Median of 20 paired
  before/after runs, `meshforge-bench --threads 4`, boat.dev xlarge
  (16 vCPU, shared hardware; job ab-final, perf-text 5f36503 against
  addf182): 1.71 ms -> 0.90 ms.
  - simple contours that do not touch (the usual glyph) skip the
    per-piece winding casts and chaining;
  - a failed ear test is remembered while its neighbours and the blocking
    point stay; the ear-test grid drops cut points;
  - the split sweep filters pairs by y range and side; cap assembly
    computes each ring's points and UVs once.

### Changed (breaking)

- `auto_weights` (JSON and `AutoWeightsOptions::default()`): each joint's
  weight now stays near its bone. It fades out along the surface within
  one limb radius of the joint's own region, and a joint gives no weight
  where its bone cannot be seen through the body (`AutoWeightsOptions::locality`,
  design §21). The hip crease, clavicle sternum and face passes, tuned to
  MakeHuman's weights, are off by default. The old default is
  `AutoWeightsOptions::hlab()` / `"profile":"hlab"` (byte-identical);
  `correctives_runtime` builds on it. On the demo mannequin the torso below
  the armpit no longer moves when the arms rise; on the CC0 bodies the
  longest joint reach, knee and elbow volume loss and wrist candy-wrapper
  are at or below Blender's, except the mannequin's wrist twist (no twist
  joint; 3-5 points more volume loss than Blender, less than before).
  Transitions are sharper: the largest weight gradient on the CC0 full
  body rose from 222 to 467 (per metre over the bone length). The default
  weights hashes moved.

- `revolve` without `closed`: a profile whose last point repeats its first
  (an outline drawn back to its start) no longer fails. The repeat is
  dropped with a warning; off the axis the profile is read as closed, on
  the axis (r = 0) it stays open, axis to axis. `"closed": false` still
  fails as before.
- `{"op":"query"}` without `object` returns the scene table (below; one
  row per object with `bbox` and `closed`) instead of the objects and
  skeletons listing; `"include":["objects"]` still gives the listing.
- Brief `query` replies are leaner: `counts` keeps `vertices`, `faces`,
  `triangles`, `shells` and `boundary_loops` (no `edges`; `vertex_slots`
  and `face_slots` only when deleted ids leave holes; `evaluated` without
  `edges`), and `bbox` is left out when the same reply's `objects` summary
  carries that object's box. `"reply":"full"` / `--full` keep everything.
- CLI: `meshforge ops OP1 OP2 ...` (several ops) prints signatures by
  default (one line of fields per op plus an example; `ops pipe sweep` is
  about 0.8 KB, was 8 KB); `--long` gives the full entries
  (`{"commands":[...]}`). One op still prints its full entry.
- `ops::BevelResult` is `#[non_exhaustive]` (build it with
  `..Default::default()` or read it only); it gains `clamped_edges` and
  `clamp_varies`.
- `create_text` `size` and `depth` must be in 0.0001..=10000 (was any
  value > 0): a subnormal size gave the object infinite UVs.
- Bevel `width` is limited to 0..=1000000 (`ops::MAX_BEVEL_WIDTH`) in
  `ops::bevel_edges` / `bevel_vertices`, the `bevel` command and the bevel
  modifier: widths near `f32::MAX` produced NaN or infinite positions and
  UVs. `BevelError::BadWidth` covers the new range.

### Added
- `validate` / `query` `validate`: `touching_vertices` (a warning, with up
  to 16 `touching_vertex_pairs`; counted up to 10000, then
  `touching_vertices_capped`): vertices of one surface at the same spot
  without a shared edge, where the surface pinches onto itself. A union of
  parts that only touch along a face can leave this (goal 5's treasure
  chest lid); tools that weld by distance count non-manifold edges there.
  The CLI's `validate` lists it with a fix.
- `join` warns when some parts have a material and others none, naming the
  unpainted parts (they stay grey) and pointing at `set_material`.
- `preview --style beauty` blends see-through materials (alpha < 1) over
  what is behind them, back to front after the opaque faces; the debug
  style keeps drawing them opaque, so back-face checks are unchanged.
- `rename_object` (`{"op":"rename_object","object":"a","name":"b"}`):
  undoable, `object_exists` if the name is taken (the hint suggests a free
  name).
- `preview --style beauty` (and `apply --preview OUT.png --style
  beauty`): a presentation render without the back-face hatch or depth cue,
  key + fill + hemisphere lighting, 2x2 anti-aliasing; the JSON reply has the
  same fields plus `"style"`. `debug` stays the default.
- A primitive kind used as an op (`{"op":"torus"}`, `meshforge ops torus`)
  gets a hint to use `create_primitive` with that `kind`.
- `loft` section errors name the section and field (`field:
  "sections[0].offset"`) and the hint shows a correct section.
- `pose` op: joint rotations (Euler degrees, X then Y then Z, in the
  joint's bind frame) stored on a skinned object, non-destructively; the
  preview and the runtime's buffers show the posed mesh (linear blend
  skinning, native and wasm bit-identical). `"skeleton"` poses every object
  bound to a skeleton in one undo step; `merge`, `reset`, `degrees`.
  `query` (`bbox`) adds `pose` with the posed box, volume and `closed`;
  `bbox` itself and the brief `objects` summary stay the bind pose (the
  summary adds `"posed":true`).
- `export_glb` `"pose_clip":true` writes the pose as a one-key animation
  clip named `pose`; `export_stl` `"posed":true` writes the posed mesh.
- `meshforge preview`: `--pose JSON` (this preview only), `--skeleton`
  (joints and bones over the mesh) and `--weights JOINT` (faces coloured by
  that joint's weight).
- `auto_weights` / `transfer_weights` onto another skeleton clear an
  object's pose with a warning; `join` keeps a pose all parts share.

- `query` scene table: `"objects":"*"` (or a list of names, or no
  `object`) returns `query.scene`, one row per object with what `include`
  asks for (`bbox` as `[min, max]`, `counts` as `tris` / `shells`,
  `volume`, `area`, `closed`, `validate` as `valid`; default `bbox` and
  `closed`), so one call checks a whole build. Brief replies keep the
  first 32 rows. Schema type `string | string[]`.
- Fitting in the command API (native and wasm, no new dependencies):
  `shrinkwrap` (move an object's vertices, or those `select` picks, onto
  another object's surface plus an `offset` along its smooth normal;
  `mode` `nearest` | `project`; `smooth` relaxation passes; topology kept;
  replies `fit` {moved, max_displacement, flipped, flipped_faces, missed}),
  `snap_to_surface` (place a whole part: its `anchor` `min_y` | `center` |
  `origin` | [x,y,z] lands on the closest surface point, `align_normal`
  turns its `axis` onto the normal; replies `snap`) and
  `check_poke_through` (read-only: garment vertices inside a closed body
  or within `clearance`, deepest samples first, plus garment/body
  triangle pairs that cross, with spread crossing points; replies
  `poke_through` {clean, inside, max_depth, samples, crossings,
  crossing_points}). Library: `ops::fit` (`FitTarget`, `shrinkwrap`,
  `poke_through`). Pinned native = wasm position hash for a fit case.
- Placement and a contact lint in the command API (native and wasm, no new
  dependencies): `place` drops an object (and `with` riders) along a
  `direction` (default down) onto `on` (one object or several): `contact`
  `full` (default) rests its base on the lowest surface under the whole
  footprint, so no corner floats (exact on triangle meshes), `first` on the
  first touch (spans); `sink`, `at` [x,z], `align_normal`; replies
  `placement` {on, moved, gap_closed, sink, contact_points, embed_max,
  missed, rotation_deg}. `align` lines up box sides or centres along an
  axis (`mode`, `target_mode`, `offset`). `check_contacts` (read-only)
  classifies near pairs as contact / intersecting / gap, lists objects not
  linked to the ground (`ground` object or y = 0) as `floating` with the
  gap, what is below and a `fix` command, and with `require`
  `{"floating":0}` fails with the new error code `check_failed`
  (`failures` [{object, problem, detail, fix}]). Contact pairs report
  `support` (points within the tolerance) and `spread`; `require`
  `min_support` makes point and sliver contacts not hold a part up.
  Containment needs a closed container (an open one warns). `place`
  warns on a negative `sink` and when the ground under a `full` footprint
  rises more than half the part's height (suggesting `contact` `first`).
  Brief replies drop the pair list. Schema type `number[2]`; `meshforge ops` groups them under
  `place`. Pinned native = wasm position hash for a place case.
- `testdata/synth/mannequin.obj`: a CC0 stock mannequin (one closed
  surface, neutral, under 10k triangles) for outfit tests, rebuilt by
  `scripts/gen-mannequin.sh` from the meshforge batch
  `testdata/synth/mannequin.json`.

- A selector key put next to `"op"` (`{"op":"select","faces_facing":[0,1,0]}`)
  fails as before, and the hint now shows the command with it moved
  inside `"select"`.
- `bevel` of edges replies `edges`: how many edges the target matched and
  bevelled, in brief replies too (a brief bevel line is no longer dropped
  as an echo), so a selector that caught more than meant shows.
- Fuzz targets `command_batch`, `revolve_loft`, `text`, `boolean`,
  `bevel_inset_extrude`, `decimate`, `uv_unwrap` and
  `export_import_roundtrip`, each checking invariants (valid half-edge
  mesh, no NaN, face budgets, round trips), plus `fuzz/examples/seeds.rs`
  (seed corpora and a command dictionary from the docs) and
  `fuzz/soak.sh` (all targets in parallel, triage, coverage).
- `tests/fuzz_regressions.rs`: regression tests from the minimised fuzz
  inputs.

### Changed

- `preview` of a `.glb`/`.gltf`/`.obj` whose objects all carry normals
  draws the file's own normals (`"shading":"keep"`) unless `--shading` is
  given, so a flat-shaded export previews faceted. NaN or zero-length
  stored normals are not kept (`auto` instead).
- `validate` (CLI and `query`): a closed surface that pinches onto itself
  now shows up as a `touching_vertices` warning. `valid` and the exit code
  stay as they were.
- `uv_unwrap`: a margin of `1 / (1 + sqrt(charts))` or more, which this
  packer cannot keep between that many charts, is lowered before packing.
- `uv_unwrap`: the margin warning is now `margin M is too wide for N charts
  (this packer cannot keep a margin of X or more between N charts); packed
  with margin K instead. A margin of K works; or make fewer charts` (was
  `too many charts for the requested margin; margin reduced`); K is floored
  to 4 decimals.

### Fixed

- `auto_weights` over several objects: a separate part that encloses a
  joint lying on a large part's surface (a hand whose wrist joint sits on
  the sleeve's end cap) now counts as body and gets its own joint's
  weights. Before, the large part's winding number at the joint decided,
  which is unstable there, so a mirror-built figure in one call could give
  one hand (or both) no hand weight; per-part calls were unaffected.

- Preview page (`index.html`/`app.js`) and the Block Builder example: faces
  seen from below rendered near-black (a near-black hemisphere ground colour
  and one light from above), and metals were black (no environment). They
  are now lit from every side: a `RoomEnvironment` environment map (preview
  page), a light neutral hemisphere ground colour, a key light and a fill
  from below and behind. New headless check
  `web/runtime/test/lighting-headless.mjs` (gate and release-check): a cube
  and a metal sphere from 14 directions, no face below luminance 0.15.
- `preview`: closed, correctly wound meshes no longer show magenta specks
  along their outlines or where parts touch (a back face won the exact
  depth tie on its own silhouette edge; the front face wins now).
- `preview`: the rasteriser left 1-pixel cracks on some shared triangle
  edges (a quad's diagonal), letting a back face or the background show
  through; shared edges are now watertight, each pixel drawn once.
- `preview`: steep but continuous faces (a seat at 128 px, a roof slope
  seen nearly edge-on) were painted black by the depth-cue outline; it now
  outlines only real depth jumps.
- Bevel overlap clamping is per cluster of edges that can meet, not one
  scale for the whole bevel: a tight spot (e.g. the tiny facets of a
  drilled hole's rim caught by an `edges: between` selector) no longer
  shrinks an unrelated long edge (agent bench ms_bracket: a 4 mm round on
  an 80 mm edge was clamped to 3.5%). Each strip keeps one width; edges
  joined through narrow faces still shrink together. The warning says
  `width clamped to X% on N of the M bevelled edges ...; the other K keep
  the full width` when some edges were not clamped, and `clamped to as
  little as X%` when clusters got different scales; the bevel modifier
  uses the same text.
- `uv_unwrap`: wide margins with many charts no longer make packing slow
  (152 one-face charts at margin 0.15: 9.9 s, at 0.2: 334 s; now under
  20 ms). The raster gets coarser when the margin spans more than 128
  texels, and a margin the packer cannot keep is retried narrower instead
  of falling back to a near-empty atlas (152 charts asked for 0.15: fill
  0.4 % before, 15 % now). Layouts at ordinary margins are unchanged.
- Bevelling through a vertex where two bevelled edges are nearly parallel
  or nearly anti-parallel, with runs of 3+ kept edges between them (two
  opposite edges at the apex of a steep cone; a meridian loop through the
  pole of a fine UV sphere), no longer opens a hole at that vertex.
- `load_font` / `TtfFont::parse` refuse a font whose collection header or
  `cmap` subtable (formats 10, 12, 13, 14) lists more entries than the data
  holds, and skip kerning when an Apple `kern` table's subtable lengths run
  past it. ttf-parser 0.25.1 (the latest) sized those arrays before
  bounds-checking and tripped a debug assertion in debug builds of crates
  that depend on meshforge.

### Changed

- `sweep`: about 2.2x faster (direct half-edge build of the sweep's quad
  grid instead of the general polygon builder), output byte-identical.
  `sweep_pipe_knot` (1024-point knot, 48-point tube) 3.24 -> 1.45 ms,
  median of 20 paired runs 2.21x (2.26x with all cases in one process),
  against perf-newops a06a799 on one boat.dev xlarge (16 vCPU), run
  bx_4ub7t86j; extrude, subdivide, boolean, helix, text and array
  unchanged (0.99-1.03x).

### Performance

- `helix_tube` (capped) builds its half-edges straight from the tube's
  known edge pairing instead of the general polygon-soup builder; the
  mesh is byte-identical. bench `helix_spring`: about 1.95x faster than
  main d37b09c (1.144 -> 0.583 ms, median of 20 paired base/head runs, 4
  threads, one boat.dev xlarge of 16 CPUs, load 0.96 at start and 1.29 at
  end, head 1594b16). extrude, subdivide, boolean, text and array
  run in the same process were unchanged within noise (0.93x-1.03x).

### Fixed

- `helix_tube` with huge but finite parameters whose vertices overflow
  f32 returns a `radius` error instead of panicking. The outward check of
  helix tubes and screw threads sums the signed volume in f64 about the
  shell's first vertex, so shells far from the origin keep their sign.

## [0.3.1] - 2026-12-04

Fewer tokens per agent call, and rigging as JSON commands: compact `ops`
listings, shorter brief replies (rounded floats, only the objects a call
changed, no echo lines), slimmer errors, `create_skeleton` /
`auto_weights` / `transfer_weights` in the command API, cube `size`
`[x, y, z]` and `query` volume / area / closed. Brief replies changed
shape: see "Changed (breaking)". Release notes:
[docs/releases/0.3.1.md](docs/releases/0.3.1.md).

### Changed (breaking)

- Brief replies round floats: 5 significant digits on a line, 7 in a
  `query` payload; boxes (`bbox`, `min` / `max`) are rounded outwards to
  the digits of their own extent, so a small part far from the origin
  keeps its size; a value is written as an integer only when it is whole;
  a component of a named vector (`position`, `normal`, `centroid`,
  `center`, `size`, `min`, `max`, `bbox`, `points`) under 1e-6 reads 0.
  Full results keep every digit.
- The brief `objects` summary lists only objects the call changed (mesh
  or modifiers, so a rotation in place counts): a `query`, `select` or
  `tag` leaves an object out, and with nothing changed there is no
  `objects`. An object made and deleted in the same call is listed as
  deleted only when a command gave it its `"name"`.
- A failed brief batch says `"rolled_back": false`: the commands before
  the failing one stay applied in a `Session` (Rust, JS); `undo` reverts
  them. The CLI saves nothing on failure, so its failed batch replies
  only `failed_index`, a `note` and the `error` (no lines, `applied` or
  `objects`; `--full` keeps them).
- Parse errors say each thing once: the message names the field and the
  values it takes (`include: unknown variant `x` (expected one of counts,
  bbox, ...)`); the hint is the fix ("did you mean ...?" and an example)
  and lists the valid ops only when the op name itself is unknown. The
  CLI and browser runtime leave out `detail` (the parser's text, which the
  message carries) and an `expected` that is a `one of ...` list.
  Unknown enum values now set `field` (`include`, `select.edges`).
- Brief replies (all front ends) drop lines that only echo the request: a
  batch keeps a line only when it has news (warnings, a payload such as
  `query`, a `select` count, `closed: false`, `assigned_faces: 0`); the
  reply's new `applied` counts the commands that ran and each kept line
  carries its `index`. Lines with only `new`, `deleted`, `material`,
  `assigned_faces`, `closed: true`, `new_tags` or (outside `select`)
  `selected` are left out; `renumbered` keeps a line (old ids are void), as
  do `new` / `deleted` names the `objects` summary cuts; `"reply":"full"`
  results are never left out.
- `transform` without `target`, `faces` or `vertices` on an object with
  nothing selected moves the whole object and warns (it was an
  `empty_selection` error); an explicit `"target":"selection"` still fails.
- Brief replies no longer carry the undo depth (`undo`; `redo` stays when
  non-zero). Full results keep `history`.
- CLI: a single command replies brief by default too (its one short line
  plus the `objects` summary; payloads such as `query`, `export_glb`'s
  `glb_path` and `undo`'s `reverted` stay). `--full` or the command's
  `"reply":"full"` gives the old full reply; `--brief` is now the default.
  A single `query` is brief too: its lists (ids, selection, ...) are capped
  at 32 entries with a `brief_truncated` marker; `--full` for everything.
  The Rust and JS `Session` APIs keep full replies by default.
- CLI: brief replies leave out the `--session` path, errors included;
  `--full` keeps it.
- CLI: plain `meshforge ops` prints a grouped index of op names (about
  0.9 KB) instead of the whole schema (95 KB of JSON, 23 KB as text); the
  old listing is `meshforge ops --all` (`--all --text` for the text form).
  `meshforge ops --json` is the index too.

### Added

- `query` `include` accepts `closed` (only `closed`) and `valid` (the same
  as `validate`).
- Rigging in the command API (native and wasm): `create_skeleton` (joints
  `{name, parent?, head, tail?}`, a `<name>_end` tip at each leaf tail),
  `auto_weights` (bone heat for objects solved together, against a session
  skeleton, e.g. from `import_gltf` of a rigged .glb, or inline `joints`;
  `profile`, `shoulder_style`) and `transfer_weights` (`from` a skinned object,
  `exclude_joints`). Replies carry `skin` counts (`weighted`, `unweighted`,
  `max_influences`, `joints_used`) and, in full replies, per-joint and
  per-object detail; `export_glb` writes the skin. New schema type `joint[]`.
  Work is capped (live vertices x deforming joints, `budget_exceeded` with
  `"limit_kind":"weights"`) and skeletons at 1024 joints.
- CLI: `meshforge ops OP1 OP2 ...` shows several ops at once (JSON
  `{"commands":[...]}`); `--sig` prints signatures, one line of fields,
  types and defaults per op plus an example (`ops create_primitive
  transform boolean --sig --text` is about 1 KB); op aliases (`lathe`,
  `tube`) resolve. `--format json-schema|gbnf`, `ops_schema()` and the d.ts
  are unchanged except for the new fields below (cube `size` as `[x, y, z]`,
  `query` `include` `volume` / `area`).
- SKILL.md and AGENTS.md: a "Common ops" block with the exact fields and
  defaults of create_primitive (every kind), transform, boolean,
  delete_object, duplicate, set_material, array, revolve, select, extrude,
  inset, bevel, query, export_glb, auto_weights and transfer_weights, so a
  typical prop needs no lookup.
  SKILL.md's crate example gave way to it; a CLI test checks every inline
  example and `field?` name against the schema.
- `create_primitive` cube: `size` also takes `[x, y, z]` for a box of that
  extent (a number is unchanged, bit for bit).
- `query` `include` `volume` (synonym `area`): `area`, `closed` (no
  boundary loops) and, when closed, `volume` (signed; shells summed) of
  what export writes.
- Blender comparison: quality rows for the 0.3.0 ops (`revolve`, `loft`,
  `sweep`, `helix`, `create_text`, `array`, STL) in `bench-blender/` and
  `meshforge-bench` (repository only; not part of the crates).

### Fixed

- `create_text` with a `bevel` narrower than the font grid no longer makes
  vertical faces tagged `bevel`: a bevel under one grid unit is left out
  and a narrow one gets fewer rings, each with a warning (`bevel_dropped`,
  `bevel_segments_used` on the Rust `TextBuild`).

### Changed

- Workspace version 0.3.1 (crates, npm package and runtime folder).

## [0.3.0] - 2026-12-03

The agent-surface release: tags and named selectors, patterns, profile
solids (sweep, revolve, loft), 3D text, brief replies, checkpoints and a
machine-readable schema. Release notes: [docs/releases/0.3.0.md](docs/releases/0.3.0.md).

### Changed (breaking)

- CLI: batches reply brief by default; pass --full for the old shape. Brief
  replies are one short line per command plus a final per-object summary
  (`shells`, `boundary_loops`, `tris`, `bbox`); see "Brief replies" in
  docs/command-api.md.
- Rust API: `Session::objects()` returns `&[Arc<SessionObject>]` (objects are
  shared copy-on-write so checkpoints and undo copy only what changed).
- `bevel`'s `select` is an edge selector: Rust `EdgeSelect` changed from a
  struct (`sharper_than_deg: Option<f32>`, `all: Option<bool>`) to an enum
  (`SharperThan`, `All`, `Border`, `Between`, `Vertical`, `Horizontal`,
  `Boundary`), and the TypeScript type of `BevelCommand.select` is the union
  `EdgeSelector` (also `loop_cut`'s `select` and `uv_unwrap`'s
  `seams_select`). JSON that worked in 0.2.0 (`{"sharper_than_deg":30}`,
  `{"all":true}`) still works; a selector with none or two of the keys, or
  `"all":false`, now fails with `parse` (was `invalid_argument`), field
  `select`.

### Added

- **Face tags and named selectors**: built-in semantic tags on every
  generated face (`top`, `front`, `side`, `cap`, ...), user tags with the
  `tag` / `untag` commands, the `{"tag":...}` selector, and edge selectors
  `border` (with `of`), `between`, `vertical`, `horizontal`, `boundary` and
  `sharper_than_deg` for `bevel`, `loop_cut` and `uv_unwrap` seams. Mirror
  swaps left/right tags.
- `array` grids (`count2` / `offset2`, `count3` / `offset3`) and upright
  radial arrays (`rotate_copies: false`), as a command and a modifier.
- `helix` (a tube or a path) and `thread` (a closed, manifold threaded rod),
  both tagged.
- `import_stl` (binary or ASCII, corners welded) and `export_stl` (binary).
- `create_text`: 3D text (signs, labels, titles) as closed, manifold solids in a
  built-in blocky font (A-Z a-z 0-9, basic punctuation), one object or one per
  glyph; faces carry the built-in tags `front` / `back` / `side`
  (`{"tag":"front"}` selects the letter faces).
- `create_text` options `bevel` / `bevel_segments` (round or chamfered edges, tagged
  `bevel`), `font` and `curve_segments`; `load_font` loads a TrueType font (CFF outlines are refused for now)
  (base64 `data`, or `path` in the CLI). The full wasm build has the new `ttf` feature.
- `sweep`: a closed 2D profile swept along a 3D path (polyline with mitred
  corners, or a centripetal Catmull-Rom curve with `smooth`), carried by
  rotation-minimizing frames; `twist_deg`, `scale` (taper), `up`, caps on open
  paths, seamless closed paths, `tight_turns` clamp/warn. Results carry
  `face_groups` (`side`, `cap_start`, `cap_end`).
- `pipe` (also `tube`): a circle swept along a path, optionally hollow
  (`inner_radius`, ring caps).
- `revolve` command (alias `lathe`): spins an `[r, y]` profile around an axis
  into a closed, tagged solid (vases, mugs, pawns, barrels): `{"tag":"inner"}`,
  `{"tag":"cap_top"}` select its parts. Replies carry `closed`.
- `loft` command: skins 2+ closed cross-sections (resampled to match) into a
  closed, tagged solid (sword blades, tree trunks).
- Named checkpoints: `checkpoint`, `restore` (undoable), `list_checkpoints`,
  `drop_checkpoint`; bounded by `checkpoint_memory_cap` and `max_checkpoints`
  with a `checkpoint_limit` error, never silent eviction.
- `meshforge ops --format json-schema|gbnf`: the command schema as JSON Schema
  2020-12 or a llama.cpp GBNF grammar, generated from `ops_schema()`.
- `"reply":"brief"` on any command, `set_limits` `default_reply`, and the
  CLI's `--brief` / `--full`. Brief replies are bounded (last 50 lines,
  32 object summaries, 32 entries per `query` list) and elide `glb_base64` / `stl_base64`.

### Changed

- Workspace version 0.3.0 (crates, npm package and runtime folder).

## [0.2.0] - 2026-12-03

The first "try it" release: the crates, the CLI, the wasm runtime and an npm
package with the same version. Release notes: [docs/releases/0.2.0.md](docs/releases/0.2.0.md).

### Added

- **Booleans** (`ops::boolean`, `boolean` command): union, difference,
  intersection on closed meshes with exact predicates; watertight output with
  sliver clean-up. 17.9x / 27.6x Blender's Exact solver on the benchmark
  (farm job 48c2ebf1), same surface.
- **Bevel** of edges and vertices (`bevel` command; segments, profile, width
  modes, clamp, harden normals) with harmonic corner patches.
- **Modifier stack**: subdivide, mirror, bevel, array, solidify, evaluated
  non-destructively (`add_modifier`, `set_modifier`, `move_modifier`,
  `apply_modifier`, ...).
- **UV unwrap and packing** (`uv_unwrap`): LSCM + ARAP charts, or a fast
  planar `project` mode; stretch, flips and packing reported.
- **Decimate** (`decimate`): quadric edge collapse that keeps UV seams,
  normals, colours and skin weights, with a Hausdorff guard (default) and a
  fast quadric-only mode.
- Commands `inset`, `displace`, `set_material`, `duplicate`, `join`,
  `delete_faces`, `set_limits`; per-object and per-session face budgets
  checked before allocating; `warnings` on no-ops; richer errors with `hint`,
  `field`, `valid_range`.
- **Rigging**: `auto_weights` with the `AutoWeightsOptions::for_correctives_runtime()`
  preset, deterministic across native and wasm32; `transfer_weights` with
  `TransferOptions::for_garments`.
- **CLI** (`meshforge-cli`, binary `meshforge`): `apply` with session files,
  `preview` (CPU 4-view PNG with materials, depth cue, back-face hatching, UV
  layouts), `info`, `validate`, `ops` (schema from the core), `weights`,
  `transfer`. Publishable now (`cargo install meshforge-cli`).
- **npm package `meshforge`** (coming soon: built and tested, not published
  yet): the wasm runtime for browsers and node, plus the CLI compiled to
  `wasm32-wasip1` and run by Node's WASI (`npx meshforge`).
- The three.js preview page ships inside the runtime release folder
  (`index.html`), with relative paths only.
- `AGENTS.md`, `SKILL.md` and `llms.txt` for agents; a new README with a
  benchmark table against headless Blender (speed and quality, job ids).
- Release tooling: `scripts/npm-package.sh`, `scripts/release-binaries.sh`
  (Linux, macOS and Windows CLI binaries via cargo-zigbuild),
  `scripts/release-check.sh`, `scripts/licenses.mjs`, a Homebrew formula
  template (`packaging/homebrew/meshforge.rb`).

### Experimental

- Cargo features `face` and `hair` of `meshforge` (off by default) and the
  `experimental` feature of `meshforge-cli` (on by default; its
  `face-corner-metrics` and `hair-*` subcommands are hidden from `--help`).
  They serve one character pipeline and may change in any release.

### Changed

- Workspace version 0.2.0; `meshforge-cli` and `meshforge-wasm` are no longer
  `publish = false`. `meshforge-cli` has cargo features `parallel` (rayon) and
  `experimental`, both default.

## [0.2.0-rc.2] - 2026-11-28

### Changed (breaking)

- `meshData()` and `exportGlb()` on an unknown object name throw `MeshforgeError`
  with code `unknown_object` (rc.1 returned `null`). Check `s.objects()` first, or
  catch the error.
- Bad session options (`0`, `-1`, `2.5`, `"5000"`, unknown keys such as `max_faces`)
  throw `invalid_argument` with a hint, instead of silently using the defaults.
- `meshforge.version` and `info.version` report the release (`"0.2.0-rc.2"`). The
  crate version moved to `info.crateVersion`.
- A batch `apply([...])` is one undo step. Code that undid a batch with
  `{op: "undo", steps: N}` now undoes too much: use one `undo`.
- Error replies: `range` is replaced by `valid_range`.

### Changed

- Boolean walls take the cutter's material, or the target's most-used material when
  the cutter has none (rc.1 gave them the default grey).
- Error replies are richer and `hint` is on almost every one. New fields where they
  apply: `valid_range`, `reason`, `expected`, `detail`, `limit`, `limit_kind`,
  `estimated_faces`.
- Render previews count back faces only where they have real visible area (no
  silhouette specks on closed meshes), and add `back_face_pixels`. Result `stats`
  (`tris`, `vertices`, `faces`, `bbox`) describe the evaluated modifier stack, i.e.
  what export writes, with `cage_tris`, `cage_vertices`, `cage_faces` and
  `cage_bbox` for the object's own mesh; `query` adds `counts.evaluated`.

### Added

- New thrown `MeshforgeError` codes: `not_initialized`, `init_failed`, `freed`,
  `worker_error`, `terminated`, `not_supported`, `not_in_build`.
- `meshforge.memoryBytes()`: the wasm memory in use.
- `meshforge.version` can be read before `init()`.
- Docs: phone budget guidance (`maxFaces: 5000`, `maxTotalFaces: 20000`), and a note
  that `three/addons/` is not available in Partii's import map.

## [0.2.0-rc.1] - 2026-11-27

### Added

- First browser runtime release for Partii games: `import meshforge from "meshforge"`
  (`meshforge.js` over the full wasm build) and `meshforge-weights.js` (the
  weights-only build).
- `meshforge.init()`, sessions with face budgets (`maxFaces`, `maxTotalFaces`),
  `s.apply(command | command[])` for the JSON command API (never throws on a bad
  command; check `ok`), `s.meshData()`, `s.exportGlb()`, `s.objects()`, undo/redo.
- `meshforge.toThree(THREE, data)`: mesh data to a `THREE.Mesh` with materials and a
  triangle-to-face map (`userData.triFaces`) for picking.
- `meshforge.createWorker()`: the same API in a module worker started from a `blob:`
  URL, so heavy ops do not stall frames.
- `meshforge.d.ts` generated from the command schema.
- Block Builder example jam (`examples/partii-jam`), the runtime guide
  (`docs/partii-runtime.md`, shipped in the release), and `scripts/partii-release.sh`
  (release folder with `PIN.json` and `SHA256SUMS`).

[Unreleased]: https://github.com/PartiiGames/meshforge/compare/f098166...HEAD
[0.2.0-rc.2]: https://github.com/PartiiGames/meshforge/compare/6c0a397...f098166
[0.2.0-rc.1]: https://github.com/PartiiGames/meshforge/compare/v0.1.0...6c0a397
