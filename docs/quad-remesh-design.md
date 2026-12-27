# Quad retopology: design

Status: a design and a measured prototype
(`crates/meshforge-bench/src/bin/quad-proto.rs`). It is not in the library,
the command API or the CLI.

The job: take a scan, a sculpt or an AI-made mesh and return a mesh of about
N faces, mostly quads, whose edges follow curvature and sharp edges, closed
and manifold when the input is, optionally symmetric. The comparison is
Blender's QuadriFlow remesh through `bpy`.

## Sources

Written from papers. No code of these projects was opened.

- Jakob, Tarini, Panozzo, Sorkine-Hornung, "Instant Field-Aligned Meshes",
  SIGGRAPH Asia 2015: the orientation field, the position field, the
  multiresolution hierarchy.
- Huang, Zhou, Niessner, Shewchuk, Guibas, "QuadriFlow: A Scalable and
  Robust Method for Quadrangulation", SGP 2018: the same fields, with the
  integer offsets made consistent by a flow problem.
- Bommes, Zimmer, Kobbelt, "Mixed-Integer Quadrangulation", 2009, for
  comparison: better layouts, but a global mixed-integer solve and a mesh
  cut into a disc. Too slow and too fragile for scans.

## Method

1. **Clean input.** Quad remeshing needs a manifold. A scan with holes,
   overlaps or loose parts goes through `voxel_remesh` first; a clean mesh
   does not.
2. **Refine.** Side length `s = sqrt(area / N)`. Edges longer than `s / 2`
   are cut at the middle, longest first, so the fields have about four
   samples per quad.
3. **Orientation field.** A cross (four directions 90 degrees apart) per
   vertex in the tangent plane, smoothed by Gauss-Seidel sweeps from the
   coarsest level of a vertex-pairing hierarchy to the finest. The measure
   compares crosses in space, not along the surface, which is what makes
   them line up with curvature without computing it. Vertices on edges
   sharper than a given angle keep the edge's direction.
4. **Position field.** Each vertex gets the nearest point of a local square
   lattice of side `s` in its tangent plane, smoothed the same way so that
   neighbours agree on their lattice up to whole steps. Vertices on sharp
   edges stay on the edge's line.
5. **Contract, in place.** Every edge now has a whole-number step between
   its ends. Edges with step (0, 0) are collapsed, closest pairs first.
   This is where we leave the paper: it builds a new graph from the steps
   and then finds faces in it, which can leave holes and non-manifold
   edges. We collapse edges of the existing triangle mesh, and only where
   the link condition holds and no triangle turns over. So the result is a
   closed manifold whenever the input is, with nothing to repair.
6. **Pair triangles.** What is left are lattice triangles; a pair across a
   (1, 1) edge is a quad. Pairs are taken by how square they are. Leftover
   triangles sit at the field's singular points and where a collapse was
   refused.
7. **Relax and project** onto the source, sharp edges along themselves.

**All quads.** Run at N / 4 and split every face once (a quad into four, a
triangle into three). Regularity stays, the only irregular vertices are the
old ones and the middle of old triangles.

**Symmetry.** Cut the input at the plane, treat the cut as a sharp edge
(steps 3 and 4 then put an edge loop on the plane), remesh one half and
mirror it, welded on the loop.

**Determinism.** The sweeps run in a fixed order. In parallel they need a
graph colouring, computed serially, with one colour at a time; the result
then depends on the colouring, not on the threads. Matching and collapse
order are sorted by value with the vertex ids as the tie-breaker.

@RESULTS@
