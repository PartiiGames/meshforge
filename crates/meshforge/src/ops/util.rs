//! Shared helpers for edit ops: parallel fills, linear interpolation of
//! attribute values, skin weight blending and element duplication.

use crate::attr::{AttrData, AttrLayers};
use crate::mesh::{Mesh, NONE};
use crate::skin::{prune_top_k, Influence, SkinWeights, MAX_INFLUENCES};

/// Fills `out[i] = f(i)`, in parallel with the `rayon` feature.
pub(crate) fn fill<T: Send, F: Fn(usize) -> T + Sync + Send>(out: &mut [T], f: F) {
    #[cfg(feature = "rayon")]
    {
        use rayon::prelude::*;
        out.par_iter_mut()
            .with_min_len(2048)
            .enumerate()
            .for_each(|(i, o)| *o = f(i));
    }
    #[cfg(not(feature = "rayon"))]
    for (i, o) in out.iter_mut().enumerate() {
        *o = f(i);
    }
}

/// Calls `f(i, chunk)` for each `chunk` (index `i`) of `out.chunks_mut(m)`,
/// in parallel with the `rayon` feature. `m` must be non-zero.
pub(crate) fn fill_chunks<T: Send, F: Fn(usize, &mut [T]) + Sync + Send>(out: &mut [T], m: usize, f: F) {
    #[cfg(feature = "rayon")]
    {
        use rayon::prelude::*;
        out.par_chunks_mut(m)
            .with_min_len((2048 / m).max(1))
            .enumerate()
            .for_each(|(i, c)| f(i, c));
    }
    #[cfg(not(feature = "rayon"))]
    for (i, c) in out.chunks_mut(m).enumerate() {
        f(i, c);
    }
}

/// `(0..n).map(f).collect()`, in parallel with the `rayon` feature.
pub(crate) fn collect<T: Send, F: Fn(usize) -> T + Sync + Send>(n: usize, f: F) -> Vec<T> {
    #[cfg(feature = "rayon")]
    {
        use rayon::prelude::*;
        (0..n).into_par_iter().with_min_len(2048).map(f).collect()
    }
    #[cfg(not(feature = "rayon"))]
    {
        (0..n).map(f).collect()
    }
}

/// `(f(), g())`, concurrently with the `rayon` feature. Both split polygons
/// by this thread's rule ([`Rule`](crate::mesh::triangles::Rule)).
#[cfg(any(
    feature = "boolean",
    all(
        feature = "modifiers",
        any(
            feature = "cloth",
            feature = "weights",
            feature = "command",
            feature = "decimate"
        )
    )
))]
pub(crate) fn join<A: Send, B: Send>(f: impl FnOnce() -> A + Send, g: impl FnOnce() -> B + Send) -> (A, B) {
    #[cfg(feature = "rayon")]
    {
        let rule = crate::mesh::triangles::Rule::here();
        rayon::join(
            || {
                let _rule = rule.enter();
                f()
            },
            || {
                let _rule = rule.enter();
                g()
            },
        )
    }
    #[cfg(not(feature = "rayon"))]
    {
        (f(), g())
    }
}

/// Values that can be combined linearly (`acc += s * x`).
pub(crate) trait Lin: Copy + Default + Send + Sync {
    fn axpy(acc: &mut Self, s: f32, x: Self);
}
impl Lin for f32 {
    #[inline]
    fn axpy(acc: &mut Self, s: f32, x: Self) {
        *acc += s * x;
    }
}
impl<const N: usize> Lin for [f32; N]
where
    [f32; N]: Default,
{
    #[inline]
    fn axpy(acc: &mut Self, s: f32, x: Self) {
        for k in 0..N {
            acc[k] += s * x[k];
        }
    }
}

#[inline]
pub(crate) fn lerp<T: Lin>(a: T, b: T, t: f32) -> T {
    let mut r = T::default();
    T::axpy(&mut r, 1.0 - t, a);
    T::axpy(&mut r, t, b);
    r
}

/// `data[dst] = lerp(data[a], data[b], t)`; integer layers take the nearer value.
pub(crate) fn lerp_value(data: &mut AttrData, a: usize, b: usize, t: f32, dst: usize) {
    match data {
        AttrData::F32(v) => v[dst] = lerp(v[a], v[b], t),
        AttrData::Vec2(v) => v[dst] = lerp(v[a], v[b], t),
        AttrData::Vec3(v) => v[dst] = lerp(v[a], v[b], t),
        AttrData::Vec4(v) => v[dst] = lerp(v[a], v[b], t),
        AttrData::I32(v) => v[dst] = if t < 0.5 { v[a] } else { v[b] },
    }
}

/// Applies [`lerp_value`] to every layer.
pub(crate) fn lerp_layers(l: &mut AttrLayers, a: usize, b: usize, t: f32, dst: usize) {
    for (_, d) in &mut l.layers {
        lerp_value(d, a, b, t, dst);
    }
}

/// Appends `src.map(|s| self[s])` to every layer (`NONE` appends zero).
pub(crate) fn extend_gather(l: &mut AttrLayers, src: &[u32]) {
    for (_, d) in &mut l.layers {
        extend_gather_one(d, src);
    }
}

pub(crate) fn extend_gather_one(d: &mut AttrData, src: &[u32]) {
    macro_rules! go {
        ($v:ident) => {{
            $v.reserve(src.len());
            for &s in src {
                let x = if s == NONE {
                    Default::default()
                } else {
                    $v[s as usize]
                };
                $v.push(x);
            }
        }};
    }
    match d {
        AttrData::F32(v) => go!(v),
        AttrData::Vec2(v) => go!(v),
        AttrData::Vec3(v) => go!(v),
        AttrData::Vec4(v) => go!(v),
        AttrData::I32(v) => go!(v),
    }
}

/// Sparse accumulator for blending skin weights.
pub(crate) struct WeightAcc {
    buf: [Influence; 32],
    n: usize,
}

impl WeightAcc {
    pub(crate) fn new() -> Self {
        WeightAcc {
            buf: [Influence::default(); 32],
            n: 0,
        }
    }
    /// Adds `s * infl`.
    pub(crate) fn add(&mut self, s: f32, infl: &[Influence]) {
        if s <= 0.0 {
            return;
        }
        'outer: for i in infl {
            let w = s * i.weight;
            for b in &mut self.buf[..self.n] {
                if b.bone == i.bone {
                    b.weight += w;
                    continue 'outer;
                }
            }
            if self.n < self.buf.len() {
                self.buf[self.n] = Influence {
                    bone: i.bone,
                    weight: w,
                };
                self.n += 1;
            } else {
                // Full: replace the smallest entry if this one is larger.
                let (k, min) = self
                    .buf
                    .iter()
                    .enumerate()
                    .fold((0, f32::INFINITY), |a, (k, b)| {
                        if b.weight < a.1 {
                            (k, b.weight)
                        } else {
                            a
                        }
                    });
                if w > min {
                    self.buf[k] = Influence {
                        bone: i.bone,
                        weight: w,
                    };
                }
            }
        }
    }
    /// The top [`MAX_INFLUENCES`] influences, renormalised to sum to 1.
    pub(crate) fn finish(mut self) -> ([Influence; MAX_INFLUENCES], u8) {
        for b in &mut self.buf[..self.n] {
            if !b.weight.is_finite() || b.weight < 0.0 {
                b.weight = 0.0;
            }
        }
        let k = prune_top_k(&mut self.buf[..self.n], MAX_INFLUENCES);
        let mut out = [Influence::default(); MAX_INFLUENCES];
        out[..k].copy_from_slice(&self.buf[..k]);
        (out, k as u8)
    }
}

/// Blends weights of vertices `srcs` with coefficients, renormalised.
pub(crate) fn blend_weights(
    w: &SkinWeights,
    srcs: &[(u32, f32)],
) -> ([Influence; MAX_INFLUENCES], u8) {
    let mut acc = WeightAcc::new();
    for &(v, s) in srcs {
        acc.add(s, w.get(v as usize));
    }
    acc.finish()
}

/// Appends a vertex copying position, vertex layers and skin weights of `src`.
pub(crate) fn dup_vertex(m: &mut Mesh, src: u32) -> u32 {
    let v = m.v_he.len() as u32;
    m.v_he.push(NONE);
    m.pos.push(m.pos[src as usize]);
    m.vattrs.push_copy(src as usize);
    if let Some(w) = &mut m.weights {
        w.push_copy(src as usize);
    }
    v
}

/// Appends a face slot (loop head `h`) copying the face layers of `src`.
pub(crate) fn dup_face(m: &mut Mesh, src: u32, h: u32) -> u32 {
    let f = m.f_he.len() as u32;
    m.f_he.push(h);
    m.fattrs.push_copy(src as usize);
    f
}

/// Fast `acos` for `x` in [-1, 1] (Abramowitz & Stegun 4.4.46, |error| <= 2e-8
/// in exact arithmetic), branch-free so random-sign inputs cost no
/// mispredictions.
// Coefficients exactly as published.
#[allow(clippy::excessive_precision)]
#[inline]
pub(crate) fn acos_fast(x: f32) -> f32 {
    let a = x.abs().min(1.0);
    let p = ((((((-0.001_262_491_1 * a + 0.006_670_090_1) * a - 0.017_088_125_6) * a
        + 0.030_891_881_0)
        * a
        - 0.050_174_304_6)
        * a
        + 0.088_978_987_4)
        * a
        - 0.214_598_801_6)
        * a
        + 1.570_796_305_0;
    let r = (1.0 - a).sqrt() * p;
    // x >= 0: r; x < 0: pi - r.
    let s = 1.0f32.copysign(x);
    std::f32::consts::FRAC_PI_2 * (1.0 - s) + s * r
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn acos_matches_std() {
        let mut worst = 0.0f32;
        for i in 0..=20000 {
            let x = -1.0 + i as f32 / 10000.0;
            worst = worst.max((acos_fast(x) - x.acos()).abs());
        }
        assert!(worst < 2e-6, "{worst}");
    }

    #[test]
    fn weight_blend_normalises() {
        let mut w = SkinWeights::new(2);
        w.set(
            0,
            &[Influence {
                bone: 1,
                weight: 1.0,
            }],
        )
        .unwrap();
        w.set(
            1,
            &[
                Influence {
                    bone: 1,
                    weight: 0.5,
                },
                Influence {
                    bone: 2,
                    weight: 0.5,
                },
            ],
        )
        .unwrap();
        let (b, n) = blend_weights(&w, &[(0, 0.5), (1, 0.5)]);
        assert_eq!(n, 2);
        assert_eq!(b[0].bone, 1);
        assert!((b[0].weight - 0.75).abs() < 1e-6);
        assert!((b[0].weight + b[1].weight - 1.0).abs() < 1e-6);
    }
}
