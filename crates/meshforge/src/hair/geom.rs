//! Small geometry kit for the hair code: closest points, triangle tests and a
//! uniform grid. Textbook algorithms (Ericson, "Real-Time Collision
//! Detection"; Moller-Trumbore), written here so `hair` needs no other
//! feature.

use crate::math::{add, cross, dot, length, normalize, scale, sub, Point3, Vec3};

#[inline]
pub(crate) fn lerp3(a: Point3, b: Point3, t: f32) -> Point3 {
    [a[0] + (b[0] - a[0]) * t, a[1] + (b[1] - a[1]) * t, a[2] + (b[2] - a[2]) * t]
}

#[inline]
pub(crate) fn dist(a: Point3, b: Point3) -> f32 {
    length(sub(a, b))
}

#[inline]
pub(crate) fn smoothstep(e0: f32, e1: f32, x: f32) -> f32 {
    let t = ((x - e0) / (e1 - e0)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

/// Unit normal of a triangle (zero for a degenerate one).
pub(crate) fn tri_normal(a: Point3, b: Point3, c: Point3) -> Vec3 {
    normalize(cross(sub(b, a), sub(c, a)))
}

/// Closest point on triangle `abc` to `p`, with its barycentric weights.
pub(crate) fn closest_on_tri(p: Point3, a: Point3, b: Point3, c: Point3) -> (Point3, [f32; 3]) {
    let ab = sub(b, a);
    let ac = sub(c, a);
    let ap = sub(p, a);
    let d1 = dot(ab, ap);
    let d2 = dot(ac, ap);
    if d1 <= 0.0 && d2 <= 0.0 {
        return (a, [1.0, 0.0, 0.0]);
    }
    let bp = sub(p, b);
    let d3 = dot(ab, bp);
    let d4 = dot(ac, bp);
    if d3 >= 0.0 && d4 <= d3 {
        return (b, [0.0, 1.0, 0.0]);
    }
    let vc = d1 * d4 - d3 * d2;
    if vc <= 0.0 && d1 >= 0.0 && d3 <= 0.0 {
        let v = d1 / (d1 - d3);
        return (add(a, scale(ab, v)), [1.0 - v, v, 0.0]);
    }
    let cp = sub(p, c);
    let d5 = dot(ab, cp);
    let d6 = dot(ac, cp);
    if d6 >= 0.0 && d5 <= d6 {
        return (c, [0.0, 0.0, 1.0]);
    }
    let vb = d5 * d2 - d1 * d6;
    if vb <= 0.0 && d2 >= 0.0 && d6 <= 0.0 {
        let w = d2 / (d2 - d6);
        return (add(a, scale(ac, w)), [1.0 - w, 0.0, w]);
    }
    let va = d3 * d6 - d5 * d4;
    if va <= 0.0 && (d4 - d3) >= 0.0 && (d5 - d6) >= 0.0 {
        let w = (d4 - d3) / ((d4 - d3) + (d5 - d6));
        return (add(b, scale(sub(c, b), w)), [0.0, 1.0 - w, w]);
    }
    let denom = 1.0 / (va + vb + vc);
    let v = vb * denom;
    let w = vc * denom;
    (add(a, add(scale(ab, v), scale(ac, w))), [1.0 - v - w, v, w])
}

/// Closest point on segment `ab` to `p` and its parameter in [0, 1].
pub(crate) fn closest_on_seg(p: Point3, a: Point3, b: Point3) -> (Point3, f32) {
    let ab = sub(b, a);
    let l2 = dot(ab, ab);
    if l2 <= 0.0 {
        return (a, 0.0);
    }
    let t = (dot(sub(p, a), ab) / l2).clamp(0.0, 1.0);
    (add(a, scale(ab, t)), t)
}

/// Segment `p0 p1` against triangle `abc` (Moller-Trumbore); the segment
/// parameter of the hit, strictly inside both.
pub(crate) fn seg_tri(p0: Point3, p1: Point3, a: Point3, b: Point3, c: Point3) -> Option<f32> {
    let d = sub(p1, p0);
    let e1 = sub(b, a);
    let e2 = sub(c, a);
    let h = cross(d, e2);
    let det = dot(e1, h);
    if det.abs() < 1e-14 {
        return None;
    }
    let inv = 1.0 / det;
    let s = sub(p0, a);
    let u = inv * dot(s, h);
    if !(0.0..=1.0).contains(&u) {
        return None;
    }
    let q = cross(s, e1);
    let v = inv * dot(d, q);
    if v < 0.0 || u + v > 1.0 {
        return None;
    }
    let t = inv * dot(e2, q);
    if t > 1e-6 && t < 1.0 - 1e-6 {
        Some(t)
    } else {
        None
    }
}

/// Ray (origin, unit direction) against triangle; distance of the hit.
pub(crate) fn ray_tri(o: Point3, d: Vec3, max_t: f32, a: Point3, b: Point3, c: Point3) -> Option<f32> {
    seg_tri(o, add(o, scale(d, max_t)), a, b, c).map(|t| t * max_t)
}

/// Do two triangles cross (an edge of one passes through the other)?
/// Touching and coplanar pairs count as not crossing.
pub(crate) fn tris_cross(t: [Point3; 3], u: [Point3; 3]) -> bool {
    for k in 0..3 {
        if seg_tri(t[k], t[(k + 1) % 3], u[0], u[1], u[2]).is_some() {
            return true;
        }
        if seg_tri(u[k], u[(k + 1) % 3], t[0], t[1], t[2]).is_some() {
            return true;
        }
    }
    false
}

/// Axis-aligned box of points.
pub(crate) fn bbox(pts: impl IntoIterator<Item = Point3>) -> (Point3, Point3) {
    let mut lo = [f32::INFINITY; 3];
    let mut hi = [f32::NEG_INFINITY; 3];
    for p in pts {
        for k in 0..3 {
            lo[k] = lo[k].min(p[k]);
            hi[k] = hi[k].max(p[k]);
        }
    }
    (lo, hi)
}

/// Uniform grid over item boxes (triangles, segments, points).
pub(crate) struct Grid {
    origin: Point3,
    cell: f32,
    dims: [usize; 3],
    start: Vec<u32>,
    items: Vec<u32>,
}

impl Grid {
    /// Builds a grid of `boxes`; `cell` <= 0 picks one from the box sizes.
    pub(crate) fn build(boxes: &[(Point3, Point3)], cell: f32) -> Grid {
        let (mut lo, mut hi) = bbox(boxes.iter().flat_map(|b| [b.0, b.1]));
        if boxes.is_empty() {
            lo = [0.0; 3];
            hi = [0.0; 3];
        }
        let ext = sub(hi, lo);
        let mut cell = cell;
        if cell <= 0.0 || !cell.is_finite() {
            let mean: f32 = boxes
                .iter()
                .map(|b| (b.1[0] - b.0[0]).max(b.1[1] - b.0[1]).max(b.1[2] - b.0[2]))
                .sum::<f32>()
                / boxes.len().max(1) as f32;
            let vol = (ext[0].max(1e-6) * ext[1].max(1e-6) * ext[2].max(1e-6)) / boxes.len().max(1) as f32;
            cell = mean.max(vol.cbrt() * 0.5);
        }
        let maxext = ext[0].max(ext[1]).max(ext[2]);
        cell = cell.max(maxext / 96.0).max(1e-5);
        let dims = [
            ((ext[0] / cell) as usize + 1).max(1),
            ((ext[1] / cell) as usize + 1).max(1),
            ((ext[2] / cell) as usize + 1).max(1),
        ];
        let n = dims[0] * dims[1] * dims[2];
        let mut count = vec![0u32; n + 1];
        let mut g = Grid {
            origin: lo,
            cell,
            dims,
            start: Vec::new(),
            items: Vec::new(),
        };
        for b in boxes {
            let (a, z) = g.range(b.0, b.1);
            for x in a[0]..=z[0] {
                for y in a[1]..=z[1] {
                    for w in a[2]..=z[2] {
                        count[g.idx(x, y, w) + 1] += 1;
                    }
                }
            }
        }
        for i in 0..n {
            count[i + 1] += count[i];
        }
        let mut fill = count.clone();
        g.items = vec![0; count[n] as usize];
        for (i, b) in boxes.iter().enumerate() {
            let (a, z) = g.range(b.0, b.1);
            for x in a[0]..=z[0] {
                for y in a[1]..=z[1] {
                    for w in a[2]..=z[2] {
                        let c = g.idx(x, y, w);
                        g.items[fill[c] as usize] = i as u32;
                        fill[c] += 1;
                    }
                }
            }
        }
        g.start = count;
        g
    }

    #[inline]
    fn idx(&self, x: usize, y: usize, z: usize) -> usize {
        (z * self.dims[1] + y) * self.dims[0] + x
    }

    fn coord(&self, p: Point3) -> [usize; 3] {
        let mut c = [0usize; 3];
        for k in 0..3 {
            let v = ((p[k] - self.origin[k]) / self.cell).floor();
            c[k] = if v.is_nan() || v < 0.0 { 0 } else { (v as usize).min(self.dims[k] - 1) };
        }
        c
    }

    fn range(&self, lo: Point3, hi: Point3) -> ([usize; 3], [usize; 3]) {
        (self.coord(lo), self.coord(hi))
    }

    /// Items whose cells touch the box (sorted, unique).
    pub(crate) fn query(&self, lo: Point3, hi: Point3, out: &mut Vec<u32>) {
        out.clear();
        let (a, z) = self.range(lo, hi);
        for x in a[0]..=z[0] {
            for y in a[1]..=z[1] {
                for w in a[2]..=z[2] {
                    let c = self.idx(x, y, w);
                    out.extend_from_slice(&self.items[self.start[c] as usize..self.start[c + 1] as usize]);
                }
            }
        }
        out.sort_unstable();
        out.dedup();
    }

    pub(crate) fn cell(&self) -> f32 {
        self.cell
    }
}

/// A triangle surface with a grid for closest-point queries (the head).
pub(crate) struct Surface<'a> {
    pub pos: &'a [Point3],
    pub tris: &'a [[u32; 3]],
    pub vnormal: Vec<Vec3>,
    grid: Grid,
    lo: Point3,
    hi: Point3,
}

/// Closest-point hit on a [`Surface`].
#[derive(Clone, Copy, Debug)]
pub(crate) struct Hit {
    pub tri: u32,
    pub bary: [f32; 3],
    pub point: Point3,
    pub dist: f32,
}

impl<'a> Surface<'a> {
    pub(crate) fn new(pos: &'a [Point3], tris: &'a [[u32; 3]]) -> Surface<'a> {
        let boxes: Vec<(Point3, Point3)> = tris
            .iter()
            .map(|t| bbox([pos[t[0] as usize], pos[t[1] as usize], pos[t[2] as usize]]))
            .collect();
        let grid = Grid::build(&boxes, 0.0);
        let mut vn = vec![[0.0f32; 3]; pos.len()];
        for t in tris {
            let (a, b, c) = (pos[t[0] as usize], pos[t[1] as usize], pos[t[2] as usize]);
            let n = cross(sub(b, a), sub(c, a)); // area weighted
            for &v in t {
                vn[v as usize] = add(vn[v as usize], n);
            }
        }
        for n in &mut vn {
            *n = normalize(*n);
        }
        let (lo, hi) = bbox(pos.iter().copied());
        Surface {
            pos,
            tris,
            vnormal: vn,
            grid,
            lo,
            hi,
        }
    }

    /// Could `p` be within `margin` of the surface or inside it? False
    /// only when `p` is outside the surface's box grown by `margin`.
    pub(crate) fn near(&self, p: Point3, margin: f32) -> bool {
        (0..3).all(|k| p[k] >= self.lo[k] - margin && p[k] <= self.hi[k] + margin)
    }

    pub(crate) fn tri_pts(&self, t: u32) -> [Point3; 3] {
        let t = self.tris[t as usize];
        [self.pos[t[0] as usize], self.pos[t[1] as usize], self.pos[t[2] as usize]]
    }

    /// Interpolated (smooth) normal at a hit.
    pub(crate) fn normal_at(&self, tri: u32, bary: [f32; 3]) -> Vec3 {
        let t = self.tris[tri as usize];
        let mut n = [0.0; 3];
        for k in 0..3 {
            n = add(n, scale(self.vnormal[t[k] as usize], bary[k]));
        }
        let n = normalize(n);
        if n == [0.0; 3] {
            let p = self.tri_pts(tri);
            tri_normal(p[0], p[1], p[2])
        } else {
            n
        }
    }

    pub(crate) fn point_at(&self, tri: u32, bary: [f32; 3]) -> Point3 {
        let p = self.tri_pts(tri);
        add(add(scale(p[0], bary[0]), scale(p[1], bary[1])), scale(p[2], bary[2]))
    }

    /// Closest point on the surface (exact, expanding search).
    pub(crate) fn closest(&self, p: Point3, buf: &mut Vec<u32>) -> Option<Hit> {
        if self.tris.is_empty() {
            return None;
        }
        let mut r = self.grid.cell();
        let mut best: Option<Hit> = None;
        for _ in 0..24 {
            self.grid.query(sub(p, [r; 3]), add(p, [r; 3]), buf);
            for &t in buf.iter() {
                let q = self.tri_pts(t);
                let (c, b) = closest_on_tri(p, q[0], q[1], q[2]);
                let d = dist(c, p);
                if best.is_none_or(|h| d < h.dist || (d == h.dist && t < h.tri)) {
                    best = Some(Hit {
                        tri: t,
                        bary: b,
                        point: c,
                        dist: d,
                    });
                }
            }
            if let Some(h) = best {
                if h.dist <= r {
                    return best;
                }
            }
            r *= 2.0;
        }
        best
    }

    /// Signed distance along the smooth normal at the closest point
    /// (negative inside), with the hit.
    pub(crate) fn signed(&self, p: Point3, buf: &mut Vec<u32>) -> Option<(f32, Hit)> {
        let h = self.closest(p, buf)?;
        let n = self.normal_at(h.tri, h.bary);
        let s = dot(sub(p, h.point), n);
        let sd = if s < 0.0 { -h.dist } else { h.dist };
        Some((sd, h))
    }
}
