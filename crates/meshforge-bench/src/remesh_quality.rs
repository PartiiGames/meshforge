//! Quality of remeshed and skinned results (`remesh_bench.py` cases): each
//! side against the input, and the shape of its faces.

use crate::{closed_str, compare, fmt_pct, geometry, mesh, qrep, Tol};
use meshforge::ops::decimate::quality::QualityOptions;
use meshforge_bench::face_quality::FaceQuality;
use meshforge_bench::meshfile::MeshFile;
use serde_json::{json, Value};

/// Metrics, summary, verdict and notes of one case.
type Judged = (Value, String, String, Vec<String>);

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
        (
            "corner angles further off",
            fm.angle_error > fb.angle_error + 1.0,
        ),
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
