//! Proportional editing: moving, turning or scaling some vertices takes the
//! ones around them along, less the further away they are (Blender's
//! Proportional Editing, written from its manual and measured results).
//!
//! A vertex at distance `d < radius` from the nearest chosen vertex gets
//! the weight `falloff(1 - d / radius)`. Distances are straight lines, or
//! with `connected` along the surface: a fast-marching sweep over the
//! faces that unfolds each one, so on flat ground they equal straight
//! distances instead of the longer way along the edges, and other parts of
//! the mesh are never reached.
//!
//! [`proportional_transform`] applies `weight` of a transform to each
//! vertex: scale `1 + (s - 1) w`, a turn by `w` times the angle about the
//! rotation's axis, then `w` times the translation.

use super::util::collect;
use crate::handles::VertId;
use crate::math::{Point3, Scalar, Vec3};
use crate::mesh::Mesh;
use crate::strands::kdtree::{KdTree, Nearest};
use std::cmp::Ordering;
use std::collections::BinaryHeap;

/// Shape of the influence between the chosen vertices (1) and the radius
/// (0), as a function of `t = 1 - distance / radius`. Also the profile
/// shapes of a bridge.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum Falloff {
    /// `3t^2 - 2t^3`.
    #[default]
    Smooth,
    /// A quarter circle: `sqrt(2t - t^2)`.
    Sphere,
    /// `sqrt(t)`.
    Root,
    /// `t (2 - t)`.
    InverseSquare,
    /// `t^2`.
    Sharp,
    /// `t`.
    Linear,
    /// 1 everywhere inside the radius.
    Constant,
}

impl Falloff {
    /// The influence at `t` (clamped to `0..=1`; 1 at the chosen vertices).
    pub fn at(self, t: Scalar) -> Scalar {
        let t = t.clamp(0.0, 1.0);
        match self {
            Falloff::Smooth => t * t * (3.0 - 2.0 * t),
            Falloff::Sphere => (t * (2.0 - t)).sqrt(),
            Falloff::Root => t.sqrt(),
            Falloff::InverseSquare => t * (2.0 - t),
            Falloff::Sharp => t * t,
            Falloff::Linear => t,
            Falloff::Constant => 1.0,
        }
    }
}

/// Every vertex a proportional edit of `verts` touches with its weight in
/// `(0, 1]`, ascending by vertex. Dead vertices are skipped; a `radius`
/// that is not positive leaves just `verts`.
pub fn proportional_weights(
    mesh: &Mesh,
    verts: &[VertId],
    radius: Scalar,
    falloff: Falloff,
    connected: bool,
) -> Vec<(VertId, Scalar)> {
    let n = mesh.v_he.len();
    let mut chosen = vec![false; n];
    let mut ids: Vec<u32> = Vec::new();
    for &v in verts {
        if mesh.is_vertex_alive(v) && !std::mem::replace(&mut chosen[v.index()], true) {
            ids.push(v.0);
        }
    }
    if ids.is_empty() {
        return Vec::new();
    }
    let w: Vec<Scalar> = if radius <= 0.0 || radius.is_nan() {
        chosen.iter().map(|&c| f32::from(u8::from(c))).collect()
    } else {
        let weigh = |d: f64| {
            if d < radius as f64 {
                falloff.at((1.0 - d / radius as f64) as f32)
            } else {
                0.0
            }
        };
        if connected {
            surface_distances(mesh, &ids, radius as f64)
                .into_iter()
                .map(weigh)
                .collect()
        } else {
            let pts: Vec<Point3> = ids.iter().map(|&v| mesh.pos[v as usize]).collect();
            // Vertices out of the chosen ones' grown box are out of reach.
            let (mut lo, mut hi) = ([f32::INFINITY; 3], [f32::NEG_INFINITY; 3]);
            for p in &pts {
                for k in 0..3 {
                    lo[k] = lo[k].min(p[k]);
                    hi[k] = hi[k].max(p[k]);
                }
            }
            let tree = KdTree::new(&pts, &ids);
            collect(n, |i| {
                if chosen[i] {
                    return 1.0;
                }
                let p = mesh.pos[i];
                if !mesh.is_vertex_alive(VertId(i as u32))
                    || (0..3).any(|k| p[k] < lo[k] - radius || p[k] > hi[k] + radius)
                {
                    return 0.0;
                }
                let mut near = Nearest::default();
                tree.nearest(p, 1, &mut near);
                near.first().map_or(0.0, |x| weigh((x.0 as f64).sqrt()))
            })
        }
    };
    (0..n)
        .filter(|&i| w[i] > 0.0)
        .map(|i| (VertId(i as u32), w[i]))
        .collect()
}

/// A heap entry: nearest first, ties by vertex id.
struct At(f64, u32);

impl PartialEq for At {
    fn eq(&self, o: &Self) -> bool {
        self.cmp(o) == Ordering::Equal
    }
}
impl Eq for At {}
impl PartialOrd for At {
    fn partial_cmp(&self, o: &Self) -> Option<Ordering> {
        Some(self.cmp(o))
    }
}
impl Ord for At {
    fn cmp(&self, o: &Self) -> Ordering {
        o.0.total_cmp(&self.0).then(o.1.cmp(&self.1))
    }
}

/// Faces with more corners than this only pass distances along their edges
/// (a big n-gon would try every pair of corners).
const MAX_UNFOLD: usize = 8;

/// Distance over the surface from the nearest of `from` to every vertex
/// slot; infinity from `limit` on.
fn surface_distances(mesh: &Mesh, from: &[u32], limit: f64) -> Vec<f64> {
    let p = |v: u32| mesh.pos[v as usize].map(|x| x as f64);
    let dist = |a: [f64; 3], b: [f64; 3]| {
        let d = [a[0] - b[0], a[1] - b[1], a[2] - b[2]];
        (d[0] * d[0] + d[1] * d[1] + d[2] * d[2]).sqrt()
    };
    let mut d = vec![f64::INFINITY; mesh.v_he.len()];
    let mut done = vec![false; mesh.v_he.len()];
    let mut heap = BinaryHeap::new();
    for &v in from {
        d[v as usize] = 0.0;
        heap.push(At(0.0, v));
    }
    let mut ring: Vec<u32> = Vec::new();
    while let Some(At(dv, v)) = heap.pop() {
        if std::mem::replace(&mut done[v as usize], true) {
            continue;
        }
        let pv = p(v);
        for h in mesh.vertex_outgoing(VertId(v)) {
            let mut reach = |x: u32, dx: f64| {
                if dx < d[x as usize] && dx < limit && !done[x as usize] {
                    d[x as usize] = dx;
                    heap.push(At(dx, x));
                }
            };
            let w = mesh.to_vertex(h).0;
            reach(w, dv + dist(pv, p(w)));
            if mesh.face(h).is_none() {
                continue;
            }
            ring.clear();
            ring.extend(
                mesh.loop_halfedges(h)
                    .skip(1)
                    .take(MAX_UNFOLD)
                    .map(|h| mesh.from_vertex(h).0),
            );
            if ring.len() >= MAX_UNFOLD {
                continue;
            }
            // Straight across the face from v, and on past the segment
            // between v and another settled corner.
            for &x in &ring {
                if !done[x as usize] {
                    reach(x, dv + dist(pv, p(x)));
                }
            }
        }
        // Unfolding: with the face laid flat, the source seen from v and u
        // is a point behind v-u; x is as far as the straight line to it.
        for h in mesh.vertex_outgoing(VertId(v)) {
            if mesh.face(h).is_none() {
                continue;
            }
            ring.clear();
            ring.extend(
                mesh.loop_halfedges(h)
                    .skip(1)
                    .take(MAX_UNFOLD)
                    .map(|h| mesh.from_vertex(h).0),
            );
            if ring.len() >= MAX_UNFOLD {
                continue;
            }
            for &u in &ring {
                if !done[u as usize] {
                    continue;
                }
                let pu = p(u);
                let du = d[u as usize];
                for &x in &ring {
                    if done[x as usize] {
                        continue;
                    }
                    if let Some(dx) = unfold(pv, dv, pu, du, p(x)) {
                        let dx = dx.max(dv);
                        if dx < d[x as usize] && dx < limit {
                            d[x as usize] = dx;
                            heap.push(At(dx, x));
                        }
                    }
                }
            }
        }
    }
    d
}

/// Distance at `x` from a source at `dv` from `v` and `du` from `u`, on the
/// other side of `v-u` in the plane of the three points; `None` if no such
/// source exists or the straight line misses the segment.
fn unfold(v: [f64; 3], dv: f64, u: [f64; 3], du: f64, x: [f64; 3]) -> Option<f64> {
    let e: [f64; 3] = std::array::from_fn(|k| u[k] - v[k]);
    let f: [f64; 3] = std::array::from_fn(|k| x[k] - v[k]);
    let dot = |a: &[f64; 3], b: &[f64; 3]| a[0] * b[0] + a[1] * b[1] + a[2] * b[2];
    let c = dot(&e, &e).sqrt();
    if c <= 0.0 {
        return None;
    }
    // v at the origin, u at (c, 0), x at (px, py >= 0), the source below.
    let px = dot(&e, &f) / c;
    let py = (dot(&f, &f) - px * px).max(0.0).sqrt();
    let sx = (dv * dv - du * du + c * c) / (2.0 * c);
    let sy2 = dv * dv - sx * sx;
    if sy2 < 0.0 {
        return None;
    }
    let sy = sy2.sqrt();
    let h = sy + py;
    if h <= 0.0 {
        return None;
    }
    let cross = sx + (px - sx) * (sy / h);
    (cross >= 0.0 && cross <= c).then(|| ((px - sx) * (px - sx) + h * h).sqrt())
}

/// A transform about `pivot`: scale, then turn, then move.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct WeightedTransform {
    /// Fixed point of the scale and the turn.
    pub pivot: Point3,
    /// Scale factors.
    pub scale: Vec3,
    /// Rotation axis (unit) and angle in radians, as [`axis_angle`] gives.
    pub axis: Vec3,
    /// See `axis`.
    pub angle: Scalar,
    /// Translation.
    pub translate: Vec3,
}

impl Default for WeightedTransform {
    /// Changes nothing.
    fn default() -> Self {
        WeightedTransform {
            pivot: [0.0; 3],
            scale: [1.0; 3],
            axis: [0.0, 1.0, 0.0],
            angle: 0.0,
            translate: [0.0; 3],
        }
    }
}

/// Rotation matrix (rows) of Euler angles in degrees, applied X, then Y,
/// then Z (the same bits on every target).
pub fn euler_xyz_rows(deg: Vec3) -> [[Scalar; 3]; 3] {
    let sc = deg.map(|d| {
        let a = (d as f64).to_radians();
        (libm::sin(a), libm::cos(a))
    });
    let [(sx, cx), (sy, cy), (sz, cz)] = sc;
    [
        [cz * cy, cz * sy * sx - sz * cx, cz * sy * cx + sz * sx],
        [sz * cy, sz * sy * sx + cz * cx, sz * sy * cx - cz * sx],
        [-sy, cy * sx, cy * cx],
    ]
    .map(|r| r.map(|x| x as f32))
}

/// Axis (unit) and angle in `0..=pi` of rotation matrix `r` (rows).
pub fn axis_angle(r: &[[Scalar; 3]; 3]) -> (Vec3, Scalar) {
    let r = r.map(|x| x.map(|y| y as f64));
    // The quaternion's largest component first (stable at every angle).
    let t = r[0][0] + r[1][1] + r[2][2];
    let q = if t > 0.0 {
        [
            1.0 + t,
            r[2][1] - r[1][2],
            r[0][2] - r[2][0],
            r[1][0] - r[0][1],
        ]
    } else if r[0][0] >= r[1][1] && r[0][0] >= r[2][2] {
        [
            r[2][1] - r[1][2],
            1.0 + r[0][0] - r[1][1] - r[2][2],
            r[0][1] + r[1][0],
            r[0][2] + r[2][0],
        ]
    } else if r[1][1] >= r[2][2] {
        [
            r[0][2] - r[2][0],
            r[0][1] + r[1][0],
            1.0 - r[0][0] + r[1][1] - r[2][2],
            r[1][2] + r[2][1],
        ]
    } else {
        [
            r[1][0] - r[0][1],
            r[0][2] + r[2][0],
            r[1][2] + r[2][1],
            1.0 - r[0][0] - r[1][1] + r[2][2],
        ]
    };
    let s = if q[0] < 0.0 { -1.0 } else { 1.0 };
    let l = (q[1] * q[1] + q[2] * q[2] + q[3] * q[3]).sqrt();
    if l <= 1e-12 * q[0].abs() {
        return ([1.0, 0.0, 0.0], 0.0);
    }
    (
        [q[1], q[2], q[3]].map(|x| (s * x / l) as f32),
        (2.0 * libm::atan2(l, s * q[0])) as f32,
    )
}

impl WeightedTransform {
    /// The linear part at weight `w` (rows).
    fn linear(&self, w: f64) -> [[f64; 3]; 3] {
        let s = self.scale.map(|s| 1.0 + (s as f64 - 1.0) * w);
        if self.angle == 0.0 {
            return [[s[0], 0.0, 0.0], [0.0, s[1], 0.0], [0.0, 0.0, s[2]]];
        }
        let a = self.angle as f64 * w;
        let (sn, c) = (libm::sin(a), libm::cos(a));
        let [x, y, z] = self.axis.map(|x| x as f64);
        let k = 1.0 - c;
        let r = [
            [c + x * x * k, x * y * k - z * sn, x * z * k + y * sn],
            [y * x * k + z * sn, c + y * y * k, y * z * k - x * sn],
            [z * x * k - y * sn, z * y * k + x * sn, c + z * z * k],
        ];
        r.map(|row| [row[0] * s[0], row[1] * s[1], row[2] * s[2]])
    }
}

/// Applies `t` to every vertex of `weights` (as [`proportional_weights`]
/// gives them) at its weight. Shape-key offsets turn and scale with their
/// vertices.
pub fn proportional_transform(
    mesh: &mut Mesh,
    weights: &[(VertId, Scalar)],
    t: &WeightedTransform,
) {
    let keyed = crate::shape_keys::has_offsets(mesh) && (t.angle != 0.0 || t.scale != [1.0; 3]);
    let pv = t.pivot.map(|x| x as f64);
    let new: Vec<Point3> = {
        let pos = &mesh.pos;
        collect(weights.len(), |i| {
            let (v, w) = weights[i];
            let l = t.linear(w as f64);
            let p = pos[v.index()];
            let d: [f64; 3] = std::array::from_fn(|k| p[k] as f64 - pv[k]);
            std::array::from_fn(|k| {
                (pv[k]
                    + l[k][0] * d[0]
                    + l[k][1] * d[1]
                    + l[k][2] * d[2]
                    + w as f64 * t.translate[k] as f64) as f32
            })
        })
    };
    for (&(v, _), p) in weights.iter().zip(new) {
        mesh.pos[v.index()] = p;
    }
    if keyed {
        for &(v, w) in weights {
            let l = t.linear(w as f64).map(|r| r.map(|x| x as f32));
            crate::shape_keys::transform_offsets(mesh, &l, Some(&[v.0]));
        }
    }
}

#[cfg(test)]
mod tests;
