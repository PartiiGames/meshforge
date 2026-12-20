//! Symmetrize (Blender's Mesh > Symmetrize, from its manual): cut the mesh
//! at an axis plane, keep one half, mirror it onto the other and weld the
//! two along the plane.
//!
//! The cut clips every face against the kept half-space (Sutherland-Hodgman
//! on the face loop). Vertices within `merge_distance` of the plane are
//! snapped onto it; an edge that crosses the plane gets one new vertex,
//! shared by both faces on it, its attributes interpolated along the edge
//! (vertex layers and skin weights) and along each face's corners (corner
//! layers such as UVs). Faces entirely on the far side, or lying in the
//! plane, are dropped. The kept half is then mirrored with
//! [`super::mirror`], which welds the vertices on the plane, so a closed
//! input stays closed.

use super::mirror::{mirror, Axis, MirrorOptions};
use super::rebuild::{rebuild, Soup, Src};
use crate::handles::{FaceId, VertId};
use crate::math::Scalar;
use crate::mesh::{Mesh, DEAD, NONE};

/// Options of [`symmetrize`].
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SymmetrizeOptions {
    /// Plane normal axis.
    pub axis: Axis,
    /// Keep the positive side (`true`) and mirror it onto the negative one,
    /// or the reverse. Blender's default direction, -X to +X, keeps the
    /// negative side.
    pub keep_positive: bool,
    /// Plane position along `axis`.
    pub origin: Scalar,
    /// Vertices this close to the plane are put on it and welded to their
    /// reflections (Blender's threshold, default 1e-4).
    pub merge_distance: Scalar,
}

impl Default for SymmetrizeOptions {
    fn default() -> Self {
        SymmetrizeOptions {
            axis: Axis::X,
            keep_positive: false,
            origin: 0.0,
            merge_distance: 1e-4,
        }
    }
}

/// What [`symmetrize`] did. The mesh is rebuilt: ids change.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct SymmetrizeResult {
    /// Old vertex slot -> the vertex it became on the kept side (`None`:
    /// on the far side, or deleted).
    pub vertex_map: Vec<Option<VertId>>,
    /// Old face slot -> the face it became (its kept part) on the kept
    /// side (`None`: dropped).
    pub face_map: Vec<Option<FaceId>>,
    /// Faces cut by the plane.
    pub cut_faces: usize,
    /// Cut faces whose loop crosses the plane more than twice (non-convex
    /// faces): their kept part is a single face touching itself on the
    /// plane, which welding pinches.
    pub multi_crossing_faces: usize,
    /// Vertices welded on the plane.
    pub merged_vertices: usize,
}

/// Symmetrizes `mesh` in place; see the module docs.
pub fn symmetrize(mesh: &mut Mesh, opts: &SymmetrizeOptions) -> SymmetrizeResult {
    let ax = opts.axis.index();
    let sign: Scalar = if opts.keep_positive { 1.0 } else { -1.0 };
    let md = opts.merge_distance.max(0.0);
    let nv = mesh.vertex_slots();
    // Signed distance into the kept side; 0 on the plane (snapped).
    let dist: Vec<Scalar> = (0..nv)
        .map(|v| {
            if mesh.v_he[v] >= DEAD {
                return 0.0;
            }
            let d = sign * (mesh.pos[v][ax] - opts.origin);
            if d.abs() <= md {
                0.0
            } else {
                d
            }
        })
        .collect();
    let mut res = SymmetrizeResult {
        vertex_map: vec![None; nv],
        face_map: vec![None; mesh.face_slots()],
        ..Default::default()
    };
    // Which faces keep something (a corner strictly inside), which
    // vertices they keep.
    let keep_face: Vec<bool> = (0..mesh.face_slots())
        .map(|f| {
            mesh.f_he[f] != DEAD
                && mesh
                    .face_vertices(FaceId(f as u32))
                    .any(|v| dist[v.index()] > 0.0)
        })
        .collect();
    let mut used = vec![false; nv];
    for f in mesh.faces() {
        if keep_face[f.index()] {
            for v in mesh.face_vertices(f) {
                if dist[v.index()] >= 0.0 {
                    used[v.index()] = true;
                }
            }
        }
    }
    let mut soup = Soup::with_capacity(nv, mesh.num_halfedges(), mesh.num_faces());
    let mut vid = vec![NONE; nv];
    for v in 0..nv {
        if used[v] {
            let mut p = mesh.pos[v];
            if dist[v] == 0.0 {
                p[ax] = opts.origin;
            }
            vid[v] = soup.vertex(p, Src::copy(v as u32));
        }
    }
    // Cut vertex per crossing edge, made once from the edge's even
    // half-edge's direction so both faces get the same bits.
    let mut cut_vertex = vec![NONE; mesh.halfedge_slots() / 2];
    let mut face_of_soup: Vec<u32> = Vec::new();
    for f in mesh.faces() {
        if !keep_face[f.index()] {
            continue;
        }
        let hs: Vec<u32> = mesh.face_halfedges(f).map(|h| h.raw()).collect();
        let n = hs.len();
        let from = |h: u32| mesh.he[h as usize].from;
        let all_in = hs.iter().all(|&h| dist[from(h) as usize] >= 0.0);
        if !all_in {
            res.cut_faces += 1;
        }
        let mut crossings = 0;
        for i in 0..n {
            let (h, hn) = (hs[i], hs[(i + 1) % n]);
            let (a, b) = (from(h), from(hn));
            let (da, db) = (dist[a as usize], dist[b as usize]);
            if da >= 0.0 {
                // Corner a; its edge to the next corner is part of edge a-b
                // unless a is on the plane and b is dropped.
                let edge = if db >= 0.0 || da > 0.0 { h } else { NONE };
                soup.corner(vid[a as usize], Src::copy(h), edge);
            }
            if (da > 0.0 && db < 0.0) || (da < 0.0 && db > 0.0) {
                crossings += 1;
                let e = (h / 2) as usize;
                if cut_vertex[e] == NONE {
                    let (h0, h1) = (2 * e as u32, 2 * e as u32 + 1);
                    let (p, q) = (from(h0), from(h1));
                    let (dp, dq) = (dist[p as usize], dist[q as usize]);
                    let t = dp / (dp - dq);
                    let (pp, pq) = (mesh.pos[p as usize], mesh.pos[q as usize]);
                    let mut x = [0.0 as Scalar; 3];
                    for k in 0..3 {
                        x[k] = pp[k] + t * (pq[k] - pp[k]);
                    }
                    x[ax] = opts.origin;
                    cut_vertex[e] = soup.vertex(x, Src::lerp(p, q, t));
                }
                // Corner sources in this face: from a's corner towards b's.
                let t = da / (da - db);
                // Leaving the kept side: the next edge runs along the plane.
                let edge = if da > 0.0 { NONE } else { h };
                soup.corner(cut_vertex[e], Src::lerp(h, hn, t), edge);
            }
        }
        if crossings > 2 {
            res.multi_crossing_faces += 1;
        }
        let start = *soup.offsets.last().expect("starts with 0") as usize;
        if soup.corners.len() - start < 3 {
            soup.discard_open_face();
            continue;
        }
        soup.face(f.raw());
        face_of_soup.push(f.raw());
    }
    let (mut half, rep) = rebuild(mesh, &soup);
    // Maps back to the input.
    let mut soup_vertex_src = vec![NONE; soup.pos.len()];
    for v in 0..nv {
        if vid[v] != NONE {
            soup_vertex_src[vid[v] as usize] = v as u32;
        }
    }
    for (out, &sv) in rep.vertex_origin.iter().enumerate() {
        let src = soup_vertex_src[sv as usize];
        if src != NONE && res.vertex_map[src as usize].is_none() {
            res.vertex_map[src as usize] = Some(VertId(out as u32));
        }
    }
    for (out, &sf) in rep.face_origin.iter().enumerate() {
        let src = face_of_soup[sf as usize] as usize;
        if res.face_map[src].is_none() {
            res.face_map[src] = Some(FaceId(out as u32));
        }
    }
    let m = mirror(
        &mut half,
        &MirrorOptions {
            axis: opts.axis,
            origin: opts.origin,
            merge: true,
            // On-plane vertices sit exactly on it: any non-negative
            // distance welds them; mirror compares 2 x their distance.
            merge_distance: 2.0 * md,
            bone_map: None,
        },
    );
    res.merged_vertices = m.merged_vertices;
    *mesh = half;
    res
}

#[cfg(test)]
mod tests;
