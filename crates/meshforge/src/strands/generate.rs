//! Guide strands grown from a surface.

use super::surface::length_factor;
use super::{Curves, DistributeOptions, StrandsError, Surface, MAX_POINTS, MAX_POINTS_PER_STRAND};

/// Options of [`generate`].
#[derive(Clone, Debug, PartialEq)]
pub struct GenerateOptions {
    /// Where the roots go.
    pub distribute: DistributeOptions,
    /// Strand length (scene units).
    pub length: f32,
    /// Random shortening per strand: lengths fall in
    /// `[length * (1 - length_random), length]` (0..=1).
    pub length_random: f32,
    /// Points per strand (2..=1024), evenly spaced root to tip.
    pub points: u32,
    /// `[root, tip]` radius written to every strand's `width`.
    pub width: [f32; 2],
    /// Length map: a weight per surface vertex slot (0..=1, empty: none);
    /// each strand's length is scaled by the weight at its root
    /// (barycentric blend), e.g. long fur on the back, short on the face.
    pub length_map: Vec<f32>,
    /// Length texture (`None`: none): each strand's length is scaled by the
    /// map's value at its root (0..=1), on top of `length_map`.
    pub length_texture: Option<super::RootTexture>,
}

impl Default for GenerateOptions {
    fn default() -> Self {
        GenerateOptions {
            distribute: DistributeOptions::default(),
            length: 0.1,
            length_random: 0.0,
            points: 12,
            width: super::DEFAULT_WIDTH,
            length_map: Vec::new(),
            length_texture: None,
        }
    }
}

/// Checks the strand shape options shared by generate and interpolate.
pub(crate) fn check_points(points: u32) -> Result<(), StrandsError> {
    if !(2..=MAX_POINTS_PER_STRAND).contains(&points) {
        return Err(StrandsError::Invalid(format!(
            "points must be in 2..={MAX_POINTS_PER_STRAND}, got {points}"
        )));
    }
    Ok(())
}

/// Grows straight strands along the smooth surface normal from roots
/// sampled on `surface` (Blender's "Generate Hair Curves" counterpart).
pub fn generate(surface: &Surface, o: &GenerateOptions) -> Result<Curves, StrandsError> {
    check_points(o.points)?;
    if !o.width.iter().all(|x| x.is_finite() && *x >= 0.0) {
        return Err(StrandsError::Invalid(format!("width must be >= 0, got {:?}", o.width)));
    }
    if !(o.length.is_finite() && o.length > 0.0 && o.length <= crate::MAX_COORDINATE) {
        return Err(StrandsError::Invalid(format!("length must be in (0, 1e9], got {}", o.length)));
    }
    if !(0.0..=1.0).contains(&o.length_random) {
        return Err(StrandsError::Invalid(format!(
            "length_random must be in 0..=1, got {}",
            o.length_random
        )));
    }
    if !o.length_map.is_empty() && o.length_map.len() < surface.positions.len() {
        return Err(StrandsError::Invalid(format!(
            "length map has {} entries, the surface has {} vertex slots",
            o.length_map.len(),
            surface.positions.len()
        )));
    }
    let n_pred = surface.root_count(&o.distribute)?;
    if n_pred.saturating_mul(o.points as u64) > MAX_POINTS {
        return Err(StrandsError::Invalid(format!(
            "{n_pred} strands x {} points is more than the {MAX_POINTS} points a set may hold",
            o.points
        )));
    }
    let roots = surface.sample_roots(&o.distribute)?;
    let n = roots.len();
    let m = o.points as usize;
    let mut c = Curves::with_uniform(n, o.points);
    let inv = 1.0 / (m - 1) as f32;
    let seed = o.distribute.seed;
    crate::ops::util::fill_chunks(&mut c.positions, m, |i, out| {
        let r = &roots[i];
        let p = surface.point(r);
        let nrm = surface.normal(r);
        let mut len = o.length * length_factor(seed, i as u64, o.length_random);
        if !o.length_map.is_empty() {
            let w: f32 = (0..3)
                .map(|k| {
                    let x = o.length_map[r.verts[k] as usize];
                    r.bary[k] * if x.is_finite() { x.clamp(0.0, 1.0) } else { 0.0 }
                })
                .sum();
            // Strands never collapse to zero length (a tiny stub instead).
            len *= w.max(1e-3);
        }
        if let Some(t) = &o.length_texture {
            len *= t.value(r).max(1e-3);
        }
        for (k, q) in out.iter_mut().enumerate() {
            let t = len * (k as f32 * inv);
            *q = std::array::from_fn(|a| p[a] + nrm[a] * t);
        }
    });
    c.roots = roots;
    c.width = vec![o.width; n];
    super::check_finite(&c)?;
    Ok(c)
}
