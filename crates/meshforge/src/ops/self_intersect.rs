//! Self-intersection check: faces of one mesh that pass through each other.
//!
//! The mesh is triangulated, a sweep along x over the triangles' boxes gives
//! candidate pairs (overlapping boxes), and each pair of triangles that share no vertex is
//! tested in f64: an edge of one must cross the other's plane and pierce its
//! interior by a clear margin (`1e-5 × diagonal`), so touching and coplanar
//! contact do not count. Pairs from the same face are skipped.
//!
//! Work is capped: at most `max_triangles` triangles are tested as the
//! "probe" side (spread evenly over the mesh), each against every triangle
//! whose box it overlaps. [`SelfIntersections::complete`] says whether
//! every triangle was probed.
//!
//! Pairs are also split by connected shell: two faces of different shells
//! crossing are overlapping parts (kitbashed pieces joined into one
//! object, normal in game props); two faces of one shell crossing are a
//! surface passing through itself (an unclamped bevel, a folded inset).

use crate::math::Point3;
use crate::mesh::Mesh;

/// Result of [`self_intersections`].
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SelfIntersections {
    /// Distinct crossing face pairs found (both kinds below).
    pub count: usize,
    /// Up to 16 example face pairs (lower id first).
    pub pairs: Vec<[u32; 2]>,
    /// Of `count`, pairs whose faces belong to one connected shell (the
    /// surface crosses itself).
    pub within_shell: usize,
    /// Up to 16 of them.
    pub within_shell_pairs: Vec<[u32; 2]>,
    /// Of `count`, pairs whose faces belong to different shells
    /// (overlapping parts).
    pub between_shells: usize,
    /// Up to 16 of them.
    pub between_shell_pairs: Vec<[u32; 2]>,
    /// Triangles probed.
    pub probed: usize,
    /// Triangles in the mesh.
    pub triangles: usize,
    /// True if every triangle was probed (the count is exact).
    pub complete: bool,
}

type P = [f64; 3];

fn sub(p: P, q: P) -> P {
    [p[0] - q[0], p[1] - q[1], p[2] - q[2]]
}
fn cross(u: P, v: P) -> P {
    [
        u[1] * v[2] - u[2] * v[1],
        u[2] * v[0] - u[0] * v[2],
        u[0] * v[1] - u[1] * v[0],
    ]
}
fn dot(u: P, v: P) -> f64 {
    u[0] * v[0] + u[1] * v[1] + u[2] * v[2]
}

/// True if an edge of `s` passes through the interior of `t` by more than
/// `eps`.
fn edge_pierces(t: [P; 3], s: [P; 3], eps: f64) -> bool {
    pierce_point(t, s, eps).is_some()
}

/// Where the first edge of `s` that passes through the interior of `t` by
/// more than `eps` crosses `t`'s plane (see [`edge_pierces`]).
pub(crate) fn pierce_point(t: [P; 3], s: [P; 3], eps: f64) -> Option<P> {
    let n = cross(sub(t[1], t[0]), sub(t[2], t[0]));
    let nl = dot(n, n).sqrt();
    if nl < 1e-18 {
        return None;
    }
    for i in 0..3 {
        let (p, q) = (s[i], s[(i + 1) % 3]);
        let dp = dot(n, sub(p, t[0])) / nl;
        let dq = dot(n, sub(q, t[0])) / nl;
        if !((dp > eps && dq < -eps) || (dp < -eps && dq > eps)) {
            continue;
        }
        let x = dp / (dp - dq);
        let r = [
            p[0] + x * (q[0] - p[0]),
            p[1] + x * (q[1] - p[1]),
            p[2] + x * (q[2] - p[2]),
        ];
        let inside = (0..3).all(|k| {
            let e = sub(t[(k + 1) % 3], t[k]);
            let c = cross(e, sub(r, t[k]));
            let el = dot(e, e).sqrt();
            dot(c, n) / (nl * el.max(1e-30)) > eps
        });
        if inside {
            return Some(r);
        }
    }
    None
}

/// Finds faces of `m` that pass through each other (see the module docs).
pub fn self_intersections(m: &Mesh, max_triangles: usize) -> SelfIntersections {
    let ht = m.triangulate();
    let tris: Vec<[u32; 3]> = ht
        .iter()
        .map(|t| t.map(|h| m.from_vertex(h).raw()))
        .collect();
    let face: Vec<u32> = ht
        .iter()
        .map(|t| m.face(t[0]).map_or(u32::MAX, |f| f.raw()))
        .collect();
    let mut out = SelfIntersections {
        triangles: tris.len(),
        ..Default::default()
    };
    if tris.len() < 2 {
        out.complete = true;
        return out;
    }
    let pos: &[Point3] = m.positions();
    let diag = m
        .bounding_box()
        .map_or(1.0, |b| crate::math::length(b.size()) as f64);
    let eps = diag * 1e-5;
    // Boxes, and the triangles sorted by box min x (sweep and prune).
    let boxes: Vec<([f32; 3], [f32; 3])> = tris
        .iter()
        .map(|t| {
            let (mut mn, mut mx) = ([f32::INFINITY; 3], [f32::NEG_INFINITY; 3]);
            for &v in t {
                let q = pos[v as usize];
                for k in 0..3 {
                    mn[k] = mn[k].min(q[k]);
                    mx[k] = mx[k].max(q[k]);
                }
            }
            (mn, mx)
        })
        .collect();
    let mut order: Vec<u32> = (0..tris.len() as u32).collect();
    order.sort_unstable_by(|&a, &b| boxes[a as usize].0[0].total_cmp(&boxes[b as usize].0[0]));
    let mut rank = vec![0usize; tris.len()];
    for (r, &t) in order.iter().enumerate() {
        rank[t as usize] = r;
    }
    let max_w = boxes.iter().map(|b| b.1[0] - b.0[0]).fold(0.0f32, f32::max);
    let step = tris.len().div_ceil(max_triangles.max(1)).max(1);
    out.complete = step == 1;
    let mut found: Vec<[u32; 2]> = Vec::new();
    let tri = |i: usize| tris[i].map(|v| pos[v as usize].map(f64::from));
    for i in (0..tris.len()).step_by(step) {
        out.probed += 1;
        let t = tris[i];
        let (mn, mx) = boxes[i];
        let a = tri(i);
        let mut check = |j: usize| {
            if j == i || face[j] == face[i] {
                return;
            }
            let (bn, bx) = boxes[j];
            if (0..3).any(|k| bn[k] > mx[k] || bx[k] < mn[k]) {
                return;
            }
            let u = tris[j];
            if u.iter().any(|v| t.contains(v)) {
                return;
            }
            let b = tri(j);
            if edge_pierces(a, b, eps) || edge_pierces(b, a, eps) {
                found.push([face[i].min(face[j]), face[i].max(face[j])]);
            }
        };
        // Boxes overlapping i's in x that come after it in the order (min x
        // up to i's max x). When every triangle is probed, each pair is met
        // from its lower-ranked side; when sampling, also look back as far as
        // the widest box can reach.
        for &j in &order[rank[i] + 1..] {
            if boxes[j as usize].0[0] > mx[0] {
                break;
            }
            check(j as usize);
        }
        if !out.complete {
            for &j in order[..rank[i]].iter().rev() {
                if boxes[j as usize].0[0] < mn[0] - max_w {
                    break;
                }
                check(j as usize);
            }
        }
    }
    found.sort_unstable();
    found.dedup();
    out.count = found.len();
    if !found.is_empty() {
        let (shell, _) = m.shell_ids();
        let sh = |f: u32| shell.get(f as usize).copied();
        for &p in &found {
            if sh(p[0]) == sh(p[1]) {
                out.within_shell += 1;
                if out.within_shell_pairs.len() < 16 {
                    out.within_shell_pairs.push(p);
                }
            } else {
                out.between_shells += 1;
                if out.between_shell_pairs.len() < 16 {
                    out.between_shell_pairs.push(p);
                }
            }
        }
    }
    found.truncate(16);
    out.pairs = found;
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn clean_and_crossing_meshes() {
        let c = Mesh::cube(1.0);
        let r = self_intersections(&c, 10_000);
        assert_eq!((r.count, r.complete), (0, true));
        // Two cubes in one mesh, overlapping: their faces cross.
        let mut b = Mesh::cube(1.0);
        for p in b.positions_mut() {
            p[0] += 0.5;
            p[1] += 0.3;
        }
        let j = crate::ops::join_meshes(&[&c, &b]).unwrap();
        let r = self_intersections(&j, 10_000);
        assert!(r.count > 0, "{r:?}");
        assert!(!r.pairs.is_empty());
        // ... and they are two shells: overlapping parts, not a surface
        // crossing itself.
        assert_eq!((r.between_shells, r.within_shell), (r.count, 0), "{r:?}");
        assert!(!r.between_shell_pairs.is_empty());
        // Touching (shared plane) does not count.
        let mut t = Mesh::cube(1.0);
        for p in t.positions_mut() {
            p[0] += 1.0;
        }
        let j = crate::ops::join_meshes(&[&c, &t]).unwrap();
        assert_eq!(self_intersections(&j, 10_000).count, 0);
        // A cap probes fewer triangles and says so.
        let s = Mesh::uv_sphere(1.0, 64, 32);
        let r = self_intersections(&s, 100);
        assert!(!r.complete && r.probed <= 100 && r.count == 0, "{r:?}");
    }
}
