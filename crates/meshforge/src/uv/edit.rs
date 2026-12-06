//! Editing existing UVs: stitch islands together along seam edges, rotate
//! islands to the axes, and straighten UV points onto a line (Blender's
//! Stitch, Align Rotation and Align).
//!
//! Islands are the layer's own: faces joined by edges whose corners carry
//! bitwise identical UVs on both sides (as [`super::metrics`] counts them).
//! UVs are stored v down (glTF); rotations here act on the stored values,
//! which mirrors their sense but not the result (an axis stays an axis).

use super::UvError;
use crate::attr::AttrDomain;
use crate::handles::{EdgeId, FaceId, HalfEdgeId, VertId};
use crate::mesh::Mesh;

type P = [f64; 2];

/// Island pair and the corner pairs (one per side) of its stitched edges.
type IslandPair = ((u32, u32), Vec<(HalfEdgeId, HalfEdgeId)>);

fn layer_uv(mesh: &Mesh, layer: &str) -> Result<Vec<P>, UvError> {
    match mesh.attr(AttrDomain::Corner, layer) {
        None => Err(UvError::MissingLayer(layer.into())),
        Some(a) => a
            .as_vec2()
            .map(|v| v.iter().map(|p| [p[0] as f64, p[1] as f64]).collect())
            .ok_or_else(|| UvError::LayerKind(layer.into())),
    }
}

fn write_back(mesh: &mut Mesh, layer: &str, uv: &[P], touched: &[bool]) {
    let data = mesh
        .attr_mut(AttrDomain::Corner, layer)
        .and_then(|a| a.as_vec2_mut())
        .expect("checked");
    for (h, (p, &t)) in uv.iter().zip(touched).enumerate() {
        if t {
            data[h] = [p[0] as f32, p[1] as f32];
        }
    }
}

fn same(a: P, b: P) -> bool {
    (a[0] as f32).to_bits() == (b[0] as f32).to_bits()
        && (a[1] as f32).to_bits() == (b[1] as f32).to_bits()
}

fn find(p: &mut [u32], mut x: u32) -> u32 {
    while p[x as usize] != x {
        let g = p[p[x as usize] as usize];
        p[x as usize] = g;
        x = g;
    }
    x
}

/// Island id per face slot (`u32::MAX` for dead faces), numbered by the
/// smallest face id of each island.
fn islands(mesh: &Mesh, uv: &[P]) -> Vec<u32> {
    let mut parent: Vec<u32> = (0..mesh.face_slots() as u32).collect();
    for e in mesh.edges() {
        let h = e.halfedge(0);
        let t = h.twin();
        if let (Some(f), Some(g)) = (mesh.face(h), mesh.face(t)) {
            if same(uv[h.index()], uv[mesh.next(t).index()])
                && same(uv[mesh.next(h).index()], uv[t.index()])
            {
                let (a, b) = (find(&mut parent, f.raw()), find(&mut parent, g.raw()));
                if a != b {
                    parent[a.max(b) as usize] = a.min(b);
                }
            }
        }
    }
    (0..mesh.face_slots() as u32)
        .map(|f| {
            if mesh.is_face_alive(FaceId::new(f)) {
                find(&mut parent, f)
            } else {
                u32::MAX
            }
        })
        .collect()
}

/// Options for [`stitch`].
#[derive(Clone, Debug, PartialEq)]
pub struct StitchOptions {
    /// UV layer (`Vec2`, must exist). Default `uv0`.
    pub layer: String,
    /// Move whole islands rigidly (rotation + translation) so the stitched
    /// edges line up before their points are merged; `false` only merges
    /// the points (the islands stretch near the seam). Default true.
    pub snap_islands: bool,
    /// Clear the marked seam of every edge stitched. Default true.
    pub clear_seams: bool,
}

impl Default for StitchOptions {
    fn default() -> Self {
        StitchOptions {
            layer: crate::attr::UV0.into(),
            snap_islands: true,
            clear_seams: true,
        }
    }
}

/// What [`stitch`] did.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct StitchReport {
    /// Edges whose two sides now carry the same UVs.
    pub stitched_edges: usize,
    /// Islands moved rigidly onto a neighbour.
    pub moved_islands: usize,
    /// Edges skipped: on a boundary, already continuous, or joining two
    /// mirrored islands (which cannot be stitched without folding one).
    pub skipped_edges: usize,
}

/// Rigid (rotation + translation) least-squares map of `from` onto `to`.
fn rigid_fit(from: &[P], to: &[P]) -> Option<impl Fn(P) -> P> {
    let n = from.len().min(to.len());
    if n == 0 {
        return None;
    }
    let (mut cf, mut ct) = ([0.0; 2], [0.0; 2]);
    for i in 0..n {
        for k in 0..2 {
            cf[k] += from[i][k] / n as f64;
            ct[k] += to[i][k] / n as f64;
        }
    }
    let (mut re, mut im) = (0.0, 0.0);
    for i in 0..n {
        let a = [from[i][0] - cf[0], from[i][1] - cf[1]];
        let b = [to[i][0] - ct[0], to[i][1] - ct[1]];
        re += a[0] * b[0] + a[1] * b[1];
        im += a[0] * b[1] - a[1] * b[0];
    }
    let len = (re * re + im * im).sqrt();
    let (c, s) = if len > 0.0 {
        (re / len, im / len)
    } else {
        (1.0, 0.0)
    };
    if ![c, s, cf[0], cf[1], ct[0], ct[1]]
        .iter()
        .all(|x| x.is_finite())
    {
        return None;
    }
    Some(move |p: P| {
        let a = [p[0] - cf[0], p[1] - cf[1]];
        [ct[0] + c * a[0] - s * a[1], ct[1] + s * a[0] + c * a[1]]
    })
}

/// Signed UV area of an island (stored coordinates).
fn island_area(mesh: &Mesh, uv: &[P], faces: &[FaceId]) -> f64 {
    let mut a = 0.0;
    for &f in faces {
        let hs: Vec<HalfEdgeId> = mesh.face_halfedges(f).collect();
        for k in 1..hs.len().saturating_sub(1) {
            let (p, q, r) = (uv[hs[0].index()], uv[hs[k].index()], uv[hs[k + 1].index()]);
            a += 0.5 * ((q[0] - p[0]) * (r[1] - p[1]) - (r[0] - p[0]) * (q[1] - p[1]));
        }
    }
    a
}

/// Stitches the UV seams along `edges`: the two sides of each edge get the
/// same UVs (the midpoint of both), after (by default) the smaller island
/// of each pair is moved rigidly onto the other. Deterministic: island
/// pairs are joined in order of their first edge in `edges`.
pub fn stitch(
    mesh: &mut Mesh,
    edges: &[EdgeId],
    opts: &StitchOptions,
) -> Result<StitchReport, UvError> {
    for e in edges {
        if !mesh.is_edge_alive(*e) {
            return Err(UvError::BadSeam(e.raw()));
        }
    }
    let mut uv = layer_uv(mesh, &opts.layer)?;
    let island = islands(mesh, &uv);
    let mut report = StitchReport::default();
    let mut touched = vec![false; uv.len()];
    // Faces per island, and the merged-island union-find.
    let mut faces_of: std::collections::BTreeMap<u32, Vec<FaceId>> = Default::default();
    for f in mesh.faces() {
        faces_of.entry(island[f.index()]).or_default().push(f);
    }
    let mut group: std::collections::BTreeMap<u32, u32> =
        faces_of.keys().map(|&k| (k, k)).collect();
    let gfind = |g: &mut std::collections::BTreeMap<u32, u32>, mut x: u32| {
        while g[&x] != x {
            x = g[&x];
        }
        x
    };
    // Usable edges: interior and discontinuous.
    let mut todo: Vec<EdgeId> = Vec::new();
    for &e in edges {
        let h = e.halfedge(0);
        let t = h.twin();
        let ok = mesh.face(h).is_some()
            && mesh.face(t).is_some()
            && !(same(uv[h.index()], uv[mesh.next(t).index()])
                && same(uv[mesh.next(h).index()], uv[t.index()]));
        if ok {
            todo.push(e);
        } else {
            report.skipped_edges += 1;
        }
    }
    if opts.snap_islands {
        // Island pairs in first-seen order, with their corner pairs.
        let mut pairs: Vec<IslandPair> = Vec::new();
        for &e in &todo {
            let h = e.halfedge(0);
            let t = h.twin();
            let (a, b) = (
                island[mesh.face(h).expect("interior").index()],
                island[mesh.face(t).expect("interior").index()],
            );
            if a == b {
                continue;
            }
            // Corner of each side at the edge's two vertices: h at from(h),
            // next(t) at from(h); next(h) and t at to(h).
            let cp = [(h, mesh.next(t)), (mesh.next(h), t)];
            match pairs.iter_mut().find(|p| p.0 == (a, b) || p.0 == (b, a)) {
                Some(p) => {
                    if p.0 == (a, b) {
                        p.1.extend(cp);
                    } else {
                        p.1.extend(cp.map(|(x, y)| (y, x)));
                    }
                }
                None => pairs.push(((a, b), cp.to_vec())),
            }
        }
        for ((a, b), cps) in pairs {
            let (ga, gb) = (gfind(&mut group, a), gfind(&mut group, b));
            if ga == gb {
                continue;
            }
            // Move the smaller group onto the larger.
            let size = |g: u32, grp: &mut std::collections::BTreeMap<u32, u32>| -> usize {
                faces_of
                    .iter()
                    .filter(|(k, _)| gfind(grp, **k) == g)
                    .map(|(_, v)| v.len())
                    .sum()
            };
            let (sa, sb) = (size(ga, &mut group), size(gb, &mut group));
            let (keep, mover, cps): (u32, u32, Vec<(HalfEdgeId, HalfEdgeId)>) = if sb <= sa {
                (ga, gb, cps)
            } else {
                (gb, ga, cps.into_iter().map(|(x, y)| (y, x)).collect())
            };
            let mover_faces: Vec<FaceId> = faces_of
                .iter()
                .filter(|(k, _)| gfind(&mut group, **k) == mover)
                .flat_map(|(_, v)| v.iter().copied())
                .collect();
            let keep_faces: Vec<FaceId> = faces_of
                .iter()
                .filter(|(k, _)| gfind(&mut group, **k) == keep)
                .flat_map(|(_, v)| v.iter().copied())
                .collect();
            // Mirrored relative to each other: cannot snap rigidly.
            if island_area(mesh, &uv, &mover_faces) * island_area(mesh, &uv, &keep_faces) < 0.0 {
                continue;
            }
            let from: Vec<P> = cps.iter().map(|(_, m)| uv[m.index()]).collect();
            let to: Vec<P> = cps.iter().map(|(k, _)| uv[k.index()]).collect();
            let Some(fit) = rigid_fit(&from, &to) else {
                continue;
            };
            for &f in &mover_faces {
                for h in mesh.face_halfedges(f) {
                    uv[h.index()] = fit(uv[h.index()]);
                    touched[h.index()] = true;
                }
            }
            group.insert(mover, keep);
            report.moved_islands += 1;
        }
    }
    // Orientation of every face before any point moves (merging moves
    // points, which must not change which pairs count as mirrored).
    let orient: Vec<f64> = (0..mesh.face_slots() as u32)
        .map(|f| {
            let f = FaceId::new(f);
            if mesh.is_face_alive(f) {
                island_area(mesh, &uv, &[f])
            } else {
                0.0
            }
        })
        .collect();
    // Merge the points: per edge endpoint, both sides' values (and every
    // corner of the same islands around that vertex holding them) go to
    // their midpoint.
    for &e in &todo {
        let h = e.halfedge(0);
        let t = h.twin();
        let (fa, fb) = (
            mesh.face(h).expect("interior"),
            mesh.face(t).expect("interior"),
        );
        let mirrored = orient[fa.index()] * orient[fb.index()] < 0.0;
        if mirrored && opts.snap_islands {
            report.skipped_edges += 1;
            continue;
        }
        for (x, y) in [(h, mesh.next(t)), (mesh.next(h), t)] {
            let (px, py) = (uv[x.index()], uv[y.index()]);
            let mid = [0.5 * (px[0] + py[0]), 0.5 * (px[1] + py[1])];
            let v: VertId = mesh.from_vertex(x);
            let (ia, ib) = (island[fa.index()], island[fb.index()]);
            let ring: Vec<HalfEdgeId> = mesh
                .vertex_outgoing(v)
                .filter(|&c| mesh.face(c).is_some())
                .collect();
            for c in ring {
                let fi = island[mesh.face(c).expect("face").index()];
                let p = uv[c.index()];
                if (fi == ia && same(p, px)) || (fi == ib && same(p, py)) {
                    uv[c.index()] = mid;
                    touched[c.index()] = true;
                }
            }
        }
        report.stitched_edges += 1;
        if opts.clear_seams {
            mesh.set_seam(e, false);
        }
    }
    write_back(mesh, &opts.layer, &uv, &touched);
    Ok(report)
}

/// How [`align`] moves UVs.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum AlignMode {
    /// Rotate each island so its edges line up with the u and v axes
    /// (length-weighted, modulo 90 degrees); islands keep their centre.
    #[default]
    Rotate,
    /// Put the selected UV points on one line: the same `u` (axis `U`), the
    /// same `v` (`V`), or whichever spread is smaller (`Auto`).
    Straighten,
}

/// Axis of [`AlignMode::Straighten`].
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum AlignAxis {
    /// The axis along which the points spread least.
    #[default]
    Auto,
    /// Same `u` (a vertical line).
    U,
    /// Same `v` (a horizontal line).
    V,
}

/// What [`align`] did.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct AlignReport {
    /// Islands rotated ([`AlignMode::Rotate`]).
    pub islands: usize,
    /// Face corners moved.
    pub corners: usize,
    /// Rotate: largest rotation applied, degrees.
    pub max_rotation_deg: f64,
}

/// Aligns UVs of `layer` (see [`AlignMode`]). `faces`: only islands that
/// hold one of them (rotate) or only their corners (straighten); `None`:
/// every face.
pub fn align(
    mesh: &mut Mesh,
    layer: &str,
    mode: AlignMode,
    axis: AlignAxis,
    faces: Option<&[FaceId]>,
) -> Result<AlignReport, UvError> {
    let mut uv = layer_uv(mesh, layer)?;
    let mut touched = vec![false; uv.len()];
    let mut report = AlignReport::default();
    let mut sel = vec![faces.is_none(); mesh.face_slots()];
    if let Some(fs) = faces {
        for f in fs {
            if !mesh.is_face_alive(*f) {
                return Err(UvError::InvalidOption(format!(
                    "face {} is not a live face",
                    f.raw()
                )));
            }
            sel[f.index()] = true;
        }
    }
    match mode {
        AlignMode::Rotate => {
            let island = islands(mesh, &uv);
            let mut faces_of: std::collections::BTreeMap<u32, Vec<FaceId>> = Default::default();
            for f in mesh.faces() {
                faces_of.entry(island[f.index()]).or_default().push(f);
            }
            for fs in faces_of.values() {
                if !fs.iter().any(|f| sel[f.index()]) {
                    continue;
                }
                // Length-weighted mean of 4θ over the island's edges.
                let (mut c4, mut s4, mut cx, mut cy, mut n) = (0.0, 0.0, 0.0, 0.0, 0.0);
                for &f in fs {
                    for h in mesh.face_halfedges(f) {
                        let (p, q) = (uv[h.index()], uv[mesh.next(h).index()]);
                        let (dx, dy) = (q[0] - p[0], q[1] - p[1]);
                        let l = (dx * dx + dy * dy).sqrt();
                        if l > 0.0 {
                            let a = 4.0 * dy.atan2(dx);
                            c4 += l * a.cos();
                            s4 += l * a.sin();
                        }
                        cx += p[0];
                        cy += p[1];
                        n += 1.0;
                    }
                }
                if c4 == 0.0 && s4 == 0.0 {
                    continue;
                }
                let theta = 0.25 * s4.atan2(c4);
                let (cx, cy) = (cx / n, cy / n);
                let (c, s) = ((-theta).cos(), (-theta).sin());
                for &f in fs {
                    for h in mesh.face_halfedges(f) {
                        let p = uv[h.index()];
                        let a = [p[0] - cx, p[1] - cy];
                        uv[h.index()] = [cx + c * a[0] - s * a[1], cy + s * a[0] + c * a[1]];
                        touched[h.index()] = true;
                        report.corners += 1;
                    }
                }
                report.islands += 1;
                report.max_rotation_deg = report.max_rotation_deg.max(theta.to_degrees().abs());
            }
        }
        AlignMode::Straighten => {
            let corners: Vec<HalfEdgeId> = mesh
                .faces()
                .filter(|f| sel[f.index()])
                .flat_map(|f| mesh.face_halfedges(f).collect::<Vec<_>>())
                .collect();
            if corners.is_empty() {
                return Ok(report);
            }
            // Every corner holding a selected UV point at its vertex moves
            // with it, so no new seam opens next to the selection.
            let key = |h: HalfEdgeId, uv: &[P]| {
                let p = uv[h.index()];
                (
                    mesh.from_vertex(h).raw(),
                    (p[0] as f32).to_bits(),
                    (p[1] as f32).to_bits(),
                )
            };
            let points: std::collections::BTreeSet<(u32, u32, u32)> =
                corners.iter().map(|&h| key(h, &uv)).collect();
            let corners: Vec<HalfEdgeId> = mesh
                .faces()
                .flat_map(|f| mesh.face_halfedges(f).collect::<Vec<_>>())
                .filter(|&h| points.contains(&key(h, &uv)))
                .collect();
            let (mut lo, mut hi) = ([f64::INFINITY; 2], [f64::NEG_INFINITY; 2]);
            let mut mean = [0.0; 2];
            for h in &corners {
                let p = uv[h.index()];
                for k in 0..2 {
                    lo[k] = lo[k].min(p[k]);
                    hi[k] = hi[k].max(p[k]);
                    mean[k] += p[k] / corners.len() as f64;
                }
            }
            let k = match axis {
                AlignAxis::U => 0,
                AlignAxis::V => 1,
                AlignAxis::Auto => usize::from(hi[1] - lo[1] < hi[0] - lo[0]),
            };
            for h in corners {
                uv[h.index()][k] = mean[k];
                touched[h.index()] = true;
                report.corners += 1;
            }
        }
    }
    write_back(mesh, layer, &uv, &touched);
    Ok(report)
}
