//! The shape of a mesh's faces: quads, regular vertices, corner angles and
//! aspect (remesh rows of `bench-quality`, `quad-proto`).

use crate::meshfile::MeshFile;
use serde_json::{json, Value};

/// Six decimals, for readable JSON.
fn r6(x: f64) -> f64 {
    (x * 1e6).round() / 1e6
}

/// How good one mesh's faces are.
pub struct FaceQuality {
    /// Share of faces with four corners.
    pub quads: f64,
    /// Share of vertices with four edges.
    pub valence4: f64,
    /// Corner angles in degrees: smallest, 5th percentile, 95th, largest.
    pub angles: [f64; 4],
    /// Mean difference of a quad corner from 90 degrees (triangle: 60).
    pub angle_error: f64,
    /// Longest over shortest edge of a face, at most 100: mean, 95th
    /// percentile.
    pub aspect: [f64; 2],
}

impl FaceQuality {
    pub fn of(f: &MeshFile) -> Self {
        let p = |i: u32| f.pos[i as usize].map(f64::from);
        let sub = |a: [f64; 3], b: [f64; 3]| [a[0] - b[0], a[1] - b[1], a[2] - b[2]];
        let dot = |a: [f64; 3], b: [f64; 3]| a[0] * b[0] + a[1] * b[1] + a[2] * b[2];
        let mut edges = Vec::with_capacity(f.corners.len());
        let (mut angles, mut aspect) = (Vec::new(), Vec::new());
        let (mut quads, mut error, mut at) = (0usize, 0.0, 0usize);
        for &n in &f.sizes {
            let n = n as usize;
            let c = &f.corners[at..at + n];
            at += n;
            quads += usize::from(n == 4);
            let ideal = 180.0 - 360.0 / n as f64;
            let (mut lo, mut hi) = (f64::INFINITY, 0f64);
            for i in 0..n {
                let (a, b, d) = (c[i], c[(i + 1) % n], c[(i + n - 1) % n]);
                edges.push((a.min(b), a.max(b)));
                let (u, v) = (sub(p(b), p(a)), sub(p(d), p(a)));
                let (lu, lv) = (dot(u, u).sqrt(), dot(v, v).sqrt());
                lo = lo.min(lu);
                hi = hi.max(lu);
                let cos = dot(u, v) / (lu * lv).max(1e-300);
                let x = cos.clamp(-1.0, 1.0).acos().to_degrees();
                error += (x - ideal).abs();
                angles.push(x);
            }
            // Capped: Blender's results can hold edges of no length.
            aspect.push((hi / lo.max(1e-300)).min(100.0));
        }
        edges.sort_unstable();
        edges.dedup();
        let mut valence = vec![0u32; f.pos.len()];
        for (a, b) in edges {
            valence[a as usize] += 1;
            valence[b as usize] += 1;
        }
        angles.sort_by(f64::total_cmp);
        aspect.sort_by(f64::total_cmp);
        let pct = |v: &[f64], q: f64| {
            v.get(((v.len().max(1) - 1) as f64 * q) as usize)
                .copied()
                .unwrap_or(f64::NAN)
        };
        FaceQuality {
            quads: quads as f64 / f.sizes.len().max(1) as f64,
            valence4: valence.iter().filter(|&&v| v == 4).count() as f64
                / valence.len().max(1) as f64,
            angles: [0.0, 0.05, 0.95, 1.0].map(|q| pct(&angles, q)),
            angle_error: error / angles.len().max(1) as f64,
            aspect: [
                aspect.iter().sum::<f64>() / aspect.len().max(1) as f64,
                pct(&aspect, 0.95),
            ],
        }
    }

    pub fn json(&self) -> Value {
        json!({
            "quad_share": r6(self.quads), "valence4_share": r6(self.valence4),
            "angle_deg": { "min": r6(self.angles[0]), "p5": r6(self.angles[1]), "p95": r6(self.angles[2]), "max": r6(self.angles[3]) },
            "angle_error_mean_deg": r6(self.angle_error),
            "aspect_mean": r6(self.aspect[0]), "aspect_p95": r6(self.aspect[1]),
        })
    }
}
