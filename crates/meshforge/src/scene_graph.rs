//! Scene graph: node transforms, parents, empties, cameras, lights and
//! instances.
//!
//! A [`crate::Scene`] is a flat list of meshes. A [`NodeTree`] puts them in a
//! hierarchy: each [`TreeNode`] has a local transform relative to its parent
//! and holds nothing (an empty), a scene object, many instances of one
//! object, a camera or a light. Several nodes may hold the same object: its
//! mesh is then stored once ([`crate::io::gltf`] writes one glTF mesh for
//! them).
//!
//! Transforms are [`Affine`] in `f64` (only `+ - * /` and `sqrt`, so the
//! same bits natively and on wasm32); [`Trs`] is their `f32` form for files.

use crate::anim::Trs;
use crate::attr::{AttrData, AttrDomain, NORMAL, TANGENT};
use crate::math::{Mat4, Point3};
use crate::mesh::{HalfEdge, Mesh, DEAD};
use std::sync::Arc;

/// An affine map `p -> m p + t` (`m` row-major).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Affine {
    /// Linear part, rows.
    pub m: [[f64; 3]; 3],
    /// Translation.
    pub t: [f64; 3],
}

impl Default for Affine {
    fn default() -> Self {
        Affine::IDENTITY
    }
}

impl Affine {
    /// No change.
    pub const IDENTITY: Affine = Affine {
        m: [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]],
        t: [0.0; 3],
    };

    /// A translation.
    pub fn translation(t: [f64; 3]) -> Affine {
        Affine { t, ..Affine::IDENTITY }
    }

    /// `T * R * S`. The quaternion is normalised first (the identity
    /// rotation when it has no length).
    pub fn from_trs(x: &Trs) -> Affine {
        let q = x.rotation.map(f64::from);
        let l2 = q[0] * q[0] + q[1] * q[1] + q[2] * q[2] + q[3] * q[3];
        let [x0, y, z, w] = if l2 > 0.0 && l2.is_finite() {
            let l = l2.sqrt();
            q.map(|c| c / l)
        } else {
            [0.0, 0.0, 0.0, 1.0]
        };
        let s = x.scale.map(f64::from);
        let r = [
            [
                1.0 - 2.0 * (y * y + z * z),
                2.0 * (x0 * y - w * z),
                2.0 * (x0 * z + w * y),
            ],
            [
                2.0 * (x0 * y + w * z),
                1.0 - 2.0 * (x0 * x0 + z * z),
                2.0 * (y * z - w * x0),
            ],
            [
                2.0 * (x0 * z - w * y),
                2.0 * (y * z + w * x0),
                1.0 - 2.0 * (x0 * x0 + y * y),
            ],
        ];
        Affine {
            m: std::array::from_fn(|i| std::array::from_fn(|j| r[i][j] * s[j])),
            t: x.translation.map(f64::from),
        }
    }

    /// From a column-major 4x4 matrix (its last row is ignored).
    pub fn from_mat4(m: &Mat4) -> Affine {
        Affine {
            m: std::array::from_fn(|i| std::array::from_fn(|j| m[j * 4 + i] as f64)),
            t: std::array::from_fn(|i| m[12 + i] as f64),
        }
    }

    /// As a column-major 4x4 matrix.
    pub fn to_mat4(&self) -> Mat4 {
        std::array::from_fn(|k| {
            let (c, r) = (k / 4, k % 4);
            match (r, c) {
                (3, 3) => 1.0,
                (3, _) => 0.0,
                (_, 3) => self.t[r] as f32,
                _ => self.m[r][c] as f32,
            }
        })
    }

    /// `self * b`: `b` first, then `self`.
    pub fn mul(&self, b: &Affine) -> Affine {
        let a = &self.m;
        Affine {
            m: std::array::from_fn(|i| {
                std::array::from_fn(|j| {
                    a[i][0] * b.m[0][j] + a[i][1] * b.m[1][j] + a[i][2] * b.m[2][j]
                })
            }),
            t: self.apply(b.t),
        }
    }

    /// Determinant of the linear part (negative: a mirror).
    pub fn det(&self) -> f64 {
        let c = self.cofactors();
        self.m[0][0] * c[0][0] + self.m[0][1] * c[0][1] + self.m[0][2] * c[0][2]
    }

    /// Cofactor matrix of the linear part (`det * inverse transpose`).
    fn cofactors(&self) -> [[f64; 3]; 3] {
        let m = &self.m;
        std::array::from_fn(|i| {
            let (a, b) = ((i + 1) % 3, (i + 2) % 3);
            std::array::from_fn(|j| {
                let (c, d) = ((j + 1) % 3, (j + 2) % 3);
                m[a][c] * m[b][d] - m[a][d] * m[b][c]
            })
        })
    }

    /// The inverse, or `None` when the map is singular or not finite.
    pub fn inverse(&self) -> Option<Affine> {
        let c = self.cofactors();
        let d = self.det();
        if !d.is_finite() || d == 0.0 {
            return None;
        }
        let m: [[f64; 3]; 3] = std::array::from_fn(|i| std::array::from_fn(|j| c[j][i] / d));
        if m.iter().flatten().any(|x| !x.is_finite()) {
            return None;
        }
        let mut out = Affine { m, t: [0.0; 3] };
        out.t = out.vector(self.t).map(|x| -x);
        Some(out)
    }

    /// `p` mapped.
    pub fn apply(&self, p: [f64; 3]) -> [f64; 3] {
        let v = self.vector(p);
        [v[0] + self.t[0], v[1] + self.t[1], v[2] + self.t[2]]
    }

    /// `v` mapped by the linear part only.
    pub fn vector(&self, v: [f64; 3]) -> [f64; 3] {
        std::array::from_fn(|i| self.m[i][0] * v[0] + self.m[i][1] * v[1] + self.m[i][2] * v[2])
    }

    /// An `f32` point mapped (computed in `f64`, rounded once).
    pub fn point(&self, p: Point3) -> Point3 {
        self.apply(p.map(f64::from)).map(|x| x as f32)
    }

    /// Exactly the identity.
    pub fn is_identity(&self) -> bool {
        *self == Affine::IDENTITY
    }

    /// Every number is finite.
    pub fn is_finite(&self) -> bool {
        self.m.iter().flatten().chain(&self.t).all(|x| x.is_finite())
    }

    /// A frame every scene operation can work with: finite, within the
    /// coordinate range, and neither flat nor scaled so far that its
    /// inverse, or its `f32` form in a file, breaks down.
    #[cfg(any(feature = "command", feature = "gltf"))]
    pub(crate) fn is_usable(&self) -> bool {
        let near = self.t.iter().all(|x| x.abs() <= crate::MAX_COORDINATE as f64);
        let sized = (0..3).all(|j| {
            let l = (0..3).map(|i| self.m[i][j] * self.m[i][j]).sum::<f64>().sqrt();
            (1e-30..=1e30).contains(&l)
        });
        near && sized && self.inverse().is_some_and(|i| i.is_finite())
    }

    /// A rotation, one positive scale for all axes and a translation.
    #[cfg(any(feature = "command", feature = "gltf"))]
    pub(crate) fn is_even(&self) -> bool {
        let col = |j: usize| -> [f64; 3] { std::array::from_fn(|i| self.m[i][j]) };
        let dot = |a: [f64; 3], b: [f64; 3]| (0..3).map(|k| a[k] * b[k]).sum::<f64>();
        let l = dot(col(0), col(0));
        self.det() > 0.0
            && (0..3).all(|j| (dot(col(j), col(j)) - l).abs() <= 1e-5 * l)
            && [(0, 1), (0, 2), (1, 2)].iter().all(|&(i, j)| dot(col(i), col(j)).abs() <= 1e-5 * l)
    }

    /// Translation, rotation and scale, and how far `T R S` is from this
    /// map (largest difference of a matrix entry over the largest scale): 0
    /// to rounding without shear. A mirror comes out as a negative X scale.
    pub fn decompose(&self) -> (Trs, f64) {
        let col = |j: usize| [self.m[0][j], self.m[1][j], self.m[2][j]];
        let dot = |a: [f64; 3], b: [f64; 3]| a[0] * b[0] + a[1] * b[1] + a[2] * b[2];
        let cross = |a: [f64; 3], b: [f64; 3]| {
            [
                a[1] * b[2] - a[2] * b[1],
                a[2] * b[0] - a[0] * b[2],
                a[0] * b[1] - a[1] * b[0],
            ]
        };
        let unit = |v: [f64; 3]| {
            let l = dot(v, v).sqrt();
            (l > 0.0 && l.is_finite()).then(|| v.map(|x| x / l))
        };
        let c = [col(0), col(1), col(2)];
        let mut s: [f64; 3] = std::array::from_fn(|j| dot(c[j], c[j]).sqrt());
        if self.det() < 0.0 {
            s[0] = -s[0];
        }
        // Rotation: Y kept, X made orthogonal to it, Z from both.
        let sx = if s[0] < 0.0 { -1.0 } else { 1.0 };
        let y = unit(c[1]).unwrap_or([0.0, 1.0, 0.0]);
        let x0 = c[0].map(|v| v * sx);
        let k = dot(x0, y);
        let x = unit(std::array::from_fn(|i| x0[i] - k * y[i])).unwrap_or_else(|| {
            // No usable X: any direction across Y.
            let a = if y[0].abs() < 0.9 { [1.0, 0.0, 0.0] } else { [0.0, 0.0, 1.0] };
            let k = dot(a, y);
            unit(std::array::from_fn(|i| a[i] - k * y[i])).unwrap_or([1.0, 0.0, 0.0])
        });
        let z = cross(x, y);
        let q = quat_of_axes(x, y, z);
        let trs = Trs {
            translation: self.t.map(|v| v as f32),
            rotation: q.map(|v| v as f32),
            scale: s.map(|v| v as f32),
        };
        let axes = [x, y, z];
        let big = s.iter().fold(0.0f64, |a, b| a.max(b.abs()));
        let mut err = 0.0f64;
        for j in 0..3 {
            for i in 0..3 {
                err = err.max((axes[j][i] * s[j] - self.m[i][j]).abs());
            }
        }
        (trs, if big > 0.0 { err / big } else { 0.0 })
    }
}

/// Largest [`Affine::decompose`] error still written as `T R S`.
pub const SHEAR_TOLERANCE: f64 = 1e-6;

/// Unit quaternion `[x, y, z, w]` (w >= 0) of a rotation given by its axes.
fn quat_of_axes(x: [f64; 3], y: [f64; 3], z: [f64; 3]) -> [f64; 4] {
    let (m00, m11, m22) = (x[0], y[1], z[2]);
    let tr = m00 + m11 + m22;
    let q = if tr > 0.0 {
        let s = (tr + 1.0).sqrt() * 2.0;
        [(y[2] - z[1]) / s, (z[0] - x[2]) / s, (x[1] - y[0]) / s, 0.25 * s]
    } else if m00 > m11 && m00 > m22 {
        let s = (1.0 + m00 - m11 - m22).sqrt() * 2.0;
        [0.25 * s, (y[0] + x[1]) / s, (z[0] + x[2]) / s, (y[2] - z[1]) / s]
    } else if m11 > m22 {
        let s = (1.0 + m11 - m00 - m22).sqrt() * 2.0;
        [(y[0] + x[1]) / s, 0.25 * s, (z[1] + y[2]) / s, (z[0] - x[2]) / s]
    } else {
        let s = (1.0 + m22 - m00 - m11).sqrt() * 2.0;
        [(z[0] + x[2]) / s, (z[1] + y[2]) / s, 0.25 * s, (x[1] - y[0]) / s]
    };
    let l = (q[0] * q[0] + q[1] * q[1] + q[2] * q[2] + q[3] * q[3]).sqrt();
    let k = if q[3] < 0.0 { -1.0 } else { 1.0 };
    q.map(|v| {
        let v = v / l * k;
        if v == 0.0 { 0.0 } else { v }
    })
}

/// Moves `mesh` by `a`: positions, stored normals (kept across the surface
/// under a non-uniform scale), tangents and shape-key offsets. A mirror
/// also reverses every face in place (ids stay), so the surface keeps its
/// outside; tangents are then dropped.
pub fn transform_mesh(mesh: &mut Mesh, a: &Affine) {
    if a.is_identity() {
        return;
    }
    let mirror = a.det() < 0.0;
    if mirror {
        // The flip negates corner normals and drops vertex ones; normals
        // are put back as they were (the cofactors below turn them).
        let vn = mesh.vattrs.get(NORMAL).cloned();
        crate::ops::flip_faces(mesh, None);
        if let Some(n) = mesh.cattrs.get_mut(NORMAL).and_then(|x| x.as_vec3_mut()) {
            n.iter_mut().for_each(|n| *n = n.map(|x| -x));
        }
        if let Some(n) = vn {
            mesh.vattrs.insert(NORMAL, n);
        }
    }
    for p in mesh.positions_mut() {
        *p = a.point(*p);
    }
    if a.m == Affine::IDENTITY.m {
        return;
    }
    let mut c = a.cofactors();
    if mirror {
        c = c.map(|r| r.map(|x| -x));
    }
    let nm = Affine { m: c, t: [0.0; 3] };
    let turn = |m: &Affine, v: [f32; 3]| -> [f32; 3] {
        let w = m.vector(v.map(f64::from));
        let l = (w[0] * w[0] + w[1] * w[1] + w[2] * w[2]).sqrt();
        if l > 0.0 && l.is_finite() {
            w.map(|x| (x / l) as f32)
        } else {
            [0.0; 3]
        }
    };
    for d in [AttrDomain::Corner, AttrDomain::Vertex] {
        if let Some(n) = mesh.attr_mut(d, NORMAL).and_then(|x| x.as_vec3_mut()) {
            n.iter_mut().for_each(|n| *n = turn(&nm, *n));
        }
        if let Some(t) = mesh.attr_mut(d, TANGENT).and_then(|x| x.as_vec4_mut()) {
            for t in t.iter_mut() {
                let v = turn(a, [t[0], t[1], t[2]]);
                *t = [v[0], v[1], v[2], t[3]];
            }
        }
    }
    if crate::shape_keys::has_offsets(mesh) {
        let lin = a.m.map(|r| r.map(|x| x as f32));
        crate::shape_keys::transform_offsets(mesh, &lin, None);
    }
}

/// Most instances one set, and one glTF file, may hold.
pub const MAX_INSTANCES: usize = 1 << 20;

/// `mesh` copied once per transform into one mesh (copy after copy, every
/// attribute layer, seam and sharp edge kept; skin weights are not). Copies
/// with a mirroring transform have their faces reversed, so every copy
/// keeps its outside. `None` when the result would not fit 32-bit ids.
pub fn replicate(mesh: &Mesh, xfs: &[Affine]) -> Option<Mesh> {
    let mut src = mesh.clone();
    src.clear_skin_weights();
    if src.has_garbage() {
        src.compact();
    }
    let n = xfs.len();
    let (nv, nh, nf) = (src.v_he.len(), src.he.len(), src.f_he.len());
    let fits = |k: usize| k.checked_mul(n).is_some_and(|x| x < (DEAD as usize));
    if !(fits(nv) && fits(nh) && fits(nf)) {
        return None;
    }
    let flipped = xfs.iter().any(|x| x.det() < 0.0).then(|| {
        // Only the winding: transform_mesh below would move it.
        let mut m = src.clone();
        transform_mesh(
            &mut m,
            &Affine { m: [[-1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]], t: [0.0; 3] },
        );
        m
    });
    let shift = |x: u32, by: usize| if x >= DEAD { x } else { x + by as u32 };
    let ne = nh / 2;
    let flags = |f: &[bool]| -> Vec<bool> {
        if f.is_empty() {
            return Vec::new();
        }
        let mut one: Vec<bool> = f.to_vec();
        one.resize(ne, false);
        let mut v = Vec::with_capacity(ne * n);
        for _ in 0..n {
            v.extend_from_slice(&one);
        }
        v
    };
    // Each copy's template (the mirrored one is already mirrored in X).
    let of: Vec<(&Mesh, Affine)> = xfs
        .iter()
        .map(|x| match (&flipped, x.det() < 0.0) {
            (Some(f), true) => {
                let mut y = *x;
                y.m.iter_mut().for_each(|r| r[0] = -r[0]);
                (f, y)
            }
            _ => (&src, *x),
        })
        .collect();
    // Copy and slot within it of result slot `i` (all below 2^32).
    let at = |i: usize, len: usize| ((i as u32 / len as u32) as usize, (i as u32 % len as u32) as usize);
    let mut out = Mesh {
        v_he: crate::ops::util::collect(nv * n, |i| {
            let (k, j) = at(i, nv);
            shift(of[k].0.v_he[j], k * nh)
        }),
        pos: crate::ops::util::collect(nv * n, |i| {
            let (k, j) = at(i, nv);
            of[k].1.point(of[k].0.pos[j])
        }),
        he: crate::ops::util::collect(nh * n, |i| {
            let (k, j) = at(i, nh);
            let h = &of[k].0.he[j];
            HalfEdge {
                from: shift(h.from, k * nv),
                next: shift(h.next, k * nh),
                prev: shift(h.prev, k * nh),
                face: shift(h.face, k * nf),
            }
        }),
        f_he: crate::ops::util::collect(nf * n, |i| {
            let (k, j) = at(i, nf);
            shift(of[k].0.f_he[j], k * nh)
        }),
        seams: flags(&src.seams),
        sharp: flags(&src.sharp),
        ..Mesh::default()
    };
    // Attribute layers. A mirrored copy's layers come from the mirrored
    // template (tangents, dropped there, are dropped from the result).
    let any_flip = flipped.is_some();
    for (d, len) in [
        (AttrDomain::Vertex, nv),
        (AttrDomain::Corner, nh),
        (AttrDomain::Face, nf),
    ] {
        let names: Vec<String> = src.attr_names(d).map(str::to_string).collect();
        for name in names {
            if any_flip && name == TANGENT {
                continue;
            }
            let base = src.attr(d, &name).expect("listed");
            let turned = flipped.as_ref().and_then(|f| f.attr(d, &name));
            let mut data = base.gather(&[]);
            for x in xfs {
                let flip = x.det() < 0.0;
                let from = if flip { turned.unwrap_or(base) } else { base };
                append(&mut data, from, len);
                let dirs = matches!(d, AttrDomain::Vertex | AttrDomain::Corner)
                    && (name == NORMAL
                        || name == TANGENT
                        || name.starts_with(crate::shape_keys::LAYER_PREFIX))
                    && x.m != Affine::IDENTITY.m;
                if dirs {
                    let mut y = *x;
                    if flip {
                        y.m.iter_mut().for_each(|r| r[0] = -r[0]);
                    }
                    turn_tail(&mut data, len, &name, &y);
                }
            }
            out.set_attr(d, &name, data).ok()?;
        }
    }
    Some(out)
}

/// Appends `from`'s first `len` values to `to` (the same kind).
fn append(to: &mut AttrData, from: &AttrData, len: usize) {
    match (to, from) {
        (AttrData::F32(a), AttrData::F32(b)) => a.extend_from_slice(&b[..len]),
        (AttrData::Vec2(a), AttrData::Vec2(b)) => a.extend_from_slice(&b[..len]),
        (AttrData::Vec3(a), AttrData::Vec3(b)) => a.extend_from_slice(&b[..len]),
        (AttrData::Vec4(a), AttrData::Vec4(b)) => a.extend_from_slice(&b[..len]),
        (AttrData::I32(a), AttrData::I32(b)) => a.extend_from_slice(&b[..len]),
        _ => unreachable!("one layer has one kind"),
    }
}

/// Turns the last `len` values of a direction layer by `a` (not a mirror).
fn turn_tail(data: &mut AttrData, len: usize, name: &str, a: &Affine) {
    let unit = |w: [f64; 3]| {
        let l = (w[0] * w[0] + w[1] * w[1] + w[2] * w[2]).sqrt();
        if l > 0.0 && l.is_finite() {
            w.map(|x| (x / l) as f32)
        } else {
            [0.0; 3]
        }
    };
    let nm = Affine { m: a.cofactors(), t: [0.0; 3] };
    match data {
        AttrData::Vec3(v) => {
            let at = v.len() - len;
            for x in &mut v[at..] {
                let d = x.map(f64::from);
                *x = if name == NORMAL {
                    unit(nm.vector(d))
                } else {
                    a.vector(d).map(|x| x as f32)
                };
            }
        }
        AttrData::Vec4(v) => {
            let at = v.len() - len;
            for x in &mut v[at..] {
                let t = unit(a.vector([x[0] as f64, x[1] as f64, x[2] as f64]));
                *x = [t[0], t[1], t[2], x[3]];
            }
        }
        _ => {}
    }
}

/// A camera's projection. A camera looks along its node's -Z axis, +Y up
/// (as in glTF and Blender).
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Camera {
    /// Perspective.
    Perspective {
        /// Vertical field of view, radians.
        yfov: f32,
        /// Width over height (`None`: the viewer's).
        aspect: Option<f32>,
        /// Near plane distance.
        znear: f32,
        /// Far plane distance (`None`: infinite).
        zfar: Option<f32>,
    },
    /// Orthographic.
    Orthographic {
        /// Half the view's width.
        xmag: f32,
        /// Half the view's height.
        ymag: f32,
        /// Near plane distance.
        znear: f32,
        /// Far plane distance.
        zfar: f32,
    },
}

/// What shape of light a [`Light`] is.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum LightKind {
    /// Parallel light along the node's -Z axis (a sun); intensity in lux.
    Directional,
    /// Light from a point in every direction; intensity in candela.
    Point,
    /// A cone along the node's -Z axis; intensity in candela.
    Spot {
        /// Half angle where the light starts to fall off, radians.
        inner: f32,
        /// Half angle where it is gone, radians.
        outer: f32,
    },
}

/// A light (glTF `KHR_lights_punctual`).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Light {
    /// Shape.
    pub kind: LightKind,
    /// Linear RGB.
    pub color: [f32; 3],
    /// Lux (directional) or candela (point, spot).
    pub intensity: f32,
    /// Distance where a point or spot light ends (`None`: no limit).
    pub range: Option<f32>,
}

/// What a [`TreeNode`] holds.
#[derive(Clone, Debug, Default, PartialEq)]
pub enum NodeContent {
    /// Nothing: a plain transform.
    #[default]
    Empty,
    /// Object `i` of the [`crate::Scene`]; its mesh is in the node's space.
    Object(usize),
    /// Many copies of one object, each with a transform in the node's space.
    Instances {
        /// Scene object index.
        object: usize,
        /// One transform per copy.
        items: Arc<Vec<Trs>>,
    },
    /// A camera.
    Camera(Camera),
    /// A light.
    Light(Light),
}

/// One node of a [`NodeTree`].
#[derive(Clone, Debug, Default, PartialEq)]
pub struct TreeNode {
    /// Name.
    pub name: String,
    /// Index of the parent in [`NodeTree::nodes`] (any order; no cycles).
    pub parent: Option<usize>,
    /// Transform relative to the parent.
    pub local: Affine,
    /// What it holds.
    pub content: NodeContent,
    /// Collections the node is in (glTF: `extras.meshforge_collections`).
    pub collections: Vec<String>,
}

/// A node hierarchy over a [`crate::Scene`]'s objects.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct NodeTree {
    /// Nodes.
    pub nodes: Vec<TreeNode>,
}

impl NodeTree {
    /// Node indices, parents before their children (roots in index order,
    /// each followed by its subtree level by level). `None` if a parent is
    /// out of range or there is a cycle.
    pub fn order(&self) -> Option<Vec<usize>> {
        let n = self.nodes.len();
        let mut kids: Vec<Vec<usize>> = vec![Vec::new(); n];
        let mut out = Vec::with_capacity(n);
        for (i, x) in self.nodes.iter().enumerate() {
            match x.parent {
                None => out.push(i),
                Some(p) => kids.get_mut(p)?.push(i),
            }
        }
        let mut k = 0;
        while k < out.len() {
            let at = out[k];
            out.extend(kids[at].iter().copied());
            k += 1;
        }
        (out.len() == n).then_some(out)
    }

    /// Each node's world transform. `None` as for [`NodeTree::order`].
    pub fn world(&self) -> Option<Vec<Affine>> {
        let mut w = vec![Affine::IDENTITY; self.nodes.len()];
        for i in self.order()? {
            let n = &self.nodes[i];
            w[i] = match n.parent {
                Some(p) => w[p].mul(&n.local),
                None => n.local,
            };
        }
        Some(w)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::anim::quat_from_euler_xyz_degrees;

    fn trs(t: [f32; 3], r: [f32; 3], s: [f32; 3]) -> Affine {
        Affine::from_trs(&Trs {
            translation: t,
            rotation: quat_from_euler_xyz_degrees(r),
            scale: s,
        })
    }

    fn close(a: &Affine, b: &Affine, eps: f64) {
        for i in 0..3 {
            assert!((a.t[i] - b.t[i]).abs() < eps, "{a:?} {b:?}");
            for j in 0..3 {
                assert!((a.m[i][j] - b.m[i][j]).abs() < eps, "{a:?} {b:?}");
            }
        }
    }

    #[test]
    fn inverse_and_decompose_round_trip() {
        let a = trs([1.0, -2.0, 3.0], [30.0, 200.0, -75.0], [2.0, 0.5, 3.0]);
        close(&a.mul(&a.inverse().unwrap()), &Affine::IDENTITY, 1e-12);
        let (t, e) = a.decompose();
        assert!(e < 1e-6, "{e}");
        close(&Affine::from_trs(&t), &a, 1e-6);
        let m = trs([0.0; 3], [10.0, 20.0, 30.0], [-1.0, 2.0, 1.0]);
        assert!(m.det() < 0.0);
        let (t, e) = m.decompose();
        assert!(e < 1e-6);
        assert!(t.scale[0] < 0.0);
        close(&Affine::from_trs(&t), &m, 1e-6);
        // A sheared map reports it.
        let sh = trs([0.0; 3], [0.0; 3], [1.0, 3.0, 1.0])
            .mul(&trs([0.0; 3], [0.0, 0.0, 45.0], [1.0; 3]));
        assert!(sh.decompose().1 > 0.1);
        let flat = trs([0.0; 3], [0.0; 3], [1.0, 0.0, 1.0]);
        assert!(flat.inverse().is_none());
    }

    #[test]
    fn matrix_layout_matches_mat4() {
        let a = trs([1.0, 2.0, 3.0], [15.0, 25.0, 35.0], [1.0, 2.0, 3.0]);
        close(&Affine::from_mat4(&a.to_mat4()), &a, 1e-6);
        let p = crate::math::mat4_transform_point(&a.to_mat4(), [0.5, -1.0, 2.0]);
        let q = a.point([0.5, -1.0, 2.0]);
        for i in 0..3 {
            assert!((p[i] - q[i]).abs() < 1e-5);
        }
    }

    #[test]
    fn a_mirror_keeps_the_outside() {
        let mut m = Mesh::cube(1.0);
        let n = crate::ops::corner_normals(&m, crate::ops::NormalMode::Auto { angle_deg: 30.0 });
        m.set_attr(AttrDomain::Corner, NORMAL, AttrData::Vec3(n)).unwrap();
        let v = crate::ops::signed_volume(&m);
        let mut t = m.clone();
        let x = trs([3.0, 0.0, 0.0], [0.0, 40.0, 0.0], [-2.0, 1.0, 1.0]);
        transform_mesh(&mut t, &x);
        t.validate().unwrap();
        assert!((crate::ops::signed_volume(&t) - 2.0 * v).abs() < 1e-5);
        // Stored normals still point out of their faces.
        let l = t.attr(AttrDomain::Corner, NORMAL).unwrap().as_vec3().unwrap();
        for f in t.faces() {
            let fnrm = t.face_normal(f);
            for h in t.face_halfedges(f) {
                assert!(crate::math::dot(fnrm, l[h.index()]) > 0.999);
            }
        }
        transform_mesh(&mut t, &x.inverse().unwrap());
        assert!((crate::ops::signed_volume(&t) - v).abs() < 1e-5);
    }

    #[test]
    fn replicate_matches_transform_and_join() {
        let mut m = Mesh::cube(1.0);
        m.delete_face(crate::FaceId::new(2), true).unwrap();
        let n = crate::ops::corner_normals(&m, crate::ops::NormalMode::Auto { angle_deg: 30.0 });
        m.set_attr(AttrDomain::Corner, NORMAL, AttrData::Vec3(n)).unwrap();
        let e = m.edges().next().unwrap();
        m.set_seam(e, true);
        let xs = [
            Affine::IDENTITY,
            trs([2.0, 0.0, 0.0], [0.0, 30.0, 0.0], [1.0, 2.0, 1.0]),
            trs([0.0, 4.0, 0.0], [5.0, 0.0, 0.0], [-1.0, 1.0, 1.0]),
        ];
        let r = replicate(&m, &xs).unwrap();
        r.validate().unwrap();
        assert_eq!(r.num_faces(), 15);
        assert_eq!(r.seam_edges().len(), 3);
        let l = r.attr(AttrDomain::Corner, NORMAL).unwrap().as_vec3().unwrap();
        for f in r.faces() {
            for h in r.face_halfedges(f) {
                assert!(crate::math::dot(r.face_normal(f), l[h.index()]) > 0.999);
            }
        }
        let area = |m: &Mesh| m.faces().map(|f| m.face_area(f)).sum::<f32>();
        let mut want = 0.0;
        for x in &xs {
            let mut c = m.clone();
            transform_mesh(&mut c, x);
            want += area(&c);
        }
        assert!((area(&r) - want).abs() < 1e-4);
        assert_eq!(replicate(&m, &[]).unwrap().num_faces(), 0);
    }

    #[test]
    fn tree_order_and_cycles() {
        let n = |p| TreeNode { parent: p, local: Affine::translation([1.0, 0.0, 0.0]), ..Default::default() };
        let t = NodeTree { nodes: vec![n(Some(2)), n(Some(0)), n(None)] };
        assert_eq!(t.order().unwrap(), [2, 0, 1]);
        assert_eq!(t.world().unwrap()[1].t[0], 3.0);
        let t = NodeTree { nodes: vec![n(Some(1)), n(Some(0))] };
        assert!(t.order().is_none());
        let t = NodeTree { nodes: vec![n(Some(7))] };
        assert!(t.order().is_none());
    }
}
