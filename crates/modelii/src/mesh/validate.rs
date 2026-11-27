//! Structural invariant checks.

use super::{Mesh, DEAD, NONE};
use crate::attr::AttrDomain;
use std::fmt;

/// One violated invariant. Indices are raw slot numbers.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ValidationError {
    /// Position count differs from vertex slot count.
    PositionCount {
        /// Expected (vertex slots).
        expected: usize,
        /// Actual.
        actual: usize,
    },
    /// Half-edge slot count is odd (half-edges must come in pairs).
    OddHalfEdgeCount(usize),
    /// Only one half of an edge is deleted.
    HalfDeadEdge(u32),
    /// A half-edge field points out of range or to a deleted element.
    BadReference {
        /// Half-edge.
        halfedge: u32,
        /// Which field (`from`, `next`, `prev`, `face`).
        field: &'static str,
    },
    /// `prev(next(h)) != h` or `next(prev(h)) != h`.
    NextPrevMismatch(u32),
    /// `from(next(h)) != to(h)`: a loop is not connected.
    LoopDisconnected(u32),
    /// `face(next(h)) != face(h)`.
    LoopFaceMismatch(u32),
    /// An edge whose two end points are the same vertex.
    SelfLoopEdge(u32),
    /// An edge with no face on either side.
    WireEdge(u32),
    /// A face's half-edge does not exist, is deleted, or belongs to another face.
    BadFaceHalfEdge(u32),
    /// A face loop has fewer than 3 half-edges, or does not close.
    BadFaceLoop(u32),
    /// The half-edges referencing a face are not exactly its loop.
    FaceLoopCount(u32),
    /// A face visits the same vertex twice.
    FaceRepeatedVertex(u32),
    /// A vertex's outgoing half-edge is invalid or does not start at it.
    BadVertexHalfEdge(u32),
    /// A boundary vertex whose outgoing half-edge is not a boundary half-edge.
    VertexNotBoundaryOutgoing(u32),
    /// Rotating around a vertex does not visit all of its outgoing half-edges.
    VertexFanBroken(u32),
    /// An isolated vertex (no outgoing half-edge) that has half-edges.
    IsolatedVertexHasEdges(u32),
    /// Tombstone counters disagree with the slots.
    DeadCount(&'static str),
    /// A non-finite position on a live vertex.
    NonFinitePosition(u32),
    /// An attribute layer has the wrong length.
    AttrLength {
        /// Domain.
        domain: AttrDomain,
        /// Layer name.
        name: String,
        /// Expected length.
        expected: usize,
        /// Actual length.
        actual: usize,
    },
    /// Skin weights do not cover exactly the vertex slots.
    SkinLength {
        /// Expected length.
        expected: usize,
        /// Actual length.
        actual: usize,
    },
    /// A vertex has an invalid weight (negative/non-finite) or too many influences.
    BadSkinWeight(u32),
}

impl fmt::Display for ValidationError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{self:?}")
    }
}
impl std::error::Error for ValidationError {}

const MAX_ERRORS: usize = 64;

impl Mesh {
    /// Checks every structural invariant: twin pairing, next/prev cycles, face
    /// loops, vertex outgoing half-edges and fan connectivity, tombstone
    /// counters, finite positions, attribute layer lengths and skin weights.
    ///
    /// Returns up to 64 errors. A mesh produced by the builders or the edit
    /// API always validates.
    pub fn validate(&self) -> Result<(), Vec<ValidationError>> {
        let mut errs: Vec<ValidationError> = Vec::new();
        macro_rules! err {
            ($e:expr) => {{
                errs.push($e);
                if errs.len() >= MAX_ERRORS {
                    return Err(errs);
                }
            }};
        }
        let nv = self.v_he.len();
        let nh = self.he.len();
        let nf = self.f_he.len();
        if self.pos.len() != nv {
            err!(ValidationError::PositionCount {
                expected: nv,
                actual: self.pos.len()
            });
            return Err(errs);
        }
        if nh % 2 != 0 {
            err!(ValidationError::OddHalfEdgeCount(nh));
            return Err(errs);
        }
        let v_alive = |v: u32| (v as usize) < nv && self.v_he[v as usize] != DEAD;
        let h_alive = |h: u32| (h as usize) < nh && self.he[h as usize].from != DEAD;
        let f_alive = |f: u32| (f as usize) < nf && self.f_he[f as usize] != DEAD;

        // Dead counters.
        let dv = self.v_he.iter().filter(|&&h| h == DEAD).count();
        let de = (0..nh / 2).filter(|&e| self.he[2 * e].from == DEAD).count();
        let df = self.f_he.iter().filter(|&&h| h == DEAD).count();
        if dv != self.dead_v as usize {
            err!(ValidationError::DeadCount("vertex"));
        }
        if de != self.dead_e as usize {
            err!(ValidationError::DeadCount("edge"));
        }
        if df != self.dead_f as usize {
            err!(ValidationError::DeadCount("face"));
        }

        // Half-edges.
        let mut ok_he = true;
        let mut out_count: Vec<u32> = vec![0; nv];
        let mut face_count: Vec<u32> = vec![0; nf];
        for e in 0..nh / 2 {
            let (a, b) = (&self.he[2 * e], &self.he[2 * e + 1]);
            if (a.from == DEAD) != (b.from == DEAD) {
                err!(ValidationError::HalfDeadEdge(e as u32));
                ok_he = false;
                continue;
            }
            if a.from == DEAD {
                continue;
            }
            if a.face == NONE && b.face == NONE {
                err!(ValidationError::WireEdge(e as u32));
            }
            for (h, x) in [(2 * e, a), (2 * e + 1, b)] {
                let h32 = h as u32;
                let mut good = true;
                if !v_alive(x.from) {
                    err!(ValidationError::BadReference {
                        halfedge: h32,
                        field: "from"
                    });
                    good = false;
                }
                if !h_alive(x.next) {
                    err!(ValidationError::BadReference {
                        halfedge: h32,
                        field: "next"
                    });
                    good = false;
                }
                if !h_alive(x.prev) {
                    err!(ValidationError::BadReference {
                        halfedge: h32,
                        field: "prev"
                    });
                    good = false;
                }
                if x.face != NONE && !f_alive(x.face) {
                    err!(ValidationError::BadReference {
                        halfedge: h32,
                        field: "face"
                    });
                    good = false;
                }
                if !good {
                    ok_he = false;
                    continue;
                }
                out_count[x.from as usize] += 1;
                if x.face != NONE {
                    face_count[x.face as usize] += 1;
                }
            }
        }
        if !ok_he {
            return Err(errs);
        }
        for h in 0..nh {
            let x = &self.he[h];
            if x.from == DEAD {
                continue;
            }
            let h32 = h as u32;
            if self.he[x.next as usize].prev != h32 || self.he[x.prev as usize].next != h32 {
                err!(ValidationError::NextPrevMismatch(h32));
            }
            let to = self.he[h ^ 1].from;
            if to == x.from {
                err!(ValidationError::SelfLoopEdge(h32 >> 1));
            }
            if self.he[x.next as usize].from != to {
                err!(ValidationError::LoopDisconnected(h32));
            }
            if self.he[x.next as usize].face != x.face {
                err!(ValidationError::LoopFaceMismatch(h32));
            }
        }
        if !errs.is_empty() {
            return Err(errs);
        }

        // Faces.
        let mut stamp: Vec<u32> = vec![NONE; nv];
        for f in 0..nf {
            let h0 = self.f_he[f];
            if h0 == DEAD {
                continue;
            }
            let f32_ = f as u32;
            if !h_alive(h0) || self.he[h0 as usize].face != f32_ {
                err!(ValidationError::BadFaceHalfEdge(f32_));
                continue;
            }
            let mut n = 0usize;
            let mut h = h0;
            let mut repeated = false;
            loop {
                let v = self.he[h as usize].from as usize;
                if stamp[v] == f32_ {
                    repeated = true;
                }
                stamp[v] = f32_;
                n += 1;
                h = self.he[h as usize].next;
                if h == h0 || n > nh {
                    break;
                }
            }
            if n < 3 || h != h0 {
                err!(ValidationError::BadFaceLoop(f32_));
            } else if n != face_count[f] as usize {
                err!(ValidationError::FaceLoopCount(f32_));
            }
            if repeated {
                err!(ValidationError::FaceRepeatedVertex(f32_));
            }
        }

        // Vertices.
        let mut has_boundary_out: Vec<bool> = vec![false; nv];
        for x in &self.he {
            if x.from != DEAD && x.face == NONE {
                has_boundary_out[x.from as usize] = true;
            }
        }
        for v in 0..nv {
            let h0 = self.v_he[v];
            let v32 = v as u32;
            if h0 == DEAD {
                continue;
            }
            if !(self.pos[v][0].is_finite()
                && self.pos[v][1].is_finite()
                && self.pos[v][2].is_finite())
            {
                err!(ValidationError::NonFinitePosition(v32));
            }
            if h0 == NONE {
                if out_count[v] != 0 {
                    err!(ValidationError::IsolatedVertexHasEdges(v32));
                }
                continue;
            }
            if !h_alive(h0) || self.he[h0 as usize].from != v32 {
                err!(ValidationError::BadVertexHalfEdge(v32));
                continue;
            }
            if has_boundary_out[v] && self.he[h0 as usize].face != NONE {
                err!(ValidationError::VertexNotBoundaryOutgoing(v32));
            }
            let mut n = 0u32;
            let mut h = h0;
            loop {
                n += 1;
                h = self.he[(h ^ 1) as usize].next;
                if h == h0 || n > out_count[v] {
                    break;
                }
            }
            if h != h0 || n != out_count[v] {
                err!(ValidationError::VertexFanBroken(v32));
            }
        }

        // Attributes.
        for (domain, layers, len) in [
            (AttrDomain::Vertex, &self.vattrs, nv),
            (AttrDomain::Corner, &self.cattrs, nh),
            (AttrDomain::Face, &self.fattrs, nf),
        ] {
            for (name, d) in &layers.layers {
                if d.len() != len {
                    err!(ValidationError::AttrLength {
                        domain,
                        name: name.clone(),
                        expected: len,
                        actual: d.len()
                    });
                }
            }
        }
        if let Some(w) = &self.weights {
            if w.len() != nv {
                err!(ValidationError::SkinLength {
                    expected: nv,
                    actual: w.len()
                });
            } else {
                for (v, infl) in w.iter() {
                    if infl.len() > crate::skin::MAX_INFLUENCES
                        || infl.iter().any(|i| !i.weight.is_finite() || i.weight < 0.0)
                    {
                        err!(ValidationError::BadSkinWeight(v as u32));
                    }
                }
            }
        }

        if errs.is_empty() {
            Ok(())
        } else {
            Err(errs)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{AttrKind, Mesh};

    #[test]
    fn detects_corruption() {
        let mut m = Mesh::cube(1.0);
        m.validate().unwrap();
        m.he[0].next = m.he[0].prev;
        assert!(m.validate().is_err());

        let mut m = Mesh::cube(1.0);
        m.v_he[0] = m.he.iter().position(|h| h.from == 1).unwrap() as u32;
        assert!(matches!(
            m.validate().unwrap_err()[0],
            ValidationError::BadVertexHalfEdge(0)
        ));

        let mut m = Mesh::cube(1.0);
        m.add_attr(AttrDomain::Face, "x", AttrKind::F32);
        m.fattrs.layers[0].1.resize(1);
        assert!(matches!(
            m.validate().unwrap_err()[0],
            ValidationError::AttrLength { .. }
        ));

        let mut m = Mesh::cube(1.0);
        m.dead_v = 3;
        assert!(m.validate().is_err());
    }
}
