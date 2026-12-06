//! Built-in recipes: a starting point for common materials. Each is a
//! normal [`Recipe`]; change `size`, `seed` or any layer before generating.

use super::{Recipe, TexError};

/// Preset names.
pub const NAMES: &[&str] = &[
    "wood", "stone", "brick", "metal", "fabric", "grass", "dirt", "rust", "tiles", "marble",
];

fn json(name: &str) -> Option<&'static str> {
    Some(match name {
        "wood" => include_str!("presets/wood.json"),
        "stone" => include_str!("presets/stone.json"),
        "brick" => include_str!("presets/brick.json"),
        "metal" => include_str!("presets/metal.json"),
        "fabric" => include_str!("presets/fabric.json"),
        "grass" => include_str!("presets/grass.json"),
        "dirt" => include_str!("presets/dirt.json"),
        "rust" => include_str!("presets/rust.json"),
        "tiles" => include_str!("presets/tiles.json"),
        "marble" => include_str!("presets/marble.json"),
        _ => return None,
    })
}

/// The recipe of a preset.
pub fn get(name: &str) -> Result<Recipe, TexError> {
    let s = json(name).ok_or_else(|| {
        TexError(format!(
            "unknown preset {name:?} (have: {})",
            NAMES.join(", ")
        ))
    })?;
    Recipe::from_json(s)
}
