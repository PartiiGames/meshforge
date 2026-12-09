//! Loop cut: insert edge loops across a ring of quads.
//!
//! Starting from an edge, the **edge ring** is walked in both directions: in
//! each quad the walk crosses to the opposite edge. It stops at a boundary, at
//! a face that is not a quad, or at a quad it already crossed (a ring that
//! would cross itself); if it comes back to the start edge the ring is closed.
//! Every ring edge is split `cuts` times and every quad crossed is split into
//! `cuts + 1` quads by joining corresponding new vertices.
//!
//! Cut positions: with `factor = 0.5` the cuts are evenly spaced at
//! `k / (cuts + 1)` along each ring edge. Other factors slide all cuts toward
//! one side, keeping their order: a single cut lands at `factor` along the
//! ring edges, measured from the side of the start edge's origin vertex.
//!
//! Attributes: new vertices interpolate vertex layers and blend skin weights
//! linearly along the split edge; new corners interpolate the face's corner
//! values linearly along the edge (so UV seams are respected); new faces copy
//! the face layers of the quad they were cut from.

use super::util::{blend_weights, dup_face, lerp_layers, lerp_value};
use crate::handles::{EdgeId, FaceId, VertId};
use crate::math::{add, scale, sub, Scalar};
use crate::mesh::{Mesh, TopologyError, NONE};

/// What [`loop_cut`] created.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct LoopCutResult {
    /// The ring edges that were cut (their first segments keep these ids), in
    /// ring order.
    pub ring: Vec<EdgeId>,
    /// True if the ring closed on itself.
    pub closed: bool,
    /// New vertices, `cuts` per ring edge, in ring order.
    pub new_vertices: Vec<VertId>,
    /// New edges across the quads (the inserted loops), in ring order.
    pub loop_edges: Vec<EdgeId>,
    /// New faces created by splitting the quads.
    pub new_faces: Vec<FaceId>,
}

/// Cuts `cuts` loops across the quad ring through `edge` (see module docs).
/// `factor` is clamped to `[0, 1]`. Fails without changes if `edge` is dead
/// or `cuts` is 0.
pub fn loop_cut(
    mesh: &mut Mesh,
    edge: EdgeId,
    cuts: u32,
    factor: Scalar,
) -> Result<LoopCutResult, TopologyError> {
    if !mesh.is_edge_alive(edge) || cuts == 0 {
        return Err(TopologyError::DeadElement);
    }
    let factor = factor.clamp(0.0, 1.0);
    let (ring, closed) = edge_ring(mesh, edge.halfedge(0).0);
    let ts: Vec<Scalar> = (1..=cuts)
        .map(|k| {
            let t = k as Scalar / (cuts + 1) as Scalar;
            if factor <= 0.5 {
                t * 2.0 * factor
            } else {
                1.0 - (1.0 - t) * 2.0 * (1.0 - factor)
            }
        })
        .collect();

    // Split every ring edge: chain from(h) -> m_1 -> ... -> m_cuts -> to(h).
    // Splitting at the largest parameter first keeps `h` as the first segment.
    let c = cuts as usize;
    let mut verts: Vec<u32> = Vec::with_capacity(ring.len() * c);
    for &h in &ring {
        let start = verts.len();
        verts.resize(start + c, 0);
        let mut done: Scalar = 1.0; // `h` spans [0, done] of the original edge
        for k in (0..c).rev() {
            let t = if done > 0.0 { ts[k] / done } else { 0.0 };
            verts[start + k] = split_edge(mesh, h, t);
            done = ts[k];
        }
    }

    // Split each crossed quad. Quad i lies between ring[i] (entering, in the
    // quad) and ring[i+1] (whose twin side is in the quad).
    let nq = if closed { ring.len() } else { ring.len() - 1 };
    let mut loop_edges = Vec::with_capacity(nq * c);
    let mut new_faces = Vec::with_capacity(nq * c);
    for i in 0..nq {
        let j = (i + 1) % ring.len();
        let side_a = &verts[i * c..(i + 1) * c];
        let side_b = &verts[j * c..(j + 1) * c];
        let f = mesh.he[ring[i] as usize].face;
        // Join m_k with m'_k from the far end (k = c-1) down to k = 0. The
        // part starting at m'_k (the remainder) keeps face `f`; the part
        // starting at m_k (the quad m_k, b, c, m'_k) becomes a new face.
        for k in (0..c).rev() {
            let ha = out_in_face(mesh, side_a[k], f);
            let hb = out_in_face(mesh, side_b[k], f);
            let (e, nf) = split_face(mesh, hb, ha);
            loop_edges.push(EdgeId(e >> 1));
            new_faces.push(FaceId(nf));
        }
    }

    Ok(LoopCutResult {
        ring: ring.iter().map(|&h| EdgeId(h >> 1)).collect(),
        closed,
        new_vertices: verts.into_iter().map(VertId).collect(),
        loop_edges,
        new_faces,
    })
}

#[inline]
fn is_quad(m: &Mesh, f: u32) -> bool {
    if f == NONE {
        return false;
    }
    let h0 = m.f_he[f as usize];
    let h = m.he[h0 as usize].next;
    let h = m.he[h as usize].next;
    let h = m.he[h as usize].next;
    m.he[h as usize].next == h0
}

#[inline]
fn opposite(m: &Mesh, h: u32) -> u32 {
    m.he[m.he[h as usize].next as usize].next
}

/// The ring through half-edge `h`, as half-edges oriented so that ring[i] is
/// in quad i and twin(ring[i+1]) is its opposite edge in that quad.
pub(crate) fn edge_ring(m: &Mesh, h: u32) -> (Vec<u32>, bool) {
    let mut seen_face: Vec<u32> = Vec::new();
    let in_ring = |ring: &[u32], x: u32| ring.iter().any(|&r| r >> 1 == x >> 1);
    let mut ring: Vec<u32> = vec![h];
    let mut closed = false;
    // Forwards through the quad on h's side.
    let mut cur = h;
    loop {
        let f = m.he[cur as usize].face;
        if !is_quad(m, f) || seen_face.contains(&f) {
            break;
        }
        let next = opposite(m, cur) ^ 1;
        if next == h {
            seen_face.push(f);
            closed = true;
            break;
        }
        if in_ring(&ring, next) {
            break; // the ring would cross itself
        }
        seen_face.push(f);
        ring.push(next);
        cur = next;
    }
    if closed {
        return (ring, true);
    }
    // Backwards through the quad on the twin side.
    let mut back: Vec<u32> = Vec::new();
    let mut cur = h;
    loop {
        let f = m.he[(cur ^ 1) as usize].face;
        if !is_quad(m, f) || seen_face.contains(&f) {
            break;
        }
        let prev = opposite(m, cur ^ 1);
        if in_ring(&ring, prev) || in_ring(&back, prev) {
            break;
        }
        seen_face.push(f);
        back.push(prev);
        cur = prev;
    }
    back.reverse();
    back.extend_from_slice(&ring);
    (back, false)
}

/// The outgoing half-edge of `v` that lies in face `f`.
fn out_in_face(m: &Mesh, v: u32, f: u32) -> u32 {
    m.vertex_outgoing(VertId(v))
        .find(|&h| m.he[h.index()].face == f)
        .expect("vertex is on the face")
        .0
}

/// Splits the edge of `h` (a -> b) at parameter `t` from `a`. `h` keeps the
/// part a -> m. Returns the new vertex `m`.
pub(crate) fn split_edge(m: &mut Mesh, h: u32, t: Scalar) -> u32 {
    let t1 = h ^ 1;
    let a = m.he[h as usize].from;
    let b = m.he[t1 as usize].from;
    let hn = m.he[h as usize].next;
    let tn = m.he[t1 as usize].next;
    let tp = m.he[t1 as usize].prev;
    // New vertex with interpolated data.
    let mv = m
        .add_vertex(add(
            m.pos[a as usize],
            scale(sub(m.pos[b as usize], m.pos[a as usize]), t),
        ))
        .0;
    lerp_layers(&mut m.vattrs, a as usize, b as usize, t, mv as usize);
    if let Some(w) = &mut m.weights {
        let (buf, n) = blend_weights(w, &[(a, 1.0 - t), (b, t)]);
        w.set(mv as usize, &buf[..n as usize]).expect("valid blend");
    }
    // g: m -> b (after h in h's loop); gt: b -> m (before t1 in t1's loop).
    // On a valid mesh hn != t1 and tp != h (no wire edges).
    let g = m.new_edge(mv, b);
    let gt = g ^ 1;
    if m.seam_raw(h as usize / 2) {
        m.set_seam_raw(g as usize / 2, true);
    }
    m.he[g as usize].face = m.he[h as usize].face;
    m.he[gt as usize].face = m.he[t1 as usize].face;
    m.he[t1 as usize].from = mv;
    m.link(h, g);
    m.link(g, hn);
    m.link(tp, gt);
    m.link(gt, t1);
    if m.v_he[b as usize] == t1 {
        m.v_he[b as usize] = gt;
    }
    m.v_he[mv as usize] = if m.he[t1 as usize].face == NONE {
        t1
    } else {
        g
    };
    // Corners: g sits at m in h's face; gt takes t1's old corner (at b);
    // t1 now starts at m, between tn (at a) and its old value (at b).
    for (_, d) in &mut m.cattrs.layers {
        lerp_value(d, h as usize, hn as usize, t, g as usize);
        d.copy_value(t1 as usize, gt as usize);
        lerp_value(d, tn as usize, t1 as usize, t, t1 as usize);
    }
    mv
}

/// Splits the face of `ha` and `hb` (two non-adjacent half-edges of one
/// face) by a new edge from(ha) - from(hb). The part starting at `ha` keeps
/// the face; the part starting at `hb` becomes the new face. Returns the new
/// half-edge `from(hb) -> from(ha)` (in the kept face) and the new face.
pub(crate) fn split_face(m: &mut Mesh, ha: u32, hb: u32) -> (u32, u32) {
    let f = m.he[ha as usize].face;
    let va = m.he[ha as usize].from;
    let vb = m.he[hb as usize].from;
    let pa = m.he[ha as usize].prev;
    let pb = m.he[hb as usize].prev;
    let n0 = m.new_edge(vb, va); // in the kept face: ... pb -> n0 -> ha
    let n1 = n0 ^ 1; // va -> vb in the new face: pa -> n1 -> hb
    let nf = dup_face(m, f, hb);
    m.link(pb, n0);
    m.link(n0, ha);
    m.link(pa, n1);
    m.link(n1, hb);
    m.he[n0 as usize].face = f;
    m.f_he[f as usize] = ha;
    let mut h = hb;
    loop {
        m.he[h as usize].face = nf;
        if h == n1 {
            break;
        }
        h = m.he[h as usize].next;
    }
    for (_, d) in &mut m.cattrs.layers {
        d.copy_value(hb as usize, n0 as usize);
        d.copy_value(ha as usize, n1 as usize);
    }
    (n0, nf)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::attr::{AttrDomain, UV0};
    use crate::skin::{Influence, SkinWeights};

    #[test]
    fn grid_ring_open() {
        let mut m = Mesh::grid(4, 3, 4.0, 3.0);
        // Edge between faces 0 and 1 (vertical edge at x index 1, row 0).
        let h = m.find_halfedge(VertId(1), VertId(6)).unwrap();
        let (v0, e0, f0) = (m.num_vertices(), m.num_edges(), m.num_faces());
        let r = loop_cut(&mut m, h.edge(), 1, 0.5).unwrap();
        m.validate().unwrap();
        assert!(!r.closed);
        assert_eq!(r.ring.len(), 5);
        assert_eq!(m.num_vertices(), v0 + 5);
        assert_eq!(m.num_faces(), f0 + 4);
        assert_eq!(m.num_edges(), e0 + 5 + 4);
        assert_eq!(m.euler_characteristic(), 1);
        for &v in &r.new_vertices {
            assert!((m.position(v)[1] - (-1.5 + 0.5)).abs() < 1e-6);
        }
        let uv = m.attr(AttrDomain::Corner, UV0).unwrap().as_vec2().unwrap();
        for f in m.faces() {
            for h in m.face_halfedges(f) {
                let p = m.position(m.from_vertex(h));
                let expect = [(p[0] + 2.0) / 4.0, 1.0 - (p[1] + 1.5) / 3.0];
                let got = uv[h.index()];
                assert!((got[0] - expect[0]).abs() < 1e-5 && (got[1] - expect[1]).abs() < 1e-5);
            }
        }
    }

    #[test]
    fn closed_ring_on_cylinder_multi_cut() {
        let mut m = Mesh::cylinder(1.0, 2.0, 8, true);
        let h = m.find_halfedge(VertId(0), VertId(8)).unwrap();
        let f0 = m.num_faces();
        let r = loop_cut(&mut m, h.edge(), 3, 0.5).unwrap();
        m.validate().unwrap();
        assert!(r.closed);
        assert_eq!(r.ring.len(), 8);
        assert_eq!(r.new_vertices.len(), 24);
        assert_eq!(m.num_faces(), f0 + 24);
        assert_eq!(m.euler_characteristic(), 2);
        let mut ys: Vec<f32> = r.new_vertices.iter().map(|&v| m.position(v)[1]).collect();
        ys.sort_by(|a, b| a.partial_cmp(b).unwrap());
        ys.dedup_by(|a, b| (*a - *b).abs() < 1e-5);
        assert_eq!(ys.len(), 3);
        assert!((ys[0] + 0.5).abs() < 1e-5 && ys[1].abs() < 1e-5 && (ys[2] - 0.5).abs() < 1e-5);
    }

    #[test]
    fn stops_at_triangles_and_slides() {
        let mut m = Mesh::uv_sphere(1.0, 8, 4);
        // A vertical edge in the quad band: ring runs around the band.
        let a = VertId(1);
        let b = VertId(9);
        let h = m.find_halfedge(a, b).unwrap();
        let r = loop_cut(&mut m, h.edge(), 1, 0.25).unwrap();
        m.validate().unwrap();
        assert!(r.closed);
        // A ring edge from the pole crosses triangles only: no quads -> 1 edge split.
        let h = m.find_halfedge(VertId(0), VertId(1)).unwrap();
        let r = loop_cut(&mut m, h.edge(), 1, 0.5).unwrap();
        m.validate().unwrap();
        assert_eq!(r.ring.len(), 1);
        assert!(r.new_faces.is_empty());
    }

    #[test]
    fn weights_blend_on_split() {
        let mut m = Mesh::grid(1, 1, 1.0, 1.0);
        let mut w = SkinWeights::new(4);
        for v in 0..4 {
            w.set(
                v,
                &[Influence {
                    bone: v as u16,
                    weight: 1.0,
                }],
            )
            .unwrap();
        }
        m.set_skin_weights(w).unwrap();
        let h = m.find_halfedge(VertId(0), VertId(1)).unwrap();
        let r = loop_cut(&mut m, h.edge(), 1, 0.5).unwrap();
        m.validate().unwrap();
        let w = m.skin_weights().unwrap();
        for &v in &r.new_vertices {
            let i = w.get(v.index());
            assert_eq!(i.len(), 2);
            assert!((i[0].weight - 0.5).abs() < 1e-6);
        }
    }

    #[test]
    fn dead_edge_refused() {
        let mut m = Mesh::grid(1, 1, 1.0, 1.0);
        assert!(loop_cut(&mut m, EdgeId(99), 1, 0.5).is_err());
        assert!(loop_cut(&mut m, EdgeId(0), 0, 0.5).is_err());
    }
}
