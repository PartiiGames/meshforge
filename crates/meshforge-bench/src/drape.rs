//! Inputs of the drape rows (wave 5, S1): a garment or cloth settled onto a
//! body or a prop under gravity (`op: "cloth"`, bench-blender/README.md
//! "Drape rows"). The generators mirror `gen_annulus`, `gen_box` and
//! `gen_obj_zup` in `bench-blender/blender_bench.py`, vertex for vertex.

use crate::{center, f, gen_cube, gen_obj_file, u, Input};
use serde_json::Value;

/// Generators of this module (`None`: not ours).
pub fn gen(name: &str, p: &Value) -> Option<Result<Input, String>> {
    Some(match name {
        // `annulus {rings R, segments s, r_in, r_out, center}`: a flat ring
        // (a poncho with its neck hole) in the plane z = center.z, facing +z.
        // Ring k = 0..=R at radius r_in + (r_out - r_in) k / R holds s
        // vertices k s + j at angle 2 pi j / s; quads [k j, k+1 j, k+1 j+1,
        // k j+1] (j + 1 wraps).
        "annulus" => (|| {
            let (rings, s) = (u(p, "rings")?, u(p, "segments")?);
            if rings == 0 || s < 3 {
                return Err("annulus: rings >= 1 and segments >= 3".into());
            }
            let (r0, r1) = (f(p, "r_in", 0.1), f(p, "r_out", 0.5));
            if !(r0 > 0.0 && r1 > r0) {
                return Err("annulus: 0 < r_in < r_out".into());
            }
            let c = center(p);
            let mut g = Input::new();
            for k in 0..=rings {
                let r = r0 + (r1 - r0) * k as f64 / rings as f64;
                for j in 0..s {
                    let ph = 2.0 * std::f64::consts::PI * j as f64 / s as f64;
                    g.p(c[0] + r * ph.cos(), c[1] + r * ph.sin(), c[2]);
                }
            }
            let v = |k: u32, j: u32| k * s + (j % s);
            for k in 0..rings {
                for j in 0..s {
                    g.face(&[v(k, j), v(k + 1, j), v(k + 1, j + 1), v(k, j + 1)]);
                }
            }
            Ok(g)
        })(),
        // `box {n, size: [x, y, z], center, rotate_y_deg}`: `cube {n, size:
        // 2}` scaled by size / 2 per axis, turned about +Y by rotate_y_deg
        // (default 0; x' = x cos + z sin, z' = -x sin + z cos), then moved
        // to center.
        "box" => (|| {
            let n = p.get("n").and_then(Value::as_u64).unwrap_or(1) as u32;
            let s = p
                .get("size")
                .and_then(Value::as_array)
                .filter(|a| a.len() == 3)
                .ok_or("box: size [x, y, z] missing")?;
            let s: Vec<f64> = s.iter().map(|x| x.as_f64().unwrap_or(0.0)).collect();
            if s.iter().any(|&x| x.is_nan() || x <= 0.0) {
                return Err("box: every size must be > 0".into());
            }
            let c = center(p);
            let (sn, cs) = f(p, "rotate_y_deg", 0.0).to_radians().sin_cos();
            let mut g = gen_cube(n, 2.0)?;
            for q in &mut g.pos {
                let l: [f64; 3] = std::array::from_fn(|k| q[k] as f64 * s[k] / 2.0);
                let r = [l[0] * cs + l[2] * sn, l[1], -l[0] * sn + l[2] * cs];
                for k in 0..3 {
                    q[k] = (r[k] + c[k]) as f32;
                }
            }
            Ok(g)
        })(),
        // `obj_zup {path, offset}`: an OBJ from the repository (Y up, like
        // the CC0 body) turned Z up, (x, y, z) -> (x, -z, y), then moved by
        // offset. Front (+Z in the file) becomes -Y.
        "obj_zup" => (|| {
            let path = p.get("path").and_then(Value::as_str).ok_or("obj_zup: path missing")?;
            let o: [f64; 3] = std::array::from_fn(|i| {
                p.get("offset")
                    .and_then(Value::as_array)
                    .and_then(|a| a.get(i))
                    .and_then(Value::as_f64)
                    .unwrap_or(0.0)
            });
            let mut g = gen_obj_file(path)?;
            // gen_obj_file rounded to f32; the OBJ's decimals are re-read
            // in f64 so both sides round once.
            let raw = obj_positions(path)?;
            if raw.len() != g.pos.len() {
                return Err(format!("obj_zup: {path}: vertex count changed"));
            }
            for (q, r) in g.pos.iter_mut().zip(&raw) {
                *q = [
                    (r[0] + o[0]) as f32,
                    (-r[2] + o[1]) as f32,
                    (r[1] + o[2]) as f32,
                ];
            }
            Ok(g)
        })(),
        _ => return None,
    })
}

/// The `v` lines of a repository OBJ, in f64.
fn obj_positions(path: &str) -> Result<Vec<[f64; 3]>, String> {
    let root = crate::REPO_ROOT.get().cloned().unwrap_or_default();
    let full = root.join(path);
    let text = std::fs::read_to_string(&full).map_err(|e| format!("{}: {e}", full.display()))?;
    let mut out = Vec::new();
    for line in text.lines() {
        let mut it = line.split_whitespace();
        if it.next() == Some("v") {
            let c: Vec<f64> = it
                .take(3)
                .map(|x| x.parse::<f64>().map_err(|e| e.to_string()))
                .collect::<Result<_, _>>()?;
            if c.len() != 3 {
                return Err(format!("{path}: short vertex line"));
            }
            out.push([c[0], c[1], c[2]]);
        }
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn annulus_counts_and_facing() {
        let g = gen("annulus", &json!({"rings": 3, "segments": 8, "r_in": 0.1, "r_out": 0.4, "center": [0.0, 0.0, 1.0]}))
            .unwrap()
            .unwrap();
        assert_eq!(g.pos.len(), 32);
        let m = g.mesh().unwrap();
        assert_eq!(m.num_faces(), 24);
        // Faces up (+z): the first quad's corners turn counter-clockwise.
        let (a, b, c) = (g.pos[0], g.pos[8], g.pos[9]);
        let n = (b[0] - a[0]) * (c[1] - a[1]) - (b[1] - a[1]) * (c[0] - a[0]);
        assert!(n > 0.0, "{n}");
        assert!(gen("annulus", &json!({"rings": 3, "segments": 8, "r_in": 0.5, "r_out": 0.4})).unwrap().is_err());
    }

    #[test]
    fn box_is_scaled_and_moved() {
        let g = gen("box", &json!({"size": [0.4, 0.2, 0.6], "center": [1.0, 0.0, 0.3]})).unwrap().unwrap();
        assert_eq!(g.pos.len(), 8);
        assert_eq!(g.pos[0], [0.8, -0.1, 0.0]);
        assert_eq!(g.pos[7], [1.2, 0.1, 0.6]);
        assert!(gen("box", &json!({"size": [0.4, 0.0, 0.6]})).unwrap().is_err());
    }
}
