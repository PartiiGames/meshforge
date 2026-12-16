//! The report's strain fields and worst edges, and the crossing check on
//! a sewn shirt.
use super::*;
use crate::ops::garment::{tshirt, TshirtParams};
use crate::Mesh;

/// A sheet of `n` x `n` quads hung from two corners.
fn hung_sheet(n: u32) -> (Mesh, ClothSim) {
    let w = n + 1;
    let mut p = Vec::new();
    for j in 0..=n {
        for i in 0..=n {
            p.push([i as f32 / n as f32 - 0.5, 1.0, j as f32 / n as f32 - 0.5]);
        }
    }
    let mut f = Vec::new();
    for j in 0..n {
        for i in 0..n {
            let a = j * w + i;
            f.push([a, a + w, a + w + 1, a + 1]);
        }
    }
    let m = Mesh::from_polygons(&p, &f).unwrap();
    let mut sim = ClothSim::new(&m, &[0, n], &ClothOptions::default()).unwrap();
    sim.run(30, false, &[]).unwrap();
    (m, sim)
}

/// Every mesh edge's strain, worst first, from the mesh and the sim's
/// positions: an independent scan.
fn brute(m: &Mesh, x: &[Point3]) -> Vec<EdgeStrain> {
    let rest = m.positions();
    let mut v: Vec<EdgeStrain> = m
        .edges()
        .filter_map(|e| {
            let (a, b) = m.edge_vertices(e);
            let (a, b) = (a.raw(), b.raw());
            let r = length(sub(rest[b as usize], rest[a as usize]));
            let l = length(sub(x[b as usize], x[a as usize]));
            (r > 0.0).then(|| EdgeStrain { a, b, rest: r, length: l, strain: l / r - 1.0 })
        })
        .collect();
    v.sort_by(|p, q| {
        q.strain
            .abs()
            .total_cmp(&p.strain.abs())
            .then((p.a, p.b).cmp(&(q.a, q.b)))
    });
    v
}

#[test]
fn worst_edges_match_a_brute_force_scan() {
    let (m, sim) = hung_sheet(16);
    let all = brute(&m, sim.positions());
    for n in [0, 1, WORST_EDGES, 50, all.len(), all.len() + 10] {
        let r = sim.report_worst(&[], n);
        assert_eq!(r.worst_edges, all[..n.min(all.len())], "n = {n}");
    }
    let r = sim.report(&[]);
    assert_eq!(r.worst_edges.len(), WORST_EDGES);
    // The signed extremes, and max_strain as the larger magnitude.
    let hi = all.iter().map(|e| e.strain).fold(0.0f32, f32::max);
    let lo = all.iter().map(|e| e.strain).fold(0.0f32, f32::min);
    assert_eq!((r.max_stretch, r.max_compression), (hi, lo));
    assert!(r.max_stretch > 0.0 && r.max_compression < 0.0, "{r:?}");
    assert_eq!(r.max_strain, r.max_stretch.max(-r.max_compression));
    assert_eq!(r.max_strain, all[0].strain.abs());
    // Only the worst-edge count differs between the two calls.
    let mut r8 = sim.report_worst(&[], 3);
    r8.worst_edges = r.worst_edges.clone();
    assert_eq!(r8, r);
}

#[test]
fn report_is_deterministic() {
    let (_, a) = hung_sheet(12);
    let (_, b) = hung_sheet(12);
    assert_eq!(a.report(&[]), b.report(&[]));
}

/// Two rectangular panels sewn at both sides and wrapped round a
/// cylinder: a clean sewn garment.
fn sewn_tube() -> (Vec<Point3>, Vec<[u32; 3]>) {
    use crate::ops::garment::{sew_panels, Finish, Panel, PanelEdge, Seam, Seg};
    let (w, h) = (0.5, 0.4);
    let rect = |name: &str| Panel {
        name: name.into(),
        edges: [
            ("hem", [0.0, 0.0], [w, 0.0], Finish::Hem),
            ("right", [w, 0.0], [w, h], Finish::Seam),
            ("top", [w, h], [0.0, h], Finish::Hem),
            ("left", [0.0, h], [0.0, 0.0], Finish::Seam),
        ]
        .into_iter()
        .map(|(n, a, b, finish)| PanelEdge { name: n.into(), segs: vec![Seg::Line(a, b)], finish })
        .collect(),
    };
    let panels = [rect("front"), rect("back")];
    let seams = [Seam { a: (0, 1), b: (1, 3) }, Seam { a: (1, 1), b: (0, 3) }];
    let sewn = sew_panels(&panels, &seams, 0.02).unwrap();
    let r = w / std::f64::consts::PI;
    let pos = sewn
        .home
        .iter()
        .map(|&(p, v)| {
            let [u, y] = sewn.panel_points[p as usize][v as usize];
            let t = if p == 0 { std::f64::consts::PI * (1.0 - u / w) } else { -std::f64::consts::PI * u / w };
            [(r * t.cos()) as f32, y as f32, (r * t.sin()) as f32]
        })
        .collect();
    (pos, sewn.triangles)
}

#[test]
fn a_clean_sewn_garment_has_no_crossings() {
    let (pos, tris) = sewn_tube();
    assert!(tris.len() > 500, "{}", tris.len());
    assert!(crossings_triangles(&pos, &tris).is_empty());
    let idx: Vec<u32> = tris.iter().flatten().copied().collect();
    let m = Mesh::from_triangles(&pos, &idx).unwrap();
    assert_eq!(m.num_faces(), tris.len());
    assert!(crossings(&m).is_empty());
    // Moving the back (not its seams) forward by more than the radius
    // puts it through the front.
    let r = 0.5 / std::f32::consts::PI;
    let mut through = pos.clone();
    for p in &mut through {
        if p[2] < -1e-4 {
            p[2] += 1.2 * r;
        }
    }
    assert!(!crossings_triangles(&through, &tris).is_empty());
}

/// The default shirt on the armless dress form with its creases left as
/// the relaxation makes them (the untangle step off: the returned shirt
/// has none), so it crosses: of our face pairs, those sharing no vertex
/// are the crate's other, independently written self-intersection check's
/// (sweep and prune, a tolerance band; it skips every pair sharing a
/// vertex); ours add folds through a 1-ring neighbour. Both counts are
/// held above 0 so the comparison cannot go hollow.
#[test]
fn shirt_crossings_match_self_intersections() {
    let (fp, ft) = crate::ops::garment::dress_form(48);
    crate::ops::garment::NO_UNTANGLE.with(|c| c.set(true));
    let g = tshirt(&TshirtParams::default(), Some((&fp, &ft)));
    crate::ops::garment::NO_UNTANGLE.with(|c| c.set(false));
    let g = g.unwrap();
    let idx: Vec<u32> = g.triangles.iter().flatten().copied().collect();
    let m = Mesh::from_triangles(&g.positions, &idx).unwrap();
    let ours = crossings(&m);
    let si = crate::ops::self_intersections(&m, usize::MAX);
    assert!(si.complete);
    let verts = |f: u32| g.triangles[f as usize];
    let apart: Vec<[u32; 2]> = ours
        .iter()
        .copied()
        .filter(|&[f, h]| !verts(f).iter().any(|v| verts(h).contains(v)))
        .collect();
    assert_eq!(apart.len(), si.count);
    assert!(si.pairs.iter().all(|p| apart.contains(p)), "{:?}", si.pairs);
    println!("armless shirt: {} crossing pairs, {} share no vertex", ours.len(), apart.len());
    assert!(!apart.is_empty(), "the creased shirt no longer crosses: pick another");
    assert!(ours.len() > apart.len(), "{} {}", ours.len(), apart.len());
    assert_eq!(ours, crossings(&m));
}

/// The crossing check's cost (one capped scan, as `cloth_simulate` runs
/// it) against the simulation's on a size M shirt, and how many of the
/// placed shirt's crossing pairs share no vertex (prints; `--ignored
/// --nocapture`).
#[test]
#[ignore = "timing: run with --ignored --nocapture"]
fn crossing_check_cost() {
    use crate::ops::garment::dress_form;
    use std::time::Instant;
    for target in [6000, 6300] {
        let p = TshirtParams { target_vertices: target, ..Default::default() };
        let g = tshirt(&p, None).unwrap();
        let idx: Vec<u32> = g.triangles.iter().flatten().copied().collect();
        let mut m = Mesh::from_triangles(&g.positions, &idx).unwrap();
        let (fp, ft) = dress_form(48);
        let form = ClothCollider::from_triangles(fp, ft).unwrap();
        let median = |m: &Mesh| {
            let mut t: Vec<f64> = (0..7)
                .map(|_| {
                    let s = Instant::now();
                    std::hint::black_box(crossings_capped(m, CROSSING_MAX_TESTS, 1 << 16));
                    s.elapsed().as_secs_f64() * 1e3
                })
                .collect();
            t.sort_by(f64::total_cmp);
            t[3]
        };
        let placed = crossings(&m);
        let verts = |f: u32| g.triangles[f as usize];
        let apart = placed.iter().filter(|&&[f, h]| !verts(f).iter().any(|v| verts(h).contains(v))).count();
        let before = (placed.len(), median(&m));
        let mut sim = ClothSim::new(&m, &g.pins, &ClothOptions::default()).unwrap();
        let frames = 24;
        let s = Instant::now();
        sim.run(frames, false, &[&form]).unwrap();
        let frame_ms = s.elapsed().as_secs_f64() * 1e3 / frames as f64;
        sim.write_back(&mut m);
        let after = (crossings(&m).len(), median(&m));
        println!(
            "crossings target {target}: {} vertices, {} triangles; before {} pairs ({apart} sharing no vertex) in {:.2} ms, after {frames} frames {} pairs in {:.2} ms (median of 7); sim {frame_ms:.1} ms/frame at {} substeps",
            g.positions.len(),
            g.triangles.len(),
            before.0,
            before.1,
            after.0,
            after.1,
            ClothOptions::default().substeps
        );
    }
}

/// The cost of one tested pair on the worst layouts (every box overlapping
/// every other): a 6000-gon fanned from a corner (every pair tested
/// across the shared corner) and a sheet crumpled into a ball (prints;
/// `--ignored --nocapture`).
#[test]
#[ignore = "timing: run with --ignored --nocapture"]
fn crossing_test_cost() {
    use std::time::Instant;
    let n = 6000u32;
    let fan_pos: Vec<Point3> = (0..n)
        .map(|i| {
            let t = std::f32::consts::TAU * i as f32 / n as f32;
            [0.5 * t.cos(), 0.0, 0.5 * t.sin()]
        })
        .collect();
    let fan: Vec<[u32; 3]> = (1..n - 1).map(|k| [0, k, k + 1]).collect();
    // A 60x60 sheet's triangles over vertices thrown at random into a
    // 10 cm cube: crumpled into a ball.
    let w = 61u32;
    let r = |i: u32, k: u32| (((i * 3 + k).wrapping_mul(2654435761) >> 8) as f32 / (1u32 << 24) as f32) * 0.1;
    let sq_pos: Vec<Point3> = (0..w * w).map(|i| [r(i, 0), r(i, 1), r(i, 2)]).collect();
    let mut sq = Vec::new();
    for j in 0..w - 1 {
        for i in 0..w - 1 {
            let v = j * w + i;
            sq.push([v, v + 1, v + w]);
            sq.push([v + 1, v + w + 1, v + w]);
        }
    }
    // The mesh form on a 6000-gon: one face, so every pair is visited and
    // skipped untested (about 18M visits).
    let gon = Mesh::from_polygons(&fan_pos, &[(0..n).collect::<Vec<u32>>()]).unwrap();
    let mut t: Vec<(f64, Crossings)> = (0..5)
        .map(|_| {
            let s = Instant::now();
            let c = crossings_capped(&gon, CROSSING_MAX_TESTS, 16);
            (s.elapsed().as_secs_f64() * 1e3, c)
        })
        .collect();
    t.sort_by(|a, b| a.0.total_cmp(&b.0));
    let (ms, c) = &t[2];
    println!(
        "crossing visits 6000-gon mesh (one face): {} visits, {} tests in {ms:.1} ms ({:.1} ns a visit, median of 5), complete {}",
        c.visits,
        c.tests,
        ms * 1e6 / c.visits as f64,
        c.complete
    );
    for (what, pos, tris) in [("6000-gon fan", &fan_pos, &fan), ("60x60 sheet crumpled into a ball", &sq_pos, &sq)] {
        let mut t: Vec<(f64, Crossings)> = (0..5)
            .map(|_| {
                let s = Instant::now();
                let c = crossings_triangles_capped(pos, tris, CROSSING_MAX_TESTS, 16);
                (s.elapsed().as_secs_f64() * 1e3, c)
            })
            .collect();
        t.sort_by(|a, b| a.0.total_cmp(&b.0));
        let (ms, c) = &t[2];
        println!(
            "crossing tests {what}: {} triangles, {} tests in {ms:.1} ms ({:.1} ns a test, median of 5), {} crossings, complete {}",
            tris.len(),
            c.tests,
            ms * 1e6 / c.tests as f64,
            c.count,
            c.complete
        );
    }
}
