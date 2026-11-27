//! Core benchmarks: 1M-face grid build, vertex normals, glb export.
//!
//! `cargo bench -p meshforge --bench core` (add `--features rayon` for the
//! threaded normals path).

use criterion::{black_box, criterion_group, criterion_main, Criterion};
use meshforge::{Mesh, Point3, Scene};

const N: u32 = 1000; // 1000 x 1000 quads = 1M faces

fn grid_input() -> (Vec<Point3>, Vec<[u32; 4]>) {
    let w = N + 1;
    let mut p = Vec::with_capacity((w * w) as usize);
    for j in 0..w {
        for i in 0..w {
            p.push([i as f32, j as f32, ((i * 7 + j * 3) % 5) as f32 * 0.01]);
        }
    }
    let mut f = Vec::with_capacity((N * N) as usize);
    for j in 0..N {
        for i in 0..N {
            let a = j * w + i;
            f.push([a, a + 1, a + 1 + w, a + w]);
        }
    }
    (p, f)
}

fn benches(c: &mut Criterion) {
    let (p, quads) = grid_input();
    let tris: Vec<u32> = quads
        .iter()
        .flat_map(|q| [q[0], q[1], q[2], q[0], q[2], q[3]])
        .collect();
    let mut g = c.benchmark_group("grid_1m");
    g.sample_size(10);
    g.bench_function("from_polygons_1m_quads", |b| {
        b.iter(|| Mesh::from_polygons(black_box(&p), black_box(&quads)).unwrap())
    });
    g.bench_function("from_triangles_2m_tris", |b| {
        b.iter(|| Mesh::from_triangles(black_box(&p), black_box(&tris)).unwrap())
    });
    g.bench_function("primitive_grid_with_uvs", |b| {
        b.iter(|| Mesh::grid(N, N, 10.0, 10.0))
    });
    let m = Mesh::from_polygons(&p, &quads).unwrap();
    g.bench_function("vertex_normals", |b| {
        b.iter(|| black_box(&m).vertex_normals())
    });
    g.bench_function("validate", |b| b.iter(|| black_box(&m).validate().unwrap()));
    #[cfg(feature = "gltf")]
    {
        let scene = Scene::from_mesh("grid", m.clone());
        g.bench_function("glb_export", |b| {
            b.iter(|| meshforge::io::gltf::export_glb(black_box(&scene)).unwrap())
        });
        let uv_scene = Scene::from_mesh("grid", Mesh::grid(N, N, 10.0, 10.0));
        g.bench_function("glb_export_with_uvs", |b| {
            b.iter(|| meshforge::io::gltf::export_glb(black_box(&uv_scene)).unwrap())
        });
        let glb = meshforge::io::gltf::export_glb(&uv_scene).unwrap();
        g.bench_function("glb_import_with_uvs", |b| {
            b.iter(|| meshforge::io::gltf::import(black_box(&glb)).unwrap())
        });
    }
    #[cfg(not(feature = "gltf"))]
    let _ = Scene::new();
    g.finish();
}

criterion_group!(core, benches);
criterion_main!(core);
