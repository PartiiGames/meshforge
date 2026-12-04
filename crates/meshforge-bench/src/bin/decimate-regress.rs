//! Decimate regression check without Blender: decimates the CC0 MakeHuman
//! meshes (`testdata/cc0/makehuman`, in memory only: nothing is written or
//! rendered) and a few primitives to fixed ratios with the default options,
//! and prints one line per case: triangles, Hausdorff / mean error against
//! the input, and an FNV-1a hash of the input triangulation and of the result
//! (positions and triangles). Run it on two commits and diff the output: equal
//! hashes mean bit-identical results.
//!
//! ```sh
//! cargo run --release -p meshforge-bench --bin decimate-regress [-- testdata/cc0/makehuman]
//! ```

use meshforge::io::obj::import_obj;
use meshforge::ops::decimate::quality::{compare, QualityOptions};
use meshforge::ops::{decimate, DecimateOptions, DecimateTarget};
use meshforge::Mesh;

fn fnv(h: &mut u64, bytes: &[u8]) {
    for &b in bytes {
        *h ^= b as u64;
        *h = h.wrapping_mul(0x100_0000_01b3);
    }
}

fn mesh_hash(m: &Mesh) -> u64 {
    let mut h = 0xcbf2_9ce4_8422_2325u64;
    for v in m.vertices() {
        for x in m.position(v) {
            fnv(&mut h, &x.to_bits().to_le_bytes());
        }
    }
    for t in m.to_triangles() {
        for i in t {
            fnv(&mut h, &i.to_le_bytes());
        }
    }
    h
}

fn main() {
    let dir = std::env::args()
        .nth(1)
        .unwrap_or_else(|| "testdata/cc0/makehuman".into());
    let mut cases: Vec<(String, Mesh)> = vec![
        ("uv_sphere_64x32".into(), Mesh::uv_sphere(1.0, 64, 32)),
        ("torus_48x24".into(), Mesh::torus(1.0, 0.3, 48, 24)),
        ("cylinder_32".into(), Mesh::cylinder(0.5, 2.0, 32, true)),
        ("capsule_24".into(), Mesh::capsule(0.4, 1.0, 24, 8)),
    ];
    for f in [
        "body_full",
        "body_game",
        "body_phone",
        "shorts",
        "top",
        "base",
    ] {
        let p = format!("{dir}/{f}.obj");
        match std::fs::read(&p) {
            Ok(b) => cases.push((f.into(), import_obj(&b).expect("CC0 OBJ parses"))),
            Err(e) => eprintln!("skip {p}: {e}"),
        }
    }
    let q = QualityOptions {
        samples: 50_000,
        ..Default::default()
    };
    for (name, m0) in &cases {
        println!(
            "{name}: faces {} input-tri-hash {:016x}",
            m0.num_faces(),
            mesh_hash(m0)
        );
        for ratio in [0.5f32, 0.25, 0.1] {
            let mut m = m0.clone();
            let r = decimate(
                &mut m,
                DecimateTarget::Ratio(ratio),
                &DecimateOptions::default(),
            )
            .expect("decimate");
            let qr = compare(m0, &m, &q);
            println!(
                "  ratio {ratio}: tris {} -> {} hausdorff {:.6} mean {:.7} shells {} -> {} hash {:016x}",
                r.triangles_before,
                r.triangles_after,
                qr.hausdorff,
                qr.mean,
                m0.shells().len(),
                m.shells().len(),
                mesh_hash(&m)
            );
        }
    }
}
