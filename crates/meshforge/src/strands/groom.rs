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

/// Options of [`straighten`] (Blender's Straighten Hair Curves).
#[derive(Clone, Debug, PartialEq)]
pub struct StraightenOptions {
    /// 0 keeps the shape, 1 makes every strand a straight line from its
    /// root toward its tip.
    pub amount: f32,
    /// Profile along the strand: the blend at arc fraction `t` is
    /// `amount x t^(2^-shape)`; 0 is even, > 0 straightens more near the
    /// root, < 0 more near the tip (-5..=5).
    pub shape: f32,
    /// Restore segment lengths afterwards (default true).
    pub preserve_length: bool,
    /// Strand weights.
    pub weight: Vec<f32>,
}

impl Default for StraightenOptions {
    fn default() -> Self {
        StraightenOptions {
            amount: 1.0,
            shape: 0.0,
            preserve_length: true,
            weight: Vec::new(),
        }
    }
}

/// Blend profile `t^(2^-shape)` (1 everywhere for shape 0).
fn profile(t: f32, shape: f32) -> f32 {
    if shape == 0.0 {
        return 1.0;
    }
    profile_exp(t, libm::exp2f(-shape))
}

/// `t^e` sampled at 1025 points of 0..=1 (`e` = `2^-shape`), read with
/// linear interpolation: the profile of every point without a `powf`.
struct ProfileLut(Vec<f32>);

impl ProfileLut {
    const N: usize = 1024;
    fn new(e: f32) -> ProfileLut {
        ProfileLut((0..=Self::N).map(|k| profile_exp(k as f32 / Self::N as f32, e)).collect())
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

/// `t^e` for `t` in 0..=1 (`e` = `2^-shape`, computed once per op).
#[inline]
fn profile_exp(t: f32, e: f32) -> f32 {
    if e == 1.0 {
        return t.clamp(0.0, 1.0);
    }
    libm::powf(t.clamp(0.0, 1.0), e)
}

/// Straightens strands toward the line from the root in the root-to-tip
/// direction (each point toward the root plus that direction times its
/// arc length).
pub fn straighten(c: &mut Curves, o: &StraightenOptions) -> Result<(), StrandsError> {
    check_weights(c, &o.weight)?;
    if !(0.0..=1.0).contains(&o.amount) || !(-5.0..=5.0).contains(&o.shape) {
        return Err(StrandsError::Invalid("amount must be in 0..=1, shape in -5..=5".into()));
    }
    each_strand(c, |i, p| {
        let a = o.amount * wt(&o.weight, i);
        let n = p.len();
        let d = normalize(sub(p[n - 1], p[0]));
        if a == 0.0 || d == [0.0; 3] {
            return;
        }
        let lens = seg_lengths(p);
        let tp = arc_params(p);
        let total: f32 = lens.iter().sum();
        let root = p[0];
        for k in 1..n {
            let line = add(root, scale(d, tp[k] * total));
            let b = a * if o.shape == 0.0 { 1.0 } else { profile(tp[k], o.shape) };
            p[k] = std::array::from_fn(|c_| p[k][c_] + (line[c_] - p[k][c_]) * b);
        }
        if o.preserve_length {
            restore_lengths(p, &lens);
        }
    });
    Ok(())
}

// ---------------------------------------------------------------------------
// Clump
// ---------------------------------------------------------------------------

/// Options of [`clump`] (Blender's Clump Hair Curves).
#[derive(Clone, Debug, PartialEq)]
pub struct ClumpOptions {
    /// How far strands pull onto their clump centre at the tip, 0..=1.
    pub factor: f32,
    /// Profile: the pull at arc fraction `t` is `factor x t^(2^-shape)`
    /// (-5..=5; 0.5 by default: strands meet near the tip).
    pub shape: f32,
    /// Spread kept at the tip, in units: tips stay up to this far from the
    /// centre (each strand its own seeded direction).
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

/// Pulls each strand toward its clump centre: the centre strand
/// `centres.strand(guide[i])`, resampled to the strand's arc length (so a
/// short child follows the first part of a long guide). `guide[i]` is the
/// centre index of strand `i` (e.g. [`Curves::guide_index`] of children).
pub fn clump(c: &mut Curves, centres: &Curves, guide: &[u32], o: &ClumpOptions) -> Result<(), StrandsError> {
    check_weights(c, &o.weight)?;
    if guide.len() != c.len() {
        return Err(StrandsError::Invalid("clump needs one centre index per strand".into()));
    }
    if guide.iter().any(|&g| g as usize >= centres.len()) {
        return Err(StrandsError::Invalid("a centre index is out of range".into()));
    }
    if !(0.0..=1.0).contains(&o.factor) || !(-5.0..=5.0).contains(&o.shape) {
        return Err(StrandsError::Invalid("factor must be in 0..=1, shape in -5..=5".into()));
    }
    let spread = finite("tip_spread", o.tip_spread)?.max(0.0);
    let lut = ProfileLut::new(libm::exp2f(-o.shape));
    each_strand_with(c, |sc: &mut (Vec<f32>, Vec<f32>), i, p| {
        let f = o.factor * wt(&o.weight, i);
        if f == 0.0 {
            return;
        }
        let g = centres.strand(guide[i] as usize);
        let (tp, lens) = (&mut sc.0, &mut sc.1);
        let total = params_into(p, tp, lens);
        // Seeded spread direction perpendicular to the guide's tip segment.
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
        // Walk the centre strand once (arc lengths only grow along p).
        let glen = polyline_length(g);
        let (mut seg, mut acc) = (0usize, 0.0f32);
        let mut seg_len = dist2(g[0], g[1]).sqrt();
        for k in 1..p.len() {
            let s = (tp[k] * total).min(glen);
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

/// Clump centres picked from the strands themselves (Blender's guide map
/// by distance): the roots are binned into cubes of side `distance`, and in
/// each occupied cube the strand with the smallest seeded hash becomes a
/// centre (so about one centre per `distance`); every strand then follows
/// the centre with the nearest root. Returns the centre strand indices
/// (in cube order) and, per strand, its index into them. Parallel and
/// deterministic (a total order on cube, hash and index).
pub fn clump_centres(c: &Curves, distance: f32, seed: u32) -> Result<(Vec<u32>, Vec<u32>), StrandsError> {
    if !(distance.is_finite() && distance > 0.0) {
        return Err(StrandsError::Invalid(format!("guide distance must be > 0, got {distance}")));
    }
    let n = c.len();
    let roots: Vec<Point3> = (0..n).map(|i| c.strand(i)[0]).collect();
    let mut keyed: Vec<([i64; 3], u64, u32)> = crate::ops::util::collect(n, |i| {
        (
            roots[i].map(|x| (x / distance).floor() as i64),
            super::hash3(seed, i as u64, 61),
            i as u32,
        )
    });
    #[cfg(feature = "rayon")]
    {
        use rayon::prelude::*;
        keyed.par_sort_unstable();
    }
    #[cfg(not(feature = "rayon"))]
    keyed.sort_unstable();
    let mut centres = Vec::new();
    for (k, e) in keyed.iter().enumerate() {
        if k == 0 || keyed[k - 1].0 != e.0 {
            centres.push(e.2);
        }
    }
    let croots: Vec<Point3> = centres.iter().map(|&i| roots[i as usize]).collect();
    Ok((centres, super::nearest_indices(&croots, &roots)))
}

// ---------------------------------------------------------------------------
// Frizz / curl
// ---------------------------------------------------------------------------

/// Options of [`frizz`] (Blender's Frizz Hair Curves).
#[derive(Clone, Debug, PartialEq)]
pub struct FrizzOptions {
    /// Largest offset at the tip, in units (each point's random offset is
    /// uniform in a ball of this radius times the profile).
    pub distance: f32,
    /// Profile along the strand (as [`StraightenOptions::shape`]; default
    /// 0.5: mostly near the tip).
    pub shape: f32,
    /// Accumulate the offsets along the strand (a wandering strand)
    /// instead of displacing each point on its own.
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

/// A seeded random point uniform in the unit ball (rejection from the cube;
/// one hash per try gives three 21-bit coordinates).
fn rand_in_ball(seed: u32, i: u64, stream: u32) -> Vec3 {
    for t in 0..16u32 {
        let h = super::hash3(seed, i, stream + 100 * t);
        let u = |s: u32| ((h >> s) & 0x1F_FFFF) as f32 * (2.0 / 0x1F_FFFF as f32) - 1.0;
        let v = [u(0), u(21), u(42)];
        if dot(v, v) <= 1.0 {
            return v;
        }
    }
    [0.0; 3]
}

/// Random per-point offsets growing toward the tip.
pub fn frizz(c: &mut Curves, o: &FrizzOptions) -> Result<(), StrandsError> {
    check_weights(c, &o.weight)?;
    let dist = finite("distance", o.distance)?;
    if !(-5.0..=5.0).contains(&o.shape) {
        return Err(StrandsError::Invalid("shape must be in -5..=5".into()));
    }
    let lut = ProfileLut::new(libm::exp2f(-o.shape));
    each_strand_with(c, |sc: &mut (Vec<f32>, Vec<f32>), i, p| {
        let w = wt(&o.weight, i) * dist;
        if w == 0.0 {
            return;
        }
        let (tp, lens) = (&mut sc.0, &mut sc.1);
        params_into(p, tp, lens);
        let n = p.len();
        let key = (i as u64) << 12;
        let mut acc = [0.0f32; 3];
        for k in 1..n {
            let r = rand_in_ball(o.seed, key | k as u64, 31);
            let amt = w * lut.at(tp[k]);
            let off = if o.cumulative {
                // Scaled so the expected tip offset is about `distance`.
                acc = add(acc, scale(r, 1.0 / ((n - 1) as f32).sqrt()));
                scale(acc, amt)
            } else {
                scale(r, amt)
            };
            p[k] = add(p[k], off);
        }
        if o.preserve_length {
            restore_lengths(p, lens);
        }
    });
    Ok(())
}

/// Options of [`curl`] (Blender's Curl Hair Curves).
#[derive(Clone, Debug, PartialEq)]
pub struct CurlOptions {
    /// Helix radius, in units.
    pub radius: f32,
    /// Turns per unit of strand length.
    pub frequency: f32,
    /// Arc fraction where the curl starts (0..=1); it fades in over the next
    /// tenth of the strand.
    pub start: f32,
    /// Random phase per strand, 0..=1 of a turn.
    pub random_phase: f32,
    /// Seed of the phase.
    pub seed: u32,
    /// Restore segment lengths afterwards.
    pub preserve_length: bool,
    /// Strand weights.
    pub weight: Vec<f32>,
}

impl Default for CurlOptions {
    fn default() -> Self {
        CurlOptions {
            radius: 0.01,
            frequency: 20.0,
            start: 0.1,
            random_phase: 1.0,
            seed: 0,
            preserve_length: false,
            weight: Vec::new(),
        }
    }
}

/// Coils strands around their own centre line (a helix around the
/// root-to-tip direction, frame from rotation-minimising transport along
/// the strand).
pub fn curl(c: &mut Curves, o: &CurlOptions) -> Result<(), StrandsError> {
    check_weights(c, &o.weight)?;
    let radius = finite("radius", o.radius)?;
    let freq = finite("frequency", o.frequency)?;
    if !(0.0..=1.0).contains(&o.start) || !(0.0..=1.0).contains(&o.random_phase) {
        return Err(StrandsError::Invalid("start and random_phase must be in 0..=1".into()));
    }
    if freq.abs() > 1e6 {
        return Err(StrandsError::Invalid("frequency must be within ±1e6".into()));
    }
    each_strand(c, |i, p| {
        let w = wt(&o.weight, i);
        if w == 0.0 || radius == 0.0 {
            return;
        }
        let n = p.len();
        let lens = seg_lengths(p);
        let tp = arc_params(p);
        let total: f32 = lens.iter().sum();
        let src: Vec<Point3> = p.to_vec();
        // Initial normal: perpendicular to the first segment.
        let t0 = normalize(sub(src[1], src[0]));
        let pick = if t0[0].abs() < 0.9 { [1.0, 0.0, 0.0] } else { [0.0, 1.0, 0.0] };
        let mut nrm = normalize(cross(t0, pick));
        let mut tan = t0;
        let phase0 = o.random_phase * rand01(o.seed, i as u64, 41) * std::f32::consts::TAU;
        for k in 1..n {
            let tk = normalize(sub(src[k], src[k - 1]));
            if tk != [0.0; 3] {
                nrm = normalize(super::rotate_between(tan, tk, nrm));
                tan = tk;
            }
            let bin = cross(tan, nrm);
            let fade = ((tp[k] - o.start) / 0.1).clamp(0.0, 1.0);
            if fade == 0.0 {
                continue;
            }
            let ang = phase0 + std::f32::consts::TAU * freq * (tp[k] - o.start).max(0.0) * total;
            let (s, co) = (libm::sinf(ang), libm::cosf(ang));
            let r = radius * w * fade;
            p[k] = add(src[k], add(scale(nrm, r * co), scale(bin, r * s)));
        }
        if o.preserve_length {
            restore_lengths(p, &lens);
        }
    });
    Ok(())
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
    if !(0.0..=1.0).contains(&o.amount) || !(0.0..=1.0).contains(&o.lift) || !(-5.0..=5.0).contains(&o.shape) {
        return Err(StrandsError::Invalid("amount and lift must be in 0..=1, shape in -5..=5".into()));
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
            let b = a * profile(tp[k], o.shape);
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
