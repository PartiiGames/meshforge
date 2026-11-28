//! W1 machinery on the hlab customer samples: weld, shells, robust Laplacian
//! properties, a heat-type Cholesky solve (maximum principle), BVH sanity.
//!
//! The samples are all-rights-reserved and NOT in the repository. Fetch them
//! with `scripts/fetch-hlab-samples.sh` (into git-ignored `testdata/hlab/`).
//! Without them this test prints a note and passes.
#![cfg(feature = "gltf")]

use meshforge::weights::bvh::Bvh;
use meshforge::weights::laplacian::{robust_laplacian, LaplacianOptions};
use meshforge::weights::solver::{FaerLlt, SpdSolver};
use meshforge::weights::weld::{weld, Shells};
use meshforge::weights::TriMeshRef;
use std::path::PathBuf;

fn samples() -> Vec<PathBuf> {
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../testdata/hlab");
    let Ok(rd) = std::fs::read_dir(&root) else {
        return Vec::new();
    };
    let mut dirs: Vec<PathBuf> = rd
        .filter_map(|d| d.ok())
        .map(|d| d.path())
        .filter(|p| p.is_dir())
        .collect();
    dirs.sort();
    let mut out = Vec::new();
    for d in dirs {
        // Keep the debug-mode test quick: phone and game tiers only.
        for t in ["phone", "game"] {
            let p = d.join(format!("{t}.glb"));
            if p.exists() {
                out.push(p);
            }
        }
    }
    out
}

#[test]
#[allow(clippy::needless_range_loop)] // c indexes both K columns and the mass vector
fn hlab_laplacian_and_heat_solve() {
    let paths = samples();
    if paths.is_empty() {
        eprintln!("SKIP: testdata/hlab not found (run scripts/fetch-hlab-samples.sh)");
        return;
    }
    for p in paths {
        let label = p.display().to_string();
        let scene = meshforge::io::gltf::import(&std::fs::read(&p).unwrap()).unwrap();
        let t = scene.objects[0].mesh.to_tri_mesh();
        let mesh = TriMeshRef::from(&t);
        mesh.validate().unwrap();
        let w = weld(&mesh, 1e-5);
        assert!(w.num_vertices() <= t.positions.len());
        // Every surviving input vertex maps to a welded vertex at its position.
        for (i, &m) in w.vert_map.iter().enumerate() {
            if m != u32::MAX {
                let a = w.positions[m as usize];
                let b = t.positions[i];
                let d =
                    ((a[0] - b[0]).powi(2) + (a[1] - b[1]).powi(2) + (a[2] - b[2]).powi(2)).sqrt();
                assert!(
                    d <= w.epsilon * 1.0001,
                    "{label}: weld moved vertex {i} by {d}"
                );
            }
        }
        let shells = Shells::new(&w.positions, &w.tris);
        assert!(shells.count() >= 1);

        let lap = robust_laplacian(&w.positions, &w.tris, &LaplacianOptions::default());
        let k = &lap.stiffness;
        let n = w.num_vertices();
        assert!(!lap.stats.flip_limit_hit, "{label}");
        let mut scale = 0f64;
        for (c, &m) in lap.mass.iter().enumerate().take(n) {
            for (r, v) in k.col(c) {
                assert!(v.is_finite(), "{label}");
                assert!(r == c || v <= 0.0, "{label}: positive off-diagonal");
                scale = scale.max(v.abs());
            }
            assert!(m > 0.0, "{label}: zero mass");
        }
        let mut y = vec![0.0; n];
        k.mul_vec(&vec![1.0; n], &mut y);
        assert!(
            y.iter().all(|v| v.abs() <= 1e-12 * scale),
            "{label}: K·1 != 0"
        );
        assert_eq!(k.asymmetry(), 0.0, "{label}");

        // Heat-type solve: (K + M·H) u = M·H·p with p ∈ {0, 1}, H > 0 everywhere
        // (every shell constrained), so u must stay in [0, 1].
        let mut a = k.clone();
        let h: Vec<f64> = lap.mass.iter().map(|m| 1e3 * m).collect();
        a.add_diag(&h);
        let llt = FaerLlt::factor(&a).unwrap_or_else(|e| panic!("{label}: {e}"));
        let mid = w.positions.iter().map(|q| q[1]).sum::<f32>() / n as f32;
        let mut u: Vec<f64> = (0..n)
            .map(|v| if w.positions[v][1] > mid { h[v] } else { 0.0 })
            .collect();
        llt.solve_in_place(&mut u, 1);
        let (lo, hi) = u
            .iter()
            .fold((f64::MAX, f64::MIN), |(a, b), &x| (a.min(x), b.max(x)));
        assert!(
            lo >= -1e-9 && hi <= 1.0 + 1e-9,
            "{label}: heat solution in [{lo}, {hi}]"
        );

        // Deterministic: a second build is bitwise identical.
        let lap2 = robust_laplacian(&w.positions, &w.tris, &LaplacianOptions::default());
        assert_eq!(lap2.stiffness, lap.stiffness, "{label}: nondeterministic");

        // BVH: every welded vertex is on the surface.
        let bvh = Bvh::new(&w.positions, &w.tris);
        for v in (0..n).step_by(97) {
            let hit = bvh.closest_point(w.positions[v], f32::INFINITY).unwrap();
            assert!(
                hit.dist2 <= 1e-10,
                "{label}: vertex {v} off surface by {}",
                hit.dist2.sqrt()
            );
        }
        eprintln!(
            "{label}: {} tris, {} welded verts, {} shells, {:?}",
            t.num_triangles(),
            n,
            shells.count(),
            lap.stats
        );
    }
}
