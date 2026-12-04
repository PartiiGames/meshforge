//! Collider shapes fitted around a mesh, and how well each fits.
//!
//! Primitive fits enclose every vertex: a box in the better of the world
//! and principal-axis frames (smaller volume wins), a sphere about the
//! bounding-box centre or the centre of mass (smaller radius), and capsules
//! and cylinders along each world and principal axis (smallest volume).
//! Capsules and cylinders lie along their local Y axis (Rapier and
//! KHR_implicit_shapes convention).
//!
//! Fit error is measured on a sample grid over the mesh's bounding box:
//! `under` = mesh volume outside the shape, `over` = shape volume outside
//! the mesh, both as fractions of the mesh volume.

use super::hull::Hull;
use super::{
    basis_from_quat, basis_with_axis, bounds, dot, quat_from_basis, rot, rot_t, sub, Quat, Solid,
    V3,
};

const PI: f64 = std::f64::consts::PI;

/// A collider shape in object space.
#[derive(Clone, Debug, PartialEq)]
pub enum Shape {
    /// An oriented box.
    Box {
        /// Centre.
        center: V3,
        /// Rotation of the box axes (`[x, y, z, w]`).
        rotation: Quat,
        /// Half extents along the box axes.
        half: V3,
    },
    /// A sphere.
    Sphere {
        /// Centre.
        center: V3,
        /// Radius.
        radius: f64,
    },
    /// A capsule along its local Y axis: a segment of length
    /// `2 * half_height` swept by a sphere of `radius`.
    Capsule {
        /// Centre (segment midpoint).
        center: V3,
        /// Rotation taking local Y to the capsule axis.
        rotation: Quat,
        /// Half the distance between the cap centres.
        half_height: f64,
        /// Radius.
        radius: f64,
    },
    /// A cylinder along its local Y axis.
    Cylinder {
        /// Centre.
        center: V3,
        /// Rotation taking local Y to the cylinder axis.
        rotation: Quat,
        /// Half the height.
        half_height: f64,
        /// Radius.
        radius: f64,
    },
    /// A convex hull.
    Convex(Hull),
}

impl Shape {
    /// Shape name: `box`, `sphere`, `capsule`, `cylinder`, `convex`.
    pub fn kind(&self) -> &'static str {
        match self {
            Shape::Box { .. } => "box",
            Shape::Sphere { .. } => "sphere",
            Shape::Capsule { .. } => "capsule",
            Shape::Cylinder { .. } => "cylinder",
            Shape::Convex(_) => "convex",
        }
    }

    /// Exact volume.
    pub fn volume(&self) -> f64 {
        match self {
            Shape::Box { half, .. } => 8.0 * half[0] * half[1] * half[2],
            Shape::Sphere { radius, .. } => 4.0 / 3.0 * PI * radius * radius * radius,
            Shape::Capsule {
                half_height,
                radius,
                ..
            } => PI * radius * radius * (2.0 * half_height) + 4.0 / 3.0 * PI * radius.powi(3),
            Shape::Cylinder {
                half_height,
                radius,
                ..
            } => PI * radius * radius * 2.0 * half_height,
            Shape::Convex(h) => h.volume(),
        }
    }

    /// A rough relative cost of one contact test against this shape:
    /// sphere 1, capsule 2, box 3, cylinder 4, convex 4 + vertices / 4.
    pub fn cost(&self) -> f64 {
        match self {
            Shape::Sphere { .. } => 1.0,
            Shape::Capsule { .. } => 2.0,
            Shape::Box { .. } => 3.0,
            Shape::Cylinder { .. } => 4.0,
            Shape::Convex(h) => 4.0 + h.points.len() as f64 / 4.0,
        }
    }

    fn tester(&self) -> Tester {
        match self {
            Shape::Convex(h) => {
                let (lo, hi) = bounds(&h.points).unwrap_or(([0.0; 3], [0.0; 3]));
                Tester::Planes(h.planes(), lo, hi)
            }
            s => Tester::Prim(s.clone()),
        }
    }
}

enum Tester {
    Prim(Shape),
    Planes(Vec<(V3, f64)>, V3, V3),
}

impl Tester {
    fn contains(&self, p: V3) -> bool {
        match self {
            Tester::Planes(pl, lo, hi) => {
                (0..3).all(|k| p[k] >= lo[k] && p[k] <= hi[k])
                    && pl.iter().all(|(n, d)| dot(*n, p) <= *d)
            }
            Tester::Prim(s) => match s {
                Shape::Sphere { center, radius } => {
                    let d = sub(p, *center);
                    dot(d, d) <= radius * radius
                }
                Shape::Box {
                    center,
                    rotation,
                    half,
                } => {
                    let l = rot_t(&basis_from_quat(*rotation), sub(p, *center));
                    (0..3).all(|k| l[k].abs() <= half[k])
                }
                Shape::Capsule {
                    center,
                    rotation,
                    half_height,
                    radius,
                } => {
                    let l = rot_t(&basis_from_quat(*rotation), sub(p, *center));
                    let y = l[1].clamp(-half_height, *half_height);
                    let d = [l[0], l[1] - y, l[2]];
                    dot(d, d) <= radius * radius
                }
                Shape::Cylinder {
                    center,
                    rotation,
                    half_height,
                    radius,
                } => {
                    let l = rot_t(&basis_from_quat(*rotation), sub(p, *center));
                    l[1].abs() <= *half_height && l[0] * l[0] + l[2] * l[2] <= radius * radius
                }
                Shape::Convex(_) => unreachable!("planes"),
            },
        }
    }
}

/// How well a shape (or a union of disjoint shapes) fits a closed mesh.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct FitError {
    /// Shape volume outside the mesh, as a fraction of the mesh volume.
    pub over: f64,
    /// Mesh volume outside the shape, as a fraction of the mesh volume.
    pub under: f64,
}

/// Sample grid over the solid's bounding box, about `target` points, at
/// least 8 per axis; returns the axis coordinates (cell centres).
fn sample_axes(lo: V3, hi: V3, target: usize) -> [Vec<f64>; 3] {
    let ext: V3 = std::array::from_fn(|k| (hi[k] - lo[k]).max(0.0));
    let maxe = ext[0].max(ext[1]).max(ext[2]).max(f64::MIN_POSITIVE);
    // Cell size h with roughly `target` cells (thin axes floor at 8).
    let vol: f64 = ext.iter().map(|e| e.max(maxe * 1e-3)).product();
    let mut h = (vol / target as f64).cbrt();
    let mut n: [usize; 3] = [8; 3];
    for _ in 0..8 {
        n = std::array::from_fn(|k| ((ext[k] / h).ceil() as usize).clamp(8, 512));
        if n[0] * n[1] * n[2] <= target * 3 {
            break;
        }
        h *= 1.26;
    }
    std::array::from_fn(|k| {
        (0..n[k])
            .map(|i| lo[k] + ext[k] * (i as f64 + 0.5) / n[k] as f64)
            .collect()
    })
}

/// Fit errors of candidate colliders around a closed `solid`. Each
/// candidate is a list of shapes with disjoint interiors (one shape, or a
/// decomposition); its volume is the sum of theirs. `target` ~ sample
/// count (e.g. 64_000).
pub fn fit_errors(solid: &Solid, candidates: &[Vec<Shape>], target: usize) -> Vec<FitError> {
    let Some((lo, hi)) = solid.bounds() else {
        return vec![FitError::default(); candidates.len()];
    };
    let mesh_vol = solid.volume();
    let [xs, ys, zs] = sample_axes(lo, hi, target);
    let w = super::solid::grid_winding(solid, &xs, &ys, &zs);
    let inside: Vec<V3> = {
        let mut v = Vec::new();
        for (k, z) in zs.iter().enumerate() {
            for (j, y) in ys.iter().enumerate() {
                for (i, x) in xs.iter().enumerate() {
                    if w[(k * ys.len() + j) * xs.len() + i] != 0 {
                        v.push([*x, *y, *z]);
                    }
                }
            }
        }
        v
    };
    let n_in = inside.len().max(1) as f64;
    candidates
        .iter()
        .map(|shapes| {
            let testers: Vec<Tester> = shapes.iter().map(Shape::tester).collect();
            let covered = inside
                .iter()
                .filter(|p| testers.iter().any(|t| t.contains(**p)))
                .count() as f64;
            let under = 1.0 - covered / n_in;
            let shape_vol: f64 = shapes.iter().map(Shape::volume).sum();
            let both = mesh_vol * covered / n_in;
            let over = if mesh_vol > 0.0 {
                ((shape_vol - both) / mesh_vol).max(0.0)
            } else {
                0.0
            };
            FitError {
                over: round6(over),
                under: round6(under),
            }
        })
        .collect()
}

fn round6(x: f64) -> f64 {
    (x * 1e6).round() / 1e6
}

/// Candidate frames: world axes, then `principal` (if given).
fn frames(principal: Option<[V3; 3]>) -> Vec<[V3; 3]> {
    let mut f = vec![[[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]]];
    if let Some(p) = principal {
        f.push(p);
    }
    f
}

/// The smallest box enclosing `pts` in the world or principal frame.
pub fn fit_box(pts: &[V3], principal: Option<[V3; 3]>) -> Option<Shape> {
    let mut best: Option<(f64, Shape)> = None;
    for f in frames(principal) {
        let local: Vec<V3> = pts.iter().map(|p| rot_t(&f, *p)).collect();
        let (lo, hi) = bounds(&local)?;
        let half: V3 = std::array::from_fn(|k| 0.5 * (hi[k] - lo[k]));
        let c = rot(&f, super::mid(lo, hi));
        let vol = half[0] * half[1] * half[2];
        // A rotated frame must beat the world frame by a margin.
        if best.as_ref().is_none_or(|(v, _)| vol < v * (1.0 - 1e-6)) {
            best = Some((
                vol,
                Shape::Box {
                    center: c,
                    rotation: quat_from_basis(f),
                    half,
                },
            ));
        }
    }
    best.map(|b| b.1)
}

/// A sphere enclosing `pts`, about the bounding-box centre or `com`.
pub fn fit_sphere(pts: &[V3], com: Option<V3>) -> Option<Shape> {
    let (lo, hi) = bounds(pts)?;
    let mut best: Option<Shape> = None;
    for c in [Some(super::mid(lo, hi)), com].into_iter().flatten() {
        let r = pts
            .iter()
            .map(|p| dot(sub(*p, c), sub(*p, c)))
            .fold(0.0f64, f64::max)
            .sqrt();
        if best
            .as_ref()
            .is_none_or(|b| matches!(b, Shape::Sphere { radius, .. } if r < *radius))
        {
            best = Some(Shape::Sphere {
                center: c,
                radius: r,
            });
        }
    }
    best
}

/// Axis candidates: the 3 world axes, the 3 principal axes.
fn axes(principal: Option<[V3; 3]>) -> Vec<V3> {
    frames(principal).into_iter().flatten().collect()
}

/// Per axis `d`: (circle centre in the plane ⟂ d (world), radius, axial
/// coordinates of the points, radial distances).
fn axial(pts: &[V3], d: V3) -> (V3, f64, Vec<f64>, Vec<f64>) {
    let f = basis_with_axis(d, 1);
    let local: Vec<V3> = pts.iter().map(|p| rot_t(&f, *p)).collect();
    let (lo, hi) = bounds(&local).expect("non-empty");
    let cx = 0.5 * (lo[0] + hi[0]);
    let cz = 0.5 * (lo[2] + hi[2]);
    let rad: Vec<f64> = local
        .iter()
        .map(|l| ((l[0] - cx) * (l[0] - cx) + (l[2] - cz) * (l[2] - cz)).sqrt())
        .collect();
    let r = rad.iter().copied().fold(0.0f64, f64::max);
    let t: Vec<f64> = local.iter().map(|l| l[1]).collect();
    (rot(&f, [cx, 0.0, cz]), r, t, rad)
}

/// The smallest-volume capsule enclosing `pts` along a world or principal
/// axis.
pub fn fit_capsule(pts: &[V3], principal: Option<[V3; 3]>) -> Option<Shape> {
    let mut best: Option<(f64, Shape)> = None;
    for d in axes(principal) {
        let (c0, r, t, rad) = axial(pts, d);
        if !(r > 0.0) {
            continue;
        }
        // Segment [t0, t1] such that each point is within r of it.
        let mut t1 = f64::NEG_INFINITY;
        let mut t0 = f64::INFINITY;
        for (ti, ri) in t.iter().zip(&rad) {
            let s = (r * r - ri * ri).max(0.0).sqrt();
            t1 = t1.max(ti - s);
            t0 = t0.min(ti + s);
        }
        let (a, b) = if t1 >= t0 { (t0, t1) } else { (t0, t0) };
        let hh = 0.5 * (b - a).max(0.0);
        let mid_t = 0.5 * (a + b);
        let center = super::add(c0, super::scale(d, mid_t));
        let s = Shape::Capsule {
            center,
            rotation: quat_from_basis(basis_with_axis(d, 1)),
            half_height: hh,
            radius: r,
        };
        let vol = s.volume();
        if best.as_ref().is_none_or(|(v, _)| vol < v * (1.0 - 1e-6)) {
            best = Some((vol, s));
        }
    }
    best.map(|b| b.1)
}

/// The smallest-volume cylinder enclosing `pts` along a world or principal
/// axis.
pub fn fit_cylinder(pts: &[V3], principal: Option<[V3; 3]>) -> Option<Shape> {
    let mut best: Option<(f64, Shape)> = None;
    for d in axes(principal) {
        let (c0, r, t, _) = axial(pts, d);
        let lo = t.iter().copied().fold(f64::INFINITY, f64::min);
        let hi = t.iter().copied().fold(f64::NEG_INFINITY, f64::max);
        if !(r > 0.0) || !(hi > lo) {
            continue;
        }
        let center = super::add(c0, super::scale(d, 0.5 * (lo + hi)));
        let s = Shape::Cylinder {
            center,
            rotation: quat_from_basis(basis_with_axis(d, 1)),
            half_height: 0.5 * (hi - lo),
            radius: r,
        };
        let vol = s.volume();
        if best.as_ref().is_none_or(|(v, _)| vol < v * (1.0 - 1e-6)) {
            best = Some((vol, s));
        }
    }
    best.map(|b| b.1)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Mesh;

    fn solid(m: &Mesh) -> Solid {
        Solid::from_mesh(m)
    }

    #[test]
    fn box_fits_a_box_exactly() {
        let s = solid(&Mesh::cube(2.0));
        let b = fit_box(&s.pos, None).unwrap();
        assert_eq!(b.volume(), 8.0);
        let e = fit_errors(&s, &[vec![b]], 20_000);
        assert_eq!(e[0], FitError::default());
    }

    #[test]
    fn sphere_around_a_cube_is_over() {
        let s = solid(&Mesh::cube(1.0));
        let sp = fit_sphere(&s.pos, None).unwrap();
        let e = fit_errors(&s, &[vec![sp]], 20_000)[0];
        assert_eq!(e.under, 0.0);
        // (4/3 pi (sqrt3/2)^3 - 1) / 1 = 1.72
        assert!((e.over - 1.7206).abs() < 0.01, "{e:?}");
    }

    #[test]
    fn capsule_and_cylinder_fit_their_meshes() {
        let cap = solid(&Mesh::capsule(0.25, 1.0, 32, 8));
        let c = fit_capsule(&cap.pos, None).unwrap();
        let Shape::Capsule {
            half_height,
            radius,
            ..
        } = c
        else {
            panic!()
        };
        assert!((radius - 0.25).abs() < 1e-6, "{radius}");
        assert!((half_height - 0.25).abs() < 1e-6, "{half_height}");
        let e = fit_errors(&cap, &[vec![c]], 30_000)[0];
        assert_eq!(e.under, 0.0);
        assert!(e.over < 0.05, "{e:?}");
        let cyl = solid(&Mesh::cylinder(0.5, 2.0, 32, true));
        let c = fit_cylinder(&cyl.pos, None).unwrap();
        assert!((c.volume() - PI * 0.25 * 2.0).abs() < 1e-6);
    }
}
