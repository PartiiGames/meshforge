//! The `hair_fur` bench row's options and textures, shared by
//! meshforge-bench (timed) and bench-quality (rebuilt for the silhouette).

use meshforge::hair_cards::fur::{self, FurOptions};
use serde_json::Value;

/// An alpha texture: texels (row-major, top first), width, height.
pub type Alpha = (Vec<u8>, u32, u32);

/// `hair_fur` options from `op_params` (`layers`, `fur_length` or
/// `length`, `gravity`, `uv_scale`, `fin_min_angle_deg`).
pub fn options(p: &Value) -> FurOptions {
    let f = |k: &str, d: f64| p.get(k).and_then(Value::as_f64).unwrap_or(d) as f32;
    FurOptions {
        layers: p.get("layers").and_then(Value::as_u64).unwrap_or(16) as u32,
        length: f("fur_length", f("length", 0.02) as f64),
        gravity: f("gravity", 0.0),
        uv_scale: f("uv_scale", 4.0),
        fin_min_angle_deg: f("fin_min_angle_deg", 0.0),
    }
}

/// The shell and fin textures' alpha as the `hair_fur` command makes them
/// (`texture_size`, `texture_density`; fins `size x size/2`).
pub fn textures(p: &Value) -> (Alpha, Alpha) {
    let size = p.get("texture_size").and_then(Value::as_u64).unwrap_or(256) as u32;
    let density = p.get("texture_density").and_then(Value::as_f64).unwrap_or(0.5) as f32;
    let (fw, fh) = (size, (size / 2).max(16));
    let shell = fur::shell_texture(size, density, 0.0, [0.35, 0.25, 0.15], 0);
    let fin = fur::fin_texture(fw, fh, (fw / 2).max(8), [0.35, 0.25, 0.15], 0);
    (
        (shell.iter().map(|p| p[3]).collect(), size, size),
        (fin.iter().map(|p| p[3]).collect(), fw, fh),
    )
}
