//! Guide and scalp JSON (bytes in, bytes out).
//!
//! Guides (`meshforge-hair-guides/1`):
//! ```json
//! {"format": "meshforge-hair-guides/1", "units": "m",
//!  "strands": [{"root": {"tri": 12, "bary": [0.2, 0.3, 0.5]},
//!               "points": [[x, y, z], ...], "width": 0.008,
//!               "clump": 3, "kind": "scalp"}]}
//! ```
//! `width` may be one number or one per point. The reader also accepts
//! `root_tri` / `root_bary`, `triangle` / `barycentric` inside `root`, a
//! root given as a point (`[x, y, z]`: re-rooted on the nearest scalp
//! triangle), flat `points` arrays, `clump_id`, a top-level array of
//! strands, and `"units": "cm"` or `"mm"`.
//!
//! Scalp: `{"positions": [[x, y, z], ...] | [x, y, z, ...],
//! "triangles" | "indices": [[a, b, c], ...] | [a, b, c, ...],
//! "coverage": [...], "parting": [...]}`. hlab's scalp fields are read too:
//! `hairline_coverage` (as the coverage), `parting_mask`, `parting_side` and
//! `parting: {"kind", "x", "from_z"}` (the parting plane).

use super::{Guides, PartingPlane, Scalp, Strand, StrandRoot};
use crate::math::Point3;
use serde_json::{json, Value};

/// A JSON read error.
#[derive(Clone, Debug, PartialEq)]
pub struct JsonError(pub String);

impl std::fmt::Display for JsonError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}
impl std::error::Error for JsonError {}

fn err<T>(m: impl Into<String>) -> Result<T, JsonError> {
    Err(JsonError(m.into()))
}

fn f32s(v: &Value) -> Option<Vec<f32>> {
    v.as_array()?.iter().map(|x| x.as_f64().map(|f| f as f32)).collect()
}

fn points(v: &Value) -> Option<Vec<Point3>> {
    let a = v.as_array()?;
    if a.first().is_some_and(|x| x.is_array()) {
        a.iter()
            .map(|p| {
                let c = f32s(p)?;
                (c.len() >= 3).then(|| [c[0], c[1], c[2]])
            })
            .collect()
    } else {
        let c = f32s(v)?;
        (c.len() % 3 == 0).then(|| c.chunks_exact(3).map(|c| [c[0], c[1], c[2]]).collect())
    }
}

fn tris(v: &Value) -> Option<Vec<[u32; 3]>> {
    let a = v.as_array()?;
    let flat: Vec<u32> = if a.first().is_some_and(|x| x.is_array()) {
        a.iter()
            .flat_map(|t| t.as_array().cloned().unwrap_or_default())
            .map(|x| x.as_u64().map(|i| i as u32))
            .collect::<Option<Vec<u32>>>()?
    } else {
        a.iter().map(|x| x.as_u64().map(|i| i as u32)).collect::<Option<Vec<u32>>>()?
    };
    (flat.len() % 3 == 0).then(|| flat.chunks_exact(3).map(|c| [c[0], c[1], c[2]]).collect())
}

fn unit_scale(doc: &Value) -> f32 {
    match doc.get("units").and_then(Value::as_str) {
        Some("cm") => 0.01,
        Some("mm") => 0.001,
        _ => 1.0,
    }
}

fn get<'a>(v: &'a Value, keys: &[&str]) -> Option<&'a Value> {
    keys.iter().find_map(|k| v.get(*k))
}

/// Reads guides.
pub fn read_guides(bytes: &[u8]) -> Result<Guides, JsonError> {
    let doc: Value = serde_json::from_slice(bytes).map_err(|e| JsonError(format!("guides JSON: {e}")))?;
    let s = unit_scale(&doc);
    let list = match &doc {
        Value::Array(a) => a.clone(),
        _ => match get(&doc, &["strands", "guides", "curves"]).and_then(Value::as_array) {
            Some(a) => a.clone(),
            None => return err("guides JSON: no 'strands' array"),
        },
    };
    let mut out = Guides::default();
    for (i, st) in list.iter().enumerate() {
        let Some(pts) = get(st, &["points", "pts", "positions"]).and_then(points) else {
            return err(format!("strand {i}: no 'points'"));
        };
        let pts: Vec<Point3> = pts.iter().map(|p| p.map(|c| c * s)).collect();
        let mut root = None;
        let rv = st.get("root");
        let tri = rv
            .and_then(|r| get(r, &["tri", "triangle", "face"]))
            .or_else(|| get(st, &["root_tri", "tri", "triangle"]))
            .and_then(Value::as_u64);
        let bary = rv
            .and_then(|r| get(r, &["bary", "barycentric", "uvw"]))
            .or_else(|| get(st, &["root_bary", "bary", "barycentric"]))
            .and_then(f32s);
        if let (Some(t), Some(b)) = (tri, bary.as_ref()) {
            let b = match b.len() {
                3 => [b[0], b[1], b[2]],
                2 => [1.0 - b[0] - b[1], b[0], b[1]],
                _ => return err(format!("strand {i}: root bary needs 2 or 3 values")),
            };
            root = Some(StrandRoot { tri: t as u32, bary: b });
        }
        let mut pts = pts;
        if root.is_none() {
            // A root given as a point goes in front of the points.
            if let Some(p) = rv.and_then(f32s).filter(|c| c.len() >= 3) {
                let p = [p[0] * s, p[1] * s, p[2] * s];
                if pts.first().is_none_or(|q| super::geom::dist(*q, p) > 1e-6) {
                    pts.insert(0, p);
                }
            }
        }
        let width = match get(st, &["width", "widths", "radius"]) {
            Some(Value::Number(n)) => vec![n.as_f64().unwrap_or(0.008) as f32 * s],
            Some(v @ Value::Array(_)) => f32s(v).unwrap_or_default().into_iter().map(|w| w * s).collect(),
            _ => Vec::new(),
        };
        let width = if st.get("radius").is_some() && st.get("width").is_none() {
            width.into_iter().map(|w| 2.0 * w).collect()
        } else {
            width
        };
        let clump = get(st, &["clump", "clump_id", "group"]).and_then(Value::as_u64).unwrap_or(i as u64) as u32;
        let kind = st.get("kind").and_then(Value::as_str).unwrap_or("scalp").to_string();
        out.strands.push(Strand {
            root,
            points: pts,
            width,
            clump,
            kind,
        });
    }
    Ok(out)
}

/// Reads a scalp.
pub fn read_scalp(bytes: &[u8]) -> Result<Scalp, JsonError> {
    let doc: Value = serde_json::from_slice(bytes).map_err(|e| JsonError(format!("scalp JSON: {e}")))?;
    let s = unit_scale(&doc);
    let doc = doc.get("scalp").cloned().unwrap_or(doc);
    let Some(pos) = get(&doc, &["positions", "vertices", "verts"]).and_then(points) else {
        return err("scalp JSON: no 'positions'");
    };
    let Some(tr) = get(&doc, &["triangles", "indices", "faces"]).and_then(tris) else {
        return err("scalp JSON: no 'triangles'");
    };
    if tr.iter().flatten().any(|&v| v as usize >= pos.len()) {
        return err("scalp JSON: triangle index out of range");
    }
    let coverage = get(&doc, &["coverage", "density", "hairline_coverage"]).and_then(f32s).unwrap_or_default();
    let parting = get(&doc, &["parting_mask", "parting", "part"]).and_then(f32s);
    let side = get(&doc, &["parting_side", "side"]).and_then(f32s);
    let n = pos.len();
    let per_vertex = |v: Option<Vec<f32>>| v.filter(|v| v.len() == n);
    // `parting` as an object: {"kind": "centre"|"side"|"none", "x", "from_z"}.
    let plane = doc.get("parting").filter(|p| p.is_object()).and_then(|p| {
        if p.get("kind").and_then(Value::as_str) == Some("none") {
            return None;
        }
        Some(PartingPlane {
            x: p.get("x")?.as_f64()? as f32 * s,
            from_z: p.get("from_z").and_then(Value::as_f64).unwrap_or(f64::NEG_INFINITY) as f32 * s,
        })
    });
    Ok(Scalp {
        positions: pos.iter().map(|p| p.map(|c| c * s)).collect(),
        triangles: tr,
        coverage,
        parting: per_vertex(parting),
        side: per_vertex(side),
        plane,
    })
}

fn r5(x: f32) -> Value {
    json!((x as f64 * 1e5).round() / 1e5)
}

/// Writes guides (`meshforge-hair-guides/1`, metres, 0.01 mm precision).
pub fn write_guides(g: &Guides) -> Vec<u8> {
    let strands: Vec<Value> = g
        .strands
        .iter()
        .map(|s| {
            let mut o = json!({
                "points": s.points.iter().map(|p| p.map(r5).to_vec()).collect::<Vec<_>>(),
                "width": if s.width.len() == 1 { r5(s.width[0]) } else { Value::Array(s.width.iter().map(|&w| r5(w)).collect()) },
                "clump": s.clump,
                "kind": s.kind,
            });
            if let Some(r) = s.root {
                o["root"] = json!({"tri": r.tri, "bary": r.bary.map(r5).to_vec()});
            }
            o
        })
        .collect();
    serde_json::to_vec(&json!({"format": "meshforge-hair-guides/1", "units": "m", "strands": strands}))
        .unwrap_or_default()
}

/// Writes a scalp.
pub fn write_scalp(s: &Scalp) -> Vec<u8> {
    let mut o = json!({
        "format": "meshforge-hair-scalp/1",
        "units": "m",
        "positions": s.positions.iter().map(|p| p.map(r5).to_vec()).collect::<Vec<_>>(),
        "triangles": s.triangles,
        "coverage": s.coverage.iter().map(|&c| r5(c)).collect::<Vec<_>>(),
    });
    if let Some(p) = &s.parting {
        o["parting_mask"] = Value::Array(p.iter().map(|&c| r5(c)).collect());
    }
    if let Some(p) = &s.side {
        o["parting_side"] = Value::Array(p.iter().map(|&c| r5(c)).collect());
    }
    if let Some(p) = &s.plane {
        o["parting"] = json!({"kind": "plane", "x": r5(p.x), "from_z": r5(p.from_z)});
    }
    serde_json::to_vec(&o).unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_variants() {
        let j = br#"{"units":"cm","strands":[
            {"root":{"tri":2,"bary":[0.2,0.3]},"points":[0,0,0, 0,-1,0, 0,-2,0],"width":[1,0.5,0.2],"clump_id":7},
            {"root":[1,2,3],"pts":[[1,1,3],[1,0,3]],"radius":0.4,"kind":"brow"}]}"#;
        let g = read_guides(j).unwrap();
        assert_eq!(g.strands.len(), 2);
        let a = &g.strands[0];
        assert_eq!(a.root, Some(StrandRoot { tri: 2, bary: [0.5, 0.2, 0.3] }));
        assert_eq!(a.points[2], [0.0, -0.02, 0.0]);
        assert_eq!(a.clump, 7);
        assert!((a.width[0] - 0.01).abs() < 1e-7);
        let b = &g.strands[1];
        assert_eq!(b.root, None);
        assert_eq!(b.points.len(), 3, "point root goes in front");
        assert!((b.width[0] - 0.008).abs() < 1e-7);
        assert_eq!(b.kind, "brow");
        assert_eq!(b.clump, 1);
    }

    #[test]
    fn round_trips() {
        let g = Guides {
            strands: vec![Strand {
                root: Some(StrandRoot { tri: 1, bary: [0.25, 0.25, 0.5] }),
                points: vec![[0.0, 0.1, 0.0], [0.0, 0.05, -0.01]],
                width: vec![0.008],
                clump: 4,
                kind: "scalp".into(),
            }],
        };
        assert_eq!(read_guides(&write_guides(&g)).unwrap(), g);
        let s = Scalp {
            positions: vec![[0.0; 3], [1.0, 0.0, 0.0], [0.0, 1.0, 0.0]],
            triangles: vec![[0, 1, 2]],
            coverage: vec![1.0, 0.5, 0.0],
            parting: Some(vec![0.0, 1.0, 0.0]),
            side: Some(vec![1.0, -1.0, 1.0]),
            plane: Some(PartingPlane { x: 0.25, from_z: -0.5 }),
        };
        assert_eq!(read_scalp(&write_scalp(&s)).unwrap(), s);
        assert!(read_scalp(br#"{"positions":[0,0,0],"triangles":[0,1,2]}"#).is_err());
    }

    #[test]
    fn reads_hlab_scalp_fields() {
        let j = br#"{"positions":[[0,0,0],[1,0,0],[0,1,0]],"triangles":[[0,1,2]],
            "hairline_coverage":[1,0.5,0],"root_coverage":[1,1,1],
            "parting":{"kind":"side","x":0.012,"from_z":-0.03,"crown":0.0},
            "parting_side":[1,-1,1],"parting_mask":[0,1,0.5]}"#;
        let s = read_scalp(j).unwrap();
        assert_eq!(s.coverage, vec![1.0, 0.5, 0.0]);
        assert_eq!(s.parting, Some(vec![0.0, 1.0, 0.5]));
        assert_eq!(s.side, Some(vec![1.0, -1.0, 1.0]));
        let p = s.plane.unwrap();
        assert!((p.x - 0.012).abs() < 1e-6 && (p.from_z + 0.03).abs() < 1e-6);
        let none = br#"{"positions":[[0,0,0],[1,0,0],[0,1,0]],"triangles":[[0,1,2]],"parting":{"kind":"none","x":0}}"#;
        assert_eq!(read_scalp(none).unwrap().plane, None);
    }
}
