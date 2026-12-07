//! Texture-bake rows (bench-blender/README.md, "Bake cases"): the `terrain`
//! input generator and the `bake_ao` op.

use meshforge::attr::{AttrData, AttrDomain, UV0};
use meshforge::bake::{
    bake_ao, bake_normal, AoOptions, BakeImage, BakeSurface, NormalBake, NormalOptions, NormalSpace,
};
use meshforge::ops::NormalMode;
use meshforge::Mesh;
use serde_json::{json, Value};

/// Height of the `terrain` generator at `(x, y)` (f64, as in blender_bench.py):
/// smooth hills of amplitude `amp` plus fine ripples of amplitude `detail`.
pub fn terrain_z(x: f64, y: f64, amp: f64, detail: f64) -> f64 {
    let mut z = amp
        * ((3.0 * x + 0.5).sin() * (2.5 * y).cos()
            + 0.5 * (7.0 * x).sin() * (6.0 * y + 1.0).sin()
            + 0.25 * (11.0 * x - 9.0 * y).cos());
    if detail != 0.0 {
        z += detail * ((40.0 * x).sin() * (37.0 * y).sin() + 0.5 * (90.0 * x + 60.0 * y).sin());
    }
    z
}

/// The `terrain` generator's mesh: an n x n grid of side `size` centred at
/// the origin (vertex `j·(n+1) + i`, quads `[v, v+1, v+1+w, v+w]`).
pub fn terrain_mesh(n: u32, size: f64, amp: f64, detail: f64) -> Result<Mesh, String> {
    let w = n as usize + 1;
    let mut pos = Vec::with_capacity(w * w);
    for j in 0..w {
        for i in 0..w {
            let (x, y) = (-size / 2.0 + size * i as f64 / n as f64, -size / 2.0 + size * j as f64 / n as f64);
            pos.push([x as f32, y as f32, terrain_z(x, y, amp, detail) as f32]);
        }
    }
    let mut corners = Vec::with_capacity(4 * (n * n) as usize);
    let mut offsets = vec![0u32];
    for j in 0..n {
        for i in 0..n {
            let v = j * (n + 1) + i;
            corners.extend_from_slice(&[v, v + 1, v + 1 + n + 1, v + n + 1]);
            offsets.push(corners.len() as u32);
        }
    }
    Mesh::from_flat_polygons(&pos, &corners, &offsets).map(|(m, _)| m).map_err(|e| e.to_string())
}

/// `uv0` for a `terrain` mesh: planar, `u = (x + s/2) / s`,
/// `v = (s/2 − y) / s` (glTF convention; Blender's v is `1 − v`).
pub fn add_planar_uv(m: &mut Mesh, size: f32) {
    let pos = m.positions().to_vec();
    let uvs: Vec<[f32; 2]> = (0..m.halfedge_slots())
        .map(|h| {
            let h = meshforge::HalfEdgeId::new(h as u32);
            if !m.is_halfedge_alive(h) {
                return [0.0; 2];
            }
            let p = pos[m.from_vertex(h).index()];
            [(p[0] + size / 2.0) / size, (size / 2.0 - p[1]) / size]
        })
        .collect();
    m.set_attr(AttrDomain::Corner, UV0, AttrData::Vec2(uvs))
        .expect("corner layer length");
}

/// The `torus_grid` generator: an (n+1) x (m+1) vertex grid wrapped onto a
/// torus (major radius `big_r` around z, minor `small_r`), seams left
/// open (duplicate vertices), vertex `j·(n+1) + i` at angles
/// `u = 2π i / n` (around z), `v = 2π j / m` (around the tube; v = 0 on
/// the outer equator), quads `[v, v+1, v+1+w, v+w]` facing outward.
pub fn torus_grid(n: u32, m: u32, big_r: f64, small_r: f64) -> Result<Mesh, String> {
    let w = n as usize + 1;
    let mut pos = Vec::with_capacity(w * (m as usize + 1));
    for j in 0..=m {
        for i in 0..=n {
            let (u, v) = (std::f64::consts::TAU * i as f64 / n as f64, std::f64::consts::TAU * j as f64 / m as f64);
            let rr = big_r + small_r * v.cos();
            pos.push([(rr * u.cos()) as f32, (rr * u.sin()) as f32, (small_r * v.sin()) as f32]);
        }
    }
    let mut corners = Vec::with_capacity(4 * (n * m) as usize);
    let mut offsets = vec![0u32];
    for j in 0..m {
        for i in 0..n {
            let v = j * (n + 1) + i;
            corners.extend_from_slice(&[v, v + 1, v + 1 + n + 1, v + n + 1]);
            offsets.push(corners.len() as u32);
        }
    }
    Mesh::from_flat_polygons(&pos, &corners, &offsets).map(|(m, _)| m).map_err(|e| e.to_string())
}

/// `uv0` for the bake inputs: planar for `terrain`, the grid indices
/// `(i / n, 1 − j / m)` for `torus_grid` (glTF convention; Blender's v is `j / m`).
pub fn add_input_uv(m: &mut Mesh, input: &Value) {
    if m.attr(AttrDomain::Corner, UV0).is_some() {
        return;
    }
    let p = &input["params"];
    if input["generator"].as_str() == Some("torus_grid") {
        let (n, mm) = (p["n"].as_u64().unwrap_or(1) as u32, p["m"].as_u64().unwrap_or(1) as u32);
        let uvs: Vec<[f32; 2]> = (0..m.halfedge_slots())
            .map(|h| {
                let h = meshforge::HalfEdgeId::new(h as u32);
                if !m.is_halfedge_alive(h) {
                    return [0.0; 2];
                }
                let v = m.from_vertex(h).index() as u32;
                let (i, j) = (v % (n + 1), v / (n + 1));
                [i as f32 / n as f32, 1.0 - j as f32 / mm as f32]
            })
            .collect();
        m.set_attr(AttrDomain::Corner, UV0, AttrData::Vec2(uvs)).expect("corner layer length");
    } else {
        add_planar_uv(m, p["size"].as_f64().unwrap_or(2.0) as f32);
    }
}

/// `bake_curvature`: per-vertex mean curvature baked (signed, `op_params.scale`).
pub fn run_curvature(m: &mut Mesh, p: &Value, input: &Value) -> Result<(BakeImage, f32), String> {
    add_input_uv(m, input);
    let size = p.get("size").and_then(Value::as_u64).unwrap_or(1024) as u32;
    let h = meshforge::bake::vertex_mean_curvature(m);
    let (s, src) = BakeSurface::from_mesh_with_sources(m, UV0, Some(NormalMode::Smooth)).map_err(|e| e.to_string())?;
    let values: Vec<f32> = src.iter().map(|&v| h[v as usize]).collect();
    meshforge::bake::bake_vertex_curvature(
        &s,
        &values,
        size,
        size,
        meshforge::bake::CurvatureMode::Signed,
        p.get("scale").and_then(Value::as_f64).unwrap_or(0.0) as f32,
        p.get("margin").and_then(Value::as_u64).unwrap_or(16) as u32,
    )
    .map_err(|e| e.to_string())
}

/// `bake_thickness`: rays into the surface (`samples`, `distance`, `seed`, `margin`).
pub fn run_thickness(m: &mut Mesh, p: &Value, input: &Value) -> Result<BakeImage, String> {
    add_input_uv(m, input);
    let o = ao_options(p);
    let s = BakeSurface::from_mesh(m, UV0, Some(NormalMode::Smooth)).map_err(|e| e.to_string())?;
    meshforge::bake::bake_thickness(
        &s,
        &meshforge::bake::ThicknessOptions {
            width: o.width,
            height: o.height,
            samples: o.samples,
            distance: o.distance,
            seed: o.seed,
            margin: o.margin,
        },
    )
    .map_err(|e| e.to_string())
}

/// `bake_ao` options from `op_params`.
pub fn ao_options(p: &Value) -> AoOptions {
    let g = |k: &str, d: u64| p.get(k).and_then(Value::as_u64).unwrap_or(d);
    let size = g("size", 1024) as u32;
    AoOptions {
        width: size,
        height: size,
        samples: g("samples", 64) as u32,
        distance: p.get("distance").and_then(Value::as_f64).unwrap_or(1.0) as f32,
        seed: g("seed", 0),
        margin: g("margin", 16) as u32,
    }
}

/// `bake_normal` options from `op_params`.
pub fn normal_options(p: &Value) -> NormalOptions {
    let g = |k: &str, d: u64| p.get(k).and_then(Value::as_u64).unwrap_or(d);
    let f = |k: &str, d: f64| p.get(k).and_then(Value::as_f64).unwrap_or(d) as f32;
    let size = g("size", 1024) as u32;
    NormalOptions {
        width: size,
        height: size,
        space: if p.get("space").and_then(Value::as_str) == Some("object") {
            NormalSpace::Object
        } else {
            NormalSpace::Tangent
        },
        extrusion: f("extrusion", 0.05),
        max_distance: f("max_distance", 0.0),
        samples: g("samples", 1) as u32,
        seed: g("seed", 0),
        margin: g("margin", 16) as u32,
    }
}

/// The high surface of a `bake_normal` case (`op_params.high`: a terrain).
pub fn normal_high(p: &Value, input: &Value) -> Result<BakeSurface, String> {
    let h = &p["high"];
    let size = input["params"]["size"].as_f64().unwrap_or(2.0);
    let m = terrain_mesh(
        h["n"].as_u64().ok_or("op_params.high.n missing")? as u32,
        size,
        h["amp"].as_f64().unwrap_or(0.3),
        h["detail"].as_f64().unwrap_or(0.0),
    )?;
    let t = m.to_tri_mesh();
    Ok(BakeSurface {
        normals: t.normals.clone().unwrap_or_default(),
        tris: t.indices.chunks_exact(3).map(|c| [c[0], c[1], c[2]]).collect(),
        positions: t.positions,
        uvs: Vec::new(),
    })
}

/// The timed normal bake: UVs, low surface (smooth normals), high-to-low.
pub fn run_normal(m: &mut Mesh, p: &Value, input: &Value, high: &BakeSurface) -> Result<NormalBake, String> {
    add_input_uv(m, input);
    let s = BakeSurface::from_mesh(m, UV0, Some(NormalMode::Smooth)).map_err(|e| e.to_string())?;
    bake_normal(&s, &[high], &normal_options(p)).map_err(|e| e.to_string())
}

/// Normal bake summary for the result JSON.
pub fn normal_extra(r: &NormalBake, p: &Value) -> Value {
    let o = normal_options(p);
    json!({
        "width": r.normal.width, "height": r.normal.height, "samples": o.samples,
        "space": if o.space == NormalSpace::Object { "object" } else { "tangent" },
        "extrusion": o.extrusion, "max_distance": o.max_distance,
        "baked_texels": r.normal.baked_texels(), "margin_texels": r.normal.margin_texels(),
        "misses": r.misses,
    })
}

/// The untimed-or-timed bake: UVs, surface (smooth normals), AO.
pub fn run_bake(m: &mut Mesh, p: &Value, input: &Value) -> Result<BakeImage, String> {
    add_input_uv(m, input);
    let s = BakeSurface::from_mesh(m, UV0, Some(NormalMode::Smooth)).map_err(|e| e.to_string())?;
    bake_ao(&s, &[], &ao_options(p)).map_err(|e| e.to_string())
}

/// Image summary for the result JSON.
pub fn image_extra(img: &BakeImage, p: &Value) -> Value {
    let o = ao_options(p);
    let baked = img.baked_texels();
    let mean = img
        .data
        .iter()
        .zip(&img.mask)
        .filter(|(_, &m)| m == meshforge::bake::MASK_BAKED)
        .map(|(&v, _)| v as f64)
        .sum::<f64>()
        / baked.max(1) as f64;
    json!({
        "width": img.width, "height": img.height, "samples": o.samples,
        "distance": o.distance, "margin": o.margin, "baked_texels": baked,
        "margin_texels": img.margin_texels(), "mean_ao": mean,
        "rays": baked as u64 * o.samples as u64,
    })
}

/// Raw little-endian f32 dump `<w u32><h u32><c u32><data><mask u8>` for bench-quality.
pub fn write_raw(path: &std::path::Path, img: &BakeImage) -> std::io::Result<()> {
    let mut b = Vec::with_capacity(12 + img.data.len() * 4 + img.mask.len());
    for v in [img.width, img.height, img.channels as u32] {
        b.extend_from_slice(&v.to_le_bytes());
    }
    for v in &img.data {
        b.extend_from_slice(&v.to_le_bytes());
    }
    b.extend_from_slice(&img.mask);
    std::fs::write(path, b)
}
