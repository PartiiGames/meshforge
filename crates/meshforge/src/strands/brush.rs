//! Brush strokes on hair: the agent-friendly counterpart of Blender's
//! curves sculpt mode (Add, Delete, Density, Comb, Snake Hook, Grow/Shrink,
//! Cut, Pinch, Puff, Smooth, Slide, Selection Paint), driven by a polyline
//! of surface points instead of a mouse.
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
    /// Drags strand points along the stroke (Blender's Snake Hook): the
    /// brush moves along the line in steps of at most a quarter radius; at
    /// each step the points within the radius move with it (by the falloff
    /// times the strength), then segment lengths are restored from the
    /// root, so the strand follows the path. Weights come from the points,
    /// not the roots; roots never move. Needs a stroke of 2+ points.
    SnakeHook,
    /// Slides strands along the surface by the stroke's displacement (last
    /// point minus first), each by its root's weight: the root moves, snaps
    /// to the closest surface point, and the strand turns with the surface
    /// normal there (shape and lengths kept). Needs the surface.
    Slide,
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
/// Comb's surface plane, Add, Density and Slide); `c.roots` must name its
/// triangles for those.
pub fn stroke(c: &mut Curves, surface: Option<&Surface>, s: &Stroke, brush: &Brush) -> Result<StrokeReport, StrandsError> {
    stroke_masked(c, surface, s, brush, &StrokeMask::default())
}

/// A selection that limits a stroke, like Blender's curve selection.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct StrokeMask {
    /// Per existing strand, 0..=1, scaling its weight (empty: all 1).
    pub strands: Vec<f32>,
    /// Faces of the surface new strands may grow on (`add`, `density`'s
    /// fill), by face slot (`None`: all).
    pub faces: Option<Vec<bool>>,
    /// Per surface vertex, 0..=1, scaling where new strands grow (`None`:
    /// all 1).
    pub vertex_weight: Option<Vec<f32>>,
    /// Density map new strands grow by (`add`, `density`'s fill): each
    /// candidate root is kept with probability equal to the map's value
    /// (`None`: all kept).
    pub texture: Option<super::RootTexture>,
}

impl StrokeMask {
    /// Where new strands grow: the stroke's falloff at every surface vertex
    /// times the mask's vertex weight, and the mask's faces.
    fn grow_options(&self, sf: &Surface, s: &Stroke) -> DistributeOptions {
        let mut w = stroke_vertex_weights(sf, s);
        if let Some(vw) = &self.vertex_weight {
            for (x, m) in w.iter_mut().zip(vw.iter().chain(std::iter::repeat(&0.0))) {
                *x *= m.clamp(0.0, 1.0);
            }
        }
        DistributeOptions {
            face_mask: self.faces.clone(),
            vertex_weight: Some(w),
            density_texture: self.texture.clone(),
            ..Default::default()
        }
    }
}

/// [`stroke`] limited by a [`StrokeMask`]: existing strands by
/// `mask.strands`, new strands (`add`, `density`'s fill) only where the
/// mask's faces and vertex weights allow.
pub fn stroke_masked(
    c: &mut Curves,
    surface: Option<&Surface>,
    s: &Stroke,
    brush: &Brush,
    sel: &StrokeMask,
) -> Result<StrokeReport, StrandsError> {
    s.validate()?;
    c.validate()?;
    let n = c.len();
    let mask = &sel.strands;
    if !mask.is_empty() && (mask.len() != n || mask.iter().any(|m| !(0.0..=1.0).contains(m))) {
        return Err(StrandsError::Invalid(format!("mask needs one weight in 0..=1 per strand ({n})")));
    }
    let mk = |i: usize| if mask.is_empty() { 1.0 } else { mask[i] };
    let roots: Vec<Point3> = (0..n).map(|i| c.strand(i)[0]).collect();
    let near: Vec<(f32, Vec3)> = crate::ops::util::collect(n, |i| s.nearest(roots[i]));
    let w: Vec<f32> = near.iter().enumerate().map(|(i, &(d, _))| s.strength * s.falloff.at(d / s.radius) * mk(i)).collect();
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
            rep.added = add_under(c, surface, s, sel, *count as u64, *length, *points, *seed)?;
        }
        Brush::SnakeHook => {
            rep.touched = snake_hook(c, s, &mk)?;
        }
        Brush::Slide => {
            let sf = surface.ok_or_else(|| StrandsError::Invalid("slide needs the surface".into()))?;
            rep.touched = slide(c, sf, s, &w)?;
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
            let pts: Vec<Point3> = order.iter().map(|&i| roots[i as usize]).collect();
            let mut keep = vec![true; n];
            let mut kept = 0usize;
            for (&i, k) in order.iter().zip(super::keep_spaced(&pts, spacing)) {
                keep[i as usize] = k;
                kept += k as usize;
            }
            rep.removed = keep.iter().filter(|k| !**k).count();
            retain(c, &keep);
            // Fill: add the shortfall of the brush area's target count.
            let o = DistributeOptions { count: None, density: *density, ..sel.grow_options(sf, s) };
            let target = sf.root_count(&o)? as i64;
            let have = kept as i64;
            if target > have {
                rep.added = add_under(c, surface, s, sel, (target - have) as u64, 0.05, 8, *seed)?;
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

/// Adds `count` strands under the stroke (where `sel` allows).
#[allow(clippy::too_many_arguments)]
fn add_under(
    c: &mut Curves,
    surface: Option<&Surface>,
    s: &Stroke,
    sel: &StrokeMask,
    count: u64,
    length: f32,
    points: u32,
    seed: u32,
) -> Result<usize, StrandsError> {
    let sf = surface.ok_or_else(|| StrandsError::Invalid("adding strands needs the surface".into()))?;
    if count == 0 {
        return Ok(0);
    }
    // New strands are generated with `points`, or interpolated from the
    // existing ones with up to their longest strand's count.
    let per_new = points.max(c.max_points()) as u64;
    if (c.num_points() as u64).saturating_add(count.saturating_mul(per_new)) > super::MAX_POINTS {
        return Err(StrandsError::Invalid("too many strands for one set".into()));
    }
    let dist = DistributeOptions {
        count: Some(count.min(u32::MAX as u64) as u32),
        seed: seed ^ 0x5eed,
        ..sel.grow_options(sf, s)
    };
    // Nothing selected under the stroke: nothing to grow.
    if sf.weighted_area(&dist)? <= 0.0 {
        return Ok(0);
    }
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
                length_texture: None,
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

/// Most brush positions of one snake-hook stroke (longer strokes take
/// longer steps).
const MAX_SNAKE_STEPS: f32 = 4096.0;

/// [`Brush::SnakeHook`]: returns the strands it moved.
fn snake_hook(c: &mut Curves, s: &Stroke, mask: &(impl Fn(usize) -> f32 + Sync)) -> Result<usize, StrandsError> {
    use std::sync::atomic::{AtomicUsize, Ordering};
    let line = &s.points;
    if line.len() < 2 {
        return Err(StrandsError::Invalid("snake_hook needs a stroke of 2+ points (a path to drag along)".into()));
    }
    let seg = |w: &[Point3]| dist2(w[0], w[1]).sqrt();
    let total: f32 = line.windows(2).map(seg).sum();
    if !(total.is_finite() && total > 0.0) {
        return Ok(0);
    }
    // Brush positions along the line, at most a quarter radius apart.
    let step = (0.25 * s.radius).max(total / MAX_SNAKE_STEPS);
    let mut pos = vec![line[0]];
    for w in line.windows(2) {
        let k = (seg(w) / step).ceil().clamp(1.0, MAX_SNAKE_STEPS) as usize;
        for j in 1..=k {
            let t = j as f32 / k as f32;
            pos.push(std::array::from_fn(|a| w[0][a] + (w[1][a] - w[0][a]) * t));
        }
    }
    // A grid of the brush positions (cells of at least the radius): a
    // strand's first touch is found from its own points' neighbouring
    // cells, so strands far from the path cost a few lookups, not a walk
    // of the whole path.
    let (mut lo, mut hi) = ([f32::INFINITY; 3], [f32::NEG_INFINITY; 3]);
    for p in &pos {
        for a in 0..3 {
            lo[a] = lo[a].min(p[a]);
            hi[a] = hi[a].max(p[a]);
        }
    }
    let extent = (0..3).map(|a| hi[a] - lo[a]).fold(0.0f32, f32::max);
    let h = s.radius.max(1e-6 * extent);
    let cell = |q: Point3| -> [i64; 3] { std::array::from_fn(|a| ((q[a] - lo[a]) / h).floor().clamp(-4e15, 4e15) as i64) };
    // Steps move the points near pos[j - 1]; index the step starts.
    let mut grid: std::collections::HashMap<[i64; 3], Vec<u32>, crate::hash::FxBuild> = Default::default();
    for (j, q) in pos[..pos.len() - 1].iter().enumerate() {
        grid.entry(cell(*q)).or_default().push(j as u32);
    }
    let r2 = s.radius * s.radius;
    let moved = AtomicUsize::new(0);
    groom::each_strand(c, |i, p| {
        let m = mask(i) * s.strength;
        if m <= 0.0 {
            return;
        }
        // The first step whose brush reaches one of the strand's points.
        let mut first = u32::MAX;
        for q in p.iter().skip(1) {
            let k = cell(*q);
            for dx in -1..=1 {
                for dy in -1..=1 {
                    for dz in -1..=1 {
                        if let Some(v) = grid.get(&[k[0] + dx, k[1] + dy, k[2] + dz]) {
                            for &j in v {
                                if j < first && dist2(*q, pos[j as usize]) < r2 {
                                    first = j;
                                }
                            }
                        }
                    }
                }
            }
        }
        if first == u32::MAX {
            return;
        }
        let lens: Vec<f32> = p.windows(2).map(|q| dist2(q[0], q[1]).sqrt()).collect();
        let bbox = |p: &[Point3]| {
            let mut b = ([f32::INFINITY; 3], [f32::NEG_INFINITY; 3]);
            for q in &p[1..] {
                for a in 0..3 {
                    b.0[a] = b.0[a].min(q[a]);
                    b.1[a] = b.1[a].max(q[a]);
                }
            }
            b
        };
        let (mut blo, mut bhi) = bbox(p);
        let mut any = false;
        for w in pos[first as usize..].windows(2) {
            // Skip steps whose brush is out of reach of the strand's box.
            let gap2: f32 = (0..3).map(|a| (blo[a] - w[0][a]).max(w[0][a] - bhi[a]).max(0.0).powi(2)).sum();
            if gap2 >= r2 {
                continue;
            }
            let d = sub(w[1], w[0]);
            let mut hit = false;
            for q in p.iter_mut().skip(1) {
                let dd = dist2(*q, w[0]);
                if dd < r2 {
                    let f = m * s.falloff.at(dd.sqrt() / s.radius);
                    *q = add(*q, scale(d, f));
                    hit = true;
                }
            }
            if hit {
                groom::restore_lengths(p, &lens);
                (blo, bhi) = bbox(p);
                any = true;
            }
        }
        if any {
            moved.fetch_add(1, Ordering::Relaxed);
        }
    });
    Ok(moved.into_inner())
}

/// Closest point of triangle `abc` to `p` and its barycentric weights
/// (the Voronoi-region walk of Ericson, Real-Time Collision Detection 5.1.5).
fn closest_on_triangle(p: Point3, a: Point3, b: Point3, c: Point3) -> (Point3, [f32; 3]) {
    let (ab, ac, ap) = (sub(b, a), sub(c, a), sub(p, a));
    let (d1, d2) = (dot(ab, ap), dot(ac, ap));
    if d1 <= 0.0 && d2 <= 0.0 {
        return (a, [1.0, 0.0, 0.0]);
    }
    let bp = sub(p, b);
    let (d3, d4) = (dot(ab, bp), dot(ac, bp));
    if d3 >= 0.0 && d4 <= d3 {
        return (b, [0.0, 1.0, 0.0]);
    }
    let vc = d1 * d4 - d3 * d2;
    if vc <= 0.0 && d1 >= 0.0 && d3 <= 0.0 {
        let v = d1 / (d1 - d3);
        return (add(a, scale(ab, v)), [1.0 - v, v, 0.0]);
    }
    let cp = sub(p, c);
    let (d5, d6) = (dot(ab, cp), dot(ac, cp));
    if d6 >= 0.0 && d5 <= d6 {
        return (c, [0.0, 0.0, 1.0]);
    }
    let vb = d5 * d2 - d1 * d6;
    if vb <= 0.0 && d2 >= 0.0 && d6 <= 0.0 {
        let w = d2 / (d2 - d6);
        return (add(a, scale(ac, w)), [1.0 - w, 0.0, w]);
    }
    let va = d3 * d6 - d5 * d4;
    if va <= 0.0 && (d4 - d3) >= 0.0 && (d5 - d6) >= 0.0 {
        let w = (d4 - d3) / ((d4 - d3) + (d5 - d6));
        return (add(b, scale(sub(c, b), w)), [0.0, 1.0 - w, w]);
    }
    let denom = va + vb + vc;
    if !(denom.is_finite() && denom > 0.0) {
        // Degenerate triangle: its nearest corner.
        let (da, db, dc) = (dist2(p, a), dist2(p, b), dist2(p, c));
        return if da <= db && da <= dc {
            (a, [1.0, 0.0, 0.0])
        } else if db <= dc {
            (b, [0.0, 1.0, 0.0])
        } else {
            (c, [0.0, 0.0, 1.0])
        };
    }
    let (v, w) = (vb / denom, vc / denom);
    (add(a, add(scale(ab, v), scale(ac, w))), [1.0 - v - w, v, w])
}

/// [`Brush::Slide`]: returns the strands it moved.
fn slide(c: &mut Curves, sf: &Surface, s: &Stroke, w: &[f32]) -> Result<usize, StrandsError> {
    use std::collections::HashMap;
    let n = c.len();
    let line = &s.points;
    if line.len() < 2 {
        return Err(StrandsError::Invalid("slide needs a stroke of 2+ points (the displacement)".into()));
    }
    if c.roots.len() != n || !c.roots.iter().all(|r| sf.root_valid(r)) {
        return Err(StrandsError::Invalid("slide needs strands attached to the surface".into()));
    }
    let delta = sub(line[line.len() - 1], line[0]);
    let dl = dot(delta, delta).sqrt();
    let movers: Vec<usize> = (0..n).filter(|&i| w[i] > 0.0).collect();
    if movers.is_empty() || !(dl.is_finite() && dl > 0.0) || sf.tris.is_empty() {
        return Ok(0);
    }
    let old: Vec<Point3> = movers.iter().map(|&i| sf.point(&c.roots[i])).collect();
    let target: Vec<Point3> = movers.iter().zip(&old).map(|(&i, &p)| add(p, scale(delta, w[i]))).collect();
    // Each target is at most dl * w from its old root, which is on the
    // surface: only triangles within dl of the targets can be closest.
    let (mut lo, mut hi) = ([f32::INFINITY; 3], [f32::NEG_INFINITY; 3]);
    for p in &target {
        for a in 0..3 {
            lo[a] = lo[a].min(p[a] - dl);
            hi[a] = hi[a].max(p[a] + dl);
        }
    }
    let tri_box = |t: usize| {
        let v = sf.tris[t].map(|k| sf.positions[k as usize]);
        let tl: [f32; 3] = std::array::from_fn(|a| v[0][a].min(v[1][a]).min(v[2][a]));
        let th: [f32; 3] = std::array::from_fn(|a| v[0][a].max(v[1][a]).max(v[2][a]));
        (tl, th)
    };
    let cand: Vec<u32> = (0..sf.tris.len())
        .filter(|&t| {
            let (tl, th) = tri_box(t);
            (0..3).all(|a| tl[a] <= hi[a] && th[a] >= lo[a])
        })
        .map(|t| t as u32)
        .collect();
    // A grid over the candidates; cells of at least a quarter of the
    // displacement and of the largest candidate, so a query and a triangle
    // each cover few cells.
    let ext = cand
        .iter()
        .map(|&t| {
            let (tl, th) = tri_box(t as usize);
            (0..3).map(|a| th[a] - tl[a]).fold(0.0f32, f32::max)
        })
        .fold(0.0f32, f32::max);
    let h = (0.25 * dl).max(0.25 * ext).max(1e-6 * (0..3).map(|a| hi[a] - lo[a]).fold(0.0f32, f32::max));
    let cell = |x: f32, a: usize| ((x - lo[a]) / h).floor() as i64;
    let mut grid: HashMap<[i64; 3], Vec<u32>, crate::hash::FxBuild> = HashMap::default();
    for &t in &cand {
        let (tl, th) = tri_box(t as usize);
        for x in cell(tl[0], 0)..=cell(th[0], 0) {
            for y in cell(tl[1], 1)..=cell(th[1], 1) {
                for z in cell(tl[2], 2)..=cell(th[2], 2) {
                    grid.entry([x, y, z]).or_default().push(t);
                }
            }
        }
    }
    let found: Vec<Option<super::SurfaceRoot>> = crate::ops::util::collect(movers.len(), |j| {
        let (p, i) = (target[j], movers[j]);
        let ub = dl * w[i] * (1.0 + 1e-4) + 1e-6 * h;
        let mut best: Option<(f32, u32, [f32; 3])> = None;
        for x in cell(p[0] - ub, 0)..=cell(p[0] + ub, 0) {
            for y in cell(p[1] - ub, 1)..=cell(p[1] + ub, 1) {
                for z in cell(p[2] - ub, 2)..=cell(p[2] + ub, 2) {
                    for &t in grid.get(&[x, y, z]).map_or(&[][..], |v| v.as_slice()) {
                        let v = sf.tris[t as usize].map(|k| sf.positions[k as usize]);
                        let (q, bary) = closest_on_triangle(p, v[0], v[1], v[2]);
                        let d = dist2(p, q);
                        if best.is_none_or(|(bd, bt, _)| d < bd || (d == bd && t < bt)) {
                            best = Some((d, t, bary));
                        }
                    }
                }
            }
        }
        best.map(|(_, t, bary)| super::SurfaceRoot {
            face: sf.tri_face[t as usize],
            verts: sf.tris[t as usize],
            bary,
        })
    });
    let mut moved = 0;
    for (j, r) in found.into_iter().enumerate() {
        let Some(r) = r else { continue };
        let i = movers[j];
        let (n0, n1) = (sf.normal(&c.roots[i]), sf.normal(&r));
        let (p0, p1) = (old[j], sf.point(&r));
        for q in c.strand_mut(i) {
            *q = add(p1, super::rotate_between(n0, n1, sub(*q, p0)));
        }
        c.roots[i] = r;
        moved += 1;
    }
    Ok(moved)
}

/// Paints a per-vertex weight map with a stroke (Blender's Selection
/// Paint, on the surface's vertices): every vertex moves toward `value`
/// by the stroke's weight at its position (`w += (value - w) x weight`).
/// `weights` has one entry per position. Returns the vertices changed.
pub fn paint_vertex_weights(positions: &[Point3], s: &Stroke, weights: &mut [f32], value: f32) -> Result<usize, StrandsError> {
    s.validate()?;
    if weights.len() != positions.len() {
        return Err(StrandsError::Invalid(format!("weights needs one entry per vertex ({})", positions.len())));
    }
    if !(0.0..=1.0).contains(&value) {
        return Err(StrandsError::Invalid(format!("value must be in 0..=1, got {value}")));
    }
    let k: Vec<f32> = crate::ops::util::collect(positions.len(), |v| s.weight(positions[v]));
    let mut changed = 0;
    for (w, k) in weights.iter_mut().zip(k) {
        if k > 0.0 {
            let nw = *w + (value - *w) * k;
            if nw != *w {
                *w = nw;
                changed += 1;
            }
        }
    }
    Ok(changed)
}
