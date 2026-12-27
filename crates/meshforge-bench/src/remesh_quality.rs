//! Quality of remeshed and skinned results (`remesh_bench.py` cases): each
//! side against the input, and the shape of its faces.

use crate::{closed_str, compare, fmt_pct, geometry, mesh, qrep, r, Tol};
use meshforge::ops::decimate::quality::QualityOptions;
use meshforge_bench::meshfile::MeshFile;
use serde_json::{json, Value};

/// Metrics, summary, verdict and notes of one case.
type Judged = (Value, String, String, Vec<String>);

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
            "quad_share": r(self.quads), "valence4_share": r(self.valence4),
            "angle_deg": { "min": r(self.angles[0]), "p5": r(self.angles[1]), "p95": r(self.angles[2]), "max": r(self.angles[3]) },
            "angle_error_mean_deg": r(self.angle_error),
            "aspect_mean": r(self.aspect[0]), "aspect_p95": r(self.aspect[1]),
        })
    }
}

/// `skin`: no input to compare with; closed, and faces no worse shaped.
/// Otherwise: each side's distance to the input.
pub fn remesh_case(
    inp: Option<&MeshFile>,
    b: &MeshFile,
    m: &MeshFile,
    samples: usize,
    tol: &Tol,
) -> Result<Judged, String> {
    let g = geometry(b, m, samples)?;
    let (fb, fm) = (FaceQuality::of(b), FaceQuality::of(m));
    let mut metrics = g.json.clone();
    metrics["face_quality"] = json!({ "blender": fb.json(), "meshforge": fm.json() });
    let mut notes = Vec::new();
    let mut ok = true;
    let mut need = |good: bool, what: String| {
        if !good {
            ok = false;
            notes.push(what);
        }
    };
    let bad = |t: &meshforge_bench::meshfile::Topology| {
        t.boundary_edges + t.nonmanifold_edges + t.misoriented_edges
    };
    need(
        bad(&g.tm) <= bad(&g.tb),
        "more open or non-manifold edges than Blender's".into(),
    );
    let mut summary = String::new();
    if let Some(inp) = inp {
        let i = mesh(inp)?;
        let o = QualityOptions {
            samples,
            ..Default::default()
        };
        let (qb, qm) = (compare(&i, &mesh(b)?, &o), compare(&i, &mesh(m)?, &o));
        metrics["vs_input"] = json!({ "blender": qrep(&qb), "meshforge": qrep(&qm) });
        let pc = |x: f32| f64::from(x) * 100.0;
        summary = format!(
            "vs input: H {}% / {}%, mean {}% / {}%, normal mean {:.2}° / {:.2}° · ",
            fmt_pct(pc(qm.hausdorff)),
            fmt_pct(pc(qb.hausdorff)),
            fmt_pct(pc(qm.mean)),
            fmt_pct(pc(qb.mean)),
            qm.normal_dev_mean_deg,
            qb.normal_dev_mean_deg
        );
        for (what, x, y) in [
            ("Hausdorff", pc(qm.hausdorff), pc(qb.hausdorff)),
            ("mean distance", pc(qm.mean), pc(qb.mean)),
        ] {
            need(
                x <= y * tol.vs_blender_ratio + 1e-6,
                format!(
                    "{what} to the input {:.2}x Blender's (limit {}x)",
                    x / y.max(1e-12),
                    tol.vs_blender_ratio
                ),
            );
        }
    }
    summary += &format!(
        "quads {:.1}% / {:.1}%, valence 4 {:.1}% / {:.1}%, corner angle off by {:.1}° / {:.1}° (5th..95th percentile {:.0}..{:.0}° / {:.0}..{:.0}°), aspect {:.2} / {:.2} (ours / Blender) · {}",
        fm.quads * 100.0, fb.quads * 100.0, fm.valence4 * 100.0, fb.valence4 * 100.0,
        fm.angle_error, fb.angle_error, fm.angles[1], fm.angles[2], fb.angles[1], fb.angles[2],
        fm.aspect[0], fb.aspect[0], closed_str(&g)
    );
    for (what, worse) in [
        ("fewer quads", fb.quads - fm.quads > 0.02),
        ("fewer valence-4 vertices", fb.valence4 - fm.valence4 > 0.02),
        ("corner angles further off", fm.angle_error > fb.angle_error + 1.0),
        ("longer faces", fm.aspect[0] > fb.aspect[0] * 1.05),
    ] {
        need(!worse, format!("{what} than Blender's"));
    }
    if ok {
        notes.push("no worse than Blender on every judged measure (distance to the input, closedness, face shape)".into());
    }
    let v = if ok { "within tolerance" } else { "differs" };
    Ok((metrics, summary, v.to_string(), notes))
}
