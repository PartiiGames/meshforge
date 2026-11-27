//! Laplacian property tests (design §9, W1).

use super::*;
use crate::weights::solver::{FaerLlt, SpdSolver};
use crate::weights::testmesh::{area, grid, hem, icosphere, Rng};
use crate::Mesh;

fn uv_sphere(seg: u32, rings: u32) -> (Vec<Point3>, Vec<[u32; 3]>) {
    let t = Mesh::uv_sphere(1.0, seg, rings).to_tri_mesh();
    // to_tri_mesh splits at UV seams? No: positions are shared unless corner
    // normals differ, and uv_sphere has no corner normals.
    let w = crate::weights::weld::weld(&crate::weights::TriMeshRef::from(&t), 1e-6);
    (w.positions, w.tris)
}

/// Meshes that break the plain cotan Laplacian.
type Case = (&'static str, Vec<Point3>, Vec<[u32; 3]>);

fn nasty_meshes() -> Vec<Case> {
    let mut v = Vec::new();
    let (p, f) = uv_sphere(48, 12); // long thin triangles at the poles
    v.push(("uv sphere", p, f));
    let (p, f) = grid(12, 12, 0.95, 7); // obtuse and sliver triangles, open boundary
    v.push(("jittered grid", p, f));
    let (p, f) = hem(16);
    v.push(("hem (3-face edges, flipped lining)", p, f));
    // Zero-area and duplicate triangles plus a disconnected sliver strip.
    let (mut p, mut f) = grid(6, 6, 0.0, 1);
    let base = p.len() as u32;
    p.extend([
        [2.0, 0.0, 0.0],
        [3.0, 0.0, 0.0],
        [4.0, 0.0, 0.0],
        [3.0, 1e-7, 0.0],
    ]);
    f.push([base, base + 1, base + 3]); // near-zero area
    f.push([base + 1, base + 2, base + 3]);
    f.push([base, base + 1, base + 2]); // exactly zero area (collinear)
    f.push(f[0]); // duplicate triangle
    f.push([f[5][0], f[5][2], f[5][1]]); // duplicate with flipped winding
    v.push(("degenerate + duplicates + components", p, f));
    // Random triangle soup on a sphere: lots of non-manifold edges.
    let (p, mut f) = icosphere(2);
    let mut rng = Rng(99);
    let nf = f.len();
    for _ in 0..60 {
        let t = f[(rng.next() * nf as f64) as usize];
        let o = (rng.next() * p.len() as f64) as u32;
        if !t.contains(&o) {
            f.push([t[0], t[1], o]);
        }
    }
    v.push(("icosphere + random fins", p, f));
    v
}

fn check_properties(name: &str, p: &[Point3], f: &[[u32; 3]]) -> Laplacian {
    let l = robust_laplacian(p, f, &LaplacianOptions::default());
    let k = &l.stiffness;
    let n = p.len();
    assert_eq!(k.n(), n);
    // Symmetric, exactly.
    assert_eq!(k.asymmetry(), 0.0, "{name}: asymmetric");
    // Off-diagonal weights are non-negative (entries ≤ 0) and finite.
    let mut scale = 0f64;
    for c in 0..n {
        for (r, v) in k.col(c) {
            assert!(v.is_finite(), "{name}: non-finite entry");
            if r != c {
                assert!(v <= 0.0, "{name}: K[{r},{c}] = {v} > 0");
            }
            scale = scale.max(v.abs());
        }
    }
    // Constants in the null space: K·1 = 0.
    let ones = vec![1.0; n];
    let mut y = vec![0.0; n];
    k.mul_vec(&ones, &mut y);
    let worst = y.iter().fold(0f64, |a, &b| a.max(b.abs()));
    assert!(worst <= 1e-12 * scale.max(1.0), "{name}: |K·1| = {worst}");
    // PSD: xᵀKx ≥ 0 for random x.
    let mut rng = Rng(3);
    for _ in 0..5 {
        let x: Vec<f64> = (0..n).map(|_| rng.next() - 0.5).collect();
        k.mul_vec(&x, &mut y);
        let q: f64 = x.iter().zip(&y).map(|(a, b)| a * b).sum();
        assert!(q >= -1e-12 * scale, "{name}: xᵀKx = {q}");
    }
    // Mass: positive on used vertices; total equals the (mollified) area.
    let mut used = vec![false; n];
    for t in f {
        for &v in t {
            used[v as usize] = true;
        }
    }
    for v in 0..n {
        assert!(!used[v] || l.mass[v] > 0.0, "{name}: zero mass at {v}");
    }
    let total: f64 = l.mass.iter().sum();
    // Mollification gives an exactly collinear triangle of length L an area of
    // about L²·sqrt(δ/L), so allow a little slack.
    let a = area(p, f);
    assert!(
        (total - a).abs() <= 5e-3 * a + 1e-9,
        "{name}: mass {total} vs area {a}"
    );
    // SPD with a mass shift: Cholesky succeeds and solves accurately.
    let mut a_shift = k.clone();
    let shift: Vec<f64> = l
        .mass
        .iter()
        .map(|m| 1e-3 * m + if *m == 0.0 { 1.0 } else { 0.0 })
        .collect();
    a_shift.add_diag(&shift);
    let llt = FaerLlt::factor(&a_shift).unwrap_or_else(|e| panic!("{name}: {e}"));
    let b: Vec<f64> = (0..n).map(|i| (i % 7) as f64 - 3.0).collect();
    let mut x = b.clone();
    llt.solve_in_place(&mut x, 1);
    a_shift.mul_vec(&x, &mut y);
    // Backward error: residual relative to ‖A‖·‖x‖ + ‖b‖ (slivers make A
    // badly conditioned, so the forward residual alone says little).
    let res = y
        .iter()
        .zip(&b)
        .map(|(p, q)| (p - q).abs())
        .fold(0.0, f64::max);
    let bmax = b.iter().fold(0f64, |a, v| a.max(v.abs()));
    let xmax = x.iter().fold(0f64, |a, v| a.max(v.abs()));
    let amax = (0..n)
        .map(|c| a_shift.col(c).map(|e| e.1.abs()).sum::<f64>())
        .fold(0.0, f64::max);
    assert!(
        res <= 1e-12 * (amax * xmax + bmax),
        "{name}: residual {res}"
    );
    l
}

#[test]
fn robust_properties_on_nasty_meshes() {
    for (name, p, f) in nasty_meshes() {
        let plain = cotan_laplacian(&p, &f);
        let plain_neg = (0..p.len())
            .flat_map(|c| plain.stiffness.col(c).filter(move |&(r, _)| r != c))
            .filter(|&(_, v)| !(v <= 0.0))
            .count();
        let l = check_properties(name, &p, &f);
        // The plain operator really is broken on these inputs (so the test means something).
        assert!(plain_neg > 0, "{name}: plain cotan had no negative weights");
        assert!(
            l.stats.flips > 0 || l.stats.mollify_shift > 0.0,
            "{name}: nothing to repair?"
        );
        eprintln!(
            "{name}: {:?} (plain cotan: {plain_neg} bad weights)",
            l.stats
        );
    }
}

#[test]
fn hem_counts_nonmanifold_edges() {
    let (p, f) = hem(16);
    let l = robust_laplacian(&p, &f, &LaplacianOptions::default());
    assert_eq!(l.stats.nonmanifold_edges, 16);
    assert_eq!(l.stats.boundary_edges, 3 * 16);
}

#[test]
fn matches_cotan_on_delaunay_input() {
    // A regular grid is already Delaunay: the robust operator must equal the plain one.
    let (p, f) = grid(8, 8, 0.0, 1);
    let r = robust_laplacian(&p, &f, &LaplacianOptions::default());
    let c = cotan_laplacian(&p, &f);
    assert_eq!(r.stats.mollify_shift, 0.0);
    for col in 0..p.len() {
        let a: Vec<_> = r.stiffness.col(col).filter(|e| e.1 != 0.0).collect();
        let b: Vec<_> = c.stiffness.col(col).filter(|e| e.1.abs() > 1e-12).collect();
        assert_eq!(a.len(), b.len(), "col {col}");
        for (x, y) in a.iter().zip(&b) {
            assert_eq!(x.0, y.0);
            assert!((x.1 - y.1).abs() < 1e-9, "col {col}: {x:?} vs {y:?}");
        }
    }
    for v in 0..p.len() {
        assert!((r.mass[v] - c.mass[v]).abs() < 1e-12);
    }
}

#[test]
fn winding_does_not_matter() {
    // Flip the winding of every other triangle: the cover, hence K, is the same.
    let (mut p, f) = icosphere(2);
    let mut rng = Rng(5);
    for q in &mut p {
        for c in q.iter_mut() {
            *c += ((rng.next() - 0.5) * 0.05) as f32;
        }
    }
    let g: Vec<[u32; 3]> = f
        .iter()
        .enumerate()
        .map(|(i, t)| if i % 2 == 0 { *t } else { [t[0], t[2], t[1]] })
        .collect();
    let a = robust_laplacian(&p, &f, &LaplacianOptions::default());
    let b = robust_laplacian(&p, &g, &LaplacianOptions::default());
    let mut diff = 0f64;
    for c in 0..p.len() {
        let ca: Vec<_> = a.stiffness.col(c).collect();
        let cb: Vec<_> = b.stiffness.col(c).collect();
        let get = |v: &[(usize, f64)], r: usize| v.iter().find(|e| e.0 == r).map_or(0.0, |e| e.1);
        for &(r, x) in ca.iter().chain(&cb) {
            diff = diff.max((get(&ca, r) - get(&cb, r)).abs() + 0.0 * x);
        }
    }
    assert!(diff < 1e-9, "max |ΔK| = {diff}");
}

#[test]
fn linear_precision_on_flat_mesh() {
    // On a planar mesh the cotan Laplacian of a linear function vanishes at
    // interior vertices, for any triangulation (and so after intrinsic flips).
    let (p, f) = grid(10, 10, 0.6, 11);
    let l = robust_laplacian(&p, &f, &LaplacianOptions::default());
    assert!(l.stats.flips > 0);
    // (Mollification shifts every length and would break exactness.)
    assert_eq!(l.stats.mollify_shift, 0.0);
    let u: Vec<f64> = p
        .iter()
        .map(|q| 2.0 * q[0] as f64 - 3.0 * q[1] as f64)
        .collect();
    let mut y = vec![0.0; p.len()];
    l.stiffness.mul_vec(&u, &mut y);
    for (v, q) in p.iter().enumerate() {
        let interior = q[0] > 1e-6 && q[0] < 1.0 - 1e-6 && q[1] > 1e-6 && q[1] < 1.0 - 1e-6;
        if interior {
            assert!(y[v].abs() < 1e-9, "vertex {v}: {}", y[v]);
        }
    }
}

/// One implicit heat step `(M + tK) u = M z` on the unit sphere. `z` is a
/// degree-1 spherical harmonic (Δz = −2z), so the exact solution of the
/// semi-discrete-in-time problem is `z / (1 + 2t)`. Returns the
/// mass-weighted RMS error.
fn heat_error(p: &[Point3], f: &[[u32; 3]], t: f64) -> f64 {
    let l = robust_laplacian(p, f, &LaplacianOptions::default());
    let mut a = l.stiffness.clone();
    a.scale(t);
    a.add_diag(&l.mass);
    let z: Vec<f64> = p.iter().map(|q| q[2] as f64).collect();
    let mut u: Vec<f64> = z.iter().zip(&l.mass).map(|(z, m)| z * m).collect();
    FaerLlt::factor(&a).unwrap().solve_in_place(&mut u, 1);
    let mut num = 0.0;
    let mut den = 0.0;
    for v in 0..p.len() {
        let e = u[v] - z[v] / (1.0 + 2.0 * t);
        num += l.mass[v] * e * e;
        den += l.mass[v];
    }
    (num / den).sqrt()
}

#[test]
fn heat_solve_converges_on_sphere() {
    let t = 0.1;
    let errs: Vec<f64> = (1..=4)
        .map(|s| {
            let (p, f) = icosphere(s);
            heat_error(&p, &f, t)
        })
        .collect();
    eprintln!("icosphere heat errors: {errs:?}");
    for w in errs.windows(2) {
        // Second order: halving h divides the error by about 4.
        assert!(w[1] < w[0] / 3.0, "{errs:?}");
    }
    assert!(errs[3] < 1e-3, "{errs:?}");
    // The sliver-heavy UV sphere converges too.
    let uv: Vec<f64> = [(16, 8), (32, 16), (64, 32)]
        .iter()
        .map(|&(s, r)| {
            let (p, f) = uv_sphere(s, r);
            heat_error(&p, &f, t)
        })
        .collect();
    eprintln!("uv sphere heat errors: {uv:?}");
    for w in uv.windows(2) {
        assert!(w[1] < w[0] / 2.5, "{uv:?}");
    }
}

#[test]
fn heat_weights_stay_in_unit_interval() {
    // Discrete maximum principle: (K + M·H) w = M·H·p with p ∈ {0, 1} gives
    // w ∈ [0, 1] when K has non-negative weights, even on nasty meshes.
    for (name, p, f) in nasty_meshes() {
        let l = robust_laplacian(&p, &f, &LaplacianOptions::default());
        let n = p.len();
        let mut a = l.stiffness.clone();
        // Heat sources: vertices with x < median get p = 1, everyone gets H = 1.
        let h: Vec<f64> = l
            .mass
            .iter()
            .map(|m| if *m > 0.0 { *m } else { 1.0 })
            .collect();
        a.add_diag(&h);
        let mut xs: Vec<f32> = p.iter().map(|q| q[0]).collect();
        xs.sort_by(f32::total_cmp);
        let med = xs[n / 2];
        let mut w: Vec<f64> = (0..n)
            .map(|v| if p[v][0] < med { h[v] } else { 0.0 })
            .collect();
        FaerLlt::factor(&a).unwrap().solve_in_place(&mut w, 1);
        let (lo, hi) = w
            .iter()
            .fold((f64::MAX, f64::MIN), |(a, b), &x| (a.min(x), b.max(x)));
        assert!(lo >= -1e-12 && hi <= 1.0 + 1e-12, "{name}: [{lo}, {hi}]");
    }
}
