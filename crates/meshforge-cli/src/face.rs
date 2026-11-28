//! `meshforge face-corner-metrics`: open-mouth corner roundness of a head
//! GLB at jaw 0.5, jaw 0.8, an optional expression preset (default
//! `scream`) and `smile`, per docs/face-corner-target.md.

use crate::error::{read_file, CliError, CliResult, Exit};
use crate::Out;
use meshforge::face::{corner_metrics, detect_mouth, CornerTarget, MouthHint, MouthOptions};
use meshforge::io::gltf;
use serde_json::{json, Value};

fn glb_json(bytes: &[u8]) -> CliResult<Value> {
    let bad = || CliError::new(Exit::Io, "parse", "not a GLB file (needs the binary .glb container)");
    if bytes.len() < 20 || &bytes[0..4] != b"glTF" {
        return Err(bad());
    }
    let n = u32::from_le_bytes([bytes[12], bytes[13], bytes[14], bytes[15]]) as usize;
    let j = bytes.get(20..20 + n).ok_or_else(bad)?;
    serde_json::from_slice(j).map_err(|e| CliError::new(Exit::Io, "parse", format!("GLB JSON: {e}")))
}

/// Head primitive: a `skin` material whose bounding box starts highest
/// (hlab's hero layout), else the first primitive with a `jawOpen` target.
fn head_prim(doc: &Value) -> usize {
    let prims = doc.pointer("/meshes/0/primitives").and_then(Value::as_array).cloned().unwrap_or_default();
    let mut best: Option<(f64, usize)> = None;
    for (i, p) in prims.iter().enumerate() {
        let mat = p
            .get("material")
            .and_then(Value::as_u64)
            .and_then(|m| doc.pointer(&format!("/materials/{m}/name")))
            .and_then(Value::as_str);
        let acc = p.pointer("/attributes/POSITION").and_then(Value::as_u64).unwrap_or(0);
        let miny = doc.pointer(&format!("/accessors/{acc}/min/1")).and_then(Value::as_f64).unwrap_or(f64::MIN);
        if mat == Some("skin") && best.is_none_or(|b| miny > b.0) {
            best = Some((miny, i));
        }
    }
    best.map(|b| b.1).unwrap_or(0)
}

fn r3(x: f32) -> Value {
    if x.is_finite() {
        json!((x as f64 * 1000.0).round() / 1000.0)
    } else {
        Value::Null
    }
}

/// Head mesh of a GLB: positions, triangles, target names and raw data.
struct HeadGlb {
    doc: Value,
    prim: usize,
    raw: gltf::RawPrimitive,
    names: Vec<String>,
    pos: Vec<[f32; 3]>,
    tris: Vec<[u32; 3]>,
}

fn load_head(file: &str, prim: Option<usize>) -> CliResult<HeadGlb> {
    let bytes = read_file(file)?;
    let doc = glb_json(&bytes)?;
    let prim = prim.unwrap_or_else(|| head_prim(&doc));
    let raw = gltf::read_primitive(&bytes, 0, prim)
        .map_err(|e| CliError::new(Exit::Io, "parse", format!("primitive {prim}: {e}")))?;
    let names: Vec<String> = doc
        .pointer("/meshes/0/extras/targetNames")
        .and_then(Value::as_array)
        .map(|a| a.iter().map(|x| x.as_str().unwrap_or("").to_string()).collect())
        .unwrap_or_default();
    let pos: Vec<[f32; 3]> = raw
        .attribute("POSITION")
        .ok_or_else(|| CliError::new(Exit::Command, "no_positions", "primitive has no POSITION"))?
        .chunks_exact(3)
        .map(|c| [c[0], c[1], c[2]])
        .collect();
    let tris: Vec<[u32; 3]> = raw.indices.chunks_exact(3).map(|c| [c[0], c[1], c[2]]).collect();
    Ok(HeadGlb { doc, prim, raw, names, pos, tris })
}

fn target_of(h: &HeadGlb, name: &str) -> Option<Vec<[f32; 3]>> {
    let k = h.names.iter().position(|x| x == name)?;
    h.raw.targets.get(k)?.iter().find(|c| c.name == "POSITION").map(|c| c.deltas.to_dense(h.pos.len()))
}

/// Mouth of a head: the strongest smile-target vertices (else jaw-open
/// ones) as the hint, then landmark-free detection.
fn find_mouth(h: &HeadGlb) -> CliResult<meshforge::face::Mouth> {
    let n = h.pos.len();
    let jaw = target_of(h, "jawOpen").unwrap_or_else(|| vec![[0.0; 3]; n]);
    let l = target_of(h, "mouthSmileLeft");
    let r = target_of(h, "mouthSmileRight");
    let mag = |i: usize| match (&l, &r) {
        (Some(l), Some(r)) => len(l[i]).max(len(r[i])),
        _ => len(jaw[i]),
    };
    let mut mags: Vec<(f32, usize)> = (0..n).map(|i| (mag(i), i)).collect();
    mags.sort_by(|a, b| b.0.total_cmp(&a.0).then(a.1.cmp(&b.1)));
    let top = &mags[..(n / 100).clamp(8.min(n), 200.min(n))];
    let mut c = [0f32; 3];
    for &(_, i) in top {
        for (ck, pk) in c.iter_mut().zip(h.pos[i]) {
            *ck += pk / top.len() as f32;
        }
    }
    let hint = MouthHint { center: c, radius: 0.03, up: [0.0, 1.0, 0.0], forward: [0.0, 0.0, 1.0] };
    detect_mouth(&h.pos, &h.tris, &hint, &MouthOptions::default())
        .map_err(|e| CliError::new(Exit::Command, "no_mouth", format!("mouth not found: {e}")))
}

pub fn face_corner_metrics(file: &str, prim: Option<usize>, preset: &str, landmarks_from: Option<&str>) -> CliResult<Out> {
    let h = load_head(file, prim)?;
    let (doc, prim, pos, tris) = (&h.doc, h.prim, &h.pos, &h.tris);
    let n = pos.len();
    let target = |name: &str| target_of(&h, name);
    let jaw = target("jawOpen").ok_or_else(|| {
        CliError::new(Exit::Command, "no_jaw_open", format!("primitive {prim} has no jawOpen POSITION target"))
            .hint("pass --prim N for the head primitive; targets are named by /meshes/0/extras/targetNames")
    })?;
    let preset_deltas = |name: &str| -> Option<Vec<[f32; 3]>> {
        let ex = doc.pointer("/meshes/0/extras/hlab_expressions")?.as_array()?;
        let e = ex.iter().find(|e| e.get("name").and_then(Value::as_str) == Some(name))?;
        let mut d = vec![[0f32; 3]; n];
        for (t, wv) in e.get("weights")?.as_object()? {
            let wt = wv.as_f64()? as f32;
            if let Some(td) = target(t) {
                for (a, b) in d.iter_mut().zip(&td) {
                    for k in 0..3 {
                        a[k] += wt * b[k];
                    }
                }
            }
        }
        Some(d)
    };
    // Decimated tiers keep too little of the lip slit: detect on the full
    // head and carry the landmarks over.
    let mouth = match landmarks_from {
        Some(f) => find_mouth(&load_head(f, None)?)?.snap_to(pos),
        None => find_mouth(&h)?,
    };
    let opts = CornerTarget::default();
    let mut poses: Vec<(String, Vec<[f32; 3]>)> = vec![
        ("jaw 0.5".into(), jaw.iter().map(|d| d.map(|x| 0.5 * x)).collect()),
        ("jaw 0.8".into(), jaw.iter().map(|d| d.map(|x| 0.8 * x)).collect()),
    ];
    for name in [preset, "smile"] {
        if let Some(d) = preset_deltas(name) {
            poses.push((name.to_string(), d));
        }
    }
    let mut out = serde_json::Map::new();
    let mut text = format!(
        "{file} prim {prim}: mouth width {:.1} mm\n{:<10} {:>16} {:>14} {:>8} {:>6}\n",
        mouth.width * 1000.0,
        "pose",
        "opening deg L/R",
        "ellipse L/R",
        "min ang",
        "flips"
    );
    for (name, d) in &poses {
        let posed: Vec<[f32; 3]> = pos.iter().zip(d).map(|(p, q)| [p[0] + q[0], p[1] + q[1], p[2] + q[2]]).collect();
        let m = corner_metrics(pos, tris, &posed, &mouth, &opts);
        text += &format!(
            "{:<10} {:>7.1}/{:<8.1} {:>6.3}/{:<7.3} {:>8.2} {:>6}\n",
            name, m.opening_deg[0], m.opening_deg[1], m.ellipse_err[0], m.ellipse_err[1], m.min_angle_deg, m.flips
        );
        out.insert(
            name.clone(),
            json!({
                "opening_deg": [r3(m.opening_deg[0]), r3(m.opening_deg[1])],
                "ellipse_err": [r3(m.ellipse_err[0]), r3(m.ellipse_err[1])],
                "corner_pos_mm": m.corner_pos.iter().map(|p| p.iter().map(|&x| r3(1000.0 * x)).collect::<Vec<_>>()).collect::<Vec<_>>(),
                "patch_min_angle_deg": r3(m.min_angle_deg),
                "patch_flips": m.flips,
                "patch_triangles": m.patch_triangles,
            }),
        );
    }
    let j = json!({
        "file": file,
        "primitive": prim,
        "vertices": n,
        "mouth": {
            "width_mm": r3(mouth.width * 1000.0),
            "corners": mouth.corners,
            "corner_pos_mm": mouth.corner_pos.iter().map(|p| p.iter().map(|&x| r3(1000.0 * x)).collect::<Vec<_>>()).collect::<Vec<_>>(),
        },
        "poses": Value::Object(out),
        "definition": "docs/face-corner-target.md",
    });
    Ok(Out { json: j, text })
}

fn len(a: [f32; 3]) -> f32 {
    (a[0] * a[0] + a[1] * a[1] + a[2] * a[2]).sqrt()
}
