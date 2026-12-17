//! A weak pull of a cloth towards a target surface ([`ClothTarget`], in
//! [`ClothOptions::target`](super::ClothOptions::target)): a garment
//! settles inside a fixed, approved outside shape while its own lengths,
//! bending and contacts decide how it sits, folds and creases there.
//!
//! Each substep, as a force in the prediction (before the constraint
//! passes, so they answer it within the substep, and before the contact
//! pass, so colliders keep the last word), every free vertex within
//! `max_dist` of the target surface is pulled towards its closest point there by a
//! critically damped spring along that direction: rate `r = strength ·
//! weight` (1/s), stiffness `r²` and damping `2r` per unit mass, so a
//! vertex left alone closes the gap with time constant `1 / r` and never
//! passes the surface, and under gravity alone it hangs `g / r²` short of
//! it. The spring is integrated implicitly (backward Euler on the gap and
//! the velocity towards the surface), so alone it is stable at any
//! strength; against the cloth's constraints it is stable while `strength
//! · h` (h the substep) stays under about 0.2 (a 40 cm sheet pulled onto a
//! ball held at 60 1/s and 16 substeps of 1/24 s, 0.16, and folded through
//! at 200, 0.52; at 64 substeps it held). Motion along the surface is not
//! damped, so folds still slide and form. With the pull off (strength 0) the solver is unchanged, bit
//! for bit.

use super::{ClothCollider, ClothError};
use crate::math::{add, dot, length, scale, sub, Point3};

/// A target surface for [`ClothOptions::target`](super::ClothOptions::target).
#[derive(Clone, Debug, PartialEq)]
#[non_exhaustive]
pub struct ClothTarget {
    /// The surface's vertices (m, the cloth's frame).
    pub positions: Vec<Point3>,
    /// Its triangles (indices into `positions`; either side faces out).
    pub triangles: Vec<[u32; 3]>,
    /// The pull's rate (1/s): a critically damped spring of stiffness
    /// `strength²` and damping `2 · strength` per unit mass, so a free
    /// vertex closes its gap with time constant `1 / strength` and hangs
    /// `g / strength²` short under gravity alone (9.81 / 400 = 25 mm at
    /// 20). Values in `[0, 1e4]`; 0 is off.
    pub strength: f32,
    /// Only vertices within this distance of the surface are pulled (m,
    /// `(0, 1000]`): a fold hanging further off is left to hang.
    pub max_dist: f32,
    /// Per-vertex multipliers of `strength`, indexed by vertex slot (empty,
    /// the default: 1 everywhere). Values in `[0, 1000]`.
    pub weights: Vec<f32>,
}

impl ClothTarget {
    /// A target surface pulling at `strength` (1/s) within `max_dist` (m).
    pub fn new(positions: Vec<Point3>, triangles: Vec<[u32; 3]>, strength: f32, max_dist: f32) -> ClothTarget {
        ClothTarget {
            positions,
            triangles,
            strength,
            max_dist,
            weights: Vec::new(),
        }
    }

    /// With per-vertex multipliers `weights` (by vertex slot).
    pub fn with_weights(mut self, weights: Vec<f32>) -> ClothTarget {
        self.weights = weights;
        self
    }

    pub(super) fn validate(&self) -> Result<(), ClothError> {
        let bad = |why: String| Err(ClothError::BadOption("target", why));
        if !(self.strength.is_finite() && (0.0..=1e4).contains(&self.strength)) {
            return bad(format!("strength must be in [0, 10000] (1/s), got {}", self.strength));
        }
        if !(self.max_dist.is_finite() && self.max_dist > 0.0 && self.max_dist <= 1e3) {
            return bad(format!("max_dist must be in (0, 1000] m, got {}", self.max_dist));
        }
        if self.triangles.is_empty() {
            return bad("the surface has no triangles".into());
        }
        let ok = |c: &f32| c.is_finite() && c.abs() <= crate::MAX_COORDINATE;
        if let Some(i) = self.positions.iter().position(|p| !p.iter().all(ok)) {
            return bad(format!("vertex {i} has a non-finite position or one beyond {} m", crate::MAX_COORDINATE));
        }
        let n = self.positions.len() as u32;
        if let Some(t) = self.triangles.iter().position(|t| t.iter().any(|&i| i >= n)) {
            return bad(format!("triangle {t} has a vertex index beyond the {n} positions"));
        }
        if let Some(i) = self.weights.iter().position(|w| !(w.is_finite() && (0.0..=1e3).contains(w))) {
            return bad(format!("weight {i} must be in [0, 1000], got {}", self.weights[i]));
        }
        Ok(())
    }
}

/// How far a cloth is from its target surface (see
/// [`ClothReport::target_distance`](super::ClothReport::target_distance)),
/// over its free vertices (m).
#[derive(Clone, Copy, Debug, Default, PartialEq)]
#[non_exhaustive]
pub struct TargetDistance {
    /// Mean distance to the surface.
    pub mean: f32,
    /// 95th percentile.
    pub p95: f32,
    /// Largest.
    pub max: f32,
}

/// The pull as the simulation holds it.
#[derive(Clone, Debug)]
pub(super) struct TargetPull {
    surface: ClothCollider,
    strength: f32,
    max_dist: f32,
    /// Per free vertex (in `free` order): its weight.
    weight: Vec<f32>,
    /// Per free vertex: the move this substep.
    moves: Vec<Point3>,
}

impl TargetPull {
    /// The pull of `t` on a cloth whose free vertices are `free` (`n`
    /// vertex slots). `None` when the pull is off (strength 0).
    pub(super) fn new(t: &ClothTarget, free: &[u32], n: usize) -> Result<Option<TargetPull>, ClothError> {
        t.validate()?;
        if !t.weights.is_empty() && t.weights.len() != n {
            return Err(ClothError::BadOption(
                "target",
                format!("weights has {} values; the mesh has {n} vertex slots (or leave it empty)", t.weights.len()),
            ));
        }
        if t.strength == 0.0 {
            return Ok(None);
        }
        let surface = ClothCollider::from_triangles(t.positions.clone(), t.triangles.clone())
            .ok_or_else(|| ClothError::BadOption("target", "the surface has no triangles".into()))?;
        let weight = free.iter().map(|&i| t.weights.get(i as usize).copied().unwrap_or(1.0)).collect();
        Ok(Some(TargetPull {
            surface,
            strength: t.strength,
            max_dist: t.max_dist,
            weight,
            moves: vec![[0.0; 3]; free.len()],
        }))
    }

    /// One substep of `h` seconds: moves `x` towards the surface (`prev`,
    /// the substep's start, gives the velocity the damping acts on).
    pub(super) fn pull(&mut self, x: &mut [Point3], prev: &[Point3], free: &[u32], h: f32) {
        let TargetPull { surface, strength, max_dist, weight, moves } = self;
        let (s, md) = (*strength, *max_dist);
        let xr = &*x;
        crate::ops::util::fill(moves, |k| {
            let r = s * weight[k];
            let i = free[k] as usize;
            let p = xr[i];
            let Some(hit) = surface.query(p, md).filter(|_| r > 0.0) else {
                return [0.0; 3];
            };
            let e = sub(hit.point, p);
            let gap = length(e);
            if gap <= 0.0 {
                return [0.0; 3];
            }
            let n = scale(e, 1.0 / gap);
            // Velocity towards the surface this substep.
            let vn = dot(sub(p, prev[i]), n) / h;
            // Backward Euler: dx = h² (k (gap - dx) - c (vn + dx / h)).
            let (kh, ch) = (r * r * h * h, 2.0 * r * h);
            let dx = (kh * gap - ch * h * vn) / (1.0 + kh + ch);
            scale(n, dx)
        });
        for (k, &i) in free.iter().enumerate() {
            let i = i as usize;
            x[i] = add(x[i], moves[k]);
        }
    }

    /// Distance of the free vertices to the surface.
    pub(super) fn distance(&self, x: &[Point3], free: &[u32]) -> TargetDistance {
        let mut d: Vec<f32> = free
            .iter()
            .map(|&i| {
                let p = x[i as usize];
                self.surface.query(p, f32::INFINITY).map_or(0.0, |h| length(sub(h.point, p)))
            })
            .collect();
        if d.is_empty() {
            return TargetDistance::default();
        }
        d.sort_unstable_by(f32::total_cmp);
        TargetDistance {
            mean: d.iter().sum::<f32>() / d.len() as f32,
            p95: d[((d.len() - 1) as f32 * 0.95).round() as usize],
            max: d[d.len() - 1],
        }
    }

    pub(super) fn memory_bytes(&self) -> usize {
        self.surface.memory_bytes() + self.weight.capacity() * 4 + self.moves.capacity() * 12
    }
}
