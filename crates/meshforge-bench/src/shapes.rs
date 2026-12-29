//! The 0.3.0 cases of meshforge-bench: shape builders (`revolve`, `loft`,
//! `sweep_pipe`, `helix_tube`, `text`), `array` and STL (`stl_export`,
//! `stl_import`), plus the reference meshes `bench-quality` measures both
//! tools against.
//!
//! The parameter builders (`vase_profile`, `loft_sections`,
//! `torus_knot_path`, `helix_at`, `stl_bytes`) mirror the functions of the
//! same names in `bench-blender/blender_bench.py` (the reference
//! definitions; README "New ops" describes them in words).
//!
//! References are built here, in f64, by code independent of the op under
//! test, except `text` (no outline is known apart from the font, so its
//! reference is our own build at 8x the curve resolution; README says so).

use crate::{f, timed, u, Input, Runner};
use meshforge::helix::{helix_tube, HelixOptions};
use meshforge::io::stl::{export_stl, export_stl_to, import_stl_owned, StlOptions};
use meshforge::modifiers::{array, ArrayMode, ArrayOptions};
use meshforge::ops::{
    loft, revolve, sweep, LoftOptions, LoftSection, RevolveAxis, RevolveOptions, SweepOptions,
};
use meshforge::text::{build_text, Align, Font, TextOptions, TtfFont, VAlign};
use meshforge::{Mesh, Point3};
use serde_json::{json, Value};
use std::f64::consts::PI;

/// Ops this module implements.
pub const OPS: &[&str] = &[
    "revolve",
    "loft",
    "sweep_pipe",
    "helix_tube",
    "text",
    "array",
    "stl_export",
    "stl_import",
];

// ---------------------------------------------------------------------------
// Parameters (mirrors of blender_bench.py)
// ---------------------------------------------------------------------------

/// `[(r, y)]`: a pole at (0, 0), `n + 1` points `r(t) = r0 + amp sin(2π waves t)
/// + slope t` at `y = height t` (`t = i / n`), a pole at (0, height).
pub fn vase_profile(p: &Value) -> Result<Vec<[f64; 2]>, String> {
    let n = u(p, "n")?;
    let h = f(p, "height", 2.0);
    let mut pts = vec![[0.0, 0.0]];
    for i in 0..=n {
        let t = i as f64 / n as f64;
        pts.push([
            f(p, "r0", 0.6)
                + f(p, "amp", 0.0) * (2.0 * PI * f(p, "waves", 1.0) * t).sin()
                + f(p, "slope", 0.0) * t,
            h * t,
        ]);
    }
    pts.push([0.0, h]);
    Ok(pts)
}

/// `[(x, z)]` of a closed section, point `k` at angle `2πk/n` from +x towards
/// +z: `circle`, or `square` (the circle pushed out radially onto
/// `|x|, |z| <= 1`).
fn section_points(shape: &str, n: u32) -> Result<Vec<[f64; 2]>, String> {
    (0..n)
        .map(|k| {
            let a = 2.0 * PI * k as f64 / n as f64;
            let (s, c) = a.sin_cos();
            match shape {
                "circle" => Ok([c, s]),
                "square" => {
                    let m = c.abs().max(s.abs());
                    Ok([c / m, s / m])
                }
                o => Err(format!("unknown loft section shape {o}")),
            }
        })
        .collect()
}

/// One loft section: points `(x, z)`, height `y`, scale `s`; a point maps
/// to `(x s, y, z s)`.
pub type Section = (Vec<[f64; 2]>, f64, f64);

/// The case's sections, in order.
pub fn loft_sections(p: &Value) -> Result<Vec<Section>, String> {
    let n = u(p, "points")?;
    p["sections"]
        .as_array()
        .ok_or("op_params.sections missing")?
        .iter()
        .map(|s| {
            Ok((
                section_points(s["shape"].as_str().unwrap_or("?"), n)?,
                f(s, "y", 0.0),
                f(s, "scale", 1.0),
            ))
        })
        .collect()
}

/// Point of the (p, q) torus knot at parameter `t`.
fn knot_at(p: &Value, t: f64) -> [f64; 3] {
    let (kp, kq) = (f(p, "p", 2.0), f(p, "q", 3.0));
    let (big, r) = (f(p, "R", 1.0), f(p, "r", 0.4));
    let w = big + r * (kq * t).cos();
    [w * (kp * t).cos(), w * (kp * t).sin(), r * (kq * t).sin()]
}

/// Closed torus knot, `points` samples `t = 2πi / points`.
pub fn torus_knot_path(p: &Value) -> Result<Vec<[f64; 3]>, String> {
    let n = u(p, "points")?;
    Ok((0..n)
        .map(|i| knot_at(p, 2.0 * PI * i as f64 / n as f64))
        .collect())
}

/// meshforge's helix (Y up, right-handed, no taper) at `s` in [0, 1]
/// (blender_bench.py's `helix_path` samples it at `s = i / segments`).
fn helix_at(p: &Value, s: f64) -> [f64; 3] {
    let (big, pitch, turns) = (f(p, "radius", 1.0), f(p, "pitch", 0.3), f(p, "turns", 1.0));
    let th = 2.0 * PI * turns * s;
    [big * th.cos(), pitch * turns * s, -big * th.sin()]
}

fn p32(p: [f64; 3]) -> Point3 {
    p.map(|x| x as f32)
}

/// Fan triangulation from each face's first corner.
fn fan(g: &Input) -> Vec<[u32; 3]> {
    let mut t = Vec::new();
    for w in g.offsets.windows(2) {
        let f = &g.corners[w[0] as usize..w[1] as usize];
        for j in 1..f.len() - 1 {
            t.push([f[0], f[j], f[j + 1]]);
        }
    }
    t
}

/// `stl_file` input: the inner generator's mesh, fan-triangulated.
pub fn stl_input(g: &Input) -> Input {
    let mut out = Input::new();
    out.pos = g.pos.clone();
    for t in fan(g) {
        out.face(&t);
    }
    out
}

/// Binary STL of a triangle input: the fixed header
/// `"meshforge-bench stl input"` padded with spaces to 80 bytes, zero facet
/// normals, attribute 0 (blender_bench.py's `stl_bytes`).
pub fn stl_bytes(tri: &Input) -> Vec<u8> {
    let mut b = b"meshforge-bench stl input".to_vec();
    b.resize(80, b' ');
    let n = tri.offsets.len() - 1;
    b.extend_from_slice(&(n as u32).to_le_bytes());
    for w in tri.offsets.windows(2) {
        b.extend_from_slice(&[0u8; 12]);
        for &v in &tri.corners[w[0] as usize..w[1] as usize] {
            for x in tri.pos[v as usize] {
                b.extend_from_slice(&x.to_le_bytes());
            }
        }
        b.extend_from_slice(&[0u8; 2]);
    }
    b
}

// ---------------------------------------------------------------------------
// Ops
// ---------------------------------------------------------------------------

fn shape_extra(m: &Mesh, warnings: &[String]) -> Value {
    json!({
        "closed": m.boundary_loops().is_empty() && m.validate().is_ok(),
        "signed_volume": crate::signed_volume(m),
        "warnings": warnings,
    })
}

fn circle(n: u32, r: f64) -> Vec<[f32; 2]> {
    (0..n)
        .map(|k| {
            let (s, c) = (2.0 * PI * k as f64 / n as f64).sin_cos();
            [(r * c) as f32, (r * s) as f32]
        })
        .collect()
}

fn font_path(p: &Value) -> Result<std::path::PathBuf, String> {
    let root = crate::REPO_ROOT.get().cloned().unwrap_or_default();
    Ok(root.join(p["font"].as_str().ok_or("op_params.font missing")?))
}

pub fn load_font(p: &Value) -> Result<Font, String> {
    let path = font_path(p)?;
    let bytes = std::fs::read(&path).map_err(|e| format!("{}: {e}", path.display()))?;
    Ok(Font::Ttf(TtfFont::parse(bytes).map_err(|e| e.to_string())?))
}

pub fn text_options(p: &Value, curve_segments: u32) -> TextOptions {
    TextOptions {
        size: f(p, "cap_height", 1.0) as f32,
        depth: f(p, "depth", 0.2) as f32,
        align: Align::Left,
        valign: VAlign::Baseline,
        curve_segments,
        ..TextOptions::default()
    }
}

fn text_mesh(text: &str, font: &Font, o: &TextOptions) -> Result<Mesh, String> {
    let b = build_text(text, font, o).map_err(|e| e.to_string())?;
    if !b.missing.is_empty() {
        return Err(format!("font lacks {:?}", b.missing));
    }
    match b.meshes.len() {
        0 => Err("no text mesh".into()),
        1 => Ok(b.meshes.into_iter().next().expect("one mesh")),
        _ => {
            let parts: Vec<&Mesh> = b.meshes.iter().collect();
            meshforge::ops::join_meshes(&parts).map_err(|e| e.to_string())
        }
    }
}

fn array_options(p: &Value) -> Result<ArrayOptions, String> {
    let v3 = |k: &str, d: [f32; 3]| -> [f32; 3] {
        std::array::from_fn(|i| {
            p.get(k)
                .and_then(|a| a.get(i))
                .and_then(Value::as_f64)
                .map_or(d[i], |x| x as f32)
        })
    };
    let count = u(p, "count")?;
    let mut o = match p["mode"].as_str() {
        Some("linear") => ArrayOptions::linear(count, v3("offset", [1.0, 0.0, 0.0])),
        Some("radial") => ArrayOptions::radial(
            count,
            v3("axis", [0.0, 0.0, 1.0]),
            f(p, "angle_deg", 360.0) as f32,
            v3("centre", [0.0; 3]),
        ),
        m => return Err(format!("array mode {m:?}: linear or radial")),
    };
    o.merge_distance = f(p, "merge_distance", 0.0) as f32;
    Ok(o)
}

/// The prepared runner of a 0.3.0 op (`None` for other ops).
pub fn prepare(op: &str, p: &Value, input: &Value) -> Option<Result<(String, Runner), String>> {
    if !OPS.contains(&op) {
        return None;
    }
    Some(prepare_inner(op, p, input))
}

fn prepare_inner(op: &str, p: &Value, input: &Value) -> Result<(String, Runner), String> {
    match op {
        "revolve" => {
            if p["axis"].as_str().unwrap_or("z") != "z" || f(p, "angle_deg", 360.0) != 360.0 {
                return Err("revolve: only axis z, 360 deg".into());
            }
            let prof: Vec<[f32; 2]> = vase_profile(&p["profile"])?
                .iter()
                .map(|q| [q[0] as f32, q[1] as f32])
                .collect();
            let opts = RevolveOptions {
                segments: u(p, "segments")?,
                angle_deg: 360.0,
                axis: RevolveAxis::Z,
                closed: false,
                caps: true,
                sharp: None,
            };
            Ok((
                "meshforge::ops::revolve (axis Z, full turn)".into(),
                Box::new(move |_| {
                    let (t, r) = timed(|| revolve(&prof, &opts));
                    let r = r.map_err(|e| e.to_string())?;
                    let extra = shape_extra(&r.mesh, &r.warnings);
                    Ok((t, r.mesh, extra))
                }),
            ))
        }
        "loft" => {
            let secs: Vec<LoftSection> = loft_sections(p)?
                .into_iter()
                .map(|(pts, y, s)| {
                    LoftSection::at_height(
                        pts.iter().map(|q| [q[0] as f32, q[1] as f32]).collect(),
                        y as f32,
                        s as f32,
                    )
                })
                .collect();
            let opts = LoftOptions {
                caps: p["caps"].as_bool().unwrap_or(true),
            };
            Ok((
                "meshforge::ops::loft".into(),
                Box::new(move |_| {
                    let (t, r) = timed(|| loft(&secs, opts));
                    let r = r.map_err(|e| e.to_string())?;
                    let extra = shape_extra(&r.mesh, &r.warnings);
                    Ok((t, r.mesh, extra))
                }),
            ))
        }
        "sweep_pipe" => {
            let path: Vec<Point3> = torus_knot_path(&p["path"])?.into_iter().map(p32).collect();
            let prof = circle(u(p, "tube_segments")?, f(p, "tube_radius", 0.05));
            Ok((
                "meshforge::ops::sweep (circle profile, closed path, polyline)".into(),
                Box::new(move |_| {
                    let mut o = SweepOptions::new(&prof, &path);
                    o.closed = true;
                    o.caps = false;
                    o.smooth = 0;
                    let (t, r) = timed(|| sweep(&o));
                    let r = r.map_err(|e| e.to_string())?;
                    let mut extra = shape_extra(&r.mesh, &r.warnings);
                    extra["clamped_points"] = json!(r.clamped_points);
                    Ok((t, r.mesh, extra))
                }),
            ))
        }
        "helix_tube" => {
            let o = HelixOptions {
                radius: f(p, "radius", 1.0) as f32,
                pitch: f(p, "pitch", 0.3) as f32,
                turns: f(p, "turns", 1.0) as f32,
                taper: 1.0,
                left_handed: false,
                segments_per_turn: u(p, "segments_per_turn")?,
            };
            let (r, n) = (f(p, "tube_radius", 0.05) as f32, u(p, "tube_segments")?);
            let capped = p["capped"].as_bool().unwrap_or(true);
            Ok((
                "meshforge::helix::helix_tube".into(),
                Box::new(move |_| {
                    let (t, m) = timed(|| helix_tube(&o, r, n, capped));
                    let m = m.map_err(|e| e.to_string())?;
                    let extra = shape_extra(&m, &[]);
                    Ok((t, m, extra))
                }),
            ))
        }
        "text" => {
            // The font is parsed once, untimed (Blender loads it once too).
            let font = load_font(p)?;
            let text = p["text"]
                .as_str()
                .ok_or("op_params.text missing")?
                .to_string();
            let o = text_options(p, u(p, "curve_segments")?);
            Ok((
                "meshforge::text::build_text (TrueType, left / baseline)".into(),
                Box::new(move |_| {
                    let (t, m) = timed(|| text_mesh(&text, &font, &o));
                    let m = m?;
                    let extra = shape_extra(&m, &[]);
                    Ok((t, m, extra))
                }),
            ))
        }
        "array" => {
            let o = array_options(p)?;
            Ok((
                format!(
                    "meshforge::modifiers::array ({})",
                    p["mode"].as_str().unwrap_or("?")
                ),
                Box::new(move |mut m| {
                    let (t, r) = timed(|| array(&mut m, &o));
                    let r = r.map_err(|e| e.to_string())?;
                    let mut extra = shape_extra(&m, &[]);
                    extra["merged"] = json!(r.merged);
                    Ok((t, m, extra))
                }),
            ))
        }
        "stl_export" => Ok((
            "meshforge::io::stl::export_stl_to (streamed to the file)".into(),
            Box::new(move |m| {
                let path = std::env::temp_dir()
                    .join(format!("meshforge-bench-{}.stl", std::process::id()));
                let (t, r) = timed(|| -> Result<usize, String> {
                    let f = std::fs::File::create(&path).map_err(|e| e.to_string())?;
                    export_stl_to(&[&m], false, f).map_err(|e| e.to_string())
                });
                let len = r?;
                let _ = std::fs::remove_file(&path);
                Ok((t, m, json!({ "stl_bytes": len })))
            }),
        )),
        "stl_import" => {
            // The file is written once, untimed; the timed part reads it and
            // imports it, as Blender's operator does.
            let inner = &input["params"]["mesh"];
            let tri = stl_input(&crate::gen_input(inner)?);
            let bytes = stl_bytes(&tri);
            let sha = meshforge_bench::sha256::hex(&bytes);
            let path =
                std::env::temp_dir().join(format!("meshforge-bench-in-{}.stl", std::process::id()));
            std::fs::write(&path, &bytes).map_err(|e| format!("{}: {e}", path.display()))?;
            let opts = StlOptions {
                weld_distance: 0.0,
                ..StlOptions::default()
            };
            Ok((
                "std::fs::read + meshforge::io::stl::import_stl_owned (exact weld)".into(),
                Box::new(move |_| {
                    let (t, r) = timed(|| -> Result<_, String> {
                        let b = std::fs::read(&path).map_err(|e| e.to_string())?;
                        import_stl_owned(b, &opts).map_err(|e| e.to_string())
                    });
                    let (m, rep) = r?;
                    let mut extra = shape_extra(&m, &[]);
                    extra["input_sha256"] = json!(sha);
                    extra["report"] = json!({
                        "triangles": rep.triangles, "vertices": rep.vertices,
                        "degenerate": rep.degenerate, "nonmanifold_edges": rep.nonmanifold_edges,
                        "boundary_edges": rep.boundary_edges,
                    });
                    Ok((t, m, extra))
                }),
            ))
        }
        o => Err(format!("unknown op {o}")),
    }
}

/// The exported file of `stl_export`, recomputed for the mesh dir.
pub fn stl_export_bytes(m: &Mesh) -> Result<Vec<u8>, String> {
    export_stl(&[m], false).map_err(|e| e.to_string())
}

// ---------------------------------------------------------------------------
// References
// ---------------------------------------------------------------------------

/// Polygons in f64, oriented outwards by the signed volume when closed.
struct Poly {
    pos: Vec<[f64; 3]>,
    corners: Vec<u32>,
    offsets: Vec<u32>,
}

impl Poly {
    fn new() -> Self {
        Poly {
            pos: Vec::new(),
            corners: Vec::new(),
            offsets: vec![0],
        }
    }
    fn v(&mut self, p: [f64; 3]) -> u32 {
        self.pos.push(p);
        self.pos.len() as u32 - 1
    }
    fn face(&mut self, c: &[u32]) {
        self.corners.extend_from_slice(c);
        self.offsets.push(self.corners.len() as u32);
    }
    fn volume(&self) -> f64 {
        let mut v = 0.0;
        for w in self.offsets.windows(2) {
            let f = &self.corners[w[0] as usize..w[1] as usize];
            let a = self.pos[f[0] as usize];
            for j in 1..f.len() - 1 {
                let (b, c) = (self.pos[f[j] as usize], self.pos[f[j + 1] as usize]);
                v += (a[0] * (b[1] * c[2] - b[2] * c[1]) - a[1] * (b[0] * c[2] - b[2] * c[0])
                    + a[2] * (b[0] * c[1] - b[1] * c[0]))
                    / 6.0;
            }
        }
        v
    }
    /// Outward (positive volume) and built as a mesh.
    fn mesh(mut self) -> Result<Mesh, String> {
        if self.volume() < 0.0 {
            for w in self.offsets.windows(2) {
                self.corners[w[0] as usize..w[1] as usize].reverse();
            }
        }
        let pos: Vec<Point3> = self.pos.iter().map(|&p| p32(p)).collect();
        Mesh::from_flat_polygons(&pos, &self.corners, &self.offsets)
            .map(|(m, _)| m)
            .map_err(|e| e.to_string())
    }
}

/// Rings of `n` points around a curve, joined by quads (`closed`: the last
/// ring joins the first); returns the first vertex of each ring.
fn tube(
    g: &mut Poly,
    centres: &[[f64; 3]],
    frames: &[([f64; 3], [f64; 3])],
    r: f64,
    n: u32,
    closed: bool,
) -> Vec<u32> {
    let mut first = Vec::new();
    for (c, (a, b)) in centres.iter().zip(frames) {
        first.push(g.pos.len() as u32);
        for k in 0..n {
            let (s, co) = (2.0 * PI * k as f64 / n as f64).sin_cos();
            g.v(std::array::from_fn(|i| c[i] + r * (co * a[i] + s * b[i])));
        }
    }
    let rings = centres.len();
    let segs = if closed { rings } else { rings - 1 };
    for i in 0..segs {
        let (p, q) = (first[i], first[(i + 1) % rings]);
        for k in 0..n {
            let k1 = (k + 1) % n;
            g.face(&[p + k, p + k1, q + k1, q + k]);
        }
    }
    first
}

fn sub3(a: [f64; 3], b: [f64; 3]) -> [f64; 3] {
    [a[0] - b[0], a[1] - b[1], a[2] - b[2]]
}
fn cross3(a: [f64; 3], b: [f64; 3]) -> [f64; 3] {
    [
        a[1] * b[2] - a[2] * b[1],
        a[2] * b[0] - a[0] * b[2],
        a[0] * b[1] - a[1] * b[0],
    ]
}
fn unit(a: [f64; 3]) -> [f64; 3] {
    let l = (a[0] * a[0] + a[1] * a[1] + a[2] * a[2]).sqrt();
    a.map(|x| x / l)
}

/// Frenet frame (normal, binormal) of `curve` at `t` (central differences).
fn frenet(curve: &dyn Fn(f64) -> [f64; 3], t: f64, h: f64) -> ([f64; 3], [f64; 3]) {
    let (a, b, c) = (curve(t - h), curve(t), curve(t + h));
    let d1 = sub3(c, a);
    let d2 = [
        a[0] - 2.0 * b[0] + c[0],
        a[1] - 2.0 * b[1] + c[1],
        a[2] - 2.0 * b[2] + c[2],
    ];
    let tg = unit(d1);
    let bn = unit(cross3(d1, d2));
    (cross3(bn, tg), bn)
}

/// The reference surface of a case, or `None` when the case has none
/// (`quality.reference` not set).
pub fn reference(case: &Value, input: &Mesh) -> Result<Option<Mesh>, String> {
    if case["quality"]["reference"].is_null() {
        return Ok(None);
    }
    let p = &case["op_params"];
    let mesh = match case["op"].as_str().unwrap_or("") {
        "revolve" => {
            // Analytic surface of revolution of the profile polyline, 8192 steps.
            let n = 8192u32;
            let prof = vase_profile(&p["profile"])?;
            let mut g = Poly::new();
            let mut ids: Vec<Vec<u32>> = Vec::new();
            for q in &prof {
                if q[0] == 0.0 {
                    ids.push(vec![g.v([0.0, 0.0, q[1]])]);
                } else {
                    ids.push(
                        (0..n)
                            .map(|k| {
                                let (s, c) = (2.0 * PI * k as f64 / n as f64).sin_cos();
                                g.v([q[0] * c, q[0] * s, q[1]])
                            })
                            .collect(),
                    );
                }
            }
            for w in ids.windows(2) {
                let (a, b) = (&w[0], &w[1]);
                for k in 0..n as usize {
                    let k1 = (k + 1) % n as usize;
                    match (a.len(), b.len()) {
                        (1, 1) => {}
                        (1, _) => g.face(&[a[0], b[k], b[k1]]),
                        (_, 1) => g.face(&[a[k], a[k1], b[0]]),
                        _ => g.face(&[a[k], a[k1], b[k1], b[k]]),
                    }
                }
            }
            g.mesh()?
        }
        "loft" => {
            // Each side quad as an 8 x 8 bilinear patch (the ruled surface
            // whatever diagonal a tool picks), flat caps fanned from their centre.
            let secs = loft_sections(p)?;
            let rings: Vec<Vec<[f64; 3]>> = secs
                .iter()
                .map(|(pts, y, s)| pts.iter().map(|q| [q[0] * s, *y, q[1] * s]).collect())
                .collect();
            let m = 8usize;
            let mut g = Poly::new();
            for w in rings.windows(2) {
                let n = w[0].len();
                for k in 0..n {
                    let k1 = (k + 1) % n;
                    let (a, b, c, d) = (w[0][k], w[0][k1], w[1][k1], w[1][k]);
                    let mut id = vec![0u32; (m + 1) * (m + 1)];
                    for j in 0..=m {
                        for i in 0..=m {
                            let (s, t) = (i as f64 / m as f64, j as f64 / m as f64);
                            id[j * (m + 1) + i] = g.v(std::array::from_fn(|x| {
                                (1.0 - s) * (1.0 - t) * a[x]
                                    + s * (1.0 - t) * b[x]
                                    + s * t * c[x]
                                    + (1.0 - s) * t * d[x]
                            }));
                        }
                    }
                    for j in 0..m {
                        for i in 0..m {
                            let v = |i: usize, j: usize| id[j * (m + 1) + i];
                            g.face(&[v(i, j), v(i + 1, j), v(i + 1, j + 1), v(i, j + 1)]);
                        }
                    }
                }
            }
            if p["caps"].as_bool().unwrap_or(true) {
                // Start cap against the first ring's patches, end cap the other way.
                for (ring, start) in [(&rings[0], true), (&rings[rings.len() - 1], false)] {
                    let n = ring.len() as f64;
                    let c: [f64; 3] =
                        std::array::from_fn(|x| ring.iter().map(|q| q[x]).sum::<f64>() / n);
                    let ci = g.v(c);
                    let ids: Vec<u32> = ring.iter().map(|&q| g.v(q)).collect();
                    for k in 0..ids.len() {
                        let k1 = (k + 1) % ids.len();
                        if start {
                            g.face(&[ci, ids[k1], ids[k]]);
                        } else {
                            g.face(&[ci, ids[k], ids[k1]]);
                        }
                    }
                }
            }
            // Patches are not welded: orient each by the whole's volume.
            g.mesh()?
        }
        "sweep_pipe" => {
            // The tube of radius r around the smooth knot (not the sampled
            // polyline): 8192 rings of 128, Frenet frames (periodic, no seam).
            let kp = p["path"].clone();
            let curve = move |t: f64| knot_at(&kp, t);
            let rings = 8192u32;
            let ts: Vec<f64> = (0..rings)
                .map(|i| 2.0 * PI * i as f64 / rings as f64)
                .collect();
            let centres: Vec<[f64; 3]> = ts.iter().map(|&t| curve(t)).collect();
            let frames: Vec<_> = ts.iter().map(|&t| frenet(&curve, t, 1e-4)).collect();
            let mut g = Poly::new();
            tube(
                &mut g,
                &centres,
                &frames,
                f(p, "tube_radius", 0.05),
                128,
                true,
            );
            g.mesh()?
        }
        "helix_tube" => {
            // The tube around the smooth helix, 1024 rings per turn of 128,
            // Frenet frames, flat caps across the end tangents.
            let hp = p.clone();
            let turns = f(p, "turns", 1.0);
            let curve = move |s: f64| helix_at(&hp, s);
            let rings = (1024.0 * turns).round() as u32;
            let ss: Vec<f64> = (0..=rings).map(|i| i as f64 / rings as f64).collect();
            let centres: Vec<[f64; 3]> = ss.iter().map(|&s| curve(s)).collect();
            let frames: Vec<_> = ss.iter().map(|&s| frenet(&curve, s, 1e-4)).collect();
            let mut g = Poly::new();
            let n = 128u32;
            let first = tube(
                &mut g,
                &centres,
                &frames,
                f(p, "tube_radius", 0.05),
                n,
                false,
            );
            if p["capped"].as_bool().unwrap_or(true) {
                // Start cap against the first ring's quads, end cap the other way.
                let ends = [
                    (first[0], centres[0], true),
                    (first[first.len() - 1], centres[centres.len() - 1], false),
                ];
                for (f0, c, start) in ends {
                    let ci = g.v(c);
                    for k in 0..n {
                        let k1 = (k + 1) % n;
                        if start {
                            g.face(&[ci, f0 + k1, f0 + k]);
                        } else {
                            g.face(&[ci, f0 + k, f0 + k1]);
                        }
                    }
                }
            }
            g.mesh()?
        }
        "text" => {
            let font = load_font(p)?;
            let text = p["text"].as_str().ok_or("op_params.text missing")?;
            let segs = case["quality"]["reference_curve_segments"]
                .as_u64()
                .unwrap_or(64) as u32;
            text_mesh(text, &font, &text_options(p, segs))?
        }
        "array" => {
            // Exact copies, transformed in f64; not welded (same surface).
            let o = array_options(p)?;
            if let ArrayMode::Radial { axis, centre, .. } = o.mode {
                if axis[0] != 0.0 || axis[1] != 0.0 || axis[2] <= 0.0 || centre != [0.0; 3] {
                    return Err(
                        "array reference: radial arrays only about +Z through the origin".into(),
                    );
                }
            }
            let base: Vec<[f64; 3]> = input
                .positions()
                .iter()
                .map(|q| q.map(|x| x as f64))
                .collect();
            let tris = input.to_triangles();
            let mut g = Poly::new();
            for k in 0..o.count {
                let off = g.pos.len() as u32;
                for &q in &base {
                    let r = match o.mode {
                        ArrayMode::Linear { offset } => {
                            std::array::from_fn(|i| q[i] + k as f64 * offset[i] as f64)
                        }
                        ArrayMode::Radial { angle_deg, .. } => {
                            let full = (angle_deg - 360.0).abs() < 1e-6;
                            let step = (angle_deg as f64).to_radians()
                                / if full { o.count } else { o.count - 1 } as f64;
                            let (s, c) = (k as f64 * step).sin_cos();
                            [c * q[0] - s * q[1], s * q[0] + c * q[1], q[2]]
                        }
                    };
                    g.v(r);
                }
                for t in &tris {
                    g.face(&t.map(|v| v + off));
                }
            }
            // Keep the input's orientation (open grids have no volume).
            let pos: Vec<Point3> = g.pos.iter().map(|&q| p32(q)).collect();
            Mesh::from_flat_polygons(&pos, &g.corners, &g.offsets)
                .map(|(m, _)| m)
                .map_err(|e| e.to_string())?
        }
        "stl_import" => input.clone(),
        o => {
            return Err(format!(
                "{o}: quality.reference is set but no reference is defined"
            ))
        }
    };
    Ok(Some(mesh))
}
