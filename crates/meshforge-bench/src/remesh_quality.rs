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
/// Otherwise: each side's distance to the input. Counts further apart than
/// `count_tolerance` (the case's) make the row differ. What is worse than
/// Blender's but inside its limit is named in the notes.
pub fn remesh_case(
    inp: Option<&MeshFile>,
    b: &MeshFile,
    m: &MeshFile,
    samples: usize,
    tol: &Tol,
    count_tolerance: &Value,
) -> Result<Judged, String> {
    let g = geometry(b, m, samples)?;
    let (fb, fm) = (FaceQuality::of(b), FaceQuality::of(m));
    let mut metrics = g.json.clone();
    metrics["face_quality"] = json!({ "blender": fb.json(), "meshforge": fm.json() });
    let mut notes = Vec::new();
    let mut slightly = Vec::new();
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
    if let Some(apart) = counts_apart(&g.json["counts"], count_tolerance) {
        need(false, apart);
    }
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
            if x > y + 1e-6 && x <= y * tol.vs_blender_ratio + 1e-6 {
                slightly.push(format!(
                    "{what} to the input {:.2}x Blender's (limit {}x)",
                    x / y.max(1e-12),
                    tol.vs_blender_ratio
                ));
            }
        }
    }
    summary += &format!(
        "quads {:.1}% / {:.1}%, valence 4 {:.1}% / {:.1}%, corner angle off by {:.1}° / {:.1}° (5th..95th percentile {:.0}..{:.0}° / {:.0}..{:.0}°), aspect {:.2} / {:.2} (ours / Blender) · {}",
        fm.quads * 100.0, fb.quads * 100.0, fm.valence4 * 100.0, fb.valence4 * 100.0,
        fm.angle_error, fb.angle_error, fm.angles[1], fm.angles[2], fb.angles[1], fb.angles[2],
        fm.aspect[0], fb.aspect[0], closed_str(&g)
    );
    // (what, how much worse, the limit, what a rounded table does not show)
    for (what, worse, limit, shown) in [
        ("fewer quads", fb.quads - fm.quads, 0.02, 5e-4),
        (
            "fewer valence-4 vertices",
            fb.valence4 - fm.valence4,
            0.02,
            5e-4,
        ),
        (
            "corner angles further off",
            fm.angle_error - fb.angle_error,
            1.0,
            0.05,
        ),
        (
            "longer faces",
            fm.aspect[0] / fb.aspect[0].max(1e-12) - 1.0,
            0.05,
            5e-3,
        ),
    ] {
        need(worse <= limit, format!("{what} than Blender's"));
        if worse > shown && worse <= limit {
            slightly.push(format!("{what} than Blender's"));
        }
    }
    if !slightly.is_empty() {
        notes.push(format!(
            "WORSE than Blender, inside the row's limits: {}",
            slightly.join("; ")
        ));
    } else if ok {
        notes.push("no worse than Blender on every judged measure (distance to the input, closedness, face shape)".into());
    }
    let v = if ok { "within tolerance" } else { "differs" };
    Ok((metrics, summary, v.to_string(), notes))
}

/// Which of the two results' counts are further apart than the case allows
/// (relative to the larger one, as `compare.py` does; no entry: not at all).
fn counts_apart(counts: &Value, tolerance: &Value) -> Option<String> {
    let apart: Vec<String> = ["verts", "edges", "faces"]
        .into_iter()
        .filter_map(|k| {
            let get = |side: &str| counts[side][k].as_f64();
            let (Some(b), Some(m)) = (get("blender"), get("meshforge")) else {
                return Some(format!("{k} not counted"));
            };
            let t = tolerance[k].as_f64().unwrap_or(0.0);
            ((b - m).abs() > t * b.max(m).max(1.0)).then(|| {
                format!(
                    "{k} {m} / {b}, {:+.1}% (limit {}%)",
                    (m / b.max(1.0) - 1.0) * 100.0,
                    t * 100.0
                )
            })
        })
        .collect();
    (!apart.is_empty()).then(|| format!("counts differ (ours / Blender): {}", apart.join(", ")))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn counts(b: [u32; 3], m: [u32; 3]) -> Value {
        let c = |x: [u32; 3]| json!({"verts": x[0], "edges": x[1], "faces": x[2]});
        json!({"blender": c(b), "meshforge": c(m)})
    }

    /// The counts of the board rows, against their 2%.
    #[test]
    fn counts_over_the_tolerance_differ() {
        let two = json!({"verts": 0.02, "edges": 0.02, "faces": 0.02});
        let ok = counts([50742, 101480, 50740], [51206, 102408, 51204]);
        assert_eq!(counts_apart(&ok, &two), None);
        assert!(counts_apart(&ok, &Value::Null).is_some());
        for (b, m, has) in [
            (
                [671182, 1342308, 671154],
                [719158, 1436628, 718314],
                "+7.0%",
            ),
            ([52812, 105616, 52808], [51206, 102408, 51204], "-3.0%"),
            ([72874, 146733, 73861], [65980, 132216, 66238], "-10.3%"),
        ] {
            let e = counts_apart(&counts(b, m), &two).unwrap();
            assert!(e.contains(has), "{e}");
        }
        assert!(counts_apart(&json!({}), &two).is_some());
    }
}
