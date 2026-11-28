//! wasm-bindgen bindings for meshforge.
//!
//! With the `command` feature (in the default, full build), JavaScript gets a
//! `Session` with the same JSON contract as the native
//! `meshforge::command::Session::apply_json` (see `docs/command-api.md`), plus a
//! JSON-free fast path for previews: `Session::mesh_buffers` returns flat
//! typed arrays ready for a three.js `BufferGeometry`.
//!
//! With the `weights` feature (in both the full and the `weights-only`
//! build), `auto_weights_glb` and `transfer_weights_glb` take glb bytes and
//! return a skinned glb plus a JSON report.
#![forbid(unsafe_code)]

#[cfg(feature = "command")]
mod session;
#[cfg(feature = "command")]
pub use session::{MeshBuffers, Session};

#[cfg(feature = "weights")]
mod weights;
#[cfg(feature = "weights")]
pub use weights::{auto_weights_glb, transfer_weights_glb, WeightsResult};

/// The meshforge version and the cargo features this wasm was built with,
/// e.g. `"0.1.0 command,weights,uv,boolean,bevel,modifiers"`.
#[wasm_bindgen::prelude::wasm_bindgen]
pub fn build_info() -> String {
    let feats: Vec<&str> = [
        ("command", cfg!(feature = "command")),
        ("weights", cfg!(feature = "weights")),
        ("gltf", cfg!(feature = "gltf") || cfg!(feature = "weights") || cfg!(feature = "command")),
        ("uv", cfg!(feature = "uv")),
        ("boolean", cfg!(feature = "boolean")),
        ("bevel", cfg!(feature = "bevel") || cfg!(feature = "modifiers") || cfg!(feature = "command")),
        ("modifiers", cfg!(feature = "modifiers") || cfg!(feature = "command")),
    ]
    .into_iter()
    .filter_map(|(n, on)| on.then_some(n))
    .collect();
    format!("{} {}", env!("CARGO_PKG_VERSION"), feats.join(","))
}
