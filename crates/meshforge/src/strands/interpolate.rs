//! Child strands interpolated from guides.

use super::kdtree::{KdTree, Nearest, MAX_K};
use super::{
    resample_offsets, rotate_between, Curves, DistributeOptions, StrandsError, Surface, MAX_POINTS,
};
use crate::math::{Point3, Vec3};

/// Options of [`interpolate`].
#[derive(Clone, Debug, PartialEq)]
pub struct InterpolateOptions {
    /// Where the child roots go (on the guides' surface).
    pub distribute: DistributeOptions,
    /// Guides blended per child (1..=31; Blender's "Interpolation Guides").
    pub guides: u32,
    /// Points per child (`None`: the guides' count when they all agree,
    /// else the largest).
    pub points: Option<u32>,
    /// Rotate each guide's shape from the normal at the guide's root to the
    /// normal at the child's root, so children on a curved surface stand
    /// the way the surface faces (Blender's "Follow Surface Normal").
    /// Guides without a surface root are never rotated.
    pub follow_normal: bool,
    /// Blend only guides rooted on the child's own mesh island when there
    /// are any (Blender's "Part by Mesh Islands").
    pub part_by_islands: bool,
}

impl Default for InterpolateOptions {
    fn default() -> Self {
        InterpolateOptions {
            distribute: DistributeOptions::default(),
            guides: 4,
            points: None,
            follow_normal: true,
            part_by_islands: true,
        }
    }
}

/// A guide prepared for blending.
struct Guide {
    root: Point3,
    /// Surface normal at the root (`None`: not attached, never rotated).
    normal: Option<Vec3>,
    shell: u32,
}

/// Root position, root normal and island of guide `g`.
fn guide_frame(guides: &Curves, surface: &Surface, g: usize) -> Guide {
    let pts = guides.strand(g);
    if let Some(r) = guides.roots.get(g).filter(|r| surface.root_valid(r)) {
        return Guide {
            root: surface.point(r),
            normal: Some(surface.normal(r)),
            shell: surface.shell(r),
        };
    }
    Guide {
        root: pts[0],
        normal: None,
        shell: u32::MAX,
    }
}

/// Makes child strands from `guides` (rooted on `surface`), like Blender's
/// "Interpolate Hair Curves".
///
/// Each child root (sampled per `o.distribute`) takes its `o.guides`
/// nearest guide roots and blends their shapes (offsets from their roots)
/// with modified Shepard weights `((R - d) / (R d))^2`, `R` the distance to
/// the next nearest guide (Franke & Nielson 1980): the weight of a guide
/// falls to zero just as it leaves the neighbour set, so a child's shape
/// changes continuously across the surface, and a child on a guide's root
/// copies that guide.
pub fn interpolate(guides: &Curves, surface: &Surface, o: &InterpolateOptions) -> Result<Curves, StrandsError> {
    guides.validate()?;
    if guides.is_empty() {
        return Err(StrandsError::Invalid("there are no guide strands".into()));
    }
    if !(1..MAX_K as u32).contains(&o.guides) {
        return Err(StrandsError::Invalid(format!(
            "guides must be in 1..={}, got {}",
            MAX_K - 1,
            o.guides
        )));
    }
    let m = match o.points {
        Some(p) => p,
        None => guides.uniform_points().unwrap_or_else(|| {
            guides.offsets.windows(2).map(|w| w[1] - w[0]).max().unwrap_or(2)
        }),
    };
    super::generate::check_points(m)?;
    let n_pred = surface.root_count(&o.distribute)?;
    if n_pred.saturating_mul(m as u64) > MAX_POINTS {
        return Err(StrandsError::Invalid(format!(
            "{n_pred} children x {m} points is more than the {MAX_POINTS} points a set may hold"
        )));
    }
    let m = m as usize;
    let ng = guides.len();
    let frames: Vec<Guide> = (0..ng).map(|g| guide_frame(guides, surface, g)).collect();
    let mut offs = vec![[0.0f32; 3]; ng * m];
    crate::ops::util::fill_chunks(&mut offs, m, |g, out| resample_offsets(guides.strand(g), m, out));

    // One tree over all guides, plus one per island when parting.
    let all_ids: Vec<u32> = (0..ng as u32).collect();
    let roots_xyz: Vec<Point3> = frames.iter().map(|f| f.root).collect();
    let global = KdTree::new(&roots_xyz, &all_ids);
    let mut island_trees: Vec<(u32, KdTree)> = Vec::new();
    if o.part_by_islands {
        let mut by: std::collections::BTreeMap<u32, Vec<u32>> = std::collections::BTreeMap::new();
        for (g, f) in frames.iter().enumerate() {
            if f.shell != u32::MAX {
                by.entry(f.shell).or_default().push(g as u32);
            }
        }
        if by.len() > 1 {
            for (s, ids) in by {
                let pts: Vec<Point3> = ids.iter().map(|&g| frames[g as usize].root).collect();
                island_trees.push((s, KdTree::new(&pts, &ids)));
            }
        }
    }

    let roots = surface.sample_roots(&o.distribute)?;
    let n = roots.len();
    let mut c = Curves::with_uniform(n, m as u32);
    let k = o.guides as usize;
    let mut nearest_guide = vec![0u32; n];
    // Per child blended attributes: width root, width tip, melanin, redness.
    let mut attrs = vec![[0.0f32; 4]; n];
    let ga: Vec<[f32; 4]> = (0..ng)
        .map(|g| {
            let w = guides.width_of(g);
            [w[0], w[1], guides.melanin_of(g), guides.melanin_redness_of(g)]
        })
        .collect();
    {
        let positions = &mut c.positions;
        let work = |i: usize, out: &mut [Point3], at: &mut [f32; 4]| -> u32 {
            let r = &roots[i];
            let p = surface.point(r);
            let nrm = surface.normal(r);
            let tree = if island_trees.is_empty() {
                &global
            } else {
                let s = surface.shell(r);
                island_trees
                    .iter()
                    .find(|(x, _)| *x == s)
                    .map_or(&global, |(_, t)| t)
            };
            let mut nb = Nearest::default();
            tree.nearest(p, k + 1, &mut nb);
            let used = nb.len().min(k);
            // Modified Shepard weights.
            let radius = if nb.len() > k {
                nb[k].0.sqrt()
            } else {
                nb[used - 1].0.sqrt() * 1.5 + 1e-12
            };
            let mut w = [0.0f32; MAX_K];
            let mut exact = None;
            for (j, &(d2, _)) in nb[..used].iter().enumerate() {
                let d = d2.sqrt();
                if d <= radius * 1e-6 {
                    exact = Some(j);
                    break;
                }
                let x = ((radius - d).max(0.0)) / (radius * d);
                w[j] = x * x;
            }
            if let Some(j) = exact {
                w = [0.0; MAX_K];
                w[j] = 1.0;
            }
            let mut sum: f32 = w[..used].iter().sum();
            if sum.is_nan() || sum <= 0.0 {
                // Every neighbour is at the cut-off distance: equal weights.
                for x in &mut w[..used] {
                    *x = 1.0;
                }
                sum = used as f32;
            }
            for q in out.iter_mut() {
                *q = [0.0; 3];
            }
            for (j, &(_, g)) in nb[..used].iter().enumerate() {
                let wj = w[j] / sum;
                if wj == 0.0 {
                    continue;
                }
                let g = g as usize;
                for (a, x) in at.iter_mut().zip(ga[g]) {
                    *a += wj * x;
                }
                let go = &offs[g * m..(g + 1) * m];
                let gn = frames[g].normal;
                for (q, &d) in out.iter_mut().zip(go) {
                    let d = match gn {
                        Some(gn) if o.follow_normal => rotate_between(gn, nrm, d),
                        _ => d,
                    };
                    for a in 0..3 {
                        q[a] += wj * d[a];
                    }
                }
            }
            for q in out.iter_mut() {
                for a in 0..3 {
                    q[a] += p[a];
                }
            }
            nb[0].1
        };
        #[cfg(feature = "rayon")]
        {
            use rayon::prelude::*;
            positions
                .par_chunks_mut(m)
                .zip(nearest_guide.par_iter_mut().zip(attrs.par_iter_mut()))
                .with_min_len((2048 / m).max(1))
                .enumerate()
                .for_each(|(i, (out, (ng, at)))| *ng = work(i, out, at));
        }
        #[cfg(not(feature = "rayon"))]
        for (i, (out, (ng, at))) in positions
            .chunks_mut(m)
            .zip(nearest_guide.iter_mut().zip(attrs.iter_mut()))
            .enumerate()
        {
            *ng = work(i, out, at);
        }
    }
    c.roots = roots;
    c.width = attrs.iter().map(|a| [a[0], a[1]]).collect();
    if !guides.melanin.is_empty() {
        c.melanin = attrs.iter().map(|a| a[2].clamp(0.0, 1.0)).collect();
    }
    if !guides.melanin_redness.is_empty() {
        c.melanin_redness = attrs.iter().map(|a| a[3].clamp(0.0, 1.0)).collect();
    }
    if !guides.color.is_empty() {
        c.color = nearest_guide.iter().map(|&g| guides.color[g as usize]).collect();
    }
    c.guide_index = nearest_guide;
    super::check_finite(&c)?;
    Ok(c)
}
