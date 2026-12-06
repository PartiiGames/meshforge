//! Texture-bake rows (bench-blender/README.md, "Bake cases"): the `terrain`
//! input generator and the `bake_ao` op.

use meshforge::attr::{AttrData, AttrDomain, UV0};
use meshforge::bake::{bake_ao, AoOptions, BakeImage, BakeSurface};
use meshforge::ops::NormalMode;
use meshforge::Mesh;
use serde_json::{json, Value};

/// Height of the `terrain` generator at `(x, y)` (f64, as in blender_bench.py).
pub fn terrain_z(x: f64, y: f64, amp: f64) -> f64 {
    amp * ((3.0 * x + 0.5).sin() * (2.5 * y).cos()
        + 0.5 * (7.0 * x).sin() * (6.0 * y + 1.0).sin()
        + 0.25 * (11.0 * x - 9.0 * y).cos())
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

/// The untimed-or-timed bake: UVs, surface (smooth normals), AO.
pub fn run_bake(m: &mut Mesh, p: &Value, input: &Value) -> Result<BakeImage, String> {
    let size = input["params"]["size"].as_f64().unwrap_or(2.0) as f32;
    if m.attr(AttrDomain::Corner, UV0).is_none() {
        add_planar_uv(m, size);
    }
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
