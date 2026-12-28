# meshforge

**meshforge: modelling, rigging and mesh editing for Rust and the web.**

A code-first, CPU-only 3D modelling kernel in pure Rust. It builds for native targets and for `wasm32-unknown-unknown` with no C dependencies, no GPU and no filesystem access, so the same code runs in a server, a game tool or a browser tab.

- **Half-edge mesh** with stable handles, triangles, quads and n-gons, open boundaries, and repair of non-manifold input on import.
- **Edit ops:** extrude, Catmull-Clark subdivision, mirror, merge by distance, loop cut, vertex normals. All of them carry UVs, attribute layers and skin weights.
- **Rigging:** `auto_weights` (bone heat diffusion on a robust Laplacian, with twist, finger and hair handling) and `transfer_weights` (robust weight inpainting, for garments, hair and accessories).
- **I/O:** glTF 2.0 import and export (including `EXT_meshopt_compression` decoding) and OBJ import, bytes in and bytes out.
- **Agent command API:** a JSON-in, JSON-out `command::Session` with selection, undo and redo, built for AI agents to drive.

## Example: the command API

The JSON command API is what the CLI, the wasm build and AI agents use
(reference: `docs/command-api.md` in the repository):

```rust
use meshforge::command::Session;

let mut s = Session::new();
let reply = s.apply_json(r#"[
  {"op":"create_primitive","kind":"cube","name":"crate"},
  {"op":"bevel","object":"crate","select":{"sharper_than_deg":30},"width":0.05,"segments":3},
  {"op":"export_glb","objects":["crate"]}
]"#);
assert!(reply.contains(r#""ok":true"#));
```

## Example: the Rust API

```rust
use meshforge::weights::{auto_weights, TriMeshRef};
use meshforge::{math::MAT4_IDENTITY, ops, Mesh, Skeleton};

// A capped cylinder along Y, centred on the origin, 2 units tall.
let mut mesh = Mesh::cylinder(0.2, 2.0, 16, true);
// Extrude its top cap 0.5 units along the normal.
let top: Vec<_> = mesh
    .faces()
    .filter(|&f| mesh.face_normal(f)[1] > 0.9)
    .collect();
ops::extrude_faces(&mut mesh, &top, 0.5).unwrap();

// Two bones: one at the centre, one halfway up.
let mut skel = Skeleton::new();
let root = skel.add_bone("Lower", None, MAT4_IDENTITY).unwrap();
let mut mid = MAT4_IDENTITY;
mid[13] = 0.5; // translate y by 0.5 (column-major)
skel.add_bone("Upper", Some(root), mid).unwrap();

// Skin weights: four joints and four weights per vertex.
let tris = mesh.to_tri_mesh();
let weights = auto_weights(&TriMeshRef::from(&tris), &skel);
assert_eq!(weights.len(), tris.positions.len());
```

## Cargo features

Everything except `face`, `hair`, `rayon` and `gpu` is on by default, so `meshforge = "0.2"` gets the
whole kernel. For a smaller build (wasm especially), turn defaults off and
pick what you need:

```toml
# auto skin weights, weight transfer and glTF only (the weights-only wasm build)
meshforge = { version = "0.7", default-features = false, features = ["gltf", "weights"] }
```

| feature | default | what it adds | needs |
|---|---|---|---|
| `gltf` | on | glTF 2.0 import and export (`io::gltf`) | serde_json |
| `command` | on | the JSON agent API (`command::Session`) | `gltf`, `modifiers`, serde |
| `weights` | on | `weights::auto_weights`, `weights::transfer_weights` and their building blocks | faer |
| `uv` | on | UV unwrap and packing (`uv`) | faer |
| `boolean` | on | mesh booleans (`ops::boolean`) | |
| `decimate` | on | quadric edge-collapse simplification (`ops::decimate`) | |
| `cloth` | on | cloth simulation alone (`ops::cloth`: solver, colliders, report, `crossings`), with `ops::fit` and `ops::garment`; `weights`, `command`, `boolean` and `decimate` build these too. `default-features = false, features = ["cloth"]` is the smallest cloth build (rlib 11.7 MB vs 12.8 MB with `decimate`) | |
| `bevel` | on | `ops::bevel_edges`, `ops::bevel_vertices` | |
| `modifiers` | on | `modifiers::array`, `modifiers::solidify`, the modifier stack | `bevel` |
| `texgen` | on | procedural PBR textures (`texture`: noise / Voronoi / wave / gradient / brick / checker recipes, presets, height to normal / AO / wear, PNG encoding; the `generate_texture` command) | serde, serde_json, miniz_oxide |
| `face` | off | **experimental**: face refinement for stylised heads, mouth detection, open-mouth corner metrics; with `gltf`, the raw primitive round trip | (none) |
| `hair` | off | **experimental**: hair cards from guide strands (`hair::cards_from_guides`: clump ribbons, tier budgets, shell clamp, head push-out, coverage fill, head + `hair_{k}_{i}` chain weights), card metrics (coverage gaps, stray cards, intersections, overdraw, verlet physics stability), synthetic grooms, guide/scalp JSON | serde_json |
| `replay-060` | off | `command::Session::set_replay_060` and `set_replay_070`: run commands by the rules of meshforge 0.6.0 or 0.7.0, to replay command logs they recorded (the CLI uses it for its session files) | `command` |
| `rayon` | off | multithreaded kernels; everything works without it, including in wasm | rayon |
| `gpu` | off | **experimental**: optional GPU backend for cloth (`gpu`, `ops::cloth::gpu::GpuCloth`; wgpu compute on Vulkan, Metal, DX12 and WebGPU) and the `backend` argument of `cloth_simulate`. The CPU stays the default and the deterministic reference; see `docs/gpu-cloth.md`. Needs Rust 1.87 | `cloth`, wgpu |

Always built, whatever the features: `Mesh`, `Scene`, `Skeleton`,
`SkinWeights`, `TriMesh`, primitives, OBJ import and the light edit ops
(`extrude_faces`, `inset_faces`, `loop_cut`, `merge_by_distance`, `mirror`,
`subdivide_catmull_clark`, normals, `displace`, `join_meshes`,
`corner_normals`).

With `command` on and `uv`, `boolean`, `decimate` or `texgen` off, those commands
still parse but answer `{"code":"unsupported_op","op":..,"feature":..,"hint":..}`,
and `command::schema::ops_schema()` lists them under `unavailable_ops`
instead of `ops`.

`face` and `hair` are experimental: they serve one character pipeline and
may change in any release.

`scripts/check-features.sh` in the repository builds and lints every
combination (each feature alone, none, the weights set, all) for native and
`wasm32-unknown-unknown`.

## Licence

Dual-licensed under MIT or Apache-2.0, at your option. Third-party notices are in `NOTICE`. Algorithms come from published papers (cited in `NOTICE` and the docs); no GPL code (including Blender's) was read or used.

Repository, benchmarks against Blender and the design docs: <https://github.com/PartiiGames/meshforge>
