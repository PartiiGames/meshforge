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
//! return a skinned glb plus a JSON report. With `decimate` (full and
//! `weights-lod`), `decimate_glb` simplifies every mesh of a glb. With
//! `cloth` (full and `cloth-only`), `ClothEngine` steps a garment on moving
//! colliders frame by frame, its positions and normals read in place.
#![forbid(unsafe_code)]

#[cfg(feature = "command")]
mod render;
#[cfg(feature = "command")]
mod session;
#[cfg(feature = "command")]
pub use render::RenderData;
#[cfg(feature = "command")]
pub use session::{MeshBuffers, Session};

/// The command API schema as JSON (`meshforge ops --all`): every op with
/// its typed fields, the selector keys, modifiers and error codes.
#[cfg(feature = "command")]
#[wasm_bindgen::prelude::wasm_bindgen]
pub fn ops_schema_json() -> String {
    meshforge::command::schema::ops_schema().to_string()
}

#[cfg(feature = "cloth")]
mod cloth;
#[cfg(feature = "cloth")]
pub use cloth::{cloth_max_frames, cloth_presets_json, ClothEngine};
#[cfg(feature = "cloth")]
mod garment;
#[cfg(feature = "cloth")]
pub use garment::{garment_tshirt, GarmentMesh};
/// Starts the cloth solver's thread pool (`threads` build): call
/// `await initThreadPool(n)` once before stepping.
#[cfg(feature = "threads")]
pub use wasm_bindgen_rayon::init_thread_pool;

#[cfg(any(feature = "weights", feature = "decimate"))]
mod glb;
#[cfg(any(feature = "weights", feature = "decimate"))]
pub use glb::GlbResult;
#[cfg(feature = "decimate")]
mod lod;
#[cfg(feature = "decimate")]
pub use lod::decimate_glb;
#[cfg(feature = "weights")]
mod weights;
#[cfg(feature = "weights")]
pub use weights::{auto_weights_glb, transfer_weights_glb};

/// Bytes of wasm linear memory this module holds (it grows, never shrinks;
/// freed memory is reused). 0 off wasm.
#[wasm_bindgen::prelude::wasm_bindgen]
pub fn wasm_memory_bytes() -> f64 {
    #[cfg(target_arch = "wasm32")]
    {
        (core::arch::wasm32::memory_size(0) * 65536) as f64
    }
    #[cfg(not(target_arch = "wasm32"))]
    {
        0.0
    }
}

/// The meshforge version and the cargo features this wasm was built with,
/// e.g. `"0.1.0 weights,gltf"` for the weights-only build.
#[wasm_bindgen::prelude::wasm_bindgen]
pub fn build_info() -> String {
    let feats: Vec<&str> = [
        ("command", cfg!(feature = "command")),
        ("weights", cfg!(feature = "weights")),
        ("decimate", cfg!(feature = "decimate")),
        (
            "gltf",
            cfg!(any(
                feature = "gltf",
                feature = "weights",
                feature = "decimate",
                feature = "command"
            )),
        ),
        ("uv", cfg!(feature = "uv")),
        ("boolean", cfg!(feature = "boolean")),
        (
            "bevel",
            cfg!(feature = "bevel") || cfg!(feature = "modifiers") || cfg!(feature = "command"),
        ),
        (
            "modifiers",
            cfg!(feature = "modifiers") || cfg!(feature = "command"),
        ),
        ("ttf", cfg!(feature = "ttf")),
        ("cloth", cfg!(feature = "cloth")),
        ("threads", cfg!(feature = "threads")),
    ]
    .into_iter()
    .filter_map(|(n, on)| on.then_some(n))
    .collect();
    format!("{} {}", env!("CARGO_PKG_VERSION"), feats.join(","))
}

// The cloth on WebGPU (feature `gpu`). At the end of the file so the
// build without it compiles exactly as before (panic locations included).
#[cfg(feature = "gpu")]
mod gpu_cloth;
#[cfg(feature = "gpu")]
pub use gpu_cloth::{gpu_cloth_choice, GpuClothEngine};
