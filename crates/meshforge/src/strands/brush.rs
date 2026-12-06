//! Brush strokes on hair: the agent-friendly counterpart of Blender's
//! curves sculpt mode (Add, Delete, Density, Comb, Grow/Shrink, Cut, Pinch,
//! Puff, Smooth), driven by a polyline of surface points instead of a mouse.
//!
//! A [`Stroke`] is a polyline (positions on or near the surface) with a
//! radius and a falloff. Each strand's strength is the falloff of the
//! distance from its root to the polyline, times the stroke strength; the
//! comb direction is the polyline's direction at the nearest point. Brushes
//! run headless and deterministic: the same stroke on the same strands
//! gives the same result, whatever the thread count.

use super::groom::{self, CombOptions, SmoothOptions, TrimOptions};
use super::{dist2, Curves, DistributeOptions, InterpolateOptions, StrandsError, Surface};
use crate::math::{add, dot, normalize, scale, sub, Point3, Vec3};

/// How strength falls off from the stroke's centre line to its radius.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Falloff {
    /// `1 - 3t^2 + 2t^3` (default).
    #[default]
    Smooth,
    /// `1 - t`.
    Linear,
    /// 1 inside the radius.
    Constant,
}

impl Falloff {
    fn at(self, t: f32) -> f32 {
        if t >= 1.0 {
            return 0.0;
        }
        let t = t.max(0.0);
        match self {
            Falloff::Smooth => 1.0 - t * t * (3.0 - 2.0 * t),
            Falloff::Linear => 1.0 - t,
            Falloff::Constant => 1.0,
        }
    }
}

/// A brush stroke.
#[derive(Clone, Debug, PartialEq)]
pub struct Stroke {
    /// The stroke's centre line (1+ points; one point is a dab).
    pub points: Vec<Point3>,
    /// Brush radius around the line.
    pub radius: f32,
    /// Falloff from the line to the radius.
    pub falloff: Falloff,
    /// Overall strength, 0..=1.
    pub strength: f32,
}

impl Stroke {
    /// Checks the stroke.
    pub fn validate(&self) -> Result<(), StrandsError> {
        if self.points.is_empty() {
            return Err(StrandsError::Invalid("a stroke needs at least one point".into()));
        }
        if self.points.iter().flatten().any(|x| !x.is_finite()) {
            return Err(StrandsError::Invalid("stroke points must be finite".into()));
        }
        if !(self.radius.is_finite() && self.radius > 0.0) {
            return Err(StrandsError::Invalid(format!("radius must be > 0, got {}", self.radius)));
        }
        if !(0.0..=1.0).contains(&self.strength) {
            return Err(StrandsError::Invalid(format!("strength must be in 0..=1, got {}", self.strength)));
        }
        Ok(())
    }

    /// Distance from `p` to the line and the line's unit direction there
    /// (zero for a dab).
    pub fn nearest(&self, p: Point3) -> (f32, Vec3) {
        let pts = &self.points;
        if pts.len() == 1 {
            return (dist2(p, pts[0]).sqrt(), [0.0; 3]);
        }
        let mut best = (f32::INFINITY, [0.0f32; 3]);
        for w in pts.windows(2) {
            let d = sub(w[1], w[0]);
            let l2 = dot(d, d);
            let t = if l2 > 0.0 { (dot(sub(p, w[0]), d) / l2).clamp(0.0, 1.0) } else { 0.0 };
            let q = add(w[0], scale(d, t));
            let dd = dist2(p, q);
            if dd < best.0 {
                best = (dd, normalize(d));
            }
        }
        (best.0.sqrt(), best.1)
    }

    /// Strength at point `p`.
    pub fn weight(&self, p: Point3) -> f32 {
        self.strength * self.falloff.at(self.nearest(p).0 / self.radius)
    }
}

/// What a brush does.
#[derive(Clone, Debug, PartialEq)]
pub enum Brush {
    /// Lays strands along the stroke direction (lengths kept).
    Comb {
        /// Lift off the surface, 0..=1.
        lift: f32,
    },
    /// Scales lengths by `1 + (factor - 1) x weight` (grow > 1, shrink < 1).
    GrowShrink {
        /// Length factor at full strength.
        factor: f32,
    },
    /// Cuts strands to at most `length` where the weight is above one half
    /// (a hard cut, like scissors through the brush).
    Cut {
        /// Length left.
        length: f32,
    },
    /// Pulls strand tips toward the stroke's centre line.
    Pinch,
    /// Raises strands toward the surface normal at their root (lengths kept).
    Puff,
    /// Smooths strands (lengths kept).
    Smooth {
        /// Passes at full strength.
        iterations: u32,
    },
    /// Removes strands whose weight is above one half.
    Delete,
    /// Adds about `count` strands under the stroke (roots spread by the
    /// falloff), shaped from their nearest existing strands, or straight
    /// along the normal with `length` when there are none.
    Add {
        /// Strands to add.
        count: u32,
        /// Length of new strands when there is nothing to copy.
        length: f32,
        /// Points per new strand when there is nothing to copy.
        points: u32,
        /// Seed.
        seed: u32,
    },
    /// Thins or fills under the stroke toward `density` roots per unit area:
    /// strands closer than the matching spacing are removed (in a seeded
    /// order), then strands are added where the area is sparser.
    Density {
        /// Target roots per unit area.
        density: f32,
        /// Seed.
        seed: u32,
    },
}

/// What a stroke changed.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct StrokeReport {
    /// Strands the brush touched (weight > 0).
    pub touched: usize,
    /// Strands added.
    pub added: usize,
    /// Strands removed.
    pub removed: usize,
}

/// Keeps the strands where `keep[i]`, with their attributes.
pub(crate) fn retain(c: &mut Curves, keep: &[bool]) {
    let mut out = Curves::new();
    for (i, &k) in keep.iter().enumerate() {
        if k {
            out.positions.extend_from_slice(c.strand(i));
            out.offsets.push(out.positions.len() as u32);
        }
    }
    fn pick<T>(v: &mut Vec<T>, keep: &[bool]) {
        if !v.is_empty() {
            let mut j = 0;
            v.retain(|_| {
                j += 1;
                keep[j - 1]
            });
        }
    }
    pick(&mut c.roots, keep);
    pick(&mut c.guide_index, keep);
    pick(&mut c.width, keep);
    pick(&mut c.melanin, keep);
    pick(&mut c.melanin_redness, keep);
    pick(&mut c.color, keep);
    c.offsets = out.offsets;
    c.positions = out.positions;
}

/// Appends `new` (attached to the same surface) to `c`, filling per-strand
/// attributes `c` has but `new` lacks from the nearest existing strand.
fn append(c: &mut Curves, mut new: Curves, nearest: &[u32]) {
    let n0 = c.len();
    let base = c.positions.len() as u32;
    c.positions.append(&mut new.positions);
    for &o in &new.offsets[1..] {
        c.offsets.push(base + o);
    }
    let from = |i: usize| nearest.get(i).map(|&g| g as usize);
    if !c.roots.is_empty() || n0 == 0 {
        c.roots.extend(new.roots.iter().copied());
    }
    let added = new.offsets.len() - 1;
    // A field the old strands have: the new strands' own values when they
    // have them (interpolated), else their nearest old strand's. A field
    // only the new strands have: old strands get the default.
    macro_rules! fill {
        ($field:ident, $def:expr) => {
            if !c.$field.is_empty() || (!new.$field.is_empty() && n0 > 0) {
                if c.$field.is_empty() {
                    c.$field = vec![$def; n0];
                }
                for i in 0..added {
                    let v = if new.$field.len() == added {
                        new.$field[i]
                    } else {
                        match from(i) {
                            Some(g) if g < n0 => c.$field[g],
                            _ => $def,
                        }
                    };
                    c.$field.push(v);
                }
            } else if n0 == 0 {
                c.$field = std::mem::take(&mut new.$field);
            }
        };
    }
    fill!(width, super::DEFAULT_WIDTH);
    fill!(melanin, super::DEFAULT_MELANIN);
    fill!(melanin_redness, super::DEFAULT_MELANIN_REDNESS);
    fill!(color, super::melanin_rgb(super::DEFAULT_MELANIN, super::DEFAULT_MELANIN_REDNESS));
    if !c.guide_index.is_empty() {
        for i in 0..added {
            let v = from(i).filter(|&g| g < n0).map_or(0, |g| c.guide_index[g]);
            c.guide_index.push(v);
        }
    }
}

/// Applies one stroke. `surface` is the strands' surface (needed by Puff,
/// Comb's surface plane, Add and Density); `c.roots` must name its
/// triangles for those.
pub fn stroke(c: &mut Curves, surface: Option<&Surface>, s: &Stroke, brush: &Brush) -> Result<StrokeReport, StrandsError> {
    s.validate()?;
    c.validate()?;
    let n = c.len();
    let roots: Vec<Point3> = (0..n).map(|i| c.strand(i)[0]).collect();
    let near: Vec<(f32, Vec3)> = crate::ops::util::collect(n, |i| s.nearest(roots[i]));
    let w: Vec<f32> = near.iter().map(|&(d, _)| s.strength * s.falloff.at(d / s.radius)).collect();
    let mut rep = StrokeReport {
        touched: w.iter().filter(|&&x| x > 0.0).count(),
        ..Default::default()
    };
    let normals = || -> Vec<Vec3> {
        match surface {
            Some(sf) if c.roots.len() == n && c.roots.iter().all(|r| sf.root_valid(r)) => {
                c.roots.iter().map(|r| sf.normal(r)).collect()
            }
            _ => Vec::new(),
        }
    };
    match brush {
        Brush::Comb { lift } => {
            let dirs: Vec<Vec3> = near.iter().map(|x| x.1).collect();
            if dirs.iter().all(|d| *d == [0.0; 3]) {
                return Err(StrandsError::Invalid("comb needs a stroke of 2+ points (a direction)".into()));
            }
            let o = CombOptions {
                direction: dirs,
                normal: normals(),
                amount: 1.0,
                lift: *lift,
                shape: 0.0,
                weight: w,
            };
            groom::comb(c, &o)?;
        }
        Brush::GrowShrink { factor } => {
            if !(factor.is_finite() && *factor > 0.0) {
                return Err(StrandsError::Invalid(format!("factor must be > 0, got {factor}")));
            }
            groom::trim(c, &TrimOptions { factor: *factor, weight: w, ..Default::default() })?;
        }
        Brush::Cut { length } => {
            if !(length.is_finite() && *length > 0.0) {
                return Err(StrandsError::Invalid(format!("length must be > 0, got {length}")));
            }
            let hit: Vec<f32> = (0..n)
                .map(|i| if w[i] > 0.5 * s.strength.max(1e-6) && c.strand_length(i) > *length { 1.0 } else { 0.0 })
                .collect();
            groom::trim(c, &TrimOptions { length: Some(*length), weight: hit, ..Default::default() })?;
        }
        Brush::Pinch => {
            // Tips toward the centre line, more toward the tip.
            groom_each(c, &w, |_, p, wi| {
                let lens: Vec<f32> = p.windows(2).map(|q| dist2(q[0], q[1]).sqrt()).collect();
                let m = p.len();
                for k in 1..m {
                    let t = k as f32 / (m - 1) as f32;
                    let q = nearest_on(&s.points, p[k]);
                    let b = wi * t;
                    p[k] = std::array::from_fn(|a| p[k][a] + (q[a] - p[k][a]) * b * 0.5);
                }
                groom::restore_lengths(p, &lens);
            });
        }
        Brush::Puff => {
            let nrm = normals();
            groom_each(c, &w, |i, p, wi| {
                let up = nrm.get(i).copied().unwrap_or_else(|| normalize(sub(p[p.len() - 1], p[0])));
                if up == [0.0; 3] {
                    return;
                }
                let lens: Vec<f32> = p.windows(2).map(|q| dist2(q[0], q[1]).sqrt()).collect();
                let src: Vec<Point3> = p.to_vec();
                let mut prev = p[0];
                for k in 1..p.len() {
                    let d = normalize(sub(src[k], src[k - 1]));
                    let nd = normalize(add(scale(d, 1.0 - wi), scale(up, wi)));
                    prev = add(prev, scale(if nd == [0.0; 3] { up } else { nd }, lens[k - 1]));
                    p[k] = prev;
                }
            });
        }
        Brush::Smooth { iterations } => {
            if *iterations > 1000 {
                return Err(StrandsError::Invalid("iterations must be in 0..=1000".into()));
            }
            groom::smooth(c, &SmoothOptions { iterations: *iterations, strand_weight: w, ..Default::default() })?;
        }
        Brush::Delete => {
            let keep: Vec<bool> = w.iter().map(|&x| x <= 0.5 * s.strength.max(1e-6)).collect();
            rep.removed = keep.iter().filter(|k| !**k).count();
            retain(c, &keep);
        }
        Brush::Add { count, length, points, seed } => {
            rep.added = add_under(c, surface, s, *count as u64, *length, *points, *seed)?;
        }
        Brush::Density { density, seed } => {
            if !(density.is_finite() && *density > 0.0) {
                return Err(StrandsError::Invalid(format!("density must be > 0, got {density}")));
            }
            let sf = surface.ok_or_else(|| StrandsError::Invalid("density needs the surface".into()))?;
            // Thin: within the brush, drop strands closer than the target
            // spacing to an earlier kept one (seeded order).
            let spacing = (1.0 / density).sqrt() * 0.8;
            let mut order: Vec<u32> = (0..n as u32).filter(|&i| w[i as usize] > 0.0).collect();
            order.sort_by_key(|&i| (super::hash3(*seed, i as u64, 71), i));
            let mut keep = vec![true; n];
            let mut kept = 0usize;
            let cell = |p: Point3| p.map(|x| (x / spacing).floor() as i64);
            let mut grid: std::collections::HashMap<[i64; 3], Vec<Point3>, crate::hash::FxBuild> =
                Default::default();
            for &i in &order {
                let p = roots[i as usize];
                let k = cell(p);
                let mut near = false;
                'o: for dx in -1..=1 {
                    for dy in -1..=1 {
                        for dz in -1..=1 {
                            if let Some(v) = grid.get(&[k[0].wrapping_add(dx), k[1].wrapping_add(dy), k[2].wrapping_add(dz)]) {
                                if v.iter().any(|&q| dist2(p, q) < spacing * spacing) {
                                    near = true;
                                    break 'o;
                                }
                            }
                        }
                    }
                }
                if near {
                    keep[i as usize] = false;
                } else {
                    grid.entry(k).or_default().push(p);
                    kept += 1;
                }
            }
            rep.removed = keep.iter().filter(|k| !**k).count();
            retain(c, &keep);
            // Fill: add the shortfall of the brush area's target count.
            let o = DistributeOptions {
                count: None,
                density: *density,
                vertex_weight: Some(stroke_vertex_weights(sf, s)),
                ..Default::default()
            };
            let target = sf.root_count(&o)? as i64;
            let have = kept as i64;
            if target > have {
                rep.added = add_under(c, surface, s, (target - have) as u64, 0.05, 8, *seed)?;
            }
        }
    }
    c.validate()?;
    Ok(rep)
}

/// Runs `f(i, strand, weight)` on strands with weight > 0.
fn groom_each(c: &mut Curves, w: &[f32], f: impl Fn(usize, &mut [Point3], f32)) {
    for i in 0..c.len() {
        if w[i] > 0.0 {
            f(i, c.strand_mut(i), w[i]);
        }
    }
}

/// Nearest point of the polyline to `p`.
fn nearest_on(pts: &[Point3], p: Point3) -> Point3 {
    if pts.len() == 1 {
        return pts[0];
    }
    let mut best = (f32::INFINITY, pts[0]);
    for w in pts.windows(2) {
        let d = sub(w[1], w[0]);
        let l2 = dot(d, d);
        let t = if l2 > 0.0 { (dot(sub(p, w[0]), d) / l2).clamp(0.0, 1.0) } else { 0.0 };
        let q = add(w[0], scale(d, t));
        let dd = dist2(p, q);
        if dd < best.0 {
            best = (dd, q);
        }
    }
    best.1
}

/// The stroke's falloff at every surface vertex (a root-density map).
pub fn stroke_vertex_weights(sf: &Surface, s: &Stroke) -> Vec<f32> {
    crate::ops::util::collect(sf.positions.len(), |v| s.falloff.at(s.nearest(sf.positions[v]).0 / s.radius))
}

/// Adds `count` strands under the stroke.
fn add_under(
    c: &mut Curves,
    surface: Option<&Surface>,
    s: &Stroke,
    count: u64,
    length: f32,
    points: u32,
    seed: u32,
) -> Result<usize, StrandsError> {
    let sf = surface.ok_or_else(|| StrandsError::Invalid("adding strands needs the surface".into()))?;
    if count == 0 {
        return Ok(0);
    }
    if count.saturating_add(c.len() as u64).saturating_mul(points.max(c.uniform_points().unwrap_or(2)) as u64) > super::MAX_POINTS {
        return Err(StrandsError::Invalid("too many strands for one set".into()));
    }
    let dist = DistributeOptions {
        count: Some(count.min(u32::MAX as u64) as u32),
        seed: seed ^ 0x5eed,
        vertex_weight: Some(stroke_vertex_weights(sf, s)),
        ..Default::default()
    };
    let new = if c.is_empty() || c.roots.len() != c.len() {
        if !(length.is_finite() && length > 0.0) {
            return Err(StrandsError::Invalid(format!("length must be > 0, got {length}")));
        }
        super::generate(
            sf,
            &super::GenerateOptions {
                distribute: dist,
                length,
                length_random: 0.0,
                points,
                width: c.width.first().copied().unwrap_or(super::DEFAULT_WIDTH),
                length_map: Vec::new(),
            },
        )?
    } else {
        super::interpolate(
            c,
            sf,
            &InterpolateOptions {
                distribute: dist,
                guides: 3.min(c.len() as u32),
                points: c.uniform_points(),
                follow_normal: true,
                part_by_islands: true,
            },
        )?
    };
    let added = new.len();
    let nearest = if c.is_empty() {
        Vec::new()
    } else {
        let roots: Vec<Point3> = (0..c.len()).map(|i| c.strand(i)[0]).collect();
        let nroots: Vec<Point3> = (0..new.len()).map(|i| new.strand(i)[0]).collect();
        super::nearest_indices(&roots, &nroots)
    };
    append(c, new, &nearest);
    Ok(added)
}
