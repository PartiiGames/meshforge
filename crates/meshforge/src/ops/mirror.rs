//! Mirror: append a reflected copy of the mesh and weld it along the plane.
//!
//! Every live element gets a mirrored twin with reversed winding (so normals
//! still point outwards). A vertex is **merged** with its own reflection when
//! the two are within `merge_distance` of each other (that is, it lies within
//! `merge_distance / 2` of the plane) and it is on an open boundary (or
//! isolated); merged vertices are snapped onto the plane. An open boundary
//! edge whose two ends are both merged becomes a shared edge between the
//! original face and its mirror, which closes the seam. Interior vertices on
//! the plane are not merged: welding them would pinch the surface.
//!
//! Existing handles stay valid; the mirrored elements are appended. The op
//! works in place on the half-edge arrays (no rebuild).
//!
//! Attributes: mirrored vertices copy the vertex layers and skin weights
//! (optionally remapping bones, e.g. left/right, through
//! [`MirrorOptions::bone_map`]); mirrored faces copy face layers; each
//! mirrored corner copies the corner of the same face at the same vertex, so
//! UVs overlap the original island. Layers named `normal` (`Vec3`, vertex or
//! corner) have their axis component negated on the copies.

use super::util::extend_gather;
use crate::attr::{AttrData, AttrDomain, NORMAL};
use crate::handles::{FaceId, VertId};
use crate::math::Scalar;
use crate::mesh::{HalfEdge, Mesh, DEAD, NONE};
use crate::skin::{Influence, MAX_INFLUENCES};

/// A coordinate axis.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Axis {
    /// X.
    X,
    /// Y.
    Y,
    /// Z.
    Z,
}

impl Axis {
    /// Component index (0, 1, 2).
    pub fn index(self) -> usize {
        match self {
            Axis::X => 0,
            Axis::Y => 1,
            Axis::Z => 2,
        }
    }
}

/// Settings for [`mirror`].
#[derive(Clone, Debug, PartialEq)]
pub struct MirrorOptions {
    /// Plane normal axis.
    pub axis: Axis,
    /// Plane position along `axis` (0 = through the origin).
    pub origin: Scalar,
    /// Weld vertices on the plane (see module docs).
    pub merge: bool,
    /// Largest distance between a vertex and its reflection that welds.
    pub merge_distance: Scalar,
    /// Optional bone remap for the mirrored copies' skin weights
    /// (`bone_map[b]` replaces bone `b`; bones outside the map are kept).
    pub bone_map: Option<Vec<u16>>,
}

impl MirrorOptions {
    /// Mirror across the plane `axis = 0`, welding within `merge_distance`.
    pub fn new(axis: Axis, merge_distance: Scalar) -> Self {
        MirrorOptions {
            axis,
            origin: 0.0,
            merge: true,
            merge_distance,
            bone_map: None,
        }
    }
}

/// What [`mirror`] created.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct MirrorResult {
    /// For each original vertex slot, its mirror image (the vertex itself if
    /// it was merged), `None` for deleted slots.
    pub vertex_map: Vec<Option<VertId>>,
    /// For each original face slot, its mirrored face, `None` for deleted slots.
    pub face_map: Vec<Option<FaceId>>,
    /// Number of vertices welded to their reflection.
    pub merged_vertices: usize,
}

/// Mirrors the mesh across a plane, appending the reflected copy. Vector
/// layers that are directions (normals, shape-key offsets) are reflected on
/// the copy; welded seam vertices lose the axis component of their
/// shape-key offsets (they stay on the plane in every key).
pub fn mirror(mesh: &mut Mesh, opts: &MirrorOptions) -> MirrorResult {
    let ax = opts.axis.index();
    let o = opts.origin;
    let nv = mesh.v_he.len();
    let nh = mesh.he.len();
    let ne = nh / 2;
    let nf = mesh.f_he.len();

    // --- merged vertices and the vertex map ---------------------------------
    let mut merged = vec![false; nv];
    let mut vmap = vec![NONE; nv];
    let mut vsrc: Vec<u32> = Vec::new();
    let mut n_merged = 0usize;
    for v in 0..nv {
        let h = mesh.v_he[v];
        if h == DEAD {
            continue;
        }
        let on_plane = opts.merge && 2.0 * (mesh.pos[v][ax] - o).abs() <= opts.merge_distance;
        if on_plane && (h == NONE || mesh.he[h as usize].face == NONE) {
            merged[v] = true;
            vmap[v] = v as u32;
            n_merged += 1;
        } else {
            vmap[v] = (nv + vsrc.len()) as u32;
            vsrc.push(v as u32);
        }
    }

    // --- seam edges and the edge map --------------------------------------------
    // A seam edge is an open boundary edge with both ends merged; its mirror
    // is folded into it.
    let mut emap = vec![NONE; ne];
    let mut esrc: Vec<u32> = Vec::new();
    let mut seam_face_side: Vec<u32> = Vec::new();
    let mut any_seam = false;
    for e in 0..ne {
        let (x, y) = (&mesh.he[2 * e], &mesh.he[2 * e + 1]);
        if x.from == DEAD {
            continue;
        }
        let seam = merged[x.from as usize]
            && merged[y.from as usize]
            && (x.face == NONE) != (y.face == NONE);
        if seam {
            if !any_seam {
                seam_face_side = vec![NONE; ne];
                any_seam = true;
            }
            seam_face_side[e] = if x.face != NONE { 0 } else { 1 };
        } else {
            emap[e] = (ne + esrc.len()) as u32;
            esrc.push(e as u32);
        }
    }
    let is_seam = |e: usize| any_seam && seam_face_side[e] != NONE;
    // Mirror of half-edge h, NONE if folded away.
    let mh = |h: u32| -> u32 {
        let e = (h >> 1) as usize;
        let m = emap[e];
        if m != NONE {
            2 * m + (h & 1)
        } else if is_seam(e) {
            if (h & 1) == seam_face_side[e] {
                h ^ 1 // the face side's mirror takes the boundary slot
            } else {
                NONE
            }
        } else {
            NONE
        }
    };

    let mut fmap = vec![NONE; nf];
    let mut fsrc: Vec<u32> = Vec::new();
    for f in 0..nf {
        if mesh.f_he[f] != DEAD {
            fmap[f] = (nf + fsrc.len()) as u32;
            fsrc.push(f as u32);
        }
    }

    // Outgoing half-edges of merged vertices (before any change).
    let mut ring_off: Vec<u32> = vec![0];
    let mut ring: Vec<u32> = Vec::new();
    let mut merged_list: Vec<u32> = Vec::new();
    for v in 0..nv {
        if !merged[v] || mesh.v_he[v] == NONE {
            continue;
        }
        merged_list.push(v as u32);
        for h in mesh.vertex_outgoing(VertId(v as u32)) {
            ring.push(h.0);
        }
        ring_off.push(ring.len() as u32);
    }

    // Corner values the folded seam slots will take (read before writing).
    let seam_corner: Vec<(u32, u32)> = if any_seam {
        (0..ne)
            .filter(|&e| is_seam(e))
            .map(|e| {
                let hf = (2 * e) as u32 + seam_face_side[e];
                (hf ^ 1, mesh.he[hf as usize].next)
            })
            .collect()
    } else {
        Vec::new()
    };

    // --- half-edges ---------------------------------------------------------------
    let mirror_he = |h: u32| -> HalfEdge {
        let x = &mesh.he[h as usize];
        let t = &mesh.he[(h ^ 1) as usize];
        HalfEdge {
            from: vmap[t.from as usize],
            next: mh(x.prev),
            prev: mh(x.next),
            face: if x.face == NONE {
                NONE
            } else {
                fmap[x.face as usize]
            },
        }
    };
    let new_he: Vec<HalfEdge> = super::util::collect(2 * esrc.len(), |k| {
        let e = esrc[k / 2];
        mirror_he(2 * e + (k as u32 & 1))
    });
    let folded: Vec<(u32, HalfEdge)> = if any_seam {
        (0..ne)
            .filter(|&e| is_seam(e))
            .map(|e| {
                let hf = (2 * e) as u32 + seam_face_side[e];
                (hf ^ 1, mirror_he(hf))
            })
            .collect()
    } else {
        Vec::new()
    };
    let new_vhe: Vec<u32> = vsrc
        .iter()
        .map(|&v| {
            let h0 = mesh.v_he[v as usize];
            if h0 == NONE {
                NONE
            } else if mesh.he[h0 as usize].face == NONE {
                mh(mesh.he[h0 as usize].prev)
            } else {
                mh(h0 ^ 1)
            }
        })
        .collect();
    let new_fhe: Vec<u32> = fsrc.iter().map(|&f| mh(mesh.f_he[f as usize])).collect();

    // Commit topology. Mirrored edges keep their source edge's UV seam.
    let ebase = mesh.he.len() / 2;
    if !mesh.seams.is_empty() {
        for (k, &e) in esrc.iter().enumerate() {
            if mesh.seam_raw(e as usize) {
                mesh.set_seam_raw(ebase + k, true);
            }
        }
    }
    mesh.he.extend_from_slice(&new_he);
    for &(slot, x) in &folded {
        mesh.he[slot as usize] = x;
    }
    mesh.v_he.extend_from_slice(&new_vhe);
    mesh.f_he.extend_from_slice(&new_fhe);

    // Re-link boundaries around merged vertices: walk each fan from its
    // outgoing boundary half-edge to its incoming one, then chain the fans.
    let mut outs: Vec<u32> = Vec::new();
    let mut cand: Vec<u32> = Vec::new();
    for (i, &v) in merged_list.iter().enumerate() {
        cand.clear();
        for &h in &ring[ring_off[i] as usize..ring_off[i + 1] as usize] {
            cand.push(h);
            let t = h ^ 1;
            let e = (t >> 1) as usize;
            if is_seam(e) {
                continue; // folded: either gone or already `h`'s slot
            }
            let m = mh(t);
            if m != NONE {
                cand.push(m);
            }
        }
        outs.clear();
        outs.extend(
            cand.iter()
                .copied()
                .filter(|&h| mesh.he[h as usize].face == NONE),
        );
        let limit = cand.len() + 1;
        let mut ends: Vec<u32> = Vec::with_capacity(outs.len());
        for &o0 in &outs {
            let mut y = o0;
            let mut steps = 0;
            let end = loop {
                let t = y ^ 1;
                if mesh.he[t as usize].face == NONE || steps > limit {
                    break t;
                }
                y = mesh.he[t as usize].next;
                steps += 1;
            };
            ends.push(end);
        }
        let m = outs.len();
        for k in 0..m {
            mesh.link(ends[k], outs[(k + 1) % m]);
        }
        mesh.v_he[v as usize] = if m > 0 { outs[0] } else { cand[0] };
    }

    // --- geometry ---------------------------------------------------------------
    mesh.pos.reserve(vsrc.len());
    for &v in &vsrc {
        let mut p = mesh.pos[v as usize];
        p[ax] = 2.0 * o - p[ax];
        mesh.pos.push(p);
    }
    for v in 0..nv {
        if merged[v] {
            mesh.pos[v][ax] = o;
        }
    }

    // --- attributes -------------------------------------------------------------
    extend_gather(&mut mesh.vattrs, &vsrc);
    let csrc: Vec<u32> = (0..2 * esrc.len())
        .map(|k| {
            let h = 2 * esrc[k / 2] + (k as u32 & 1);
            let x = &mesh.he[h as usize];
            if x.face == NONE {
                NONE
            } else {
                x.next
            }
        })
        .collect();
    extend_gather(&mut mesh.cattrs, &csrc);
    for &(slot, src) in &seam_corner {
        for (_, d) in &mut mesh.cattrs.layers {
            d.copy_value(src as usize, slot as usize);
        }
    }
    extend_gather(&mut mesh.fattrs, &fsrc);
    let flip = |d: Option<&mut AttrData>, range: std::ops::Range<usize>, extra: &[usize]| {
        if let Some(AttrData::Vec3(v)) = d {
            for i in range {
                v[i][ax] = -v[i][ax];
            }
            for &i in extra {
                v[i][ax] = -v[i][ax];
            }
        }
    };
    // The mirrored half has the other handedness: stored tangents no longer
    // fit it, so they are dropped (exporters and shaders derive their own).
    mesh.remove_attr(AttrDomain::Corner, crate::attr::TANGENT);
    mesh.remove_attr(AttrDomain::Vertex, crate::attr::TANGENT);
    flip(
        mesh.attr_mut(AttrDomain::Vertex, NORMAL),
        nv..nv + vsrc.len(),
        &[],
    );
    // Shape-key offsets are directions too: the mirrored half's point the
    // other way along the axis.
    // Welded seam vertices are their own partner: they stay on the plane
    // in every key, so the axis component of their offsets goes.
    for (n, d) in &mut mesh.vattrs.layers {
        if n.starts_with(crate::shape_keys::LAYER_PREFIX) {
            flip(Some(&mut *d), nv..nv + vsrc.len(), &[]);
            if let AttrData::Vec3(o) = d {
                for v in 0..nv {
                    if merged[v] {
                        o[v][ax] = 0.0;
                    }
                }
            }
        }
    }
    let seam_slots: Vec<usize> = seam_corner.iter().map(|&(s, _)| s as usize).collect();
    flip(
        mesh.attr_mut(AttrDomain::Corner, NORMAL),
        nh..nh + 2 * esrc.len(),
        &seam_slots,
    );
    if let Some(w) = &mut mesh.weights {
        for &v in &vsrc {
            match &opts.bone_map {
                None => w.push_copy(v as usize),
                Some(map) => {
                    let src = w.get(v as usize);
                    let mut buf = [Influence::default(); MAX_INFLUENCES];
                    let n = src.len();
                    for (k, i) in src.iter().enumerate() {
                        buf[k] = Influence {
                            bone: map.get(i.bone as usize).copied().unwrap_or(i.bone),
                            weight: i.weight,
                        };
                    }
                    w.push(&buf[..n]).expect("copied weights are valid");
                }
            }
        }
    }

    MirrorResult {
        vertex_map: vmap
            .iter()
            .map(|&v| (v != NONE).then_some(VertId(v)))
            .collect(),
        face_map: fmap
            .iter()
            .map(|&f| (f != NONE).then_some(FaceId(f)))
            .collect(),
        merged_vertices: n_merged,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::attr::{AttrKind, UV0};
    use crate::math::dot;
    use crate::skin::SkinWeights;

    fn shifted_grid(n: u32) -> Mesh {
        let mut m = Mesh::grid(n, n, 2.0, 2.0);
        for p in m.positions_mut() {
            p[0] += 1.0;
        }
        m
    }

    #[test]
    fn grid_seam_welds() {
        let n = 8;
        let mut m = shifted_grid(n);
        let (v0, e0, f0) = (m.num_vertices(), m.num_edges(), m.num_faces());
        let r = mirror(&mut m, &MirrorOptions::new(Axis::X, 0.001));
        m.validate().unwrap();
        let s = (n + 1) as usize;
        assert_eq!(r.merged_vertices, s);
        assert_eq!(m.num_vertices(), 2 * v0 - s);
        assert_eq!(m.num_edges(), 2 * e0 - n as usize);
        assert_eq!(m.num_faces(), 2 * f0);
        assert_eq!(m.euler_characteristic(), 1);
        assert_eq!(m.boundary_loops().len(), 1);
        for f in m.faces() {
            assert!(m.face_normal(f)[2] > 0.99, "winding stays outward (+Z)");
        }
        let uv = m.attr(AttrDomain::Corner, UV0).unwrap().as_vec2().unwrap();
        for f in 0..f0 as u32 {
            let fm = r.face_map[f as usize].unwrap();
            let mut a: Vec<[f32; 2]> = m.face_halfedges(FaceId(f)).map(|h| uv[h.index()]).collect();
            let mut b: Vec<[f32; 2]> = m.face_halfedges(fm).map(|h| uv[h.index()]).collect();
            a.sort_by(|x, y| x.partial_cmp(y).unwrap());
            b.sort_by(|x, y| x.partial_cmp(y).unwrap());
            assert_eq!(a, b);
        }
    }

    #[test]
    fn no_merge_and_closed_meshes() {
        let mut m = shifted_grid(4);
        let v0 = m.num_vertices();
        let opts = MirrorOptions {
            merge: false,
            ..MirrorOptions::new(Axis::X, 0.001)
        };
        mirror(&mut m, &opts);
        m.validate().unwrap();
        assert_eq!(m.num_vertices(), 2 * v0);
        assert_eq!(m.euler_characteristic(), 2);
        // A closed cube through the plane: nothing welds (no boundary).
        let mut c = Mesh::cube(2.0);
        let r = mirror(&mut c, &MirrorOptions::new(Axis::Y, 10.0));
        c.validate().unwrap();
        assert_eq!(r.merged_vertices, 0);
        assert_eq!(c.num_faces(), 12);
        let ctr = [0.0, 0.0, 0.0];
        for f in c.faces() {
            let _ = ctr;
            assert!(dot(c.face_normal(f), c.face_centroid(f)) > 0.0);
        }
    }

    #[test]
    fn half_cylinder_closes_into_tube() {
        // Half an open tube (x >= 0) mirrored across x = 0 gives a full tube.
        let seg = 8;
        let full = Mesh::cylinder(1.0, 2.0, 2 * seg, false);
        let keep: Vec<FaceId> = full
            .faces()
            .filter(|&f| full.face_centroid(f)[0] > 0.0)
            .collect();
        let mut half = full.clone();
        for f in full.faces() {
            if !keep.contains(&f) {
                half.delete_face(f, true).unwrap();
            }
        }
        half.compact();
        half.validate().unwrap();
        mirror(&mut half, &MirrorOptions::new(Axis::X, 1e-4));
        half.validate().unwrap();
        assert_eq!(half.num_faces(), full.num_faces());
        assert_eq!(half.num_vertices(), full.num_vertices());
        assert_eq!(half.num_edges(), full.num_edges());
        assert_eq!(half.boundary_loops().len(), 2);
    }

    #[test]
    fn point_contact_makes_valid_nonmanifold_vertex() {
        // A triangle touching the plane at one vertex.
        let p = vec![[0.0, 0.0, 0.0], [1.0, -1.0, 0.0], [1.0, 1.0, 0.0]];
        let mut m = Mesh::from_polygons(&p, &[[0u32, 1, 2]]).unwrap();
        let r = mirror(&mut m, &MirrorOptions::new(Axis::X, 1e-4));
        m.validate().unwrap();
        assert_eq!(r.merged_vertices, 1);
        assert_eq!(m.num_vertices(), 5);
        assert_eq!(m.valence(VertId(0)), 4);
    }

    #[test]
    fn attributes_flip_and_remap() {
        let mut m = shifted_grid(2);
        let n = m.vertex_slots();
        m.add_attr(AttrDomain::Vertex, NORMAL, AttrKind::Vec3)
            .as_vec3_mut()
            .unwrap()
            .iter_mut()
            .for_each(|x| *x = [1.0, 0.0, 0.0]);
        let mut w = SkinWeights::new(n);
        for v in 0..n {
            w.set(
                v,
                &[Influence {
                    bone: 1,
                    weight: 1.0,
                }],
            )
            .unwrap();
        }
        m.set_skin_weights(w).unwrap();
        let opts = MirrorOptions {
            bone_map: Some(vec![0, 2, 1]),
            ..MirrorOptions::new(Axis::X, 1e-3)
        };
        let r = mirror(&mut m, &opts);
        m.validate().unwrap();
        let nl = m
            .attr(AttrDomain::Vertex, NORMAL)
            .unwrap()
            .as_vec3()
            .unwrap();
        let w = m.skin_weights().unwrap();
        for v in 0..n {
            let mv = r.vertex_map[v].unwrap();
            if mv.index() != v {
                assert_eq!(nl[mv.index()], [-1.0, 0.0, 0.0]);
                assert_eq!(w.get(mv.index())[0].bone, 2);
            }
        }
    }
}
