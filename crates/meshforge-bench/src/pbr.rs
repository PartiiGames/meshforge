//! The input of the `gltf_roundtrip` cases: a seeded, textured GLB written
//! by meshforge's own exporter (UV sphere, two materials using all five
//! PBR texture maps, a texture transform, an alpha-masked double-sided
//! material, vertex colours). `meshforge-bench --write-inputs DIR` writes
//! it once per run, untimed; both sides read the same file and record its
//! sha256 (README "Textured glTF round trip").

use meshforge::attr::{AttrData, AttrDomain, MATERIAL};
use meshforge::io::gltf::{
    export_glb_with, AlphaMode, ExportOptions, Image, Material, Sampler, TextureRef,
    TextureTransform, WRAP_MIRROR,
};
use meshforge::ops::{paint_vertex_colors, ColorFill, PaintRegion};
use meshforge::{Mesh, Scene};
use serde_json::Value;

/// 8-bit PNG (colour type 2 RGB or 6 RGBA), Sub filter, zlib level 6 via
/// miniz_oxide (MIT OR Zlib OR Apache-2.0).
pub fn png(w: usize, h: usize, channels: usize, px: &[u8]) -> Vec<u8> {
    assert!(channels == 3 || channels == 4);
    assert_eq!(px.len(), w * h * channels);
    let mut table = [0u32; 256];
    for (n, e) in table.iter_mut().enumerate() {
        let mut c = n as u32;
        for _ in 0..8 {
            c = if c & 1 != 0 {
                0xEDB8_8320 ^ (c >> 1)
            } else {
                c >> 1
            };
        }
        *e = c;
    }
    let chunk = |out: &mut Vec<u8>, ty: &[u8; 4], data: &[u8]| {
        out.extend_from_slice(&(data.len() as u32).to_be_bytes());
        let start = out.len();
        out.extend_from_slice(ty);
        out.extend_from_slice(data);
        let mut c = 0xFFFF_FFFFu32;
        for &b in &out[start..] {
            c = table[((c ^ u32::from(b)) & 0xFF) as usize] ^ (c >> 8);
        }
        out.extend_from_slice(&(c ^ 0xFFFF_FFFF).to_be_bytes());
    };
    let stride = w * channels;
    let mut raw = Vec::with_capacity((stride + 1) * h);
    for row in px.chunks_exact(stride) {
        raw.push(1);
        for i in 0..stride {
            let left = if i >= channels { row[i - channels] } else { 0 };
            raw.push(row[i].wrapping_sub(left));
        }
    }
    let z = miniz_oxide::deflate::compress_to_vec_zlib(&raw, 6);
    let mut out = Vec::new();
    out.extend_from_slice(b"\x89PNG\r\n\x1a\n");
    let mut ihdr = Vec::new();
    ihdr.extend_from_slice(&(w as u32).to_be_bytes());
    ihdr.extend_from_slice(&(h as u32).to_be_bytes());
    ihdr.extend_from_slice(&[8, if channels == 4 { 6 } else { 2 }, 0, 0, 0]);
    chunk(&mut out, b"IHDR", &ihdr);
    chunk(&mut out, b"IDAT", &z);
    chunk(&mut out, b"IEND", &[]);
    out
}

/// Smooth seeded value noise in 0..1 (bilinear over a hashed lattice).
fn noise(seed: u32, x: f32, y: f32) -> f32 {
    let h = |i: i32, j: i32| -> f32 {
        let mut v = (i as u32)
            .wrapping_mul(0x9E37_79B1)
            .wrapping_add((j as u32).wrapping_mul(0x85EB_CA77))
            ^ seed.wrapping_mul(0xC2B2_AE3D);
        v ^= v >> 15;
        v = v.wrapping_mul(0x2C1B_3C6D);
        v ^= v >> 12;
        (v & 0xFFFF) as f32 / 65535.0
    };
    let (xi, yi) = (x.floor() as i32, y.floor() as i32);
    let (fx, fy) = (x - xi as f32, y - yi as f32);
    let (sx, sy) = (fx * fx * (3.0 - 2.0 * fx), fy * fy * (3.0 - 2.0 * fy));
    let a = h(xi, yi) + (h(xi + 1, yi) - h(xi, yi)) * sx;
    let b = h(xi, yi + 1) + (h(xi + 1, yi + 1) - h(xi, yi + 1)) * sx;
    a + (b - a) * sy
}

fn fbm(seed: u32, x: f32, y: f32) -> f32 {
    let (mut s, mut amp, mut f) = (0.0, 0.5, 1.0);
    for o in 0..4 {
        s += amp * noise(seed.wrapping_add(o), x * f, y * f);
        amp *= 0.5;
        f *= 2.0;
    }
    s / 0.9375
}

/// A seeded texture of `kind` (0 albedo, 1 normal, 2 ORM, 3 emissive, 4
/// RGBA leaf with cut-outs), `n` x `n`.
fn texture(kind: u32, n: usize, seed: u32) -> Vec<u8> {
    let ch = if kind == 4 { 4 } else { 3 };
    let mut px = vec![0u8; n * n * ch];
    let sc = 8.0 / n as f32;
    let q = |x: f32| (x.clamp(0.0, 1.0) * 255.0 + 0.5) as u8;
    for y in 0..n {
        for x in 0..n {
            let (fx, fy) = (x as f32 * sc, y as f32 * sc);
            let v = fbm(seed + kind * 101, fx, fy);
            let o = (y * n + x) * ch;
            let p: [f32; 4] = match kind {
                0 => [0.35 + 0.4 * v, 0.22 + 0.3 * v, 0.1 + 0.15 * v, 1.0],
                1 => {
                    let e = 1.0 / sc / n as f32;
                    let dx = fbm(seed + 101, fx + e, fy) - v;
                    let dy = fbm(seed + 101, fx, fy + e) - v;
                    let (nx, ny) = (-dx * 4.0, -dy * 4.0);
                    let l = (nx * nx + ny * ny + 1.0).sqrt();
                    [
                        nx / l * 0.5 + 0.5,
                        ny / l * 0.5 + 0.5,
                        1.0 / l * 0.5 + 0.5,
                        1.0,
                    ]
                }
                2 => [
                    0.6 + 0.4 * v,
                    0.3 + 0.6 * (1.0 - v),
                    if v > 0.7 { 1.0 } else { 0.0 },
                    1.0,
                ],
                3 => {
                    let g = if v > 0.75 { (v - 0.75) * 4.0 } else { 0.0 };
                    [g, g * 0.6, g * 0.2, 1.0]
                }
                _ => [
                    0.2 + 0.3 * v,
                    0.5 + 0.4 * v,
                    0.15,
                    if v > 0.45 { 1.0 } else { 0.0 },
                ],
            };
            for c in 0..ch {
                px[o + c] = q(p[c]);
            }
        }
    }
    png(n, n, ch, &px)
}

/// The textured GLB of `params` {segments, rings, texture_size, seed}.
pub fn pbr_glb(params: &Value) -> Result<Vec<u8>, String> {
    let g = |k: &str, d: u64| params.get(k).and_then(Value::as_u64).unwrap_or(d);
    let (seg, rings) = (g("segments", 128) as u32, g("rings", 64) as u32);
    let n = g("texture_size", 512) as usize;
    let seed = g("seed", 7) as u32;
    let mut m = Mesh::uv_sphere(1.0, seg, rings);
    // Material 0 on the upper half, 1 below.
    let mats: Vec<i32> = (0..m.face_slots())
        .map(|f| {
            let f = meshforge::FaceId::new(f as u32);
            if !m.is_face_alive(f) {
                return -1;
            }
            let ys: Vec<f32> = m.face_vertices(f).map(|v| m.position(v)[1]).collect();
            if ys.iter().sum::<f32>() >= 0.0 {
                0
            } else {
                1
            }
        })
        .collect();
    m.set_attr(AttrDomain::Face, MATERIAL, AttrData::I32(mats))
        .map_err(|_| "material layer")?;
    paint_vertex_colors(
        &mut m,
        PaintRegion::All,
        &ColorFill::Linear {
            from: [0.0, -1.0, 0.0],
            to: [0.0, 1.0, 0.0],
            stops: vec![[0.6, 0.6, 0.7, 1.0], [1.0, 1.0, 1.0, 1.0]],
        },
    );
    let names = ["albedo", "normal", "orm", "emissive", "leaf"];
    let images: Vec<Image> = (0..5)
        .map(|k| Image::embedded(names[k as usize], texture(k, n, seed)))
        .collect();
    let t = TextureRef::new;
    let m0 = Material {
        name: "bark".into(),
        base_color: [1.0; 4],
        metallic: 1.0,
        roughness: 1.0,
        base_color_texture: Some(TextureRef {
            transform: Some(TextureTransform {
                offset: [0.25, 0.0],
                rotation: 0.5,
                scale: [2.0, 2.0],
                tex_coord: None,
            }),
            ..t(0)
        }),
        metallic_roughness_texture: Some(t(2)),
        normal_texture: Some(TextureRef { scale: 0.8, ..t(1) }),
        occlusion_texture: Some(TextureRef { scale: 0.9, ..t(2) }),
        emissive_texture: Some(TextureRef {
            sampler: Sampler {
                wrap_s: WRAP_MIRROR,
                ..Sampler::default()
            },
            ..t(3)
        }),
        emissive: [1.0, 0.6, 0.3],
        emissive_strength: 2.0,
        ..Default::default()
    };
    let m1 = Material {
        name: "leaf".into(),
        base_color: [1.0; 4],
        metallic: 0.0,
        roughness: 0.7,
        base_color_texture: Some(t(4)),
        alpha_mode: Some(AlphaMode::Mask),
        alpha_cutoff: 0.4,
        double_sided: true,
        ..Default::default()
    };
    export_glb_with(
        &Scene::from_mesh("textured", m),
        &ExportOptions {
            materials: vec![m0, m1],
            images,
            ..Default::default()
        },
    )
    .map_err(|e| e.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn deterministic_and_complete() {
        let p = serde_json::json!({"segments": 16, "rings": 8, "texture_size": 32, "seed": 3});
        let a = pbr_glb(&p).unwrap();
        assert_eq!(a, pbr_glb(&p).unwrap());
        let set = meshforge::io::gltf::read_material_set(&a, None).unwrap();
        assert_eq!(set.materials.len(), 2);
        assert_eq!(set.images.len(), 5);
        assert!(set.images.iter().all(|i| i.mime_type == "image/png"));
        // The five core maps (no anisotropy map in this input).
        assert!(set.materials[0].textures()[..5].iter().all(Option::is_some));
        let h = meshforge::io::image::sniff(set.images[4].data.as_ref().unwrap()).unwrap();
        assert_eq!((h.width, h.height), (32, 32));
    }
}
