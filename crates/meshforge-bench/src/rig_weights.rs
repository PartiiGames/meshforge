//! Weight-editing rows (bench-blender/README.md "Weight editing"):
//! `weights_normalize`, `weights_limit`, `weights_clean` and
//! `weights_smooth` on the `weights_body` input.
//!
//! `weights_body`: the CC0 MakeHuman body (`testdata/cc0/makehuman`, tier
//! `body_<tier>.obj`) joined with its base layer (`shorts.obj`,
//! `top.obj`), built into one mesh, Catmull-Clark subdivided `subdivide`
//! times (default 0), weighted by `auto_weights` against `skeleton.txt`
//! (default options), then every weight scaled by a per-(vertex, slot)
//! factor in 0.5..1.0 so the sums are no longer 1 (and no weight exceeds 1,
//! which Blender's vertex groups would clamp).
//! `--write-inputs` (or any run, when the file is missing: `inputs.rs`)
//! writes it once (`weights_body_<tier>_s<n>.mfw`, untimed);
//! both sides read that file. Numbers only: never rendered.

use crate::{timed, Input, Runner};
use meshforge::skin_edit::{
    clean_weights, limit_weights, normalize_weights, smooth_weights, WeightEditReport,
};
use meshforge::ops::subdivide_catmull_clark;
use meshforge::weights::{auto_weights_with, AutoWeightsOptions, TriMeshRef};
use meshforge::{Influence, Mesh, Point3, Skeleton, SkinWeights};
use serde_json::{json, Value};
use std::path::{Path, PathBuf};

/// Ops of this module.
pub const OPS: &[&str] = &[
    "weights_normalize",
    "weights_limit",
    "weights_clean",
    "weights_smooth",
    "weights_adjust",
];

const MAGIC: &[u8; 4] = b"MFWT";
const WEIGHTS_MAGIC: &[u8; 4] = b"MFWW";

/// The input file's name for these params.
pub fn input_name(p: &Value) -> String {
    format!(
        "weights_body_{}_s{}.mfw",
        p["tier"].as_str().unwrap_or("full"),
        p["subdivide"].as_u64().unwrap_or(0)
    )
}

fn input_path(p: &Value) -> Result<PathBuf, String> {
    let dir = crate::inputs::dir()?;
    let path = dir.join(input_name(p));
    if !path.exists() {
        return Err(format!(
            "{} not found (meshforge-bench --write-inputs)",
            path.display()
        ));
    }
    Ok(path)
}

fn load_obj(path: &Path, pos: &mut Vec<Point3>, tri: &mut Vec<u32>) -> Result<(), String> {
    let text = std::fs::read_to_string(path).map_err(|e| format!("{}: {e}", path.display()))?;
    let off = pos.len() as u32;
    for l in text.lines() {
        let mut it = l.split_whitespace();
        match it.next() {
            Some("v") => {
                let v: Vec<f32> = it.take(3).filter_map(|x| x.parse().ok()).collect();
                if v.len() != 3 {
                    return Err(format!("{}: bad vertex line {l}", path.display()));
                }
                pos.push([v[0], v[1], v[2]]);
            }
            Some("f") => {
                let f: Vec<u32> = it
                    .filter_map(|x| x.split('/').next()?.parse::<u32>().ok())
                    .map(|i| i - 1 + off)
                    .collect();
                for k in 1..f.len().saturating_sub(1) {
                    tri.extend_from_slice(&[f[0], f[k], f[k + 1]]);
                }
            }
            _ => {}
        }
    }
    Ok(())
}

fn load_skeleton(text: &str) -> Result<Skeleton, String> {
    let mut s = Skeleton::new();
    for l in text.lines() {
        if l.starts_with('#') || l.trim().is_empty() {
            continue;
        }
        let f: Vec<&str> = l.split_whitespace().collect();
        if f.len() < 5 {
            return Err(format!("skeleton.txt: bad line {l}"));
        }
        let parent: i32 = f[1].parse().map_err(|e| format!("skeleton.txt: {e}"))?;
        let mut m = [0f32; 16];
        m[0] = 1.0;
        m[5] = 1.0;
        m[10] = 1.0;
        m[15] = 1.0;
        for c in 0..3 {
            m[12 + c] = f[2 + c].parse().map_err(|e| format!("skeleton.txt: {e}"))?;
        }
        s.add_bone(f[0], (parent >= 0).then_some(parent as u16), m)
            .map_err(|e| e.to_string())?;
    }
    Ok(s)
}

/// The weighted body: (mesh with skin weights, joint names).
fn build_body(root: &Path, p: &Value) -> Result<(Mesh, Vec<String>), String> {
    let d = root.join("testdata/cc0/makehuman");
    let tier = p["tier"].as_str().unwrap_or("full");
    let (mut pos, mut tri) = (Vec::new(), Vec::new());
    for f in [
        format!("body_{tier}.obj"),
        "shorts.obj".into(),
        "top.obj".into(),
    ] {
        load_obj(&d.join(f), &mut pos, &mut tri)?;
    }
    let (mut m, _) = Mesh::from_triangles_with_report(&pos, &tri).map_err(|e| e.to_string())?;
    m.compact();
    let levels = p["subdivide"].as_u64().unwrap_or(0) as u32;
    if levels > 0 {
        subdivide_catmull_clark(&mut m, levels);
        m.compact();
    }
    let skel_text = std::fs::read_to_string(d.join("skeleton.txt"))
        .map_err(|e| format!("{}: {e}", d.display()))?;
    let skel = load_skeleton(&skel_text)?;
    let pos = m.positions().to_vec();
    let tri: Vec<u32> = m.to_triangles().into_iter().flatten().collect();
    let out = auto_weights_with(
        &TriMeshRef::new(&pos, &tri),
        &skel,
        &AutoWeightsOptions::default(),
    )
    .map_err(|e| e.to_string())?;
    if out.weights.len() != m.vertex_slots() {
        return Err("auto_weights: row count differs from the vertices".into());
    }
    let mut w = SkinWeights::new(m.vertex_slots());
    for (v, (j, wt)) in out.weights.iter().enumerate() {
        let mut row = Vec::with_capacity(4);
        for k in 0..4 {
            if wt[k] > 0.0 {
                // A fixed factor in 0.5..1.0 per (vertex, slot).
                let h = ((v as u64 * 4 + k as u64).wrapping_mul(2654435761)) % (1 << 32);
                let s = 0.5 + 0.5 * (h as f64 / 4294967296.0);
                row.push(Influence {
                    bone: j[k],
                    weight: (wt[k] as f64 * s) as f32,
                });
            }
        }
        w.set(v, &row).map_err(|e| e.to_string())?;
    }
    m.set_skin_weights(w).map_err(|_| "skin weight count")?;
    let names = skel.bones.iter().map(|b| b.name.clone()).collect();
    Ok((m, names))
}

/// Writes the input file for `p` into `dir`; returns its name.
pub fn write_input(root: &Path, dir: &Path, p: &Value) -> Result<String, String> {
    let (m, names) = build_body(root, p)?;
    let w = m.skin_weights().ok_or("no weights")?;
    let mut b = Vec::new();
    b.extend_from_slice(MAGIC);
    let faces: Vec<Vec<u32>> = m
        .faces()
        .map(|f| m.face_vertices(f).map(|v| v.raw()).collect())
        .collect();
    let corners: usize = faces.iter().map(|f| f.len()).sum();
    for x in [1, m.vertex_slots(), faces.len(), corners, names.len()] {
        b.extend_from_slice(&(x as u32).to_le_bytes());
    }
    for q in m.positions() {
        for c in q {
            b.extend_from_slice(&c.to_le_bytes());
        }
    }
    for f in &faces {
        b.extend_from_slice(&(f.len() as u32).to_le_bytes());
    }
    for f in &faces {
        for c in f {
            b.extend_from_slice(&c.to_le_bytes());
        }
    }
    for n in &names {
        b.extend_from_slice(&(n.len() as u32).to_le_bytes());
        b.extend_from_slice(n.as_bytes());
    }
    write_rows(&mut b, w);
    let name = input_name(p);
    std::fs::write(dir.join(&name), &b).map_err(|e| e.to_string())?;
    Ok(name)
}

/// Per vertex: count (u8), then (joint u16, weight f32) pairs, joints ascending.
fn write_rows(b: &mut Vec<u8>, w: &SkinWeights) {
    for v in 0..w.len() {
        let mut r: Vec<Influence> = w.get(v).to_vec();
        r.sort_by_key(|i| i.bone);
        b.push(r.len() as u8);
        for i in r {
            b.extend_from_slice(&i.bone.to_le_bytes());
            b.extend_from_slice(&i.weight.to_le_bytes());
        }
    }
}

struct Reader<'a> {
    b: &'a [u8],
    at: usize,
}

impl Reader<'_> {
    fn take(&mut self, n: usize) -> Result<&[u8], String> {
        let s = self
            .b
            .get(self.at..self.at + n)
            .ok_or("weights input: truncated")?;
        self.at += n;
        Ok(s)
    }
    fn u32(&mut self) -> Result<u32, String> {
        Ok(u32::from_le_bytes(self.take(4)?.try_into().unwrap()))
    }
    fn f32(&mut self) -> Result<f32, String> {
        Ok(f32::from_le_bytes(self.take(4)?.try_into().unwrap()))
    }
    fn u16(&mut self) -> Result<u16, String> {
        Ok(u16::from_le_bytes(self.take(2)?.try_into().unwrap()))
    }
}

/// The input: (positions, face sizes, corners, joint names, weights).
#[allow(clippy::type_complexity)]
fn read_input(
    p: &Value,
) -> Result<(Vec<Point3>, Vec<u32>, Vec<u32>, Vec<String>, SkinWeights), String> {
    let path = input_path(p)?;
    let b = std::fs::read(&path).map_err(|e| format!("{}: {e}", path.display()))?;
    let mut r = Reader { b: &b, at: 0 };
    if r.take(4)? != MAGIC {
        return Err(format!("{}: not a weights input", path.display()));
    }
    let _version = r.u32()?;
    let (nv, nf, nc, nj) = (
        r.u32()? as usize,
        r.u32()? as usize,
        r.u32()? as usize,
        r.u32()? as usize,
    );
    let mut pos = Vec::with_capacity(nv);
    for _ in 0..nv {
        pos.push([r.f32()?, r.f32()?, r.f32()?]);
    }
    let sizes = (0..nf).map(|_| r.u32()).collect::<Result<Vec<_>, _>>()?;
    let corners = (0..nc).map(|_| r.u32()).collect::<Result<Vec<_>, _>>()?;
    let mut names = Vec::with_capacity(nj);
    for _ in 0..nj {
        let n = r.u32()? as usize;
        names.push(String::from_utf8_lossy(r.take(n)?).into_owned());
    }
    let mut w = SkinWeights::new(nv);
    for v in 0..nv {
        let n = r.take(1)?[0] as usize;
        let mut row = Vec::with_capacity(n);
        for _ in 0..n {
            row.push(Influence {
                bone: r.u16()?,
                weight: r.f32()?,
            });
        }
        w.set(v, &row).map_err(|e| e.to_string())?;
    }
    Ok((pos, sizes, corners, names, w))
}

/// The `weights_body` generator (positions and polygons; the weights are
/// put on by the op).
pub fn gen(name: &str, p: &Value) -> Option<Result<Input, String>> {
    (name == "weights_body").then(|| {
        let (pos, sizes, corners, _, _) = read_input(p)?;
        let mut g = Input::new();
        g.pos = pos;
        let mut at = 0usize;
        for s in sizes {
            g.face(&corners[at..at + s as usize]);
            at += s as usize;
        }
        Ok(g)
    })
}

fn report(r: &WeightEditReport) -> Value {
    json!({ "vertices": r.vertices, "changed": r.changed, "removed": r.removed,
            "added": r.added, "skipped": r.skipped, "capped": r.capped,
            "unweighted": r.unweighted })
}

/// The ops of this module (`None`: not ours).
pub fn prepare(op: &str, case: &Value, p: &Value) -> Option<Result<(String, Runner), String>> {
    if !OPS.contains(&op) {
        return None;
    }
    Some((|| {
        let ip = &case["input"]["params"];
        let (_, _, _, _, w) = read_input(ip)?;
        let put = move |m: &mut Mesh| -> Result<(), String> {
            if m.vertex_slots() != w.len() || m.num_vertices() != w.len() {
                return Err(format!(
                    "weights_body: the input built {} vertices, the file has {}",
                    m.vertex_slots(),
                    w.len()
                ));
            }
            m.set_skin_weights(w.clone())
                .map_err(|_| "skin weight count".to_string())
        };
        let p = p.clone();
        Ok(match op {
            "weights_normalize" => (
                "meshforge::skin_edit::normalize_weights (every vertex, no locks)".to_string(),
                Box::new(move |mut m: Mesh| {
                    put(&mut m)?;
                    let (t, r) = timed(|| normalize_weights(&mut m, None, &[]));
                    let r = r.ok_or("no weights")?;
                    Ok((t, m, json!({ "report": report(&r) })))
                }) as Runner,
            ),
            "weights_limit" => {
                let limit = p["limit"].as_u64().unwrap_or(4) as usize;
                let normalize = p["normalize"].as_bool().unwrap_or(false);
                (
                    format!("meshforge::skin_edit::limit_weights (limit {limit}, normalize {normalize})"),
                    Box::new(move |mut m: Mesh| {
                        put(&mut m)?;
                        let (t, r) = timed(|| limit_weights(&mut m, None, limit, normalize));
                        let r = r.ok_or("no weights")?;
                        Ok((t, m, json!({ "report": report(&r) })))
                    }) as Runner,
                )
            }
            "weights_clean" => {
                let thr = p["threshold"].as_f64().unwrap_or(0.0) as f32;
                let keep = p["keep_single"].as_bool().unwrap_or(false);
                (
                    format!(
                        "meshforge::skin_edit::clean_weights (threshold {thr}, keep_single {keep})"
                    ),
                    Box::new(move |mut m: Mesh| {
                        put(&mut m)?;
                        let (t, r) = timed(|| clean_weights(&mut m, None, thr, keep, None, false));
                        let r = r.ok_or("no weights")?;
                        Ok((t, m, json!({ "report": report(&r) })))
                    }) as Runner,
                )
            }
            "weights_adjust" => {
                let num = |k: &str, d: f64| p[k].as_f64().unwrap_or(d) as f32;
                let curve = meshforge::skin_edit::WeightCurve {
                    offset: num("offset", 0.0),
                    gain: num("gain", 1.0),
                    invert: false,
                    steps: p["steps"].as_u64().map(|n| n as u32),
                };
                (
                    format!("meshforge::skin_edit::adjust_weights (every joint, {curve:?})"),
                    Box::new(move |mut m: Mesh| {
                        put(&mut m)?;
                        let (t, r) = timed(|| {
                            meshforge::skin_edit::adjust_weights(&mut m, None, None, &curve, false)
                        });
                        let r = r.ok_or("no weights")?;
                        Ok((t, m, json!({ "report": report(&r) })))
                    }) as Runner,
                )
            }
            _ => {
                let factor = p["factor"].as_f64().unwrap_or(0.5) as f32;
                let repeat = p["repeat"].as_u64().unwrap_or(1) as u32;
                (
                    format!("meshforge::skin_edit::smooth_weights (every joint, factor {factor}, repeat {repeat})"),
                    Box::new(move |mut m: Mesh| {
                        put(&mut m)?;
                        let (t, r) = timed(|| smooth_weights(&mut m, None, None, factor, repeat));
                        let r = r.ok_or("no weights")?;
                        Ok((t, m, json!({ "report": report(&r) })))
                    }) as Runner,
                )
            }
        })
    })())
}

/// `<name>.weights.bin`: `MFWW`, vertex count (u32), then per vertex its
/// influences (see `write_rows`).
pub fn dump(dir: &Path, name: &str, out: &Mesh) -> Result<(), String> {
    let w = out.skin_weights().ok_or("no skin weights on the result")?;
    let mut b = Vec::new();
    b.extend_from_slice(WEIGHTS_MAGIC);
    b.extend_from_slice(&(w.len() as u32).to_le_bytes());
    write_rows(&mut b, w);
    std::fs::write(dir.join(format!("{name}.weights.bin")), b).map_err(|e| e.to_string())
}
