//! Tests of the opt-in stiff-cloth options (solver iterations, shape
//! matching, bend links, Chebyshev acceleration) and the shape measures.
use super::*;
use crate::Mesh;

/// A 10 cm x 2 cm strip in the XZ plane, pinned at two columns at x = 0.
fn cantilever() -> (Mesh, Vec<u32>) {
    let (nx, nz) = (20u32, 4u32);
    let mut p = Vec::new();
    for j in 0..=nz {
        for i in 0..=nx {
            p.push([0.1 * i as f32 / nx as f32, 0.0, 0.02 * j as f32 / nz as f32]);
        }
    }
    let w = nx + 1;
    let mut f = Vec::new();
    for j in 0..nz {
        for i in 0..nx {
            let a = j * w + i;
            f.push([a, a + w, a + w + 1, a + 1]);
        }
    }
    let pins = (0..=nz).flat_map(|j| [j * w, j * w + 1]).collect();
    (Mesh::from_polygons(&p, &f).unwrap(), pins)
}

fn hash(p: &[Point3]) -> u64 {
    let mut h = 0xcbf29ce484222325u64;
    for q in p {
        for c in q {
            h ^= c.to_bits() as u64;
            h = h.wrapping_mul(0x100000001b3);
        }
    }
    h
}

fn tip_drop(m: &Mesh, pins: &[u32], o: &ClothOptions) -> f32 {
    let mut s = ClothSim::new(m, pins, o).unwrap();
    s.run(48, false, &[]).unwrap();
    -s.positions().iter().map(|p| p[1]).fold(f32::INFINITY, f32::min)
}

fn stiff(o: ClothOptions) -> ClothOptions {
    ClothOptions { bend: 1e-3, substeps: 8, ..o }
}

#[test]
fn stiff_options_off_give_the_same_bits_as_before() {
    let (m, pins) = cantilever();
    let n = m.vertex_slots();
    let run = |o: &ClothOptions| {
        let mut s = ClothSim::new(&m, &pins, o).unwrap();
        s.run(12, false, &[]).unwrap();
        hash(s.positions())
    };
    let base = ClothOptions::default();
    // All off: no stiff state at all.
    for o in [
        ClothOptions { shape_stiffness: vec![0.0; n], ..base.clone() },
        ClothOptions { shape_radius: 0.05, shape_levels: 2, ..base.clone() },
    ] {
        assert!(ClothSim::new(&m, &pins, &o).unwrap().stiff.is_none());
        assert_eq!(run(&base), run(&o));
    }
}

#[test]
fn more_solver_iterations_converge_further() {
    let (m, pins) = cantilever();
    let d1 = tip_drop(&m, &pins, &stiff(ClothOptions::default()));
    let d4 = tip_drop(&m, &pins, &stiff(ClothOptions { solver_iterations: 4, ..Default::default() }));
    // Measured: 98.1 and 91.8 mm (bend 1e-3 is far stiffer than 8 substeps
    // of Gauss-Seidel resolve: the strip hangs almost straight down).
    assert!(d4 < d1 - 0.004, "{d4} vs {d1}");
}

#[test]
fn shape_matching_holds_a_cantilever_at_eight_substeps() {
    let (m, pins) = cantilever();
    let n = m.vertex_slots();
    let none = tip_drop(&m, &pins, &stiff(ClothOptions::default()));
    // One level of 22 mm clusters (the old default on this strip, 4 mean
    // edges; the new default, 6 mm, holds nothing with one level).
    let one = tip_drop(&m, &pins, &stiff(ClothOptions { shape_stiffness: vec![1e7; n], shape_levels: 1, shape_radius: 0.022, ..Default::default() }));
    let three = tip_drop(&m, &pins, &stiff(ClothOptions { shape_stiffness: vec![1e7; n], ..Default::default() }));
    // Measured: 98 mm without; with one level of 22 mm clusters a chain of
    // small clusters still bends between them (76 mm before stiff-res);
    // 2.6 with three levels of the default radius (a tenth of the root of
    // the strip's 20 cm², raised to one mean edge: 6 mm; 1.6 before
    // stiff-res, with clusters of 4 mean edges, 22 mm).
    assert!(none > 0.09, "{none}");
    assert!(one > 0.03, "{one}");
    assert!(three < 0.004, "{three}");
    // Softer: sags more, but still holds.
    let soft = tip_drop(&m, &pins, &stiff(ClothOptions { shape_stiffness: vec![1e5; n], ..Default::default() }));
    // Measured: 3.6 mm (2.2 before stiff-res).
    eprintln!("tip drop (m): none {none}, one level {one}, three levels {three}, 1e5 {soft}");
    assert!(soft > three && soft < 0.01, "{soft} vs {three}");
    let s = ClothSim::new(&m, &pins, &stiff(ClothOptions { shape_stiffness: vec![1e7; n], ..Default::default() })).unwrap();
    let (clusters, per) = s.shape_clusters();
    assert!(clusters > 3 && per > 2.0, "{clusters} {per}");
}

#[test]
fn a_huge_radius_on_a_tiny_mesh_stays_finite() {
    // The strip at a thousandth of its size (0.1 mm) with the largest
    // radius allowed: the pins' weight (radius over mean edge, about 2e8
    // here) is clamped, and every position stays finite.
    let (m0, pins) = cantilever();
    let p: Vec<Point3> = m0.positions().iter().map(|q| [q[0] * 1e-3, q[1] * 1e-3, q[2] * 1e-3]).collect();
    let f: Vec<Vec<u32>> = m0.faces().map(|fc| m0.face_vertices(fc).map(|v| v.index() as u32).collect()).collect();
    let m = Mesh::from_polygons(&p, &f).unwrap();
    let n = m.vertex_slots();
    let o = stiff(ClothOptions { shape_stiffness: vec![1e7; n], shape_radius: 1e3, ..Default::default() });
    let mut s = ClothSim::new(&m, &pins, &o).unwrap();
    assert!(s.shape_clusters().0 > 0);
    s.run(12, false, &[]).unwrap();
    assert!(s.positions().iter().flatten().all(|c| c.is_finite()));
    // The clamp itself: 1e3 m over a 2.5 µm edge would weigh 1e13.
    assert_eq!(shape::pin_weight(1e3, 2.5e-6), shape::PIN_WEIGHT * 1e3);
    assert!((shape::pin_weight(0.02, 0.005) / shape::PIN_WEIGHT - 4.0).abs() < 1e-5);
    assert_eq!(shape::pin_weight(1e-6, 0.005), shape::PIN_WEIGHT);
    assert_eq!(shape::pin_weight(0.02, 0.0), shape::PIN_WEIGHT);
}

#[test]
fn shape_matching_only_where_asked() {
    // Stiff root half, free tip half: the tip hangs, the root holds.
    let (m, pins) = cantilever();
    let half: Vec<f32> = m.positions().iter().map(|p| if p[0] <= 0.05 { 1e7 } else { 0.0 }).collect();
    let o = stiff(ClothOptions { shape_stiffness: half, ..Default::default() });
    let mut s = ClothSim::new(&m, &pins, &o).unwrap();
    s.run(48, false, &[]).unwrap();
    let mid = s.positions().iter().zip(m.positions()).filter(|(_, r)| (r[0] - 0.05).abs() < 1e-4).map(|(p, _)| -p[1]).fold(0.0f32, f32::max);
    let tip = s.positions().iter().map(|p| -p[1]).fold(0.0f32, f32::max);
    assert!(mid < 0.004, "mid {mid}");
    assert!(tip > 0.02, "tip {tip}");
}

#[test]
fn stiff_runs_are_deterministic() {
    let (m, pins) = cantilever();
    let n = m.vertex_slots();
    let o = stiff(ClothOptions {
        shape_stiffness: vec![1e5; n],
        solver_iterations: 3,
        chebyshev_rho: 0.5,
        bend_links: 1e3,
        ..Default::default()
    });
    let run = || {
        let mut s = ClothSim::new(&m, &pins, &o).unwrap();
        s.run(12, false, &[]).unwrap();
        hash(s.positions())
    };
    assert_eq!(run(), run());
    #[cfg(feature = "rayon")]
    {
        let pooled = |t: usize| rayon::ThreadPoolBuilder::new().num_threads(t).build().unwrap().install(run);
        assert_eq!(pooled(1), pooled(4));
    }
}

#[test]
fn shape_matching_lifts_a_ring_resting_on_a_ball() {
    // A stiff open cylinder (a hat's band and crown wall, no pins) set on a
    // ball: contact at the band alone must carry it. Without the contact
    // weighting in the fit (`SHAPE_CONTACT_WEIGHT`) the ring slid down and
    // stretched open by about 10 %.
    let (r, rb) = (0.094f32, 0.1f32);
    let (seg, rows) = (48u32, 8u32);
    let z0 = (rb * rb - (r - 0.005) * (r - 0.005)).sqrt();
    let mut p = Vec::new();
    for k in 0..=rows {
        for j in 0..seg {
            let a = 2.0 * std::f32::consts::PI * j as f32 / seg as f32;
            p.push([r * a.cos(), z0 + 0.06 * k as f32 / rows as f32, r * a.sin()]);
        }
    }
    let mut f = Vec::new();
    for k in 0..rows {
        for j in 0..seg {
            let (a, b) = (k * seg + j, k * seg + (j + 1) % seg);
            f.push([a, b, b + seg, a + seg]);
        }
    }
    let m = Mesh::from_polygons(&p, &f).unwrap();
    let ball = Mesh::uv_sphere(rb, 48, 24);
    let col = ClothCollider::new(&ball).unwrap();
    let n = m.vertex_slots();
    let band_r = |o: &ClothOptions| {
        let mut s = ClothSim::new(&m, &[], o).unwrap();
        s.run(24, false, &[&col]).unwrap();
        let x = s.positions();
        (0..seg as usize).map(|j| x[j][0].hypot(x[j][2])).sum::<f32>() / seg as f32
    };
    let base = ClothOptions { density: 0.5, stretch: 20000.0, shear: 5000.0, bend: 1e-3, substeps: 8, stretch_iterations: 4, ..Default::default() };
    let held = band_r(&ClothOptions { shape_stiffness: vec![1e5; n], ..base.clone() });
    assert!(held < r * 1.03, "band radius {held} vs {r}");
}

/// A box collider: `lo` to `hi`, closed.
fn box_collider(lo: Point3, hi: Point3) -> ClothCollider {
    let cube = Mesh::cube(1.0);
    let p: Vec<Point3> = cube
        .positions()
        .iter()
        .map(|q| core::array::from_fn(|k| lo[k] + (hi[k] - lo[k]) * (q[k] + 0.5)))
        .collect();
    let f: Vec<Vec<u32>> = cube.faces().map(|fc| cube.face_vertices(fc).map(|v| v.index() as u32).collect()).collect();
    ClothCollider::new(&Mesh::from_polygons(&p, &f).unwrap()).unwrap()
}

/// Whether segment `a`-`b` passes through the inside of the box `lo`-`hi`
/// (slab test).
fn segment_hits_box(a: Point3, b: Point3, lo: Point3, hi: Point3) -> bool {
    let (mut t0, mut t1) = (0.0f32, 1.0f32);
    for k in 0..3 {
        let d = b[k] - a[k];
        if d.abs() < 1e-12 {
            if a[k] <= lo[k] || a[k] >= hi[k] {
                return false;
            }
            continue;
        }
        let (mut u, mut v) = ((lo[k] - a[k]) / d, (hi[k] - a[k]) / d);
        if u > v {
            std::mem::swap(&mut u, &mut v);
        }
        t0 = t0.max(u);
        t1 = t1.min(v);
        if t0 >= t1 {
            return false;
        }
    }
    true
}

/// A stiff strip (20 cm x 4 cm, 5 mm edges, shape matching 1e5) pinned at
/// both ends and pulled down at `g` onto a bar `bar` thick under its middle,
/// cloth `thickness` `th`, 24 frames. Returns the most vertices inside the
/// bar, edges through its core (the bar less `th / 5` all round) and
/// vertices beneath it at any frame end, and the vertices resting on its top
/// at the last.
fn strip_on_a_bar(bar: f32, th: f32, g: f32) -> (usize, usize, usize, usize) {
    let (nx, nz) = (40u32, 4u32);
    let mut p = Vec::new();
    for j in 0..=nz {
        for i in 0..=nx {
            p.push([0.2 * i as f32 / nx as f32, 0.0, 0.04 * j as f32 / nz as f32]);
        }
    }
    let w = nx + 1;
    let mut f = Vec::new();
    for j in 0..nz {
        for i in 0..nx {
            let a = j * w + i;
            f.push([a, a + w, a + w + 1, a + 1]);
        }
    }
    let m = Mesh::from_polygons(&p, &f).unwrap();
    let pins: Vec<u32> = (0..=nz).flat_map(|j| [j * w, j * w + nx]).collect();
    let top = -(th + 1e-3);
    let (lo, hi) = ([0.09f32, top - bar, -0.02], [0.11f32, top, 0.06]);
    let col = box_collider(lo, hi);
    let n = m.vertex_slots();
    let o = stiff(ClothOptions { gravity: [0.0, -g, 0.0], thickness: th, shape_stiffness: vec![1e5; n], ..Default::default() });
    let edges: Vec<(usize, usize)> = m
        .faces()
        .flat_map(|fc| {
            let v: Vec<usize> = m.face_vertices(fc).map(|v| v.index()).collect();
            (0..v.len()).map(move |k| (v[k], v[(k + 1) % v.len()])).collect::<Vec<_>>()
        })
        .collect();
    let over = |q: &Point3| q[0] > lo[0] && q[0] < hi[0];
    // Under: beneath the bar's inside, a thickness in from its sides (a
    // vertex hanging at its corner sits a skin from the side).
    let beneath = |q: &Point3| q[0] > lo[0] + th && q[0] < hi[0] - th && q[1] < lo[1];
    let e = th / 5.0;
    let (core_lo, core_hi) = ([lo[0] + e, lo[1] + e, lo[2]], [hi[0] - e, hi[1] - e, hi[2]]);
    let mut s = ClothSim::new(&m, &pins, &o).unwrap();
    let (mut inside, mut through, mut under, mut resting) = (0usize, 0usize, 0usize, 0usize);
    for _ in 0..24 {
        s.run(1, false, &[&col]).unwrap();
        let x = s.positions();
        inside = inside.max(s.report(&[&col]).penetrations);
        through = through.max(edges.iter().filter(|&&(a, b)| segment_hits_box(x[a], x[b], core_lo, core_hi)).count());
        under = under.max(x.iter().filter(|q| beneath(q)).count());
        resting = x.iter().filter(|q| over(q) && q[1] >= hi[1] && q[1] <= hi[1] + th + 1e-3).count();
    }
    (inside, through, under, resting)
}

#[test]
fn the_sweep_after_contact_keeps_a_bar_out() {
    // The stretch sweep after the contact pass must not leave the vertices
    // the bar holds inside it or through it. A 15 mm bar (three times the
    // 5 mm thickness) at 5 g: no vertex inside it or under it, no edge
    // through it (less a fifth of the thickness all round), and the strip
    // rests on its top. At 20 g the strip stretches so far (edges of 9 mm
    // and more at 5 mm rest) that an edge wrapping the bar's square corner
    // cuts it with or without the sweep: contact is per vertex.
    let (inside, through, under, resting) = strip_on_a_bar(0.015, 0.005, 49.0);
    eprintln!("bar 15 mm, 5 g: inside {inside}, edges through {through}, beneath {under}, resting {resting}");
    assert!(resting > 0, "the strip does not rest on the bar");
    assert_eq!((inside, through, under), (0, 0, 0), "vertices inside, edges through, vertices under the bar");
    // A 3 mm bar, thinner than twice the thickness, at 20 g: the sweep alone
    // (6ed3ddf) left 3 vertices inside it; the contact pass after it keeps
    // every vertex out (edges may still cut a collider this thin).
    let (inside, _, under, _) = strip_on_a_bar(0.003, 0.005, 196.0);
    eprintln!("bar 3 mm, 20 g: inside {inside}, beneath {under}");
    assert_eq!((inside, under), (0, 0), "vertices inside, beneath the thin bar");
}

#[test]
fn the_sweep_bound_holds_pushed_vertices_along_their_push() {
    // Vertex 0 was pushed up 1 mm to y = 5 mm, then a sweep drew it down
    // 25 mm (through any bar thinner than that) and 1 mm sideways: it comes
    // back to 2.5 mm below where the push left it, the sideways move kept.
    // Vertex 1 was not pushed: left as the sweep put it. Vertex 2 was
    // pushed and moved away from the collider: kept.
    let mut x: Vec<Point3> = vec![[0.001, -0.02, 0.0], [0.0, -0.03, 0.0], [0.0, 0.009, 0.0]];
    let collide = vec![
        ([0.0, 0.005, 0.0], [0.0, 0.001, 0.0], 0.001, [0.0; 3]),
        ([0.0, 0.0, 0.0], [0.0; 3], 0.0, [0.0; 3]),
        ([0.0, 0.005, 0.0], [0.0, 0.002, 0.0], 0.002, [0.0; 3]),
    ];
    bound_sweep(&mut x, &[0, 1, 2], &collide, 0.0025);
    assert!((x[0][0] - 0.001).abs() < 1e-7 && (x[0][1] - 0.0025).abs() < 1e-7, "{:?}", x[0]);
    assert_eq!(x[1], [0.0, -0.03, 0.0]);
    assert_eq!(x[2], [0.0, 0.009, 0.0]);
}

#[test]
fn stiff_cloth_friction_follows_coulomb_on_a_slope() {
    // A stiff square (shape matching) on a 16.7° slope (tan 0.3), no pins:
    // with friction 0.5 it holds; with 0.2 it slides down at about
    // g (sin - 0.2 cos) = 0.94 m/s², 0.47 m in a second. No damping, so the
    // slide is the textbook one.
    let n_side = 8u32;
    let ang = 0.3f32.atan();
    let (c, sn) = (ang.cos(), ang.sin());
    let th = 0.005f32;
    // The slope: a 1.6 m x 15 mm x 0.4 m box turned about z, top face
    // through the origin going down towards +x.
    let cube = Mesh::cube(1.0);
    let bp: Vec<Point3> = cube
        .positions()
        .iter()
        .map(|q| {
            let (x, y, z) = (1.6 * q[0], 0.015 * (q[1] - 0.5), 0.4 * q[2]);
            [x * c + y * sn, -x * sn + y * c, z]
        })
        .collect();
    let bf: Vec<Vec<u32>> = cube.faces().map(|fc| cube.face_vertices(fc).map(|v| v.index() as u32).collect()).collect();
    let col = ClothCollider::new(&Mesh::from_polygons(&bp, &bf).unwrap()).unwrap();
    // The square, 4 cm, lying on the slope at the thickness above it.
    let mut p = Vec::new();
    for j in 0..=n_side {
        for i in 0..=n_side {
            let (u, v) = (0.04 * i as f32 / n_side as f32 - 0.02, 0.04 * j as f32 / n_side as f32 - 0.02);
            p.push([u * c + th * sn, -u * sn + th * c, v]);
        }
    }
    let w = n_side + 1;
    let mut f = Vec::new();
    for j in 0..n_side {
        for i in 0..n_side {
            let a = j * w + i;
            f.push([a, a + w, a + w + 1, a + 1]);
        }
    }
    let m = Mesh::from_polygons(&p, &f).unwrap();
    let n = m.vertex_slots();
    let slide = |mu: f32| {
        let o = stiff(ClothOptions { friction: mu, damping: 0.0, shape_stiffness: vec![1e5; n], ..Default::default() });
        let mut s = ClothSim::new(&m, &[], &o).unwrap();
        s.run(24, false, &[&col]).unwrap();
        let x = s.positions();
        let cx: f32 = x.iter().map(|q| q[0] * c - q[1] * sn).sum::<f32>() / x.len() as f32;
        cx
    };
    let (held, slid) = (slide(0.5), slide(0.2));
    eprintln!("slope slide (m): friction 0.5 {held:.4}, 0.2 {slid:.4}");
    // Friction acts on the velocities after each substep, so a held square
    // still creeps a little (15 mm in the second, against 0.48 m at 0.2).
    assert!(held.abs() < 0.03, "friction 0.5 should hold: {held}");
    assert!((0.35..0.6).contains(&slid), "friction 0.2 should slide about 0.47 m: {slid}");
}

#[test]
fn stiff_options_are_checked() {
    let (m, pins) = cantilever();
    let n = m.vertex_slots();
    for (k, o) in [
        ("solver_iterations", ClothOptions { solver_iterations: 0, ..Default::default() }),
        ("solver_iterations", ClothOptions { solver_iterations: 65, ..Default::default() }),
        ("shape_stiffness", ClothOptions { shape_stiffness: vec![-1.0; n], ..Default::default() }),
        ("shape_stiffness", ClothOptions { shape_stiffness: vec![1.0; n + 1], ..Default::default() }),
        ("shape_levels", ClothOptions { shape_levels: 5, ..Default::default() }),
        ("shape_radius", ClothOptions { shape_radius: f32::NAN, ..Default::default() }),
        ("chebyshev_rho", ClothOptions { chebyshev_rho: 1.0, ..Default::default() }),
        // Chebyshev needs three or more iterations.
        ("chebyshev_rho", ClothOptions { chebyshev_rho: 0.5, solver_iterations: 2, ..Default::default() }),
        ("bend_links", ClothOptions { bend_links: -1.0, ..Default::default() }),
    ] {
        match ClothSim::new(&m, &pins, &o) {
            Err(ClothError::BadOption(name, _)) => assert_eq!(name, k),
            other => panic!("{k}: {other:?}"),
        }
    }
}

#[test]
fn closed_thin_slab_inside_test_matches_the_winding_number() {
    // A 3 mm closed slab (a cap's bill): `query` with an unbounded reach
    // (as `report` uses for closed colliders) is "inside" exactly where
    // the generalized winding number is.
    let (na, nr) = (20usize, 6usize);
    let mut v: Vec<Point3> = Vec::new();
    for layer in 0..2 {
        for i in 0..=nr {
            for j in 0..=na {
                let a = -1.1 + 2.2 * j as f32 / na as f32;
                let rr = 0.097 + 0.07 * i as f32 / nr as f32 * (a / 1.1 * 1.57).cos().max(0.05);
                v.push([rr * a.cos(), 0.04 - 0.15 * (rr - 0.096) - 0.003 * layer as f32, rr * a.sin()]);
            }
        }
    }
    let w = na + 1;
    let id = |l: usize, i: usize, j: usize| (l * (nr + 1) * w + i * w + j) as u32;
    let mut f: Vec<[u32; 4]> = Vec::new();
    for i in 0..nr {
        for j in 0..na {
            f.push([id(0, i, j), id(0, i, j + 1), id(0, i + 1, j + 1), id(0, i + 1, j)]);
            f.push([id(1, i, j), id(1, i + 1, j), id(1, i + 1, j + 1), id(1, i, j + 1)]);
        }
    }
    for j in 0..na {
        f.push([id(0, 0, j), id(1, 0, j), id(1, 0, j + 1), id(0, 0, j + 1)]);
        f.push([id(0, nr, j + 1), id(1, nr, j + 1), id(1, nr, j), id(0, nr, j)]);
    }
    for i in 0..nr {
        f.push([id(0, i + 1, 0), id(1, i + 1, 0), id(1, i, 0), id(0, i, 0)]);
        f.push([id(0, i, na), id(1, i, na), id(1, i + 1, na), id(0, i + 1, na)]);
    }
    let m = Mesh::from_polygons(&v, &f).unwrap();
    let c = ClothCollider::new(&m).unwrap();
    assert!(c.is_closed());
    let tris = m.to_triangles();
    let pos = m.positions();
    let wind = |p: Point3| -> f64 {
        let mut s = 0.0f64;
        for t in &tris {
            let q = t.map(|i| {
                let a = pos[i as usize];
                [(a[0] - p[0]) as f64, (a[1] - p[1]) as f64, (a[2] - p[2]) as f64]
            });
            let l = |v: [f64; 3]| (v[0] * v[0] + v[1] * v[1] + v[2] * v[2]).sqrt();
            let d = |u: [f64; 3], v: [f64; 3]| u[0] * v[0] + u[1] * v[1] + u[2] * v[2];
            let (a, b, cc) = (q[0], q[1], q[2]);
            let det = a[0] * (b[1] * cc[2] - b[2] * cc[1]) - a[1] * (b[0] * cc[2] - b[2] * cc[0]) + a[2] * (b[0] * cc[1] - b[1] * cc[0]);
            let den = l(a) * l(b) * l(cc) + d(a, b) * l(cc) + d(b, cc) * l(a) + d(cc, a) * l(b);
            s += 2.0 * det.atan2(den);
        }
        s / (4.0 * std::f64::consts::PI)
    };
    let mut wrong = 0;
    let mut inside = 0;
    for i in 0..24 {
        for j in 0..12 {
            for k in 0..24 {
                let p = [-0.05 + 0.25 * i as f32 / 23.0, 0.0 + 0.06 * j as f32 / 11.0, -0.2 + 0.4 * k as f32 / 23.0];
                let w = wind(p);
                let q = c.query(p, f32::INFINITY).unwrap();
                inside += (w > 0.5) as usize;
                wrong += ((q.signed_distance < 0.0) != (w > 0.5)) as usize;
            }
        }
    }
    assert_eq!(wrong, 0, "{inside} inside");
}

#[test]
fn shape_matching_survives_collinear_clusters() {
    // A fan: a row of vertices 5 mm apart and one apex 20 cm away. Clusters
    // of 2 cm hold only row vertices, all on one line (the turn about the
    // line is undetermined); nothing may turn NaN.
    let k = 30u32;
    let mut p: Vec<Point3> = (0..=k).map(|i| [0.005 * i as f32, 0.0, 0.0]).collect();
    p.push([0.075, 0.0, 0.2]);
    let f: Vec<[u32; 3]> = (0..k).map(|i| [i, i + 1, k + 1]).collect();
    let m = Mesh::from_polygons(&p, &f).unwrap();
    let n = m.vertex_slots();
    let o = ClothOptions { shape_stiffness: vec![1e5; n], shape_radius: 0.02, substeps: 8, ..Default::default() };
    let mut s = ClothSim::new(&m, &[k + 1], &o).unwrap();
    assert!(s.shape_clusters().0 > 0);
    s.run(24, false, &[]).unwrap();
    assert!(s.positions().iter().flatten().all(|c| c.is_finite()));
}

#[test]
fn non_finite_rest_positions_are_refused() {
    // Each such vertex used to key to one cluster cell and become its own
    // centre (quadratic with an explicit shape_radius); none has a shape.
    let (m, pins) = cantilever();
    for bad in [f32::NAN, f32::INFINITY, f32::NEG_INFINITY] {
        let mut mesh = m.clone();
        mesh.positions_mut()[30] = [bad, 0.0, 0.0];
        let n = mesh.vertex_slots();
        for o in [
            ClothOptions::default(),
            stiff(ClothOptions { shape_stiffness: vec![1e5; n], shape_radius: 0.01, ..Default::default() }),
        ] {
            match ClothSim::new(&mesh, &pins, &o) {
                Err(ClothError::BadOption("mesh", why)) => assert!(why.contains("vertex 30"), "{why}"),
                other => panic!("{bad}: {:?}", other.map(|_| ())),
            }
        }
    }
}

#[test]
fn a_tiny_shape_radius_is_raised_to_one_mean_edge() {
    // 1e-7 m used to put the whole cloth in one grid cell (quadratic) and
    // form no cluster; now it is one mean edge (about 6 mm here, the
    // triangles' diagonals included), and clusters form.
    let (m, pins) = cantilever();
    let n = m.vertex_slots();
    let tiny = ClothSim::new(&m, &pins, &stiff(ClothOptions { shape_stiffness: vec![1e5; n], shape_radius: 1e-7, shape_levels: 1, ..Default::default() })).unwrap();
    let (clusters, per) = tiny.shape_clusters();
    assert!(clusters > 10 && per >= 1.0, "{clusters} {per}");
}

/// With the `gpu` feature a moving frame is two halves the GPU backend can
/// split (`begin_moving_frame`, `run_moving_substeps`): with shape matching
/// and solver iterations on they give the same bits as `step_frame_moving`.
#[cfg(feature = "gpu")]
#[test]
fn stiff_moving_frame_halves_match_step_frame_moving() {
    let ball = Mesh::uv_sphere(0.12, 24, 12);
    let rest: Vec<Point3> = ball.positions().to_vec();
    let pose = |f: u32| -> Vec<Point3> { rest.iter().map(|p| [p[0] + 0.02 * f as f32, p[1] - 0.15, p[2]]).collect() };
    let mut cloth = Mesh::grid(12, 12, 0.5, 0.5);
    for p in cloth.positions_mut() {
        *p = [p[0], 0.0, p[1]];
    }
    let n = cloth.vertex_slots();
    let opts = ClothOptions { substeps: 8, shape_stiffness: vec![1e5; n], solver_iterations: 2, ..Default::default() };
    let start = || {
        let cols = vec![ClothCollider::from_triangles_moving(pose(0), ball.to_triangles()).unwrap()];
        let mut sim = ClothSim::new(&cloth, &[0, 12], &opts).unwrap();
        assert_eq!(sim.bind_pins(&cols[0], 0, &[12]).unwrap(), 1);
        (sim, cols)
    };
    let (mut a, mut ca) = start();
    let (mut b, mut cb) = start();
    assert!(a.stiff.is_some());
    for f in 1..=4 {
        let p = pose(f);
        a.step_frame_moving(&mut ca, &[Some(&p)]).unwrap();
        let win = b.begin_moving_frame(&mut cb, &[Some(&p)]).unwrap();
        b.run_moving_substeps(&mut cb, win).unwrap();
    }
    assert_eq!(hash(a.positions()), hash(b.positions()));
}
