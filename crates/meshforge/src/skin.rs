//! Skinning data: sparse per-vertex bone weights and skeletons.
//!
//! Weights are stored sparsely ([`SkinWeights`]): each vertex has 0..=[`MAX_INFLUENCES`]
//! `(bone, weight)` pairs. Engines usually want exactly four influences per
//! vertex as `[u16; 4]` joints + `[f32; 4]` weights; [`SkinWeights::to_fixed4`]
//! produces that, and [`quantize_weights_u8`] produces `u8` weights that sum to
//! exactly 255 for compact web export.

use crate::math::{mat4_inverse, mat4_mul, mat4_transform_point, Mat4, Point3, MAT4_IDENTITY};
use std::fmt;

/// Hard upper bound of influences per vertex.
pub const MAX_INFLUENCES: usize = 8;
/// Default number of influences kept by [`SkinWeights::normalize`] and export.
pub const DEFAULT_INFLUENCES: usize = 4;

/// One bone influence on a vertex.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Influence {
    /// Bone index into the mesh's [`Skeleton`].
    pub bone: u16,
    /// Weight (non-negative; a vertex's weights normally sum to 1).
    pub weight: f32,
}

/// Errors from skin weight edits.
#[derive(Clone, Debug, PartialEq)]
pub enum SkinError {
    /// More than [`MAX_INFLUENCES`] influences given for one vertex.
    TooManyInfluences(usize),
    /// A weight was negative, NaN or infinite.
    BadWeight(f32),
    /// Vertex index out of range.
    VertexOutOfRange(usize),
}

impl fmt::Display for SkinError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            SkinError::TooManyInfluences(n) => {
                write!(f, "{n} influences given, at most {MAX_INFLUENCES} allowed")
            }
            SkinError::BadWeight(w) => write!(f, "invalid weight {w}"),
            SkinError::VertexOutOfRange(v) => write!(f, "vertex {v} out of range"),
        }
    }
}
impl std::error::Error for SkinError {}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
struct Span {
    start: u32,
    len: u8,
    cap: u8,
}

/// Sparse per-vertex bone weights, one entry per vertex slot of the owning mesh.
///
/// Storage is a span table into one flat influence vector: no per-vertex
/// allocation. Overwriting a vertex with at most as many influences as it had
/// reuses its span; growing appends a new span (the old one becomes garbage,
/// reclaimed by [`SkinWeights::compact_storage`]).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct SkinWeights {
    spans: Vec<Span>,
    data: Vec<Influence>,
    garbage: usize,
}

impl SkinWeights {
    /// Weights for `n` vertices, all without influences.
    pub fn new(n: usize) -> Self {
        SkinWeights {
            spans: vec![Span::default(); n],
            data: Vec::new(),
            garbage: 0,
        }
    }

    /// Number of vertices covered.
    pub fn len(&self) -> usize {
        self.spans.len()
    }

    /// True if no vertices are covered.
    pub fn is_empty(&self) -> bool {
        self.spans.is_empty()
    }

    /// Influences of vertex `v` (empty if none).
    #[inline]
    pub fn get(&self, v: usize) -> &[Influence] {
        let s = self.spans[v];
        &self.data[s.start as usize..s.start as usize + s.len as usize]
    }

    /// Replaces the influences of vertex `v`. Zero weights are dropped.
    pub fn set(&mut self, v: usize, infl: &[Influence]) -> Result<(), SkinError> {
        if v >= self.spans.len() {
            return Err(SkinError::VertexOutOfRange(v));
        }
        let mut buf = [Influence::default(); MAX_INFLUENCES];
        let n = Self::clean(infl, &mut buf)?;
        let s = &mut self.spans[v];
        if n as u8 <= s.cap {
            self.data[s.start as usize..s.start as usize + n].copy_from_slice(&buf[..n]);
            s.len = n as u8;
        } else {
            self.garbage += s.cap as usize;
            s.start = self.data.len() as u32;
            s.len = n as u8;
            s.cap = n as u8;
            self.data.extend_from_slice(&buf[..n]);
        }
        Ok(())
    }

    /// Appends a vertex with the given influences.
    pub fn push(&mut self, infl: &[Influence]) -> Result<(), SkinError> {
        let mut buf = [Influence::default(); MAX_INFLUENCES];
        let n = Self::clean(infl, &mut buf)?;
        self.spans.push(Span {
            start: self.data.len() as u32,
            len: n as u8,
            cap: n as u8,
        });
        self.data.extend_from_slice(&buf[..n]);
        Ok(())
    }

    fn clean(
        infl: &[Influence],
        buf: &mut [Influence; MAX_INFLUENCES],
    ) -> Result<usize, SkinError> {
        let mut n = 0;
        for i in infl {
            if !i.weight.is_finite() || i.weight < 0.0 {
                return Err(SkinError::BadWeight(i.weight));
            }
            if i.weight == 0.0 {
                continue;
            }
            if n == MAX_INFLUENCES {
                return Err(SkinError::TooManyInfluences(infl.len()));
            }
            buf[n] = *i;
            n += 1;
        }
        Ok(n)
    }

    /// Largest number of influences on any vertex.
    pub fn max_influences(&self) -> usize {
        self.spans.iter().map(|s| s.len as usize).max().unwrap_or(0)
    }

    /// Prunes every vertex to its `k` largest influences (k clamped to 1..=8),
    /// sorts them by descending weight and rescales them to sum to 1.
    pub fn normalize(&mut self, k: usize) {
        let k = k.clamp(1, MAX_INFLUENCES);
        for v in 0..self.spans.len() {
            let s = self.spans[v];
            let slice = &mut self.data[s.start as usize..s.start as usize + s.len as usize];
            let n = prune_top_k(slice, k);
            self.spans[v].len = n as u8;
        }
    }

    /// Fixed-width export: per vertex the `N` largest influences (descending),
    /// weights renormalised to sum to 1, unused slots `(0, 0.0)`.
    /// A vertex without influences gets all zeros.
    pub fn to_fixed<const N: usize>(&self) -> (Vec<[u16; N]>, Vec<[f32; N]>) {
        let mut joints = Vec::with_capacity(self.spans.len());
        let mut weights = Vec::with_capacity(self.spans.len());
        let mut tmp = [Influence::default(); MAX_INFLUENCES];
        for v in 0..self.spans.len() {
            let src = self.get(v);
            tmp[..src.len()].copy_from_slice(src);
            let n = prune_top_k(&mut tmp[..src.len()], N);
            let mut j = [0u16; N];
            let mut w = [0f32; N];
            for i in 0..n {
                j[i] = tmp[i].bone;
                w[i] = tmp[i].weight;
            }
            joints.push(j);
            weights.push(w);
        }
        (joints, weights)
    }

    /// The primary engine format: 4 influences per vertex. See [`SkinWeights::to_fixed`].
    pub fn to_fixed4(&self) -> (Vec<[u16; 4]>, Vec<[f32; 4]>) {
        self.to_fixed::<4>()
    }

    /// 4 influences with `u8` weights summing to exactly 255 (see [`quantize_weights_u8`]).
    pub fn to_fixed4_u8(&self) -> (Vec<[u16; 4]>, Vec<[u8; 4]>) {
        let (j, w) = self.to_fixed4();
        (j, w.iter().map(quantize_weights_u8).collect())
    }

    /// Builds weights from fixed-width joint/weight arrays (zero weights dropped).
    pub fn from_fixed<const N: usize>(
        joints: &[[u16; N]],
        weights: &[[f32; N]],
    ) -> Result<Self, SkinError> {
        let mut s = SkinWeights::default();
        let mut buf = [Influence::default(); MAX_INFLUENCES];
        for (j, w) in joints.iter().zip(weights) {
            let mut n = 0;
            for k in 0..N {
                if w[k] != 0.0 {
                    if n == MAX_INFLUENCES {
                        return Err(SkinError::TooManyInfluences(N));
                    }
                    buf[n] = Influence {
                        bone: j[k],
                        weight: w[k],
                    };
                    n += 1;
                }
            }
            s.push(&buf[..n])?;
        }
        Ok(s)
    }

    /// Reclaims storage left behind by growing [`SkinWeights::set`] calls.
    pub fn compact_storage(&mut self) {
        if self.garbage == 0 {
            return;
        }
        let ident: Vec<u32> = (0..self.spans.len() as u32).collect();
        *self = self.gather(&ident);
    }

    /// New weights whose vertex `i` copies vertex `src[i]` (`u32::MAX` = no influences).
    pub fn gather(&self, src: &[u32]) -> SkinWeights {
        let total: usize = src
            .iter()
            .filter(|&&s| s != u32::MAX)
            .map(|&s| self.spans[s as usize].len as usize)
            .sum();
        let mut out = SkinWeights {
            spans: Vec::with_capacity(src.len()),
            data: Vec::with_capacity(total),
            garbage: 0,
        };
        for &s in src {
            let infl: &[Influence] = if s == u32::MAX {
                &[]
            } else {
                self.get(s as usize)
            };
            out.spans.push(Span {
                start: out.data.len() as u32,
                len: infl.len() as u8,
                cap: infl.len() as u8,
            });
            out.data.extend_from_slice(infl);
        }
        out
    }

    /// Appends a vertex copying the influences of vertex `src`.
    pub fn push_copy(&mut self, src: usize) {
        let s = self.spans[src];
        let start = self.data.len() as u32;
        self.data
            .extend_from_within(s.start as usize..s.start as usize + s.len as usize);
        self.spans.push(Span {
            start,
            len: s.len,
            cap: s.len,
        });
    }

    /// Empty weights with room for `vertices` [`SkinWeights::push`] calls
    /// holding `influences` in all.
    pub(crate) fn with_capacity(vertices: usize, influences: usize) -> Self {
        SkinWeights {
            spans: Vec::with_capacity(vertices),
            data: Vec::with_capacity(influences),
            garbage: 0,
        }
    }

    pub(crate) fn resize(&mut self, n: usize) {
        self.spans.resize(n, Span::default());
    }

    /// The storage's sizes, for [`rewind`](Self::rewind).
    pub(crate) fn mark(&self) -> [usize; 3] {
        [self.spans.len(), self.data.len(), self.garbage]
    }

    /// Takes back every vertex added since `mark` (none before it may have
    /// been set again).
    pub(crate) fn rewind(&mut self, [vertices, data, garbage]: [usize; 3]) {
        self.spans.truncate(vertices);
        self.data.truncate(data);
        self.garbage = garbage;
    }

    /// Iterates `(vertex, influences)`.
    pub fn iter(&self) -> impl Iterator<Item = (usize, &[Influence])> + '_ {
        (0..self.spans.len()).map(move |v| (v, self.get(v)))
    }
}

/// Sorts influences by descending weight (ties: ascending bone), keeps the top
/// `k`, rescales them to sum to 1 and returns the kept count. Weights are
/// assumed finite and non-negative; an all-zero input keeps 0 influences.
pub fn prune_top_k(infl: &mut [Influence], k: usize) -> usize {
    infl.sort_unstable_by(|a, b| b.weight.total_cmp(&a.weight).then(a.bone.cmp(&b.bone)));
    let mut n = infl.len().min(k);
    while n > 0 && infl[n - 1].weight <= 0.0 {
        n -= 1;
    }
    let sum: f32 = infl[..n].iter().map(|i| i.weight).sum();
    if sum > 0.0 {
        for i in &mut infl[..n] {
            i.weight /= sum;
        }
    }
    n
}

/// Rescales fixed-width weights to sum to 1 (left unchanged if the sum is 0).
pub fn normalize_weights<const N: usize>(w: &mut [f32; N]) {
    let s: f32 = w.iter().sum();
    if s > 0.0 && s.is_finite() {
        for x in w {
            *x /= s;
        }
    }
}

/// Quantises weights to `u8` so they sum to **exactly** 255 (largest-remainder
/// rounding on the normalised weights). An all-zero (or invalid) input yields
/// `[255, 0, ...]`, binding the vertex fully to its first joint.
pub fn quantize_weights_u8<const N: usize>(w: &[f32; N]) -> [u8; N] {
    let mut out = [0u8; N];
    if N == 0 {
        return out;
    }
    let clean = w.map(|x| if x.is_finite() && x > 0.0 { x } else { 0.0 });
    let sum: f32 = clean.iter().sum();
    if sum <= 0.0 || !sum.is_finite() {
        out[0] = 255;
        return out;
    }
    let mut rem = [0f32; N];
    let mut total: u32 = 0;
    for i in 0..N {
        let x = clean[i] / sum * 255.0;
        let f = x.floor();
        out[i] = f as u8;
        rem[i] = x - f;
        total += out[i] as u32;
    }
    // Distribute the remaining units to the largest remainders.
    while total < 255 {
        let mut best = 0;
        for i in 1..N {
            if rem[i] > rem[best] {
                best = i;
            }
        }
        out[best] += 1;
        rem[best] = -1.0;
        total += 1;
    }
    out
}

/// One bone of a [`Skeleton`].
#[derive(Clone, Debug, PartialEq)]
pub struct Bone {
    /// Bone name, e.g. `mixamorig:LeftArm`.
    pub name: String,
    /// Parent bone index; parents always precede children.
    pub parent: Option<u16>,
    /// World-space (model-space) bind matrix: bone space -> model space in the
    /// bind pose. The glTF inverse bind matrix is its inverse.
    pub bind: Mat4,
    /// What the joint does (`knee.L`), whatever it is called: the glTF
    /// node's `extras.role`. `None` when nothing says so.
    pub role: Option<String>,
}

/// Errors from skeleton validation.
#[derive(Clone, Debug, PartialEq)]
pub enum SkeletonError {
    /// More bones than `u16` can index.
    TooManyBones(usize),
    /// A bone's parent index is not smaller than its own index.
    BadParent {
        /// Bone index.
        bone: usize,
        /// Its parent index.
        parent: u16,
    },
    /// A bind matrix is singular or non-finite.
    SingularBind(usize),
}

impl fmt::Display for SkeletonError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            SkeletonError::TooManyBones(n) => write!(f, "{n} bones exceed the u16 limit"),
            SkeletonError::BadParent { bone, parent } => {
                write!(
                    f,
                    "bone {bone} has parent {parent}, which does not precede it"
                )
            }
            SkeletonError::SingularBind(b) => write!(f, "bone {b} has a singular bind matrix"),
        }
    }
}
impl std::error::Error for SkeletonError {}

/// A bone hierarchy in bind pose. Bones are ordered so parents precede children.
///
/// Convention used by the humanoid generator (not enforced): a synthetic
/// `Root` bone at index 0 with identity bind, Mixamo-named bones below it.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Skeleton {
    /// Bones, parents first.
    pub bones: Vec<Bone>,
}

impl Skeleton {
    /// Empty skeleton.
    pub fn new() -> Self {
        Skeleton::default()
    }

    /// Skeleton with a single identity-bind root bone named `root_name` at index 0.
    pub fn with_root(root_name: &str) -> Self {
        Skeleton {
            bones: vec![Bone {
                name: root_name.to_string(),
                parent: None,
                bind: MAT4_IDENTITY,
                role: None,
            }],
        }
    }

    /// Appends a bone and returns its index. `parent` must already exist.
    pub fn add_bone(
        &mut self,
        name: &str,
        parent: Option<u16>,
        bind: Mat4,
    ) -> Result<u16, SkeletonError> {
        let idx = self.bones.len();
        if idx > u16::MAX as usize {
            return Err(SkeletonError::TooManyBones(idx + 1));
        }
        if let Some(p) = parent {
            if p as usize >= idx {
                return Err(SkeletonError::BadParent {
                    bone: idx,
                    parent: p,
                });
            }
        }
        self.bones.push(Bone {
            name: name.to_string(),
            parent,
            bind,
            role: None,
        });
        Ok(idx as u16)
    }

    /// Number of bones.
    pub fn len(&self) -> usize {
        self.bones.len()
    }

    /// True if there are no bones.
    pub fn is_empty(&self) -> bool {
        self.bones.is_empty()
    }

    /// Index of the first bone named `name`.
    pub fn find(&self, name: &str) -> Option<u16> {
        self.bones
            .iter()
            .position(|b| b.name == name)
            .map(|i| i as u16)
    }

    /// Index of the first bone with role `role`.
    pub fn find_role(&self, role: &str) -> Option<u16> {
        self.bones
            .iter()
            .position(|b| b.role.as_deref() == Some(role))
            .map(|i| i as u16)
    }

    /// Inverse bind matrix of bone `i` (model space -> bone space).
    pub fn inverse_bind(&self, i: usize) -> Option<Mat4> {
        mat4_inverse(&self.bones[i].bind)
    }

    /// Bind matrix of bone `i` relative to its parent (its glTF node transform).
    pub fn local_bind(&self, i: usize) -> Option<Mat4> {
        let b = &self.bones[i];
        match b.parent {
            None => Some(b.bind),
            Some(p) => Some(mat4_mul(&self.inverse_bind(p as usize)?, &b.bind)),
        }
    }

    /// Checks ordering, index range and bind invertibility.
    pub fn validate(&self) -> Result<(), SkeletonError> {
        if self.bones.len() > u16::MAX as usize + 1 {
            return Err(SkeletonError::TooManyBones(self.bones.len()));
        }
        for (i, b) in self.bones.iter().enumerate() {
            if let Some(p) = b.parent {
                if p as usize >= i {
                    return Err(SkeletonError::BadParent { bone: i, parent: p });
                }
            }
            if mat4_inverse(&b.bind).is_none() {
                return Err(SkeletonError::SingularBind(i));
            }
        }
        Ok(())
    }
}

/// Rotation (column-major, about the origin) for Euler angles in degrees,
/// applied about X, then Y, then Z: `R = Rz · Ry · Rx`. Trigonometry comes
/// from the `libm` crate, so native and wasm32 give the same bits.
pub fn euler_xyz_degrees(deg: [f32; 3]) -> Mat4 {
    let r = deg.map(|d| d * (std::f32::consts::PI / 180.0));
    let (sx, cx) = (libm::sinf(r[0]), libm::cosf(r[0]));
    let (sy, cy) = (libm::sinf(r[1]), libm::cosf(r[1]));
    let (sz, cz) = (libm::sinf(r[2]), libm::cosf(r[2]));
    // Columns of Rz·Ry·Rx.
    [
        cy * cz,
        cy * sz,
        -sy,
        0.0,
        sx * sy * cz - cx * sz,
        sx * sy * sz + cx * cz,
        sx * cy,
        0.0,
        cx * sy * cz + sx * sz,
        cx * sy * sz - sx * cz,
        cx * cy,
        0.0,
        0.0,
        0.0,
        0.0,
        1.0,
    ]
}

impl Skeleton {
    /// Posed model-space matrices: bone `j` gets its local bind times
    /// `local[j]` (a rotation in the bone's own bind frame, about its own
    /// origin; `None` or a missing entry keeps the bind), chained from the
    /// root, so children follow their parents.
    pub fn pose_world(&self, local: &[Option<Mat4>]) -> Vec<Mat4> {
        let mut world: Vec<Mat4> = Vec::with_capacity(self.bones.len());
        for (j, b) in self.bones.iter().enumerate() {
            let lb = self.local_bind(j).unwrap_or(b.bind);
            let l = match local.get(j).copied().flatten() {
                Some(r) => mat4_mul(&lb, &r),
                None => lb,
            };
            let w = match b.parent {
                Some(p) if (p as usize) < j => mat4_mul(&world[p as usize], &l),
                _ => l,
            };
            world.push(w);
        }
        world
    }

    /// Skinning matrices `posed_j · bind_j⁻¹` for [`skin_positions`], from
    /// the local rotations of [`Skeleton::pose_world`].
    pub fn skin_matrices(&self, local: &[Option<Mat4>]) -> Vec<Mat4> {
        self.pose_world(local)
            .iter()
            .enumerate()
            .map(|(j, w)| mat4_mul(w, &self.inverse_bind(j).unwrap_or(MAT4_IDENTITY)))
            .collect()
    }
}

/// Linear blend skinning in place: each vertex with influences moves to
/// `Σ w_j · skin[j] · p / Σ w_j`. Vertices without influences, slots past
/// the weights and influences on bones past `skin` stay where they are.
pub fn skin_positions(positions: &mut [Point3], weights: &SkinWeights, skin: &[Mat4]) {
    for (v, p) in positions.iter_mut().enumerate().take(weights.len()) {
        let inf = weights.get(v);
        let mut acc = [0f32; 3];
        let mut total = 0f32;
        for i in inf {
            let Some(m) = skin.get(i.bone as usize) else {
                continue;
            };
            let q = mat4_transform_point(m, *p);
            for k in 0..3 {
                acc[k] += i.weight * q[k];
            }
            total += i.weight;
        }
        if total > 0.0 {
            *p = acc.map(|x| x / total);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn inf(bone: u16, weight: f32) -> Influence {
        Influence { bone, weight }
    }

    #[test]
    fn sparse_set_get_grow() {
        let mut w = SkinWeights::new(3);
        w.set(1, &[inf(2, 0.5), inf(3, 0.5)]).unwrap();
        assert_eq!(w.get(1).len(), 2);
        w.set(1, &[inf(4, 1.0)]).unwrap();
        assert_eq!(w.get(1), &[inf(4, 1.0)]);
        w.set(1, &[inf(1, 0.2), inf(2, 0.2), inf(3, 0.6)]).unwrap();
        assert_eq!(w.get(1).len(), 3);
        assert_eq!(w.garbage, 2);
        w.compact_storage();
        assert_eq!(w.data.len(), 3);
        assert!(w.set(0, &[inf(0, 0.1); 9]).is_err());
        assert!(w.set(0, &[inf(0, f32::NAN)]).is_err());
        assert!(w.set(0, &[inf(0, 0.0)]).is_ok());
        assert!(w.get(0).is_empty());
    }

    #[test]
    fn normalize_and_fixed() {
        let mut w = SkinWeights::new(1);
        w.set(
            0,
            &[
                inf(0, 0.1),
                inf(1, 0.4),
                inf(2, 0.3),
                inf(3, 0.05),
                inf(4, 0.15),
            ],
        )
        .unwrap();
        let (j, wt) = w.to_fixed4();
        assert_eq!(j[0], [1, 2, 4, 0]);
        assert!((wt[0].iter().sum::<f32>() - 1.0).abs() < 1e-6);
        w.normalize(2);
        assert_eq!(w.get(0).len(), 2);
        assert!((w.get(0)[0].weight - 0.4 / 0.7).abs() < 1e-6);
        let (j8, _) = w.to_fixed::<8>();
        assert_eq!(j8[0][..2], [1, 2]);
    }

    #[test]
    fn quantize_sums_to_255() {
        for w in [
            [0.25f32; 4],
            [0.333, 0.333, 0.334, 0.0],
            [1.0, 0.0, 0.0, 0.0],
            [0.0; 4],
            [0.1, 0.2, 0.3, 0.4],
        ] {
            let q = quantize_weights_u8(&w);
            assert_eq!(
                q.iter().map(|&x| x as u32).sum::<u32>(),
                255,
                "{w:?} -> {q:?}"
            );
        }
        assert_eq!(quantize_weights_u8(&[0.0f32; 4]), [255, 0, 0, 0]);
    }

    #[test]
    fn skeleton_binds() {
        let mut s = Skeleton::with_root("Root");
        let t = crate::math::mat4_from_trs([0.0, 1.0, 0.0], [0.0, 0.0, 0.0, 1.0], [1.0; 3]);
        let hips = s.add_bone("mixamorig:Hips", Some(0), t).unwrap();
        let t2 = crate::math::mat4_from_trs([0.0, 1.5, 0.0], [0.0, 0.0, 0.0, 1.0], [1.0; 3]);
        let sp = s.add_bone("mixamorig:Spine", Some(hips), t2).unwrap();
        assert!(s.validate().is_ok());
        let l = s.local_bind(sp as usize).unwrap();
        assert!((l[13] - 0.5).abs() < 1e-6);
        assert!(s.add_bone("bad", Some(9), t).is_err());
        assert_eq!(s.find("mixamorig:Spine"), Some(2));
    }
}
