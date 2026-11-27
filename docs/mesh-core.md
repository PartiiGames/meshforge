# meshforge mesh core

This page is for engineers writing edit ops, auto-weights and I/O on top of
`crates/meshforge`. The API reference is in rustdoc (`cargo doc -p meshforge --open`).

## Data structure

`Mesh` is a half-edge mesh stored in flat vectors with `u32` slot indices.
There is no per-element heap allocation and no `Rc`/`RefCell`.

| array | per slot | notes |
|---|---|---|
| `v_he: Vec<u32>` | outgoing half-edge of each vertex | a **boundary** half-edge if the vertex is on a boundary; `NONE` if isolated; `DEAD` if deleted |
| `pos: Vec<Point3>` | position | `Point3 = [Scalar; 3]`, `Scalar = f32` (change the alias in `math.rs`) |
| `he: Vec<HalfEdge>` | `{from, next, prev, face}` (16 bytes) | `face == NONE` on boundary half-edges; `from == DEAD` if deleted |
| `f_he: Vec<u32>` | one half-edge of the face loop | `DEAD` if deleted |

Half-edges come in pairs: the twin of `h` is `h ^ 1`, its edge is `h >> 1`.
There is no edge array and no twin field. Each half-edge stores its origin
(`from`); the target is `from(h ^ 1)`.

Navigation:

* face loop: `next` and `prev` (`face_halfedges(f)`),
* one-ring of `v`: start at `v_he[v]` and rotate with `h -> next(twin(h))`
  (`vertex_outgoing(v)`). Starting from a boundary half-edge, this visits the
  whole fan in one sweep,
* boundary loops: boundary half-edges are linked by `next`/`prev` like faces.

Faces can have any degree of 3 or more. Open boundaries, isolated vertices and
any number of disconnected shells are allowed. Wire edges (edges with no face
on either side) are not allowed.

### Invariants (checked by `Mesh::validate()`)

* `prev(next(h)) == h`, `next(prev(h)) == h`, `from(next(h)) == to(h)`, and `face(next(h)) == face(h)`.
* No edge joins a vertex to itself, and no edge has no faces.
* A face loop has 3 or more half-edges, visits each vertex once, and is
  exactly the set of half-edges that name that face.
* `from(v_he[v]) == v`. If `v` has any outgoing boundary half-edge, `v_he[v]` is one.
* Rotating around `v` visits **all** of its outgoing half-edges (a single
  cycle). A vertex may have several boundary gaps (that is a "non-manifold
  vertex" made by edits), but its rotation must stay one cycle.
* Tombstone counters match the slots, live positions are finite, and every
  attribute layer and the skin weights have exactly one entry per slot.

Every test calls `validate()`. New ops should do the same in their tests.

## Handle stability

`VertId`, `HalfEdgeId`, `EdgeId` and `FaceId` are plain `u32` slot numbers.

* Deleting an element **tombstones** its slot. No other handle changes.
* Slots are **never reused** by later additions. A stale handle therefore
  never points at a different element; check it with `is_*_alive`. This is
  deliberate: agents hold handles across commands, and silent reuse (the ABA
  problem) would be worse than a little memory growth.
* `Mesh::compact()` removes tombstones and renumbers live elements, keeping
  their relative order. It returns a `Remap` (old to new, `u32::MAX` for
  deleted) that callers use to translate any handles they kept. Compact
  explicitly, for example at the end of a command, never inside an op that
  its caller is still iterating.
* Adding elements appends slots: `add_vertex`, `add_face`, and internally
  `new_edge`. Every attribute layer of that domain and the skin weights grow
  in step, with zero / no-influence defaults.

## Building and the non-manifold policy

`Mesh::from_polygons`, `from_triangles` and `from_flat_polygons` never
panic. Only an out-of-range index, a non-finite position or a malformed
index count gives an error. Everything else is repaired deterministically and
reported in `BuildReport`:

1. **Degenerate faces.** Consecutive repeated indices are collapsed. A face
   left with fewer than 3 vertices is dropped (`dropped_faces`).
2. **A vertex repeated inside one face** (`[a, b, a, c]`): the later
   occurrence gets a fresh copy of the vertex.
3. **Edge pairing.** An undirected edge used by exactly one face in each
   direction becomes a shared, manifold edge. Any other use is **cut**, and each
   use becomes its own boundary edge (`nonmanifold_edges`). That covers 3 or
   more faces, which is common at garment hems and wherever body and garment
   are merged, and 2 faces with the same direction (flipped winding).
4. **Vertex fans.** After pairing, the faces around a vertex form one or more
   fans. Each fan after the first gets its own copy of the vertex at the same
   position (`split_vertices`). Every built vertex then has a single disk or
   half-disk neighbourhood.

The report also maps everything back to the input, so callers can carry their
own per-vertex and per-corner data across the repair:

* `vertex_origin[v]` is the input vertex of each output vertex (copies share one).
* `face_origin[f]` is the input face index.
* `corner_origin[h]` is the index into the flattened input corner list
  (`u32::MAX` on boundary half-edges).

Cost: the builder runs in linear time (counting sorts plus small per-vertex
sorts). On an M5 it builds a 1M-quad grid in about 60 ms.

The incremental `add_face` is stricter. It refuses any face that would make
the mesh non-manifold (`TopologyError`) and leaves the mesh **unchanged** when
it does. Batch import repairs; interactive edits refuse.

## Attribute model

Attributes are named layers in three domains:

| domain | indexed by | typical layers |
|---|---|---|
| `Vertex` | `VertId` | `normal` (smooth), custom scalars |
| `Corner` | `HalfEdgeId` | `normal` (split/hard), `uv0`, `uv1`, …, `color0` |
| `Face` | `FaceId` | `material` (`I32`, -1 = none), OBJ `group` |

A face corner is identified by the half-edge that **leaves** the corner's
vertex inside that face. Boundary half-edges carry unused values. Corner
layers therefore have `halfedge_slots()` entries.

Element types are `F32`, `Vec2`, `Vec3`, `Vec4` and `I32` (`AttrData`). Layers
are found by linear search on name. A mesh holds a handful of layers, so this
costs less than hashing would.

Conventions:

* UVs use the glTF convention (origin top-left, v pointing down). The OBJ
  importer flips v on the way in.
* glTF import puts normals, UVs and colours in **corner** layers. A seam is
  then two different corner values on one vertex, not two vertices.
* glTF export and `to_tri_mesh()` split vertices only where the exported
  corner values differ (`mesh::flatten`). Output vertex order follows vertex
  slot order. When a mesh has no seams and no tombstones, output vertex `i`
  is mesh vertex `i`.

**For ops:** when an op creates an element, it should fill that element's
values in every layer of the domain, not leave the zero default. Typical
cases:

* split an edge: interpolate the vertex layers and both adjacent corners,
* extrude: copy face layers to the side faces,
* merge: choose or average.

`AttrData::push_copy`, `copy_value` and `gather` help. Iterate the layer
names with `attr_names(domain)` so that layers your op does not know about
still come along.

## Skinning

* `SkinWeights` is sparse: each vertex slot has 0 to 8 `Influence { bone: u16,
  weight: f32 }` entries, stored in one flat vector through a span table.
  `set` reuses the span when the influence count shrinks or stays the same,
  and appends a new span when it grows. `compact_storage` reclaims the old
  spans. Weights live on the `Mesh` (`skin_weights()`) and stay the same length
  as the vertex slots.
* Engine output is exactly 4 influences: `to_fixed4()` returns `[u16; 4]`
  joints and `[f32; 4]` weights, the top 4 by weight, renormalised, in
  descending order. `to_fixed::<8>()` gives 8. `normalize(k)`, `prune_top_k`
  and `normalize_weights` handle normalisation. `quantize_weights_u8` /
  `to_fixed4_u8` produce `u8` weights that sum to **exactly 255**, using
  largest-remainder rounding. A vertex with no weights gets `[255, 0, 0, 0]`,
  bound fully to joint 0.
* `Skeleton` is a list of `Bone { name, parent, bind }`, with parents always
  before their children. `bind` is the **world-space (model-space) bind
  matrix**, column-major `[f32; 16]`. The glTF inverse bind matrix is
  `inverse(bind)` (`inverse_bind(i)`), and the glTF joint node transform is
  `local_bind(i) = inverse(bind[parent]) * bind[i]`.
* hlab convention, which the kernel does not enforce: a synthetic `Root` bone at
  index 0 with identity bind, then `mixamorig:*` bones, plus helper joints
  (`tongue*`, `ik_*`, `socket_*`). The samples have 102 to 129 joints.
* `Scene` holds the meshes plus the skeletons they bind to. Several objects,
  for example a body and its garment shells, can share one skeleton.
  `Scene::validate` checks that every bone index a live vertex uses exists.

Notes for auto-weights:

* Write results with `SkinWeights::set` or `from_fixed`. Normalise to 4 for
  export, or keep up to 8 internally.
* Split copies from the builder share a position and have different
  `VertId`s. Where they matter, weight them identically, using
  `BuildReport::vertex_origin` or the positions.
* glTF import welds coincident vertices only when their skin data is
  bitwise identical. Seam duplicates therefore merge, but a garment vertex
  that sits on a body vertex with different weights stays separate.

## I/O

The core library never touches the filesystem. Everything takes or returns
bytes.

* `io::obj::import_obj(bytes)` reads positions, UVs, normals and n-gon faces,
  including negative indices and `o`/`g` groups.
* `io::gltf::export_glb` and `export_gltf_embedded` write positions, normals,
  UV sets, colour, `JOINTS_0`/`WEIGHTS_0` (plus `_1` when 8 influences are
  requested), and one glTF skin per skeleton. Faces are split into one
  primitive per `material` value, with placeholder materials.
* `io::gltf::import` and `import_with` (which takes options and a resolver for
  external URIs) read `.glb` and `.gltf`. They support
  `KHR_mesh_quantization`, sparse accessors, triangle strips and fans, and
  **`EXT_meshopt_compression`**. The hlab GLBs require meshopt, so meshforge
  includes its own pure-Rust decoder (`io/meshopt.rs`), written from the
  Khronos specification.
  * All triangle primitives of a node become one `Mesh`.
  * Unskinned nodes are baked into world space. Skinned meshes stay in bind
    space, as the glTF specification requires.
  * Morph targets, materials, textures and animations are ignored for now.
  * `ImportStats` reports welds, splits, cut edges and dropped faces per object.

## Writing an op

1. Work on handles and the navigation API. Inside the crate, the internal
   arrays and `new_edge`, `link` and `adjust_outgoing` are `pub(crate)`.
2. Keep the invariants above. After you change `next` pointers around a vertex,
   call `adjust_outgoing(v)` so that `v_he` points at a boundary half-edge
   when the vertex has one.
3. Delete by tombstoning. Use `delete_face` as the reference: unlink the
   edge from both vertex rotations, mark both halves `DEAD`, and bump the
   counters.
4. Fill the attribute values and skin weights of every new element.
5. In tests, run `validate()` after every step. Add a proptest that runs
   random op sequences (`tests/props.rs` has a template).

## Performance (M5, release, single thread unless noted)

| benchmark (1000×1000 grid, 1M quads) | time |
|---|---|
| `from_polygons` (1M quads) | 60 ms |
| `from_triangles` (2M triangles) | 91 ms |
| `Mesh::grid` including UVs | 76 ms |
| `vertex_normals` (angle-weighted) | 21 ms (7 ms with `rayon`, 10 threads) |
| `validate` | 24 ms |
| glb export | 56 ms (with UVs: 69 ms) |
| glb import (with UVs, includes weld and rebuild) | 177 ms |

Run them with `cargo bench -p meshforge --bench core`.
