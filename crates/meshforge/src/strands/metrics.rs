//! Quality measures of a strand set, as the parity benchmark reports them.
//! They work on plain points and polylines, so another tool's hair (for
//! example Blender's, exported) is measured by the same code.

use super::kdtree::{KdTree, Nearest};
use super::{dist2, polyline_length, Curves};
use crate::math::{sub, Point3};

/// Root-density evenness.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct DensityStats {
    /// Roots measured.
    pub roots: usize,
    /// Coefficient of variation (std / mean) of the local density estimate
    /// `k / (pi r_k^2)` (`r_k`: distance to the k-th nearest other root).
    /// Lower is more even; uniform random (Poisson) roots give about 0.5
    /// for k = 8.
    pub density_cv: f64,
    /// Smallest distance between two roots.
    pub min_spacing: f64,
    /// Mean nearest-neighbour distance.
    pub mean_spacing: f64,
}

/// Density evenness of `roots` with the `k`-th neighbour estimate (k in
/// 1..=31). Roots near the edge of an open surface see fewer neighbours,
/// which biases their estimate low: compare sets on the same surface.
pub fn density_stats(roots: &[Point3], k: usize) -> DensityStats {
    let n = roots.len();
    let k = k.clamp(1, super::kdtree::MAX_K - 1);
    if n <= k {
        return DensityStats {
            roots: n,
            ..Default::default()
        };
    }
    let ids: Vec<u32> = (0..n as u32).collect();
    let tree = KdTree::new(roots, &ids);
    let per: Vec<(f64, f64)> = crate::ops::util::collect(n, |i| {
        let mut nb = Nearest::default();
        tree.nearest(roots[i], k + 1, &mut nb);
        // nb[0] is the root itself (distance 0) unless duplicates tie.
        let nn = nb[1].0 as f64;
        let rk2 = nb[k].0 as f64;
        let dens = if rk2 > 0.0 { k as f64 / (std::f64::consts::PI * rk2) } else { f64::INFINITY };
        (dens, nn.sqrt())
    });
    let finite: Vec<f64> = per.iter().map(|x| x.0).filter(|d| d.is_finite()).collect();
    let mean = finite.iter().sum::<f64>() / finite.len().max(1) as f64;
    let var = finite.iter().map(|d| (d - mean) * (d - mean)).sum::<f64>() / finite.len().max(1) as f64;
    DensityStats {
        roots: n,
        density_cv: if mean > 0.0 { var.sqrt() / mean } else { 0.0 },
        min_spacing: per.iter().map(|x| x.1).fold(f64::INFINITY, f64::min),
        mean_spacing: per.iter().map(|x| x.1).sum::<f64>() / n as f64,
    }
}

/// Strand length statistics.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct LengthStats {
    /// Strands.
    pub strands: usize,
    /// Shortest.
    pub min: f64,
    /// Mean.
    pub mean: f64,
    /// Longest.
    pub max: f64,
}

/// Length statistics of `c`.
pub fn length_stats(c: &Curves) -> LengthStats {
    let n = c.len();
    if n == 0 {
        return LengthStats::default();
    }
    let l: Vec<f64> = crate::ops::util::collect(n, |i| c.strand_length(i) as f64);
    LengthStats {
        strands: n,
        min: l.iter().copied().fold(f64::INFINITY, f64::min),
        mean: l.iter().sum::<f64>() / n as f64,
        max: l.iter().copied().fold(0.0, f64::max),
    }
}

/// Child-to-guide shape deviation.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct DeviationStats {
    /// Children measured.
    pub children: usize,
    /// Mean over children of the mean point distance between the child's
    /// shape and its nearest guide's shape (both as offsets from their
    /// roots, resampled to the child's point count by arc length),
    /// divided by the guide's length.
    pub mean: f64,
    /// 95th percentile of the same per-child value.
    pub p95: f64,
    /// Largest per-child value.
    pub max: f64,
}

/// Shape deviation of each child from its nearest guide (by root
/// distance). Children are matched to guides by geometry only, so any
/// tool's output can be measured.
pub fn child_guide_deviation(children: &Curves, guides: &Curves) -> DeviationStats {
    let (nc, ng) = (children.len(), guides.len());
    if nc == 0 || ng == 0 {
        return DeviationStats::default();
    }
    let groots: Vec<Point3> = (0..ng).map(|g| guides.strand(g)[0]).collect();
    let ids: Vec<u32> = (0..ng as u32).collect();
    let tree = KdTree::new(&groots, &ids);
    let mut dev: Vec<f64> = crate::ops::util::collect(nc, |i| {
        let ch = children.strand(i);
        let mut nb = Nearest::default();
        tree.nearest(ch[0], 1, &mut nb);
        let g = guides.strand(nb[0].1 as usize);
        let glen = polyline_length(g).max(1e-12) as f64;
        let m = ch.len();
        let mut go = vec![[0.0f32; 3]; m];
        super::resample_offsets(g, m, &mut go);
        let mut acc = 0.0f64;
        for (p, d) in ch.iter().zip(&go) {
            let co = sub(*p, ch[0]);
            acc += (dist2(co, *d) as f64).sqrt();
        }
        acc / m as f64 / glen
    });
    dev.sort_by(f64::total_cmp);
    DeviationStats {
        children: nc,
        mean: dev.iter().sum::<f64>() / nc as f64,
        p95: dev[((nc as f64 * 0.95) as usize).min(nc - 1)],
        max: dev[nc - 1],
    }
}

/// Largest distance from a root to the triangle it is attached to,
/// recomputed from the stored barycentric weights in `f64` (0 up to
/// rounding when the strands' first points are their roots).
pub fn root_offset_max(c: &Curves, positions: &[Point3]) -> f64 {
    (0..c.roots.len())
        .map(|i| {
            let r = &c.roots[i];
            let p = c.strand(i)[0];
            let [a, b, d] = r.verts.map(|v| positions[v as usize]);
            let q: [f64; 3] = std::array::from_fn(|k| {
                r.bary[0] as f64 * a[k] as f64 + r.bary[1] as f64 * b[k] as f64 + r.bary[2] as f64 * d[k] as f64
            });
            ((0..3).map(|k| (q[k] - p[k] as f64).powi(2)).sum::<f64>()).sqrt()
        })
        .fold(0.0, f64::max)
}
