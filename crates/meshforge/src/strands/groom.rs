//! Grooming: deformations of strands, each the counterpart of one of
//! Blender's hair node groups (Trim, Smooth, Straighten, Clump, Frizz,
//! Curl) or of its comb brush, as a headless, deterministic function.
//!
//! Every op takes a per-strand `weight` in 0..=1 (empty: 1 everywhere; the
//! command API builds it from a face / tag / vertex-group mask at the
//! roots), never moves a root, keeps each strand's point count, and with
//! `preserve_length` restores every segment's original length afterwards
//! (walking from the root, each segment keeps its new direction and its old
//! length), so a groom changes shape, not length. Random numbers come from
//! a hash of `(seed, strand, point)`: output never depends on the thread
//! count. Trigonometry (curl only) uses `libm`, so native and wasm agree.

use super::{dist2, polyline_length, rand01, Curves, StrandsError};
use crate::math::{add, cross, dot, normalize, scale, sub, Point3, Vec3};

/// Per-strand weight `i` (1 when `w` is empty).
#[inline]
fn wt(w: &[f32], i: usize) -> f32 {
    w.get(i).copied().unwrap_or(1.0).clamp(0.0, 1.0)
}

fn check_weights(c: &Curves, w: &[f32]) -> Result<(), StrandsError> {
    if !w.is_empty() && w.len() != c.len() {
        return Err(StrandsError::Invalid(format!(
            "weights: {} entries for {} strands",
            w.len(),
            c.len()
        )));
    }
    Ok(())
}

fn finite(name: &str, x: f32) -> Result<f32, StrandsError> {
    if x.is_finite() {
        Ok(x)
    } else {
        Err(StrandsError::Invalid(format!("{name} must be finite, got {x}")))
    }
}

/// Segment lengths of a strand.
fn seg_lengths(p: &[Point3]) -> Vec<f32> {
    p.windows(2).map(|w| dist2(w[0], w[1]).sqrt()).collect()
}

/// Gives each segment of `p` its length in `len`, keeping the root and each
/// segment's direction (a zero segment keeps the previous direction).
pub(crate) fn restore_lengths(p: &mut [Point3], len: &[f32]) {
    let mut prev_dir = [0.0f32; 3];
    let mut prev = p[0];
    let mut last = p[0];
    for k in 1..p.len() {
        // Direction of the segment as it is now (before this pass moved
        // its start), so the shape's turns are kept, not re-aimed.
        let mut d = normalize(sub(p[k], last));
        if d == [0.0; 3] {
            d = prev_dir;
        }
        last = p[k];
        let q = add(prev, scale(d, len[k - 1]));
        prev_dir = d;
        prev = q;
        p[k] = q;
    }
}

/// Runs `f(i, strand)` on every strand, in parallel with `rayon`.
fn each_strand(c: &mut Curves, f: impl Fn(usize, &mut [Point3]) + Sync + Send) {
    let offsets = &c.offsets;
    let pos = &mut c.positions;
    // Split the flat array at the strand offsets.
    let mut parts: Vec<&mut [Point3]> = Vec::with_capacity(offsets.len().saturating_sub(1));
    let mut rest: &mut [Point3] = pos;
    for w in offsets.windows(2) {
        let (a, b) = rest.split_at_mut((w[1] - w[0]) as usize);
        parts.push(a);
        rest = b;
    }
    #[cfg(feature = "rayon")]
    {
        use rayon::prelude::*;
        parts
            .par_iter_mut()
            .with_min_len(256)
            .enumerate()
            .for_each(|(i, s)| f(i, s));
    }
    #[cfg(not(feature = "rayon"))]
    for (i, s) in parts.iter_mut().enumerate() {
        f(i, s);
    }
}

/// [`each_strand`] with a scratch value per worker (reused across strands).
fn each_strand_with<S: Default + Send>(c: &mut Curves, f: impl Fn(&mut S, usize, &mut [Point3]) + Sync + Send) {
    let offsets = &c.offsets;
    let pos = &mut c.positions;
    let mut parts: Vec<&mut [Point3]> = Vec::with_capacity(offsets.len().saturating_sub(1));
    let mut rest: &mut [Point3] = pos;
    for w in offsets.windows(2) {
        let (a, b) = rest.split_at_mut((w[1] - w[0]) as usize);
        parts.push(a);
        rest = b;
    }
    #[cfg(feature = "rayon")]
    {
        use rayon::prelude::*;
        parts
            .par_iter_mut()
            .with_min_len(256)
            .enumerate()
            .for_each_init(S::default, |sc, (i, p)| f(sc, i, p));
    }
    #[cfg(not(feature = "rayon"))]
    {
        let mut sc = S::default();
        for (i, p) in parts.iter_mut().enumerate() {
            f(&mut sc, i, p);
        }
    }
}

/// Arc-length fraction (0 at the root, 1 at the tip) of every point.
fn arc_params(p: &[Point3]) -> Vec<f32> {
    let total = polyline_length(p);
    let mut acc = 0.0;
    let mut out = Vec::with_capacity(p.len());
    for k in 0..p.len() {
        if k > 0 {
            acc += dist2(p[k - 1], p[k]).sqrt();
        }
        out.push(if total > 0.0 { acc / total } else { k as f32 / (p.len() - 1).max(1) as f32 });
    }
    out
}

/// The point at arc length `s` along `p`, extending the last segment
/// beyond the tip.
fn point_at(p: &[Point3], s: f32) -> Point3 {
    let mut acc = 0.0f32;
    for k in 0..p.len() - 1 {
        let l = dist2(p[k], p[k + 1]).sqrt();
        if acc + l >= s || k + 2 == p.len() {
            let t = if l > 0.0 { (s - acc) / l } else { 0.0 };
            let t = if k + 2 == p.len() { t.max(0.0) } else { t.clamp(0.0, 1.0) };
            return add(p[k], scale(sub(p[k + 1], p[k]), t));
        }
        acc += l;
    }
    p[p.len() - 1]
}

// ---------------------------------------------------------------------------
// Trim
// ---------------------------------------------------------------------------

/// Options of [`trim`] (Blender's Trim Hair Curves).
#[derive(Clone, Debug, PartialEq)]
pub struct TrimOptions {
    /// New length (replace); `None`: scale by `factor`.
    pub length: Option<f32>,
    /// Length factor when `length` is `None` (1 keeps).
    pub factor: f32,
    /// Random shortening, 0..=1: strand `i` gets `target x (1 - random x r_i)`.
    pub random: f32,
    /// Seed of `random`.
    pub seed: u32,
    /// Strand weights (empty: all 1); weight 0 keeps a strand, between
    /// blends old and new length.
    pub weight: Vec<f32>,
}

impl Default for TrimOptions {
    fn default() -> Self {
        TrimOptions {
            length: None,
            factor: 1.0,
            random: 0.0,
            seed: 0,
            weight: Vec::new(),
        }
    }
}

/// Cuts or grows strands to a length, keeping their shape up to the cut
/// (points are respaced evenly in arc length along the old polyline; a
/// longer target extends the last segment). The new length is exact up to
/// rounding: the respaced polyline is re-scaled segment by segment.
pub fn trim(c: &mut Curves, o: &TrimOptions) -> Result<(), StrandsError> {
    check_weights(c, &o.weight)?;
    if let Some(l) = o.length {
        if !(l.is_finite() && l > 0.0) {
            return Err(StrandsError::Invalid(format!("length must be > 0, got {l}")));
        }
    }
    if !(o.factor.is_finite() && o.factor > 0.0) {
        return Err(StrandsError::Invalid(format!("factor must be > 0, got {}", o.factor)));
    }
    if !(0.0..=1.0).contains(&o.random) {
        return Err(StrandsError::Invalid(format!("random must be in 0..=1, got {}", o.random)));
    }
    each_strand(c, |i, p| {
        let old = polyline_length(p);
        if old <= 0.0 {
            return;
        }
        let w = wt(&o.weight, i);
        let mut target = o.length.unwrap_or(old * o.factor) * (1.0 - o.random * rand01(o.seed, i as u64, 11));
        target = old + (target - old) * w;
        if (target - old).abs() <= old * 1e-7 {
            return;
        }
        let m = p.len();
        let src: Vec<Point3> = p.to_vec();
        for (k, q) in p.iter_mut().enumerate() {
            *q = point_at(&src, target * k as f32 / (m - 1) as f32);
        }
        // Respacing a curved polyline shortens it a little: give every
        // segment an equal share of the target.
        let seg = vec![target / (m - 1) as f32; m - 1];
        restore_lengths(p, &seg);
    });
    Ok(())
}

// ---------------------------------------------------------------------------
// Smooth / straighten
// ---------------------------------------------------------------------------

/// Options of [`smooth`] (Blender's Smooth Hair Curves).
#[derive(Clone, Debug, PartialEq)]
pub struct SmoothOptions {
    /// Blend of the smoothed shape, 0..=1.
    pub amount: f32,
    /// Laplacian passes (0..=1000).
    pub iterations: u32,
    /// Step per pass toward the neighbours' midpoint, 0..=1.
    pub weight: f32,
    /// Keep the tips where they are.
    pub lock_tips: bool,
    /// Restore segment lengths afterwards.
    pub preserve_length: bool,
    /// Strand weights.
    pub strand_weight: Vec<f32>,
}

impl Default for SmoothOptions {
    fn default() -> Self {
        SmoothOptions {
            amount: 1.0,
            iterations: 10,
            weight: 0.5,
            lock_tips: false,
            preserve_length: true,
            strand_weight: Vec::new(),
        }
    }
}

/// Smooths strands (Laplacian passes on the interior points; the root
/// never moves, the tip moves toward its neighbour unless locked).
pub fn smooth(c: &mut Curves, o: &SmoothOptions) -> Result<(), StrandsError> {
    check_weights(c, &o.strand_weight)?;
    if !(0.0..=1.0).contains(&o.amount) || !(0.0..=1.0).contains(&o.weight) || o.iterations > 1000 {
        return Err(StrandsError::Invalid(
            "amount and weight must be in 0..=1, iterations in 0..=1000".into(),
        ));
    }
    each_strand(c, |i, p| {
        let a = o.amount * wt(&o.strand_weight, i);
        if a == 0.0 || o.iterations == 0 || p.len() < 3 {
            return;
        }
        let lens = seg_lengths(p);
        let orig: Vec<Point3> = p.to_vec();
        let n = p.len();
        let mut buf = p.to_vec();
        for _ in 0..o.iterations {
            for k in 1..n {
                let target = if k + 1 < n {
                    scale(add(p[k - 1], p[k + 1]), 0.5)
                } else if o.lock_tips {
                    p[k]
                } else {
                    // Tip: toward the straight extension of the segment before.
                    std::array::from_fn(|c_| 2.0 * p[k - 1][c_] - p[k - 2][c_])
                };
                buf[k] = std::array::from_fn(|c_| p[k][c_] + (target[c_] - p[k][c_]) * o.weight);
            }
            p[1..].copy_from_slice(&buf[1..]);
        }
        for k in 1..n {
            p[k] = std::array::from_fn(|c_| orig[k][c_] + (p[k][c_] - orig[k][c_]) * a);
        }
        if o.preserve_length {
            restore_lengths(p, &lens);
        }
    });
    Ok(())
}

// ---------------------------------------------------------------------------
// Shape profile (shared by straighten, clump, frizz)
// ---------------------------------------------------------------------------

/// Exponent of the shape profile for shape `s` in 0..=0.5, at steps of
/// 0.025: measured from Blender 5.0.1's hair node groups as a black box
/// (Straighten Hair Curves on straight test strands, displacement over
/// distance to the root; every sample fits `t^e` to 1e-3), not taken from
/// its node trees.
const SHAPE_EXP: [f32; 21] = [
    0.0, 0.03212, 0.06530, 0.09962, 0.13516, 0.17201, 0.21027, 0.25006, 0.29149, 0.33471, 0.37989, 0.42720,
    0.47686, 0.52912, 0.58426, 0.64263, 0.70461, 0.77068, 0.84143, 0.91758, 1.0,
];

fn shape_exp(s: f32) -> f32 {
    let x = s.clamp(0.0, 0.5) / 0.025;
    let i = (x as usize).min(19);
    let f = x - i as f32;
    SHAPE_EXP[i] + (SHAPE_EXP[i + 1] - SHAPE_EXP[i]) * f
}

/// The influence along a strand of Blender's hair node group "Shape"
/// input, `t` the arc-length fraction from the root: shape 0 is constant
/// (1), 0.5 linear (`t`), between them `t^e` (flat near the tip), above 0.5
/// `1 - (1 - t)^e'` (rising late, 1 only at the tip), and a negative shape
/// is the same profile reversed (`f(1 - t)`, strongest at the root).
pub fn shape_profile(t: f32, shape: f32) -> f32 {
    let (t, s) = if shape < 0.0 { (1.0 - t, -shape) } else { (t, shape) };
    let t = t.clamp(0.0, 1.0);
    let s = s.min(1.0);
    if s == 0.0 {
        1.0
    } else if s <= 0.5 {
        libm::powf(t, shape_exp(s))
    } else if s < 1.0 {
        1.0 - libm::powf(1.0 - t, shape_exp(1.0 - s))
    } else if t >= 1.0 {
        1.0
    } else {
        0.0
    }
}

/// Clump's Shape (Blender's Clump Hair Curves measures differently from
/// straighten and frizz): exponents of `t^e` for shape 0..=0.5 at steps of
/// 0.025, and above 0.5 the profile itself at shapes 0.525..=0.975 (rows,
/// step 0.025) and t = 0, 0.025 .. 1 (columns). Measured on 5.0.1 (a
/// straight strand pulled toward a parallel guide).
const CLUMP_EXP: [f32; 21] = [
    0.0, 0.07305, 0.148, 0.22495, 0.30401, 0.38529, 0.46893, 0.55507, 0.64386, 0.73546, 0.83008, 0.92789,
    1.02915, 1.13408, 1.24298, 1.35614, 1.47393, 1.59673, 1.72499, 1.85922, 2.0,
];
const CLUMP_HI: [[f32; 41]; 19] = [
    [0.0, 0.00054, 0.00217, 0.00489, 0.0087, 0.01363, 0.01966, 0.02681, 0.03509, 0.04451, 0.05506, 0.06677, 0.07964, 0.09368, 0.10889, 0.1253, 0.14291, 0.16173, 0.18178, 0.20308, 0.22563, 0.24945, 0.27456, 0.30098, 0.32873, 0.35784, 0.38832, 0.42022, 0.45356, 0.48838, 0.52472, 0.56264, 0.60219, 0.64346, 0.68653, 0.73153, 0.77864, 0.8281, 0.88034, 0.93623, 1.0],
    [0.0, 0.00047, 0.00187, 0.00423, 0.00755, 0.01183, 0.01711, 0.02337, 0.03065, 0.03895, 0.04828, 0.05867, 0.07013, 0.08267, 0.09631, 0.11107, 0.12698, 0.14405, 0.16231, 0.18178, 0.2025, 0.22449, 0.24778, 0.27242, 0.29843, 0.32588, 0.3548, 0.38525, 0.4173, 0.45102, 0.48651, 0.52385, 0.56319, 0.60467, 0.6485, 0.69493, 0.74434, 0.79729, 0.85473, 0.91869, 1.0],
    [0.0, 0.0004, 0.00161, 0.00364, 0.00651, 0.01023, 0.01481, 0.02027, 0.02663, 0.0339, 0.04211, 0.05127, 0.06141, 0.07254, 0.08469, 0.09789, 0.11216, 0.12754, 0.14405, 0.16173, 0.18063, 0.20077, 0.22221, 0.24499, 0.26919, 0.29484, 0.32204, 0.35086, 0.38139, 0.41375, 0.44806, 0.48448, 0.5232, 0.56446, 0.60856, 0.65592, 0.70714, 0.76311, 0.82542, 0.89757, 1.0],
    [0.0, 0.00034, 0.00138, 0.00312, 0.00558, 0.00878, 0.01274, 0.01747, 0.02299, 0.02933, 0.0365, 0.04452, 0.05343, 0.06324, 0.07399, 0.0857, 0.09842, 0.11216, 0.12698, 0.14291, 0.16, 0.1783, 0.19787, 0.21877, 0.24106, 0.26484, 0.29019, 0.3172, 0.34601, 0.37676, 0.4096, 0.44475, 0.48246, 0.52304, 0.56691, 0.61466, 0.66709, 0.7255, 0.79219, 0.87241, 1.0],
    [0.0, 0.00029, 0.00117, 0.00265, 0.00475, 0.00749, 0.01089, 0.01496, 0.01972, 0.02519, 0.03141, 0.03838, 0.04615, 0.05473, 0.06416, 0.07448, 0.0857, 0.09789, 0.11107, 0.1253, 0.14062, 0.1571, 0.1748, 0.19379, 0.21415, 0.23597, 0.25935, 0.28443, 0.31133, 0.34023, 0.37134, 0.40489, 0.4412, 0.48065, 0.52379, 0.57132, 0.62432, 0.68448, 0.75488, 0.84277, 1.0],
    [0.0, 0.00024, 0.00098, 0.00224, 0.00402, 0.00634, 0.00923, 0.0127, 0.01677, 0.02146, 0.0268, 0.03282, 0.03953, 0.04697, 0.05517, 0.06416, 0.07399, 0.08469, 0.09631, 0.10889, 0.1225, 0.13719, 0.15304, 0.17011, 0.1885, 0.20832, 0.22966, 0.25268, 0.27753, 0.30439, 0.33351, 0.36515, 0.39969, 0.43758, 0.47945, 0.52617, 0.57903, 0.64012, 0.71336, 0.80819, 1.0],
    [0.0, 0.0002, 0.00082, 0.00187, 0.00336, 0.00532, 0.00775, 0.01068, 0.01413, 0.01811, 0.02266, 0.02779, 0.03353, 0.03991, 0.04697, 0.05473, 0.06324, 0.07254, 0.08267, 0.09368, 0.10562, 0.11858, 0.1326, 0.14778, 0.16421, 0.18199, 0.20124, 0.22211, 0.24478, 0.26944, 0.29634, 0.32581, 0.35824, 0.39414, 0.43422, 0.47949, 0.53145, 0.59258, 0.66762, 0.7683, 1.0],
    [0.0, 0.00017, 0.00068, 0.00155, 0.00278, 0.00441, 0.00644, 0.00888, 0.01177, 0.01511, 0.01893, 0.02326, 0.02812, 0.03353, 0.03953, 0.04615, 0.05343, 0.06141, 0.07013, 0.07964, 0.09, 0.10127, 0.11353, 0.12685, 0.14133, 0.15707, 0.1742, 0.19287, 0.21326, 0.23558, 0.2601, 0.28714, 0.31714, 0.35066, 0.38846, 0.43165, 0.48192, 0.54211, 0.61771, 0.72277, 1.0],
    [0.0, 0.00014, 0.00055, 0.00126, 0.00228, 0.00361, 0.00527, 0.00729, 0.00967, 0.01244, 0.01561, 0.01921, 0.02326, 0.02779, 0.03282, 0.03838, 0.04452, 0.05127, 0.05867, 0.06677, 0.07562, 0.08529, 0.09584, 0.10736, 0.11993, 0.13365, 0.14867, 0.16511, 0.18317, 0.20305, 0.22503, 0.24945, 0.27675, 0.30751, 0.34256, 0.38306, 0.43086, 0.48906, 0.56384, 0.67141, 1.0],
    [0.0, 0.00011, 0.00044, 0.00101, 0.00183, 0.00291, 0.00425, 0.00589, 0.00782, 0.01008, 0.01267, 0.01561, 0.01893, 0.02266, 0.0268, 0.03141, 0.0365, 0.04211, 0.04828, 0.05506, 0.0625, 0.07065, 0.07957, 0.08935, 0.10007, 0.11183, 0.12475, 0.13897, 0.15467, 0.17206, 0.19141, 0.21304, 0.23742, 0.26512, 0.29698, 0.33423, 0.37877, 0.43391, 0.50635, 0.61416, 1.0],
    [0.0, 0.00009, 0.00035, 0.0008, 0.00144, 0.0023, 0.00337, 0.00466, 0.00621, 0.00801, 0.01008, 0.01244, 0.01511, 0.01811, 0.02146, 0.02519, 0.02933, 0.0339, 0.03895, 0.04451, 0.05063, 0.05735, 0.06475, 0.07288, 0.08183, 0.09169, 0.10257, 0.11461, 0.12797, 0.14285, 0.1595, 0.17825, 0.19953, 0.22392, 0.25224, 0.28571, 0.32625, 0.37728, 0.44578, 0.55122, 1.0],
    [0.0, 0.00007, 0.00027, 0.00061, 0.00111, 0.00177, 0.0026, 0.00361, 0.0048, 0.00621, 0.00782, 0.00967, 0.01177, 0.01413, 0.01677, 0.01972, 0.02299, 0.02663, 0.03065, 0.03509, 0.04, 0.04541, 0.05138, 0.05797, 0.06526, 0.07331, 0.08224, 0.09217, 0.10324, 0.11564, 0.1296, 0.14542, 0.16351, 0.18441, 0.20889, 0.23814, 0.27404, 0.31995, 0.3829, 0.48307, 1.0],
    [0.0, 0.00005, 0.0002, 0.00046, 0.00083, 0.00132, 0.00195, 0.0027, 0.00361, 0.00466, 0.00589, 0.00729, 0.00888, 0.01068, 0.0127, 0.01496, 0.01747, 0.02027, 0.02337, 0.02681, 0.03062, 0.03484, 0.03951, 0.04468, 0.05042, 0.05679, 0.06388, 0.07181, 0.08068, 0.09068, 0.102, 0.11491, 0.12978, 0.14709, 0.16756, 0.19227, 0.22298, 0.26287, 0.31874, 0.41058, 1.0],
    [0.0, 0.00004, 0.00014, 0.00033, 0.0006, 0.00095, 0.0014, 0.00195, 0.0026, 0.00337, 0.00425, 0.00527, 0.00644, 0.00775, 0.00923, 0.01089, 0.01274, 0.01481, 0.01711, 0.01966, 0.0225, 0.02565, 0.02915, 0.03304, 0.03738, 0.04221, 0.04761, 0.05367, 0.06049, 0.06821, 0.07701, 0.0871, 0.0988, 0.11254, 0.12892, 0.1489, 0.17404, 0.2072, 0.25462, 0.33514, 1.0],
    [0.0, 0.00002, 0.0001, 0.00022, 0.0004, 0.00064, 0.00095, 0.00132, 0.00177, 0.0023, 0.00291, 0.00361, 0.00441, 0.00532, 0.00634, 0.00749, 0.00878, 0.01023, 0.01183, 0.01363, 0.01563, 0.01785, 0.02033, 0.0231, 0.02618, 0.02964, 0.03353, 0.0379, 0.04285, 0.04848, 0.05493, 0.06238, 0.07107, 0.08135, 0.09372, 0.10895, 0.12835, 0.15434, 0.19227, 0.25875, 1.0],
    [0.0, 0.00001, 0.00006, 0.00014, 0.00025, 0.0004, 0.0006, 0.00083, 0.00111, 0.00144, 0.00183, 0.00228, 0.00278, 0.00336, 0.00402, 0.00475, 0.00558, 0.00651, 0.00755, 0.0087, 0.01, 0.01145, 0.01306, 0.01487, 0.0169, 0.01918, 0.02175, 0.02466, 0.02797, 0.03175, 0.0361, 0.04116, 0.04709, 0.05417, 0.06276, 0.07344, 0.08721, 0.10593, 0.1338, 0.18421, 1.0],
    [0.0, 0.00001, 0.00003, 0.00008, 0.00014, 0.00022, 0.00033, 0.00046, 0.00061, 0.0008, 0.00101, 0.00126, 0.00155, 0.00187, 0.00224, 0.00265, 0.00312, 0.00364, 0.00423, 0.00489, 0.00562, 0.00645, 0.00738, 0.00842, 0.00959, 0.01091, 0.0124, 0.0141, 0.01604, 0.01827, 0.02084, 0.02386, 0.02742, 0.03169, 0.03692, 0.04349, 0.05206, 0.06388, 0.08183, 0.11533, 1.0],
    [0.0, 0.0, 0.00001, 0.00003, 0.00006, 0.0001, 0.00014, 0.0002, 0.00027, 0.00035, 0.00044, 0.00055, 0.00068, 0.00082, 0.00098, 0.00117, 0.00138, 0.00161, 0.00187, 0.00217, 0.0025, 0.00287, 0.00329, 0.00376, 0.0043, 0.0049, 0.00559, 0.00637, 0.00727, 0.0083, 0.00951, 0.01092, 0.01261, 0.01464, 0.01716, 0.02034, 0.02454, 0.03043, 0.03953, 0.05707, 1.0],
    [0.0, 0.0, 0.0, 0.00001, 0.00001, 0.00002, 0.00004, 0.00005, 0.00007, 0.00009, 0.00011, 0.00014, 0.00017, 0.0002, 0.00024, 0.00029, 0.00034, 0.0004, 0.00047, 0.00054, 0.00062, 0.00072, 0.00083, 0.00095, 0.00108, 0.00124, 0.00142, 0.00162, 0.00185, 0.00212, 0.00244, 0.00281, 0.00326, 0.0038, 0.00448, 0.00535, 0.00651, 0.00815, 0.01074, 0.01589, 1.0],
];

/// Clump's shape profile (see [`CLUMP_EXP`]); negative shapes reverse it.
pub fn clump_profile(t: f32, shape: f32) -> f32 {
    let (t, s) = if shape < 0.0 { (1.0 - t, -shape) } else { (t, shape) };
    let t = t.clamp(0.0, 1.0);
    let s = s.min(1.0);
    if s == 0.0 {
        return 1.0;
    }
    if s <= 0.5 {
        let x = s / 0.025;
        let i = (x as usize).min(19);
        let e = CLUMP_EXP[i] + (CLUMP_EXP[i + 1] - CLUMP_EXP[i]) * (x - i as f32);
        return libm::powf(t, e);
    }
    if t >= 1.0 {
        return 1.0;
    }
    // Rows: shape 0.5 (t^2), 0.525 .. 0.975 (table), 1.0 (0 below the tip).
    let row = |r: usize, t: f32| -> f32 {
        if r == 0 {
            t * t
        } else if r == 20 {
            0.0
        } else {
            let x = t * 40.0;
            let j = (x as usize).min(39);
            let v = &CLUMP_HI[r - 1];
            v[j] + (v[j + 1] - v[j]) * (x - j as f32)
        }
    };
    let y = (s - 0.5) / 0.025;
    let r = (y as usize).min(19);
    let fy = y - r as f32;
    row(r, t) * (1.0 - fy) + row(r + 1, t) * fy
}

/// A shape profile sampled at 1025 points, read with linear interpolation.
struct ShapeLut(Vec<f32>);

impl ShapeLut {
    const N: usize = 1024;
    fn new(shape: f32) -> ShapeLut {
        Self::with(|t| shape_profile(t, shape))
    }
    fn with(f: impl Fn(f32) -> f32) -> ShapeLut {
        ShapeLut((0..=Self::N).map(|k| f(k as f32 / Self::N as f32)).collect())
    }
    #[inline]
    fn at(&self, t: f32) -> f32 {
        let x = t.clamp(0.0, 1.0) * Self::N as f32;
        let i = (x as usize).min(Self::N - 1);
        let f = x - i as f32;
        self.0[i] + (self.0[i + 1] - self.0[i]) * f
    }
}

/// Arc-length fraction of every point of `p` and the segment lengths, into
/// the caller's buffers (no allocation once they have grown).
fn params_into(p: &[Point3], tp: &mut Vec<f32>, lens: &mut Vec<f32>) -> f32 {
    lens.clear();
    lens.extend(p.windows(2).map(|w| dist2(w[0], w[1]).sqrt()));
    let total: f32 = lens.iter().sum();
    tp.clear();
    let mut acc = 0.0f32;
    tp.push(0.0);
    for (k, l) in lens.iter().enumerate() {
        acc += l;
        tp.push(if total > 0.0 { acc / total } else { (k + 1) as f32 / lens.len().max(1) as f32 });
    }
    total
}

fn check_shape(shape: f32) -> Result<(), StrandsError> {
    if !(-1.0..=1.0).contains(&shape) {
        return Err(StrandsError::Invalid(format!("shape must be in -1..=1, got {shape}")));
    }
    Ok(())
}

// ---------------------------------------------------------------------------
// Straighten
// ---------------------------------------------------------------------------

/// Where [`straighten`] pulls points.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum StraightenMode {
    /// As Blender's Straighten Hair Curves (measured, 5.0.1): every point
    /// moves toward the root by `amount x profile(t)`, then segment lengths
    /// are restored. With shape 0 and preserved lengths this is a uniform
    /// scale undone by the restore, so strands do not change; a shape
    /// pulls the tip part harder and straightens it.
    #[default]
    Root,
    /// Toward the straight line from the root in the root-to-tip
    /// direction (each point toward the root plus that direction times
    /// its arc length).
    Line,
}

/// Options of [`straighten`] (Blender's Straighten Hair Curves).
#[derive(Clone, Debug, PartialEq)]
pub struct StraightenOptions {
    /// Blend, 0..=1 (Blender also takes negative values, which push away).
    pub amount: f32,
    /// Shape profile along the strand, -1..=1 ([`shape_profile`]).
    pub shape: f32,
    /// Restore segment lengths afterwards (default true).
    pub preserve_length: bool,
    /// Root (Blender's) or line.
    pub mode: StraightenMode,
    /// Strand weights.
    pub weight: Vec<f32>,
}

impl Default for StraightenOptions {
    fn default() -> Self {
        StraightenOptions {
            amount: 1.0,
            shape: 0.0,
            preserve_length: true,
            mode: StraightenMode::Root,
            weight: Vec::new(),
        }
    }
}

/// Straightens strands (see [`StraightenMode`]).
pub fn straighten(c: &mut Curves, o: &StraightenOptions) -> Result<(), StrandsError> {
    check_weights(c, &o.weight)?;
    check_shape(o.shape)?;
    if !(-1.0..=1.0).contains(&o.amount) {
        return Err(StrandsError::Invalid(format!("amount must be in -1..=1, got {}", o.amount)));
    }
    let lut = ShapeLut::new(o.shape);
    each_strand_with(c, |sc: &mut (Vec<f32>, Vec<f32>), i, p| {
        let a = o.amount * wt(&o.weight, i);
        let n = p.len();
        if a == 0.0 {
            return;
        }
        let (tp, lens) = (&mut sc.0, &mut sc.1);
        let total = params_into(p, tp, lens);
        let root = p[0];
        let d = normalize(sub(p[n - 1], root));
        if o.mode == StraightenMode::Line && d == [0.0; 3] {
            return;
        }
        for k in 1..n {
            let target = match o.mode {
                StraightenMode::Root => root,
                StraightenMode::Line => add(root, scale(d, tp[k] * total)),
            };
            let b = a * lut.at(tp[k]);
            p[k] = std::array::from_fn(|c_| p[k][c_] + (target[c_] - p[k][c_]) * b);
        }
        if o.preserve_length {
            restore_lengths(p, lens);
        }
    });
    Ok(())
}

// ---------------------------------------------------------------------------
// Guide map, clump
// ---------------------------------------------------------------------------

/// A guide map like Blender's (guide curves at least `distance` apart,
/// every strand following the guide with the nearest root): one candidate
/// per occupied cube of side `distance` (the strand with the smallest
/// seeded hash, in parallel), then the candidates in hash order become
/// guides unless one closer than `distance` was taken already. Returns
/// the guide strand indices and, per strand, its index into them.
/// Deterministic (total orders on hash and index).
pub fn guide_map(c: &Curves, distance: f32, seed: u32) -> Result<(Vec<u32>, Vec<u32>), StrandsError> {
    if !(distance.is_finite() && distance > 0.0) {
        return Err(StrandsError::Invalid(format!("guide distance must be > 0, got {distance}")));
    }
    let n = c.len();
    let roots: Vec<Point3> = (0..n).map(|i| c.strand(i)[0]).collect();
    let cell = |p: Point3| p.map(|x| (x / distance).floor() as i64);
    let mut keyed: Vec<([i64; 3], u64, u32)> =
        crate::ops::util::collect(n, |i| (cell(roots[i]), super::hash3(seed, i as u64, 61), i as u32));
    #[cfg(feature = "rayon")]
    {
        use rayon::prelude::*;
        keyed.par_sort_unstable();
    }
    #[cfg(not(feature = "rayon"))]
    keyed.sort_unstable();
    let mut cands: Vec<(u64, u32)> = Vec::new();
    for (k, e) in keyed.iter().enumerate() {
        if k == 0 || keyed[k - 1].0 != e.0 {
            cands.push((e.1, e.2));
        }
    }
    cands.sort_unstable();
    let r2 = distance * distance;
    let mut grid: std::collections::HashMap<[i64; 3], Vec<Point3>, crate::hash::FxBuild> = Default::default();
    let mut guides = Vec::new();
    for &(_, i) in &cands {
        let p = roots[i as usize];
        let k = cell(p);
        let mut near = false;
        'o: for dx in -1i64..=1 {
            for dy in -1i64..=1 {
                for dz in -1i64..=1 {
                    let key = [k[0].wrapping_add(dx), k[1].wrapping_add(dy), k[2].wrapping_add(dz)];
                    if grid.get(&key).is_some_and(|v| v.iter().any(|&q| dist2(p, q) < r2)) {
                        near = true;
                        break 'o;
                    }
                }
            }
        }
        if !near {
            grid.entry(k).or_default().push(p);
            guides.push(i);
        }
    }
    let groots: Vec<Point3> = guides.iter().map(|&i| roots[i as usize]).collect();
    Ok((guides, super::nearest_indices(&groots, &roots)))
}

/// [`guide_map`] under its earlier name.
pub fn clump_centres(c: &Curves, distance: f32, seed: u32) -> Result<(Vec<u32>, Vec<u32>), StrandsError> {
    guide_map(c, distance, seed)
}

/// Options of [`clump`] (Blender's Clump Hair Curves).
#[derive(Clone, Debug, PartialEq)]
pub struct ClumpOptions {
    /// Pull, 0..=1 (1: onto the centre where the profile is 1).
    pub factor: f32,
    /// Shape profile, -1..=1 ([`clump_profile`]; Blender's default 0.5 is
    /// `t^2` for the clump).
    pub shape: f32,
    /// Spread kept at the tip, in units (each strand its own seeded
    /// direction).
    pub tip_spread: f32,
    /// Seed of the tip spread.
    pub seed: u32,
    /// Restore segment lengths afterwards.
    pub preserve_length: bool,
    /// Strand weights.
    pub weight: Vec<f32>,
}

impl Default for ClumpOptions {
    fn default() -> Self {
        ClumpOptions {
            factor: 1.0,
            shape: 0.5,
            tip_spread: 0.0,
            seed: 0,
            preserve_length: false,
            weight: Vec::new(),
        }
    }
}

/// Pulls each strand toward its clump centre `centres.strand(guide[i])`,
/// point by point at the same arc fraction (as Blender's Clump Hair Curves,
/// measured: a strand of another length takes the centre's length where
/// the pull is full).
pub fn clump(c: &mut Curves, centres: &Curves, guide: &[u32], o: &ClumpOptions) -> Result<(), StrandsError> {
    check_weights(c, &o.weight)?;
    check_shape(o.shape)?;
    if guide.len() != c.len() {
        return Err(StrandsError::Invalid("clump needs one centre index per strand".into()));
    }
    if guide.iter().any(|&g| g as usize >= centres.len()) {
        return Err(StrandsError::Invalid("a centre index is out of range".into()));
    }
    if !(0.0..=1.0).contains(&o.factor) {
        return Err(StrandsError::Invalid("factor must be in 0..=1".into()));
    }
    let spread = finite("tip_spread", o.tip_spread)?.max(0.0);
    let lut = ShapeLut::with(|t| clump_profile(t, o.shape));
    each_strand_with(c, |sc: &mut (Vec<f32>, Vec<f32>), i, p| {
        let f = o.factor * wt(&o.weight, i);
        if f == 0.0 {
            return;
        }
        let g = centres.strand(guide[i] as usize);
        let (tp, lens) = (&mut sc.0, &mut sc.1);
        params_into(p, tp, lens);
        let off = if spread > 0.0 {
            let gd = normalize(sub(g[g.len() - 1], g[g.len() - 2]));
            let r: Vec3 = [
                rand01(o.seed, i as u64, 21) * 2.0 - 1.0,
                rand01(o.seed, i as u64, 22) * 2.0 - 1.0,
                rand01(o.seed, i as u64, 23) * 2.0 - 1.0,
            ];
            let perp = sub(r, scale(gd, dot(r, gd)));
            scale(normalize(perp), spread * rand01(o.seed, i as u64, 24))
        } else {
            [0.0; 3]
        };
        // Walk the centre strand once (fractions only grow along p).
        let glen = polyline_length(g);
        let (mut seg, mut acc) = (0usize, 0.0f32);
        let mut seg_len = dist2(g[0], g[1]).sqrt();
        for k in 1..p.len() {
            let s = (tp[k] * glen).min(glen);
            while seg + 2 < g.len() && acc + seg_len < s {
                acc += seg_len;
                seg += 1;
                seg_len = dist2(g[seg], g[seg + 1]).sqrt();
            }
            let t = if seg_len > 0.0 { ((s - acc) / seg_len).clamp(0.0, 1.0) } else { 0.0 };
            let on = add(g[seg], scale(sub(g[seg + 1], g[seg]), t));
            let target = add(on, scale(off, tp[k]));
            let b = f * lut.at(tp[k]);
            p[k] = std::array::from_fn(|c_| p[k][c_] + (target[c_] - p[k][c_]) * b);
        }
        if o.preserve_length {
            restore_lengths(p, lens);
        }
    });
    Ok(())
}

// ---------------------------------------------------------------------------
// Frizz
// ---------------------------------------------------------------------------

/// Options of [`frizz`] (Blender's Frizz Hair Curves).
#[derive(Clone, Debug, PartialEq)]
pub struct FrizzOptions {
    /// Size of the random offsets (Blender's Distance).
    pub distance: f32,
    /// Shape profile, -1..=1 ([`shape_profile`]; Blender's default 0.5).
    pub shape: f32,
    /// Accumulate the offsets along the strand (wandering strands).
    pub cumulative: bool,
    /// Seed.
    pub seed: u32,
    /// Restore segment lengths afterwards.
    pub preserve_length: bool,
    /// Strand weights.
    pub weight: Vec<f32>,
}

impl Default for FrizzOptions {
    fn default() -> Self {
        FrizzOptions {
            distance: 0.01,
            shape: 0.5,
            cumulative: true,
            seed: 0,
            preserve_length: false,
            weight: Vec::new(),
        }
    }
}

/// Uniform in the cube [-1, 1]^3 from one hash (three 21-bit coordinates).
#[inline]
fn rand_cube(seed: u32, i: u64, stream: u32) -> Vec3 {
    let h = super::hash3(seed, i, stream);
    let u = |s: u32| ((h >> s) & 0x1F_FFFF) as f32 * (2.0 / 0x1F_FFFF as f32) - 1.0;
    [u(0), u(21), u(42)]
}

/// Random offsets along each strand, matching the statistics measured on
/// Blender 5.0.1's Frizz Hair Curves (a black box): every point's random
/// vector `r_k = 1.23 (u_k + 0.6 u_(k-1))` (u uniform in a cube; mean
/// length about 1.32, neighbour correlation about 0.44, independent per
/// strand and per point index). Not cumulative: point k moves by
/// `distance x profile(t) x r_k`. Cumulative: it moves by `profile(t_k)`
/// times the running sum of `distance / 2 x r_j` (so, as in Blender, the
/// tip wanders further on strands with more points). The root never moves.
pub fn frizz(c: &mut Curves, o: &FrizzOptions) -> Result<(), StrandsError> {
    check_weights(c, &o.weight)?;
    check_shape(o.shape)?;
    let dist = finite("distance", o.distance)?;
    let lut = ShapeLut::new(o.shape);
    each_strand_with(c, |sc: &mut (Vec<f32>, Vec<f32>), i, p| {
        let w = wt(&o.weight, i) * dist;
        if w == 0.0 {
            return;
        }
        let (tp, lens) = (&mut sc.0, &mut sc.1);
        params_into(p, tp, lens);
        let key = (i as u64) << 16;
        let mut prev = rand_cube(o.seed, key, 31);
        let mut acc = [0.0f32; 3];
        for k in 1..p.len() {
            let u = rand_cube(o.seed, key | k as u64, 31);
            let r: Vec3 = std::array::from_fn(|a| 1.229 * (u[a] + 0.6 * prev[a]));
            prev = u;
            let prof = lut.at(tp[k]);
            let off = if o.cumulative {
                acc = add(acc, scale(r, 0.5 * w));
                scale(acc, prof)
            } else {
                scale(r, w * prof)
            };
            p[k] = add(p[k], off);
        }
        if o.preserve_length {
            restore_lengths(p, lens);
        }
    });
    Ok(())
}

// ---------------------------------------------------------------------------
// Curl
// ---------------------------------------------------------------------------

/// Radius ramp of the curl start region, measured on Blender 5.0.1's Curl
/// Hair Curves (radius over the full radius at fractions 0, 0.05 .. 1 of
/// the start region).
const CURL_RAMP: [f32; 21] = [
    0.0, 0.0341, 0.0926, 0.1633, 0.2408, 0.3219, 0.4039, 0.4850, 0.5635, 0.6379, 0.7072, 0.7702, 0.8262,
    0.8746, 0.9149, 0.9468, 0.9706, 0.9866, 0.9957, 0.9994, 1.0,
];

fn curl_ramp(x: f32) -> f32 {
    let x = x.clamp(0.0, 1.0) * 20.0;
    let i = (x as usize).min(19);
    CURL_RAMP[i] + (CURL_RAMP[i + 1] - CURL_RAMP[i]) * (x - i as f32)
}

/// Options of [`curl`] (Blender's Curl Hair Curves).
#[derive(Clone, Debug, PartialEq)]
pub struct CurlOptions {
    /// Helix radius, in units.
    pub radius: f32,
    /// Blender's Frequency: the helix turns `3 x frequency` times per unit
    /// of strand length (measured on 5.0.1).
    pub frequency: f32,
    /// Arc fraction where the curl reaches its full radius (0..=1); the
    /// radius ramps up from the root over that part.
    pub start: f32,
    /// Overall strength, 0..=1 (radius and the pull onto the guide).
    pub factor: f32,
    /// Radius multipliers at the start and the end of the strand.
    pub factor_start: f32,
    /// See `factor_start`.
    pub factor_end: f32,
    /// Points inserted in every segment before curling (Blender's
    /// Subdivision, default 1).
    pub subdivision: u32,
    /// Random phase per guide, as a fraction of a turn (0..=1).
    pub random_offset: f32,
    /// Seed.
    pub seed: u32,
    /// Strand weights.
    pub weight: Vec<f32>,
}

impl Default for CurlOptions {
    fn default() -> Self {
        CurlOptions {
            radius: 0.1,
            frequency: 1.0,
            start: 0.1,
            factor: 1.0,
            factor_start: 1.0,
            factor_end: 1.0,
            subdivision: 1,
            random_offset: 0.25,
            seed: 0,
            weight: Vec::new(),
        }
    }
}

/// `c` with `n` points inserted evenly in every segment (attributes kept).
pub fn subdivide(c: &Curves, n: u32) -> Curves {
    if n == 0 {
        return c.clone();
    }
    let mut out = c.clone();
    out.positions.clear();
    out.offsets.clear();
    out.offsets.push(0);
    for i in 0..c.len() {
        let p = c.strand(i);
        for w in p.windows(2) {
            for k in 0..=n {
                let t = k as f32 / (n + 1) as f32;
                out.positions.push(std::array::from_fn(|a| w[0][a] + (w[1][a] - w[0][a]) * t));
            }
        }
        out.positions.push(p[p.len() - 1]);
        out.offsets.push(out.positions.len() as u32);
    }
    out
}

/// Coils strands as Blender's Curl Hair Curves does (measured on 5.0.1, a
/// black box): strands are subdivided, then every strand becomes a helix
/// of `radius` around its guide's line (`guides[guide_of[i]]`), sampled
/// at the strand's own arc length (clamped to the guide's length), with a
/// random phase per strand (`random_offset` of a turn); over the start
/// region it moves from its own line onto the guide's and the radius ramps
/// up. A strand that is its own guide coils around its own line. Returns
/// the curled set (more points when `subdivision > 0`).
pub fn curl(c: &Curves, guide_of: &[u32], guides: &[u32], o: &CurlOptions) -> Result<Curves, StrandsError> {
    check_weights(c, &o.weight)?;
    let radius = finite("radius", o.radius)?;
    let freq = finite("frequency", o.frequency)?;
    for (n, v) in [("start", o.start), ("factor", o.factor), ("random_offset", o.random_offset)] {
        if !(0.0..=1.0).contains(&v) {
            return Err(StrandsError::Invalid(format!("{n} must be in 0..=1, got {v}")));
        }
    }
    finite("factor_start", o.factor_start)?;
    finite("factor_end", o.factor_end)?;
    if freq.abs() > 1e6 || radius < 0.0 {
        return Err(StrandsError::Invalid("frequency must be within ±1e6 and radius >= 0".into()));
    }
    if o.subdivision > 64 {
        return Err(StrandsError::Invalid("subdivision must be in 0..=64".into()));
    }
    if guide_of.len() != c.len() || guide_of.iter().any(|&g| g as usize >= guides.len()) || guides.iter().any(|&g| g as usize >= c.len()) {
        return Err(StrandsError::Invalid("curl needs a guide per strand".into()));
    }
    let src = subdivide(c, o.subdivision);
    // Per guide: its (subdivided) line, arc length at every point and a
    // rotation-minimising frame (normal, binormal) at every point.
    struct GuideLine {
        pts: Vec<Point3>,
        arc: Vec<f32>,
        nrm: Vec<Vec3>,
        bin: Vec<Vec3>,
    }
    let lines: Vec<GuideLine> = crate::ops::util::collect(guides.len(), |gi| {
        let g = src.strand(guides[gi] as usize);
        let n = g.len();
        let mut arc = Vec::with_capacity(n);
        let mut nrm = Vec::with_capacity(n);
        let mut bin = Vec::with_capacity(n);
        let t0 = normalize(sub(g[1], g[0]));
        let pick = if t0[0].abs() < 0.9 { [1.0, 0.0, 0.0] } else { [0.0, 1.0, 0.0] };
        let mut nv = normalize(cross(t0, pick));
        let mut tan = t0;
        let mut s = 0.0f32;
        for k in 0..n {
            if k > 0 {
                s += dist2(g[k - 1], g[k]).sqrt();
                let tk = normalize(sub(g[k], g[k - 1]));
                if tk != [0.0; 3] {
                    nv = normalize(super::rotate_between(tan, tk, nv));
                    tan = tk;
                }
            }
            arc.push(s);
            nrm.push(nv);
            bin.push(cross(tan, nv));
        }
        GuideLine { pts: g.to_vec(), arc, nrm, bin }
    });
    let rate = -6.0 * std::f32::consts::PI * freq;
    let start = o.start;
    let mut out = src;
    // Every strand coils around its guide's line, sampled at the strand's
    // own arc length (clamped to the guide's length, as measured), with
    // its own random phase; it moves onto that line over the start region.
    each_strand_with(&mut out, |sc: &mut (Vec<f32>, Vec<f32>), i, p| {
        let w = wt(&o.weight, i);
        if w == 0.0 {
            return;
        }
        let gl = &lines[guide_of[i] as usize];
        let (tp, lens) = (&mut sc.0, &mut sc.1);
        let total = params_into(p, tp, lens);
        let glen = *gl.arc.last().unwrap_or(&0.0);
        let phase = std::f32::consts::TAU * o.random_offset * (rand01(o.seed, i as u64, 41) - 0.5);
        let mut seg = 0usize;
        let mut s = 0.0f32;
        for k in 1..p.len() {
            s += lens[k - 1];
            let sg = s.min(glen);
            while seg + 2 < gl.pts.len() && gl.arc[seg + 1] < sg {
                seg += 1;
            }
            let (a0, a1) = (gl.arc[seg], gl.arc[seg + 1]);
            let f = if a1 > a0 { ((sg - a0) / (a1 - a0)).clamp(0.0, 1.0) } else { 0.0 };
            let axis: Point3 = std::array::from_fn(|c| gl.pts[seg][c] + (gl.pts[seg + 1][c] - gl.pts[seg][c]) * f);
            let nv = normalize(std::array::from_fn(|c| gl.nrm[seg][c] + (gl.nrm[seg + 1][c] - gl.nrm[seg][c]) * f));
            let bv = normalize(std::array::from_fn(|c| gl.bin[seg][c] + (gl.bin[seg + 1][c] - gl.bin[seg][c]) * f));
            let t = if total > 0.0 { tp[k] } else { 1.0 };
            let ramp = if start > 0.0 { curl_ramp(t / start) } else { 1.0 };
            let r = radius * o.factor * ramp * (o.factor_start + (o.factor_end - o.factor_start) * t);
            let ang = phase + rate * sg;
            let (sn, cs) = (libm::sinf(ang), libm::cosf(ang));
            let blend = w * o.factor * ramp;
            let q = p[k];
            p[k] = std::array::from_fn(|c| q[c] + (axis[c] - q[c]) * blend + w * r * (cs * nv[c] + sn * bv[c]));
        }
    });
    Ok(out)
}

// ---------------------------------------------------------------------------
// Comb
// ---------------------------------------------------------------------------

/// Options of [`comb`]: lay strands along a direction (one for all, or one
/// per strand: a direction field sampled at the roots).
#[derive(Clone, Debug, PartialEq)]
pub struct CombOptions {
    /// Direction per strand (one entry: the same for all).
    pub direction: Vec<Vec3>,
    /// Surface normal at each strand's root (empty: the first segment's
    /// direction stands in for it).
    pub normal: Vec<Vec3>,
    /// How far each segment turns toward the combed direction, 0..=1.
    pub amount: f32,
    /// Lift kept off the surface, 0..=1: the combed direction is the
    /// direction projected onto the surface plus `lift` x the normal.
    pub lift: f32,
    /// Profile along the strand (as [`StraightenOptions::shape`]; 0 is even).
    pub shape: f32,
    /// Strand weights.
    pub weight: Vec<f32>,
}

impl Default for CombOptions {
    fn default() -> Self {
        CombOptions {
            direction: vec![[0.0, -1.0, 0.0]],
            normal: Vec::new(),
            amount: 1.0,
            lift: 0.2,
            shape: 0.0,
            weight: Vec::new(),
        }
    }
}

/// Turns each strand's segments toward the combed direction (projected on
/// the surface plane at the root, lifted by `lift`), keeping every segment
/// length: combing never changes length.
pub fn comb(c: &mut Curves, o: &CombOptions) -> Result<(), StrandsError> {
    check_weights(c, &o.weight)?;
    let n = c.len();
    if o.direction.is_empty() || (o.direction.len() != 1 && o.direction.len() != n) {
        return Err(StrandsError::Invalid("direction: one vector, or one per strand".into()));
    }
    if !o.normal.is_empty() && o.normal.len() != n {
        return Err(StrandsError::Invalid("normal: empty or one per strand".into()));
    }
    if !(0.0..=1.0).contains(&o.amount) || !(0.0..=1.0).contains(&o.lift) || !(-1.0..=1.0).contains(&o.shape) {
        return Err(StrandsError::Invalid("amount and lift must be in 0..=1, shape in -1..=1".into()));
    }
    if o.direction.iter().flatten().any(|x| !x.is_finite()) {
        return Err(StrandsError::Invalid("direction must be finite".into()));
    }
    each_strand(c, |i, p| {
        let a = o.amount * wt(&o.weight, i);
        if a == 0.0 {
            return;
        }
        let lens = seg_lengths(p);
        let nrm = o
            .normal
            .get(i)
            .copied()
            .map(normalize)
            .filter(|v| *v != [0.0; 3])
            .unwrap_or_else(|| normalize(sub(p[1], p[0])));
        let d = o.direction[if o.direction.len() == 1 { 0 } else { i }];
        let tang = sub(d, scale(nrm, dot(d, nrm)));
        let want = normalize(add(normalize(tang), scale(nrm, o.lift)));
        if want == [0.0; 3] || normalize(tang) == [0.0; 3] {
            return;
        }
        let tp = arc_params(p);
        let mut prev = p[0];
        let src: Vec<Point3> = p.to_vec();
        for k in 1..p.len() {
            let sd = normalize(sub(src[k], src[k - 1]));
            let b = a * shape_profile(tp[k], o.shape);
            let dir = normalize(add(scale(sd, 1.0 - b), scale(want, b)));
            let dir = if dir == [0.0; 3] { want } else { dir };
            prev = add(prev, scale(dir, lens[k - 1]));
            p[k] = prev;
        }
    });
    Ok(())
}

/// Per-strand values from a seeded variation: `base + spread x (r - 0.5) x 2`
/// clamped to 0..=1 (used for melanin variation).
pub fn vary(n: usize, base: f32, spread: f32, seed: u32, stream: u32) -> Vec<f32> {
    (0..n)
        .map(|i| (base + spread * (rand01(seed, i as u64, stream) * 2.0 - 1.0)).clamp(0.0, 1.0))
        .collect()
}
