//! Inset faces: shrink faces inside their own outline, joined to the old
//! outline by a ring of quads, optionally pushed in or out along the normal.
//!
//! Built on [`extrude_faces`] with distance 0, which already makes the right
//! topology (the selected faces stay as the inner faces, border vertices are
//! duplicated once per selected fan, and each border edge gets a quad). The
//! duplicated border vertices are then slid inwards, in the plane of the
//! faces, so every border edge moves `thickness` towards the face interior
//! (mitred at corners, like an offset curve).
//!
//! * **region** (default): the selected faces inset together as one patch;
//!   only the patch outline is offset, interior vertices stay.
//! * **individual**: each face insets on its own, getting its own ring.
//!
//! `depth` then moves the inner faces along their normals (positive = out).
//!
//! Attributes follow [`extrude_faces`]: ring quads copy the face layers of
//! the face they border and take corner values from the border edge.

use super::extrude::extrude_faces;
use crate::handles::{FaceId, VertId};
use crate::math::{add, cross, dot, length, normalize, scale, sub, Scalar, Vec3};
use crate::mesh::{Mesh, TopologyError, NONE};
use std::fmt;

/// What [`inset_faces`] created.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct InsetResult {
    /// The inset (inner) faces: the input faces, same ids.
    pub inner_faces: Vec<FaceId>,
    /// The ring quads between the old outline and the inner faces.
    pub ring_faces: Vec<FaceId>,
    /// New vertices (the inner outline).
    pub new_vertices: Vec<VertId>,
}

/// Why [`inset_faces`] refused.
#[derive(Clone, Debug, PartialEq)]
pub enum InsetError {
    /// A face handle is dead.
    Topology(TopologyError),
    /// The thickness folds a face over itself (or past its centre).
    TooThick {
        /// A face that folded.
        face: FaceId,
        /// About the largest thickness that face can take.
        max_thickness: f32,
    },
}

impl fmt::Display for InsetError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            InsetError::Topology(e) => write!(f, "{e}"),
            InsetError::TooThick {
                face,
                max_thickness,
            } => write!(
                f,
                "thickness folds face {} over itself; it fits up to about {max_thickness:.4}",
                face.0
            ),
        }
    }
}
impl std::error::Error for InsetError {}

/// Smallest distance from the face centroid to an edge line: about the
/// largest inset the face can take.
fn inradius(m: &Mesh, f: FaceId) -> f32 {
    let c = m.face_centroid(f);
    let mut best = f32::INFINITY;
    for h in m.face_halfedges(f) {
        let a = m.position(m.from_vertex(h));
        let b = m.position(m.to_vertex(h));
        let d = sub(b, a);
        let l = length(d);
        if l <= 0.0 {
            continue;
        }
        let dist = length(cross(sub(c, a), d)) / l;
        #[allow(clippy::unnecessary_cast)]
        let dist = dist as f32;
        best = best.min(dist);
    }
    if best.is_finite() {
        best
    } else {
        0.0
    }
}

/// Insets `faces` by `thickness` (>= 0) and moves the inset faces `depth`
/// along their normals. See the module docs. On error the mesh may be
/// partly edited; callers that need atomicity (the command layer does)
/// restore a snapshot.
pub fn inset_faces(
    mesh: &mut Mesh,
    faces: &[FaceId],
    thickness: Scalar,
    depth: Scalar,
    individual: bool,
) -> Result<InsetResult, InsetError> {
    for &f in faces {
        if !mesh.is_face_alive(f) {
            return Err(InsetError::Topology(TopologyError::DeadElement));
        }
    }
    let mut seen = vec![false; mesh.face_slots()];
    let faces: Vec<FaceId> = faces
        .iter()
        .copied()
        .filter(|f| !std::mem::replace(&mut seen[f.index()], true))
        .collect();
    let orig_normal: Vec<(FaceId, Vec3, f32)> = faces
        .iter()
        .map(|&f| (f, mesh.face_normal(f), inradius(mesh, f)))
        .collect();
    let groups: Vec<Vec<FaceId>> = if individual {
        faces.iter().map(|&f| vec![f]).collect()
    } else {
        vec![faces.clone()]
    };
    let mut res = InsetResult {
        inner_faces: faces.clone(),
        ..Default::default()
    };
    for g in groups {
        let r = extrude_faces(mesh, &g, 0.0).map_err(InsetError::Topology)?;
        let nf = mesh.face_slots();
        let mut inner = vec![false; nf];
        for &f in &g {
            inner[f.index()] = true;
        }
        let mut ring = vec![false; nf];
        for &f in &r.side_faces {
            ring[f.index()] = true;
        }
        let is = |v: &[bool], f: u32| f != NONE && v[f as usize];
        // Inward offset of each copy, from its incoming and outgoing border
        // edges inside the inner faces.
        let mut moves: Vec<(u32, Vec3)> = Vec::with_capacity(r.new_vertices.len());
        for &c in &r.new_vertices {
            let (mut hin, mut hout) = (NONE, NONE);
            for g in mesh.vertex_outgoing(c) {
                let x = mesh.he[g.index()];
                let tw = mesh.he[g.index() ^ 1];
                if is(&inner, x.face) && is(&ring, tw.face) {
                    hout = g.0;
                }
                if is(&inner, tw.face) && is(&ring, x.face) {
                    hin = g.0 ^ 1;
                }
            }
            if hin == NONE || hout == NONE {
                continue;
            }
            let p = mesh.pos[c.index()];
            let pin = mesh.pos[mesh.he[hin as usize].from as usize];
            let pout = mesh.pos[mesh.he[(hout ^ 1) as usize].from as usize];
            let n1 = mesh.face_normal(FaceId(mesh.he[hin as usize].face));
            let n2 = mesh.face_normal(FaceId(mesh.he[hout as usize].face));
            let in1 = normalize(cross(n1, normalize(sub(p, pin))));
            let in2 = normalize(cross(n2, normalize(sub(pout, p))));
            let denom = (1.0 + dot(in1, in2)).max(0.25);
            moves.push((c.0, scale(add(in1, in2), thickness / denom)));
        }
        for (v, d) in moves {
            let p = &mut mesh.pos[v as usize];
            *p = add(*p, d);
        }
        // Each inner border edge must keep the direction of the outer edge
        // it was offset from (a point reflection through the centre keeps
        // the normal but reverses every edge).
        for &sf in &r.side_faces {
            let p: Vec<Vec3> = mesh.face_vertices(sf).map(|v| mesh.position(v)).collect();
            // Ring faces from extrude are always quads.
            let (outer, inner_e) = (sub(p[1], p[0]), sub(p[2], p[3]));
            if dot(outer, inner_e) <= 1e-9 * dot(outer, outer) {
                let (face, max_thickness) = g
                    .iter()
                    .map(|&f| {
                        (
                            f,
                            orig_normal.iter().find(|o| o.0 == f).map_or(0.0, |o| o.2),
                        )
                    })
                    .fold((g[0], f32::INFINITY), |a, b| if b.1 < a.1 { b } else { a });
                return Err(InsetError::TooThick {
                    face,
                    max_thickness,
                });
            }
        }
        res.ring_faces.extend(r.side_faces);
        res.new_vertices.extend(r.new_vertices);
    }
    // Fold check before depth (depth does not change in-plane shape).
    for &(f, n0, rin) in &orig_normal {
        let n = mesh.face_newell(f);
        if dot(normalize(n), n0) <= 0.2 || length(n) <= 1e-12 {
            return Err(InsetError::TooThick {
                face: f,
                max_thickness: rin,
            });
        }
    }
    if depth != 0.0 {
        let mut acc: Vec<Vec3> = vec![[0.0; 3]; mesh.vertex_slots()];
        let mut touched: Vec<u32> = Vec::new();
        for &(f, n0, _) in &orig_normal {
            for v in mesh.face_vertices(f) {
                if acc[v.index()] == [0.0; 3] {
                    touched.push(v.0);
                }
                acc[v.index()] = add(acc[v.index()], n0);
            }
        }
        for v in touched {
            let n = normalize(acc[v as usize]);
            let p = &mut mesh.pos[v as usize];
            *p = add(*p, scale(n, depth));
        }
    }
    Ok(res)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cube_top_inset_region_and_depth() {
        let mut m = Mesh::cube(2.0);
        let r = inset_faces(&mut m, &[FaceId(3)], 0.25, -0.1, false).unwrap();
        m.validate().unwrap();
        assert_eq!(r.ring_faces.len(), 4);
        assert_eq!((m.num_vertices(), m.num_faces()), (12, 10));
        for v in m.face_vertices(FaceId(3)) {
            let p = m.position(v);
            assert!((p[0].abs() - 0.75).abs() < 1e-5, "{p:?}");
            assert!((p[2].abs() - 0.75).abs() < 1e-5, "{p:?}");
            assert!((p[1] - 0.9).abs() < 1e-5, "{p:?}");
        }
        for &f in &r.ring_faces {
            assert!(m.face_area(f) > 0.1);
        }
    }

    #[test]
    fn grid_region_vs_individual() {
        let mut a = Mesh::grid(2, 2, 2.0, 2.0);
        let all: Vec<FaceId> = a.faces().collect();
        let ra = inset_faces(&mut a, &all, 0.1, 0.0, false).unwrap();
        a.validate().unwrap();
        assert_eq!(ra.ring_faces.len(), 8);
        let mut b = Mesh::grid(2, 2, 2.0, 2.0);
        let rb = inset_faces(&mut b, &all, 0.1, 0.0, true).unwrap();
        b.validate().unwrap();
        assert_eq!(rb.ring_faces.len(), 16);
        assert_eq!(b.num_faces(), 4 + 16);
    }

    #[test]
    fn too_thick_is_refused() {
        let mut m = Mesh::cube(1.0);
        let e = inset_faces(&mut m, &[FaceId(3)], 0.8, 0.0, false).unwrap_err();
        match e {
            InsetError::TooThick { max_thickness, .. } => {
                assert!((max_thickness - 0.5).abs() < 1e-5)
            }
            e => panic!("{e}"),
        }
    }
}
