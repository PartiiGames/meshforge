//! Catmull-Clark subdivision (Catmull & Clark 1978), with boundary rules.
//!
//! One level replaces every face of degree `n` by `n` quads, built from:
//!
//! * a **face point** per face: the average of its vertices,
//! * an **edge point** per edge: `(a + b + f0 + f1) / 4` for an interior edge,
//!   the midpoint for a boundary edge,
//! * a **vertex point** per vertex: `(Q + 2R + (n - 3) P) / n` for an interior
//!   vertex of valence `n` (`Q` = average of the adjacent face points, `R` =
//!   average of the incident edge midpoints), `(a + 6P + b) / 8` for a vertex
//!   with one boundary gap (the boundary is treated as a crease, so open
//!   borders stay put in the limit and are smoothed only along themselves),
//!   and `P` unchanged where a vertex has several boundary gaps (a
//!   non-manifold vertex left by edits) or no edges.
//!
//! The output half-edge arrays are written directly from closed-form index
//! formulas (no builder, no hashing), one independent gather per output slot,
//! so with the `rayon` feature every stage runs in parallel.
//!
//! Attributes:
//!
//! * vertex layers (`F32`/`Vec*`) use the same stencils as positions; `I32`
//!   layers copy from the nearest input vertex,
//! * skin weights use the same stencils, then keep the 8 largest and
//!   renormalise,
//! * corner layers (UVs, split normals, colours) are subdivided linearly per
//!   face ("face-varying"): edge corners are the average of the two face
//!   corners, the face-point corner is the average of the face's corners, so
//!   UV seams stay seams. `I32` corner layers copy the parent corner,
//! * face layers are copied from the parent face.
//!
//! Output order for one level: vertex points (the input vertices, same
//! index), then one edge point per edge, then one face point per face. Output
//! face `k` comes from the `k`-th face corner (half-edge order).

use super::util::{collect, fill, Lin, WeightAcc};
use crate::attr::{AttrData, AttrLayers};
use crate::handles::{FaceId, VertId};
use crate::math::Point3;
use crate::mesh::{HalfEdge, Mesh, NONE};
use crate::skin::{Influence, SkinWeights, MAX_INFLUENCES};

/// What [`subdivide_catmull_clark`] produced.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SubdivideResult {
    /// For each output face, the input face it lies in.
    pub face_origin: Vec<FaceId>,
    /// For each input vertex slot, the output vertex it became (its vertex
    /// point), `None` for deleted slots.
    pub vertex_map: Vec<Option<VertId>>,
}

/// Subdivides the whole mesh `levels` times with Catmull-Clark rules (plain
/// level-`levels` positions, not the limit surface). The mesh is replaced;
/// tombstones are dropped first. See the module docs for the stencils and
/// how attributes are carried.
pub fn subdivide_catmull_clark(mesh: &mut Mesh, levels: u32) -> SubdivideResult {
    let nv0 = mesh.v_he.len();
    let nf0 = mesh.f_he.len();
    let (vmap, fsrc): (Vec<u32>, Vec<u32>) = if mesh.has_garbage() {
        let r = mesh.compact();
        let mut fsrc = vec![0u32; mesh.f_he.len()];
        for (old, &new) in r.faces.iter().enumerate() {
            if new != NONE {
                fsrc[new as usize] = old as u32;
            }
        }
        (r.vertices, fsrc)
    } else {
        ((0..nv0 as u32).collect(), (0..nf0 as u32).collect())
    };
    let mut face_origin = fsrc;
    for _ in 0..levels {
        let (m, parent) = cc_step(mesh);
        face_origin = parent.iter().map(|&p| face_origin[p as usize]).collect();
        *mesh = m;
    }
    SubdivideResult {
        face_origin: face_origin.into_iter().map(FaceId).collect(),
        vertex_map: vmap
            .into_iter()
            .map(|v| (v != NONE).then_some(VertId(v)))
            .collect(),
    }
}

#[inline]
fn child1(h: u32) -> u32 {
    if h & 1 == 0 {
        2 * h
    } else {
        2 * h + 1
    }
}
#[inline]
fn child2(h: u32) -> u32 {
    if h & 1 == 0 {
        2 * h + 2
    } else {
        2 * h - 1
    }
}

/// Per-vertex classification used by the vertex-point rule.
#[derive(Clone, Copy)]
enum VKind {
    /// Keep the position (isolated, or several boundary gaps).
    Fixed,
    /// One boundary gap: crease rule with the two boundary neighbours.
    Crease(u32, u32),
    /// Interior vertex.
    Smooth,
}

fn classify(m: &Mesh, v: usize) -> VKind {
    let h0 = m.v_he[v];
    if h0 == NONE {
        return VKind::Fixed;
    }
    let mut gaps = 0;
    let mut h = h0;
    loop {
        if m.he[h as usize].face == NONE {
            gaps += 1;
        }
        h = m.he[(h ^ 1) as usize].next;
        if h == h0 {
            break;
        }
    }
    match gaps {
        0 => VKind::Smooth,
        1 => {
            // v_he is the outgoing boundary half-edge; its prev is the incoming one.
            let o = h0 as usize;
            let i = m.he[o].prev as usize;
            VKind::Crease(m.he[o ^ 1].from, m.he[i].from)
        }
        _ => VKind::Fixed,
    }
}

/// Evaluates the Catmull-Clark stencils for per-vertex values `vals`, writing
/// `[vertex points | edge points | face points]` into `out`.
fn stencil<T: Lin>(m: &Mesh, kinds: &[VKind], vals: &[T], out: &mut [T]) {
    let nv = m.v_he.len();
    let ne = m.he.len() / 2;
    let (vpart, rest) = out.split_at_mut(nv);
    let (epart, fpart) = rest.split_at_mut(ne);
    fill(fpart, |f| {
        let h0 = m.f_he[f];
        let mut acc = T::default();
        let mut n = 0u32;
        let mut h = h0;
        loop {
            T::axpy(&mut acc, 1.0, vals[m.he[h as usize].from as usize]);
            n += 1;
            h = m.he[h as usize].next;
            if h == h0 {
                break;
            }
        }
        let mut r = T::default();
        T::axpy(&mut r, 1.0 / n as f32, acc);
        r
    });
    let fpart = &*fpart;
    fill(epart, |e| {
        let (x, y) = (&m.he[2 * e], &m.he[2 * e + 1]);
        let mut r = T::default();
        if x.face != NONE && y.face != NONE {
            T::axpy(&mut r, 0.25, vals[x.from as usize]);
            T::axpy(&mut r, 0.25, vals[y.from as usize]);
            T::axpy(&mut r, 0.25, fpart[x.face as usize]);
            T::axpy(&mut r, 0.25, fpart[y.face as usize]);
        } else {
            T::axpy(&mut r, 0.5, vals[x.from as usize]);
            T::axpy(&mut r, 0.5, vals[y.from as usize]);
        }
        r
    });
    fill(vpart, |v| match kinds[v] {
        VKind::Fixed => vals[v],
        VKind::Crease(a, b) => {
            let mut r = T::default();
            T::axpy(&mut r, 0.75, vals[v]);
            T::axpy(&mut r, 0.125, vals[a as usize]);
            T::axpy(&mut r, 0.125, vals[b as usize]);
            r
        }
        VKind::Smooth => {
            let h0 = m.v_he[v];
            let mut sf = T::default();
            let mut sn = T::default();
            let mut n = 0u32;
            let mut h = h0;
            loop {
                let x = &m.he[h as usize];
                let t = &m.he[(h ^ 1) as usize];
                T::axpy(&mut sf, 1.0, fpart[x.face as usize]);
                T::axpy(&mut sn, 1.0, vals[t.from as usize]);
                n += 1;
                h = t.next;
                if h == h0 {
                    break;
                }
            }
            let nf = n as f32;
            let mut r = T::default();
            T::axpy(&mut r, 1.0 / (nf * nf), sf);
            T::axpy(&mut r, 1.0 / (nf * nf), sn);
            T::axpy(&mut r, (nf - 2.0) / nf, vals[v]);
            r
        }
    });
}

/// Integer vertex layers: vertex point keeps, edge point takes its first end,
/// face point takes the face's first vertex.
fn stencil_i32(m: &Mesh, vals: &[i32]) -> Vec<i32> {
    let nv = m.v_he.len();
    let ne = m.he.len() / 2;
    let mut out = Vec::with_capacity(nv + ne + m.f_he.len());
    out.extend_from_slice(vals);
    out.extend((0..ne).map(|e| vals[m.he[2 * e].from as usize]));
    out.extend(m.f_he.iter().map(|&h| vals[m.he[h as usize].from as usize]));
    out
}

fn stencil_layer(m: &Mesh, kinds: &[VKind], d: &AttrData, n_out: usize) -> AttrData {
    macro_rules! go {
        ($v:ident, $var:ident) => {{
            let mut out = vec![Default::default(); n_out];
            stencil(m, kinds, $v, &mut out);
            AttrData::$var(out)
        }};
    }
    match d {
        AttrData::F32(v) => go!(v, F32),
        AttrData::Vec2(v) => go!(v, Vec2),
        AttrData::Vec3(v) => go!(v, Vec3),
        AttrData::Vec4(v) => go!(v, Vec4),
        AttrData::I32(v) => AttrData::I32(stencil_i32(m, v)),
    }
}

/// Skin weights with the same stencils (expanded to input vertices).
fn stencil_weights(m: &Mesh, kinds: &[VKind], w: &SkinWeights) -> SkinWeights {
    let nv = m.v_he.len();
    let ne = m.he.len() / 2;
    let nf = m.f_he.len();
    let add_face = |acc: &mut WeightAcc, f: u32, s: f32| {
        let h0 = m.f_he[f as usize];
        let mut n = 0u32;
        let mut h = h0;
        loop {
            n += 1;
            h = m.he[h as usize].next;
            if h == h0 {
                break;
            }
        }
        let s = s / n as f32;
        loop {
            acc.add(s, w.get(m.he[h as usize].from as usize));
            h = m.he[h as usize].next;
            if h == h0 {
                break;
            }
        }
    };
    let res: Vec<([Influence; MAX_INFLUENCES], u8)> = collect(nv + ne + nf, |k| {
        let mut acc = WeightAcc::new();
        if k < nv {
            match kinds[k] {
                VKind::Fixed => acc.add(1.0, w.get(k)),
                VKind::Crease(a, b) => {
                    acc.add(0.75, w.get(k));
                    acc.add(0.125, w.get(a as usize));
                    acc.add(0.125, w.get(b as usize));
                }
                VKind::Smooth => {
                    let h0 = m.v_he[k];
                    let mut n = 0u32;
                    let mut h = h0;
                    loop {
                        n += 1;
                        h = m.he[(h ^ 1) as usize].next;
                        if h == h0 {
                            break;
                        }
                    }
                    let nf = n as f32;
                    loop {
                        let x = &m.he[h as usize];
                        let t = &m.he[(h ^ 1) as usize];
                        add_face(&mut acc, x.face, 1.0 / (nf * nf));
                        acc.add(1.0 / (nf * nf), w.get(t.from as usize));
                        h = t.next;
                        if h == h0 {
                            break;
                        }
                    }
                    acc.add((nf - 2.0) / nf, w.get(k));
                }
            }
        } else if k < nv + ne {
            let e = k - nv;
            let (x, y) = (&m.he[2 * e], &m.he[2 * e + 1]);
            if x.face != NONE && y.face != NONE {
                acc.add(0.25, w.get(x.from as usize));
                acc.add(0.25, w.get(y.from as usize));
                add_face(&mut acc, x.face, 0.25);
                add_face(&mut acc, y.face, 0.25);
            } else {
                acc.add(0.5, w.get(x.from as usize));
                acc.add(0.5, w.get(y.from as usize));
            }
        } else {
            add_face(&mut acc, (k - nv - ne) as u32, 1.0);
        }
        acc.finish()
    });
    let mut out = SkinWeights::default();
    for (b, n) in &res {
        out.push(&b[..*n as usize])
            .expect("blended weights are valid");
    }
    out
}

/// Face-varying linear subdivision of one corner layer.
fn corner_layer(m: &Mesh, d: &AttrData, ne: usize, corner_he: &[u32], nh_out: usize) -> AttrData {
    let nf = m.f_he.len();
    macro_rules! go {
        ($v:ident, $var:ident) => {{
            let v = &**$v;
            let favg = collect(nf, |f| {
                let h0 = m.f_he[f];
                let mut acc = Default::default();
                let mut n = 0u32;
                let mut h = h0;
                loop {
                    Lin::axpy(&mut acc, 1.0, v[h as usize]);
                    n += 1;
                    h = m.he[h as usize].next;
                    if h == h0 {
                        break;
                    }
                }
                let mut r = Default::default();
                Lin::axpy(&mut r, 1.0 / n as f32, acc);
                r
            });
            let mid = |h: usize| {
                let mut r = Default::default();
                Lin::axpy(&mut r, 0.5, v[h]);
                Lin::axpy(&mut r, 0.5, v[m.he[h].next as usize]);
                r
            };
            let mut out = vec![Default::default(); nh_out];
            fill(&mut out, |k| {
                if k < 4 * ne {
                    let e = k / 4;
                    let (h, first) = match k % 4 {
                        0 => (2 * e, true),
                        1 => (2 * e + 1, false),
                        2 => (2 * e, false),
                        _ => (2 * e + 1, true),
                    };
                    if m.he[h].face == NONE {
                        Default::default()
                    } else if first {
                        v[h]
                    } else {
                        mid(h)
                    }
                } else {
                    let c = (k - 4 * ne) / 2;
                    let h = corner_he[c] as usize;
                    if (k - 4 * ne) % 2 == 0 {
                        mid(h)
                    } else {
                        favg[m.he[h].face as usize]
                    }
                }
            });
            AttrData::$var(out)
        }};
    }
    match d {
        AttrData::F32(v) => go!(v, F32),
        AttrData::Vec2(v) => go!(v, Vec2),
        AttrData::Vec3(v) => go!(v, Vec3),
        AttrData::Vec4(v) => go!(v, Vec4),
        AttrData::I32(v) => {
            let mut out = vec![0i32; nh_out];
            fill(&mut out, |k| {
                if k < 4 * ne {
                    let e = k / 4;
                    let (h, first) = match k % 4 {
                        0 => (2 * e, true),
                        1 => (2 * e + 1, false),
                        2 => (2 * e, false),
                        _ => (2 * e + 1, true),
                    };
                    let x = &m.he[h];
                    if x.face == NONE {
                        0
                    } else if first {
                        v[h]
                    } else {
                        v[x.next as usize]
                    }
                } else {
                    let c = (k - 4 * ne) / 2;
                    let h = corner_he[c] as usize;
                    if (k - 4 * ne) % 2 == 0 {
                        v[h]
                    } else {
                        v[m.he[h].next as usize]
                    }
                }
            });
            AttrData::I32(out)
        }
    }
}

/// One subdivision level of a compact mesh. Returns the new mesh and the
/// parent face of each output face.
fn cc_step(m: &Mesh) -> (Mesh, Vec<u32>) {
    debug_assert!(!m.has_garbage());
    let nv = m.v_he.len();
    let nh = m.he.len();
    let ne = nh / 2;
    let nf = m.f_he.len();

    // Dense numbering of face corners (half-edges with a face).
    let mut cid = vec![NONE; nh];
    let mut corner_he: Vec<u32> = Vec::with_capacity(nh);
    for h in 0..nh {
        if m.he[h].face != NONE {
            cid[h] = corner_he.len() as u32;
            corner_he.push(h as u32);
        }
    }
    let nc = corner_he.len();
    let nh_out = 4 * ne + 2 * nc;
    let nv_out = nv + ne + nf;
    let base_inner = 4 * ne as u32;
    let inner0 = |h: u32| base_inner + 2 * cid[h as usize];
    let ev = nv as u32;
    let fv = (nv + ne) as u32;

    let mut he = vec![
        HalfEdge {
            from: 0,
            next: 0,
            prev: 0,
            face: 0
        };
        nh_out
    ];
    fill(&mut he, |k| {
        if k < 4 * ne {
            let e = k / 4;
            let (h, first) = match k % 4 {
                0 => (2 * e, true),
                1 => (2 * e + 1, false),
                2 => (2 * e, false),
                _ => (2 * e + 1, true),
            };
            let x = &m.he[h];
            let h = h as u32;
            if first {
                if x.face != NONE {
                    HalfEdge {
                        from: x.from,
                        next: inner0(h),
                        prev: child2(x.prev),
                        face: cid[h as usize],
                    }
                } else {
                    HalfEdge {
                        from: x.from,
                        next: child2(h),
                        prev: child2(x.prev),
                        face: NONE,
                    }
                }
            } else if x.face != NONE {
                HalfEdge {
                    from: ev + (h >> 1),
                    next: child1(x.next),
                    prev: inner0(h) + 1,
                    face: cid[x.next as usize],
                }
            } else {
                HalfEdge {
                    from: ev + (h >> 1),
                    next: child1(x.next),
                    prev: child1(h),
                    face: NONE,
                }
            }
        } else {
            let kk = k - 4 * ne;
            let c = kk / 2;
            let h = corner_he[c];
            let x = &m.he[h as usize];
            if kk % 2 == 0 {
                HalfEdge {
                    from: ev + (h >> 1),
                    next: inner0(x.prev) + 1,
                    prev: child1(h),
                    face: c as u32,
                }
            } else {
                HalfEdge {
                    from: fv + x.face,
                    next: child2(h),
                    prev: inner0(x.next),
                    face: cid[x.next as usize],
                }
            }
        }
    });

    let mut v_he = vec![NONE; nv_out];
    fill(&mut v_he, |v| {
        if v < nv {
            let h = m.v_he[v];
            if h == NONE {
                NONE
            } else {
                child1(h)
            }
        } else if v < nv + ne {
            let e = (v - nv) as u32;
            if m.he[(2 * e + 1) as usize].face == NONE {
                child2(2 * e + 1)
            } else {
                child2(2 * e)
            }
        } else {
            inner0(m.f_he[v - nv - ne]) + 1
        }
    });
    let mut f_he = vec![0u32; nc];
    fill(&mut f_he, |c| child1(corner_he[c]));
    let parent: Vec<u32> = collect(nc, |c| m.he[corner_he[c] as usize].face);

    // Geometry and vertex data.
    let kinds: Vec<VKind> = collect(nv, |v| classify(m, v));
    let mut pos: Vec<Point3> = vec![[0.0; 3]; nv_out];
    stencil(m, &kinds, &m.pos, &mut pos);
    let vattrs = AttrLayers {
        layers: m
            .vattrs
            .layers
            .iter()
            .map(|(n, d)| (n.clone(), stencil_layer(m, &kinds, d, nv_out).into()))
            .collect(),
    };
    let cattrs = AttrLayers {
        layers: m
            .cattrs
            .layers
            .iter()
            .map(|(n, d)| (n.clone(), corner_layer(m, d, ne, &corner_he, nh_out).into()))
            .collect(),
    };
    let fattrs = AttrLayers {
        layers: m
            .fattrs
            .layers
            .iter()
            .map(|(n, d)| (n.clone(), d.gather(&parent).into()))
            .collect(),
    };
    let weights = m.weights.as_ref().map(|w| stencil_weights(m, &kinds, w));
    // Edge e becomes the output edges 2e and 2e + 1: both keep its seam.
    let seams: Vec<bool> = if m.seams.is_empty() {
        Vec::new()
    } else {
        (0..2 * ne).map(|k| m.seam_raw(k / 2)).collect()
    };
    let sharp: Vec<bool> = if m.sharp.is_empty() {
        Vec::new()
    } else {
        (0..2 * ne).map(|k| m.sharp_raw(k / 2)).collect()
    };

    let out = Mesh {
        v_he: v_he.into(),
        pos,
        he: he.into(),
        f_he: f_he.into(),
        dead_v: 0,
        dead_e: 0,
        dead_f: 0,
        vattrs,
        cattrs,
        fattrs,
        weights: weights.map(Into::into),
        seams: seams.into(),
        sharp: sharp.into(),
    };
    (out, parent)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::attr::{AttrDomain, AttrKind, UV0};
    use crate::math::{length, normalize};

    fn counts(m: &Mesh) -> (usize, usize, usize) {
        (m.num_vertices(), m.num_edges(), m.num_faces())
    }

    #[test]
    fn cube_counts_and_shape() {
        let mut m = Mesh::cube(2.0);
        let r = subdivide_catmull_clark(&mut m, 2);
        m.validate().unwrap();
        assert_eq!(counts(&m), (98, 192, 96));
        assert_eq!(r.face_origin.len(), 96);
        assert_eq!(m.euler_characteristic(), 2);
        // Level-1 cube corner: (Q + 2R + 0 P) / 3 with Q = 2/3*... the
        // classic value is (5/9) * corner for a unit cube corner at 1.
        let mut m1 = Mesh::cube(2.0);
        subdivide_catmull_clark(&mut m1, 1);
        let c = m1.position(VertId(7));
        for k in 0..3 {
            assert!((c[k] - 5.0 / 9.0).abs() < 1e-6, "{c:?}");
        }
        // All points shrink toward the sphere-like limit and stay symmetric.
        for v in m.vertices() {
            let p = m.position(v);
            assert!(length(p) <= 3f32.sqrt() + 1e-5);
        }
        assert!(m.attr(AttrDomain::Corner, UV0).is_some());
    }

    #[test]
    fn sphere_counts() {
        let mut m = Mesh::uv_sphere(1.0, 64, 32);
        subdivide_catmull_clark(&mut m, 2);
        m.validate().unwrap();
        assert_eq!(counts(&m), (32258, 64512, 32256));
        let mut m = Mesh::uv_sphere(1.0, 64, 32);
        subdivide_catmull_clark(&mut m, 3);
        assert_eq!(counts(&m), (129026, 258048, 129024));
    }

    #[test]
    fn boundary_stays_on_plane_and_ngon() {
        // Open grid stays flat; boundary corners are creased.
        let mut g = Mesh::grid(3, 2, 3.0, 2.0);
        subdivide_catmull_clark(&mut g, 2);
        g.validate().unwrap();
        assert_eq!(g.euler_characteristic(), 1);
        assert!(g.vertices().all(|v| g.position(v)[2] == 0.0));
        // Boundary edge midpoints lie on the original border.
        let b = g.bounding_box().unwrap();
        assert!((b.max[1] - 1.0).abs() < 1e-6);
        // n-gons: a capped cylinder (two 12-gons) gives quads only.
        let mut c = Mesh::cylinder(1.0, 2.0, 12, true);
        let f0 = c.num_faces();
        let corners: usize = c.faces().map(|f| c.face_degree(f)).sum();
        subdivide_catmull_clark(&mut c, 1);
        c.validate().unwrap();
        assert_eq!(c.num_faces(), corners);
        assert!(c.faces().all(|f| c.face_degree(f) == 4));
        assert!(f0 < c.num_faces());
        assert_eq!(c.euler_characteristic(), 2);
    }

    #[test]
    fn uvs_are_face_varying_linear() {
        let mut g = Mesh::grid(1, 1, 1.0, 1.0);
        subdivide_catmull_clark(&mut g, 1);
        let uv = g.attr(AttrDomain::Corner, UV0).unwrap().as_vec2().unwrap();
        // The face point is the centre of the UV square.
        let centre = VertId((4 + 4) as u32);
        for h in g.vertex_outgoing(centre) {
            if !g.is_boundary_halfedge(h) {
                assert_eq!(uv[h.index()], [0.5, 0.5]);
            }
        }
    }

    #[test]
    fn weights_and_vertex_layers() {
        let mut m = Mesh::cube(2.0);
        let n = m.vertex_slots();
        let mut w = SkinWeights::new(n);
        for v in 0..n {
            let b = if m.pos[v][0] > 0.0 { 1 } else { 0 };
            w.set(
                v,
                &[Influence {
                    bone: b,
                    weight: 1.0,
                }],
            )
            .unwrap();
        }
        m.set_skin_weights(w).unwrap();
        let l = m.add_attr(AttrDomain::Vertex, "temp", AttrKind::F32);
        l.as_f32_mut().unwrap().iter_mut().for_each(|x| *x = 2.0);
        subdivide_catmull_clark(&mut m, 2);
        m.validate().unwrap();
        let w = m.skin_weights().unwrap();
        for v in m.vertices() {
            let s: f32 = w.get(v.index()).iter().map(|i| i.weight).sum();
            assert!((s - 1.0).abs() < 1e-5);
            if m.position(v)[0] > 0.9 {
                assert_eq!(w.get(v.index())[0].bone, 1);
            }
        }
        let t = m
            .attr(AttrDomain::Vertex, "temp")
            .unwrap()
            .as_f32()
            .unwrap();
        assert!(t.iter().all(|&x| (x - 2.0).abs() < 1e-5));
    }

    #[test]
    fn garbage_is_compacted() {
        let mut m = Mesh::grid(3, 3, 1.0, 1.0);
        m.delete_face(FaceId(4), true).unwrap();
        let r = subdivide_catmull_clark(&mut m, 1);
        m.validate().unwrap();
        assert_eq!(m.num_faces(), 32);
        assert!(r.face_origin.iter().all(|f| f.0 != 4));
        assert_eq!(m.euler_characteristic(), 0);
        let _ = normalize([1.0, 0.0, 0.0]);
    }
}
