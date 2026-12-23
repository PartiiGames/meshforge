//! The cloth's work and memory budgets: what one call (the
//! `cloth_simulate` command, or a browser `ClothEngine` step) may do and
//! hold, estimated before it runs, so a huge cloth is refused instead of
//! running out of memory (which aborts a wasm instance) or freezing.

/// Most work one `cloth_simulate` call may do, in vertex-substeps:
/// vertices x (1 + colliders, + 1 with `self_collision`, + 1 per
/// shape-matching level) x substeps x `solver_iterations` x frames, plus the colliders' triangles and, with `self_collision`,
/// [`super::SELF_RING_CAP`] per vertex for its rings. At about
/// 120 ns per vertex-substep this is about 30 s on one core (the
/// benchmark's 20k-vertex table cloth, 72 frames, uses 46M).
pub const MAX_CLOTH_WORK: u64 = 1 << 28;
/// Most heap one `cloth_simulate` call may hold, estimated before it runs
/// as [`CLOTH_BYTES_PER_VERTEX`] per cloth vertex, a contact plane
/// ([`CLOTH_PLANE_BYTES`]) per vertex and collider, and
/// [`CLOTH_BYTES_PER_COLLIDER_TRI`] per collider triangle.
pub const MAX_CLOTH_BYTES: u64 = 1 << 30;
/// Constraints, positions, velocities and scratch of one cloth vertex:
/// `ClothSim::new` peaks at 621 to 639 bytes per vertex on 80x80 quad and
/// triangle sheets and keeps about 420, measured with a counting allocator
/// (tests/cloth_sim_alloc.rs).
pub const CLOTH_BYTES_PER_VERTEX: u64 = 768;
/// Self-collision's share per cloth vertex (with `self_collision`): the
/// vertices within four links of each (its direct neighbours and at most
/// [`super::SELF_RING_CAP`] more), positions at the last list
/// build, the candidate lists (the old one is kept while the new one is
/// found, so pairs found again keep their sides), the cloth's edges and
/// the crossing analysis's scratch, and the solve's cached triangle
/// normals (16 bytes a triangle, plus a stamp per triangle and vertex).
/// With it the same sheets, draped 24 frames over a ball, peak at 1426 to
/// 1480 bytes per vertex in all, a 64x32 UV sphere crushed on the ball at
/// 2426 (the candidates grow with the contact), a 6000-gon at 998, a
/// capped 4000-segment cone at 1175 and a 1 cm sheet with a 1 km strap
/// triangle at 1045 (tests/cloth_sim_alloc.rs).
pub const CLOTH_SELF_BYTES_PER_VERTEX: u64 = 1792;
/// Self-collision's extra share per cloth vertex with
/// [`super::SelfExclusion::Rest`], on top of
/// [`CLOTH_SELF_BYTES_PER_VERTEX`]: each vertex keeps its nearby
/// triangles in its candidate list (the ring exclusion leaves most of them
/// out), at most [`super::SELF_REST_CANDIDATES`] (64, the nearest), 8 bytes
/// each, in the new list, the old one (alive while a rebuild finds the new
/// one) and the search's per-cell results: at most 1,536 bytes on any
/// mesh, with headroom. Measured with a counting allocator
/// (tests/cloth_sim_alloc.rs, `rest_exclusion_peak_fits_the_estimate`, 24
/// frames onto a ball), with the rest exclusion against the rings: 80x80
/// quad and triangle sheets 847 and 845 bytes per vertex in all against
/// 1,456 and 1,423, a crushed 64x32 UV sphere 956 against 2,425, a
/// 6000-gon 513 against 991, a 1 cm sheet with a 1 km strap 1,045 both,
/// and a capped 4000-segment cone (rim vertices 40x closer than its
/// contact edge: every vertex at the cap) 2,201 against 1,175.
pub const CLOTH_SELF_REST_BYTES_PER_VERTEX: u64 = 2048;
/// Self-collision's extra work with [`super::SelfExclusion::Rest`], in
/// vertex-substeps per vertex and substep (see [`MAX_CLOTH_WORK`]): at most
/// [`super::SELF_REST_CANDIDATES`] candidates solved a substep (about 10 ns
/// each), and the lists rebuilt more often (their margin is a quarter of
/// the rings'). Measured on the crease benchmark (bench-weights
/// `--crease`, one boat VM, native): about 0.5 (the 2970-vertex shirt, 64
/// substeps, +10.8 ms a frame) to 1.2 (the 2401-vertex sheet, 32 substeps,
/// +10.9 ms a frame) at 120 ns each; 5 covers a vertex at its candidate
/// cap.
pub const CLOTH_SELF_REST_WORK: u64 = 5;

/// The heap [`super::ClothOptions::edge_contact`] adds per collider
/// triangle: at most 4 feature points (12 bytes, 4 in the grid), each with
/// at most 8 candidate triangles (12 bytes) in the list and the build's
/// search (16 bytes): 4 x (16 + 8 x 28) = 960, as an upper bound.
pub const CLOTH_EDGE_BYTES_PER_COLLIDER_TRI: u64 = 960;

/// The heap [`super::ClothOptions::edge_contact`] adds for `tris` collider
/// triangles. Saturating.
pub fn edge_contact_bytes(tris: u64) -> u64 {
    tris.saturating_mul(CLOTH_EDGE_BYTES_PER_COLLIDER_TRI)
}

/// The work [`super::ClothOptions::edge_contact`] adds to [`estimate_work`]:
/// its candidates solved every substep and its lists rebuilt over the
/// cloth's triangles, charged as one cloth-triangle pass per substep.
/// Saturating.
pub fn edge_contact_work(cloth_tris: u64, frames: u64, substeps: u64) -> u64 {
    cloth_tris.saturating_mul(frames).saturating_mul(substeps)
}

/// The heap [`super::SelfExclusion::Rest`] adds to [`estimate_bytes`]'s
/// cloth bytes for `verts` vertices ([`CLOTH_SELF_REST_BYTES_PER_VERTEX`]
/// each). Saturating.
pub fn self_rest_bytes(verts: u64) -> u64 {
    verts.saturating_mul(CLOTH_SELF_REST_BYTES_PER_VERTEX)
}

/// The work [`super::SelfExclusion::Rest`] adds to [`estimate_work`] for
/// `frames` frames of `substeps` substeps (times `solver_iterations`):
/// [`CLOTH_SELF_REST_WORK`] per vertex and substep, plus
/// [`super::SELF_RING_CAP`] per vertex for its rest rings. Saturating.
pub fn self_rest_work(verts: u64, frames: u64, substeps: u64) -> u64 {
    verts
        .saturating_mul(CLOTH_SELF_REST_WORK)
        .saturating_mul(frames)
        .saturating_mul(substeps)
        .saturating_add(verts.saturating_mul(super::SELF_RING_CAP as u64))
}

/// The untangle step's own heap per cloth vertex
/// ([`super::ClothSim::untangle`]): the start and the best round's
/// positions, the per-vertex moves, flags and region, and the mesh's edge
/// adjacency, about 80 bytes, with headroom; its crossing scans are
/// [`crossing_bytes`], and the first 16,384 pairs it keeps
/// [`UNTANGLE_PAIR_BYTES`].
pub const UNTANGLE_BYTES_PER_VERTEX: u64 = 128;
/// The crossing pairs one untangle scan keeps (16,384 at 8 bytes).
pub const UNTANGLE_PAIR_BYTES: u64 = 16_384 * 8;

/// The heap of one untangle of a cloth of `verts` vertices and `tris`
/// triangles (see [`UNTANGLE_BYTES_PER_VERTEX`]). Saturating.
pub fn untangle_bytes(verts: u64, tris: u64) -> u64 {
    verts
        .saturating_mul(UNTANGLE_BYTES_PER_VERTEX)
        .saturating_add(crossing_bytes(tris))
        .saturating_add(UNTANGLE_PAIR_BYTES)
}

/// One cached contact plane: an optional point and direction.
pub const CLOTH_PLANE_BYTES: u64 = 28;
/// One collider triangle at its build-time peak, measured with a counting
/// allocator (tests/cloth_collider_alloc.rs): `ClothCollider::new` peaks at
/// 334 to 338 bytes per fanned triangle (the edge map is still alive while
/// the BVH is built) and keeps 152 to 153; the evaluated mesh it is built from (a
/// copy when the object has no modifiers) holds 45 to 59 beside it. About
/// 400 in all, with headroom.
pub const CLOTH_BYTES_PER_COLLIDER_TRI: u64 = 448;
/// The stiff-cloth state's share per cloth vertex, with
/// `solver_iterations` above 1 or shape matching: the bending multipliers
/// (about 48 bytes), the shape fit's contact weights and the in-loop
/// contact pushes (32), with headroom.
pub const CLOTH_STIFF_BYTES_PER_VERTEX: u64 = 128;
/// One shape-matching level's share per cloth vertex at its build peak.
/// Its arrays are sized exactly (counted first, then filled), so at the
/// cap of 32 cluster memberships per vertex (`MAX_CLUSTERS_PER_VERTEX`) it
/// keeps 20 bytes per membership (member, rest offset, mass share),
/// at most one 80-byte cluster, 25 bytes of solver state and 12 bytes
/// of goal sums per slot (757 bytes per vertex plus a final u32).
/// The conservative budget also covers construction scratch. The grid
/// is freed before the solver state is made and stays
/// below that. The greedy centres put a vertex in at most 26 clusters in
/// every case measured (stacked sheets, a solid block of vertices, random
/// clouds); more needs a near-optimal centre packing, and the cap bounds
/// it regardless. Measured peaks of a whole call (base, stiff and shape
/// state, 2 iterations; tests/cloth_sim_alloc.rs): an 80x80 sheet 776 /
/// 1,099 / 1,156 bytes per vertex with 1 / 3 / 4 levels against 2,432 /
/// 5,504 / 7,040 estimated; 30 stacked 30x30 sheets half an edge apart
/// (11.5 clusters per vertex at one level) 761 / 915 / 972.
pub const CLOTH_SHAPE_BYTES_PER_VERTEX_LEVEL: u64 = 1536;
/// A rest apart from the start shape's share per cloth vertex (with
/// `ClothSim::with_rest`; `cloth_simulate`'s `rest_object` or
/// `rest_from_pattern`): the rest data (a pattern's triangles and corners,
/// or rest positions) and the build's rest scratch (each triangle's rest
/// corners, the pattern's triangle and edge maps), on top of
/// [`CLOTH_BYTES_PER_VERTEX`]. Measured with a counting allocator
/// (tests/cloth_sim_alloc.rs, triangle sheets 40x40 to 120x120, built and
/// 4 frames onto a ball): a whole call peaks at 963 to 1,003 bytes per
/// vertex with a two-panel pattern rest and 798 to 833 with rest
/// positions, against 681 without a rest: about 320 for the rest.
pub const CLOTH_REST_BYTES_PER_VERTEX: u64 = 512;
/// The heap estimate of a cloth, `(cloth bytes, collider bytes)`:
/// [`CLOTH_BYTES_PER_VERTEX`] per cloth vertex (plus
/// [`CLOTH_SELF_BYTES_PER_VERTEX`] with `self_collision`,
/// [`CLOTH_STIFF_BYTES_PER_VERTEX`] when `stiff` (shape matching or
/// `solver_iterations` above 1) and [`CLOTH_SHAPE_BYTES_PER_VERTEX_LEVEL`]
/// per shape-matching level), [`CLOTH_PLANE_BYTES`] per vertex and
/// collider, and [`CLOTH_BYTES_PER_COLLIDER_TRI`] per collider triangle.
/// Saturating. Compare the sum with [`MAX_CLOTH_BYTES`]. A target surface
/// ([`super::ClothOptions::target`]) is a collider here: one more in
/// `colliders`, its triangles in `tris` (its BVH is a collider's; its
/// per-vertex weight and move, 16 bytes, fit in the contact plane's 28).
pub fn estimate_bytes(verts: u64, colliders: u64, tris: u64, self_collision: bool, stiff: bool, shape_levels: u64) -> (u64, u64) {
    let per_vertex = CLOTH_BYTES_PER_VERTEX
        + if self_collision { CLOTH_SELF_BYTES_PER_VERTEX } else { 0 }
        + if stiff { CLOTH_STIFF_BYTES_PER_VERTEX } else { 0 }
        + shape_levels.saturating_mul(CLOTH_SHAPE_BYTES_PER_VERTEX_LEVEL);
    let cloth = verts.saturating_mul(per_vertex.saturating_add(CLOTH_PLANE_BYTES.saturating_mul(colliders)));
    (cloth, tris.saturating_mul(CLOTH_BYTES_PER_COLLIDER_TRI))
}

/// The work of `frames` frames, in vertex-substeps (see [`MAX_CLOTH_WORK`]):
/// `verts` x (1 + `colliders`, + 1 with `self_collision`, + 1 per
/// shape-matching level) x `frames` x `substeps` (times
/// `solver_iterations`: pass the product), plus the colliders' `tris`
/// once, `moving_tris` per substep, and with `self_collision`
/// [`super::SELF_RING_CAP`] per vertex. Saturating. A target surface is
/// one more collider (one closest-point query per vertex and substep, its
/// triangles once for the BVH).
#[allow(clippy::too_many_arguments)]
pub fn estimate_work(verts: u64, colliders: u64, tris: u64, moving_tris: u64, frames: u64, substeps: u64, self_collision: bool, shape_levels: u64) -> u64 {
    let sc = self_collision as u64;
    verts
        .saturating_mul((1 + colliders + sc).saturating_add(shape_levels))
        .saturating_mul(frames)
        .saturating_mul(substeps)
        .saturating_add(tris)
        .saturating_add(verts.saturating_mul(sc * super::SELF_RING_CAP as u64))
        .saturating_add(moving_tris.saturating_mul(frames).saturating_mul(substeps))
}

/// Work charged per pair a crossing scan tests, in vertex-substeps (see
/// [`MAX_CLOTH_WORK`]): a scan's whole time divided by the pairs it tests
/// is at most about one vertex-substep on the worst layouts, every box
/// overlapping most others (a 6000-gon fanned from a corner, a sheet
/// crumpled into a ball: `tests_report::crossing_test_cost`).
pub const CROSSING_WORK_PER_TEST: u64 = 1;
/// Box overlaps a crossing scan may visit per work unit, tested or not
/// (see [`super::CROSSING_VISITS_PER_TEST`]): a visit the mesh forms skip
/// untested (one face's own triangles) costs under a quarter of a
/// vertex-substep (under 30 ns: a 6000-gon's own pairs,
/// `tests_report::crossing_test_cost` prints it).
pub const CROSSING_VISITS_PER_WORK: u64 = 4;
/// Heap of one crossing scan per cloth triangle at its peak (the
/// triangulation, the BVH and the scan's scratch, 16 pairs kept): 177 to
/// 193 bytes on 80x80 sheets, a 6000-gon and a sheet crumpled into a ball,
/// measured with a counting allocator (tests/cloth_sim_alloc.rs). The
/// command keeps up to 65,536 pairs a scan to compare before with after,
/// charged on top (`CROSSING_COMPARE_BYTES` in `command::cloth_cmd`).
pub const CROSSING_BYTES_PER_TRI: u64 = 256;

/// The work of `scans` crossing scans of a cloth of `tris` triangles, each
/// capped at [`super::CROSSING_MAX_TESTS`] tested pairs and
/// [`super::CROSSING_VISITS_PER_TEST`] times that many visited (and never
/// more than every pair once). Saturating.
pub fn crossing_work(tris: u64, scans: u64) -> u64 {
    let pairs = tris.saturating_mul(tris.saturating_sub(1)) / 2;
    let max = super::CROSSING_MAX_TESTS;
    let tests = pairs.min(max).saturating_mul(CROSSING_WORK_PER_TEST);
    let visits = pairs.min(max.saturating_mul(super::CROSSING_VISITS_PER_TEST)) / CROSSING_VISITS_PER_WORK;
    tests.saturating_add(visits).saturating_mul(scans)
}

/// The heap of one crossing scan of a cloth of `tris` triangles
/// ([`CROSSING_BYTES_PER_TRI`] each). Saturating.
pub fn crossing_bytes(tris: u64) -> u64 {
    tris.saturating_mul(CROSSING_BYTES_PER_TRI)
}
