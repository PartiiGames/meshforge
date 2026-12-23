//! Collider feature contact ([`ClothOptions::edge_contact`]): a sharp
//! collider edge between a coarse cloth's vertices.

use super::*;
use crate::Mesh;

/// `n` x `n` quads, `size` across, flat at height `y` (Y up), centred.
fn sheet(n: u32, size: f32, y: f32) -> Mesh {
    let w = n + 1;
    let mut p = Vec::new();
    for j in 0..=n {
        for i in 0..=n {
            p.push([-0.5 * size + size * i as f32 / n as f32, y, -0.5 * size + size * j as f32 / n as f32]);
        }
    }
    let mut f = Vec::new();
    for j in 0..n {
        for i in 0..n {
            let a = j * w + i;
            f.push([a, a + w, a + w + 1, a + 1]);
        }
    }
    Mesh::from_polygons(&p, &f).unwrap()
}

/// A closed triangular prism along Z, `len` long: its ridge (apex) at
/// height `top` over x = `x0`, its base `half` either side, 45° sides.
fn ridge(top: f32, half: f32, len: f32, x0: f32) -> Mesh {
    let (b, z) = (top - half, 0.5 * len);
    let p = vec![
        [x0, top, -z],
        [x0 - half, b, -z],
        [x0 + half, b, -z],
        [x0, top, z],
        [x0 - half, b, z],
        [x0 + half, b, z],
    ];
    let f: Vec<Vec<u32>> = vec![vec![0, 1, 2], vec![3, 5, 4], vec![0, 3, 4, 1], vec![0, 2, 5, 3], vec![1, 4, 5, 2]];
    Mesh::from_polygons(&p, &f).unwrap()
}

fn opts(edge_contact: bool) -> ClothOptions {
    ClothOptions { gravity: [0.0, -9.81, 0.0], edge_contact, friction: 0.0, ..ClothOptions::default() }
}

/// Lowest height of the cloth's surface over the ridge line (x = x0),
/// along the ridge, from its triangles that span that line.
fn height_over_ridge(m: &Mesh, x: &[Point3], x0: f32) -> f32 {
    let mut lo = f32::INFINITY;
    for t in m.to_triangles() {
        let q = t.map(|v| x[v as usize]);
        for k in 0..3 {
            let (a, b) = (q[k], q[(k + 1) % 3]);
            if (a[0] - x0) * (b[0] - x0) < 0.0 {
                let s = (x0 - a[0]) / (b[0] - a[0]);
                lo = lo.min(a[1] + s * (b[1] - a[1]));
            }
        }
    }
    lo
}

/// A coarse sheet (10 cm quads) dropped onto a sharp ridge that runs
/// between its vertex columns: with the vertex contact alone the ridge
/// passes between the vertices and the sheet falls through it; with edge
/// contact the sheet is caught and stays above the ridge.
#[test]
fn a_sharp_ridge_between_vertices_holds_the_cloth() {
    let cloth = sheet(6, 0.6, 0.03);
    // Ridge under the middle of a quad column (x = 0.05), apex at 0.
    let col = ClothCollider::new(&ridge(0.0, 0.2, 1.0, 0.05)).unwrap();
    let run = |on: bool| {
        let mut sim = ClothSim::new(&cloth, &[], &opts(on)).unwrap();
        for _ in 0..8 {
            sim.step_frame(&[&col]).unwrap();
        }
        height_over_ridge(&cloth, sim.positions(), 0.05)
    };
    let (off, on) = (run(false), run(true));
    assert!(off < -0.02, "without edge contact the ridge should pass through (cloth at {off})");
    assert!(on > 0.0, "with edge contact the cloth should stay above the ridge (cloth at {on})");
}

/// Off (the default) is the simulation as before, bit for bit; on with no
/// feature in reach changes nothing either.
#[test]
fn edge_contact_off_is_the_default_and_far_features_change_nothing() {
    assert!(!ClothOptions::default().edge_contact);
    let cloth = sheet(4, 0.4, 0.5);
    let col = ClothCollider::new(&ridge(0.0, 0.2, 1.0, 0.05)).unwrap();
    let run = |on: bool| {
        let mut sim = ClothSim::new(&cloth, &[], &opts(on)).unwrap();
        for _ in 0..3 {
            sim.step_frame(&[&col]).unwrap();
        }
        sim.positions().to_vec()
    };
    let (a, b) = (run(false), run(true));
    assert!(a.iter().zip(&b).all(|(p, q)| p.iter().zip(q).all(|(u, v)| u.to_bits() == v.to_bits())));
}

/// Features: a box's 12 edges are sharp, its face diagonals are not; an
/// open quad's 4 borders are features; a moving collider has none.
#[test]
fn feature_points_sample_sharp_edges_and_borders() {
    let p = vec![
        [0.0, 0.0, 0.0],
        [1.0, 0.0, 0.0],
        [1.0, 1.0, 0.0],
        [0.0, 1.0, 0.0],
        [0.0, 0.0, 1.0],
        [1.0, 0.0, 1.0],
        [1.0, 1.0, 1.0],
        [0.0, 1.0, 1.0],
    ];
    let f = [[0, 3, 2, 1], [4, 5, 6, 7], [0, 1, 5, 4], [1, 2, 6, 5], [2, 3, 7, 6], [3, 0, 4, 7]];
    let cube = Mesh::from_polygons(&p, &f).unwrap();
    let c = ClothCollider::new(&cube).unwrap();
    let mut out = Vec::new();
    c.feature_points(2.0, 33, 30.0, &mut out);
    assert_eq!(out.len(), 8, "corners only at a spacing over the edge length");
    out.clear();
    c.feature_points(0.25, 33, 30.0, &mut out);
    assert_eq!(out.len(), 8 + 12 * 3);
    out.clear();
    c.feature_points(1e-6, 5, 30.0, &mut out);
    assert_eq!(out.len(), 8 + 12 * 3, "at most 5 samples an edge, ends included");
    let quad = Mesh::from_polygons(&p[..4], &[[0, 1, 2, 3]]).unwrap();
    out.clear();
    ClothCollider::new(&quad).unwrap().feature_points(0.5, 33, 30.0, &mut out);
    assert_eq!(out.len(), 4 + 4, "open borders: corners and one midpoint each");
    out.clear();
    ClothCollider::new_moving(&cube).unwrap().feature_points(0.25, 33, 30.0, &mut out);
    assert!(out.is_empty());
}

/// The same bits again, and from a saved state.
#[test]
fn edge_contact_is_deterministic_and_restores() {
    let cloth = sheet(6, 0.6, 0.03);
    let col = ClothCollider::new(&ridge(0.0, 0.2, 1.0, 0.05)).unwrap();
    let mut a = ClothSim::new(&cloth, &[], &opts(true)).unwrap();
    let mut b = ClothSim::new(&cloth, &[], &opts(true)).unwrap();
    for _ in 0..3 {
        a.step_frame(&[&col]).unwrap();
        b.step_frame(&[&col]).unwrap();
    }
    let s = a.state();
    for _ in 0..3 {
        a.step_frame(&[&col]).unwrap();
        b.step_frame(&[&col]).unwrap();
    }
    let bits = |x: &[Point3]| x.iter().flat_map(|p| p.map(f32::to_bits)).collect::<Vec<_>>();
    assert_eq!(bits(a.positions()), bits(b.positions()));
    let end = bits(a.positions());
    a.restore(&s).unwrap();
    for _ in 0..3 {
        a.step_frame(&[&col]).unwrap();
    }
    assert_eq!(bits(a.positions()), end);
}
