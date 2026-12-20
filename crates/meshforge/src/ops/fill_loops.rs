//! Filling planar boundary loops with faces (bisect's cap, later `fill`).
//!
//! Loops are boundary loops of the mesh (half-edges without a face), given
//! as vertex lists in boundary-loop order, so a face over a loop in that
//! order is oriented like the surrounding surface. Loops are projected on
//! the plane of `normal`: loops turning counter-clockwise about the fill
//! direction are outlines, clockwise ones are holes and go to the smallest
//! outline around them. An outline without holes becomes one n-gon (as
//! Blender's bisect fill makes); an outline with holes is triangulated with
//! the text module's exact ear clipping (hole bridges after Eberly), on an
//! integer grid so the result is the same on every platform.

use crate::handles::{FaceId, VertId};
use crate::math::{cross, dot, normalize, Point3, Vec3};
use crate::mesh::Mesh;
use crate::text::geom::{self, Work, IP};

/// What [`fill_loops`] did.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct FillOutcome {
    /// New faces, outline by outline.
    pub faces: Vec<FaceId>,
    /// Loops that could not be filled (a vertex used twice, a hole outside
    /// every outline, or a triangulation that failed).
    pub unfilled: usize,
}

/// Grid size for the exact triangulation (coordinates in `0..=GRID`).
const GRID: f64 = (1u64 << 30) as f64;

/// Two perpendicular unit vectors `u`, `v` with `u x v = n` (`n` unit).
pub(crate) fn plane_basis(n: Vec3) -> (Vec3, Vec3) {
    let a = if n[0].abs() <= n[1].abs() && n[0].abs() <= n[2].abs() {
        [1.0, 0.0, 0.0]
    } else if n[1].abs() <= n[2].abs() {
        [0.0, 1.0, 0.0]
    } else {
        [0.0, 0.0, 1.0]
    };
    let u = normalize(cross(a, n));
    let v = cross(n, u);
    (u, v)
}

fn area2(p: &[[f64; 2]]) -> f64 {
    let mut a = 0.0;
    for k in 0..p.len() {
        let (x, y) = (p[k], p[(k + 1) % p.len()]);
        a += x[0] * y[1] - y[0] * x[1];
    }
    a
}

fn inside(poly: &[[f64; 2]], q: [f64; 2]) -> bool {
    let mut c = false;
    let n = poly.len();
    for i in 0..n {
        let (a, b) = (poly[i], poly[(i + 1) % n]);
        if (a[1] > q[1]) != (b[1] > q[1]) {
            let x = a[0] + (q[1] - a[1]) / (b[1] - a[1]) * (b[0] - a[0]);
            if q[0] < x {
                c = !c;
            }
        }
    }
    c
}

/// Fills `loops` (vertex lists in boundary-loop order, see module docs),
/// seen along `-fill_normal`: faces get normals close to `fill_normal`.
/// New faces copy the face layers of the face across their first edge.
pub(crate) fn fill_loops(mesh: &mut Mesh, loops: &[Vec<VertId>], fill_normal: Vec3) -> FillOutcome {
    fill_loops_with(mesh, loops, fill_normal, FillStyle::default())
}

/// How [`fill_loops_with`] fills an outline.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct FillStyle {
    /// Triangles even without holes (default: one n-gon per outline).
    pub triangles: bool,
    /// Flip triangle diagonals towards a Delaunay triangulation (largest
    /// smallest angle), never across the loops.
    pub beauty: bool,
}

/// [`fill_loops`] with a [`FillStyle`].
pub(crate) fn fill_loops_with(
    mesh: &mut Mesh,
    loops: &[Vec<VertId>],
    fill_normal: Vec3,
    style: FillStyle,
) -> FillOutcome {
    let mut out = FillOutcome::default();
    if loops.is_empty() {
        return out;
    }
    let (u, v) = plane_basis(normalize(fill_normal));
    let proj = |p: Point3| -> [f64; 2] { [dot(p, u) as f64, dot(p, v) as f64] };
    let pts: Vec<Vec<[f64; 2]>> = loops
        .iter()
        .map(|l| l.iter().map(|&x| proj(mesh.position(x))).collect())
        .collect();
    let areas: Vec<f64> = pts.iter().map(|p| area2(p)).collect();
    let mut outers: Vec<usize> = Vec::new();
    let mut holes: Vec<usize> = Vec::new();
    for (i, &a) in areas.iter().enumerate() {
        if loops[i].len() < 3 || a == 0.0 {
            out.unfilled += 1;
        } else if a > 0.0 {
            outers.push(i);
        } else {
            holes.push(i);
        }
    }
    // Each hole goes to the smallest outline containing its first point.
    let mut owned: Vec<Vec<usize>> = vec![Vec::new(); outers.len()];
    for &h in &holes {
        let q = pts[h][0];
        let best = outers
            .iter()
            .enumerate()
            .filter(|(_, &o)| inside(&pts[o], q))
            .min_by(|a, b| areas[*a.1].total_cmp(&areas[*b.1]).then(a.0.cmp(&b.0)));
        match best {
            Some((k, _)) => owned[k].push(h),
            None => out.unfilled += 1,
        }
    }
    for (k, &o) in outers.iter().enumerate() {
        if owned[k].is_empty() && !style.triangles {
            match mesh.add_face(&loops[o]) {
                Ok(f) => {
                    inherit_face_layers(mesh, f);
                    out.faces.push(f);
                }
                Err(_) => out.unfilled += 1,
            }
            continue;
        }
        // Outline with holes: exact ear clipping on an integer grid.
        let all = std::iter::once(o).chain(owned[k].iter().copied());
        let (mut lo, mut hi) = ([f64::INFINITY; 2], [f64::NEG_INFINITY; 2]);
        for i in all.clone() {
            for p in &pts[i] {
                for a in 0..2 {
                    lo[a] = lo[a].min(p[a]);
                    hi[a] = hi[a].max(p[a]);
                }
            }
        }
        let ext = (hi[0] - lo[0]).max(hi[1] - lo[1]);
        if !(ext > 0.0 && ext.is_finite()) {
            out.unfilled += 1 + owned[k].len();
            continue;
        }
        let s = GRID / ext;
        let q = |i: usize| -> Vec<(IP, u32)> {
            pts[i]
                .iter()
                .zip(&loops[i])
                .map(|(p, &x)| {
                    (
                        [
                            ((p[0] - lo[0]) * s).round() as i64,
                            ((p[1] - lo[1]) * s).round() as i64,
                        ],
                        x.raw(),
                    )
                })
                .collect()
        };
        let outer = q(o);
        let hs: Vec<Vec<(IP, u32)>> = owned[k].iter().map(|&h| q(h)).collect();
        let n: usize = outer.len() + hs.iter().map(Vec::len).sum::<usize>();
        let mut work = Work::new(
            (n as u64)
                .saturating_mul(n as u64)
                .saturating_mul(64)
                .max(1 << 20),
        );
        let (mut tris, _) = geom::triangulate(&outer, &hs, &mut work);
        if work.over() || tris.len() + 2 < n {
            out.unfilled += 1 + owned[k].len();
            continue;
        }
        if style.beauty {
            let mut at: std::collections::HashMap<u32, [f64; 2]> = std::collections::HashMap::new();
            for i in std::iter::once(o).chain(owned[k].iter().copied()) {
                for (p, &x) in pts[i].iter().zip(&loops[i]) {
                    at.insert(x.raw(), *p);
                }
            }
            beautify(&mut tris, &|v| at[&v]);
        }
        let first = out.faces.len();
        let mut failed = false;
        for t in tris {
            match mesh.add_face(&t.map(VertId::new)) {
                Ok(f) => {
                    inherit_face_layers(mesh, f);
                    out.faces.push(f);
                }
                Err(_) => {
                    failed = true;
                    break;
                }
            }
        }
        if failed {
            for f in out.faces.drain(first..) {
                let _ = mesh.delete_face(f, false);
            }
            out.unfilled += 1 + owned[k].len();
        }
    }
    out
}

/// Copies the face layers of the face across one of `f`'s edges (the first
/// that has a face) into `f`, so a cap keeps its neighbours' material.
pub(crate) fn inherit_face_layers(mesh: &mut Mesh, f: FaceId) {
    let src = mesh
        .face_halfedges(f)
        .find_map(|h| mesh.face(h.twin()).filter(|&g| g != f));
    if let Some(g) = src {
        for (_, d) in &mut mesh.fattrs.layers {
            d.copy_value(g.index(), f.index());
        }
    }
}

/// Delaunay flips on counter-clockwise triangles `tris` (2D positions from
/// `at`): an interior edge flips when the opposite vertex of one side lies
/// inside the other side's circumcircle and the quad is convex. Edges used
/// by one triangle (the loops) never flip.
pub(crate) fn beautify(tris: &mut [[u32; 3]], at: &dyn Fn(u32) -> [f64; 2]) {
    use std::collections::HashMap;
    let key = |a: u32, b: u32| (a.min(b), a.max(b));
    let mut edges: HashMap<(u32, u32), Vec<usize>> = HashMap::new();
    for (t, tri) in tris.iter().enumerate() {
        for k in 0..3 {
            edges
                .entry(key(tri[k], tri[(k + 1) % 3]))
                .or_default()
                .push(t);
        }
    }
    let mut queue: Vec<(u32, u32)> = edges
        .iter()
        .filter(|(_, v)| v.len() == 2)
        .map(|(k, _)| *k)
        .collect();
    queue.sort_unstable();
    let orient = |a: [f64; 2], b: [f64; 2], c: [f64; 2]| {
        (b[0] - a[0]) * (c[1] - a[1]) - (b[1] - a[1]) * (c[0] - a[0])
    };
    let incircle = |a: [f64; 2], b: [f64; 2], c: [f64; 2], d: [f64; 2]| {
        let (ax, ay) = (a[0] - d[0], a[1] - d[1]);
        let (bx, by) = (b[0] - d[0], b[1] - d[1]);
        let (cx, cy) = (c[0] - d[0], c[1] - d[1]);
        (ax * ax + ay * ay) * (bx * cy - cx * by) - (bx * bx + by * by) * (ax * cy - cx * ay)
            + (cx * cx + cy * cy) * (ax * by - bx * ay)
    };
    let mut budget = tris.len().saturating_mul(64).max(1024);
    while let Some(e) = queue.pop() {
        if budget == 0 {
            break;
        }
        budget -= 1;
        let Some(ts) = edges.get(&e).filter(|v| v.len() == 2).cloned() else {
            continue;
        };
        let (t1, t2) = (ts[0], ts[1]);
        // Rotate t1 to (a, b, c) with edge a-b, t2 to (b, a, d).
        let rot = |t: [u32; 3], a: u32, b: u32| -> Option<[u32; 3]> {
            (0..3)
                .map(|k| [t[k], t[(k + 1) % 3], t[(k + 2) % 3]])
                .find(|r| r[0] == a && r[1] == b)
        };
        let (a, b) = (e.0, e.1);
        let (r1, r2) = match (rot(tris[t1], a, b), rot(tris[t2], b, a)) {
            (Some(r1), Some(r2)) => (r1, r2),
            _ => match (rot(tris[t1], b, a), rot(tris[t2], a, b)) {
                (Some(r1), Some(r2)) => (r1, r2),
                _ => continue,
            },
        };
        let (a, b, c, d) = (r1[0], r1[1], r1[2], r2[2]);
        let (pa, pb, pc, pd) = (at(a), at(b), at(c), at(d));
        let ext = [pb, pc, pd]
            .iter()
            .map(|q| (q[0] - pa[0]).abs().max((q[1] - pa[1]).abs()))
            .fold(0.0f64, f64::max);
        // Cocircular (within rounding): keep, so flips cannot cycle.
        if incircle(pa, pb, pc, pd) <= 1e-9 * ext.powi(4) {
            continue;
        }
        // Convex quad a, d, b, c: both new triangles counter-clockwise.
        if orient(pa, pd, pc) <= 0.0 || orient(pd, pb, pc) <= 0.0 {
            continue;
        }
        let n1 = [a, d, c];
        let n2 = [d, b, c];
        tris[t1] = n1;
        tris[t2] = n2;
        edges.remove(&key(a, b));
        edges.insert(key(c, d), vec![t1, t2]);
        for (x, y, from, to) in [
            (a, c, t1, t1),
            (b, c, t1, t2),
            (a, d, t2, t1),
            (b, d, t2, t2),
        ] {
            if let Some(v) = edges.get_mut(&key(x, y)) {
                for t in v.iter_mut() {
                    if *t == from {
                        *t = to;
                    }
                }
                if v.len() == 2 {
                    queue.push(key(x, y));
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn basis_is_right_handed() {
        for n in [
            [0.0, 0.0, 1.0],
            [1.0, 0.0, 0.0],
            normalize([0.3, -0.2, 0.9]),
        ] {
            let (u, v) = plane_basis(n);
            let c = cross(u, v);
            for k in 0..3 {
                assert!((c[k] - n[k]).abs() < 1e-6);
            }
        }
    }
}
