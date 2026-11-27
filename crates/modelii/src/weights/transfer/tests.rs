use super::inpaint::{biharmonic, inpaint};
use super::*;
use crate::weights::api::InpaintEnergy;
use crate::weights::testmesh::grid;

#[test]
fn biharmonic_is_symmetric_with_constant_null_space() {
    let (p, t) = grid(9, 7, 0.2, 3);
    let lap = robust_laplacian(&p, &t, &LaplacianOptions::default());
    let q = biharmonic(&lap);
    assert!(q.asymmetry() < 1e-9 * q.values().iter().fold(0f64, |a, &b| a.max(b.abs())));
    let n = q.n();
    let mut y = vec![0.0; n];
    q.mul_vec(&vec![1.0; n], &mut y);
    let scale = q.diagonal().iter().fold(0f64, |a, &b| a.max(b));
    assert!(y.iter().all(|v| v.abs() < 1e-9 * scale));
    // Equals K · (M⁻¹ · (K x)) for a random x.
    let x: Vec<f64> = (0..n).map(|i| ((i * 7919) % 101) as f64 / 101.0).collect();
    let (mut kx, mut kmkx, mut qx) = (vec![0.0; n], vec![0.0; n], vec![0.0; n]);
    lap.stiffness.mul_vec(&x, &mut kx);
    for i in 0..n {
        kx[i] /= lap.mass[i];
    }
    lap.stiffness.mul_vec(&kx, &mut kmkx);
    q.mul_vec(&x, &mut qx);
    for i in 0..n {
        assert!((qx[i] - kmkx[i]).abs() < 1e-8 * scale);
    }
}

/// On a flat Delaunay grid, linear functions are harmonic (and biharmonic):
/// inpainting the interior from a boundary ring must reproduce them.
#[test]
fn inpainting_reproduces_linear_fields() {
    let (p, t) = grid(12, 12, 0.0, 1);
    let lap = robust_laplacian(&p, &t, &LaplacianOptions::default());
    let n = p.len();
    for energy in [InpaintEnergy::Laplacian, InpaintEnergy::Biharmonic] {
        let mut w = SkinWeights::default();
        let mut unknown = vec![false; n];
        for v in 0..n {
            let x = p[v][0];
            let interior = p[v][0] > 0.2 && p[v][0] < 0.8 && p[v][1] > 0.2 && p[v][1] < 0.8;
            unknown[v] = interior;
            let row = if interior {
                vec![]
            } else {
                vec![
                    Influence {
                        bone: 1,
                        weight: 1.0 - x,
                    },
                    Influence { bone: 2, weight: x },
                ]
            };
            w.push(&row).unwrap();
        }
        inpaint(&lap, &unknown, energy, &mut w).unwrap();
        for v in 0..n {
            if unknown[v] {
                let got: f32 = w
                    .get(v)
                    .iter()
                    .filter(|i| i.bone == 2)
                    .map(|i| i.weight)
                    .sum();
                assert!(
                    (got - p[v][0]).abs() < 1e-4,
                    "{energy:?} v{v}: {got} vs {}",
                    p[v][0]
                );
            }
        }
    }
}

#[test]
fn adjacency_is_deduplicated() {
    let (off, nb) = adjacency(4, &[[0, 1, 2], [0, 2, 3]]);
    assert_eq!(&nb[off[0] as usize..off[1] as usize], &[1, 2, 3]);
    assert_eq!(&nb[off[1] as usize..off[2] as usize], &[0, 2]);
}
