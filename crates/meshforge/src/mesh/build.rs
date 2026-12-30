//! Batch construction from polygon soups, with the non-manifold import policy.
//!
//! # Policy
//!
//! Real-world input (garment hems, merged body+garment GLBs, scanner output)
//! is often not a 2-manifold. The builder never panics and never drops a
//! non-degenerate face. Instead it applies, in order:
//!
//! 1. **Degenerate faces**: consecutive repeated indices are collapsed
//!    (`[a, a, b, c]` -> `[a, b, c]`); faces left with fewer than 3 vertices
//!    are dropped and listed in [`BuildReport::dropped_faces`].
//! 2. **Repeated vertex inside one face** (`[a, b, a, c]`): the later
//!    occurrence gets a fresh copy of the vertex.
//! 3. **Edge pairing**: an undirected edge used by exactly one face in each
//!    direction becomes a shared (manifold) edge. Any other usage (3+ faces,
//!    or 2 faces with the same direction, i.e. inconsistent winding) is
//!    *cut*: each use becomes its own boundary edge. Counted in
//!    [`BuildReport::nonmanifold_edges`].
//! 4. **Vertex fans**: after pairing, the faces around each vertex form one or
//!    more fans. Every fan beyond the first gets its own copy of the vertex
//!    (same position), so every vertex ends up with a single disk or
//!    half-disk neighbourhood. Counted in [`BuildReport::split_vertices`].
//!
//! [`BuildReport::vertex_origin`] maps every output vertex (copies included)
//! back to its input index, so callers can carry per-vertex data across;
//! [`BuildReport::corner_origin`] does the same for face corners.

use super::{HalfEdge, Mesh, DEAD, NONE};
use crate::math::Point3;
use std::borrow::Cow;
use std::fmt;

/// Why a polygon soup could not be turned into a mesh.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum BuildError {
    /// A face references a vertex index `>= positions.len()`.
    IndexOutOfRange {
        /// Input face index.
        face: usize,
        /// The offending vertex index.
        index: u32,
    },
    /// A position has a NaN or infinite coordinate.
    NonFinitePosition {
        /// Input vertex index.
        vertex: usize,
    },
    /// A triangle index list whose length is not a multiple of 3.
    BadIndexCount(usize),
    /// More elements than `u32` handles can address.
    TooLarge,
}

impl fmt::Display for BuildError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            BuildError::IndexOutOfRange { face, index } => {
                write!(
                    f,
                    "face {face} references vertex {index}, which does not exist"
                )
            }
            BuildError::NonFinitePosition { vertex } => {
                write!(f, "vertex {vertex} has a non-finite coordinate")
            }
            BuildError::BadIndexCount(n) => {
                write!(f, "{n} triangle indices is not a multiple of 3")
            }
            BuildError::TooLarge => write!(f, "mesh too large for 32-bit handles"),
        }
    }
}
impl std::error::Error for BuildError {}

/// What the builder did to the input. All maps are indexed by output slot.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct BuildReport {
    /// Input vertex index of each output vertex (split copies share their origin).
    pub vertex_origin: Vec<u32>,
    /// Input face index of each output face.
    pub face_origin: Vec<u32>,
    /// Index into the flattened input corner list (face 0's corners, then
    /// face 1's, ...) for each half-edge slot; `u32::MAX` on boundary half-edges.
    pub corner_origin: Vec<u32>,
    /// Input faces dropped as degenerate (fewer than 3 distinct consecutive vertices).
    pub dropped_faces: Vec<u32>,
    /// Number of vertex copies created (repeated-in-face + extra fans).
    pub split_vertices: usize,
    /// Number of undirected input edges that were cut because they were not
    /// used exactly once in each direction.
    pub nonmanifold_edges: usize,
}

impl BuildReport {
    /// True if the input was a clean oriented 2-manifold (with boundary):
    /// nothing dropped, split or cut.
    pub fn is_clean(&self) -> bool {
        self.dropped_faces.is_empty() && self.split_vertices == 0 && self.nonmanifold_edges == 0
    }

    /// A list with one value per input vertex, for the output vertices: a
    /// copy gets the value of the vertex it was made from.
    pub(crate) fn carry<T: Copy>(&self, per_vertex: &[T]) -> Vec<T> {
        self.vertex_origin
            .iter()
            .map(|&v| per_vertex[v as usize])
            .collect()
    }
}

impl Mesh {
    /// Builds a mesh from positions and polygons (each a list of vertex
    /// indices, counter-clockwise when seen from outside). Accepts
    /// `&[Vec<u32>]`, `&[[u32; 3]]`, `&[[u32; 4]]`, ...
    ///
    /// Non-manifold input is repaired as described in the module docs; only
    /// invalid indices or non-finite positions are errors. The repair can add
    /// copies of vertices after the given ones: whoever has more values per
    /// vertex than the position takes them across with
    /// [`BuildReport::vertex_origin`] ([`Mesh::from_polygons_with_report`]).
    pub fn from_polygons<F: AsRef<[u32]>>(
        positions: &[Point3],
        faces: &[F],
    ) -> Result<Mesh, BuildError> {
        let (c, o) = flatten_faces(faces)?;
        build(positions, &c, &o, false, None).map(|(m, _)| m)
    }

    /// Like [`Mesh::from_polygons`], also returning a [`BuildReport`].
    pub fn from_polygons_with_report<F: AsRef<[u32]>>(
        positions: &[Point3],
        faces: &[F],
    ) -> Result<(Mesh, BuildReport), BuildError> {
        let (c, o) = flatten_faces(faces)?;
        build(positions, &c, &o, true, None).map(|(m, r)| (m, r.expect("report requested")))
    }

    /// Builds a mesh from a flat triangle index list (`indices.len() % 3 == 0`).
    pub fn from_triangles(positions: &[Point3], indices: &[u32]) -> Result<Mesh, BuildError> {
        let o = tri_offsets(indices)?;
        build(positions, indices, &o, false, None).map(|(m, _)| m)
    }

    /// Like [`Mesh::from_triangles`], also returning a [`BuildReport`].
    pub fn from_triangles_with_report(
        positions: &[Point3],
        indices: &[u32],
    ) -> Result<(Mesh, BuildReport), BuildError> {
        let o = tri_offsets(indices)?;
        build(positions, indices, &o, true, None).map(|(m, r)| (m, r.expect("report requested")))
    }

    /// Builds from flat corner indices plus face offsets (`offsets[f]..offsets[f+1]`
    /// are face `f`'s corners; `offsets[0] == 0`, last == `corners.len()`).
    pub fn from_flat_polygons(
        positions: &[Point3],
        corners: &[u32],
        offsets: &[u32],
    ) -> Result<(Mesh, BuildReport), BuildError> {
        build(positions, corners, offsets, true, None)
            .map(|(m, r)| (m, r.expect("report requested")))
    }

    /// [`Mesh::from_flat_polygons`] without the report (for builders whose
    /// faces need no origin maps).
    pub(crate) fn from_flat_polygons_no_report(
        positions: &[Point3],
        corners: &[u32],
        offsets: &[u32],
    ) -> Result<Mesh, BuildError> {
        build(positions, corners, offsets, false, None).map(|(m, _)| m)
    }

    /// [`Mesh::from_flat_polygons`] from owned positions (no copy), with
    /// the repair counts instead of a report (no origin maps are built).
    pub(crate) fn from_flat_polygons_counted(
        positions: Vec<Point3>,
        corners: &[u32],
        offsets: &[u32],
    ) -> Result<(Mesh, BuildCounts), BuildError> {
        build_counted(Cow::Owned(positions), corners, offsets, false, None).map(|(m, _, c)| (m, c))
    }

    /// Like [`Mesh::from_flat_polygons`], but an edge used by more than two
    /// faces is paired within face groups (`groups[f]` per input face) instead
    /// of cut, where each group uses it once in each direction.
    #[cfg(feature = "boolean")]
    pub(crate) fn from_flat_polygons_grouped(
        positions: &[Point3],
        corners: &[u32],
        offsets: &[u32],
        groups: &[u32],
    ) -> Result<(Mesh, BuildReport), BuildError> {
        build(positions, corners, offsets, true, Some(groups))
            .map(|(m, r)| (m, r.expect("report requested")))
    }

    /// Same result as [`Mesh::from_flat_polygons`] from owned positions, with
    /// the edge pairing given (`partner[c]`: the corner using corner `c`'s
    /// edge the other way, or `NONE`), as the builder would find it for a
    /// soup whose every edge is used once, or twice in opposite directions
    /// (the caller's promise: no edge is used three times or more). The
    /// pairing is checked to be symmetric and on opposite edges; if it is
    /// not, or the soup needs cleaning, the builder pairs the edges itself.
    #[cfg(feature = "modifiers")]
    pub(crate) fn from_flat_polygons_paired(
        positions: Vec<Point3>,
        corners: &[u32],
        offsets: &[u32],
        partner: &[u32],
    ) -> Result<(Mesh, BuildReport), BuildError> {
        build_counted_with(
            Cow::Owned(positions),
            corners,
            offsets,
            true,
            None,
            Some(partner),
        )
        .map(|(m, r, _)| (m, r.expect("report requested")))
    }

    /// Same result as [`Mesh::from_flat_polygons`] for a soup that is already
    /// a closed manifold, with its edge pairing given: the caller promises
    /// that every face has 3 or more distinct vertices, that `partner` is
    /// symmetric with each pair on one edge in opposite directions, and
    /// that each vertex's corners form one fan (a closed 2-manifold with no
    /// repeated edge, as solidify with rims makes from a valid mesh). Then
    /// the builder would neither clean, cut nor split anything, and the
    /// half-edges can be numbered directly. Every corner must be paired.
    /// Too many positions or corners and non-finite positions give the
    /// builder's errors.
    #[cfg(feature = "modifiers")]
    pub(crate) fn from_closed_paired(
        positions: Vec<Point3>,
        corners: &[u32],
        offsets: &[u32],
        partner: &[u32],
    ) -> Result<(Mesh, BuildReport), BuildError> {
        let nc = corners.len();
        let nf = offsets.len() - 1;
        if positions.len() >= (DEAD / 4) as usize || nc >= (DEAD / 4) as usize {
            return Err(BuildError::TooLarge);
        }
        if let Some(i) = positions
            .iter()
            .position(|p| !(p[0].is_finite() && p[1].is_finite() && p[2].is_finite()))
        {
            return Err(BuildError::NonFinitePosition { vertex: i });
        }
        assert_eq!(partner.len(), nc);
        debug_assert!(!partner.contains(&NONE));
        debug_assert!(pairing_holds(partner, corners, &{
            let mut cto = vec![0u32; nc];
            for f in 0..nf {
                let (s, e) = (offsets[f] as usize, offsets[f + 1] as usize);
                cto[s..e - 1].copy_from_slice(&corners[s + 1..e]);
                cto[e - 1] = corners[s];
            }
            cto
        }));
        // Half-edge numbering as the builder's: edges in order of their
        // first corner, the first corner's half-edge even.
        let mut c2h: Vec<u32> = vec![NONE; nc];
        let mut ne = 0u32;
        for c in 0..nc {
            if c2h[c] == NONE {
                c2h[c] = 2 * ne;
                c2h[partner[c] as usize] = 2 * ne + 1;
                ne += 1;
            }
        }
        let nh = 2 * ne as usize;
        let mut he = vec![
            HalfEdge {
                from: NONE,
                next: NONE,
                prev: NONE,
                face: NONE,
            };
            nh
        ];
        let mut corner_origin = vec![NONE; nh];
        let mut f_he = Vec::with_capacity(nf);
        for f in 0..nf {
            let (s, e) = (offsets[f] as usize, offsets[f + 1] as usize);
            debug_assert!(e - s >= 3);
            f_he.push(c2h[s]);
            for c in s..e {
                let cn = if c + 1 == e { s } else { c + 1 };
                let cp = if c == s { e - 1 } else { c - 1 };
                let h = c2h[c] as usize;
                he[h] = HalfEdge {
                    from: corners[c],
                    next: c2h[cn],
                    prev: c2h[cp],
                    face: f as u32,
                };
                corner_origin[h] = c as u32;
            }
        }
        // Each vertex's first corner (every fan is one closed fan).
        let nv = positions.len();
        let mut v_he = vec![NONE; nv];
        for c in (0..nc).rev() {
            v_he[corners[c] as usize] = c2h[c];
        }
        let report = BuildReport {
            vertex_origin: (0..nv as u32).collect(),
            face_origin: (0..nf as u32).collect(),
            corner_origin,
            dropped_faces: Vec::new(),
            split_vertices: 0,
            nonmanifold_edges: 0,
        };
        let mesh = Mesh {
            v_he,
            pos: positions,
            he,
            f_he,
            ..Mesh::default()
        };
        Ok((mesh, report))
    }

    /// [`Mesh::from_closed_paired`] for quads, without its report and with
    /// the least memory: `pair`, the edge pairing, is used up, and nothing
    /// else is allocated beside the mesh. The caller's promises are the same.
    pub(crate) fn from_closed_quads(
        positions: Vec<Point3>,
        corners: Vec<u32>,
        mut pair: Vec<u32>,
    ) -> Result<Mesh, BuildError> {
        const DONE: u32 = 1 << 31;
        let nc = corners.len();
        if positions.len() >= (DEAD / 4) as usize || nc >= (DEAD / 4) as usize {
            return Err(BuildError::TooLarge);
        }
        if let Some(vertex) = positions.iter().position(|p| !p.iter().all(|c| c.is_finite())) {
            return Err(BuildError::NonFinitePosition { vertex });
        }
        assert!(nc % 4 == 0 && pair.len() == nc);
        let after = |c: usize| c & !3 | (c + 1) & 3;
        debug_assert!((0..nc).all(|c| {
            let p = pair[c] as usize;
            pair[p] as usize == c && corners[p] == corners[after(c)] && corners[after(p)] == corners[c]
        }));
        // Corner to half-edge, in place: numbered as the builder does.
        let mut h = DONE;
        for c in 0..nc {
            if pair[c] & DONE == 0 {
                let p = pair[c] as usize;
                pair[c] = h;
                pair[p] = h + 1;
                h += 2;
            }
        }
        let half = |c: usize| pair[c] & !DONE;
        let blank = HalfEdge {
            from: NONE,
            next: NONE,
            prev: NONE,
            face: NONE,
        };
        let mut he = vec![blank; nc];
        let mut v_he = vec![NONE; positions.len()];
        for c in (0..nc).rev() {
            he[half(c) as usize] = HalfEdge {
                from: corners[c],
                next: half(after(c)),
                prev: half(c & !3 | (c + 3) & 3),
                face: (c / 4) as u32,
            };
            v_he[corners[c] as usize] = half(c);
        }
        Ok(Mesh {
            v_he,
            pos: positions,
            he,
            f_he: (0..nc / 4).map(|f| half(4 * f)).collect(),
            ..Mesh::default()
        })
    }

    /// Same result as [`Mesh::from_flat_polygons`], faster when the soup is
    /// `tiles` disjoint copies of its first tile: tile `k` has the positions
    /// `k * nv ..`, faces `k * nf ..` and corners equal to tile 0's plus
    /// `k * nv`, and tile 0 uses only its own vertices. Then only tile 0 is
    /// built and its mesh and report are repeated with shifted indices.
    /// Anything else (or a tile the builder had to repair) takes the plain
    /// build.
    #[cfg(feature = "modifiers")]
    pub(crate) fn from_flat_polygons_tiled(
        positions: Vec<Point3>,
        corners: &[u32],
        offsets: &[u32],
        tiles: usize,
    ) -> Result<(Mesh, BuildReport), BuildError> {
        match build_tiled(&positions, corners, offsets, tiles) {
            Some((mut mesh, report)) => {
                mesh.pos = positions;
                Ok((mesh, report))
            }
            None => Mesh::from_flat_polygons(&positions, corners, offsets),
        }
    }
}

/// The tiled build of [`Mesh::from_flat_polygons_tiled`] (positions left
/// empty for the caller to move in), or `None` when
/// the soup is not tiled, is invalid or needs repairs (the plain build then
/// gives the result or the error).
#[cfg(feature = "modifiers")]
fn build_tiled(
    positions: &[Point3],
    corners: &[u32],
    offsets: &[u32],
    tiles: usize,
) -> Option<(Mesh, BuildReport)> {
    let nf_in = offsets.len().checked_sub(1)?;
    if tiles < 2
        || positions.len() % tiles != 0
        || nf_in % tiles != 0
        || positions.len() >= (DEAD / 4) as usize
        || corners.len() >= (DEAD / 4) as usize
        || offsets.first() != Some(&0)
        || offsets.last().map(|&o| o as usize) != Some(corners.len())
    {
        return None;
    }
    let (nvt, nft) = (positions.len() / tiles, nf_in / tiles);
    let nct = offsets[nft] as usize;
    if nct * tiles != corners.len() {
        return None;
    }
    let (c0, o0) = (&corners[..nct], &offsets[..=nft]);
    if c0.iter().any(|&c| c as usize >= nvt)
        || !positions
            .iter()
            .all(|p| p[0].is_finite() && p[1].is_finite() && p[2].is_finite())
    {
        return None;
    }
    for k in 1..tiles {
        let (dc, dv) = ((k * nct) as u32, (k * nvt) as u32);
        let ok = offsets[k * nft..=(k + 1) * nft]
            .iter()
            .zip(o0)
            .all(|(&o, &o0)| o == o0 + dc)
            && corners[k * nct..(k + 1) * nct]
                .iter()
                .zip(c0)
                .all(|(&c, &c0)| c == c0 + dv);
        if !ok {
            return None;
        }
    }
    let (m0, r0) = build(&positions[..nvt], c0, o0, true, None).ok()?;
    let r0 = r0?;
    // A repaired tile (dropped faces, split vertices) shifts the numbering.
    if !r0.dropped_faces.is_empty() || r0.split_vertices != 0 || m0.v_he.len() != nvt {
        return None;
    }
    let (nh0, nf0) = (m0.he.len(), m0.f_he.len());
    let shift = |x: u32, d: usize| if x == NONE { NONE } else { x + d as u32 };
    let mut v_he = Vec::with_capacity(nvt * tiles);
    let mut he = Vec::with_capacity(nh0 * tiles);
    let mut f_he = Vec::with_capacity(nf0 * tiles);
    let mut corner_origin = Vec::with_capacity(nh0 * tiles);
    for k in 0..tiles {
        let (dv, dh, df, dc) = (k * nvt, k * nh0, k * nf0, k * nct);
        v_he.extend(m0.v_he.iter().map(|&h| shift(h, dh)));
        he.extend(m0.he.iter().map(|x| HalfEdge {
            from: shift(x.from, dv),
            next: shift(x.next, dh),
            prev: shift(x.prev, dh),
            face: shift(x.face, df),
        }));
        f_he.extend(m0.f_he.iter().map(|&h| h + dh as u32));
        corner_origin.extend(r0.corner_origin.iter().map(|&c| shift(c, dc)));
    }
    let n = |x: usize| (0..x as u32).collect::<Vec<u32>>();
    let report = BuildReport {
        vertex_origin: n(nvt * tiles),
        face_origin: n(nf0 * tiles),
        corner_origin,
        dropped_faces: Vec::new(),
        split_vertices: 0,
        nonmanifold_edges: r0.nonmanifold_edges * tiles,
    };
    let mesh = Mesh {
        v_he,
        he,
        f_he,
        ..Mesh::default()
    };
    Some((mesh, report))
}

fn tri_offsets(indices: &[u32]) -> Result<Vec<u32>, BuildError> {
    if indices.len() % 3 != 0 {
        return Err(BuildError::BadIndexCount(indices.len()));
    }
    if indices.len() >= (DEAD / 2) as usize {
        return Err(BuildError::TooLarge);
    }
    Ok((0..=indices.len() as u32 / 3).map(|i| i * 3).collect())
}

fn flatten_faces<F: AsRef<[u32]>>(faces: &[F]) -> Result<(Vec<u32>, Vec<u32>), BuildError> {
    let total: usize = faces.iter().map(|f| f.as_ref().len()).sum();
    if total >= (DEAD / 2) as usize {
        return Err(BuildError::TooLarge);
    }
    let mut c = Vec::with_capacity(total);
    let mut o = Vec::with_capacity(faces.len() + 1);
    o.push(0);
    for f in faces {
        c.extend_from_slice(f.as_ref());
        o.push(c.len() as u32);
    }
    Ok((c, o))
}

/// Repair counts of a build, available with or without a [`BuildReport`].
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct BuildCounts {
    /// Input faces dropped as degenerate.
    pub dropped_faces: usize,
    /// Vertex copies created (repeated-in-face + extra fans).
    pub split_vertices: usize,
    /// Undirected input edges cut.
    pub nonmanifold_edges: usize,
    /// Boundary half-edges (one per unpaired face corner).
    pub boundary_half_edges: usize,
}

/// Below this many vertices the fan check runs on one thread (rayon's
/// fork/join costs more than the work). Tests use a small value so both
/// paths run.
#[cfg(all(feature = "rayon", not(test)))]
const PAR_MIN_VERTS: usize = 16_384;
#[cfg(all(feature = "rayon", test))]
const PAR_MIN_VERTS: usize = 32;

/// `groups`: optional group id per input face. An edge used by more than two
/// faces is normally cut; with groups, its uses are paired within each group
/// that has exactly one use in each direction (e.g. two solids touching along
/// an edge stay two closed sheets). Only used by `ops::boolean`.
pub(crate) fn build(
    positions: &[Point3],
    corners: &[u32],
    offsets: &[u32],
    want_report: bool,
    groups: Option<&[u32]>,
) -> Result<(Mesh, Option<BuildReport>), BuildError> {
    build_counted(
        Cow::Borrowed(positions),
        corners,
        offsets,
        want_report,
        groups,
    )
    .map(|(m, r, _)| (m, r))
}

/// True if every face has 3 to 8 corners, all distinct: then the cleaning
/// pass (steps 1 and 2) would leave the soup exactly as it is.
fn faces_clean(corners: &[u32], offsets: &[u32], tri: bool) -> bool {
    if tri {
        return corners
            .chunks_exact(3)
            .all(|t| t[0] != t[1] && t[1] != t[2] && t[0] != t[2]);
    }
    offsets.windows(2).all(|w| {
        let f = &corners[w[0] as usize..w[1] as usize];
        (3..=8).contains(&f.len()) && (1..f.len()).all(|i| !f[..i].contains(&f[i]))
    })
}

/// [`build`] taking the positions by value when the caller has them owned,
/// and also returning the repair counts (which need no report).
pub(crate) fn build_counted(
    positions: Cow<'_, [Point3]>,
    corners: &[u32],
    offsets: &[u32],
    want_report: bool,
    groups: Option<&[u32]>,
) -> Result<(Mesh, Option<BuildReport>, BuildCounts), BuildError> {
    build_counted_with(positions, corners, offsets, want_report, groups, None)
}

/// [`build_counted`] with an optional known edge pairing (see
/// [`Mesh::from_flat_polygons_paired`]).
fn build_counted_with(
    positions: Cow<'_, [Point3]>,
    corners: &[u32],
    offsets: &[u32],
    want_report: bool,
    groups: Option<&[u32]>,
    known: Option<&[u32]>,
) -> Result<(Mesh, Option<BuildReport>, BuildCounts), BuildError> {
    let np = positions.len();
    if np >= (DEAD / 4) as usize || corners.len() >= (DEAD / 4) as usize {
        return Err(BuildError::TooLarge);
    }
    let nf_in = offsets.len().saturating_sub(1);
    if offsets.first().is_some_and(|&o| o != 0)
        || offsets.last().is_some_and(|&o| o as usize != corners.len())
        || offsets.windows(2).any(|w| w[0] > w[1])
    {
        return Err(BuildError::BadIndexCount(corners.len()));
    }
    for (i, p) in positions.iter().enumerate() {
        if !(p[0].is_finite() && p[1].is_finite() && p[2].is_finite()) {
            return Err(BuildError::NonFinitePosition { vertex: i });
        }
    }
    // One pass over the corners; only on failure look for the face.
    if corners.iter().any(|&c| c as usize >= np) {
        for f in 0..nf_in {
            for &c in &corners[offsets[f] as usize..offsets[f + 1] as usize] {
                if c as usize >= np {
                    return Err(BuildError::IndexOutOfRange { face: f, index: c });
                }
            }
        }
    }

    // --- 1+2: clean faces ------------------------------------------------
    // All triangles (offsets 0, 3, 6, ...): corner arithmetic below.
    let tri = offsets
        .iter()
        .enumerate()
        .all(|(i, &o)| o as usize == 3 * i);
    let clean = !offsets.is_empty() && faces_clean(corners, offsets, tri);
    let mut pos = positions.into_owned();
    let mut vorig: Vec<u32> = if want_report {
        (0..np as u32).collect()
    } else {
        Vec::new()
    };
    let mut forig: Vec<u32> = Vec::new();
    // `None`: corner c of the cleaned soup is input corner c.
    let mut corig: Option<Vec<u32>> = None;
    let mut dropped: Vec<u32> = Vec::new();
    let mut split_vertices = 0usize;
    let (fv, foff): (Cow<'_, [u32]>, Cow<'_, [u32]>) = if clean {
        // Nothing to clean: the soup is used as it is.
        if want_report {
            forig = (0..nf_in as u32).collect();
        }
        (Cow::Borrowed(corners), Cow::Borrowed(offsets))
    } else {
        let mut fv: Vec<u32> = Vec::with_capacity(corners.len());
        let mut foff: Vec<u32> = Vec::with_capacity(nf_in + 1);
        foff.push(0);
        let mut co: Vec<u32> = Vec::new();
        let mut stamp: Vec<u32> = vec![u32::MAX; np];
        for f in 0..nf_in {
            let (a, b) = (offsets[f] as usize, offsets[f + 1] as usize);
            let start = fv.len();
            for (k, &v) in corners[a..b].iter().enumerate() {
                if fv.len() > start && fv[fv.len() - 1] == v {
                    continue;
                }
                fv.push(v);
                if want_report {
                    co.push((a + k) as u32);
                }
            }
            while fv.len() > start + 1 && fv[fv.len() - 1] == fv[start] {
                fv.pop();
                if want_report {
                    co.pop();
                }
            }
            if fv.len() - start < 3 {
                fv.truncate(start);
                if want_report {
                    co.truncate(start);
                }
                dropped.push(f as u32);
                continue;
            }
            for i in start..fv.len() {
                let v = fv[i] as usize;
                if stamp[v] == f as u32 {
                    let nv = pos.len() as u32;
                    pos.push(pos[v]);
                    if want_report {
                        vorig.push(vorig[v]);
                    }
                    stamp.push(f as u32);
                    fv[i] = nv;
                    split_vertices += 1;
                } else {
                    stamp[v] = f as u32;
                }
            }
            foff.push(fv.len() as u32);
            if want_report {
                forig.push(f as u32);
            }
        }
        corig = Some(co);
        (Cow::Owned(fv), Cow::Owned(foff))
    };
    let (fv, foff) = (&fv[..], &foff[..]);
    // Cleaning keeps an all-triangle soup all-triangle only if it changed
    // nothing; otherwise use the general corner walks.
    let tri = tri && clean;
    let nc = fv.len();
    let nf = foff.len() - 1;
    let nv0 = pos.len();

    // Target vertex of each corner's directed edge.
    let mut cto: Vec<u32> = vec![0; nc];
    if tri {
        for (t, f) in cto.chunks_exact_mut(3).zip(fv.chunks_exact(3)) {
            t.copy_from_slice(&[f[1], f[2], f[0]]);
        }
    } else {
        for f in 0..nf {
            let (s, e) = (foff[f] as usize, foff[f + 1] as usize);
            cto[s..e - 1].copy_from_slice(&fv[s + 1..e]);
            cto[e - 1] = fv[s];
        }
    }

    // --- 3: edge pairing (bucket by min endpoint, sort bucket by max) ----
    let given = known.filter(|p| groups.is_none() && clean && pairing_holds(p, fv, &cto));
    let mut partner: Vec<u32>;
    let nonmanifold_edges = if let Some(p) = given {
        partner = p.to_vec();
        0
    } else {
        let mut cnt: Vec<u32> = vec![0; nv0 + 1];
        for c in 0..nc {
            cnt[fv[c].min(cto[c]) as usize + 1] += 1;
        }
        for i in 0..nv0 {
            cnt[i + 1] += cnt[i];
        }
        partner = vec![NONE; nc];
        match groups {
            None => pair_edges_fast(fv, &cto, &cnt, &mut partner),
            Some(g) => pair_edges(fv, &cto, &cnt, &mut partner, |run, p| {
                pair_by_group(run, g, &forig, foff, fv, p)
            }),
        }
    };

    // Assign edges in corner order: each paired corner couple shares one
    // edge; each unpaired corner gets an edge with a boundary twin.
    let mut c2h: Vec<u32> = vec![NONE; nc];
    let mut ne: u32 = 0;
    let mut boundary_half_edges = 0usize;
    for c in 0..nc {
        if c2h[c] == NONE {
            c2h[c] = 2 * ne;
            if partner[c] != NONE {
                c2h[partner[c] as usize] = 2 * ne + 1;
            } else {
                boundary_half_edges += 1;
            }
            ne += 1;
        }
    }
    let nh = 2 * ne as usize;
    let blank = HalfEdge {
        from: NONE,
        next: NONE,
        prev: NONE,
        face: NONE,
    };
    let mut he: Vec<HalfEdge> = vec![blank; nh];
    if tri {
        for (f, (t, h)) in fv.chunks_exact(3).zip(c2h.chunks_exact(3)).enumerate() {
            let f = f as u32;
            he[h[0] as usize] = HalfEdge {
                from: t[0],
                next: h[1],
                prev: h[2],
                face: f,
            };
            he[h[1] as usize] = HalfEdge {
                from: t[1],
                next: h[2],
                prev: h[0],
                face: f,
            };
            he[h[2] as usize] = HalfEdge {
                from: t[2],
                next: h[0],
                prev: h[1],
                face: f,
            };
        }
    } else {
        for f in 0..nf {
            let (s, e) = (foff[f] as usize, foff[f + 1] as usize);
            for c in s..e {
                let cn = if c + 1 == e { s } else { c + 1 };
                let cp = if c == s { e - 1 } else { c - 1 };
                he[c2h[c] as usize] = HalfEdge {
                    from: fv[c],
                    next: c2h[cn],
                    prev: c2h[cp],
                    face: f as u32,
                };
            }
        }
    }
    if boundary_half_edges > 0 {
        for c in 0..nc {
            if partner[c] == NONE {
                let b = (c2h[c] ^ 1) as usize;
                he[b].from = cto[c];
            }
        }
    }
    drop(cto);

    // --- 4: vertex fans ----------------------------------------------------
    // A vertex whose corners all have paired edges and form one closed fan
    // (the common case: an interior vertex of a manifold) keeps its number
    // and gets its first corner's half-edge; nothing else changes for it.
    // That check is read-only and per vertex (parallel with rayon); only
    // the other vertices take the general fan walk below, in vertex order,
    // so the numbering of split copies is the same as walking every vertex.
    let mut first: Vec<u32> = vec![NONE; nv0];
    for (c, &v) in fv.iter().enumerate().rev() {
        first[v as usize] = c as u32;
    }
    let cprev: Vec<u32> = if tri {
        Vec::new()
    } else {
        let mut p = vec![0u32; nc];
        for f in 0..nf {
            let (s, e) = (foff[f] as usize, foff[f + 1] as usize);
            p[s] = (e - 1) as u32;
            for c in s + 1..e {
                p[c] = (c - 1) as u32;
            }
        }
        p
    };
    let prev = |c: u32| -> u32 {
        if tri {
            if c % 3 == 0 {
                c + 2
            } else {
                c - 1
            }
        } else {
            cprev[c as usize]
        }
    };
    // Length of the closed fan walked from v's first corner (0 for an
    // unused vertex), or NONE if the walk meets an unpaired edge. The walk
    // c -> partner(prev(c)) is injective, so it returns to its start or
    // stops at NONE. v is simple iff its fan covers all its corners.
    let fan = |v: usize| -> u32 {
        let c0 = first[v];
        if c0 == NONE {
            return 0;
        }
        let (mut c, mut k) = (c0, 0u32);
        loop {
            let t = partner[prev(c) as usize];
            if t == NONE {
                return NONE;
            }
            k += 1;
            if t == c0 {
                return k;
            }
            c = t;
        }
    };
    // Every fan length is at most its vertex's corner count, so the sum is
    // nc exactly when every vertex is simple.
    let fan_sum = |k: u32| if k == NONE { nc as u64 + 1 } else { k as u64 };
    #[cfg(feature = "rayon")]
    let total: u64 = if nv0 >= PAR_MIN_VERTS {
        use rayon::prelude::*;
        (0..nv0).into_par_iter().map(|v| fan_sum(fan(v))).sum()
    } else {
        (0..nv0).map(|v| fan_sum(fan(v))).sum()
    };
    #[cfg(not(feature = "rayon"))]
    let total: u64 = (0..nv0).map(|v| fan_sum(fan(v))).sum();
    let is_simple: Vec<bool> = if total == nc as u64 {
        Vec::new()
    } else {
        let mut deg: Vec<u32> = vec![0; nv0];
        for &v in fv {
            deg[v as usize] += 1;
        }
        (0..nv0).map(|v| fan(v) == deg[v]).collect()
    };
    drop(cprev);
    drop(partner);

    let mut v_he: Vec<u32> = vec![NONE; nv0];
    if total == nc as u64 {
        for (h, &c) in v_he.iter_mut().zip(&first) {
            if c != NONE {
                *h = c2h[c as usize];
            }
        }
    } else {
        let mut vcnt: Vec<u32> = vec![0; nv0 + 1];
        for &v in fv {
            vcnt[v as usize + 1] += 1;
        }
        for i in 0..nv0 {
            vcnt[i + 1] += vcnt[i];
        }
        let mut vout: Vec<u32> = vec![0; nc];
        {
            let mut fill = vcnt.clone();
            for c in 0..nc {
                let v = fv[c] as usize;
                vout[fill[v] as usize] = c2h[c];
                fill[v] += 1;
            }
        }
        let mut visited: Vec<bool> = vec![false; nh];
        for v in 0..nv0 {
            if is_simple[v] {
                if first[v] != NONE {
                    v_he[v] = c2h[first[v] as usize];
                }
                continue;
            }
            let mut first_fan = true;
            for &h0 in &vout[vcnt[v] as usize..vcnt[v + 1] as usize] {
                if visited[h0 as usize] {
                    continue;
                }
                let vid = if first_fan {
                    v as u32
                } else {
                    let nv = pos.len() as u32;
                    pos.push(pos[v]);
                    if want_report {
                        vorig.push(vorig[v]);
                    }
                    v_he.push(NONE);
                    split_vertices += 1;
                    nv
                };
                first_fan = false;
                // Walk forwards (h -> twin(prev(h))) from h0: back at h0 means a
                // closed fan (interior vertex), a boundary twin ends an open one.
                let mut h = h0;
                let (last, closed) = loop {
                    visited[h as usize] = true;
                    he[h as usize].from = vid;
                    let t = he[h as usize].prev ^ 1;
                    if he[t as usize].face == NONE {
                        break (h, false);
                    }
                    if t == h0 {
                        break (h, true);
                    }
                    h = t;
                };
                let mut start = h0;
                if !closed {
                    // Walk backwards (h -> next(twin(h))) to the fan's start and
                    // cover the part before h0.
                    loop {
                        let t = (start ^ 1) as usize;
                        if he[t].face == NONE {
                            break;
                        }
                        start = he[t].next;
                    }
                    let mut h = start;
                    while h != h0 {
                        visited[h as usize] = true;
                        he[h as usize].from = vid;
                        h = he[h as usize].prev ^ 1;
                    }
                }
                if closed {
                    v_he[vid as usize] = start;
                } else {
                    let bo = he[last as usize].prev ^ 1;
                    let bi = start ^ 1;
                    he[bo as usize].from = vid;
                    he[bi as usize].next = bo;
                    he[bo as usize].prev = bi;
                    v_he[vid as usize] = bo;
                }
            }
        }
    }
    drop(first);
    drop(is_simple);

    let f_he: Vec<u32> = if tri {
        c2h.iter().step_by(3).copied().collect()
    } else {
        (0..nf).map(|f| c2h[foff[f] as usize]).collect()
    };
    let counts = BuildCounts {
        dropped_faces: dropped.len(),
        split_vertices,
        nonmanifold_edges,
        boundary_half_edges,
    };
    let report = if want_report {
        let mut corner_origin = vec![NONE; nh];
        match &corig {
            Some(co) => {
                for c in 0..nc {
                    corner_origin[c2h[c] as usize] = co[c];
                }
            }
            None => {
                for (c, &h) in c2h.iter().enumerate() {
                    corner_origin[h as usize] = c as u32;
                }
            }
        }
        Some(BuildReport {
            vertex_origin: vorig,
            face_origin: forig,
            corner_origin,
            dropped_faces: dropped,
            split_vertices,
            nonmanifold_edges,
        })
    } else {
        None
    };
    let mesh = Mesh {
        v_he,
        pos,
        he,
        f_he,
        ..Mesh::default()
    };
    Ok((mesh, report, counts))
}

/// True if `p` is a consistent pairing: symmetric, each pair on one edge in
/// opposite directions. That it is the pairing [`pair_edges_fast`] would
/// find (no edge used a third time) is the caller's promise.
fn pairing_holds(p: &[u32], fv: &[u32], cto: &[u32]) -> bool {
    p.len() == fv.len()
        && p.iter().enumerate().all(|(c, &q)| {
            q == NONE || {
                let q = q as usize;
                q < p.len() && p[q] as usize == c && fv[q] == cto[c] && cto[q] == fv[c]
            }
        })
}

/// [`pair_edges`] without face groups, where the order of an edge's uses
/// does not matter (only runs of exactly two are paired, symmetrically):
/// each bucket entry carries its max endpoint and direction in one `u64`
/// key, so the sort and the run scan never look up the corner arrays.
fn pair_edges_fast(fv: &[u32], cto: &[u32], cnt: &[u32], partner: &mut [u32]) -> usize {
    let nc = fv.len();
    // Corner ids fit in 30 bits (the builder caps corners at DEAD / 4).
    const DIR: u64 = 1 << 31;
    let mut bucket: Vec<u64> = vec![0; nc];
    let mut fill = cnt.to_vec();
    for c in 0..nc {
        let (a, b) = (fv[c], cto[c]);
        let (lo, hi, dir) = if a < b { (a, b, 0) } else { (b, a, DIR) };
        let slot = &mut fill[lo as usize];
        bucket[*slot as usize] = ((hi as u64) << 32) | dir | c as u64;
        *slot += 1;
    }
    drop(fill);
    let mut nonmanifold = 0;
    for w in cnt.windows(2) {
        let bk = &mut bucket[w[0] as usize..w[1] as usize];
        match bk.len() {
            0 | 1 => continue,
            2 => {}
            _ => bk.sort_unstable(),
        }
        let mut i = 0;
        while i < bk.len() {
            let h = bk[i] >> 32;
            let mut j = i + 1;
            while j < bk.len() && bk[j] >> 32 == h {
                j += 1;
            }
            if j - i == 2 {
                // Opposite directions (fv[c0] != fv[c1]): a manifold edge.
                if (bk[i] ^ bk[i + 1]) & DIR != 0 {
                    let c0 = (bk[i] & (DIR - 1)) as usize;
                    let c1 = (bk[i + 1] & (DIR - 1)) as usize;
                    partner[c0] = c1 as u32;
                    partner[c1] = c0 as u32;
                } else {
                    nonmanifold += 1;
                }
            } else if j - i > 2 {
                nonmanifold += 1;
            }
            i = j;
        }
    }
    nonmanifold
}

/// Pairs the corners of each undirected edge used exactly once in each
/// direction (`partner`); returns the number of edges left cut. Buckets are
/// by min endpoint (`cnt`, CSR offsets), each sorted by max endpoint. An
/// edge used more than twice is handed to `multi` (its uses, in bucket
/// order), which pairs what it can and says whether all were paired.
fn pair_edges(
    fv: &[u32],
    cto: &[u32],
    cnt: &[u32],
    partner: &mut [u32],
    mut multi: impl FnMut(&[u32], &mut [u32]) -> bool,
) -> usize {
    let nc = fv.len();
    let mut bucket: Vec<u32> = vec![0; nc];
    let mut fill = cnt.to_vec();
    for c in 0..nc {
        let k = fv[c].min(cto[c]) as usize;
        bucket[fill[k] as usize] = c as u32;
        fill[k] += 1;
    }
    drop(fill);
    let mut nonmanifold = 0;
    for w in cnt.windows(2) {
        let bk = &mut bucket[w[0] as usize..w[1] as usize];
        if bk.len() < 2 {
            continue;
        }
        let hi = |c: u32| fv[c as usize].max(cto[c as usize]);
        bk.sort_unstable_by_key(|&c| hi(c));
        let mut i = 0;
        while i < bk.len() {
            let h = hi(bk[i]);
            let mut j = i + 1;
            while j < bk.len() && hi(bk[j]) == h {
                j += 1;
            }
            if j - i == 2 {
                let (c0, c1) = (bk[i] as usize, bk[i + 1] as usize);
                if fv[c0] != fv[c1] {
                    partner[c0] = c1 as u32;
                    partner[c1] = c0 as u32;
                } else {
                    nonmanifold += 1;
                }
            } else if j - i > 2 && !multi(&bk[i..j], partner) {
                nonmanifold += 1;
            }
            i = j;
        }
    }
    nonmanifold
}

/// Pairs the uses `run` of one undirected edge within face groups: a group
/// with exactly one use in each direction becomes one manifold edge. Returns
/// true if every use was paired.
fn pair_by_group(
    run: &[u32],
    groups: &[u32],
    forig: &[u32],
    foff: &[u32],
    fv: &[u32],
    partner: &mut [u32],
) -> bool {
    let group = |c: u32| {
        // Face of corner c (cleaned numbering), then its input face's group.
        let f = foff.partition_point(|&o| o <= c) - 1;
        let fin = forig.get(f).map_or(f, |&x| x as usize);
        groups.get(fin).copied().unwrap_or(u32::MAX)
    };
    let mut all = true;
    for (k, &c) in run.iter().enumerate() {
        if partner[c as usize] != NONE {
            continue;
        }
        let g = group(c);
        let same: Vec<u32> = run[k..]
            .iter()
            .copied()
            .filter(|&x| group(x) == g)
            .collect();
        if same.len() == 2 && fv[same[0] as usize] != fv[same[1] as usize] {
            partner[same[0] as usize] = same[1];
            partner[same[1] as usize] = same[0];
        } else {
            all = false;
        }
    }
    all
}

#[cfg(test)]
#[path = "build_equiv.rs"]
mod equiv;

#[cfg(test)]
mod tests {
    use super::*;
    use crate::VertId;

    fn quad_positions() -> Vec<Point3> {
        vec![
            [0.0, 0.0, 0.0],
            [1.0, 0.0, 0.0],
            [1.0, 1.0, 0.0],
            [0.0, 1.0, 0.0],
            [2.0, 0.0, 0.0],
            [2.0, 1.0, 0.0],
        ]
    }

    #[test]
    fn two_quads() {
        let m = Mesh::from_polygons(&quad_positions(), &[[0u32, 1, 2, 3], [1, 4, 5, 2]]).unwrap();
        m.validate().unwrap();
        assert_eq!((m.num_vertices(), m.num_edges(), m.num_faces()), (6, 7, 2));
        assert_eq!(m.euler_characteristic(), 1);
        assert_eq!(m.boundary_loops().len(), 1);
    }

    #[test]
    fn errors() {
        assert_eq!(
            Mesh::from_polygons(&quad_positions(), &[[0u32, 1, 9]]),
            Err(BuildError::IndexOutOfRange { face: 0, index: 9 })
        );
        let mut p = quad_positions();
        p[2][1] = f32::NAN;
        assert!(matches!(
            Mesh::from_polygons(&p, &[[0u32, 1, 2]]),
            Err(BuildError::NonFinitePosition { vertex: 2 })
        ));
        assert!(matches!(
            Mesh::from_triangles(&quad_positions(), &[0, 1]),
            Err(BuildError::BadIndexCount(2))
        ));
    }

    #[test]
    fn degenerate_and_repeated() {
        let faces: Vec<Vec<u32>> = vec![vec![0, 0, 1], vec![0, 1, 1, 2, 0], vec![0, 1, 2, 1, 3]];
        let (m, r) = Mesh::from_polygons_with_report(&quad_positions(), &faces).unwrap();
        m.validate().unwrap();
        assert_eq!(r.dropped_faces, vec![0]);
        assert_eq!(m.num_faces(), 2);
        assert!(r.split_vertices >= 1);
    }

    #[test]
    fn nonmanifold_edge_three_faces() {
        // Three triangles sharing edge 0-1 (a "hem" fin).
        let p: Vec<Point3> = vec![
            [0.0, 0.0, 0.0],
            [1.0, 0.0, 0.0],
            [0.5, 1.0, 0.0],
            [0.5, -1.0, 0.0],
            [0.5, 0.0, 1.0],
        ];
        let (m, r) =
            Mesh::from_polygons_with_report(&p, &[[0u32, 1, 2], [1, 0, 3], [0, 1, 4]]).unwrap();
        m.validate().unwrap();
        assert_eq!(m.num_faces(), 3);
        assert_eq!(r.nonmanifold_edges, 1);
        // Each face is now its own shell; vertices 0 and 1 got split.
        assert_eq!(m.shells().len(), 3);
        assert_eq!(r.vertex_origin.len(), m.vertex_slots());
        for v in m.vertices() {
            let o = r.vertex_origin[v.index()] as usize;
            assert_eq!(m.position(v), p[o]);
        }
    }

    #[test]
    fn bowtie_vertex_split() {
        let p: Vec<Point3> = vec![
            [0.0, 0.0, 0.0],
            [1.0, 1.0, 0.0],
            [-1.0, 1.0, 0.0],
            [1.0, -1.0, 0.0],
            [-1.0, -1.0, 0.0],
        ];
        let (m, r) = Mesh::from_polygons_with_report(&p, &[[0u32, 1, 2], [0, 4, 3]]).unwrap();
        m.validate().unwrap();
        assert_eq!(r.split_vertices, 1);
        assert_eq!(m.num_vertices(), 6);
        assert_eq!(m.valence(VertId(0)), 2);
    }

    #[test]
    fn flipped_neighbour_is_cut() {
        let (m, r) = Mesh::from_polygons_with_report(
            &quad_positions(),
            &[[0u32, 1, 2], [0, 2, 3], [0, 1, 3]],
        )
        .unwrap();
        m.validate().unwrap();
        assert!(r.nonmanifold_edges >= 1);
    }

    #[test]
    fn corner_origin_maps() {
        let (m, r) = Mesh::from_polygons_with_report(
            &quad_positions(),
            &[vec![0u32, 1, 2, 3], vec![1, 4, 5, 2]],
        )
        .unwrap();
        for f in m.faces() {
            for h in m.face_halfedges(f) {
                let c = r.corner_origin[h.index()];
                let flat = [0u32, 1, 2, 3, 1, 4, 5, 2];
                assert_eq!(flat[c as usize], m.from_vertex(h).raw());
            }
        }
    }
}
