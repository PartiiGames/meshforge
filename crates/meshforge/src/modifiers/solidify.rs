//! Solidify: gives a surface thickness.
//!
//! Every vertex gets a twin moved against its (angle-weighted) normal by the
//! thickness; the twins form an inner shell with reversed faces, and each
//! boundary edge gets a rim quad joining the two shells. `offset` in
//! `[-1, 1]` places the shell: `-1` (default) keeps the input surface where
//! it is and grows inwards, `1` grows outwards, `0` is centred. With
//! `even_thickness` the offset of each vertex is divided by the cosine
//! between its normal and its faces' normals, so walls keep their thickness
//! at corners. Layers and skin weights are copied to the twins.

use crate::math::{add, dot, scale, Vec3};
use crate::mesh::{Mesh, DEAD, NONE};
use crate::ops::bevel::assemble::Out;
use crate::{FaceId, Remap, VertId};

/// Solidify options.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SolidifyOptions {
    /// Wall thickness (> 0; 0 is a no-op).
    pub thickness: f32,
    /// Shell placement in `[-1, 1]`; see the module docs.
    pub offset: f32,
    /// Keep the wall thickness at corners.
    pub even_thickness: bool,
    /// Add rim quads along boundary edges.
    pub fill_rim: bool,
}

impl Default for SolidifyOptions {
    fn default() -> Self {
        SolidifyOptions {
            thickness: 0.1,
            offset: -1.0,
            even_thickness: false,
            fill_rim: true,
        }
    }
}

/// What [`solidify`] did.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct SolidifyResult {
    /// Inner shell faces (one per input face, same order).
    pub shell_faces: Vec<FaceId>,
    /// Rim quads along boundary edges.
    pub rim_faces: Vec<FaceId>,
    /// Inner shell vertices (one per used input vertex).
    pub shell_vertices: Vec<VertId>,
    /// Set when the input had tombstones and was compacted first.
    pub remap: Option<Remap>,
}

/// Why [`solidify`] refused.
#[derive(Clone, Debug, PartialEq)]
pub enum SolidifyError {
    /// `thickness` is negative or not finite.
    BadThickness(f32),
    /// `offset` is outside `[-1, 1]` or not finite.
    BadOffset(f32),
    /// The rebuild failed (a bug; the mesh is unchanged).
    Internal(String),
}

impl std::fmt::Display for SolidifyError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            SolidifyError::BadThickness(t) => {
                write!(f, "solidify thickness {t} must be finite and >= 0")
            }
            SolidifyError::BadOffset(o) => write!(f, "solidify offset {o} must be in [-1, 1]"),
            SolidifyError::Internal(e) => write!(f, "solidify failed: {e}"),
        }
    }
}

impl std::error::Error for SolidifyError {}

/// Output face count of a solidify over a mesh with `faces` faces and
/// `boundary_edges` boundary edges.
pub fn predict_solidify_faces(faces: usize, boundary_edges: usize, fill_rim: bool) -> usize {
    faces
        .saturating_mul(2)
        .saturating_add(if fill_rim { boundary_edges } else { 0 })
}

/// Solidifies `mesh`. Input faces keep their ids (the outer shell); the inner
/// shell and rim are appended.
pub fn solidify(mesh: &mut Mesh, opts: &SolidifyOptions) -> Result<SolidifyResult, SolidifyError> {
    solidify_with(mesh, opts, None, None)
}

/// Marks an inner-shell vertex in [`solidify_with`]'s source map.
pub(crate) const SHELL_SOURCE: u32 = 1 << 31;

/// [`solidify`] with the input's vertex normals already computed
/// (`Mesh::vertex_normals` of `mesh` as given, which must have no
/// tombstones): the cloth look computes them once for its shading too. The
/// result is the same, bit for bit. If `source` is given it receives, per
/// output vertex, its input vertex (after any compaction), with
/// [`SHELL_SOURCE`] set on the inner shell; vertices the builder split (a
/// vertex on the border twice) map to the same input vertex.
pub(crate) fn solidify_with(
    mesh: &mut Mesh,
    opts: &SolidifyOptions,
    normals: Option<Vec<crate::math::Vec3>>,
    source: Option<&mut Vec<u32>>,
) -> Result<SolidifyResult, SolidifyError> {
    solidify_impl(mesh, opts, normals, true, source)
}

/// [`solidify_with`]; `pair` hands the builder the edge pairing of the
/// result, which solidify knows from the input's half-edges (see
/// [`soup_partners`]), instead of having it sort every edge. Off only in
/// the tests that check both give the same mesh.
fn solidify_impl(
    mesh: &mut Mesh,
    opts: &SolidifyOptions,
    normals: Option<Vec<crate::math::Vec3>>,
    pair: bool,
    source: Option<&mut Vec<u32>>,
) -> Result<SolidifyResult, SolidifyError> {
    let t = opts.thickness;
    if !(t.is_finite() && t >= 0.0) {
        return Err(SolidifyError::BadThickness(t));
    }
    if !(opts.offset.is_finite() && (-1.0..=1.0).contains(&opts.offset)) {
        return Err(SolidifyError::BadOffset(opts.offset));
    }
    let mut res = SolidifyResult::default();
    if t == 0.0 || mesh.num_faces() == 0 {
        return Ok(res);
    }
    if mesh.has_garbage() {
        res.remap = Some(mesh.compact());
    }
    let m: &Mesh = mesh;
    let nv = m.vertex_slots();
    let nf = m.face_slots();
    let normals = match normals {
        Some(n) if res.remap.is_none() && n.len() == nv => n,
        _ => m.vertex_normals(),
    };
    // Face normals are only needed for even thickness.
    let fnorm = if opts.even_thickness {
        m.face_normals()
    } else {
        Vec::new()
    };
    // Per-vertex offset length factor for even thickness.
    let factor = |v: usize| -> f32 {
        if !opts.even_thickness {
            return 1.0;
        }
        let n = normals[v];
        let mut sum = 0.0;
        let mut cnt = 0;
        for f in m.vertex_faces(VertId(v as u32)) {
            sum += dot(n, fnorm[f.index()]).max(0.0);
            cnt += 1;
        }
        if cnt == 0 {
            return 1.0;
        }
        1.0 / (sum / cnt as f32).max(0.25)
    };
    let outer_shift = t * (opts.offset + 1.0) * 0.5;
    let inner_shift = t * (opts.offset - 1.0) * 0.5;
    let shift = |v: usize, s: f32| -> Vec3 { scale(normals[v], s * factor(v)) };
    let mut out = Out::new(m);
    // A vertex is used if some face has a corner at it (the mesh is compact
    // here, so every half-edge slot is live).
    let mut used = vec![false; nv];
    for x in &m.he {
        if x.face != NONE {
            used[x.from as usize] = true;
        }
    }
    if outer_shift != 0.0 {
        for v in 0..nv {
            if used[v] {
                out.pos[v] = add(m.pos[v], shift(v, outer_shift));
            }
        }
    }
    let mut twin = vec![u32::MAX; nv];
    for v in 0..nv {
        if used[v] {
            twin[v] = out.add_vertex(add(m.pos[v], shift(v, inner_shift)), &[(v as u32, 1.0)]);
        }
    }
    let faces: Vec<FaceId> = m.faces().collect();
    let mut verts = Vec::new();
    let mut src = Vec::new();
    // Soup corner of each half-edge slot in the outer and the inner shell
    // (the inner corner whose source is that half-edge), and the first
    // corner of each rim by its face half-edge.
    let nh = m.halfedge_slots();
    let mut co = vec![NONE; if pair { nh } else { 0 }];
    let mut ci = vec![NONE; if pair { nh } else { 0 }];
    let mut corner = 0u32;
    // Every face has distinct vertices (the closed build needs that).
    let mut distinct = true;
    for &f in &faces {
        verts.clear();
        src.clear();
        for h in m.face_halfedges(f) {
            verts.push(m.from_vertex(h).0);
            src.push(h.0);
            if pair {
                co[h.index()] = corner;
                corner += 1;
            }
        }
        distinct &= (1..verts.len()).all(|i| !verts[..i].contains(&verts[i]));
        out.push_face_copy(&verts, &src, f.0);
    }
    for &f in &faces {
        verts.clear();
        src.clear();
        // The face's half-edges backwards, starting from the last.
        let h0 = m.prev(crate::HalfEdgeId(m.f_he[f.index()]));
        let mut h = h0;
        loop {
            verts.push(twin[m.from_vertex(h).index()]);
            src.push(h.0);
            if pair {
                ci[h.index()] = corner;
                corner += 1;
            }
            h = m.prev(h);
            if h == h0 {
                break;
            }
        }
        out.push_face_copy(&verts, &src, f.0);
    }
    let mut rim_of: Vec<(u32, u32)> = Vec::new();
    let mut rims = 0usize;
    if opts.fill_rim {
        for loop_ in m.boundary_loops() {
            for h in loop_ {
                // `hb` is the face-less half-edge; its twin `hi` (a -> b) lies
                // in a face, so the rim walks b -> a -> a' -> b'.
                let (hb, hi) = if m.face(h).is_none() {
                    (h, m.twin(h))
                } else {
                    (m.twin(h), h)
                };
                let a = m.from_vertex(hi).index();
                let b = m.from_vertex(hb).index();
                let hn = m.next(hi);
                let fsrc = m.face(hi).expect("twin of a boundary half-edge has a face");
                out.push_face_copy(
                    &[b as u32, a as u32, twin[a], twin[b]],
                    &[hn.0, hi.0, hi.0, hn.0],
                    fsrc.0,
                );
                if pair {
                    rim_of.push((hi.0, corner));
                    corner += 4;
                }
                rims += 1;
            }
        }
    }
    if pair {
        out.partner = soup_partners(m, &co, &ci, &rim_of, corner as usize);
        // With every corner paired the soup is a closed manifold: one fan
        // per vertex and no repeated edge (checked in `soup_partners`),
        // faces with distinct vertices (checked above).
        out.closed = distinct;
    }
    #[cfg(test)]
    PAIRED.with(|p| p.set(out.partner.is_some()));
    let (nm, _, vorig) = out
        .finish_with_vertex_origin(false, nf)
        .map_err(SolidifyError::Internal)?;
    if let Some(src) = source {
        // Soup vertex `nv + k` is the twin of the k-th used input vertex.
        let used_v: Vec<u32> = (0..nv as u32).filter(|&v| twin[v as usize] != u32::MAX).collect();
        src.clear();
        src.extend(vorig.iter().map(|&o| {
            let o = o as usize;
            if o < nv {
                o as u32
            } else {
                used_v[o - nv] | SHELL_SOURCE
            }
        }));
    }
    let live = faces.len();
    res.shell_faces = (nf..nf + live).map(|f| FaceId(f as u32)).collect();
    res.rim_faces = (nf + live..nf + live + rims)
        .map(|f| FaceId(f as u32))
        .collect();
    res.shell_vertices = (nv..nm.vertex_slots()).map(|v| VertId(v as u32)).collect();
    *mesh = nm;
    Ok(res)
}

#[cfg(test)]
thread_local! {
    /// Whether the last solidify on this thread handed the builder a pairing.
    static PAIRED: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// The edge pairing of solidify's soup (partner corner per corner, `NONE`
/// for a border), or `None` when it is not a plain one where the builder's
/// own pairing could differ: a vertex on the border more than once (its rim
/// edges would be used four times). Outer corner of `h` (`co[h]`) pairs
/// with its twin's outer corner, or with its rim's first edge (b -> a); the
/// inner corner with source `h` (`ci[h]`, edge `h'` reversed with
/// `h' = prev(h)`) pairs with the inner corner of `next(twin(h'))`, or with
/// the rim's third edge (a' -> b'); a rim's second edge (a -> a') pairs with
/// the fourth (b' -> b) of the rim whose `b` is this `a`.
fn soup_partners(
    m: &Mesh,
    co: &[u32],
    ci: &[u32],
    rim_of: &[(u32, u32)],
    nc: usize,
) -> Option<Vec<u32>> {
    let he = &m.he;
    let face = |h: u32| he[h as usize].face != NONE;
    // Two edges between the same two vertices would put a soup edge in use
    // three or four times, and a vertex with more than one fan would need
    // splitting: leave those meshes to the builder. Each vertex's fan walk
    // must cover all its outgoing half-edges, with distinct targets.
    let nv = m.vertex_slots();
    let mut deg = vec![0u32; nv];
    for x in he.iter() {
        if x.from < DEAD {
            deg[x.from as usize] += 1;
        }
    }
    let mut bad = vec![false; nv];
    crate::ops::util::fill(&mut bad, |v| {
        let h0 = m.v_he[v];
        if h0 >= DEAD {
            return deg[v] != 0;
        }
        let d = deg[v] as usize;
        let mut small = [0u32; 16];
        let mut big: Vec<u32> = Vec::new();
        let (mut k, mut h) = (0usize, h0);
        loop {
            let t = he[(h ^ 1) as usize].from;
            if d <= small.len() {
                if k == d || small[..k].contains(&t) {
                    return true;
                }
                small[k] = t;
            } else {
                if k == d {
                    return true;
                }
                big.push(t);
            }
            k += 1;
            h = he[(h ^ 1) as usize].next;
            if h == h0 {
                break;
            }
        }
        if k != d {
            return true;
        }
        big.sort_unstable();
        big.windows(2).any(|w| w[0] == w[1])
    });
    if bad.contains(&true) {
        return None;
    }
    drop(bad);
    drop(deg);
    let mut rim_by_hi = vec![NONE; he.len()];
    let mut rim_by_b = vec![NONE; m.vertex_slots()];
    let mut seen_a = vec![false; m.vertex_slots()];
    for &(hi, r) in rim_of {
        rim_by_hi[hi as usize] = r;
        let a = he[hi as usize].from as usize;
        let b = he[(hi ^ 1) as usize].from as usize;
        if rim_by_b[b] != NONE || seen_a[a] {
            return None;
        }
        rim_by_b[b] = r;
        seen_a[a] = true;
    }
    let mut p = vec![NONE; nc];
    for h in 0..he.len() as u32 {
        let c = co[h as usize];
        if c != NONE {
            let t = h ^ 1;
            p[c as usize] = if face(t) {
                co[t as usize]
            } else {
                rim_by_hi[h as usize]
            };
        }
        let c = ci[h as usize];
        if c != NONE {
            let g = he[h as usize].prev;
            let t = g ^ 1;
            p[c as usize] = if face(t) {
                ci[he[t as usize].next as usize]
            } else {
                match rim_by_hi[g as usize] {
                    NONE => NONE,
                    r => r + 2,
                }
            };
        }
    }
    for &(hi, r) in rim_of {
        let a = he[hi as usize].from as usize;
        p[r as usize] = co[hi as usize];
        p[r as usize + 2] = ci[he[hi as usize].next as usize];
        let rb = rim_by_b[a];
        if rb == NONE {
            return None;
        }
        p[r as usize + 1] = rb + 3;
        p[rb as usize + 3] = r + 1;
    }
    Some(p)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::math::length;

    #[test]
    fn grid_becomes_closed_slab() {
        let mut m = Mesh::grid(3, 2, 3.0, 2.0);
        let nb = m.boundary_loops()[0].len();
        let r = solidify(&mut m, &SolidifyOptions::default()).unwrap();
        m.validate().unwrap();
        assert_eq!(m.boundary_loops().len(), 0);
        assert_eq!(m.num_faces(), predict_solidify_faces(6, nb, true));
        assert_eq!(r.rim_faces.len(), nb);
        assert_eq!(m.euler_characteristic(), 2);
        let bb = m.bounding_box().unwrap();
        assert!(
            (bb.min[2] + 0.1).abs() < 1e-6 && bb.max[2].abs() < 1e-6,
            "{bb:?}"
        );
        // Inner faces point down, outer up.
        for &f in &r.shell_faces {
            assert!(m.face_normal(f)[2] < -0.999);
        }
        for f in 0..6 {
            assert!(m.face_normal(FaceId(f))[2] > 0.999);
        }
        for &f in &r.rim_faces {
            let n = m.face_normal(f);
            let c = m.face_centroid(f);
            assert!(n[2].abs() < 1e-5 && n[0] * c[0] + n[1] * c[1] > 0.0);
        }
    }

    #[test]
    fn closed_offsets_and_even() {
        let mut m = Mesh::cube(2.0);
        solidify(
            &mut m,
            &SolidifyOptions {
                thickness: 0.2,
                offset: 0.0,
                ..Default::default()
            },
        )
        .unwrap();
        m.validate().unwrap();
        assert_eq!(m.num_faces(), 12);
        assert_eq!(m.shells().len(), 2);
        // Even thickness: the inner cube's faces sit exactly 0.2 inside.
        let mut m = Mesh::cube(2.0);
        let o = SolidifyOptions {
            thickness: 0.2,
            even_thickness: true,
            ..Default::default()
        };
        let r = solidify(&mut m, &o).unwrap();
        for v in &r.shell_vertices {
            let p = m.position(*v);
            assert!(p.iter().all(|c| (c.abs() - 0.8).abs() < 1e-3), "{p:?}");
        }
        assert!(length(m.position(r.shell_vertices[0])) > 0.0);
        assert!(solidify(
            &mut m,
            &SolidifyOptions {
                thickness: -1.0,
                ..Default::default()
            }
        )
        .is_err());
        assert!(solidify(
            &mut m,
            &SolidifyOptions {
                offset: 2.0,
                ..Default::default()
            }
        )
        .is_err());
        let before = m.clone();
        solidify(
            &mut m,
            &SolidifyOptions {
                thickness: 0.0,
                ..Default::default()
            },
        )
        .unwrap();
        assert_eq!(m, before);
    }

    /// The pairing solidify hands the builder gives the same mesh as the
    /// builder's own, bit for bit, on every kind of input; inputs it cannot
    /// pair (a vertex on the border twice, two edges between the same two
    /// vertices) fall back to the builder, and so do faces it cleans.
    #[test]
    fn known_pairing_gives_the_same_mesh() {
        use crate::attr::{AttrData, AttrDomain, AttrKind};
        let check = |name: &str, m: &Mesh, o: &SolidifyOptions| -> bool {
            let (mut a, mut b) = (m.clone(), m.clone());
            let ra = solidify_impl(&mut a, o, None, true, None).unwrap();
            let paired = PAIRED.with(|p| p.get());
            let rb = solidify_impl(&mut b, o, None, false, None).unwrap();
            assert_eq!(ra, rb, "{name}");
            assert_eq!(a, b, "{name} {o:?}");
            a.validate().unwrap();
            paired
        };
        let opts = [
            SolidifyOptions::default(),
            SolidifyOptions {
                thickness: 0.05,
                offset: 0.0,
                even_thickness: true,
                fill_rim: true,
            },
            SolidifyOptions {
                thickness: 0.05,
                offset: 1.0,
                even_thickness: false,
                fill_rim: false,
            },
        ];
        // A wavy grid with a vertex layer (UVs come with the grid).
        let mut g = Mesh::grid(9, 7, 2.0, 1.5);
        for p in g.positions_mut() {
            p[2] = 0.1 * (p[0] * 3.0).sin() * p[1];
        }
        let nv = g.vertex_slots();
        g.add_attr(AttrDomain::Vertex, "w", AttrKind::F32);
        g.set_attr(
            AttrDomain::Vertex,
            "w",
            AttrData::F32((0..nv).map(|i| i as f32).collect()),
        )
        .unwrap();
        // The same grid cut into triangles.
        let tris: Vec<[u32; 3]> = g
            .triangulate()
            .iter()
            .map(|t| t.map(|h| g.from_vertex(h).0))
            .collect();
        let tri = Mesh::from_polygons(g.positions(), &tris).unwrap();
        // A grid with a hole and tombstones (solidify compacts first).
        let mut holed = Mesh::grid(6, 6, 1.0, 1.0);
        for f in [14u32, 15, 20] {
            holed.delete_face(FaceId(f), true).unwrap();
        }
        // A 2 x 2 grid without two diagonal quads: the centre vertex is on
        // the border twice (the builder would split it; edits keep it).
        let mut bow = Mesh::grid(2, 2, 1.0, 1.0);
        for f in [0u32, 3] {
            bow.delete_face(FaceId(f), true).unwrap();
        }
        // A nine-sided face (the builder's cleaning path).
        let ring: Vec<[f32; 3]> = (0..9)
            .map(|i| {
                let a = i as f32 * std::f32::consts::TAU / 9.0;
                [a.cos(), a.sin(), 0.0]
            })
            .collect();
        let ngon = Mesh::from_polygons(&ring, &[(0..9u32).collect::<Vec<_>>()]).unwrap();
        let cases: Vec<(&str, Mesh, bool)> = vec![
            ("grid", g, true),
            ("tri", tri, true),
            ("cube", Mesh::cube(1.0), true),
            ("sphere", Mesh::uv_sphere(1.0, 16, 8), true),
            ("holed", holed, true),
            ("bow", bow, false),
            ("ngon", ngon, true),
        ];
        for (name, m, want) in &cases {
            for (k, o) in opts.iter().enumerate() {
                let paired = check(name, m, o);
                // Without rims every border edge is simply unpaired.
                let want = *want || !o.fill_rim;
                assert_eq!(paired, want, "{name} options {k}");
            }
        }
        // Random holes in a grid and a sphere (bow ties, islands, single
        // faces): both builds agree whichever path each one takes.
        let mut seed = 0x9e37_79b9u32;
        let mut rnd = move || {
            seed ^= seed << 13;
            seed ^= seed >> 17;
            seed ^= seed << 5;
            seed
        };
        let (mut fast, mut slow) = (0, 0);
        for round in 0..40 {
            let mut m = if round % 2 == 0 {
                Mesh::grid(7, 6, 1.0, 1.0)
            } else {
                Mesh::uv_sphere(1.0, 10, 6)
            };
            let nf = m.face_slots() as u32;
            for _ in 0..(rnd() % (nf / 2)) {
                let f = FaceId(rnd() % nf);
                if m.is_face_alive(f) {
                    m.delete_face(f, rnd() % 2 == 0).unwrap();
                }
            }
            if m.num_faces() == 0 {
                continue;
            }
            for o in &opts {
                if check("random", &m, o) {
                    fast += 1;
                } else {
                    slow += 1;
                }
            }
        }
        assert!(fast > 20 && slow > 5, "both paths covered: {fast} {slow}");
    }
}
