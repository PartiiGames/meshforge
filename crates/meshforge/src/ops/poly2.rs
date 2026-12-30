//! Blending vertex layers and skin weights from several vertices, for edit
//! ops that move a vertex within its faces.

use super::util::blend_weights;
use crate::attr::AttrData;
use crate::mesh::Mesh;

/// `d[dst] = sum w_i d[src_i]` (weights summing to 1), each component kept
/// within the sources' range; integer layers take the value of the source
/// with the largest weight.
pub(super) fn blend_into(d: &mut AttrData, src: &[u32], wts: &[f64], dst: usize) {
    macro_rules! vecs {
        ($v:ident, $n:literal) => {{
            let mut out = [0.0f32; $n];
            for (k, o) in out.iter_mut().enumerate() {
                let (mut s, mut lo, mut hi) = (0.0f64, f64::INFINITY, f64::NEG_INFINITY);
                for (&i, &w) in src.iter().zip(wts) {
                    if w != 0.0 {
                        let x = $v[i as usize][k] as f64;
                        s += w * x;
                        lo = lo.min(x);
                        hi = hi.max(x);
                    }
                }
                *o = if lo <= hi {
                    s.clamp(lo, hi) as f32
                } else {
                    0.0
                };
            }
            $v[dst] = out;
        }};
    }
    match d {
        AttrData::F32(v) => {
            let (mut s, mut lo, mut hi) = (0.0f64, f64::INFINITY, f64::NEG_INFINITY);
            for (&i, &w) in src.iter().zip(wts).filter(|x| *x.1 != 0.0) {
                let x = v[i as usize] as f64;
                s += w * x;
                lo = lo.min(x);
                hi = hi.max(x);
            }
            v[dst] = if lo <= hi {
                s.clamp(lo, hi) as f32
            } else {
                0.0
            };
        }
        AttrData::Vec2(v) => vecs!(v, 2),
        AttrData::Vec3(v) => vecs!(v, 3),
        AttrData::Vec4(v) => vecs!(v, 4),
        AttrData::I32(v) => {
            let mut best = 0;
            for (i, w) in wts.iter().enumerate() {
                if *w > wts[best] {
                    best = i;
                }
            }
            v[dst] = v[src[best] as usize];
        }
    }
}

/// Vertex layers and skin weights of `m` blended from vertices `verts`
/// with weights `wts`. `m` may not be one of `verts`.
pub(crate) fn blend_vertex(mesh: &mut Mesh, m: u32, verts: &[u32], wts: &[f64]) {
    for (_, d) in &mut mesh.vattrs.layers {
        blend_into(d, verts, wts, m as usize);
    }
    if let Some(sw) = &mut mesh.weights {
        let sum: f64 = wts.iter().map(|w| w.max(0.0)).sum();
        let srcs: Vec<(u32, f32)> = verts
            .iter()
            .zip(wts)
            .filter(|(_, &w)| w > 0.0)
            .map(|(&v, &w)| (v, (w / sum) as f32))
            .collect();
        let (buf, n) = blend_weights(sw, &srcs);
        sw.set(m as usize, &buf[..n as usize]).expect("valid blend");
    }
}
