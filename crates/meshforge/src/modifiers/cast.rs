//! Cast: Blender's Cast modifier (move vertices towards a sphere, a
//! cylinder or a cuboid), written from its manual and measured against
//! headless Blender 5.0.1 as a black box.
//!
//! Every vector is taken from `center` (the object origin by default, as
//! Blender's with no control object). For each vertex `v` (relative to the
//! centre) the target `t` is:
//!
//! - sphere: `v` scaled to length `size`;
//! - cylinder: `v`'s part across the cylinder axis scaled to length `size`,
//!   its part along the axis kept;
//! - cuboid: `v` scaled about the centre until it meets the box with half
//!   sides `size` (per axis: the largest `|v|` along that axis when `size`
//!   is automatic).
//!
//! The vertex then moves `factor` of the way to `t`, only along the axes
//! in `axes` (the mask applies to the move, not to the shape). `size` is
//! `radius` when `size_from_radius` holds and `radius > 0`, else `size`
//! when it is > 0, else automatic: the mean distance of all vertices from
//! the centre for the sphere and the cylinder (Blender measures that in 3D
//! for the cylinder too), the per-axis bounds for the cuboid. A `radius`
//! > 0 leaves vertices farther than it from the centre where they are
//! (measured across the axis for the cylinder, as the largest coordinate
//! for the cuboid). Vertices at the centre (or on the cylinder's axis, or
//! with no coordinate to scale) stay.
//!
//! Blender's cylinder runs along its local Z; ours along `cylinder_axis`
//! (Y by default, meshforge's up). Blender's vertex group and control
//! object rotation and scale ("Use Transform") are not offered; `center`
//! stands for a control object's location with Use Transform off.

use crate::math::{Point3, Scalar, Vec3};
use crate::mesh::{Mesh, DEAD};

/// The shape a cast moves vertices towards.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
#[cfg_attr(
    feature = "command",
    derive(serde::Serialize, serde::Deserialize),
    serde(rename_all = "snake_case")
)]
pub enum CastShape {
    /// A sphere.
    #[default]
    Sphere,
    /// A cylinder along `cylinder_axis`.
    Cylinder,
    /// An axis-aligned box.
    Cuboid,
}

impl CastShape {
    /// `"sphere"`, `"cylinder"` or `"cuboid"`.
    pub fn as_str(self) -> &'static str {
        match self {
            CastShape::Sphere => "sphere",
            CastShape::Cylinder => "cylinder",
            CastShape::Cuboid => "cuboid",
        }
    }
}

/// Options of [`cast`] (Blender's defaults).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct CastOptions {
    /// Target shape (sphere).
    pub shape: CastShape,
    /// Share of the way to the shape; 0 keeps, 1 reaches it, others
    /// extrapolate (0.5).
    pub factor: Scalar,
    /// Only vertices within this distance of the centre move; 0 = all (0).
    pub radius: Scalar,
    /// The shape's size (radius, or the cuboid's half side); 0 = automatic (0).
    pub size: Scalar,
    /// Use `radius` as the size when it is > 0 (true).
    pub size_from_radius: bool,
    /// Axes along which vertices may move (all).
    pub axes: [bool; 3],
    /// The shape's centre (the origin).
    pub center: Vec3,
    /// The cylinder's axis, 0 = X, 1 = Y, 2 = Z (Y).
    pub cylinder_axis: usize,
}

impl Default for CastOptions {
    fn default() -> Self {
        CastOptions {
            shape: CastShape::Sphere,
            factor: 0.5,
            radius: 0.0,
            size: 0.0,
            size_from_radius: true,
            axes: [true; 3],
            center: [0.0; 3],
            cylinder_axis: 1,
        }
    }
}

/// What [`cast`] did.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct CastResult {
    /// Vertices that were moved (inside the radius, off the centre).
    pub moved: usize,
    /// The size used (automatic or given); for an automatic cuboid the
    /// largest of its three half sides.
    pub size: f64,
}

/// Casts the live vertices of `mesh` (see the module docs). Topology and
/// ids are unchanged.
pub fn cast(mesh: &mut Mesh, o: &CastOptions) -> CastResult {
    let live: Vec<u32> = (0..mesh.v_he.len() as u32)
        .filter(|&v| mesh.v_he[v as usize] != DEAD)
        .collect();
    cast_points(&mut mesh.pos, &live, o)
}

/// [`cast`] on the points `pos[i]` for `i` in `live`.
pub(crate) fn cast_points(pos: &mut [Point3], live: &[u32], o: &CastOptions) -> CastResult {
    let c = o.center.map(|x| x as f64);
    let rel = |p: Point3| -> [f64; 3] { std::array::from_fn(|k| p[k] as f64 - c[k]) };
    let len = |v: [f64; 3]| (v[0] * v[0] + v[1] * v[1] + v[2] * v[2]).sqrt();
    let ax = o.cylinder_axis.min(2);
    // The part of v across the cylinder axis.
    let across = |v: [f64; 3]| {
        let mut w = v;
        w[ax] = 0.0;
        w
    };
    let given = if o.size_from_radius && o.radius > 0.0 {
        o.radius as f64
    } else {
        o.size as f64
    };
    let auto = given.is_nan() || given <= 0.0;
    let mut res = CastResult::default();
    if live.is_empty() {
        return res;
    }
    // Shape size: one radius, or three half sides for the cuboid.
    let half: [f64; 3] = match o.shape {
        CastShape::Sphere | CastShape::Cylinder => {
            let s = if auto {
                live.iter().map(|&v| len(rel(pos[v as usize]))).sum::<f64>() / live.len() as f64
            } else {
                given
            };
            [s; 3]
        }
        CastShape::Cuboid => {
            if auto {
                let mut h = [0.0f64; 3];
                for &v in live {
                    let r = rel(pos[v as usize]);
                    for k in 0..3 {
                        h[k] = h[k].max(r[k].abs());
                    }
                }
                h
            } else {
                [given; 3]
            }
        }
    };
    res.size = half[0].max(half[1]).max(half[2]);
    let radius = o.radius as f64;
    let f = o.factor as f64;
    for &v in live {
        let p = pos[v as usize];
        let r = rel(p);
        let target = match o.shape {
            CastShape::Sphere => {
                let l = len(r);
                if (radius > 0.0 && l > radius) || l == 0.0 {
                    continue;
                }
                r.map(|x| x / l * half[0])
            }
            CastShape::Cylinder => {
                let w = across(r);
                let l = len(w);
                if (radius > 0.0 && l > radius) || l == 0.0 {
                    continue;
                }
                let mut t = w.map(|x| x / l * half[0]);
                t[ax] = r[ax];
                t
            }
            CastShape::Cuboid => {
                let m = r[0].abs().max(r[1].abs()).max(r[2].abs());
                if (radius > 0.0 && m > radius) || m == 0.0 {
                    continue;
                }
                let mut s = f64::INFINITY;
                for k in 0..3 {
                    if r[k] != 0.0 {
                        s = s.min(half[k] / r[k].abs());
                    }
                }
                r.map(|x| x * s)
            }
        };
        let mut q = p;
        for k in 0..3 {
            if o.axes[k] {
                q[k] = (p[k] as f64 + f * (target[k] - r[k])) as Scalar;
            }
        }
        pos[v as usize] = q;
        res.moved += 1;
    }
    res
}
