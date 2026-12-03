//! Solid health for replies (`"health":true`) and the `"strict":"closed"`
//! guard.
//!
//! Everything is exact and linear in the mesh size except the
//! self-intersection flag, which reuses [`crate::ops::self_intersections`]
//! with a small probe cap ([`HEALTH_PROBES`]): on big meshes it samples, so
//! a `false` there is "none found", not "none".

use super::types::{CommandError, HealthInfo};
use crate::math::{dot, sub, Point3};
use crate::Mesh;

/// Triangles the health check probes for self-intersections before it
/// samples (`query` `validate` probes 20 000).
pub(super) const HEALTH_PROBES: usize = 2_000;

/// Edges with a face on one side only.
pub(super) fn boundary_edges(m: &Mesh) -> usize {
    m.halfedges()
        .filter(|&h| m.face(h).is_none())
        .count()
}

/// Watertight: at least one face and no boundary edges.
pub(super) fn is_closed(m: &Mesh) -> bool {
    m.num_faces() > 0 && boundary_edges(m) == 0
}

/// Position key of a vertex: exact bits, with -0 folded into +0.
fn key(p: Point3) -> [u32; 3] {
    p.map(|x| (x + 0.0).to_bits())
}

/// Face half-edges keyed by their undirected endpoint positions, sorted:
/// `(lo, hi, forward)` where `forward` is true when the half-edge runs
/// from `lo` to `hi`.
fn edge_uses(m: &Mesh) -> Vec<([u32; 3], [u32; 3], bool)> {
    let mut uses: Vec<([u32; 3], [u32; 3], bool)> = m
        .halfedges()
        .filter(|&h| m.face(h).is_some())
        .map(|h| {
            let a = key(m.position(m.from_vertex(h)));
            let b = key(m.position(m.to_vertex(h)));
            if a <= b {
                (a, b, true)
            } else {
                (b, a, false)
            }
        })
        .collect();
    uses.sort_unstable();
    uses
}

/// Geometric edges meeting 3+ faces, or 2 faces wound the same way.
fn non_manifold_edges(m: &Mesh) -> usize {
    let uses = edge_uses(m);
    let mut n = 0;
    let mut i = 0;
    while i < uses.len() {
        let mut j = i + 1;
        while j < uses.len() && uses[j].0 == uses[i].0 && uses[j].1 == uses[i].1 {
            j += 1;
        }
        let c = j - i;
        if c >= 3 || (c == 2 && uses[i].2 == uses[i + 1].2) {
            n += 1;
        }
        i = j;
    }
    n
}

/// The health block of `m` (see [`HealthInfo`]).
pub(super) fn health(m: &Mesh) -> HealthInfo {
    let boundary = boundary_edges(m);
    let closed = m.num_faces() > 0 && boundary == 0;
    let (shell_of, shells) = m.shell_ids();
    // Shells touching a boundary are open.
    let mut open = vec![false; shells];
    for h in m.halfedges() {
        if m.face(h).is_none() {
            if let Some(g) = m.face(m.twin(h)) {
                open[shell_of[g.index()] as usize] = true;
            }
        }
    }
    // Signed volume per shell, in f64 about the bounding-box centre.
    let o: [f64; 3] = m.bounding_box().map_or([0.0; 3], |b| {
        let c = b.center();
        [c[0] as f64, c[1] as f64, c[2] as f64]
    });
    let p = |h| {
        let q = m.position(m.from_vertex(h));
        [q[0] as f64 - o[0], q[1] as f64 - o[1], q[2] as f64 - o[2]]
    };
    let mut vol = vec![0.0f64; shells];
    for t in m.triangulate() {
        let Some(f) = m.face(t[0]) else { continue };
        let (a, b, c) = (p(t[0]), p(t[1]), p(t[2]));
        vol[shell_of[f.index()] as usize] += dot3(a, cross3(b, c)) / 6.0;
    }
    let diag = m.bounding_box().map_or(0.0, |b| {
        let s = sub(b.max, b.min);
        dot(s, s).sqrt() as f64
    });
    let tiny = 1e-9 * diag * diag * diag;
    let inverted_shells = (0..shells)
        .filter(|&s| !open[s] && vol[s] < -tiny)
        .count();
    // Euler characteristic over vertices that have faces.
    let used_vertices = m
        .vertices()
        .filter(|&v| m.vertex_halfedge(v).is_some())
        .count() as i64;
    let chi = used_vertices - m.num_edges() as i64 + m.num_faces() as i64;
    let si = crate::ops::self_intersections(m, HEALTH_PROBES);
    HealthInfo {
        closed,
        boundary_edges: boundary,
        non_manifold_edges: non_manifold_edges(m),
        shells,
        genus: closed.then(|| (2 * shells as i64 - chi) / 2),
        volume: vol.iter().sum::<f64>() as f32,
        inverted_shells,
        self_intersecting: si.within_shell > 0,
        overlapping_parts: si.between_shells > 0,
        self_intersection_sampled: !si.complete,
    }
}

fn dot3(a: [f64; 3], b: [f64; 3]) -> f64 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}

fn cross3(a: [f64; 3], b: [f64; 3]) -> [f64; 3] {
    [
        a[1] * b[2] - a[2] * b[1],
        a[2] * b[0] - a[0] * b[2],
        a[0] * b[1] - a[1] * b[0],
    ]
}

/// The `strict_violation` error for `object` (closed before `op`, open in
/// `m` now), with the opened edges and a fix that fits what happened.
pub(super) fn strict_violation(object: &str, op: &str, m: &Mesh) -> CommandError {
    let bh: Vec<_> = m.halfedges().filter(|&h| m.face(h).is_none()).collect();
    let opened_edges: Vec<[[f32; 3]; 2]> = bh
        .iter()
        .take(8)
        .map(|&h| [m.position(m.from_vertex(h)), m.position(m.to_vertex(h))])
        .collect();
    // An unwelded seam: every boundary edge has a coincident boundary edge
    // running the other way.
    let seam = !bh.is_empty() && {
        let mut ks: Vec<([u32; 3], [u32; 3])> = bh
            .iter()
            .map(|&h| {
                (
                    key(m.position(m.from_vertex(h))),
                    key(m.position(m.to_vertex(h))),
                )
            })
            .collect();
        ks.sort_unstable();
        ks.iter().all(|&(a, b)| ks.binary_search(&(b, a)).is_ok())
    };
    let obj = serde_json::Value::String(object.into()).to_string();
    let hint = if m.num_faces() == 0 {
        match op {
            "boolean" => "the boolean left nothing: an intersection of parts that do not overlap, or a difference whose cutter covers the whole object. Move or scale the \"with\" object so it only cuts part of it, or drop strict if an empty result is wanted".to_string(),
            _ => "every face would be removed: keep some faces, use delete_object to remove the whole object, or drop strict".to_string(),
        }
    } else if seam {
        format!("the opening is an unwelded seam (coincident edges): run {{\"op\":\"merge_by_distance\",\"object\":{obj}}} right after this command, in a batch with \"strict\":\"closed\" on the batch so only the end state is checked")
    } else {
        match op {
            "delete_faces" => "deleting faces leaves a hole: delete a whole shell (select linked faces) to keep the rest closed, give the open surface thickness with solidify, or drop strict if the opening is wanted".to_string(),
            "boolean" => "a boolean of two closed operands should stay closed: check both with {\"op\":\"query\",\"include\":[\"validate\"]} (zero-area faces and self-intersections break it), fix them, and retry".to_string(),
            _ => format!("run the command without strict and check {{\"op\":\"query\",\"object\":{obj},\"include\":[\"validate\"]}} to see the hole; try other values, or drop strict if an open mesh is wanted"),
        }
    };
    CommandError::StrictViolation {
        object: object.into(),
        op: op.into(),
        boundary_edges: bh.len(),
        faces: m.num_faces(),
        opened_edges,
        hint,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cube_torus_and_open() {
        let c = Mesh::cube(1.0);
        let h = health(&c);
        assert!(h.closed && h.boundary_edges == 0 && h.shells == 1);
        assert_eq!(h.genus, Some(0));
        assert!((h.volume - 1.0).abs() < 1e-5, "{h:?}");
        assert_eq!((h.inverted_shells, h.non_manifold_edges), (0, 0));
        assert!(!h.self_intersecting && !h.overlapping_parts && !h.self_intersection_sampled);

        let t = Mesh::torus(1.0, 0.25, 24, 12);
        let h = health(&t);
        assert!(h.closed);
        assert_eq!(h.genus, Some(1));

        let mut o = Mesh::cube(1.0);
        let f = o.faces().next().unwrap();
        o.delete_face(f, true).unwrap();
        let h = health(&o);
        assert!(!h.closed && h.boundary_edges == 4 && h.genus.is_none());
        assert!(!is_closed(&o) && is_closed(&c));
    }
}
