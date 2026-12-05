//! Repeated small extrudes on one big mesh, with the shipped CLI's allocator
//! setting (the same `alloc.rs`; `MESHFORGE_BENCH_RETAIN=0` for glibc's
//! defaults). A 512x512 quad grid (263k vertices); `rounds` times: a fresh
//! copy (untimed), then `calls` single-face extrudes on spread-out faces,
//! each timed. Prints `EXTRUDE-REPEAT median_us_per_call=... p90=...` and
//! the SHA-256 of the last result, so builds can be compared for identical
//! output.
//!
//! usage: extrude-repeat [calls=300] [rounds=5]
use meshforge::ops::extrude_faces;
use meshforge::{FaceId, Mesh};
use std::time::Instant;

#[path = "../../../meshforge-cli/src/alloc.rs"]
mod alloc;

fn grid(n: u32) -> Mesh {
    let w = n + 1;
    let mut pos = Vec::with_capacity((w * w) as usize);
    for j in 0..=n {
        for i in 0..=n {
            pos.push([
                -1.0 + 2.0 * i as f32 / n as f32,
                -1.0 + 2.0 * j as f32 / n as f32,
                0.0,
            ]);
        }
    }
    let mut corners = Vec::with_capacity(4 * (n * n) as usize);
    let mut offsets = vec![0u32];
    for j in 0..n {
        for i in 0..n {
            let v = j * w + i;
            corners.extend_from_slice(&[v, v + 1, v + 1 + w, v + w]);
            offsets.push(corners.len() as u32);
        }
    }
    Mesh::from_flat_polygons(&pos, &corners, &offsets)
        .expect("grid")
        .0
}

/// SHA-256 of the result as meshforge-bench writes result meshes (.mfbq).
fn digest(m: &Mesh) -> String {
    let path = std::env::temp_dir().join(format!("extrude-repeat-{}.mfbq", std::process::id()));
    meshforge_bench::meshfile::MeshFile::from_mesh(m, None, None)
        .write(&path)
        .expect("write result");
    let bytes = std::fs::read(&path).expect("read result");
    let _ = std::fs::remove_file(&path);
    meshforge_bench::sha256::hex(&bytes)
}

fn main() {
    let allocator = alloc::configure("MESHFORGE_BENCH_RETAIN");
    let mut args = std::env::args().skip(1);
    let calls: usize = args.next().and_then(|s| s.parse().ok()).unwrap_or(300);
    let rounds: usize = args.next().and_then(|s| s.parse().ok()).unwrap_or(5);
    let n = 512u32;
    let base = grid(n);
    let nf = (n * n) as usize;
    let mut us = Vec::with_capacity(calls * rounds);
    let mut last = None;
    for _ in 0..rounds {
        let mut m = base.clone();
        for k in 0..calls {
            // Spread-out faces, never adjacent to an earlier one.
            let f = FaceId::new(((k * 7919 * 3 + 1031) % nf) as u32);
            let t = Instant::now();
            extrude_faces(&mut m, &[f], 0.05).expect("extrude");
            us.push(t.elapsed().as_secs_f64() * 1e6);
        }
        last = Some(m);
    }
    us.sort_by(|a, b| a.partial_cmp(b).unwrap());
    let m = last.expect("rounds >= 1");
    println!(
        "EXTRUDE-REPEAT calls={calls} rounds={rounds} median_us_per_call={:.1} p90={:.1} max={:.1} faces={} sha256={} allocator={allocator:?}",
        us[us.len() / 2],
        us[us.len() * 9 / 10],
        us[us.len() - 1],
        m.num_faces(),
        digest(&m)
    );
}
