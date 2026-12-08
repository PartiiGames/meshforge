//! `hair-look`: the hair look harness. Builds the standard test grooms
//! (short, long straight, curly, ponytail, fur on an animal-shaped mesh),
//! renders turntable views with the strand renderer
//! ([`crate::render::strands`]) and writes each groom with its scene
//! (camera, lights, materials) for the Blender side
//! (`bench-hair-look/blender_hair.py`) to render the same grooms in Cycles.
//!
//! Grooms are procedural and seeded (no external data). Human grooms sit on
//! the synthetic head with clothed shoulders.
//!
//! Groom file (`groom.bin`, little-endian): `MFH1`, u32 strands, u32 points,
//! u32 offsets[strands + 1], f32 positions[points * 3], f32 radius[points],
//! f32 sigma_a[strands * 3].

use crate::error::{write_file, CliError, CliResult, Exit};
use crate::render::png::encode_rgb;
use crate::render::strands::{
    self as hs, sigma_a_from_melanin_amount, Camera, HairMaterial, HairModel, Light, MeshItem, Options, Scene,
    Strands,
};
use crate::Out;
use meshforge::hair::synth::{groom, Style, SynthOptions};
use meshforge::hair::TriSurface;
use meshforge::math::{add, cross, dot, length, normalize, scale, sub, Point3, Vec3};
use meshforge::Mesh;
use serde_json::{json, Value};
use std::time::Instant;

/// Every groom the harness knows.
pub const GROOMS: &[&str] = &["short", "long", "curly", "ponytail", "fur"];

const SKIN: [f32; 3] = [0.62, 0.45, 0.36];
const CLOTH: [f32; 3] = [0.16, 0.22, 0.34];
const FUR_BODY: [f32; 3] = [0.35, 0.22, 0.14];

/// A groom ready to render.
pub struct Groom {
    pub name: String,
    pub offsets: Vec<u32>,
    pub positions: Vec<Point3>,
    pub radius: Vec<f32>,
    pub sigma: Vec<[f32; 3]>,
    pub material: HairMaterial,
    /// Opaque meshes: name, surface, albedo.
    pub meshes: Vec<(String, TriSurface, [f32; 3])>,
    /// Look-at target and framing radius.
    pub target: Point3,
    pub frame: f32,
    /// Melanin and redness used (reported).
    pub melanin: [f32; 2],
}

fn hash(i: u64) -> f32 {
    let mut z = i.wrapping_add(0x9E37_79B9_7F4A_7C15);
    z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
    z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
    z ^= z >> 31;
    (z >> 40) as f32 / (1u64 << 24) as f32
}

/// Resamples a polyline to `n` points evenly by arc length.
fn resample(p: &[Point3], n: usize) -> Vec<Point3> {
    let mut cum = vec![0.0f32];
    for w in p.windows(2) {
        cum.push(cum.last().copied().unwrap_or(0.0) + length(sub(w[1], w[0])));
    }
    let total = *cum.last().unwrap_or(&0.0);
    if p.len() < 2 || total <= 0.0 {
        return p.to_vec();
    }
    let mut out = Vec::with_capacity(n);
    let mut j = 0;
    for k in 0..n {
        let s = total * k as f32 / (n - 1) as f32;
        while j + 2 < cum.len() && cum[j + 1] < s {
            j += 1;
        }
        let seg = (cum[j + 1] - cum[j]).max(1e-9);
        let t = ((s - cum[j]) / seg).clamp(0.0, 1.0);
        out.push(add(p[j], scale(sub(p[j + 1], p[j]), t)));
    }
    out
}

struct Builder {
    offsets: Vec<u32>,
    positions: Vec<Point3>,
    radius: Vec<f32>,
}

impl Builder {
    fn new() -> Self {
        Builder { offsets: vec![0], positions: Vec::new(), radius: Vec::new() }
    }
    /// Adds a strand with radius linear in arc-length fraction.
    fn push(&mut self, pts: &[Point3], root_r: f32, tip_r: f32) {
        if pts.len() < 2 {
            return;
        }
        let n = pts.len();
        for (i, &p) in pts.iter().enumerate() {
            let f = i as f32 / (n - 1) as f32;
            self.positions.push(p);
            self.radius.push(root_r + (tip_r - root_r) * f);
        }
        self.offsets.push(self.positions.len() as u32);
    }
    fn strands(&self) -> usize {
        self.offsets.len() - 1
    }
}

fn mesh_surface(m: &Mesh) -> TriSurface {
    let t = m.to_tri_mesh();
    TriSurface { positions: t.positions, triangles: t.indices.chunks_exact(3).map(|c| [c[0], c[1], c[2]]).collect() }
}

/// Parallel-transport frame along a polyline: (normal, binormal) per point.
fn frames(p: &[Point3]) -> Vec<(Vec3, Vec3)> {
    let n = p.len();
    let tan = |i: usize| normalize(sub(p[(i + 1).min(n - 1)], p[i.saturating_sub(1)]));
    let t0 = tan(0);
    let a = if t0[1].abs() < 0.9 { [0.0, 1.0, 0.0] } else { [1.0, 0.0, 0.0] };
    let mut nrm = normalize(cross(t0, a));
    let mut out = Vec::with_capacity(n);
    for i in 0..n {
        let t = tan(i);
        // Project the previous normal onto the new normal plane.
        nrm = sub(nrm, scale(t, dot(nrm, t)));
        if length(nrm) < 1e-6 {
            nrm = normalize(cross(t, a));
        }
        nrm = normalize(nrm);
        out.push((nrm, cross(t, nrm)));
    }
    out
}

fn human(style: Style, strands: u32) -> (meshforge::hair::synth::SynthGroom, Vec<(String, TriSurface, [f32; 3])>) {
    let g = groom(style, &SynthOptions { strands, per_clump: 12, head_segments: 96 });
    let meshes = vec![("head".to_string(), g.head.clone(), SKIN), ("shoulders".to_string(), g.shoulders.clone(), CLOTH)];
    (g, meshes)
}

/// Builds groom `name` with about `scale_n` times the default strand count.
pub fn build(name: &str, scale_n: f32) -> CliResult<Groom> {
    let sn = |n: f32| ((n * scale_n) as u32).max(50);
    let mut b = Builder::new();
    // `<groom>@m<melanin>r<redness>`: the same groom with another hair
    // colour (held-out colour checks of the renderer against Cycles).
    let (base, colour) = match name.split_once('@') {
        Some((g, c)) => (g, Some(parse_colour(c).ok_or_else(|| {
            CliError::usage(format!("bad hair colour '{c}' in groom '{name}'")).hint("write <groom>@m<melanin>r<redness>, both 0..1, e.g. long@m0.55r0.9")
        })?)),
        None => (name, None),
    };
    let (meshes, target, frame, melanin, mat) = match base {
        "short" => {
            let (g, meshes) = human(Style::Short, sn(40000.0));
            for s in &g.guides.strands {
                b.push(&resample(&s.points, 8), 6.0e-5, 2.5e-5);
            }
            let c = g.center;
            (meshes, add(c, [0.0, -0.02, 0.0]), 0.16, [0.8, 0.25], HairMaterial { roughness: 0.28, ..Default::default() })
        }
        "long" => {
            let (g, meshes) = human(Style::Long, sn(40000.0));
            for s in &g.guides.strands {
                b.push(&resample(&s.points, 32), 5.5e-5, 2.0e-5);
            }
            let c = g.center;
            (meshes, add(c, [0.0, -0.17, 0.0]), 0.36, [0.3, 0.3], HairMaterial { roughness: 0.25, ..Default::default() })
        }
        "curly" => {
            let (g, meshes) = human(Style::CentrePart, sn(25000.0));
            for (i, s) in g.guides.strands.iter().enumerate() {
                let p = resample(&s.points, 96);
                let len: f32 = s.points.windows(2).map(|w| length(sub(w[1], w[0]))).sum();
                let fr = frames(&p);
                let clump = s.clump as u64;
                let ph = hash(clump * 17 + 5) * std::f32::consts::TAU + (hash(i as u64 * 3 + 1) - 0.5) * 0.8;
                let period = 0.03 + 0.008 * hash(clump * 29 + 2);
                let amp = 0.009 + 0.004 * hash(clump * 41 + 7);
                let q: Vec<Point3> = p
                    .iter()
                    .zip(&fr)
                    .enumerate()
                    .map(|(k, (&x, &(nn, bb)))| {
                        let sarc = len * k as f32 / 95.0;
                        let a = amp * (sarc / 0.04).min(1.0);
                        let w = std::f32::consts::TAU * sarc / period + ph;
                        add(x, add(scale(nn, a * w.cos()), scale(bb, a * w.sin())))
                    })
                    .collect();
                b.push(&q, 5.5e-5, 2.0e-5);
            }
            let c = g.center;
            (meshes, add(c, [0.0, -0.09, 0.0]), 0.27, [0.92, 0.15], HairMaterial { roughness: 0.32, radial_roughness: 0.35, ..Default::default() })
        }
        "ponytail" => {
            let (g, meshes) = human(Style::Long, sn(35000.0));
            let c = g.center;
            let r = g.radius;
            let tie_dir = normalize([0.0, 0.3, -0.95]);
            let tie = add(c, scale(tie_dir, r * 1.06));
            for (i, s) in g.guides.strands.iter().enumerate() {
                let root = s.points[0];
                let rd = normalize(sub(root, c));
                // Along the scalp to the tie (slerp of directions).
                let n1 = 12;
                let ang = dot(rd, tie_dir).clamp(-1.0, 1.0).acos();
                let mut pts = Vec::with_capacity(n1 + 24);
                for k in 0..n1 {
                    let t = k as f32 / (n1 - 1) as f32;
                    let d = if ang > 1e-4 {
                        let s0 = ((1.0 - t) * ang).sin() / ang.sin();
                        let s1 = (t * ang).sin() / ang.sin();
                        normalize(add(scale(rd, s0), scale(tie_dir, s1)))
                    } else {
                        rd
                    };
                    let lift = 0.0015 + 0.004 * (t * std::f32::consts::PI).sin() * (1.0 - t) + 0.006 * t * t;
                    pts.push(add(c, scale(d, r + lift)));
                }
                // The tail: a gathered cone falling down the back.
                let a = hash(i as u64 * 7 + 11) * std::f32::consts::TAU;
                let rr = hash(i as u64 * 13 + 3).sqrt();
                let (ox, oz) = (a.cos() * rr, a.sin() * rr);
                let tail = 0.30 + 0.06 * hash(i as u64 * 5 + 9);
                let n2 = 24;
                for k in 1..=n2 {
                    let t = k as f32 / n2 as f32;
                    let spread = 0.006 + 0.03 * t.powf(0.7);
                    let back = -0.035 * (t * 1.7).min(1.0) - 0.012;
                    let p = [
                        tie[0] + ox * spread,
                        tie[1] - tail * t + 0.01 * (1.0 - t),
                        tie[2] + back + oz * spread * 0.7,
                    ];
                    pts.push(p);
                }
                b.push(&resample(&pts, 36), 5.5e-5, 2.0e-5);
            }
            (meshes, add(c, [0.0, -0.1, -0.03]), 0.29, [0.55, 0.85], HairMaterial { roughness: 0.27, ..Default::default() })
        }
        "fur" => {
            let (meshes, target) = creature();
            let all: Vec<&TriSurface> = meshes.iter().map(|m| &m.1).collect();
            // Area-weighted roots over every part.
            let mut tris: Vec<(usize, [u32; 3], f32)> = Vec::new();
            let mut total = 0.0;
            for (mi, m) in all.iter().enumerate() {
                for t in &m.triangles {
                    let (p0, p1, p2) = (m.positions[t[0] as usize], m.positions[t[1] as usize], m.positions[t[2] as usize]);
                    let a = 0.5 * length(cross(sub(p1, p0), sub(p2, p0)));
                    total += a;
                    tris.push((mi, *t, total));
                }
            }
            let n = sn(70000.0);
            for i in 0..n {
                let u = (i as f32 + hash(i as u64 * 3 + 1)) / n as f32 * total;
                let k = tris.partition_point(|x| x.2 < u).min(tris.len() - 1);
                let (mi, t, _) = tris[k];
                let m = all[mi];
                let (p0, p1, p2) = (m.positions[t[0] as usize], m.positions[t[1] as usize], m.positions[t[2] as usize]);
                let (mut b1, mut b2) = (hash(i as u64 * 5 + 2), hash(i as u64 * 7 + 4));
                if b1 + b2 > 1.0 {
                    b1 = 1.0 - b1;
                    b2 = 1.0 - b2;
                }
                let root = add(p0, add(scale(sub(p1, p0), b1), scale(sub(p2, p0), b2)));
                let nrm = normalize(cross(sub(p1, p0), sub(p2, p0)));
                let comb = [-1.0, -0.25, 0.0];
                let combt = normalize(sub(comb, scale(nrm, dot(comb, nrm))));
                let len = 0.014 + 0.012 * hash(i as u64 * 11 + 6);
                let np = 6;
                let mut pts = Vec::with_capacity(np);
                for j in 0..np {
                    let t = j as f32 / (np - 1) as f32;
                    let d = normalize(add(scale(nrm, 1.0 - 0.75 * t), scale(add(combt, [0.0, -0.3 * t, 0.0]), 0.25 + 0.9 * t)));
                    let prev = pts.last().copied().unwrap_or(root);
                    pts.push(if j == 0 { root } else { add(prev, scale(d, len / (np - 1) as f32)) });
                }
                b.push(&pts, 7.0e-5, 1.5e-5);
            }
            (meshes, target, 0.42, [0.45, 0.9], HairMaterial { roughness: 0.4, radial_roughness: 0.4, ..Default::default() })
        }
        other => {
            return Err(CliError::usage(format!("unknown groom '{other}'")).hint(format!("grooms: {}", GROOMS.join(", "))));
        }
    };
    let melanin = colour.unwrap_or(melanin);
    let sigma0 = sigma_a_from_melanin_amount(melanin[0], melanin[1]);
    let n = b.strands();
    // Per-strand colour variation, the same on both renderers.
    let sigma: Vec<[f32; 3]> = (0..n).map(|i| sigma0.map(|s| s * (0.85 + 0.3 * hash(i as u64 * 31 + 17)))).collect();
    Ok(Groom {
        name: name.to_string(),
        offsets: b.offsets,
        positions: b.positions,
        radius: b.radius,
        sigma,
        material: HairMaterial { sigma_a: sigma0, ..mat },
        meshes,
        target,
        frame,
        melanin,
    })
}

/// A four-legged creature from primitives (body, head, snout, ears, legs,
/// tail), facing +X; returns the parts and the look-at target.
fn creature() -> (Vec<(String, TriSurface, [f32; 3])>, Point3) {
    let place = |mut m: Mesh, s: [f32; 3], t: [f32; 3]| {
        for p in m.positions_mut() {
            *p = [p[0] * s[0] + t[0], p[1] * s[1] + t[1], p[2] * s[2] + t[2]];
        }
        mesh_surface(&m)
    };
    let mut parts: Vec<(String, TriSurface, [f32; 3])> = Vec::new();
    let y = 0.30;
    parts.push(("body".into(), place(Mesh::uv_sphere(1.0, 64, 32), [0.24, 0.12, 0.12], [0.0, y, 0.0]), FUR_BODY));
    parts.push(("head".into(), place(Mesh::uv_sphere(1.0, 48, 24), [0.085, 0.08, 0.08], [0.25, y + 0.09, 0.0]), FUR_BODY));
    parts.push(("snout".into(), place(Mesh::uv_sphere(1.0, 32, 16), [0.06, 0.04, 0.045], [0.32, y + 0.065, 0.0]), FUR_BODY));
    for z in [-0.045f32, 0.045] {
        parts.push((format!("ear{z}"), place(Mesh::uv_sphere(1.0, 16, 8), [0.02, 0.04, 0.025], [0.23, y + 0.17, z]), FUR_BODY));
    }
    for (i, (x, z)) in [(0.15f32, -0.07f32), (0.15, 0.07), (-0.15, -0.07), (-0.15, 0.07)].into_iter().enumerate() {
        parts.push((format!("leg{i}"), place(Mesh::capsule(0.035, 0.30, 24, 6), [1.0, 1.0, 1.0], [x, 0.15, z]), FUR_BODY));
    }
    parts.push(("tail".into(), place(Mesh::uv_sphere(1.0, 24, 12), [0.12, 0.03, 0.03], [-0.31, y + 0.06, 0.0]), FUR_BODY));
    (parts, [0.0, 0.26, 0.0])
}

/// Parses `m<melanin>r<redness>` (both in 0..1).
fn parse_colour(c: &str) -> Option<[f32; 2]> {
    let (m, r) = c.strip_prefix('m')?.split_once('r')?;
    let (m, r): (f32, f32) = (m.parse().ok()?, r.parse().ok()?);
    ((0.0..=1.0).contains(&m) && (0.0..=1.0).contains(&r)).then_some([m, r])
}

/// Lights and world shared by both renderers.
pub fn lights() -> (Vec<Light>, [f32; 3]) {
    (
        vec![
            Light { dir: [0.55, 0.75, 0.9], rgb: [3.2, 3.1, 3.0], shadow: true },
            Light { dir: [-0.9, 0.2, 0.5], rgb: [0.6, 0.65, 0.75], shadow: true },
            Light { dir: [-0.2, 0.6, -1.0], rgb: [2.4, 2.4, 2.5], shadow: true },
        ],
        [0.10, 0.105, 0.115],
    )
}

/// Turntable cameras orbiting Y: azimuth 0 looks from +Z (the face of a
/// head), 90 from +X; 10 degrees elevation, 30 degree field of view.
pub fn cameras(g: &Groom, size: usize, azimuths: &[f32]) -> Vec<Camera> {
    let fov = 30.0f32;
    let dist = g.frame / (0.5 * fov.to_radians()).tan();
    azimuths
        .iter()
        .map(|&a| {
            let r = a.to_radians();
            let el = 10.0f32.to_radians();
            let d = [r.sin() * el.cos(), el.sin(), r.cos() * el.cos()];
            Camera { eye: add(g.target, scale(d, dist)), target: g.target, up: [0.0, 1.0, 0.0], fov_deg: fov, width: size, height: size }
        })
        .collect()
}

fn write_obj(path: &str, s: &TriSurface) -> CliResult<()> {
    let mut o = String::with_capacity(s.positions.len() * 40 + s.triangles.len() * 30);
    for p in &s.positions {
        o.push_str(&format!("v {:.6} {:.6} {:.6}\n", p[0], p[1], p[2]));
    }
    for t in &s.triangles {
        o.push_str(&format!("f {} {} {}\n", t[0] + 1, t[1] + 1, t[2] + 1));
    }
    write_file(path, o.as_bytes())
}

fn write_groom(path: &str, g: &Groom) -> CliResult<()> {
    let mut v: Vec<u8> = Vec::with_capacity(16 + g.positions.len() * 16 + g.offsets.len() * 4 + g.sigma.len() * 12);
    v.extend_from_slice(b"MFH1");
    v.extend_from_slice(&((g.offsets.len() - 1) as u32).to_le_bytes());
    v.extend_from_slice(&(g.positions.len() as u32).to_le_bytes());
    for o in &g.offsets {
        v.extend_from_slice(&o.to_le_bytes());
    }
    for p in &g.positions {
        for c in p {
            v.extend_from_slice(&c.to_le_bytes());
        }
    }
    for r in &g.radius {
        v.extend_from_slice(&r.to_le_bytes());
    }
    for s in &g.sigma {
        for c in s {
            v.extend_from_slice(&c.to_le_bytes());
        }
    }
    write_file(path, &v)
}

fn v3(a: [f32; 3]) -> Value {
    json!([a[0], a[1], a[2]])
}

/// `hair-look` options.
pub struct LookArgs {
    pub out_dir: String,
    pub grooms: Vec<String>,
    pub size: usize,
    pub azimuths: Vec<f32>,
    pub strands_scale: f32,
    pub model: HairModel,
    pub ss: usize,
    pub export: bool,
    pub ms: f32,
}

/// Builds, renders and exports every requested groom.
pub fn run(a: &LookArgs) -> CliResult<Out> {
    if !(1..=4).contains(&a.ss) {
        return Err(CliError::usage(format!("--ss {} is out of range", a.ss)).hint("use 1 to 4 sub-samples per pixel side"));
    }
    if a.size == 0 || a.size * a.ss > 8192 {
        return Err(CliError::usage(format!("--size {} x --ss {} is out of range", a.size, a.ss)).hint("keep size x ss between 1 and 8192"));
    }
    let (lts, ambient) = lights();
    // DIAG ONLY (hair-look-diag3): light subset, ambient scale, shadows off.
    let m: u32 = std::env::var("MF_SCENE_L").ok().and_then(|v| v.parse().ok()).unwrap_or(7);
    let nosh = std::env::var("MF_NOSHADOW").is_ok();
    let lts: Vec<_> = lts.into_iter().enumerate().filter(|(i, _)| m & (1 << i) != 0).map(|(_, mut l)| { if nosh { l.shadow = false; } l }).collect();
    let ka: f32 = std::env::var("MF_SCENE_AMB").ok().and_then(|v| v.parse().ok()).unwrap_or(1.0);
    let ambient = ambient.map(|x| x * ka);
    let mut rows = Vec::new();
    let mut text = String::new();
    for name in &a.grooms {
        let t0 = Instant::now();
        let mut g = build(name, a.strands_scale)?;
        g.material.model = a.model;
        let build_ms = t0.elapsed().as_secs_f64() * 1e3;
        let dir = format!("{}/{}", a.out_dir, name);
        std::fs::create_dir_all(&dir).map_err(|e| CliError::new(Exit::Io, "io", format!("{dir}: {e}")))?;
        let cams = cameras(&g, a.size, &a.azimuths);
        let scene = Scene {
            meshes: g.meshes.iter().map(|(_, s, al)| MeshItem { pos: &s.positions, tris: &s.triangles, albedo: *al }).collect(),
            cards: Vec::new(),
            hair: vec![Strands { offsets: &g.offsets, positions: &g.positions, radius: &g.radius, sigma_a: &g.sigma, material: g.material }],
            lights: lts.clone(),
            ambient,
        };
        let opts = Options { ss: a.ss, multiple_scattering: a.ms, ..Default::default() };
        let mut views = Vec::new();
        let prep = hs::Prepared::new(&scene, &opts);
        text.push_str(&format!("{} shadow + dome maps: {:.0} ms\n", g.name, prep.shadow_ms));
        for (k, cam) in cams.iter().enumerate() {
            let t = Instant::now();
            let (rgb, st) = prep.render(cam);
            let ms = t.elapsed().as_secs_f64() * 1e3;
            let png = format!("{dir}/mf_v{k}.png");
            write_file(&png, &encode_rgb(cam.width as u32, cam.height as u32, &rgb))?;
            let grey: Vec<u8> = st.alpha.iter().flat_map(|&a| [a, a, a]).collect();
            write_file(&format!("{dir}/mf_a{k}.png"), &encode_rgb(cam.width as u32, cam.height as u32, &grey))?;
            text.push_str(&format!(
                "{} v{k}: {} strands, {} segments, {:.0} ms (raster + shade {:.0} ms)\n",
                g.name, st.strands, st.segments, ms, st.raster_ms
            ));
            views.push(json!({"png": png, "ms": (ms * 10.0).round() / 10.0,
                "eye": v3(cam.eye), "target": v3(cam.target), "up": v3(cam.up), "fov_deg": cam.fov_deg}));
        }
        if a.export {
            write_groom(&format!("{dir}/groom.bin"), &g)?;
            let mut meshes = Vec::new();
            for (mn, s, al) in &g.meshes {
                let p = format!("{dir}/{mn}.obj");
                write_obj(&p, s)?;
                meshes.push(json!({"obj": format!("{mn}.obj"), "albedo": v3(*al)}));
            }
            let m = &g.material;
            let sc = json!({
                "format": "meshforge-hair-look/1",
                "groom": name,
                "strands": g.offsets.len() - 1,
                "points": g.positions.len(),
                "size": a.size,
                "material": {"sigma_a": v3(m.sigma_a), "roughness": m.roughness, "radial_roughness": m.radial_roughness,
                    "ior": m.ior, "tilt_deg": m.tilt_deg, "melanin": g.melanin[0], "melanin_redness": g.melanin[1]},
                "meshes": meshes,
                "lights": lts.iter().map(|l| json!({"dir": v3(normalize(l.dir)), "rgb": v3(l.rgb), "shadow": l.shadow})).collect::<Vec<_>>(),
                "ambient": v3(ambient),
                "views": views.iter().map(|v| json!({"eye": v["eye"], "target": v["target"], "up": v["up"], "fov_deg": v["fov_deg"]})).collect::<Vec<_>>(),
            });
            write_file(&format!("{dir}/scene.json"), serde_json::to_string_pretty(&sc).unwrap_or_default().as_bytes())?;
        }
        rows.push(json!({"groom": name, "strands": g.offsets.len() - 1, "points": g.positions.len(),
            "maps_ms": (prep.shadow_ms * 10.0).round() / 10.0,
            "build_ms": (build_ms * 10.0).round() / 10.0, "views": views}));
    }
    let j = json!({"format": "meshforge-hair-look-run/1", "size": a.size, "ss": a.ss, "rows": rows});
    write_file(&format!("{}/mf_run.json", a.out_dir), serde_json::to_string_pretty(&j).unwrap_or_default().as_bytes())?;
    Ok(Out { json: j, text })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_groom_builds_small_and_renders() {
        for name in GROOMS {
            let g = build(name, 0.01).unwrap();
            assert!(g.offsets.len() > 10, "{name}");
            assert_eq!(*g.offsets.last().unwrap() as usize, g.positions.len());
            assert_eq!(g.radius.len(), g.positions.len());
            assert_eq!(g.sigma.len(), g.offsets.len() - 1);
            assert!(g.positions.iter().all(|p| p.iter().all(|c| c.is_finite())), "{name}");
        }
        let g = build("short", 0.01).unwrap();
        let cams = cameras(&g, 24, &[0.0]);
        let (lts, ambient) = lights();
        let scene = Scene {
            meshes: g.meshes.iter().map(|(_, s, al)| MeshItem { pos: &s.positions, tris: &s.triangles, albedo: *al }).collect(),
            cards: Vec::new(),
            hair: vec![Strands { offsets: &g.offsets, positions: &g.positions, radius: &g.radius, sigma_a: &g.sigma, material: g.material }],
            lights: lts,
            ambient,
        };
        let (rgb, _) = hs::render(&cams[0], &scene, &Options { ss: 1, shadow_res: 64, dome_res: 16, ..Default::default() });
        assert_eq!(rgb.len(), 24 * 24 * 3);
    }

    #[test]
    fn groom_colour_variants_change_only_the_absorption() {
        let a = build("long", 0.01).unwrap();
        let b = build("long@m0.55r0.9", 0.01).unwrap();
        assert_eq!(a.positions, b.positions);
        assert_eq!(b.melanin, [0.55, 0.9]);
        assert_eq!(b.material.sigma_a, sigma_a_from_melanin_amount(0.55, 0.9));
        assert_ne!(a.sigma, b.sigma);
        for bad in ["long@", "long@m2r0", "long@x0.5r0.5", "long@m0.5", "nope@m0.5r0.5"] {
            assert!(build(bad, 0.01).is_err(), "{bad}");
        }
    }
}
