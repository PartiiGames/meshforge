//! 3D convex hulls by quickhull (Barber, Dobkin & Huhdanpaa, "The Quickhull
//! Algorithm for Convex Hulls", ACM TOMS 1996), written for meshforge.
//!
//! Points are added furthest-first, so a hull capped at `max_vertices` keeps
//! the points that matter most for its shape (it then lies inside the true
//! hull; [`Hull::max_outside`] says by how much). Deterministic: no hashing
//! order or randomness reaches the result.

use super::{bounds, cross, dot, norm, sub, V3};

/// A convex hull: vertices and outward (counter-clockwise) triangles.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Hull {
    /// Hull vertices.
    pub points: Vec<V3>,
    /// Triangles, indices into `points`.
    pub tris: Vec<[u32; 3]>,
}

/// Why no hull could be built.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HullError {
    /// Fewer than 4 distinct points.
    TooFewPoints,
    /// All points lie on a line or in a plane (no volume).
    Flat,
}

impl Hull {
    /// Enclosed volume.
    pub fn volume(&self) -> f64 {
        let Some(o) = self.points.first().copied() else {
            return 0.0;
        };
        let mut v = 0.0;
        for t in &self.tris {
            let [a, b, c] = t.map(|i| sub(self.points[i as usize], o));
            v += super::det3(a, b, c);
        }
        v / 6.0
    }

    /// Outward face planes `(unit normal, offset)`: inside is `n·x <= d`.
    pub fn planes(&self) -> Vec<(V3, f64)> {
        self.tris
            .iter()
            .map(|t| {
                let [a, b, c] = t.map(|i| self.points[i as usize]);
                let n = norm(cross(sub(b, a), sub(c, a)));
                (n, dot(n, a))
            })
            .collect()
    }

    /// Whether `p` is inside or within `eps` of the hull.
    pub fn contains(&self, p: V3, eps: f64) -> bool {
        self.planes().iter().all(|(n, d)| dot(*n, p) <= d + eps)
    }

    /// Largest distance of any of `pts` outside the hull (0 when all are in).
    pub fn max_outside(&self, pts: &[V3]) -> f64 {
        let planes = self.planes();
        let mut worst = 0.0f64;
        for &p in pts {
            let mut out = f64::NEG_INFINITY;
            for (n, d) in &planes {
                out = out.max(dot(*n, p) - d);
            }
            worst = worst.max(out);
        }
        worst
    }
}

#[derive(Clone)]
struct Face {
    v: [u32; 3],
    n: V3,
    d: f64,
    outside: Vec<u32>,
    /// Furthest outside point and its distance.
    far: Option<(u32, f64)>,
    alive: bool,
}

fn plane(p: &[V3], v: [u32; 3]) -> (V3, f64) {
    let [a, b, c] = v.map(|i| p[i as usize]);
    let n = norm(cross(sub(b, a), sub(c, a)));
    (n, dot(n, a))
}

/// Convex hull of `pts`. With `max_vertices` (>= 4) the hull stops growing
/// once it has that many vertices, keeping the furthest points first.
pub fn convex_hull(pts: &[V3], max_vertices: Option<usize>) -> Result<Hull, HullError> {
    let (lo, hi) = bounds(pts).ok_or(HullError::TooFewPoints)?;
    let extent = (0..3).map(|k| hi[k] - lo[k]).fold(0.0f64, f64::max);
    let mag = (0..3)
        .map(|k| lo[k].abs().max(hi[k].abs()))
        .fold(0.0f64, f64::max);
    if !(extent > 0.0) || !extent.is_finite() {
        return Err(HullError::TooFewPoints);
    }
    // Distance tolerance: a few ulps of the coordinates' magnitude.
    let eps = (mag + extent) * 1e-12 * 3.0 + extent * 1e-10;
    let cap = max_vertices.unwrap_or(usize::MAX).max(4);

    // Initial simplex: the two extreme points furthest apart along an axis,
    // then the furthest from their line, then from their plane.
    let mut ext = [0usize; 6];
    for (i, p) in pts.iter().enumerate() {
        for k in 0..3 {
            if p[k] < pts[ext[2 * k]][k] {
                ext[2 * k] = i;
            }
            if p[k] > pts[ext[2 * k + 1]][k] {
                ext[2 * k + 1] = i;
            }
        }
    }
    let mut best = (0usize, 0usize, -1.0f64);
    for k in 0..3 {
        let (a, b) = (ext[2 * k], ext[2 * k + 1]);
        let d = super::len(sub(pts[b], pts[a]));
        if d > best.2 {
            best = (a, b, d);
        }
    }
    let (i0, i1, _) = best;
    let dir = norm(sub(pts[i1], pts[i0]));
    let mut i2 = usize::MAX;
    let mut bd = eps;
    for (i, p) in pts.iter().enumerate() {
        let d = super::len(cross(sub(*p, pts[i0]), dir));
        if d > bd {
            bd = d;
            i2 = i;
        }
    }
    if i2 == usize::MAX {
        return Err(HullError::Flat);
    }
    let (n0, d0) = plane(pts, [i0 as u32, i1 as u32, i2 as u32]);
    let mut i3 = usize::MAX;
    let mut bd = eps;
    for (i, p) in pts.iter().enumerate() {
        let d = (dot(n0, *p) - d0).abs();
        if d > bd {
            bd = d;
            i3 = i;
        }
    }
    if i3 == usize::MAX {
        return Err(HullError::Flat);
    }
    let (a, b, c, d) = (i0 as u32, i1 as u32, i2 as u32, i3 as u32);
    // Orient so the fourth point is below the first face.
    let base = if dot(n0, pts[i3]) - d0 > 0.0 {
        [a, c, b]
    } else {
        [a, b, c]
    };
    let [x, y, z] = base;
    let simplex = [[x, y, z], [x, d, y], [y, d, z], [z, d, x]];
    let mut faces: Vec<Face> = simplex
        .iter()
        .map(|&v| {
            let (n, dd) = plane(pts, v);
            Face {
                v,
                n,
                d: dd,
                outside: Vec::new(),
                far: None,
                alive: true,
            }
        })
        .collect();
    let mut on_hull = vec![false; pts.len()];
    for i in [a, b, c, d] {
        on_hull[i as usize] = true;
    }
    let mut hull_vertices = 4usize;
    // Assign every other point to the first face it is above.
    for (i, p) in pts.iter().enumerate() {
        if on_hull[i] {
            continue;
        }
        assign(&mut faces, 0..4, i as u32, *p, eps);
    }
    // Directed edge (from, to) -> face owning it.
    let mut edge_face: crate::hash::FxHashMap<(u32, u32), usize> = Default::default();
    for (fi, f) in faces.iter().enumerate() {
        for k in 0..3 {
            edge_face.insert((f.v[k], f.v[(k + 1) % 3]), fi);
        }
    }

    let mut visible: Vec<usize> = Vec::new();
    let mut is_visible: Vec<bool> = vec![false; faces.len()];
    let mut stack: Vec<usize> = Vec::new();
    let mut horizon: Vec<(u32, u32)> = Vec::new();
    while hull_vertices < cap {
        // The globally furthest outside point.
        let mut pick: Option<(usize, u32, f64)> = None;
        for (fi, f) in faces.iter().enumerate() {
            if !f.alive {
                continue;
            }
            if let Some((p, dist)) = f.far {
                if pick.is_none_or(|(_, _, bd)| dist > bd) {
                    pick = Some((fi, p, dist));
                }
            }
        }
        let Some((f0, pi, _)) = pick else { break };
        let p = pts[pi as usize];
        // Visible faces: flood from f0 across edges while p is above.
        visible.clear();
        is_visible.resize(faces.len(), false);
        stack.clear();
        stack.push(f0);
        is_visible[f0] = true;
        while let Some(fi) = stack.pop() {
            visible.push(fi);
            let v = faces[fi].v;
            for k in 0..3 {
                let (s, t) = (v[k], v[(k + 1) % 3]);
                let Some(&g) = edge_face.get(&(t, s)) else {
                    continue;
                };
                if is_visible[g] || !faces[g].alive {
                    continue;
                }
                if dot(faces[g].n, p) - faces[g].d > eps {
                    is_visible[g] = true;
                    stack.push(g);
                }
            }
        }
        // Horizon: edges of visible faces whose twin face is not visible,
        // in visible-face order (deterministic).
        horizon.clear();
        for &fi in &visible {
            let v = faces[fi].v;
            for k in 0..3 {
                let (s, t) = (v[k], v[(k + 1) % 3]);
                let twin = edge_face.get(&(t, s)).copied();
                if twin.is_none_or(|g| !is_visible[g]) {
                    horizon.push((s, t));
                }
            }
        }
        // Retire the visible faces, keep their outside points.
        let mut orphans: Vec<u32> = Vec::new();
        for &fi in &visible {
            let f = &mut faces[fi];
            f.alive = false;
            orphans.append(&mut f.outside);
            f.far = None;
            for k in 0..3 {
                let e = (f.v[k], f.v[(k + 1) % 3]);
                if edge_face.get(&e) == Some(&fi) {
                    edge_face.remove(&e);
                }
            }
        }
        for &fi in &visible {
            is_visible[fi] = false;
        }
        // Cone of new faces from the horizon to p.
        let first_new = faces.len();
        for &(s, t) in &horizon {
            let v = [s, t, pi];
            let (n, d) = plane(pts, v);
            let fi = faces.len();
            faces.push(Face {
                v,
                n,
                d,
                outside: Vec::new(),
                far: None,
                alive: true,
            });
            for k in 0..3 {
                edge_face.insert((v[k], v[(k + 1) % 3]), fi);
            }
        }
        is_visible.resize(faces.len(), false);
        on_hull[pi as usize] = true;
        hull_vertices += 1;
        let end = faces.len();
        for q in orphans {
            if q == pi {
                continue;
            }
            assign(&mut faces, first_new..end, q, pts[q as usize], eps);
        }
    }

    // Collect live faces, compact vertices (in first-use order).
    let mut map = vec![u32::MAX; pts.len()];
    let mut out = Hull::default();
    for f in faces.iter().filter(|f| f.alive) {
        let mut t = [0u32; 3];
        for k in 0..3 {
            let i = f.v[k] as usize;
            if map[i] == u32::MAX {
                map[i] = out.points.len() as u32;
                out.points.push(pts[i]);
            }
            t[k] = map[i];
        }
        out.tris.push(t);
    }
    Ok(out)
}

/// Puts point `i` in the outside set of the first face in `range` it is
/// above (by more than `eps`); points above none are inside and dropped.
fn assign(faces: &mut [Face], range: std::ops::Range<usize>, i: u32, p: V3, eps: f64) {
    for fi in range {
        let f = &mut faces[fi];
        if !f.alive {
            continue;
        }
        let dist = dot(f.n, p) - f.d;
        if dist > eps {
            f.outside.push(i);
            if f.far.is_none_or(|(_, d)| dist > d) {
                f.far = Some((i, dist));
            }
            return;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cube_pts() -> Vec<V3> {
        let mut v = Vec::new();
        for i in 0..8 {
            v.push([(i & 1) as f64, ((i >> 1) & 1) as f64, ((i >> 2) & 1) as f64]);
        }
        // Interior and face points that must not become vertices.
        v.push([0.5, 0.5, 0.5]);
        v.push([0.5, 0.5, 1.0]);
        v.push([0.25, 0.0, 0.75]);
        v
    }

    #[test]
    fn cube_hull() {
        let h = convex_hull(&cube_pts(), None).unwrap();
        assert_eq!(h.points.len(), 8);
        assert_eq!(h.tris.len(), 12);
        assert!((h.volume() - 1.0).abs() < 1e-12);
        assert_eq!(h.max_outside(&cube_pts()), 0.0);
    }

    #[test]
    fn sphere_points_and_cap() {
        // Fibonacci sphere: every point is on the hull.
        let n = 400;
        let pts: Vec<V3> = (0..n)
            .map(|i| {
                let y = 1.0 - 2.0 * (i as f64 + 0.5) / n as f64;
                let r = (1.0 - y * y).sqrt();
                let a = i as f64 * 2.399_963_229_728_653;
                // cos/sin from a rotation recurrence would be overkill here.
                [r * a.cos(), y, r * a.sin()]
            })
            .collect();
        let h = convex_hull(&pts, None).unwrap();
        assert_eq!(h.points.len(), n);
        assert_eq!(h.tris.len(), 2 * n - 4);
        assert!(h.max_outside(&pts) < 1e-9);
        let capped = convex_hull(&pts, Some(32)).unwrap();
        assert_eq!(capped.points.len(), 32);
        assert!(capped.volume() < h.volume());
        assert!(capped.volume() > 0.6 * h.volume());
    }

    #[test]
    fn flat_input_is_an_error() {
        let pts = [
            [0.0, 0.0, 0.0],
            [1.0, 0.0, 0.0],
            [0.0, 1.0, 0.0],
            [1.0, 1.0, 0.0],
        ];
        assert_eq!(convex_hull(&pts, None), Err(HullError::Flat));
        assert_eq!(convex_hull(&[], None), Err(HullError::TooFewPoints));
    }
}
