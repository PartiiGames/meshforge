//! Bridge two boundary loops with a band of faces (what Blender's Bridge
//! Edge Loops does, written from its manual: number of cuts, twist).
//!
//! The loops are open boundaries of the mesh. The band runs from loop A to
//! loop B, oriented like the faces next to A, so a tube cut in two is
//! closed again with consistent normals. With equal vertex counts the band
//! is quads, the pairing rotated to the offset with the least summed
//! squared distance (plus `twist`); `cuts` adds rings between the loops by
//! linear interpolation. With unequal counts the two loops are zipped by
//! their normalised arc length into quads and triangles (no cuts).
//!
//! New faces copy the face layers of the face next to their A edge; new
//! vertices interpolate vertex layers and skin weights between the paired
//! loop vertices.

use super::fill_loops::inherit_face_layers;
use super::util::{blend_weights, lerp_layers};
use crate::handles::{FaceId, HalfEdgeId, VertId};
use crate::math::{add, length, scale, sub, Scalar};
use crate::mesh::Mesh;
use std::fmt;

/// Most cuts [`bridge_loops`] accepts.
pub const MAX_BRIDGE_CUTS: u32 = 64;

/// Options of [`bridge_loops`].
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct BridgeOptions {
    /// Rings of vertices added between the loops (equal counts only).
    pub cuts: u32,
    /// Extra rotation of the pairing, in vertices (equal counts only).
    pub twist: i32,
}

/// What [`bridge_loops`] made.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct BridgeResult {
    /// The band's faces, ring by ring from A.
    pub faces: Vec<FaceId>,
    /// Vertices of the cut rings.
    pub new_vertices: Vec<VertId>,
}

/// Why [`bridge_loops`] refused (the mesh is unchanged).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum BridgeError {
    /// A half-edge is not on an open boundary.
    NotBoundary,
    /// Both half-edges are on the same loop.
    SameLoop,
    /// `cuts` with unequal loop sizes, or more than [`MAX_BRIDGE_CUTS`].
    Cuts,
    /// The loops share a vertex, or a band face could not be added.
    Topology,
}

impl fmt::Display for BridgeError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            BridgeError::NotBoundary => write!(f, "the edge is not on an open boundary"),
            BridgeError::SameLoop => write!(f, "both edges are on the same boundary loop"),
            BridgeError::Cuts => write!(
                f,
                "cuts need loops with the same vertex count and at most {MAX_BRIDGE_CUTS}"
            ),
            BridgeError::Topology => write!(f, "the loops touch, so no band can join them"),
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
    if opts.cuts > MAX_BRIDGE_CUTS || (opts.cuts > 0 && na != nb) {
        return Err(BridgeError::Cuts);
    }
    let mut res = BridgeResult::default();
    let rings: Vec<Vec<u32>> = if na == nb {
        // Best rotation of B against A.
        let n = na;
        let mut best = (f64::INFINITY, 0usize);
        for off in 0..n {
            let mut s = 0.0f64;
            for i in 0..n {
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
        let off = (best.1 as i64 + opts.twist as i64).rem_euclid(n as i64) as usize;
        let lb: Vec<u32> = (0..n).map(|i| lb[(i + off) % n]).collect();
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
        let start = (0..nb)
            .min_by(|&i, &j| {
                length(sub(pos(mesh, lb[i]), pos(mesh, la[0])))
                    .total_cmp(&length(sub(pos(mesh, lb[j]), pos(mesh, la[0]))))
                    .then(i.cmp(&j))
            })
            .unwrap_or(0);
        let lb: Vec<u32> = (0..nb).map(|i| lb[(i + start) % nb]).collect();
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

/// Faces [`bridge_loops`] adds (for the face budget): `(cuts + 1) * n` for
/// equal loops of `n`, `na + nb` otherwise.
pub fn predict_bridge_faces(na: usize, nb: usize, cuts: u32) -> u64 {
    if na == nb {
        (na as u64).saturating_mul(cuts as u64 + 1)
    } else {
        (na + nb) as u64
    }
}

#[cfg(test)]
mod tests;
