//! Bridge two boundary loops with a band of faces (what Blender's Bridge
//! Edge Loops does, written from its manual: number of cuts, twist).
//!
//! The loops are open boundaries of the mesh. The band runs from loop A to
//! loop B, oriented like the faces next to A, so a tube cut in two is
//! closed again with consistent normals. With equal vertex counts the band
//! is quads, the pairing rotated to the offset with the least summed
//! squared distance (plus `twist`; loops over 512 vertices compare 256
//! pairs spread along the loop per offset); `cuts` adds rings between the loops by
//! linear interpolation. With unequal counts the two loops are zipped by
//! their normalised arc length into triangles (quads between cut rings).
//!
//! [`bridge_chains`] joins two open runs of boundary edges the same way.
//! [`BridgeOptions`] also curves the band ([`BridgeCurve`]: an elbow
//! between two pipe ends, a smooth continuation of both surfaces), bulges or
//! pinches it (`profile`), or welds the two loops instead (`merge`).
//!
//! New faces copy the face layers of the face next to their A edge; new
//! vertices interpolate vertex layers and skin weights between the paired
//! loop vertices. Corner layers (UVs, colours): a band corner on a loop
//! takes the value the old face across that loop edge has there (each side
//! of a UV seam keeps its own); corners on the cut rings interpolate their
//! column's corners on the two loops.

mod band;

pub use band::bridge_chains;

use super::fill_loops::{inherit_face_layers, CornerSources};
use super::proportional::Falloff;
use super::util::{blend_weights, lerp_layers, lerp_value};
use crate::handles::{FaceId, HalfEdgeId, VertId};
use crate::math::{add, length, scale, sub, Scalar};
use crate::mesh::Mesh;
use std::fmt;

/// Most cuts [`bridge_loops`] accepts.
pub const MAX_BRIDGE_CUTS: u32 = 64;

/// The path the cut rings take from one loop to the other.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum BridgeCurve {
    /// Straight lines.
    #[default]
    Linear,
    /// Curves leaving each loop along its axis: between two pipe ends an
    /// elbow (circular arcs where they fit).
    Path,
    /// Curves going on in the direction of the faces beside each vertex.
    Surface,
}

/// Options of [`bridge_loops`], [`bridge_faces`] and [`bridge_chains`].
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct BridgeOptions {
    /// Rings of vertices added between the loops.
    pub cuts: u32,
    /// Extra rotation of the pairing, in vertices (equal counts only).
    pub twist: i32,
    /// The path of the cut rings.
    pub curve: BridgeCurve,
    /// Length of the curves' handles (1: circular arcs where they fit, 0:
    /// straight).
    pub smoothness: Scalar,
    /// Scales the cut rings about their centres by `1 + profile * shape`,
    /// `shape` going from 0 at the loops to 1 in the middle.
    pub profile: Scalar,
    /// The shape of `profile`.
    pub profile_shape: Falloff,
    /// Weld the loops (equal counts) at this fraction of the way from A to
    /// B instead of adding a band.
    pub merge: Option<Scalar>,
}

impl Default for BridgeOptions {
    fn default() -> Self {
        BridgeOptions {
            cuts: 0,
            twist: 0,
            curve: BridgeCurve::Linear,
            smoothness: 1.0,
            profile: 0.0,
            profile_shape: Falloff::Smooth,
            merge: None,
        }
    }
}

impl BridgeOptions {
    fn check(&self) -> Result<(), BridgeError> {
        let ok = self.smoothness.is_finite()
            && self.profile.is_finite()
            && self.merge.is_none_or(|m| m.is_finite());
        ok.then_some(()).ok_or(BridgeError::NotFinite)
    }
}

/// What [`bridge_loops`] made.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct BridgeResult {
    /// The band's faces, ring by ring from A.
    pub faces: Vec<FaceId>,
    /// Vertices of the cut rings.
    pub new_vertices: Vec<VertId>,
    /// Faces deleted first ([`bridge_faces`]: the two regions).
    pub removed_faces: usize,
    /// Vertex pairs welded ([`BridgeOptions::merge`]).
    pub merged: usize,
}

/// Why [`bridge_loops`] refused (the mesh is unchanged).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum BridgeError {
    /// A half-edge is not on an open boundary.
    NotBoundary,
    /// Both half-edges are on the same loop.
    SameLoop,
    /// More cuts than [`MAX_BRIDGE_CUTS`].
    Cuts,
    /// [`BridgeOptions::merge`] with these different vertex counts.
    MergeCounts(usize, usize),
    /// [`bridge_chains`]: the half-edges are not one open run of
    /// consecutive boundary edges.
    Chain,
    /// A number is not finite.
    NotFinite,
    /// The loops share a vertex, or a band face could not be added.
    Topology,
    /// [`bridge_faces`]: the faces form this many connected regions, not 2.
    Regions(usize),
    /// [`bridge_faces`]: a region's outline is not one simple loop of
    /// edges between two faces (a ring around a hole, an outline touching
    /// itself or an open boundary).
    Outline,
}

impl fmt::Display for BridgeError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            BridgeError::NotBoundary => write!(f, "the edge is not on an open boundary"),
            BridgeError::SameLoop => write!(f, "both edges are on the same boundary loop"),
            BridgeError::Cuts => write!(f, "at most {MAX_BRIDGE_CUTS} cuts"),
            BridgeError::MergeCounts(a, b) => write!(
                f,
                "merging needs loops with the same vertex count, not {a} and {b}"
            ),
            BridgeError::Chain => write!(
                f,
                "the edges are not one open run of consecutive boundary edges"
            ),
            BridgeError::NotFinite => write!(f, "numbers must be finite"),
            BridgeError::Topology => write!(f, "the loops touch, so no band can join them"),
            BridgeError::Regions(n) => write!(
                f,
                "the faces form {n} connected region(s); bridging faces needs exactly 2"
            ),
            BridgeError::Outline => write!(
                f,
                "a region's outline is not one simple loop inside the surface (a ring, an outline touching itself, or an open boundary)"
            ),
        }
    }
}

impl std::error::Error for BridgeError {}

#[inline]
fn pos(mesh: &Mesh, v: u32) -> crate::math::Point3 {
    mesh.pos[v as usize]
}

/// Vertices of the boundary loop through `h` (a boundary half-edge), in
/// boundary order.
fn loop_verts(mesh: &Mesh, h: HalfEdgeId) -> Vec<u32> {
    mesh.loop_halfedges(h)
        .map(|x| mesh.from_vertex(x).0)
        .collect()
}

/// Equal loops up to this length try every rotation against every pair.
const EXACT_ROTATION_LOOP: usize = 512;
/// Pairs a longer loop's rotation search compares (at most).
const ROTATION_SAMPLES: usize = 256;

/// `l` starting at its `k`-th vertex.
fn turned(l: &[u32], k: usize) -> Vec<u32> {
    (0..l.len()).map(|i| l[(i + k) % l.len()]).collect()
}

/// Best rotation of B against A (equal lengths), plus `twist`: the sum of
/// squared distances over every pair, or (long loops) over
/// ROTATION_SAMPLES pairs spread along A, so the search stays
/// O(n * samples).
fn best_turn(mesh: &Mesh, la: &[u32], lb: &[u32], twist: i32) -> usize {
    let n = la.len();
    let step = if n <= EXACT_ROTATION_LOOP {
        1
    } else {
        n.div_ceil(ROTATION_SAMPLES)
    };
    let mut best = (f64::INFINITY, 0usize);
    for off in 0..n {
        let mut s = 0.0f64;
        for i in (0..n).step_by(step) {
            let d = sub(pos(mesh, la[i]), pos(mesh, lb[(i + off) % n]));
            s += (d[0] as f64).powi(2) + (d[1] as f64).powi(2) + (d[2] as f64).powi(2);
            if s >= best.0 {
                break;
            }
        }
        if s < best.0 {
            best = (s, off);
        }
    }
    (best.1 as i64 + twist as i64).rem_euclid(n as i64) as usize
}

/// The vertex of B nearest to A's first.
fn nearest_start(mesh: &Mesh, la: &[u32], lb: &[u32]) -> usize {
    (0..lb.len())
        .min_by(|&i, &j| {
            length(sub(pos(mesh, lb[i]), pos(mesh, la[0])))
                .total_cmp(&length(sub(pos(mesh, lb[j]), pos(mesh, la[0]))))
                .then(i.cmp(&j))
        })
        .unwrap_or(0)
}

/// Joins the boundary loops through boundary half-edges `a` and `b` with a
/// band of faces (see the module docs).
pub fn bridge_loops(
    mesh: &mut Mesh,
    a: HalfEdgeId,
    b: HalfEdgeId,
    opts: &BridgeOptions,
) -> Result<BridgeResult, BridgeError> {
    for h in [a, b] {
        if !mesh.is_halfedge_alive(h) || !mesh.is_boundary_halfedge(h) {
            return Err(BridgeError::NotBoundary);
        }
    }
    if mesh.loop_halfedges(a).any(|x| x == b) {
        return Err(BridgeError::SameLoop);
    }
    let la = loop_verts(mesh, a);
    // B runs against A so every band face takes both boundary edges in
    // their own direction.
    let mut lb = loop_verts(mesh, b);
    lb.reverse();
    let mut all: Vec<u32> = la.iter().chain(&lb).copied().collect();
    all.sort_unstable();
    if all.windows(2).any(|w| w[0] == w[1]) {
        // The loops touch (or one passes through a vertex twice).
        return Err(BridgeError::Topology);
    }
    let (na, nb) = (la.len(), lb.len());
    if opts.cuts > MAX_BRIDGE_CUTS {
        return Err(BridgeError::Cuts);
    }
    opts.check()?;
    let curved = opts.cuts > 0 && (opts.curve != BridgeCurve::Linear || opts.profile != 0.0);
    if curved || opts.merge.is_some() || (opts.cuts > 0 && na != nb) {
        if let Some(at) = opts.merge {
            if na != nb {
                return Err(BridgeError::MergeCounts(na, nb));
            }
            let lb = turned(&lb, best_turn(mesh, &la, &lb, opts.twist));
            return band::merge(mesh, &la, &lb, at);
        }
        let (lb, pairs) = if na == nb {
            let lb = turned(&lb, best_turn(mesh, &la, &lb, opts.twist));
            (lb, (0..na).map(|i| (i, i)).collect())
        } else {
            let lb = turned(&lb, nearest_start(mesh, &la, &lb));
            let pairs = band::zip(mesh, &la, &lb, true);
            (lb, pairs)
        };
        return band::band(mesh, &la, &lb, &pairs, true, opts);
    }
    // Grow every array once, to size (no doubling of large arrays).
    if na == nb {
        let (n, k) = (na, opts.cuts as usize);
        mesh.reserve_grow(n * k, n * (2 * k + 1), n * (k + 1));
    } else {
        mesh.reserve_grow(0, na + nb, na + nb);
    }
    let mut res = BridgeResult::default();
    let corners = CornerSources::from_loops(mesh, [a, b]);
    let rings: Vec<Vec<u32>> = if na == nb {
        let n = na;
        let lb = turned(&lb, best_turn(mesh, &la, &lb, opts.twist));
        let mut rings = vec![la.clone()];
        let k = opts.cuts as usize;
        for c in 1..=k {
            let t = c as Scalar / (k + 1) as Scalar;
            let ring: Vec<u32> = (0..n)
                .map(|i| {
                    let (u, w) = (la[i], lb[i]);
                    let q = add(pos(mesh, u), scale(sub(pos(mesh, w), pos(mesh, u)), t));
                    let m = mesh.add_vertex(q).0;
                    lerp_layers(&mut mesh.vattrs, u as usize, w as usize, t, m as usize);
                    if let Some(sw) = &mut mesh.weights {
                        let (buf, nn) = blend_weights(sw, &[(u, 1.0 - t), (w, t)]);
                        sw.set(m as usize, &buf[..nn as usize])
                            .expect("valid blend");
                    }
                    res.new_vertices.push(VertId(m));
                    m
                })
                .collect();
            rings.push(ring);
        }
        rings.push(lb);
        rings
    } else {
        Vec::new()
    };
    let add = |mesh: &mut Mesh, vs: &[u32], res: &mut BridgeResult| -> bool {
        let ids: Vec<VertId> = vs.iter().map(|&v| VertId(v)).collect();
        match mesh.add_face(&ids) {
            Ok(f) => {
                inherit_face_layers(mesh, f);
                corners.apply(mesh, f);
                res.faces.push(f);
                true
            }
            Err(_) => false,
        }
    };
    let mut ok = true;
    if na == nb {
        let n = na;
        for r in 0..rings.len() - 1 {
            let (x, y) = (&rings[r], &rings[r + 1]);
            for i in 0..n {
                let j = (i + 1) % n;
                // x_i -> x_j is A's boundary direction; y runs alongside.
                ok &= add(mesh, &[x[i], x[j], y[j], y[i]], &mut res);
            }
        }
    } else {
        // Zip by normalised arc length; B starts at its vertex nearest a_0.
        let lb = turned(&lb, nearest_start(mesh, &la, &lb));
        let arc = |l: &[u32]| -> Vec<f64> {
            let mut acc = vec![0.0f64];
            let mut s = 0.0;
            for i in 0..l.len() {
                s += length(sub(pos(mesh, l[(i + 1) % l.len()]), pos(mesh, l[i]))) as f64;
                acc.push(s);
            }
            let tot = s.max(1e-30);
            acc.iter().map(|x| x / tot).collect()
        };
        let (ta, tb) = (arc(&la), arc(&lb));
        let (mut i, mut j) = (0usize, 0usize);
        while i < na || j < nb {
            let adv_a = j >= nb || (i < na && ta[i + 1] <= tb[j + 1]);
            if adv_a {
                ok &= add(mesh, &[la[i], la[(i + 1) % na], lb[j % nb]], &mut res);
                i += 1;
            } else {
                ok &= add(mesh, &[la[i % na], lb[(j + 1) % nb], lb[j]], &mut res);
                j += 1;
            }
            if !ok {
                break;
            }
        }
    }
    if ok && na == nb && rings.len() > 2 && !mesh.cattrs.layers.is_empty() {
        // Cut rings: each column's corners run linearly from its A face's
        // corners (on loop A, from the faces beside it) to its B face's.
        let (n, k) = (na, rings.len() - 2);
        let corner = |mesh: &Mesh, f: FaceId, at: u32| -> usize {
            mesh.face_halfedges(f)
                .find(|&h| mesh.from_vertex(h).0 == at)
                .expect("corner of a band face")
                .index()
        };
        for i in 0..n {
            let j = (i + 1) % n;
            let (fa, fb) = (res.faces[i], res.faces[k * n + i]);
            let (ai, aj) = (corner(mesh, fa, rings[0][i]), corner(mesh, fa, rings[0][j]));
            let (bi, bj) = (
                corner(mesh, fb, rings[k + 1][i]),
                corner(mesh, fb, rings[k + 1][j]),
            );
            for r in 0..=k {
                let f = res.faces[r * n + i];
                for (ring, t) in [(r, r), (r + 1, r + 1)] {
                    if ring == 0 || ring == k + 1 {
                        continue;
                    }
                    let t = t as Scalar / (k + 1) as Scalar;
                    let (hi, hj) = (
                        corner(mesh, f, rings[ring][i]),
                        corner(mesh, f, rings[ring][j]),
                    );
                    for (_, d) in &mut mesh.cattrs.layers {
                        lerp_value(d, ai, bi, t, hi);
                        lerp_value(d, aj, bj, t, hj);
                    }
                }
            }
        }
    }
    if !ok {
        // Not expected after the checks above; undo what was added (their
        // slots stay as tombstones).
        for &f in &res.faces {
            let _ = mesh.delete_face(f, false);
        }
        for &v in &res.new_vertices {
            let _ = mesh.delete_isolated_vertex(v);
        }
        return Err(BridgeError::Topology);
    }
    Ok(res)
}

/// A face region and its outline half-edges in loop order.
type Region = (Vec<FaceId>, Vec<HalfEdgeId>);

/// The outline of each connected region of `faces` (alive, deduplicated):
/// one half-edge list per region, regions in order of their lowest face
/// id, each outline in loop order. Errors as [`bridge_faces`].
fn region_outlines(mesh: &Mesh, faces: &[FaceId]) -> Result<Vec<Region>, BridgeError> {
    let mut inset = vec![u32::MAX; mesh.face_slots()];
    let mut fs: Vec<FaceId> = faces
        .iter()
        .copied()
        .filter(|&f| mesh.is_face_alive(f))
        .collect();
    fs.sort_unstable();
    fs.dedup();
    for &f in &fs {
        inset[f.index()] = u32::MAX - 1;
    }
    let mut regions: Vec<Region> = Vec::new();
    for &f0 in &fs {
        if inset[f0.index()] != u32::MAX - 1 {
            continue;
        }
        let r = regions.len() as u32;
        if r >= 2 {
            // Count the rest for the error.
            inset[f0.index()] = r;
            let mut stack = vec![f0];
            while let Some(f) = stack.pop() {
                for h in mesh.face_halfedges(f) {
                    if let Some(g) = mesh.face(h.twin()) {
                        if inset[g.index()] == u32::MAX - 1 {
                            inset[g.index()] = r;
                            stack.push(g);
                        }
                    }
                }
            }
            regions.push((Vec::new(), Vec::new()));
            continue;
        }
        inset[f0.index()] = r;
        let mut stack = vec![f0];
        let mut members = Vec::new();
        while let Some(f) = stack.pop() {
            members.push(f);
            for h in mesh.face_halfedges(f) {
                if let Some(g) = mesh.face(h.twin()) {
                    if inset[g.index()] == u32::MAX - 1 {
                        inset[g.index()] = r;
                        stack.push(g);
                    }
                }
            }
        }
        members.sort_unstable();
        regions.push((members, Vec::new()));
    }
    if regions.len() != 2 {
        return Err(BridgeError::Regions(regions.len()));
    }
    for (r, (members, outline)) in regions.iter_mut().enumerate() {
        // Outline half-edges: inside the region, the other side a face
        // outside it (an open boundary is refused).
        let mut out: Vec<HalfEdgeId> = Vec::new();
        for &f in members.iter() {
            for h in mesh.face_halfedges(f) {
                match mesh.face(h.twin()) {
                    None => return Err(BridgeError::Outline),
                    Some(g) if inset[g.index()] == r as u32 => {}
                    Some(_) => out.push(h),
                }
            }
        }
        if out.len() < 3 {
            return Err(BridgeError::Outline);
        }
        // One loop: every outline vertex starts exactly one outline
        // half-edge, is on no open boundary, and the walk covers them all.
        let mut by_from: Vec<(u32, HalfEdgeId)> =
            out.iter().map(|&h| (mesh.from_vertex(h).0, h)).collect();
        by_from.sort_unstable_by_key(|&(v, h)| (v, h));
        if by_from.windows(2).any(|w| w[0].0 == w[1].0) {
            return Err(BridgeError::Outline);
        }
        for &(v, _) in &by_from {
            if mesh
                .vertex_outgoing(VertId(v))
                .any(|h| mesh.is_boundary_halfedge(h) || mesh.is_boundary_halfedge(h.twin()))
            {
                return Err(BridgeError::Outline);
            }
        }
        let start = by_from[0].1;
        let mut walk = Vec::with_capacity(out.len());
        let mut h = start;
        loop {
            walk.push(h);
            let to = mesh.to_vertex(h).0;
            let Ok(k) = by_from.binary_search_by_key(&to, |&(v, _)| v) else {
                return Err(BridgeError::Outline);
            };
            h = by_from[k].1;
            if h == start || walk.len() > out.len() {
                break;
            }
        }
        if walk.len() != out.len() {
            return Err(BridgeError::Outline);
        }
        *outline = walk;
    }
    Ok(regions)
}

/// Deletes two face regions and bridges the holes they leave (Blender's
/// Bridge Edge Loops with faces selected: a tunnel through a box, a handle
/// between two patches). `faces` must form exactly two connected regions
/// (joined across edges), each with an outline of one simple loop inside
/// the surface; their inner vertices are deleted with them. The band is as
/// [`bridge_loops`] makes it. Refused (mesh unchanged) on
/// [`BridgeError::Regions`], [`BridgeError::Outline`],
/// [`BridgeError::Topology`] (the outlines share a vertex) and
/// [`BridgeError::Cuts`].
pub fn bridge_faces(
    mesh: &mut Mesh,
    faces: &[FaceId],
    opts: &BridgeOptions,
) -> Result<BridgeResult, BridgeError> {
    let regions = region_outlines(mesh, faces)?;
    let (oa, ob) = (&regions[0].1, &regions[1].1);
    let mut all: Vec<u32> = oa
        .iter()
        .chain(ob.iter())
        .map(|&h| mesh.from_vertex(h).0)
        .collect();
    all.sort_unstable();
    if all.windows(2).any(|w| w[0] == w[1]) {
        return Err(BridgeError::Topology);
    }
    if opts.cuts > MAX_BRIDGE_CUTS {
        return Err(BridgeError::Cuts);
    }
    opts.check()?;
    let (ha, hb) = (oa[0], ob[0]);
    // The region faces as they are (loop, corner half-edges), to put back
    // if the band is refused; their inner vertices go only on success.
    let saved: Vec<(FaceId, Vec<VertId>, Vec<HalfEdgeId>)> = regions
        .iter()
        .flat_map(|(members, _)| members.iter())
        .map(|&f| {
            let hs: Vec<HalfEdgeId> = mesh.face_halfedges(f).collect();
            let vs = hs.iter().map(|&h| mesh.from_vertex(h)).collect();
            (f, vs, hs)
        })
        .collect();
    for (f, _, _) in &saved {
        mesh.delete_face(*f, false).expect("alive region face");
    }
    match bridge_loops(mesh, ha, hb, opts) {
        Ok(mut r) => {
            for (_, vs, _) in &saved {
                for &v in vs {
                    if mesh.is_vertex_alive(v) && mesh.vertex_halfedge(v).is_none() {
                        mesh.delete_isolated_vertex(v).expect("isolated");
                    }
                }
            }
            r.removed_faces = saved.len();
            Ok(r)
        }
        Err(e) => {
            // bridge_loops took back what it added: put the regions back
            // (new face ids, the same values).
            for (f, vs, hs) in &saved {
                let nf = mesh.add_face(vs).expect("the original region face");
                for (_, d) in &mut mesh.fattrs.layers {
                    d.copy_value(f.index(), nf.index());
                }
                let nhs: Vec<HalfEdgeId> = mesh.face_halfedges(nf).collect();
                for (h, s) in nhs.into_iter().zip(hs) {
                    if h != *s {
                        for (_, d) in &mut mesh.cattrs.layers {
                            d.copy_value(s.index(), h.index());
                        }
                    }
                }
            }
            Err(e)
        }
    }
}

/// Faces [`bridge_faces`] leaves at most: the mesh's faces plus
/// `(cuts + 1)` times the outline edges of `faces` (an upper bound, cheap).
pub fn predict_bridge_faces_regions(mesh: &Mesh, faces: &[FaceId], cuts: u32) -> u64 {
    let mut inset = vec![false; mesh.face_slots()];
    for &f in faces {
        if mesh.is_face_alive(f) {
            inset[f.index()] = true;
        }
    }
    let mut outline = 0u64;
    for (i, _) in inset.iter().enumerate().filter(|(_, &x)| x) {
        for h in mesh.face_halfedges(FaceId(i as u32)) {
            if !mesh.face(h.twin()).is_some_and(|g| inset[g.index()]) {
                outline += 1;
            }
        }
    }
    (mesh.num_faces() as u64).saturating_add(outline.saturating_mul(cuts as u64 + 1))
}

/// Faces [`bridge_loops`] adds (for the face budget): `(cuts + 1) * n` for
/// equal loops of `n`, `(cuts + 1) * (na + nb)` otherwise.
pub fn predict_bridge_faces(na: usize, nb: usize, cuts: u32) -> u64 {
    if na == nb {
        (na as u64).saturating_mul(cuts as u64 + 1)
    } else {
        ((na + nb) as u64).saturating_mul(cuts as u64 + 1)
    }
}

#[cfg(test)]
mod tests;
