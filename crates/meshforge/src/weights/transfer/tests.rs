use super::inpaint::{biharmonic, inpaint, restrict};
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

/// `restrict` builds only the unknown columns: it must equal the
/// submatrix of the full biharmonic, and its coupling the known rows.
#[test]
fn restricted_biharmonic_matches_full() {
    let (p, t) = grid(11, 9, 0.2, 5);
    let lap = robust_laplacian(&p, &t, &LaplacianOptions::default());
    let q = biharmonic(&lap);
    let n = q.n();
    let unknown: Vec<bool> = (0..n).map(|v| (v * 37) % 5 < 2).collect();
    let (sub, old_of) = q.submatrix(&unknown);
    let r = restrict(&lap, InpaintEnergy::Biharmonic, &unknown);
    assert_eq!(r.old_of, old_of);
    assert_eq!(r.quu.col_ptr(), sub.col_ptr());
    assert_eq!(r.quu.row_idx(), sub.row_idx());
    assert_eq!(r.quu.values(), sub.values());
    let scale = q.diagonal().iter().fold(0f64, |a, &b| a.max(b));
    for (li, &u) in old_of.iter().enumerate() {
        let want: Vec<(usize, f64)> = q.col(u as usize).filter(|e| !unknown[e.0]).collect();
        let got = &r.coupling[r.cpl_ptr[li] as usize..r.cpl_ptr[li + 1] as usize];
        assert_eq!(want.len(), got.len());
        for (w, g) in want.iter().zip(got) {
            assert_eq!(w.0, g.0 as usize);
            assert!((w.1 - g.1).abs() <= 1e-12 * scale);
        }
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

/// An open tube round the y axis (radius `r`, from `y0` to `y1`, `seg`
/// around, `rings` along), with its ends `capped` or open.
fn tube(r: f32, y0: f32, y1: f32, seg: usize, rings: usize, capped: bool) -> (Vec<Point3>, Vec<[u32; 3]>) {
    let mut pos = Vec::new();
    for i in 0..=rings {
        let y = y0 + (y1 - y0) * i as f32 / rings as f32;
        for s in 0..seg {
            let a = std::f32::consts::TAU * s as f32 / seg as f32;
            pos.push([r * a.cos(), y, r * a.sin()]);
        }
    }
    let mut tris = Vec::new();
    for i in 0..rings {
        for s in 0..seg {
            let (a, b) = ((i * seg + s) as u32, (i * seg + (s + 1) % seg) as u32);
            let (c, d) = (a + seg as u32, b + seg as u32);
            tris.push([a, b, d]);
            tris.push([a, d, c]);
        }
    }
    if capped {
        for (ring, y) in [(0usize, y0), (rings, y1)] {
            let centre = pos.len() as u32;
            pos.push([0.0, y, 0.0]);
            for s in 0..seg {
                let (a, b) = ((ring * seg + s) as u32, (ring * seg + (s + 1) % seg) as u32);
                tris.push(if ring == 0 { [centre, b, a] } else { [centre, a, b] });
            }
        }
    }
    (pos, tris)
}

#[test]
fn neck_opening_finds_the_loop_nearest_the_neck() {
    // a top: an open tube from the waist (1.0) to the neck opening (1.45)
    let (pos, tris) = tube(0.15, 1.0, 1.45, 24, 9, false);
    let neck = [0.0, 1.55, 0.0];
    let l = neck_opening(&pos, &tris, neck, 0.25, 0.1).expect("an opening at the neck");
    assert_eq!(l.len(), 24);
    assert!(l.iter().all(|&v| (pos[v as usize][1] - 1.45).abs() < 1e-5), "the top loop, not the hem");
    // the band: 0 along the opening, growing down the tube
    let d = geodesic_from(&pos, &tris, &l, 0.1);
    assert!(l.iter().all(|&v| d[v as usize] == 0.0));
    let one_ring_down = 8 * 24; // the ring at y = 1.40
    assert!((d[one_ring_down] - 0.05).abs() < 1e-4, "{}", d[one_ring_down]);
    assert_eq!(d[0], f32::MAX, "the hem is beyond the cap");
}

#[test]
fn neck_opening_none_for_a_closed_garment() {
    // a closed piece (hood or stand collar sewn shut): no boundary at all
    let (pos, tris) = tube(0.15, 1.0, 1.45, 24, 9, true);
    assert!(neck_opening(&pos, &tris, [0.0, 1.55, 0.0], 0.25, 0.1).is_none());
}

#[test]
fn neck_opening_none_for_an_opening_far_from_the_neck() {
    // a skirt: open at the waist (0.95) and the hem (0.55), far below the neck
    let (pos, tris) = tube(0.2, 0.55, 0.95, 24, 8, false);
    assert!(neck_opening(&pos, &tris, [0.0, 1.55, 0.0], 0.25, 0.1).is_none());
}

#[test]
fn neck_opening_on_an_open_sheet_keeps_only_the_part_near_the_neck() {
    // a cape: half a tube (one boundary loop round its top, sides and hem);
    // only the top edge is the opening
    let (pos, tris) = tube(0.15, 1.0, 1.45, 24, 9, false);
    let keep: Vec<bool> = pos.iter().map(|p| p[2] <= 1e-6).collect();
    let tris: Vec<[u32; 3]> = tris.into_iter().filter(|t| t.iter().all(|&v| keep[v as usize])).collect();
    let l = neck_opening(&pos, &tris, [0.0, 1.55, -0.05], 0.25, 0.1).expect("the cape's top edge");
    assert!(!l.is_empty());
    assert!(l.iter().all(|&v| pos[v as usize][1] > 1.3), "only vertices near the neck: {:?}", l.iter().map(|&v| pos[v as usize][1]).collect::<Vec<_>>());
}
