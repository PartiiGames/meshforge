//! Tests of the per-face rest length scale (`ClothRest::length_scale`),
//! per-edge rest lengths (`RestMetric::EdgeLengths`), lengths-only rests
//! (`RestMeasures::LengthsOnly`) and `RestBend::Zero`, with a replay of the
//! 413ef025 build as patched by hatlab.
use super::*;
use crate::Mesh;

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

/// An `n` x `n` grid over `size` metres in XZ at height 1: quads, or each
/// quad split into two triangles. Bent by a bump for x > 0 (dihedral
/// hinges), flat for x < 0 (isometric hinges).
fn grid(n: u32, size: f32, triangles: bool) -> Mesh {
    let w = n + 1;
    let mut p = Vec::new();
    for j in 0..=n {
        for i in 0..=n {
            let (u, v) = (i as f32 / n as f32, j as f32 / n as f32);
            let x = size * (u - 0.5);
            let y = if x > 0.0 { 1.0 + 0.4 * x * x / size + 0.02 * (9.0 * v).sin() } else { 1.0 };
            p.push([x, y, size * (v - 0.5)]);
        }
    }
    let mut f: Vec<Vec<u32>> = Vec::new();
    for j in 0..n {
        for i in 0..n {
            let a = j * w + i;
            if triangles {
                f.push(vec![a, a + w, a + w + 1]);
                f.push(vec![a, a + w + 1, a + 1]);
            } else {
                f.push(vec![a, a + w, a + w + 1, a + 1]);
            }
        }
    }
    if triangles {
        let idx: Vec<u32> = f.into_iter().flatten().collect();
        Mesh::from_triangles(&p, &idx).unwrap()
    } else {
        let q: Vec<[u32; 4]> = f.into_iter().map(|v| [v[0], v[1], v[2], v[3]]).collect();
        Mesh::from_polygons(&p, &q).unwrap()
    }
}

fn opts() -> ClothOptions {
    ClothOptions { bend: 1e-4, ..Default::default() }
}

fn pins(n: u32) -> Vec<u32> {
    vec![0, n]
}

fn run(mut s: ClothSim, frames: u32) -> u64 {
    for _ in 0..frames {
        s.step_frame(&[]).unwrap();
    }
    hash(s.positions())
}

/// Per face slot: 0.8 for faces left of x = 0 (by their centroid), else 1.
fn two_regions(m: &Mesh) -> Vec<f32> {
    let mut s = vec![1.0f32; m.face_slots()];
    for f in m.faces() {
        let vs: Vec<Point3> = m.face_vertices(f).map(|v| m.positions()[v.raw() as usize]).collect();
        let cx = vs.iter().map(|p| p[0]).sum::<f32>() / vs.len() as f32;
        if cx < 0.0 {
            s[f.raw() as usize] = 0.8;
        }
    }
    s
}

/// Face slots of each mesh edge (key order), in face order.
fn edge_faces(m: &Mesh) -> HashMap<(u32, u32), Vec<u32>> {
    let mut out: HashMap<(u32, u32), Vec<u32>> = HashMap::new();
    for f in m.faces() {
        let lv: Vec<u32> = m.face_vertices(f).map(|v| v.raw()).collect();
        for k in 0..lv.len() {
            let (a, b) = (lv[k], lv[(k + 1) % lv.len()]);
            out.entry((a.min(b), a.max(b))).or_default().push(f.raw());
        }
    }
    out
}

/// A per-edge length table: each mesh edge's start length times a factor
/// in [0.9, 1.1] from its vertex ids.
fn table(m: &Mesh) -> Vec<([u32; 2], f32)> {
    let x = m.positions();
    m.edges()
        .map(|e| {
            let (a, b) = m.edge_vertices(e);
            let (a, b) = (a.raw(), b.raw());
            let f = 0.9 + 0.2 * ((a.wrapping_mul(2654435761) ^ b.wrapping_mul(40503)) % 1000) as f32 / 1000.0;
            ([b, a], length(sub(x[b as usize], x[a as usize])) * f)
        })
        .collect()
}

#[test]
fn all_ones_scale_is_none_bit_for_bit() {
    for tri in [false, true] {
        let m = grid(12, 0.6, tri);
        let ones = vec![1.0f32; m.face_slots()];
        let o = opts();
        let none = run(ClothSim::with_rest(&m, &ClothRest::default(), &pins(12), &o).unwrap(), 20);
        let plain = run(ClothSim::new(&m, &pins(12), &o).unwrap(), 20);
        assert_eq!(none, plain);
        let one = run(
            ClothSim::with_rest(&m, &ClothRest::default().with_length_scale(ones.clone()), &pins(12), &o).unwrap(),
            20,
        );
        assert_eq!(one, none, "triangles {tri}");
        // Over a rest shape and an edge table too.
        let shape: Vec<Point3> = m.positions().iter().map(|p| [p[0] * 1.05, 1.0, p[2]]).collect();
        let pos = |r: ClothRest| run(ClothSim::with_rest(&m, &r, &pins(12), &o).unwrap(), 12);
        assert_eq!(
            pos(ClothRest::from_positions(shape.clone()).with_length_scale(ones.clone())),
            pos(ClothRest::from_positions(shape))
        );
        assert_eq!(
            pos(ClothRest::from_edge_lengths(table(&m)).with_length_scale(ones.clone())),
            pos(ClothRest::from_edge_lengths(table(&m)))
        );
        // And a scaled run differs.
        let half = pos(ClothRest::default().with_length_scale(two_regions(&m)));
        assert_ne!(half, pos(ClothRest::default()));
    }
}

#[test]
fn edges_rest_at_scaled_lengths_inside_and_the_mean_across_regions() {
    for tri in [false, true] {
        let m = grid(8, 0.6, tri);
        let sc = two_regions(&m);
        let sim = ClothSim::with_rest(&m, &ClothRest::default().with_length_scale(sc.clone()), &pins(8), &opts()).unwrap();
        let x = m.positions();
        let ef = edge_faces(&m);
        let (mut inside, mut across) = (0, 0);
        for &(a, b, l) in &sim.edges {
            let fs = &ef[&(a.min(b), a.max(b))];
            let base = length(sub(x[b as usize], x[a as usize]));
            let s = if fs.len() == 1 { sc[fs[0] as usize] } else { 0.5 * (sc[fs[0] as usize] + sc[fs[1] as usize]) };
            if fs.len() == 2 && sc[fs[0] as usize] != sc[fs[1] as usize] {
                across += 1;
                assert_eq!(s, 0.9);
            } else if sc[fs[0] as usize] == 0.8 {
                inside += 1;
            }
            assert_eq!(l.to_bits(), (base * s).to_bits(), "edge {a}-{b}");
        }
        assert!(inside > 20 && across >= 8, "{inside} {across}");
        // Shear diagonals (quads): the face's scale.
        if !tri {
            let mut diag = 0;
            for f in m.faces() {
                let lv: Vec<u32> = m.face_vertices(f).map(|v| v.raw()).collect();
                for (a, b) in [(lv[0], lv[2]), (lv[1], lv[3])] {
                    let c = sim.stretch.iter().find(|c| (c.i, c.j) == (a, b) || (c.j, c.i) == (a, b)).unwrap();
                    let base = length(sub(x[b as usize], x[a as usize]));
                    assert_eq!(c.rest.to_bits(), (base * sc[f.raw() as usize]).to_bits());
                    diag += 1;
                }
            }
            assert_eq!(diag, 2 * 64);
        }
        // The strain report measures against the scaled lengths: the start
        // shape is 25 % long inside the 0.8 region.
        let r = sim.report(&[]);
        assert!((r.max_stretch - 0.25).abs() < 1e-4, "{}", r.max_stretch);
    }
}

#[test]
fn scale_applies_after_the_pattern_and_table_lengths() {
    let m = grid(6, 0.4, true);
    let twos = vec![2.0f32; m.face_slots()];
    for r in [ClothRest::from_edge_lengths(table(&m)), ClothRest::from_positions(m.positions().iter().map(|p| [p[0], 1.0, p[2]]).collect())] {
        let a = ClothSim::with_rest(&m, &r, &pins(6), &opts()).unwrap();
        let b = ClothSim::with_rest(&m, &r.clone().with_length_scale(twos.clone()), &pins(6), &opts()).unwrap();
        for (ea, eb) in a.edges.iter().zip(&b.edges) {
            assert_eq!((ea.0, ea.1), (eb.0, eb.1));
            assert_eq!(eb.2.to_bits(), (ea.2 * 2.0).to_bits());
        }
    }
}

#[test]
fn scale_leaves_masses_and_hinges_unchanged() {
    for tri in [false, true] {
        let m = grid(10, 0.6, tri);
        let o = opts();
        let a = ClothSim::new(&m, &pins(10), &o).unwrap();
        let b = ClothSim::with_rest(&m, &ClothRest::default().with_length_scale(two_regions(&m)), &pins(10), &o).unwrap();
        assert!(a.w.iter().zip(&b.w).all(|(p, q)| p.to_bits() == q.to_bits()), "masses");
        assert_eq!(a.bend.items.len(), b.bend.items.len());
        assert!(!a.bend.items.is_empty() && !a.iso.items.is_empty());
        for (p, q) in a.bend.items.iter().zip(&b.bend.items) {
            assert_eq!((p.v, p.rest.to_bits(), p.alpha.to_bits()), (q.v, q.rest.to_bits(), q.alpha.to_bits()));
        }
        assert_eq!(a.iso.items.len(), b.iso.items.len());
        for (p, q) in a.iso.items.iter().zip(&b.iso.items) {
            assert_eq!(p.v, q.v);
            assert_eq!(p.c.map(f32::to_bits), q.c.map(f32::to_bits));
            assert_eq!((p.neg_inv_denom.to_bits(), p.at.to_bits()), (q.neg_inv_denom.to_bits(), q.at.to_bits()));
        }
        // The attachments measure the scaled lengths.
        assert!(a.attach.iter().zip(&b.attach).any(|(p, q)| p.dist != q.dist));
    }
}

#[test]
fn bad_scales_and_tables_are_refused() {
    let m = grid(4, 0.4, true);
    let nf = m.face_slots();
    let field = |r: ClothRest| match r.validate(&m) {
        Err(ClothError::BadOption(f, _)) => f,
        e => panic!("{e:?}"),
    };
    let sc = |v: Vec<f32>| ClothRest::default().with_length_scale(v);
    assert_eq!(field(sc(vec![1.0; nf - 1])), "rest.length_scale");
    assert_eq!(field(sc(vec![1.0; nf + 1])), "rest.length_scale");
    for bad in [f32::NAN, f32::INFINITY, 0.2, 4.5, -1.0, 0.0] {
        let mut v = vec![1.0; nf];
        v[3] = bad;
        assert_eq!(field(sc(v)), "rest.length_scale", "{bad}");
    }
    let mut ok = vec![1.0; nf];
    ok[0] = 0.25;
    ok[1] = 4.0;
    sc(ok).validate(&m).unwrap();
    // Edge tables.
    let t = table(&m);
    ClothRest::from_edge_lengths(t.clone()).validate(&m).unwrap();
    let tab = |t: Vec<([u32; 2], f32)>| ClothRest::from_edge_lengths(t);
    assert_eq!(field(tab(t[1..].to_vec())), "rest.edge_lengths", );
    let mut dup = t.clone();
    dup.push(([t[0].0[1], t[0].0[0]], 0.1));
    assert_eq!(field(tab(dup)), "rest.edge_lengths");
    let mut not_edge = t.clone();
    not_edge[0].0 = [0, 24];
    assert_eq!(field(tab(not_edge)), "rest.edge_lengths");
    let mut nan = t.clone();
    nan[2].1 = f32::NAN;
    assert_eq!(field(tab(nan)), "rest.edge_lengths");
    let mut neg = t;
    neg[2].1 = -0.01;
    assert_eq!(field(tab(neg)), "rest.edge_lengths");
}

#[test]
fn a_state_restores_only_into_the_same_scale() {
    let m = grid(8, 0.6, false);
    let o = opts();
    let with = |s: Option<Vec<f32>>| {
        let r = match s {
            Some(s) => ClothRest::default().with_length_scale(s),
            None => ClothRest::default(),
        };
        ClothSim::with_rest(&m, &r, &pins(8), &o).unwrap()
    };
    let mut a = with(Some(two_regions(&m)));
    for _ in 0..3 {
        a.step_frame(&[]).unwrap();
    }
    let st = a.state();
    assert!(with(None).restore(&st).is_err());
    let mut other = two_regions(&m);
    other[5] = 1.25;
    assert!(with(Some(other)).restore(&st).is_err());
    let mut same = with(Some(two_regions(&m)));
    same.restore(&st).unwrap();
    for _ in 0..3 {
        a.step_frame(&[]).unwrap();
        same.step_frame(&[]).unwrap();
    }
    assert_eq!(hash(a.positions()), hash(same.positions()));
    // A table too.
    let ta = ClothSim::with_rest(&m, &ClothRest::from_edge_lengths(table(&m)), &pins(8), &o).unwrap();
    assert!(with(None).restore(&ta.state()).is_err());
}

#[test]
fn zero_bend_keeps_the_start_models_and_rests_flat() {
    let m = grid(10, 0.6, true);
    let o = opts();
    let start = ClothSim::new(&m, &pins(10), &o).unwrap();
    let zero = ClothSim::with_rest(&m, &ClothRest::default().with_bend(RestBend::Zero), &pins(10), &o).unwrap();
    let flat = ClothSim::with_rest(&m, &ClothRest::default().with_bend(RestBend::Flat), &pins(10), &o).unwrap();
    assert!(start.bend.items.iter().any(|b| b.rest.abs() > 1e-2));
    assert_eq!(start.bend.items.len(), zero.bend.items.len());
    assert_eq!(start.iso.items.len(), zero.iso.items.len());
    for (p, q) in start.bend.items.iter().zip(&zero.bend.items) {
        assert_eq!((p.v, p.alpha.to_bits()), (q.v, q.alpha.to_bits()));
        assert_eq!(q.rest, 0.0);
    }
    // Flat makes every hinge isometric instead.
    assert!(flat.bend.items.is_empty());
}

/// Two sewn panels (`tests_rest::book`): bent so some hinges are dihedral.
fn panels() -> (RestPanels, Mesh) {
    let (s, m) = super::tests_rest::book(0.22, |x, y| 0.9 * x * x + 0.2 * y * x.abs());
    (RestPanels::from_sewn(&s), m)
}

#[test]
fn length_scale_over_a_pattern_scales_its_lengths_and_nothing_else() {
    let (p, m) = panels();
    let pins: Vec<u32> = vec![0, 1];
    let o = opts();
    let base = ClothRest::from_panels(p.clone()).with_bend(RestBend::Start);
    let a = ClothSim::with_rest(&m, &base, &pins, &o).unwrap();
    let sc = two_regions(&m);
    let b = ClothSim::with_rest(&m, &base.clone().with_length_scale(sc.clone()), &pins, &o).unwrap();
    let ef = edge_faces(&m);
    let mut changed = 0;
    for (ea, eb) in a.edges.iter().zip(&b.edges) {
        assert_eq!((ea.0, ea.1), (eb.0, eb.1));
        let fs = &ef[&(ea.0.min(ea.1), ea.0.max(ea.1))];
        let s = if fs.len() == 1 { sc[fs[0] as usize] } else { 0.5 * (sc[fs[0] as usize] + sc[fs[1] as usize]) };
        assert_eq!(eb.2.to_bits(), (ea.2 * s).to_bits());
        changed += usize::from(s != 1.0);
    }
    assert!(changed > 10, "{changed}");
    assert!(a.w.iter().zip(&b.w).all(|(p, q)| p.to_bits() == q.to_bits()), "masses");
    assert!(!a.bend.items.is_empty() || !a.iso.items.is_empty());
    for (p, q) in a.bend.items.iter().zip(&b.bend.items) {
        assert_eq!((p.v, p.rest.to_bits(), p.alpha.to_bits()), (q.v, q.rest.to_bits(), q.alpha.to_bits()));
    }
    for (p, q) in a.iso.items.iter().zip(&b.iso.items) {
        assert_eq!((p.v, p.c.map(f32::to_bits), p.neg_inv_denom.to_bits()), (q.v, q.c.map(f32::to_bits), q.neg_inv_denom.to_bits()));
    }
    // An all-ones scale over the pattern runs bit for bit as none.
    let ones = vec![1.0f32; m.face_slots()];
    let r1 = run(ClothSim::with_rest(&m, &base.clone().with_length_scale(ones), &pins, &o).unwrap(), 10);
    assert_eq!(r1, run(ClothSim::with_rest(&m, &base, &pins, &o).unwrap(), 10));
}

#[test]
fn lengths_only_over_a_pattern_takes_its_lengths_and_the_start_measures() {
    let (p, m) = panels();
    let pins: Vec<u32> = vec![0, 1];
    let o = opts();
    let rest = ClothSim::with_rest(&m, &ClothRest::from_panels(p.clone()), &pins, &o).unwrap();
    let only = ClothSim::with_rest(&m, &ClothRest::from_panels(p).with_measures(RestMeasures::LengthsOnly), &pins, &o).unwrap();
    // The start shape with the same (flat) rest angles.
    let start = ClothSim::with_rest(&m, &ClothRest::default().with_bend(RestBend::Flat), &pins, &o).unwrap();
    assert!(rest.edges.iter().zip(&only.edges).all(|(p, q)| p.2.to_bits() == q.2.to_bits()), "lengths");
    assert!(start.w.iter().zip(&only.w).all(|(p, q)| p.to_bits() == q.to_bits()), "masses");
    assert!(rest.w.iter().zip(&only.w).any(|(p, q)| p != q), "the pattern's masses differ from the start's");
    assert_eq!(start.iso.items.len(), only.iso.items.len());
    for (p, q) in start.iso.items.iter().zip(&only.iso.items) {
        assert_eq!((p.v, p.c.map(f32::to_bits), p.neg_inv_denom.to_bits()), (q.v, q.c.map(f32::to_bits), q.neg_inv_denom.to_bits()));
    }
    for (p, q) in start.bend.items.iter().zip(&only.bend.items) {
        assert_eq!((p.v, p.rest.to_bits(), p.alpha.to_bits()), (q.v, q.rest.to_bits(), q.alpha.to_bits()));
    }
}

#[test]
fn zero_bend_over_a_pattern_keeps_the_seam_angle() {
    let (p, m) = panels();
    let pins: Vec<u32> = vec![0, 1];
    let o = opts();
    let seam = 0.3f32;
    let start = ClothSim::with_rest(&m, &ClothRest::from_panels(p.clone()).with_bend(RestBend::Start).with_seam_bend(seam), &pins, &o).unwrap();
    let zero = ClothSim::with_rest(&m, &ClothRest::from_panels(p).with_bend(RestBend::Zero).with_seam_bend(seam), &pins, &o).unwrap();
    assert_eq!(start.bend.items.len(), zero.bend.items.len());
    assert_eq!(start.iso.items.len(), zero.iso.items.len());
    let (mut seams, mut zeroed) = (0, 0);
    for (p, q) in start.bend.items.iter().zip(&zero.bend.items) {
        assert_eq!((p.v, p.alpha.to_bits()), (q.v, q.alpha.to_bits()));
        if (p.rest.abs() - seam).abs() < 1e-6 {
            // A seam: its given angle, as with any bend.
            assert_eq!(q.rest.to_bits(), p.rest.to_bits());
            seams += 1;
        } else {
            assert_eq!(q.rest, 0.0, "{:?} rested at {}", q.v, p.rest);
            zeroed += 1;
        }
    }
    assert!(seams > 3 && zeroed > 3, "{seams} seams, {zeroed} zeroed");
}

#[test]
fn a_zero_length_in_a_table_drops_only_that_stretch() {
    let m = grid(4, 0.4, true);
    let t = table(&m);
    let a = ClothSim::with_rest(&m, &ClothRest::from_edge_lengths(t.clone()), &pins(4), &opts()).unwrap();
    let mut z = t.clone();
    let k = z.iter().position(|e| e.0 == [6, 5] || e.0 == [5, 6] || (e.0[0] > 4 && e.0[1] > 4)).unwrap();
    let [za, zb] = z[k].0;
    z[k].1 = 0.0;
    let b = ClothSim::with_rest(&m, &ClothRest::from_edge_lengths(z), &pins(4), &opts()).unwrap();
    assert_eq!(b.stretch.len() + 1, a.stretch.len());
    assert!(!b.stretch.iter().any(|c| (c.i.min(c.j), c.i.max(c.j)) == (za.min(zb), za.max(zb))));
    assert!(b.edges.iter().any(|e| (e.0.min(e.1), e.0.max(e.1)) == (za.min(zb), za.max(zb)) && e.2 == 0.0));
    assert_eq!(strain_of(&b.edges, &b.x, 0).edges + 1, strain_of(&a.edges, &a.x, 0).edges);
    assert!(!b.attach.is_empty());
}

#[test]
fn a_non_manifold_pair_follows_the_rule_by_vertex_pair() {
    // Three triangles on one vertex pair: the builder cuts the pair into
    // boundary edges and splits apart the vertex fans it leaves, so each
    // face may keep a pair of its own. Whatever it keeps, every edge rests
    // at its pair's rule: one face its value, two the mean, more their sum
    // over their count.
    let p = [[0.0, 1.0, 0.0], [0.1, 1.0, 0.0], [0.05, 1.0, 0.08], [0.05, 1.0, -0.08], [0.05, 1.08, 0.0]];
    let (m, rep) = Mesh::from_triangles_with_report(&p, &[0, 1, 2, 1, 0, 3, 0, 1, 4]).unwrap();
    assert!(rep.nonmanifold_edges > 0);
    let mut sc = vec![1.0f32; m.face_slots()];
    for (k, f) in m.faces().enumerate() {
        sc[f.raw() as usize] = [0.5, 1.0, 2.0][k % 3];
    }
    let sim = ClothSim::with_rest(&m, &ClothRest::default().with_length_scale(sc.clone()), &[], &opts()).unwrap();
    let x = m.positions();
    let ef = edge_faces(&m);
    for &(a, b, l) in &sim.edges {
        let fs = &ef[&(a.min(b), a.max(b))];
        let sum = fs.iter().fold(0.0f32, |t, &f| t + sc[f as usize]);
        let s = match fs.len() {
            1 => sum,
            2 => 0.5 * sum,
            c => sum / c as f32,
        };
        assert_eq!(l.to_bits(), (length(sub(x[b as usize], x[a as usize])) * s).to_bits(), "{a}-{b} on {fs:?}");
    }
}

#[test]
fn self_collision_contact_size_ignores_the_scale() {
    let m = grid(10, 0.6, true);
    let o = ClothOptions { self_collision: true, ..opts() };
    let a = ClothSim::new(&m, &pins(10), &o).unwrap();
    let b = ClothSim::with_rest(&m, &ClothRest::default().with_length_scale(two_regions(&m)), &pins(10), &o).unwrap();
    let ones = ClothSim::with_rest(&m, &ClothRest::default().with_length_scale(vec![1.0; m.face_slots()]), &pins(10), &o).unwrap();
    let edge = |s: &ClothSim| format!("{:?}", s.selfc.as_ref().map(|c| c.contact_edge()));
    assert_eq!(edge(&a), edge(&b));
    assert_eq!(edge(&a), edge(&ones));
}

/// The constraint arrays a build gives, in a fixed order (sorted), as bits.
#[derive(Debug, PartialEq)]
struct Arrays {
    w: Vec<u32>,
    edges: Vec<(u32, u32, u32)>,
    stretch: Vec<(u32, u32, u32, u32, u32)>,
    bend: Vec<([u32; 4], u32, u32)>,
    iso: Vec<([u32; 4], [u32; 4], u32, u32)>,
    attach: Vec<(u32, u32, u32)>,
}

fn arrays(w: &[f32], edges: &[(u32, u32, f32)], stretch: &[Stretch], bend: &[Bend], iso: &[Iso], attach: &[Attach]) -> Arrays {
    let mut a = Arrays {
        w: w.iter().map(|x| x.to_bits()).collect(),
        edges: edges.iter().map(|e| (e.0, e.1, e.2.to_bits())).collect(),
        stretch: stretch.iter().map(|c| (c.i, c.j, c.rest.to_bits(), c.inv_denom.to_bits(), c.at.to_bits())).collect(),
        bend: bend.iter().map(|b| (b.v, b.rest.to_bits(), b.alpha.to_bits())).collect(),
        iso: iso.iter().map(|b| (b.v, b.c.map(f32::to_bits), b.neg_inv_denom.to_bits(), b.at.to_bits())).collect(),
        attach: attach.iter().map(|b| (b.v, b.pin, b.dist.to_bits())).collect(),
    };
    a.stretch.sort_unstable();
    a.bend.sort_unstable();
    a.iso.sort_unstable();
    a.attach.sort_unstable();
    a
}

#[test]
fn edge_lengths_with_zero_bend_replay_413ef025_patched() {
    for tri in [true, false] {
        let m = grid(12, 0.6, tri);
        let t = table(&m);
        let map: HashMap<(u32, u32), f32> = t.iter().map(|&([a, b], l)| ((a.min(b), a.max(b)), l)).collect();
        let nv = m.vertex_slots();
        let scaled = ClothOptions {
            stretch_scale: (0..nv).map(|i| 0.5 + (i % 7) as f32 * 0.25).collect(),
            bend_scale: (0..nv).map(|i| 2.0 - (i % 5) as f32 * 0.3).collect(),
            ..opts()
        };
        for o in [opts(), ClothOptions { bend: 3e-5, stretch: 2e3, shear: 50.0, attachment_slack: 0.02, ..Default::default() }, scaled] {
            let pinned = [0u32, 12, 5];
            let want = ref_413ef025(&m, &pinned, &o, &map).unwrap();
            let sim = ClothSim::with_rest(&m, &ClothRest::from_edge_lengths(t.clone()).with_bend(RestBend::Zero), &pinned, &o).unwrap();
            let got = arrays(&sim.w, &sim.edges, &sim.stretch, &sim.bend.items, &sim.iso.items, &sim.attach);
            assert!(!want.bend.is_empty() && !want.iso.is_empty() && !want.attach.is_empty());
            assert_eq!(got.w, want.w, "masses");
            assert_eq!(got.edges, want.edges, "edges");
            assert_eq!(got.stretch, want.stretch, "stretch");
            assert_eq!(got.bend, want.bend, "bend");
            assert_eq!(got.iso, want.iso, "iso");
            assert_eq!(got.attach, want.attach, "attachments");
        }
    }
    // A lengths-only positions rest is the same build as the table of its
    // lengths (triangles: no diagonals).
    let m = grid(10, 0.6, true);
    let shape: Vec<Point3> = m.positions().iter().map(|p| [p[0] * 0.97, 1.0, p[2] * 1.02]).collect();
    let tab: Vec<([u32; 2], f32)> = m
        .edges()
        .map(|e| {
            let (a, b) = m.edge_vertices(e);
            ([a.raw(), b.raw()], length(sub(shape[b.raw() as usize], shape[a.raw() as usize])))
        })
        .collect();
    let a = ClothSim::with_rest(
        &m,
        &ClothRest::from_positions(shape).with_measures(RestMeasures::LengthsOnly).with_bend(RestBend::Zero),
        &pins(10),
        &opts(),
    )
    .unwrap();
    let b = ClothSim::with_rest(&m, &ClothRest::from_edge_lengths(tab).with_bend(RestBend::Zero), &pins(10), &opts()).unwrap();
    assert_eq!(
        arrays(&a.w, &a.edges, &a.stretch, &a.bend.items, &a.iso.items, &a.attach),
        arrays(&b.w, &b.edges, &b.stretch, &b.bend.items, &b.iso.items, &b.attach)
    );
    assert_eq!(run(a, 10), run(b, 10));
}

/// `ClothSim::new` at 413ef025 (crates/meshforge/src/ops/cloth/mod.rs,
/// from `opts.validate()` to the end of the long-range attachments), copied
/// verbatim but for hatlab's two-line patch (marked `hatlab`): mesh-edge
/// rest lengths from `pattern` and every dihedral hinge resting at 0.
/// Returns the arrays the build makes before colouring and scheduling.
#[allow(clippy::all, unused_variables, unused_mut)]
fn ref_413ef025(mesh: &Mesh, pinned: &[u32], opts: &ClothOptions, pattern: &HashMap<(u32, u32), f32>) -> Result<Arrays, ClothError> {
    opts.validate()?;
    if mesh.num_faces() == 0 {
        return Err(ClothError::NoFaces);
    }
    let n = mesh.vertex_slots();
    for (k, v) in [
        ("bend_scale", &opts.bend_scale),
        ("stretch_scale", &opts.stretch_scale),
        ("shape_stiffness", &opts.shape_stiffness),
    ] {
        if !v.is_empty() && v.len() != n {
            return Err(ClothError::BadOption(
                k,
                format!("has {} values; the mesh has {n} vertex slots (or leave it empty)", v.len()),
            ));
        }
    }
    // Mean scale of a constraint's vertices (1 without scales).
    let mean_scale = |sc: &[f32], vs: &[u32]| -> f32 {
        vs.iter().map(|&v| sc[v as usize]).sum::<f32>() / vs.len() as f32
    };
    let x: Vec<Point3> = mesh.positions().to_vec();
    // A non-finite rest position has no shape to keep and no length to
    // hold (and would key every such vertex to one cluster cell).
    if let Some(v) = mesh.vertices().find(|v| !x[v.raw() as usize].iter().all(|c| c.is_finite())) {
        return Err(ClothError::BadOption(
            "mesh",
            format!("vertex {} has a non-finite rest position", v.raw()),
        ));
    }
    let mut is_pin = vec![false; n];
    for &p in pinned {
        if p as usize >= n || !mesh.is_vertex_alive(crate::VertId::new(p)) {
            return Err(ClothError::BadPin(p));
        }
        is_pin[p as usize] = true;
    }
    // Faces: vertex loops, fan triangles, areas.
    let mut tris: Vec<[u32; 3]> = Vec::with_capacity(mesh.num_faces() * 2);
    let mut area_v = vec![0.0f32; n];
    let mut edge_area: HashMap<(u32, u32), f32> = HashMap::with_capacity(mesh.num_edges());
    let mut shear: Vec<(u32, u32, f32)> = Vec::new();
    let key = |a: u32, b: u32| (a.min(b), a.max(b));
    let mut loop_v: Vec<u32> = Vec::new();
    for f in mesh.faces() {
        loop_v.clear();
        loop_v.extend(mesh.face_vertices(f).map(|v| v.raw()));
        let d = loop_v.len();
        let mut fa = 0.0f32;
        for k in 1..d - 1 {
            let t = [loop_v[0], loop_v[k], loop_v[k + 1]];
            let a = tri_area(x[t[0] as usize], x[t[1] as usize], x[t[2] as usize]);
            fa += a;
            for &v in &t {
                area_v[v as usize] += a / 3.0;
            }
            tris.push(t);
        }
        for k in 0..d {
            *edge_area
                .entry(key(loop_v[k], loop_v[(k + 1) % d]))
                .or_insert(0.0) += fa / d as f32;
        }
        if d == 4 {
            shear.push((loop_v[0], loop_v[2], fa / 2.0));
            shear.push((loop_v[1], loop_v[3], fa / 2.0));
        } else if d > 4 {
            for k in 2..d - 1 {
                shear.push((loop_v[0], loop_v[k], fa / (d - 3) as f32));
            }
        }
    }
    let alive: Vec<bool> = (0..n)
        .map(|i| mesh.is_vertex_alive(crate::VertId::new(i as u32)))
        .collect();
    // A vertex whose faces all have zero area still gets a mass (the
    // smallest one in the cloth), so it moves instead of acting as a
    // pin. Vertices in no face are not cloth and stay where they are.
    let mut in_face = vec![false; n];
    for t in &tris {
        for &v in t {
            in_face[v as usize] = true;
        }
    }
    let min_mass = area_v
        .iter()
        .map(|a| a * opts.density)
        .filter(|&m| m > 0.0 && m.is_finite())
        .fold(f32::INFINITY, f32::min);
    let min_mass = if min_mass.is_finite() {
        min_mass
    } else {
        opts.density
    };
    let w: Vec<f32> = (0..n)
        .map(|i| {
            let m = area_v[i] * opts.density;
            if !alive[i] || is_pin[i] || !in_face[i] {
                0.0
            } else if !(m > 0.0 && m.is_finite()) {
                1.0 / min_mass
            } else {
                1.0 / m
            }
        })
        .collect();
    let free: Vec<u32> = (0..n as u32).filter(|&i| w[i as usize] > 0.0).collect();
    let pinned_v: Vec<u32> = (0..n as u32).filter(|&i| is_pin[i as usize]).collect();

    // Stretch (mesh edges, in mesh edge order) and shear.
    let mut edges = Vec::with_capacity(mesh.num_edges());
    let mut stretch = Vec::with_capacity(mesh.num_edges() + shear.len());
    let compliance = |len: f32, area: f32, k: f32| -> f32 {
        if k <= 0.0 || area <= 0.0 {
            f32::INFINITY
        } else {
            len * len / (k * area)
        }
    };
    let h = 1.0 / (opts.fps * opts.substeps as f32);
    let inv_h2 = 1.0 / (h * h);
    let stretch_of = |a: u32, b: u32, l: f32, alpha: f32| Stretch {
        i: a,
        j: b,
        rest: l,
        inv_denom: 1.0 / (w[a as usize] + w[b as usize] + alpha * inv_h2),
        at: alpha * inv_h2,
    };
    for e in mesh.edges() {
        let (a, b) = mesh.edge_vertices(e);
        let (a, b) = (a.raw(), b.raw());
        let l = pattern[&key(a, b)]; // hatlab: from flat.rest
        edges.push((a, b, l));
        let area = edge_area.get(&key(a, b)).copied().unwrap_or(0.0);
        let ks = if opts.stretch_scale.is_empty() {
            opts.stretch
        } else {
            opts.stretch * mean_scale(&opts.stretch_scale, &[a, b])
        };
        let alpha = compliance(l, area, ks);
        // Too soft to matter (alpha / h² overflows): no constraint,
        // rather than a NaN impulse.
        if l > 0.0 && (alpha * inv_h2).is_finite() && (w[a as usize] > 0.0 || w[b as usize] > 0.0) {
            stretch.push(stretch_of(a, b, l, alpha));
        }
    }
    for &(a, b, area) in &shear {
        let l = length(sub(x[b as usize], x[a as usize]));
        let ks = if opts.stretch_scale.is_empty() {
            opts.shear
        } else {
            opts.shear * mean_scale(&opts.stretch_scale, &[a, b])
        };
        let alpha = compliance(l, area, ks);
        if l > 0.0 && (alpha * inv_h2).is_finite() && (w[a as usize] > 0.0 || w[b as usize] > 0.0) {
            stretch.push(stretch_of(a, b, l, alpha));
        }
    }

    // Bending hinges: triangle pairs sharing an edge (manifold edges only).
    let mut bend = Vec::new();
    let mut iso = Vec::new();
    if opts.bend > 0.0 {
        let mut by_edge: HashMap<(u32, u32), (u32, u32, u32)> =
            HashMap::with_capacity(tris.len() * 2);
        for (ti, t) in tris.iter().enumerate() {
            for k in 0..3 {
                let e =
                    by_edge
                        .entry(key(t[k], t[(k + 1) % 3]))
                        .or_insert((u32::MAX, u32::MAX, 0));
                if e.2 == 0 {
                    e.0 = ti as u32;
                } else {
                    e.1 = ti as u32;
                }
                e.2 += 1;
            }
        }
        let mut pairs: Vec<((u32, u32), u32, u32)> = by_edge
            .into_iter()
            .filter(|(_, e)| e.2 == 2)
            .map(|(k, e)| (k, e.0, e.1))
            .collect();
        pairs.sort_unstable();
        for ((e0, e1), t1, t2) in pairs {
            let opp = |t: u32| {
                tris[t as usize]
                    .iter()
                    .copied()
                    .find(|&v| v != e0 && v != e1)
            };
            let (Some(x1), Some(x2)) = (opp(t1), opp(t2)) else {
                continue;
            };
            let v = [x1, x2, e0, e1];
            if v.iter().all(|&i| w[i as usize] == 0.0) {
                continue;
            }
            let a1 = tri_area(x[x1 as usize], x[e0 as usize], x[e1 as usize]);
            let a2 = tri_area(x[x2 as usize], x[e0 as usize], x[e1 as usize]);
            let el = length(sub(x[e1 as usize], x[e0 as usize]));
            if a1 + a2 <= 0.0 || el <= 0.0 {
                continue;
            }
            let b = if opts.bend_scale.is_empty() {
                opts.bend
            } else {
                opts.bend * mean_scale(&opts.bend_scale, &v)
            };
            let k = 6.0 * b * el * el / (a1 + a2);
            // Too soft to matter (compliance / h² overflows): skipped,
            // like a zero bend, rather than a NaN correction.
            if !(k > 0.0 && (inv_h2 / k).is_finite()) {
                continue;
            }
            let Some((theta, _)) = dihedral(&x, v) else {
                continue;
            };
            if theta.abs() < FLAT_REST {
                let p = v.map(|i| x[i as usize]);
                let cot = |a: Vec3, b: Vec3| {
                    let s = length(cross(a, b));
                    if s > 0.0 {
                        dot(a, b) / s
                    } else {
                        0.0
                    }
                };
                let (pa, pb, p0, p1) = (p[0], p[1], p[2], p[3]);
                // Angles at the edge's ends in the triangles with x1, x2.
                let at0 = [cot(sub(p1, p0), sub(pa, p0)), cot(sub(p1, p0), sub(pb, p0))];
                let at1 = [cot(sub(p0, p1), sub(pa, p1)), cot(sub(p0, p1), sub(pb, p1))];
                let c = [
                    -(at0[0] + at1[0]),
                    -(at0[1] + at1[1]),
                    at1[0] + at1[1],
                    at0[0] + at0[1],
                ];
                let at = el * el / k * inv_h2;
                let denom = at + (0..4).map(|m| c[m] * c[m] * w[v[m] as usize]).sum::<f32>();
                if c.iter().all(|x| x.is_finite()) && denom > 0.0 && denom.is_finite() {
                    iso.push(Iso {
                        v,
                        c,
                        neg_inv_denom: -1.0 / denom,
                        at,
                    });
                    continue;
                }
            }
            bend.push(Bend {
                v,
                rest: 0., // hatlab
                alpha: 1.0 / k,
            });
        }
    }

    // Long-range attachments: rest distance from the nearest pin along
    // the mesh edges and the quad diagonals (on a grid, edges alone give
    // the Manhattan distance, up to 41% loose on a diagonal; with the
    // diagonals it is within 8%). Pins at the same distance (relative
    // 1e-4) are ties, and a vertex is attached to both: taking the lower
    // id would pull a symmetric sheet's middle towards one pin.
    let mut attach = Vec::new();
    if opts.attachments && !pinned_v.is_empty() {
        let mut links: Vec<(u32, u32, f32)> = edges.clone();
        links.extend(
            shear
                .iter()
                .map(|&(a, b, _)| (a, b, length(sub(x[b as usize], x[a as usize])))),
        );
        let mut adj_start = vec![0u32; n + 1];
        for &(a, b, _) in &links {
            adj_start[a as usize + 1] += 1;
            adj_start[b as usize + 1] += 1;
        }
        for i in 0..n {
            adj_start[i + 1] += adj_start[i];
        }
        let mut adj = vec![(0u32, 0f32); adj_start[n] as usize];
        let mut fill = adj_start.clone();
        for &(a, b, l) in &links {
            adj[fill[a as usize] as usize] = (b, l);
            fill[a as usize] += 1;
            adj[fill[b as usize] as usize] = (a, l);
            fill[b as usize] += 1;
        }
        const TIE: f32 = 1e-4;
        let mut dist = vec![f32::INFINITY; n];
        let mut src = vec![[u32::MAX; 2]; n];
        let mut done = vec![false; n];
        let mut heap = BinaryHeap::new();
        for &p in &pinned_v {
            dist[p as usize] = 0.0;
            src[p as usize] = [p, u32::MAX];
            heap.push(HeapItem(0.0, p));
        }
        while let Some(HeapItem(d, u)) = heap.pop() {
            let ui = u as usize;
            if done[ui] || d > dist[ui] {
                continue;
            }
            done[ui] = true;
            let su = src[ui];
            for &(nb, l) in &adj[adj_start[ui] as usize..adj_start[ui + 1] as usize] {
                let b = nb as usize;
                if done[b] {
                    continue;
                }
                let nd = d + l;
                if nd < dist[b] * (1.0 - TIE) {
                    dist[b] = nd;
                    src[b] = su;
                    heap.push(HeapItem(nd, nb));
                } else if nd <= dist[b] * (1.0 + TIE) {
                    // A tie: keep the two lowest pin ids of both sets.
                    let mut all = [src[b][0], src[b][1], su[0], su[1]];
                    all.sort_unstable();
                    let mut k = 0;
                    let mut out = [u32::MAX; 2];
                    for v in all {
                        if v != u32::MAX && (k == 0 || out[k - 1] != v) && k < 2 {
                            out[k] = v;
                            k += 1;
                        }
                    }
                    src[b] = out;
                    if nd < dist[b] {
                        dist[b] = nd;
                        heap.push(HeapItem(nd, nb));
                    }
                }
            }
        }
        for &i in &free {
            let i = i as usize;
            if dist[i].is_finite() {
                for &p in src[i].iter().filter(|&&p| p != u32::MAX) {
                    attach.push(Attach {
                        v: i as u32,
                        pin: p,
                        dist: dist[i] * (1.0 + opts.attachment_slack),
                    });
                }
            }
        }
    }
    Ok(arrays(&w, &edges, &stretch, &bend, &iso, &attach))
}
