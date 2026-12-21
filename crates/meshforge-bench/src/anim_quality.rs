//! Animation quality helpers shared by meshforge-bench and bench-quality:
//! a GLB posed at a time through the command session, and the largest
//! distance from one point set to its nearest point in another.

use meshforge::Mesh;
use serde_json::{json, Value};

pub fn b64(data: &[u8]) -> String {
    const A: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut s = String::with_capacity(data.len() / 3 * 4 + 4);
    for c in data.chunks(3) {
        let n = ((c[0] as u32) << 16)
            | ((*c.get(1).unwrap_or(&0) as u32) << 8)
            | *c.get(2).unwrap_or(&0) as u32;
        for k in 0..4 {
            if k <= c.len() {
                s.push(A[((n >> (18 - 6 * k)) & 63) as usize] as char);
            } else {
                s.push('=');
            }
        }
    }
    s
}

/// Every action of `bytes` sampled at `t` through the command session; the
/// posed mesh of its one object.
pub fn posed_at(bytes: &[u8], t: f32) -> Result<Mesh, String> {
    use meshforge::command::Session;
    let mut s = Session::new();
    let b64 = b64(bytes);
    let out: Value = serde_json::from_str(&s.apply_json(
        &json!({"op":"import_gltf","data":b64,"name":"x"}).to_string(),
    ))
    .map_err(|e| e.to_string())?;
    if out["ok"] != true {
        return Err(format!("import_gltf: {}", out["error"]));
    }
    let objs: Vec<String> = out["result"]["created_objects"]
        .as_array()
        .map(|a| a.iter().filter_map(|x| x.as_str().map(String::from)).collect())
        .unwrap_or_default();
    if objs.len() != 1 {
        return Err(format!("expected 1 object, got {objs:?}"));
    }
    let actions: Vec<String> = out["result"]["action"]["actions"]
        .as_array()
        .map(|a| a.iter().filter_map(|x| x.as_str().map(String::from)).collect())
        .unwrap_or_default();
    for a in &actions {
        let r: Value = serde_json::from_str(&s.apply_json(
            &json!({"op":"sample_action","action":a,"time":t}).to_string(),
        ))
        .map_err(|e| e.to_string())?;
        if r["ok"] != true {
            return Err(format!("sample_action {a}: {}", r["error"]));
        }
    }
    let m = s.display_mesh(&objs[0]).ok_or("no display mesh")?;
    Ok((*m).clone())
}


/// For every point of `a`, the distance to the nearest point of `b`; the
/// largest of them. A uniform grid over `b` (about 4 points a cell); the
/// search grows ring by ring until the nearest point found is closer than
/// the ring's inner radius, so the result is exact.
pub fn max_nearest(a: &[[f32; 3]], b: &[[f32; 3]]) -> f64 {
    if a.is_empty() || b.is_empty() {
        return if a.is_empty() { 0.0 } else { f64::INFINITY };
    }
    let mut lo = [f64::MAX; 3];
    let mut hi = [f64::MIN; 3];
    for p in b {
        for k in 0..3 {
            lo[k] = lo[k].min(p[k] as f64);
            hi[k] = hi[k].max(p[k] as f64);
        }
    }
    let ext: Vec<f64> = (0..3).map(|k| (hi[k] - lo[k]).max(1e-9)).collect();
    let vol: f64 = ext.iter().product();
    let cell = (vol / (b.len() as f64 / 4.0)).cbrt().max(ext.iter().cloned().fold(0.0, f64::max) / 512.0);
    let dims: Vec<i64> = (0..3).map(|k| ((ext[k] / cell).floor() as i64 + 1).max(1)).collect();
    let key = |c: [i64; 3]| ((c[0] * dims[1] + c[1]) * dims[2] + c[2]) as usize;
    let cell_of = |p: [f32; 3]| -> [i64; 3] {
        let mut c = [0i64; 3];
        for k in 0..3 {
            c[k] = (((p[k] as f64 - lo[k]) / cell).floor() as i64).clamp(0, dims[k] - 1);
        }
        c
    };
    let n_cells = (dims[0] * dims[1] * dims[2]) as usize;
    let mut start = vec![0u32; n_cells + 1];
    for p in b {
        start[key(cell_of(*p)) + 1] += 1;
    }
    for i in 0..n_cells {
        start[i + 1] += start[i];
    }
    let mut fill = start.clone();
    let mut idx = vec![0u32; b.len()];
    for (i, p) in b.iter().enumerate() {
        let k = key(cell_of(*p));
        idx[fill[k] as usize] = i as u32;
        fill[k] += 1;
    }
    let maxr = dims.iter().cloned().max().unwrap_or(1);
    let mut worst = 0.0f64;
    for p in a {
        let c = cell_of(*p);
        let mut best = f64::INFINITY;
        for r in 0..=maxr {
            for x in c[0] - r..=c[0] + r {
                for y in c[1] - r..=c[1] + r {
                    for z in c[2] - r..=c[2] + r {
                        let on_shell = (x - c[0]).abs() == r || (y - c[1]).abs() == r || (z - c[2]).abs() == r;
                        if !on_shell || x < 0 || y < 0 || z < 0 || x >= dims[0] || y >= dims[1] || z >= dims[2] {
                            continue;
                        }
                        let k = key([x, y, z]);
                        for &i in &idx[start[k] as usize..start[k + 1] as usize] {
                            let q = b[i as usize];
                            let d = (0..3)
                                .map(|j| (p[j] as f64 - q[j] as f64).powi(2))
                                .sum::<f64>()
                                .sqrt();
                            best = best.min(d);
                        }
                    }
                }
            }
            // Every point outside the searched cube is in a cell at least
            // r + 1 cells away, so at least r * cell away (a point off the
            // grid box is clamped to its edge cell: only farther).
            if best <= r as f64 * cell {
                break;
            }
        }
        worst = worst.max(best);
    }
    worst
}

/// Live vertex positions of `m`.
pub fn live_positions(m: &Mesh) -> Vec<[f32; 3]> {
    m.vertices().map(|v| m.position(v)).collect()
}

/// Summary of an exported GLB's animation content: morph targets per
/// primitive, animation channels and samplers by interpolation.
pub fn glb_anim_summary(bytes: &[u8]) -> Value {
    if bytes.len() < 20 {
        return json!({"error": "short"});
    }
    let n = u32::from_le_bytes([bytes[12], bytes[13], bytes[14], bytes[15]]) as usize;
    let Ok(doc) = serde_json::from_slice::<Value>(&bytes[20..(20 + n).min(bytes.len())]) else {
        return json!({"error": "bad json"});
    };
    let targets: usize = doc["meshes"]
        .as_array()
        .map(|ms| {
            ms.iter()
                .filter_map(|m| m["primitives"][0]["targets"].as_array().map(|t| t.len()))
                .sum()
        })
        .unwrap_or(0);
    let mut channels = 0;
    let mut interp = std::collections::BTreeMap::<String, usize>::new();
    let mut keys = 0u64;
    for a in doc["animations"].as_array().into_iter().flatten() {
        channels += a["channels"].as_array().map_or(0, |c| c.len());
        for s in a["samplers"].as_array().into_iter().flatten() {
            *interp
                .entry(s["interpolation"].as_str().unwrap_or("LINEAR").to_string())
                .or_default() += 1;
            keys += doc["accessors"][s["input"].as_u64().unwrap_or(0) as usize]["count"]
                .as_u64()
                .unwrap_or(0);
        }
    }
    json!({"morph_targets": targets, "animations": doc["animations"].as_array().map_or(0, |a| a.len()),
           "channels": channels, "sampler_keys": keys, "interpolation": interp})
}
