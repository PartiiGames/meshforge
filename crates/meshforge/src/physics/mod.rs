//! Rigid-body physics descriptions: what a physics engine needs to simulate
//! a model, worked out from its geometry. meshforge only describes physics;
//! the engine (Partii pins Rapier) simulates it.
//!
//! * [`mass`]: volume, mass, centre of mass and the inertia tensor of a
//!   closed mesh (exact for the polyhedron), with its principal axes.
//! * [`hull`]: 3D convex hulls (quickhull), optionally capped to a vertex
//!   count.
//! * [`fit`]: box / sphere / capsule / cylinder colliders fitted around a
//!   mesh, and each shape's fit error (volume over and under the mesh).
//! * [`decompose`]: approximate convex decomposition into a few hulls.
//! * [`axes`]: rotation axes from geometry: a round part's symmetry axis and
//!   the cylindrical surfaces (shafts, bores, drilled holes) of a part.
//!
//! Everything is computed in `f64` with `+ - * / sqrt` only, in a fixed
//! order, so native and wasm32 builds give the same bits.
//!
//! Conventions match Rapier and glTF: metres, kilograms, Y up; capsules and
//! cylinders lie along their local Y axis.
// `!(x > 0.0)` deliberately treats NaN as "not positive".
#![allow(clippy::neg_cmp_op_on_partial_ord)]

pub mod axes;
pub mod decompose;
pub mod fit;
pub mod hull;
pub mod mass;
pub(crate) mod solid;

use crate::Mesh;

/// A 3D vector in `f64`.
pub type V3 = [f64; 3];

/// A closed (or not) triangle soup in `f64`: the input of every physics
/// computation. Only vertices used by a triangle are kept.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Solid {
    /// Positions.
    pub pos: Vec<V3>,
    /// Triangles (indices into `pos`), counter-clockwise seen from outside.
    pub tris: Vec<[u32; 3]>,
}

impl Solid {
    /// The mesh's triangulation, vertices compacted to those in use.
    pub fn from_mesh(m: &Mesh) -> Solid {
        let p = m.positions();
        let mut map = vec![u32::MAX; p.len()];
        let mut pos = Vec::new();
        let mut tris = Vec::new();
        for t in m.to_triangles() {
            let mut out = [0u32; 3];
            for (k, &v) in t.iter().enumerate() {
                let v = v as usize;
                if map[v] == u32::MAX {
                    map[v] = pos.len() as u32;
                    pos.push(p[v].map(f64::from));
                }
                out[k] = map[v];
            }
            tris.push(out);
        }
        Solid { pos, tris }
    }

    /// Bounding box `(min, max)`; `None` when empty.
    pub fn bounds(&self) -> Option<(V3, V3)> {
        bounds(&self.pos)
    }

    /// Signed volume (positive for an outward-facing closed mesh).
    pub fn volume(&self) -> f64 {
        let Some((lo, hi)) = self.bounds() else {
            return 0.0;
        };
        let o = mid(lo, hi);
        let mut v = 0.0;
        for t in &self.tris {
            let [a, b, c] = t.map(|i| sub(self.pos[i as usize], o));
            v += det3(a, b, c);
        }
        v / 6.0
    }
}

/// Bounding box of points.
pub fn bounds(p: &[V3]) -> Option<(V3, V3)> {
    let first = *p.first()?;
    let (mut lo, mut hi) = (first, first);
    for q in p {
        for k in 0..3 {
            lo[k] = lo[k].min(q[k]);
            hi[k] = hi[k].max(q[k]);
        }
    }
    Some((lo, hi))
}

#[inline]
pub(crate) fn add(a: V3, b: V3) -> V3 {
    [a[0] + b[0], a[1] + b[1], a[2] + b[2]]
}
#[inline]
pub(crate) fn sub(a: V3, b: V3) -> V3 {
    [a[0] - b[0], a[1] - b[1], a[2] - b[2]]
}
#[inline]
pub(crate) fn scale(a: V3, s: f64) -> V3 {
    [a[0] * s, a[1] * s, a[2] * s]
}
#[inline]
pub(crate) fn dot(a: V3, b: V3) -> f64 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}
#[inline]
pub(crate) fn cross(a: V3, b: V3) -> V3 {
    [
        a[1] * b[2] - a[2] * b[1],
        a[2] * b[0] - a[0] * b[2],
        a[0] * b[1] - a[1] * b[0],
    ]
}
#[inline]
pub(crate) fn len(a: V3) -> f64 {
    dot(a, a).sqrt()
}
#[inline]
pub(crate) fn mid(a: V3, b: V3) -> V3 {
    [
        0.5 * (a[0] + b[0]),
        0.5 * (a[1] + b[1]),
        0.5 * (a[2] + b[2]),
    ]
}
/// Unit vector, or zero for a zero vector.
#[inline]
pub(crate) fn norm(a: V3) -> V3 {
    let l = len(a);
    if l > 0.0 {
        scale(a, 1.0 / l)
    } else {
        [0.0; 3]
    }
}
#[inline]
pub(crate) fn det3(a: V3, b: V3, c: V3) -> f64 {
    dot(a, cross(b, c))
}

/// A unit quaternion `[x, y, z, w]` (glTF order).
pub type Quat = [f64; 4];

/// Rotation matrix (columns = rotated basis vectors) to a unit quaternion
/// `[x, y, z, w]` with `w >= 0` (Shepperd's method).
pub fn quat_from_basis(c: [V3; 3]) -> Quat {
    // m[r][k] = c[k][r]
    let m = |r: usize, k: usize| c[k][r];
    let tr = m(0, 0) + m(1, 1) + m(2, 2);
    let q = if tr > 0.0 {
        let s = (tr + 1.0).sqrt() * 2.0;
        [
            (m(2, 1) - m(1, 2)) / s,
            (m(0, 2) - m(2, 0)) / s,
            (m(1, 0) - m(0, 1)) / s,
            0.25 * s,
        ]
    } else if m(0, 0) > m(1, 1) && m(0, 0) > m(2, 2) {
        let s = (1.0 + m(0, 0) - m(1, 1) - m(2, 2)).sqrt() * 2.0;
        [
            0.25 * s,
            (m(0, 1) + m(1, 0)) / s,
            (m(0, 2) + m(2, 0)) / s,
            (m(2, 1) - m(1, 2)) / s,
        ]
    } else if m(1, 1) > m(2, 2) {
        let s = (1.0 + m(1, 1) - m(0, 0) - m(2, 2)).sqrt() * 2.0;
        [
            (m(0, 1) + m(1, 0)) / s,
            0.25 * s,
            (m(1, 2) + m(2, 1)) / s,
            (m(0, 2) - m(2, 0)) / s,
        ]
    } else {
        let s = (1.0 + m(2, 2) - m(0, 0) - m(1, 1)).sqrt() * 2.0;
        [
            (m(0, 2) + m(2, 0)) / s,
            (m(1, 2) + m(2, 1)) / s,
            0.25 * s,
            (m(1, 0) - m(0, 1)) / s,
        ]
    };
    let l = (q[0] * q[0] + q[1] * q[1] + q[2] * q[2] + q[3] * q[3]).sqrt();
    let s = if q[3] < 0.0 { -1.0 / l } else { 1.0 / l };
    [q[0] * s, q[1] * s, q[2] * s, q[3] * s]
}

/// The basis (columns) of a unit quaternion.
pub fn basis_from_quat(q: Quat) -> [V3; 3] {
    let [x, y, z, w] = q;
    [
        [
            1.0 - 2.0 * (y * y + z * z),
            2.0 * (x * y + z * w),
            2.0 * (x * z - y * w),
        ],
        [
            2.0 * (x * y - z * w),
            1.0 - 2.0 * (x * x + z * z),
            2.0 * (y * z + x * w),
        ],
        [
            2.0 * (x * z + y * w),
            2.0 * (y * z - x * w),
            1.0 - 2.0 * (x * x + y * y),
        ],
    ]
}

/// A right-handed orthonormal basis whose column `k` is the unit vector `d`.
/// The other two columns are chosen deterministically from `d`.
pub fn basis_with_axis(d: V3, k: usize) -> [V3; 3] {
    let d = norm(d);
    // Helper: the world axis least aligned with d.
    let a = d.map(f64::abs);
    let helper = if a[0] <= a[1] && a[0] <= a[2] {
        [1.0, 0.0, 0.0]
    } else if a[1] <= a[2] {
        [0.0, 1.0, 0.0]
    } else {
        [0.0, 0.0, 1.0]
    };
    let u = norm(cross(helper, d));
    let v = cross(d, u);
    // Columns (k, k+1, k+2) = (d, u, v) cyclically: right-handed.
    let mut c = [[0.0; 3]; 3];
    c[k] = d;
    c[(k + 1) % 3] = u;
    c[(k + 2) % 3] = v;
    c
}

/// Rotates `v` by the basis (columns) `c`: `c * v`.
#[inline]
pub(crate) fn rot(c: &[V3; 3], v: V3) -> V3 {
    add(add(scale(c[0], v[0]), scale(c[1], v[1])), scale(c[2], v[2]))
}

/// Rotates `v` by the transpose of `c` (into the basis' local frame).
#[inline]
pub(crate) fn rot_t(c: &[V3; 3], v: V3) -> V3 {
    [dot(c[0], v), dot(c[1], v), dot(c[2], v)]
}

/// The direction `d` with the sign that makes its largest-magnitude
/// component positive (ties: the first such component), so `+Y` and `-Y`
/// both read as `+Y`.
pub fn canonical_dir(d: V3) -> V3 {
    let mut k = 0;
    for i in 1..3 {
        if d[i].abs() > d[k].abs() + 1e-12 {
            k = i;
        }
    }
    if d[k] < 0.0 {
        scale(d, -1.0)
    } else {
        d
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn quat_round_trip() {
        for d in [
            [0.0, 1.0, 0.0],
            [1.0, 2.0, 3.0],
            [0.0, 0.0, -1.0],
            [-1.0, 0.0, 0.0],
        ] {
            for k in 0..3 {
                let b = basis_with_axis(d, k);
                assert!((det3(b[0], b[1], b[2]) - 1.0).abs() < 1e-12);
                let q = quat_from_basis(b);
                let b2 = basis_from_quat(q);
                for i in 0..3 {
                    for j in 0..3 {
                        assert!((b[i][j] - b2[i][j]).abs() < 1e-12, "{d:?} {k}");
                    }
                }
            }
        }
        assert_eq!(
            quat_from_basis([[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]]),
            [0.0, 0.0, 0.0, 1.0]
        );
    }
}
