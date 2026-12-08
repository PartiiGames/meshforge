//! `texture::cost` bounds the real peak allocation of texture generation,
//! measured with a counting global allocator (so this test lives in its own
//! binary): a near-random recipe whose 8-bit maps do not compress (the PNG
//! phase at its worst), through `generate_texture` (PNG encodes and the
//! copies into session images included), and a triplanar bake onto sparse
//! UVs with many fields (the dilation's scratch).
//!
//! (The `unsafe` here is the test harness's allocator wrapper; the library
//! itself is `#![forbid(unsafe_code)]`.)

#![cfg(all(feature = "command", feature = "texgen"))]

use meshforge::command::Session;
use meshforge::texture::{self, png, Recipe, Surface, SurfaceOptions};
use std::alloc::{GlobalAlloc, Layout, System};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Mutex;

struct Counting;
static CUR: AtomicUsize = AtomicUsize::new(0);
static PEAK: AtomicUsize = AtomicUsize::new(0);
/// The tests measure one at a time.
static ONE: Mutex<()> = Mutex::new(());

unsafe impl GlobalAlloc for Counting {
    unsafe fn alloc(&self, l: Layout) -> *mut u8 {
        let p = unsafe { System.alloc(l) };
        if !p.is_null() {
            let c = CUR.fetch_add(l.size(), Ordering::Relaxed) + l.size();
            PEAK.fetch_max(c, Ordering::Relaxed);
        }
        p
    }
    unsafe fn dealloc(&self, p: *mut u8, l: Layout) {
        unsafe { System.dealloc(p, l) };
        CUR.fetch_sub(l.size(), Ordering::Relaxed);
    }
}

#[global_allocator]
static A: Counting = Counting;

fn measure<T>(f: impl FnOnce() -> T) -> (T, usize) {
    let base = CUR.load(Ordering::Relaxed);
    PEAK.store(base, Ordering::Relaxed);
    let out = f();
    (out, PEAK.load(Ordering::Relaxed).saturating_sub(base))
}

/// Every texel a random cell value: incompressible 8-bit maps.
fn noisy(size: u32) -> serde_json::Value {
    let cell = |seed: u32| serde_json::json!({"pattern":{"type":"voronoi","scale":size,"feature":"cell","seed":seed}});
    let ramp = |c: &str| serde_json::json!([{"pos":0,"color":"#000000"},{"pos":1,"color":c}]);
    serde_json::json!({
        "size": size, "seed": 11, "tileable": true,
        "fields": [
            {"name":"r","layers":[cell(1)]},
            {"name":"g","layers":[cell(2)]},
            {"name":"b","layers":[cell(3)]}
        ],
        "base_color": [
            {"field":"r","ramp":ramp("#ff0000")},
            {"field":"g","ramp":ramp("#00ff00"),"blend":"add"},
            {"field":"b","ramp":ramp("#0000ff"),"blend":"add"}
        ],
        "roughness": {"field":"g"},
        "metallic": {"field":"b"},
        "height": {"field":"r","depth":0.05},
        "normal": {}
    })
}

#[test]
fn generate_texture_peak_within_estimate() {
    let _one = ONE.lock().unwrap();
    let recipe = noisy(512);
    let est = texture::cost(&Recipe::from_json(&recipe.to_string()).unwrap(), None)
        .unwrap()
        .bytes as usize;
    let mut s = Session::new();
    let cmd = serde_json::json!({"op":"generate_texture","name":"n","recipe":recipe}).to_string();
    let (out, peak) = measure(|| s.apply_json(&cmd));
    assert!(out.contains("\"ok\":true"), "{out}");
    // The maps really are incompressible: base colour about 3 B/texel.
    let v: serde_json::Value = serde_json::from_str(&out).unwrap();
    let bc = v["result"]["texture"]["images"][0]["bytes"]
        .as_u64()
        .unwrap();
    assert!(bc > 512 * 512 * 2, "base colour PNG only {bc} bytes");
    eprintln!(
        "tile: peak {peak} B, estimate {est} B ({:.3})",
        peak as f64 / est as f64
    );
    assert!(peak <= est, "peak {peak} > estimate {est}");
}

#[test]
fn triplanar_peak_within_estimate() {
    let _one = ONE.lock().unwrap();
    let size = 512u32;
    // 32 fields, sparse UVs: two small triangles in a mostly empty layout,
    // so the dilation fills most of the image.
    let fields: Vec<serde_json::Value> = (0..32)
        .map(|i| serde_json::json!({"name":format!("f{i}"),"layers":[{"pattern":{"type":"checker","scale":4}}]}))
        .collect();
    let recipe = Recipe::from_json(
        &serde_json::json!({"size":size,"fields":fields,"height":{"field":"f0"},"normal":{}})
            .to_string(),
    )
    .unwrap();
    let positions = [
        [0.0f32, 0.0, 0.0],
        [1.0, 0.0, 0.0],
        [1.0, 1.0, 0.0],
        [0.0, 1.0, 0.0],
    ];
    let normals = [[0.0f32, 0.0, 1.0]; 4];
    let uvs = [[0.10f32, 0.10], [0.18, 0.10], [0.18, 0.18], [0.10, 0.18]];
    let indices = [0u32, 1, 2, 0, 2, 3];
    let surf = Surface {
        positions: &positions,
        normals: &normals,
        uvs: &uvs,
        indices: &indices,
    };
    let opts = SurfaceOptions::default();
    let est = texture::cost(&recipe, Some((&surf, &opts))).unwrap().bytes as usize;
    let (pngs, peak) = measure(|| {
        let t = texture::generate_triplanar(&recipe, &surf, &opts).unwrap();
        let a = png::encode8(&t.maps.base_color, true).unwrap();
        let b = png::encode_normal(t.maps.normal.as_ref().unwrap()).unwrap();
        let c = png::encode_orm(&t.maps).unwrap();
        a.len() + b.len() + c.len()
    });
    assert!(pngs > 0);
    eprintln!(
        "triplanar: peak {peak} B, estimate {est} B ({:.3})",
        peak as f64 / est as f64
    );
    assert!(peak <= est, "peak {peak} > estimate {est}");
}
