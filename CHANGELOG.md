# Changelog

All notable changes to meshforge's browser runtime releases (the folders Partii
hosts at `/_partii/meshforge/<version>/`) are listed here. The format follows
[Keep a Changelog](https://keepachangelog.com/en/1.1.0/); release versions
follow [Semantic Versioning](https://semver.org/). The Rust crate inside a
release has its own version (`info.crateVersion`, `0.1.0` in both releases below).

For game code written against rc.1, the short upgrade guide is
"Changes in 0.2.0-rc.2" at the top of [docs/partii-runtime.md](docs/partii-runtime.md).

## [Unreleased]

### Added

- `create_text`: 3D text (signs, labels, titles) as closed, manifold solids in a
  built-in blocky font (A-Z a-z 0-9, basic punctuation), one object or one per
  glyph; faces carry the built-in tags `front` / `back` / `side`
  (`{"tag":"front"}` selects the letter faces).
- `create_text` options `bevel` / `bevel_segments` (round or chamfered edges, tagged
  `bevel`), `font` and `curve_segments`; `load_font` loads a TrueType / OpenType font
  (base64 `data`, or `path` in the CLI). The full wasm build has the new `ttf` feature.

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
