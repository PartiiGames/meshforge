//! Procedural texture rows (`op: "texture"`): meshforge::texture::generate
//! on a recipe (inline `recipe` or a built-in `preset`, with `size` and
//! `seed` overrides). The timed call evaluates every map the recipe asks
//! for into float buffers; PNG encoding is not timed (Blender's bake fills
//! an image buffer and is not saved either).
//!
//! The Blender side (blender_bench.py `TexBake`) builds the same recipe as
//! a shader node tree and bakes it with Cycles (EMIT pass per map).

use meshforge::texture::{generate, maps::seam_error, presets, PbrTextures, Recipe, Texture};
use meshforge::Mesh;
use serde_json::{json, Value};
use std::cell::Cell;

pub type Runner = Box<dyn Fn(Mesh) -> Result<(f64, Mesh, Value), String>>;

/// The case's recipe with overrides applied.
pub fn recipe(p: &Value) -> Result<Recipe, String> {
    let mut r = match (p.get("preset"), p.get("recipe")) {
        (Some(n), None) => {
            presets::get(n.as_str().ok_or("preset must be a string")?).map_err(|e| e.to_string())?
        }
        (None, Some(r)) => serde_json::from_value(r.clone()).map_err(|e| format!("recipe: {e}"))?,
        _ => return Err("texture: give exactly one of preset or recipe".into()),
    };
    if let Some(s) = p.get("size").and_then(Value::as_u64) {
        r.size = s as u32;
        r.height_px = None;
    }
    if let Some(s) = p.get("seed").and_then(Value::as_u64) {
        r.seed = s as u32;
    }
    Ok(r)
}

fn stats(t: &Texture) -> Value {
    let n = t.data.len().max(1) as f64;
    let mean = t.data.iter().map(|&x| x as f64).sum::<f64>() / n;
    let var = t
        .data
        .iter()
        .map(|&x| (x as f64 - mean).powi(2))
        .sum::<f64>()
        / n;
    let s = seam_error(t);
    json!({ "mean": mean, "std": var.sqrt(), "seam_ratio": s.ratio, "seam": s.seam, "interior": s.interior })
}

fn extra(t: &PbrTextures, cold_ms: f64) -> Value {
    let mut e = json!({
        "width": t.base_color.width, "height": t.base_color.height,
        "cold_ms": cold_ms,
        "base_color": stats(&t.base_color),
        "roughness": stats(&t.roughness),
    });
    for (k, m) in [
        ("height", &t.height),
        ("normal", &t.normal),
        ("ao", &t.ao),
        ("wear", &t.wear),
    ] {
        if let Some(m) = m {
            e[k] = stats(m);
        }
    }
    e
}

pub fn prepare(p: &Value) -> Result<(String, Runner), String> {
    let r = recipe(p)?;
    // Fail at prepare time, not inside the clock.
    generate(&Recipe {
        size: 4,
        height_px: None,
        ..r.clone()
    })
    .map_err(|e| e.to_string())?;
    let first = Cell::new(None::<f64>);
    Ok((
        "meshforge::texture::generate".into(),
        Box::new(move |m| {
            // super::timed: the memory pass measures inside it.
            let (t, out) = super::timed(|| generate(&r));
            let out = out.map_err(|e| e.to_string())?;
            let cold = first.get().unwrap_or(t);
            first.set(Some(cold));
            let e = extra(&out, cold);
            Ok((t, m, e))
        }),
    ))
}

/// Raw float image: b"MFTX", u32 width, height, channels (LE), f32 LE data
/// (rows top to bottom, linear values).
pub fn write_texf(path: &std::path::Path, t: &Texture) -> std::io::Result<()> {
    let mut b = Vec::with_capacity(16 + t.data.len() * 4);
    b.extend_from_slice(b"MFTX");
    for v in [t.width, t.height, t.channels] {
        b.extend_from_slice(&v.to_le_bytes());
    }
    for x in &t.data {
        b.extend_from_slice(&x.to_le_bytes());
    }
    std::fs::write(path, b)
}

/// Untimed: regenerates (deterministic) and writes each map as `.texf`
/// plus PNGs for eyeballing.
pub fn dump(dir: &std::path::Path, name: &str, p: &Value) -> Result<(), String> {
    use meshforge::texture::png;
    let r = recipe(p)?;
    let t = generate(&r).map_err(|e| e.to_string())?;
    let io = |e: std::io::Error| format!("{}: {e}", dir.display());
    let pe = |e: meshforge::io::png_encode::PngEncodeError| e.0;
    let w = |k: &str, m: &Texture| write_texf(&dir.join(format!("{name}.{k}.texf")), m).map_err(io);
    w("base_color", &t.base_color)?;
    w("roughness", &t.roughness)?;
    std::fs::write(
        dir.join(format!("{name}.base_color.png")),
        png::encode8(&t.base_color, true).map_err(pe)?,
    )
    .map_err(io)?;
    if let Some(n) = &t.normal {
        w("normal", n)?;
        std::fs::write(
            dir.join(format!("{name}.normal.png")),
            png::encode_normal(n).map_err(pe)?,
        )
        .map_err(io)?;
    }
    if let Some(h) = &t.height {
        w("height", h)?;
    }
    if t.ao.is_some()
        || t.metallic.data.iter().any(|&x| x != 0.0)
        || t.roughness.data.iter().any(|&x| x != 0.5)
    {
        std::fs::write(
            dir.join(format!("{name}.orm.png")),
            png::encode_orm(&t).map_err(pe)?,
        )
        .map_err(io)?;
    }
    Ok(())
}
