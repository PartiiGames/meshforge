//! Hair and fur strands: curves rooted on any mesh (always built; no
//! dependencies).
//!
//! A [`Curves`] set is a list of polylines (strands) stored flat, like a
//! Blender curves object: `positions` holds every point, `offsets[i] ..
//! offsets[i + 1]` the points of strand `i`. Strands made on a surface keep
//! their root as a triangle of that surface (three vertex ids) plus
//! barycentric weights ([`SurfaceRoot`]), so a root is *on* the surface by
//! construction: its position is the weighted sum of the triangle's corners.
//!
//! * [`Surface`] samples roots on a mesh: exact counts or a density per
//!   square metre, seeded, masked by faces and per-vertex weights, with
//!   stratified placement (even density) and an optional minimum spacing
//!   ([`DistributeOptions`]).
//! * [`generate`] grows straight guide strands along the smooth surface
//!   normal ([`GenerateOptions`]: length, length randomness, points).
//! * [`interpolate`] makes child strands from guides: each child takes the
//!   shape of its nearest guides (modified Shepard weights, so a child's
//!   shape changes continuously across the surface), optionally rotated to
//!   follow the surface normal at its own root, and limited to guides on
//!   the same mesh island ([`InterpolateOptions`]).
//! * [`metrics`] measures what the parity benchmark reports: root distance
//!   to the surface, root-density evenness, child-to-guide deviation and
//!   length statistics.
//!
//! Every function is deterministic: output depends only on the inputs and
//! the seed, never on the thread count (per-strand random numbers come from
//! a hash of `(seed, index)`). Generation and interpolation use no
//! transcendental functions; grooming's shape profiles, frizz and curl use
//! `libm` (`powf`, `sinf`, `cosf`), a pure-Rust implementation that gives
//! the same bits on every target, so native and wasm32 builds agree.
//!
//! Units are scene units (metres for glTF), Y up.
//!
//! # Data model (stable; other hair tracks build on it)
//!
//! [`Curves`] is structure-of-arrays. Per-point data is indexed by point,
//! per-strand data by strand. Every per-strand array is either empty
//! ("not set": readers use the documented default) or exactly one entry per
//! strand; [`Curves::validate`] checks this.
//!
//! | field | per | meaning | when empty |
//! |---|---|---|---|
//! | `offsets` | strand + 1 | strand `i` is points `offsets[i]..offsets[i+1]`, root first, 2+ points | (never empty: `[0]` for no strands) |
//! | `positions` | point | point positions | - |
//! | `roots` | strand | [`SurfaceRoot`]: face, triangle vertex ids, barycentric weights on the surface mesh | strands not attached |
//! | `guide_index` | strand | children: index of the guide (in the guide set) the child follows most | guides, or unknown |
//! | `width` | strand | `[root, tip]` strand **radius**; radius at a point is linear in arc-length fraction from root to tip ([`Curves::radius_at`]) | [`DEFAULT_WIDTH`] |
//! | `melanin` | strand | eumelanin amount 0..=1 (0 white/blond, 1 black), as Blender's Principled Hair "Melanin" | [`DEFAULT_MELANIN`] |
//! | `melanin_redness` | strand | pheomelanin share 0..=1 (red tint), as "Melanin Redness" | [`DEFAULT_MELANIN_REDNESS`] |
//! | `color` | strand | linear RGB 0..=1 override; when set, shaders use it instead of melanin | derive from melanin |
//!
//! Children made by [`interpolate`] blend `width`, `melanin` and
//! `melanin_redness` from their guides with the same weights as the shape
//! (and take `color` from their nearest guide), so attributes set on guides
//! carry over. glTF export ([`crate::io::gltf::LineSet`]) writes one `LINES`
//! primitive per hair object with per-point `_RADIUS`, and when set
//! `_MELANIN`, `_MELANIN_REDNESS` and `COLOR_0`.

pub mod brush;
pub mod generate;
pub mod groom;
pub mod interpolate;
pub(crate) mod kdtree;
pub mod metrics;
pub mod surface;
pub mod texmap;

pub use generate::{generate, GenerateOptions};
pub use interpolate::{interpolate, InterpolateOptions};
pub use surface::{DistributeOptions, Surface};
pub use texmap::{Channel, RootTexture};

use crate::math::Point3;
use std::fmt;

/// Largest point count one [`Curves`] set may hold (32 Mi points, about
/// 400 MB of positions). The command API checks it before allocating.
pub const MAX_POINTS: u64 = 1 << 25;

/// Most points one strand may have.
pub const MAX_POINTS_PER_STRAND: u32 = 1024;

/// Where a strand is attached: a triangle of the surface mesh (three live
/// vertex ids, counter-clockwise as the face winds) and barycentric weights
/// that sum to 1.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SurfaceRoot {
    /// Face the triangle belongs to.
    pub face: u32,
    /// The triangle's vertex ids.
    pub verts: [u32; 3],
    /// Barycentric weights of `verts`.
    pub bary: [f32; 3],
}

impl SurfaceRoot {
    /// The root position on `positions` (the surface's vertex positions).
    #[inline]
    pub fn position(&self, positions: &[Point3]) -> Point3 {
        let [a, b, c] = self.verts.map(|v| positions[v as usize]);
        let [u, v, w] = self.bary;
        std::array::from_fn(|k| u * a[k] + v * b[k] + w * c[k])
    }
}

/// A set of strands (polylines), stored flat.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Curves {
    /// Strand `i` is `positions[offsets[i] .. offsets[i + 1]]`; one more
    /// entry than there are strands, starting at 0.
    pub offsets: Vec<u32>,
    /// Points of every strand, root first.
    pub positions: Vec<Point3>,
    /// Root of each strand on the surface (empty: not attached).
    pub roots: Vec<SurfaceRoot>,
    /// Children only: the guide each child follows most (its nearest
    /// guide), like Blender's "Guide Index" (empty for guides).
    pub guide_index: Vec<u32>,
    /// Per strand `[root, tip]` radius (empty: [`DEFAULT_WIDTH`]).
    pub width: Vec<[f32; 2]>,
    /// Per strand eumelanin 0..=1 (empty: [`DEFAULT_MELANIN`]).
    pub melanin: Vec<f32>,
    /// Per strand pheomelanin share 0..=1 (empty: [`DEFAULT_MELANIN_REDNESS`]).
    pub melanin_redness: Vec<f32>,
    /// Per strand linear RGB override (empty: derived from melanin).
    pub color: Vec<[f32; 3]>,
}

/// Strand `[root, tip]` radius when [`Curves::width`] is empty.
pub const DEFAULT_WIDTH: [f32; 2] = [0.0005, 0.0];
/// Eumelanin when [`Curves::melanin`] is empty (a mid brown).
pub const DEFAULT_MELANIN: f32 = 0.5;
/// Pheomelanin share when [`Curves::melanin_redness`] is empty.
pub const DEFAULT_MELANIN_REDNESS: f32 = 0.2;

impl Curves {
    /// Empty set.
    pub fn new() -> Self {
        Curves {
            offsets: vec![0],
            ..Default::default()
        }
    }

    /// Number of strands.
    #[inline]
    pub fn len(&self) -> usize {
        self.offsets.len().saturating_sub(1)
    }

    /// No strands.
    #[inline]
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// Total points.
    #[inline]
    pub fn num_points(&self) -> usize {
        self.positions.len()
    }

    /// Points of strand `i`.
    #[inline]
    pub fn strand(&self, i: usize) -> &[Point3] {
        &self.positions[self.offsets[i] as usize..self.offsets[i + 1] as usize]
    }

    /// Points of strand `i`, writable.
    #[inline]
    pub fn strand_mut(&mut self, i: usize) -> &mut [Point3] {
        let (a, b) = (self.offsets[i] as usize, self.offsets[i + 1] as usize);
        &mut self.positions[a..b]
    }

    /// Arc length of strand `i`.
    pub fn strand_length(&self, i: usize) -> f32 {
        polyline_length(self.strand(i))
    }

    /// Points per strand when every strand has the same count.
    pub fn uniform_points(&self) -> Option<u32> {
        let n = self.len();
        if n == 0 {
            return None;
        }
        let first = self.offsets[1] - self.offsets[0];
        self.offsets
            .windows(2)
            .all(|w| w[1] - w[0] == first)
            .then_some(first)
    }

    /// Points of the longest strand (0 for an empty set).
    pub fn max_points(&self) -> u32 {
        self.offsets.windows(2).map(|w| w[1] - w[0]).max().unwrap_or(0)
    }

    /// A set of `n` strands of `m` points each, positions zeroed.
    pub(crate) fn with_uniform(n: usize, m: u32) -> Curves {
        Curves {
            offsets: (0..=n as u64).map(|i| (i * m as u64) as u32).collect(),
            positions: vec![[0.0; 3]; n * m as usize],
            ..Default::default()
        }
    }

    /// `[root, tip]` radius of strand `i`.
    #[inline]
    pub fn width_of(&self, i: usize) -> [f32; 2] {
        self.width.get(i).copied().unwrap_or(DEFAULT_WIDTH)
    }

    /// Eumelanin of strand `i`.
    #[inline]
    pub fn melanin_of(&self, i: usize) -> f32 {
        self.melanin.get(i).copied().unwrap_or(DEFAULT_MELANIN)
    }

    /// Pheomelanin share of strand `i`.
    #[inline]
    pub fn melanin_redness_of(&self, i: usize) -> f32 {
        self.melanin_redness.get(i).copied().unwrap_or(DEFAULT_MELANIN_REDNESS)
    }

    /// Linear RGB of strand `i`: the `color` override, else
    /// [`melanin_rgb`] of its melanin.
    #[inline]
    pub fn color_of(&self, i: usize) -> [f32; 3] {
        match self.color.get(i) {
            Some(c) => *c,
            None => melanin_rgb(self.melanin_of(i), self.melanin_redness_of(i)),
        }
    }

    /// Radius of each point of strand `i`: linear in arc-length fraction
    /// from the root width to the tip width.
    pub fn radius_at(&self, i: usize) -> Vec<f32> {
        let p = self.strand(i);
        let [r0, r1] = self.width_of(i);
        let total = polyline_length(p);
        let mut acc = 0.0f32;
        let mut out = Vec::with_capacity(p.len());
        for k in 0..p.len() {
            if k > 0 {
                acc += dist2(p[k - 1], p[k]).sqrt();
            }
            let t = if total > 0.0 { acc / total } else { k as f32 / (p.len() - 1).max(1) as f32 };
            out.push(r0 + (r1 - r0) * t);
        }
        out
    }

    /// Checks the layout: offsets start at 0, never decrease, end at the
    /// point count, every strand has 2+ points, roots and guide indices
    /// are empty or one per strand, every coordinate is finite.
    pub fn validate(&self) -> Result<(), StrandsError> {
        let bad = |s: &str| Err(StrandsError::Invalid(s.into()));
        if self.offsets.first() != Some(&0) {
            return bad("offsets must start with 0");
        }
        if self.offsets.windows(2).any(|w| w[1] < w[0] + 2) {
            return bad("every strand needs at least 2 points");
        }
        if *self.offsets.last().unwrap_or(&0) as usize != self.positions.len() {
            return bad("the last offset must equal the point count");
        }
        if !self.roots.is_empty() && self.roots.len() != self.len() {
            return bad("roots must be empty or one per strand");
        }
        let n = self.len();
        for (name, len) in [
            ("guide_index", self.guide_index.len()),
            ("width", self.width.len()),
            ("melanin", self.melanin.len()),
            ("melanin_redness", self.melanin_redness.len()),
            ("color", self.color.len()),
        ] {
            if len != 0 && len != n {
                return Err(StrandsError::Invalid(format!("{name} must be empty or one per strand")));
            }
        }
        if self.width.iter().flatten().any(|x| !(x.is_finite() && *x >= 0.0)) {
            return bad("every width must be finite and >= 0");
        }
        if self
            .melanin
            .iter()
            .chain(&self.melanin_redness)
            .chain(self.color.iter().flatten())
            .any(|x| !(0.0..=1.0).contains(x))
        {
            return bad("melanin, melanin_redness and color must be in 0..=1");
        }
        if self.positions.iter().flatten().any(|x| !x.is_finite()) {
            return bad("every coordinate must be finite");
        }
        Ok(())
    }

    /// Bounding box of all points (`None` when empty).
    pub fn bounding_box(&self) -> Option<crate::Aabb> {
        crate::Aabb::from_points(self.positions.iter().copied())
    }

    /// Approximate heap bytes.
    pub fn approx_bytes(&self) -> usize {
        self.positions.len() * 12
            + self.offsets.len() * 4
            + self.roots.len() * std::mem::size_of::<SurfaceRoot>()
            + self.guide_index.len() * 4
            + self.width.len() * 8
            + (self.melanin.len() + self.melanin_redness.len()) * 4
            + self.color.len() * 12
    }
}

/// Approximate linear RGB of hair with eumelanin `m` and pheomelanin share
/// `r` (both 0..=1), for previews and the glTF `COLOR_0` fallback. A
/// simple blend between measured-looking endpoints (white-blond, black,
/// red), not a physical absorption model; shaders with melanin inputs
/// should read `melanin` / `melanin_redness` directly.
pub fn melanin_rgb(m: f32, r: f32) -> [f32; 3] {
    let m = m.clamp(0.0, 1.0);
    let r = r.clamp(0.0, 1.0);
    const BLOND: [f32; 3] = [0.80, 0.66, 0.45];
    const RED: [f32; 3] = [0.55, 0.16, 0.05];
    const DARK: [f32; 3] = [0.012, 0.009, 0.007];
    // Light hair tints red with redness; darkness falls off quickly with
    // melanin (absorption), so use (1 - m)^2 for the light share.
    let light: [f32; 3] = std::array::from_fn(|k| BLOND[k] + (RED[k] - BLOND[k]) * r);
    let l = (1.0 - m) * (1.0 - m);
    std::array::from_fn(|k| DARK[k] + (light[k] - DARK[k]) * l)
}

/// For each query point, the index of the nearest of `points` (ties: the
/// lower index); empty `points` give an empty result.
pub fn nearest_indices(points: &[Point3], queries: &[Point3]) -> Vec<u32> {
    if points.is_empty() {
        return Vec::new();
    }
    let ids: Vec<u32> = (0..points.len() as u32).collect();
    let tree = kdtree::KdTree::new(points, &ids);
    crate::ops::util::collect(queries.len(), |i| {
        let mut nb = kdtree::Nearest::default();
        tree.nearest(queries[i], 1, &mut nb);
        nb[0].1
    })
}

/// An error when a result has a non-finite coordinate (inputs near the
/// float range can overflow when blended).
pub(crate) fn check_finite(c: &Curves) -> Result<(), StrandsError> {
    if c.positions.iter().flatten().any(|x| !x.is_finite()) {
        return Err(StrandsError::Invalid(
            "the result overflows the float range (coordinates or lengths too large)".into(),
        ));
    }
    Ok(())
}

/// Squared distance.
#[inline]
pub(crate) fn dist2(a: Point3, b: Point3) -> f32 {
    let d = [a[0] - b[0], a[1] - b[1], a[2] - b[2]];
    d[0] * d[0] + d[1] * d[1] + d[2] * d[2]
}

/// Arc length of a polyline.
pub fn polyline_length(p: &[Point3]) -> f32 {
    p.windows(2).map(|w| dist2(w[0], w[1]).sqrt()).sum()
}

/// Offsets of `pts` from `pts[0]`, resampled to `out.len()` points evenly
/// spaced in arc length (an exact copy when the counts agree).
pub(crate) fn resample_offsets(pts: &[Point3], m: usize, out: &mut [Point3]) {
    let p0 = pts[0];
    if pts.len() == m {
        for (o, p) in out.iter_mut().zip(pts) {
            *o = std::array::from_fn(|c| p[c] - p0[c]);
        }
        return;
    }
    let total = polyline_length(pts);
    let mut seg = 0usize;
    let mut acc = 0.0f32;
    for (k, o) in out.iter_mut().enumerate() {
        let target = if m > 1 { total * k as f32 / (m - 1) as f32 } else { 0.0 };
        loop {
            let l = dist2(pts[seg], pts[seg + 1]).sqrt();
            if seg + 2 >= pts.len() || acc + l >= target {
                let t = if l > 0.0 { ((target - acc) / l).clamp(0.0, 1.0) } else { 0.0 };
                let (a, b) = (pts[seg], pts[seg + 1]);
                *o = std::array::from_fn(|c| a[c] + (b[c] - a[c]) * t - p0[c]);
                break;
            }
            acc += l;
            seg += 1;
        }
    }
}

/// What went wrong.
#[derive(Clone, Debug, PartialEq)]
pub enum StrandsError {
    /// The surface has no face the mask allows (or no area).
    EmptySurface,
    /// A bad argument (the message names it).
    Invalid(String),
}

impl fmt::Display for StrandsError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            StrandsError::EmptySurface => {
                write!(f, "the surface has no faces with area where hair may grow")
            }
            StrandsError::Invalid(s) => f.write_str(s),
        }
    }
}

impl std::error::Error for StrandsError {}

/// Keeps the points, in order, that are at least `r` from every earlier
/// kept one (grid hash with cell `r`, from the points' minimum corner);
/// `keep[j]` is for `pts[j]`. When `r` is below 1e-6 of the points'
/// extent, or `r^2` underflows, nothing is dropped: such a spacing is
/// under the positions' float resolution, and the grid would collapse into
/// one cell (quadratic time).
pub(crate) fn keep_spaced(pts: &[Point3], r: f32) -> Vec<bool> {
    use std::collections::HashMap;
    let mut keep = vec![true; pts.len()];
    let (mut lo, mut hi) = ([f32::INFINITY; 3], [f32::NEG_INFINITY; 3]);
    for p in pts {
        for a in 0..3 {
            lo[a] = lo[a].min(p[a]);
            hi[a] = hi[a].max(p[a]);
        }
    }
    let extent = (0..3).map(|a| hi[a] - lo[a]).fold(0.0f32, f32::max);
    let r2 = r * r;
    if pts.is_empty() || !(r.is_finite() && r2 >= f32::MIN_POSITIVE && r >= 1e-6 * extent) {
        return keep;
    }
    let cell = |p: Point3| -> [i64; 3] { std::array::from_fn(|a| ((p[a] - lo[a]) / r).floor() as i64) };
    let mut grid: HashMap<[i64; 3], Vec<Point3>, crate::hash::FxBuild> = HashMap::default();
    for (j, &p) in pts.iter().enumerate() {
        let c = cell(p);
        let mut near = false;
        'outer: for dx in -1..=1 {
            for dy in -1..=1 {
                for dz in -1..=1 {
                    if let Some(v) = grid.get(&[c[0] + dx, c[1] + dy, c[2] + dz]) {
                        if v.iter().any(|&q| dist2(p, q) < r2) {
                            near = true;
                            break 'outer;
                        }
                    }
                }
            }
        }
        if near {
            keep[j] = false;
        } else {
            grid.entry(c).or_default().push(p);
        }
    }
    keep
}

/// Deterministic per-element random numbers: a SplitMix64 hash of
/// `(seed, index, stream)`. Independent of evaluation order.
#[inline]
pub(crate) fn hash3(seed: u32, index: u64, stream: u32) -> u64 {
    let mut z = (seed as u64)
        .wrapping_mul(0x9E37_79B9_7F4A_7C15)
        .wrapping_add(index.wrapping_mul(0xD1B5_4A32_D192_ED03))
        .wrapping_add((stream as u64).wrapping_mul(0x8CB9_2BA7_2F3D_8DD7));
    z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
    z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
    z ^ (z >> 31)
}

/// Uniform `[0, 1)` from [`hash3`].
#[inline]
pub(crate) fn rand01(seed: u32, index: u64, stream: u32) -> f32 {
    (hash3(seed, index, stream) >> 40) as f32 * (1.0 / (1u64 << 24) as f32)
}

/// The rotation taking unit vector `a` onto unit vector `b` (the shortest
/// arc), applied to `x`. No trigonometry: Rodrigues in its dot/cross form.
#[inline]
pub(crate) fn rotate_between(a: [f32; 3], b: [f32; 3], x: [f32; 3]) -> [f32; 3] {
    use crate::math::{cross, dot};
    let c = dot(a, b);
    if c > 1.0 - 1e-7 {
        return x;
    }
    if c < -1.0 + 1e-6 {
        // Half turn about any axis perpendicular to `a`.
        let t = if a[0].abs() < 0.9 { [1.0, 0.0, 0.0] } else { [0.0, 1.0, 0.0] };
        let u = crate::math::normalize(cross(a, t));
        let d = 2.0 * dot(u, x);
        return std::array::from_fn(|k| d * u[k] - x[k]);
    }
    let v = cross(a, b);
    let vx = cross(v, x);
    let s = dot(v, x) / (1.0 + c);
    std::array::from_fn(|k| x[k] * c + vx[k] + v[k] * s)
}

#[cfg(test)]
mod tests;
