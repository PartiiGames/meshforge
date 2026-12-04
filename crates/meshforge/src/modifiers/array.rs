//! Array: repeated copies of a mesh, along a line or around an axis.
//!
//! Copy `k` (0-based, copy 0 is the input itself) is the input moved by
//! `k * offset` (linear), or rotated about `axis` through `centre` by
//! `k * step` (radial). For a radial array the step is `angle / count` when
//! `angle` is a full turn (so the copies close the circle without a
//! duplicate) and `angle / (count - 1)` otherwise (so the last copy lands on
//! `angle`). Copies keep every vertex, corner and face layer and the skin
//! weights; `normal` layers are rotated with their copy. With a merge
//! distance, vertices of neighbouring copies that land within it are
//! welded (Blender's "merge" option).
//!
//! A radial array normally turns each copy with its position (spokes,
//! crown points). With `rotate_copies: false` the copies keep the input's
//! orientation and only their centre (the input's bounding-box centre)
//! moves around the circle (stool legs, a ring of upright posts).
//!
//! [`ArrayOptions::grid`] repeats the whole row (linear or radial) along up
//! to two more directions, for 2D and 3D grids, or stacked rings. Copy
//! `i + count * (j + count2 * l)` is row copy `i` translated by
//! `j * offset2 + l * offset3`.

use crate::attr::{AttrData, AttrDomain, NORMAL};
use crate::math::{add, dot, length, normalize, scale, sub, Point3, Vec3};
use crate::mesh::Mesh;
use crate::ops::bevel::assemble::Out;
use crate::ops::{merge_vertices_by_distance, MergeResult};
use crate::{FaceId, Remap, VertId};

/// The largest supported copy count.
pub const MAX_ARRAY_COUNT: u32 = 10_000;

/// How copies are placed.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum ArrayMode {
    /// Copy `k` is translated by `k * offset`.
    Linear {
        /// Translation between consecutive copies.
        offset: Vec3,
    },
    /// Copy `k` is rotated about `axis` through `centre`.
    Radial {
        /// Rotation axis (any length > 0).
        axis: Vec3,
        /// Total angle in degrees (360 = full circle).
        angle_deg: f32,
        /// A point on the axis.
        centre: Point3,
        /// Turn each copy with its position (true), or only move its
        /// bounding-box centre around the axis and keep its orientation.
        rotate_copies: bool,
    },
}

/// Array options.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ArrayOptions {
    /// Number of copies including the original (>= 1).
    pub count: u32,
    /// Placement of the copies.
    pub mode: ArrayMode,
    /// Weld vertices closer than this after copying (0 = no welding).
    pub merge_distance: f32,
    /// Further repetition of the whole row: `(count, offset)` along a second
    /// and a third direction (`(1, _)` = none).
    pub grid: [(u32, Vec3); 2],
}

/// No grid repetition.
pub const NO_GRID: [(u32, Vec3); 2] = [(1, [0.0; 3]), (1, [0.0; 3])];

impl ArrayOptions {
    /// A linear array of `count` copies spaced by `offset`.
    pub fn linear(count: u32, offset: Vec3) -> Self {
        ArrayOptions {
            count,
            mode: ArrayMode::Linear { offset },
            merge_distance: 0.0,
            grid: NO_GRID,
        }
    }

    /// A radial array of `count` copies over `angle_deg` about `axis` through `centre`.
    pub fn radial(count: u32, axis: Vec3, angle_deg: f32, centre: Point3) -> Self {
        ArrayOptions {
            count,
            mode: ArrayMode::Radial {
                axis,
                angle_deg,
                centre,
                rotate_copies: true,
            },
            merge_distance: 0.0,
            grid: NO_GRID,
        }
    }

    /// A 2D/3D grid: `counts[k]` copies along `offsets[k]` (k = 0, 1, 2).
    pub fn grid(counts: [u32; 3], offsets: [Vec3; 3]) -> Self {
        ArrayOptions {
            grid: [(counts[1], offsets[1]), (counts[2], offsets[2])],
            ..ArrayOptions::linear(counts[0], offsets[0])
        }
    }

    /// All copies including the original: `count * count2 * count3`
    /// (saturating).
    pub fn total_copies(&self) -> u64 {
        (self.count as u64)
            .saturating_mul(self.grid[0].0 as u64)
            .saturating_mul(self.grid[1].0 as u64)
    }
}

/// What [`array`] did.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ArrayResult {
    /// Faces of copies 1.. (copy 0 keeps the input's face ids).
    pub new_faces: Vec<FaceId>,
    /// Vertices of copies 1.. that survived welding.
    pub new_vertices: Vec<VertId>,
    /// Vertices welded away when `merge_distance > 0`.
    pub merged: usize,
    /// Set when the input had tombstones and was compacted first.
    pub remap: Option<Remap>,
}

/// Why [`array`] refused.
#[derive(Clone, Debug, PartialEq)]
pub enum ArrayError {
    /// `count` (or a grid count) is 0, or the total copy count is above
    /// [`MAX_ARRAY_COUNT`].
    BadCount(u64),
    /// The offset, axis, angle, centre or merge distance is not finite, or
    /// the axis has zero length.
    BadParameter(&'static str),
    /// The rebuild failed (a bug; the mesh is unchanged).
    Internal(String),
}

impl std::fmt::Display for ArrayError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            ArrayError::BadCount(c) => {
                write!(f, "array count {c} must be in 1..={MAX_ARRAY_COUNT}")
            }
            ArrayError::BadParameter(p) => write!(f, "array {p} is invalid"),
            ArrayError::Internal(e) => write!(f, "array failed: {e}"),
        }
    }
}

impl std::error::Error for ArrayError {}

/// Output face count of an array over a mesh with `faces` faces.
pub fn predict_array_faces(faces: usize, count: u32) -> usize {
    faces.saturating_mul(count as usize)
}

/// A rigid transform `p -> R p + t` for one copy.
#[derive(Clone, Copy, Debug)]
struct Rigid {
    r: [Vec3; 3],
    t: Vec3,
}

impl Rigid {
    fn point(&self, p: Point3) -> Point3 {
        add(self.vector(p), self.t)
    }
    fn vector(&self, v: Vec3) -> Vec3 {
        [dot(self.r[0], v), dot(self.r[1], v), dot(self.r[2], v)]
    }
}

/// Rotation by `theta` radians about unit `k` (Rodrigues), as rows.
fn rotation(k: Vec3, theta: f32) -> [Vec3; 3] {
    let (s, c) = theta.sin_cos();
    let t = 1.0 - c;
    let [x, y, z] = k;
    [
        [t * x * x + c, t * x * y - s * z, t * x * z + s * y],
        [t * x * y + s * z, t * y * y + c, t * y * z - s * x],
        [t * x * z - s * y, t * y * z + s * x, t * z * z + c],
    ]
}

fn transforms(opts: &ArrayOptions, pivot: Point3) -> Result<Vec<Rigid>, ArrayError> {
    let n = opts.count;
    let total = opts.total_copies();
    if n == 0 || opts.grid.iter().any(|g| g.0 == 0) || total > MAX_ARRAY_COUNT as u64 {
        return Err(ArrayError::BadCount(if n == 0 { 0 } else { total }));
    }
    for (c, o) in opts.grid {
        if c > 1 && !o.iter().all(|x| x.is_finite()) {
            return Err(ArrayError::BadParameter("grid offset"));
        }
    }
    let row = row_transforms(opts, pivot)?;
    let mut all = Vec::with_capacity(total as usize);
    for l in 0..opts.grid[1].0 {
        for j in 0..opts.grid[0].0 {
            let d = add(
                scale(opts.grid[0].1, j as f32),
                scale(opts.grid[1].1, l as f32),
            );
            all.extend(row.iter().map(|t| Rigid {
                r: t.r,
                t: if j == 0 && l == 0 { t.t } else { add(t.t, d) },
            }));
        }
    }
    Ok(all)
}

fn row_transforms(opts: &ArrayOptions, pivot: Point3) -> Result<Vec<Rigid>, ArrayError> {
    let n = opts.count;
    if !(opts.merge_distance.is_finite() && opts.merge_distance >= 0.0) {
        return Err(ArrayError::BadParameter("merge_distance"));
    }
    let id = [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]];
    match opts.mode {
        ArrayMode::Linear { offset } => {
            if !offset.iter().all(|c| c.is_finite()) {
                return Err(ArrayError::BadParameter("offset"));
            }
            Ok((0..n)
                .map(|k| Rigid {
                    r: id,
                    t: scale(offset, k as f32),
                })
                .collect())
        }
        ArrayMode::Radial {
            axis,
            angle_deg,
            centre,
            rotate_copies,
        } => {
            if !axis.iter().all(|c| c.is_finite()) || length(axis) <= 1e-12 {
                return Err(ArrayError::BadParameter("axis"));
            }
            if !angle_deg.is_finite() {
                return Err(ArrayError::BadParameter("angle"));
            }
            if !centre.iter().all(|c| c.is_finite()) {
                return Err(ArrayError::BadParameter("centre"));
            }
            let k = normalize(axis);
            let full = (angle_deg.abs() - 360.0).abs() < 1e-3;
            let div = if full || n == 1 { n } else { n - 1 };
            let step = angle_deg.to_radians() / div as f32;
            Ok((0..n)
                .map(|i| {
                    let r = rotation(k, step * i as f32);
                    let rc = [dot(r[0], centre), dot(r[1], centre), dot(r[2], centre)];
                    let t = sub(centre, rc);
                    if rotate_copies || i == 0 {
                        Rigid { r, t }
                    } else {
                        // Only the pivot travels: p -> p + (R pivot + t - pivot).
                        let rp = [dot(r[0], pivot), dot(r[1], pivot), dot(r[2], pivot)];
                        Rigid {
                            r: id,
                            t: sub(add(rp, t), pivot),
                        }
                    }
                })
                .collect())
        }
    }
}

/// Replaces `mesh` by `opts.count` copies of itself. Copy 0 keeps every
/// vertex and face id; copies `1..` are appended in order.
pub fn array(mesh: &mut Mesh, opts: &ArrayOptions) -> Result<ArrayResult, ArrayError> {
    let pivot = match opts.mode {
        ArrayMode::Radial {
            rotate_copies: false,
            ..
        } => mesh.bounding_box().map_or([0.0; 3], |b| {
            std::array::from_fn(|k| 0.5 * (b.min[k] + b.max[k]))
        }),
        _ => [0.0; 3],
    };
    let xf = transforms(opts, pivot)?;
    let mut res = ArrayResult::default();
    if xf.len() == 1 {
        return Ok(res);
    }
    if mesh.has_garbage() {
        res.remap = Some(mesh.compact());
    }
    let m: &Mesh = mesh;
    let nv = m.vertex_slots();
    let nf = m.face_slots();
    let mut out = Out::new(m);
    // The input's face loops, read once: (vertex, half-edge) per corner.
    let faces: Vec<FaceId> = m.faces().collect();
    let mut loop_off = Vec::with_capacity(faces.len() + 1);
    let mut verts = Vec::with_capacity(m.halfedge_slots());
    let mut src = Vec::with_capacity(m.halfedge_slots());
    loop_off.push(0);
    for &f in &faces {
        for h in m.face_halfedges(f) {
            verts.push(m.from_vertex(h).0);
            src.push(h.0);
        }
        loop_off.push(verts.len());
    }
    // Copy 0 is the input, unchanged; copy k's vertices start at k * nv.
    let mut shifted = Vec::new();
    for (k, t) in xf.iter().enumerate() {
        let b = (k * nv) as u32;
        if k > 0 {
            for v in 0..nv as u32 {
                out.add_vertex(t.point(m.pos[v as usize]), &[(v, 1.0)]);
            }
        }
        for (i, &f) in faces.iter().enumerate() {
            let (s, e) = (loop_off[i], loop_off[i + 1]);
            shifted.clear();
            shifted.extend(verts[s..e].iter().map(|&v| b + v));
            out.push_face_copy(&shifted, &src[s..e], f.0);
        }
    }
    // Copies are disjoint, so the rebuild builds copy 0 once and repeats it.
    out.tiles = xf.len();
    let (mut nm, _) = out.finish(false, nf).map_err(ArrayError::Internal)?;
    // Isolated input vertices were not referenced by any face; the copies
    // of them are dropped by the builder, the originals keep their slots.
    rotate_normals(&mut nm, &xf, nv, faces.len(), nf);
    res.new_faces = (nf..nm.face_slots())
        .map(|f| FaceId(f as u32))
        .filter(|&f| nm.is_face_alive(f))
        .collect();
    let mut merged = 0;
    if opts.merge_distance > 0.0 {
        let r: MergeResult = merge_vertices_by_distance(&mut nm, opts.merge_distance, None);
        merged = r.merged_vertices;
    }
    res.merged = merged;
    res.new_vertices = (nv..nm.vertex_slots())
        .map(|v| VertId(v as u32))
        .filter(|&v| nm.is_vertex_alive(v))
        .collect();
    *mesh = nm;
    Ok(res)
}

/// Rotates `normal` layers of copies `1..` (vertices `nv + (k-1) nv ..`,
/// faces `nf + (k-1) live ..`).
fn rotate_normals(nm: &mut Mesh, xf: &[Rigid], nv: usize, live_faces: usize, nf: usize) {
    if xf
        .iter()
        .all(|t| t.r == [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]])
    {
        return;
    }
    let copy_of_face = |f: usize| -> usize {
        if f < nf {
            0
        } else {
            1 + (f - nf) / live_faces.max(1)
        }
    };
    let corner_copy: Vec<usize> = {
        let mut c = vec![0usize; nm.halfedge_slots()];
        for f in nm.faces() {
            let k = copy_of_face(f.index());
            for h in nm.face_halfedges(f) {
                c[h.index()] = k;
            }
        }
        c
    };
    let nvs = nm.vertex_slots();
    if let Some(AttrData::Vec3(d)) = nm.attr_mut(AttrDomain::Vertex, NORMAL) {
        for v in nv..nvs.min(d.len()) {
            let k = 1 + (v - nv) / nv.max(1);
            if k < xf.len() {
                d[v] = xf[k].vector(d[v]);
            }
        }
    }
    if let Some(AttrData::Vec3(d)) = nm.attr_mut(AttrDomain::Corner, NORMAL) {
        for (h, x) in d.iter_mut().enumerate() {
            let k = corner_copy.get(h).copied().unwrap_or(0);
            if k > 0 && k < xf.len() {
                *x = xf[k].vector(*x);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn linear_and_radial_counts() {
        let mut m = Mesh::cube(1.0);
        let r = array(&mut m, &ArrayOptions::linear(3, [2.0, 0.0, 0.0])).unwrap();
        m.validate().unwrap();
        assert_eq!((m.num_vertices(), m.num_faces()), (24, 18));
        assert_eq!(r.new_faces.len(), 12);
        assert_eq!(predict_array_faces(6, 3), 18);
        let bb = m.bounding_box().unwrap();
        assert!((bb.max[0] - 4.5).abs() < 1e-6);
        // Touching tiles weld into one strip.
        let mut m = Mesh::grid(1, 1, 1.0, 1.0);
        let mut o = ArrayOptions::linear(3, [1.0, 0.0, 0.0]);
        o.merge_distance = 1e-4;
        let r = array(&mut m, &o).unwrap();
        m.validate().unwrap();
        assert_eq!(r.merged, 4);
        assert_eq!((m.num_vertices(), m.num_faces()), (8, 3));
        assert_eq!(m.boundary_loops().len(), 1);
        // Radial: 6 boxes around z, full circle, no duplicate at 360.
        let mut m = Mesh::cube(0.5);
        for p in m.positions_mut() {
            p[0] += 2.0;
        }
        array(
            &mut m,
            &ArrayOptions::radial(6, [0.0, 0.0, 1.0], 360.0, [0.0; 3]),
        )
        .unwrap();
        m.validate().unwrap();
        assert_eq!(m.num_faces(), 36);
        let bb = m.bounding_box().unwrap();
        assert!((bb.min[0] + 2.25).abs() < 1e-5, "{bb:?}");
        // Partial angle: last copy lands on the angle.
        let mut m = Mesh::cube(0.5);
        for p in m.positions_mut() {
            p[0] += 2.0;
        }
        array(
            &mut m,
            &ArrayOptions::radial(3, [0.0, 0.0, 2.0], 90.0, [0.0; 3]),
        )
        .unwrap();
        let bb = m.bounding_box().unwrap();
        assert!((bb.max[1] - 2.25).abs() < 1e-5, "{bb:?}");
        // Rotation keeps orientation: every face still has unit normal and
        // the shell stays closed.
        assert!(m.faces().all(|f| length(m.face_normal(f)) > 0.9));
        assert_eq!(m.boundary_loops().len(), 0);
    }

    #[test]
    fn grid_and_upright_radial() {
        // 3 x 2 x 2 grid of unit cubes.
        let mut m = Mesh::cube(1.0);
        let o = ArrayOptions::grid(
            [3, 2, 2],
            [[2.0, 0.0, 0.0], [0.0, 0.0, 2.0], [0.0, 3.0, 0.0]],
        );
        assert_eq!(o.total_copies(), 12);
        let r = array(&mut m, &o).unwrap();
        m.validate().unwrap();
        assert_eq!(m.num_faces(), 72);
        assert_eq!(r.new_faces.len(), 66);
        let bb = m.bounding_box().unwrap();
        assert!((bb.max[0] - 4.5).abs() < 1e-6, "{bb:?}");
        assert!((bb.max[2] - 2.5).abs() < 1e-6, "{bb:?}");
        assert!((bb.max[1] - 3.5).abs() < 1e-6, "{bb:?}");
        // Upright radial: a thin bar along X at x=2 keeps its direction.
        let bar = || {
            let mut m = Mesh::cube(1.0);
            for p in m.positions_mut() {
                p[0] = p[0] * 0.8 + 2.0;
                p[2] *= 0.1;
            }
            m
        };
        let mut up = bar();
        let mut o = ArrayOptions::radial(4, [0.0, 1.0, 0.0], 360.0, [0.0; 3]);
        if let ArrayMode::Radial { rotate_copies, .. } = &mut o.mode {
            *rotate_copies = false;
        }
        array(&mut up, &o).unwrap();
        up.validate().unwrap();
        // Copy 1 (90 degrees about +Y) has its centre at (0,0,-2) and is still
        // 0.8 long in X and 0.1 in Z.
        let n = 8;
        let c1: Vec<Point3> = (n..2 * n).map(|v| up.pos[v]).collect();
        let ext = |k: usize| {
            let lo = c1.iter().map(|p| p[k]).fold(f32::MAX, f32::min);
            let hi = c1.iter().map(|p| p[k]).fold(f32::MIN, f32::max);
            (lo, hi)
        };
        let (x0, x1) = ext(0);
        let (z0, z1) = ext(2);
        assert!((x1 - x0 - 0.8).abs() < 1e-5 && (z1 - z0 - 0.1).abs() < 1e-5);
        assert!(((x0 + x1) * 0.5).abs() < 1e-5 && ((z0 + z1) * 0.5 + 2.0).abs() < 1e-5);
        // The turned array has copy 1 rotated: long in Z.
        let mut turned = bar();
        array(
            &mut turned,
            &ArrayOptions::radial(4, [0.0, 1.0, 0.0], 360.0, [0.0; 3]),
        )
        .unwrap();
        let zs: Vec<f32> = (n..2 * n).map(|v| turned.pos[v][2]).collect();
        let span = zs.iter().cloned().fold(f32::MIN, f32::max)
            - zs.iter().cloned().fold(f32::MAX, f32::min);
        assert!((span - 0.8).abs() < 1e-5);
        // Radial rings stacked: 6 around Y, 3 tiers.
        let mut m = Mesh::cube(0.2);
        let mut o = ArrayOptions::radial(6, [0.0, 1.0, 0.0], 360.0, [-1.0, 0.0, 0.0]);
        o.grid[0] = (3, [0.0, 0.5, 0.0]);
        array(&mut m, &o).unwrap();
        assert_eq!(m.num_faces(), 6 * 18);
        // Too many copies in total.
        let mut o = ArrayOptions::linear(200, [1.0, 0.0, 0.0]);
        o.grid[0] = (100, [0.0, 1.0, 0.0]);
        assert!(matches!(
            array(&mut Mesh::cube(1.0), &o),
            Err(ArrayError::BadCount(20000))
        ));
    }

    #[test]
    fn errors_and_noop() {
        let mut m = Mesh::cube(1.0);
        let before = m.clone();
        assert_eq!(
            array(&mut m, &ArrayOptions::linear(1, [1.0, 0.0, 0.0])).unwrap(),
            ArrayResult::default()
        );
        assert_eq!(m, before);
        assert!(matches!(
            array(&mut m, &ArrayOptions::linear(0, [1.0; 3])),
            Err(ArrayError::BadCount(0))
        ));
        assert!(array(&mut m, &ArrayOptions::radial(3, [0.0; 3], 90.0, [0.0; 3])).is_err());
        assert!(array(&mut m, &ArrayOptions::linear(2, [f32::NAN, 0.0, 0.0])).is_err());
    }
}
