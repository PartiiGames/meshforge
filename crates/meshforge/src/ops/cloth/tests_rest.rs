//! Tests of a rest separate from the start shape (`ClothSim::with_rest`).
use super::*;
use crate::ops::garment::{sew_panels, Finish, Panel, PanelEdge, Seam, Seg, Sewn};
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

/// A rectangle panel `w` x `h` (counter-clockwise: bottom, right, top, left).
fn rect(name: &str, w: f64, h: f64) -> Panel {
    let e = |n: &str, a: [f64; 2], b: [f64; 2]| PanelEdge {
        name: n.into(),
        segs: vec![Seg::Line(a, b)],
        finish: Finish::Seam,
    };
    Panel {
        name: name.into(),
        edges: vec![
            e("bottom", [0.0, 0.0], [w, 0.0]),
            e("right", [w, 0.0], [w, h]),
            e("top", [w, h], [0.0, h]),
            e("left", [0.0, h], [0.0, 0.0]),
        ],
    }
}

/// Two panels sewn side by side (A's right edge to B's left edge), `hb`
/// B's height (A's is 0.2), laid flat in the XY plane facing +Z (A left of
/// x = 0, B right of it), then bent by `bend(x, y) -> z`.
pub(super) fn book(hb: f64, bend: impl Fn(f32, f32) -> f32) -> (Sewn, Mesh) {
    let s = sew_panels(&[rect("a", 0.2, 0.2), rect("b", 0.2, hb)], &[Seam { a: (0, 1), b: (1, 3) }], 0.02).unwrap();
    let mut pos = vec![[0.0f32; 3]; s.vertex_count];
    for (v, &(p, i)) in s.home.iter().enumerate() {
        let q = s.panel_points[p as usize][i as usize];
        let x = if p == 0 { q[0] - 0.2 } else { q[0] } as f32;
        let y = q[1] as f32;
        pos[v] = [x, y, bend(x, y)];
    }
    let idx: Vec<u32> = s.triangles.iter().flatten().copied().collect();
    let m = Mesh::from_triangles(&pos, &idx).unwrap();
    assert_eq!(m.vertex_slots(), s.vertex_count);
    (s, m)
}

fn sheet(n: u32, size: f32) -> Mesh {
    let w = n + 1;
    let mut p = Vec::new();
    for j in 0..=n {
        for i in 0..=n {
            let (u, v) = (i as f32 / n as f32, j as f32 / n as f32);
            p.push([size * (u - 0.5), 1.0 + 0.03 * (7.0 * u).sin(), size * (v - 0.5)]);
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

#[test]
fn default_rest_and_rest_equal_to_start_are_new_bit_for_bit() {
    let m = sheet(16, 0.6);
    let opts = ClothOptions { bend: 1e-4, ..Default::default() };
    let run = |mut s: ClothSim| {
        for _ in 0..20 {
            s.step_frame(&[]).unwrap();
        }
        hash(s.positions())
    };
    let pins = [0, 16];
    let want = run(ClothSim::new(&m, &pins, &opts).unwrap());
    assert_eq!(run(ClothSim::with_rest(&m, &ClothRest::default(), &pins, &opts).unwrap()), want);
    let same = ClothRest::from_positions(m.positions().to_vec());
    assert_eq!(run(ClothSim::with_rest(&m, &same, &pins, &opts).unwrap()), want);
    let shape = ClothRest::default().with_bend(RestBend::Shape(m.positions().to_vec())).with_shape(m.positions().to_vec());
    assert_eq!(run(ClothSim::with_rest(&m, &shape, &pins, &opts).unwrap()), want);
    // A different rest changes the run.
    let flat = ClothRest::default().with_bend(RestBend::Flat);
    assert_ne!(run(ClothSim::with_rest(&m, &flat, &pins, &opts).unwrap()), want);
}

/// Expected rest length of every edge from the pattern, in f64: its length
/// in its panel, a seam edge's by `rule` (sides by panel number).
fn pattern_lengths(s: &Sewn, rule: SeamLength) -> HashMap<(u32, u32), f64> {
    let mut sides: HashMap<(u32, u32), Vec<(u16, f64)>> = HashMap::new();
    for (p, (pts, tris)) in s.panel_points.iter().zip(&s.panel_triangles).enumerate() {
        let pv = &s.panel_vertex[p];
        for t in tris {
            for k in 0..3 {
                let (a, b) = (t[k] as usize, t[(k + 1) % 3] as usize);
                let l = ((pts[b][0] - pts[a][0]).powi(2) + (pts[b][1] - pts[a][1]).powi(2)).sqrt();
                let (va, vb) = (pv[a], pv[b]);
                let e = sides.entry((va.min(vb), va.max(vb))).or_default();
                if !e.iter().any(|x| x.0 == p as u16) {
                    e.push((p as u16, l));
                }
            }
        }
    }
    sides
        .into_iter()
        .map(|(k, mut v)| {
            v.sort_by_key(|a| a.0);
            let l = match (v.len(), rule) {
                (1, _) => v[0].1,
                (_, SeamLength::First) => v[0].1,
                (_, SeamLength::Second) => v[1].1,
                _ => 0.5 * (v[0].1 + v[1].1),
            };
            (k, l)
        })
        .collect()
}

#[test]
fn pattern_rest_lengths_are_the_pattern_lengths() {
    // B is 10 % taller than A: the seam is eased, so its two sides differ.
    let (s, m) = book(0.22, |x, y| 0.3 * x * x + 0.1 * y * x.abs());
    for rule in [SeamLength::Mean, SeamLength::First, SeamLength::Second] {
        let rest = ClothRest::from_panels(RestPanels::from_sewn(&s).with_seam_length(rule));
        let sim = ClothSim::with_rest(&m, &rest, &[], &ClothOptions::default()).unwrap();
        let want = pattern_lengths(&s, rule);
        assert_eq!(sim.edges.len(), want.len());
        let mut seams = 0;
        for &(a, b, l) in &sim.edges {
            let w = want[&(a.min(b), a.max(b))];
            // Rounded once from f64.
            assert_eq!(l, w as f32, "edge {a}-{b}: {l} vs pattern {w}");
        }
        // The seam's sides really differ (0.2 vs 0.22 over the same count).
        let sides = pattern_lengths(&s, SeamLength::First);
        let other = pattern_lengths(&s, SeamLength::Second);
        for (k, l) in &sides {
            if (l - other[k]).abs() > 1e-9 {
                seams += 1;
                assert!((other[k] / l - 1.1).abs() < 1e-6, "{k:?}: {l} vs {}", other[k]);
            }
        }
        assert!(seams >= 10, "{seams} seam edges");
    }
}

#[test]
fn flat_rest_takes_the_isometric_model_everywhere() {
    // Placed curved: without a rest most hinges are dihedral.
    let (s, m) = book(0.2, |x, _| 0.8 * x * x);
    let opts = ClothOptions::default();
    let start = ClothSim::new(&m, &[], &opts).unwrap();
    assert!(start.bend.items.len() > start.iso.items.len(), "start: {} dihedral, {} iso", start.bend.items.len(), start.iso.items.len());
    let flat = ClothSim::with_rest(&m, &ClothRest::from_panels(RestPanels::from_sewn(&s)), &[], &opts).unwrap();
    assert_eq!(flat.bend.items.len(), 0);
    assert_eq!(flat.iso.items.len(), start.bend.items.len() + start.iso.items.len());
    // A seam angle: the seam's hinges (one per seam edge) take the dihedral
    // model at that angle, the rest stay flat.
    let seam_edges = s.edge_points[0][1].len() - 1;
    let r = ClothRest::from_panels(RestPanels::from_sewn(&s)).with_seam_bend(0.5);
    let sim = ClothSim::with_rest(&m, &r, &[], &opts).unwrap();
    assert_eq!(sim.bend.items.len(), seam_edges);
    assert!(sim.bend.items.iter().all(|b| b.rest.abs() == 0.5));
    // Panel ids from corner continuity (UV islands) give the same split.
    let mut p = RestPanels::from_sewn(&s);
    p.panel.clear();
    let sim2 = ClothSim::with_rest(&m, &ClothRest::from_panels(p).with_seam_bend(0.5), &[], &opts).unwrap();
    assert_eq!(sim2.bend.items.len(), seam_edges);
    assert_eq!(hash(sim2.positions()), hash(sim.positions()));
}

/// Mean unit normal of the triangles of panel `p`.
fn panel_normal(s: &Sewn, x: &[Point3], p: u16) -> Vec3 {
    let mut n = [0.0f32; 3];
    for (t, &tp) in s.triangles.iter().zip(&s.triangle_panel) {
        if tp == p {
            let c = cross(sub(x[t[1] as usize], x[t[0] as usize]), sub(x[t[2] as usize], x[t[0] as usize]));
            n = add(n, c);
        }
    }
    scale(n, 1.0 / length(n))
}

#[test]
fn seam_rest_angle_is_honoured_and_convex_positive() {
    let (s, m) = book(0.2, |_, _| 0.0);
    let opts = ClothOptions {
        gravity: [0.0; 3],
        bend: 2e-3,
        ..Default::default()
    };
    for deg in [60.0f32, -60.0, 0.0] {
        let r = ClothRest::from_panels(RestPanels::from_sewn(&s)).with_seam_bend(deg.to_radians());
        let mut sim = ClothSim::with_rest(&m, &r, &[], &opts).unwrap();
        for _ in 0..96 {
            sim.step_frame(&[]).unwrap();
        }
        let x = sim.positions();
        let (na, nb) = (panel_normal(&s, x, 0), panel_normal(&s, x, 1));
        let angle = dot(na, nb).clamp(-1.0, 1.0).acos().to_degrees();
        assert!((angle - deg.abs()).abs() < 0.08 * deg.abs() + 1.0, "{deg}: normals {angle:.2} deg apart");
        // Convex towards the normals (+Z at the start): the seam is the
        // ridge, in front of the panels' far edges.
        let seam_z: f32 = s.edge_points[0][1].iter().map(|&i| x[s.panel_vertex[0][i as usize] as usize][2]).sum::<f32>()
            / s.edge_points[0][1].len() as f32;
        let far_z: f32 = s.edge_points[0][3].iter().map(|&i| x[s.panel_vertex[0][i as usize] as usize][2]).sum::<f32>()
            / s.edge_points[0][3].len() as f32;
        if deg > 0.0 {
            assert!(seam_z > far_z + 0.05, "{deg}: seam z {seam_z} vs far edge {far_z}");
        } else if deg < 0.0 {
            assert!(seam_z < far_z - 0.05, "{deg}: seam z {seam_z} vs far edge {far_z}");
        }
    }
}

#[test]
fn given_hinge_angles_and_flat_rest_flatten_a_curved_start() {
    let (s, m) = book(0.2, |x, _| 1.5 * x * x);
    let opts = ClothOptions { gravity: [0.0; 3], bend: 1e-3, ..Default::default() };
    // The angle between the two panels' mean normals (degrees).
    let sag = |sim: &ClothSim| {
        let x = sim.positions();
        dot(panel_normal(&s, x, 0), panel_normal(&s, x, 1)).clamp(-1.0, 1.0).acos().to_degrees()
    };
    let run = |r: Option<ClothRest>| {
        let mut sim = match r {
            Some(r) => ClothSim::with_rest(&m, &r, &[], &opts).unwrap(),
            None => ClothSim::new(&m, &[], &opts).unwrap(),
        };
        let before = sag(&sim);
        for _ in 0..96 {
            sim.step_frame(&[]).unwrap();
        }
        (before, sag(&sim))
    };
    let (b0, kept) = run(None);
    assert!(b0 > 25.0 && (kept - b0).abs() < 0.1 * b0, "start rest keeps its curve: {b0} -> {kept}");
    let (_, flat) = run(Some(ClothRest::from_panels(RestPanels::from_sewn(&s))));
    assert!(flat < 0.1 * b0, "flat rest flattens: {b0} -> {flat}");
    // Hinges named with no angle are flat too: an empty list is Flat.
    let (_, h) = run(Some(ClothRest::from_panels(RestPanels::from_sewn(&s)).with_bend(RestBend::Hinges(Vec::new()))));
    assert!(h < 0.1 * b0, "{h}");
}

#[test]
fn a_rest_that_does_not_fit_is_refused() {
    let (s, m) = book(0.2, |_, _| 0.0);
    let opts = ClothOptions::default();
    let refused = |r: ClothRest, needle: &str| {
        // ClothRest::validate gives the same refusal without a build.
        let early = r.validate(&m).expect_err("validate refuses it too").to_string();
        match ClothSim::with_rest(&m, &r, &[], &opts) {
            Err(e @ ClothError::BadOption(k, _)) if k.starts_with("rest.") => {
                let why = e.to_string();
                assert!(why.contains(needle), "{why:?} lacks {needle:?}");
                assert_eq!(early, why);
            }
            other => panic!("expected a rest refusal with {needle:?}, got {:?}", other.map(|_| ())),
        }
    };
    let n = m.vertex_slots();
    refused(ClothRest::from_positions(vec![[0.0; 3]; n - 1]), "vertex slots");
    let mut bad = m.positions().to_vec();
    bad[3][1] = f32::NAN;
    refused(ClothRest::from_positions(bad), "non-finite");
    let mut p = RestPanels::from_sewn(&s);
    p.triangles.pop();
    p.corners.pop();
    p.panel.pop();
    refused(ClothRest::from_panels(p), "triangles");
    let mut p = RestPanels::from_sewn(&s);
    p.triangles[0] = [0, 1, n as u32 + 5];
    refused(ClothRest::from_panels(p), "not a live vertex");
    let mut p = RestPanels::from_sewn(&s);
    p.triangles.swap(0, 1);
    p.triangles[0].swap(0, 1); // still a set of the mesh's triangles: fine
    let r = ClothRest::from_panels(p);
    assert!(r.validate(&m).is_ok());
    assert!(ClothSim::with_rest(&m, &r, &[], &opts).is_ok());
    let mut p = RestPanels::from_sewn(&s);
    let t = p.triangles[0];
    p.triangles[0] = [t[0], t[1], (t[2] + 7) % n as u32];
    refused(ClothRest::from_panels(p), "not a pattern triangle");
    // Quads have no pattern triangles.
    let q = sheet(4, 0.5);
    let tris: Vec<[u32; 3]> = vec![[0, 1, 6]; q.num_faces()];
    let r = ClothRest::from_panels(RestPanels::new(tris, vec![[[0.0; 2]; 3]; q.num_faces()], Vec::new()));
    match ClothSim::with_rest(&q, &r, &[], &opts) {
        Err(ClothError::BadOption(k, why)) if k.starts_with("rest.") => assert!(why.contains("corners") || why.contains("repeats"), "{why}"),
        other => panic!("{:?}", other.map(|_| ())),
    }
    refused(ClothRest::default().with_seam_bend(0.3), "seam_bend needs a pattern");
    refused(ClothRest::default().with_bend(RestBend::Rest), "RestMetric::Positions");
    refused(ClothRest::from_panels(RestPanels::from_sewn(&s)).with_seam_bend(4.0), "[-pi, pi]");
    refused(ClothRest::default().with_bend(RestBend::Hinges(vec![([0, n as u32], 0.1)])), "hinge");
    refused(ClothRest::default().with_shape(vec![[0.0; 3]; 3]), "shape-matching shape");
    let mut far = m.positions().to_vec();
    far[2][0] = 2.0 * crate::MAX_COORDINATE;
    refused(ClothRest::from_positions(far.clone()), "beyond");
    refused(ClothRest::default().with_shape(far), "beyond");
    // Hinges: mesh edges only, each once.
    let f0: Vec<u32> = m.face_vertices(m.faces().next().unwrap()).map(|v| v.raw()).collect();
    let far_v = (0..n as u32).find(|&v| !m.faces().any(|f| {
        let fv: Vec<u32> = m.face_vertices(f).map(|v| v.raw()).collect();
        fv.contains(&v) && fv.contains(&f0[0])
    })).unwrap();
    refused(ClothRest::default().with_bend(RestBend::Hinges(vec![([f0[0], far_v], 0.1)])), "not an edge of the mesh");
    refused(
        ClothRest::default().with_bend(RestBend::Hinges(vec![([f0[0], f0[1]], 0.1), ([f0[1], f0[0]], 0.2)])),
        "given twice",
    );
    assert!(ClothSim::with_rest(&m, &ClothRest::default().with_bend(RestBend::Hinges(vec![([f0[0], f0[1]], 0.1)])), &[], &opts).is_ok());
    // The field at fault is named.
    let field = |r: ClothRest| match ClothSim::with_rest(&m, &r, &[], &opts) {
        Err(ClothError::BadOption(k, _)) => k,
        other => panic!("{:?}", other.map(|_| ())),
    };
    assert_eq!(field(ClothRest::from_positions(vec![[0.0; 3]; 2])), "rest.metric");
    assert_eq!(field(ClothRest::default().with_bend(RestBend::Shape(vec![[0.0; 3]; 2]))), "rest.bend");
    assert_eq!(field(ClothRest::from_panels(RestPanels::from_sewn(&s)).with_seam_bend(4.0)), "rest.seam_bend");
    assert_eq!(field(ClothRest::default().with_shape(vec![[0.0; 3]; 2])), "rest.shape");
}

/// One panel sewn to itself (right edge to left edge, as a sleeve's
/// underarm): a tube. The right edge is 10 % longer, so the seam is eased.
#[test]
fn a_panel_sewn_to_itself_has_a_seam() {
    let e = |n: &str, a: [f64; 2], b: [f64; 2]| PanelEdge {
        name: n.into(),
        segs: vec![Seg::Line(a, b)],
        finish: Finish::Seam,
    };
    let (w, hl, hr) = (0.3, 0.2, 0.22);
    let panel = Panel {
        name: "tube".into(),
        edges: vec![
            e("bottom", [0.0, 0.0], [w, 0.0]),
            e("right", [w, 0.0], [w, hr]),
            e("top", [w, hr], [0.0, hl]),
            e("left", [0.0, hl], [0.0, 0.0]),
        ],
    };
    let s = sew_panels(&[panel], &[Seam { a: (0, 1), b: (0, 3) }], 0.02).unwrap();
    // Rolled into a cylinder around +Y.
    let r = w / std::f64::consts::TAU;
    let mut pos = vec![[0.0f32; 3]; s.vertex_count];
    for (v, &(p, i)) in s.home.iter().enumerate() {
        let q = s.panel_points[p as usize][i as usize];
        let a = q[0] / w * std::f64::consts::TAU;
        pos[v] = [(r * a.cos()) as f32, q[1] as f32, (r * a.sin()) as f32];
    }
    let idx: Vec<u32> = s.triangles.iter().flatten().copied().collect();
    let m = Mesh::from_triangles(&pos, &idx).unwrap();
    let opts = ClothOptions::default();
    // The seam's vertices: welded from the right and left edges.
    let pv = &s.panel_vertex[0];
    let right: Vec<u32> = s.edge_points[0][1].iter().map(|&i| pv[i as usize]).collect();
    let left: Vec<u32> = s.edge_points[0][3].iter().map(|&i| pv[i as usize]).collect();
    let seam_edges = right.len() - 1;
    let on_seam = |a: u32, b: u32| right.contains(&a) && right.contains(&b) && left.contains(&a) && left.contains(&b);
    assert!(seam_edges >= 8, "{seam_edges} seam edges");
    for (rule, want) in [(SeamLength::Mean, 0.5 * (hl + hr)), (SeamLength::First, hl), (SeamLength::Second, hr)] {
        let rest = ClothRest::from_panels(RestPanels::from_sewn(&s).with_seam_length(rule));
        let sim = ClothSim::with_rest(&m, &rest, &[], &opts).unwrap();
        let total: f64 = sim.edges.iter().filter(|e| on_seam(e.0, e.1)).map(|e| e.2 as f64).sum();
        let n = sim.edges.iter().filter(|e| on_seam(e.0, e.1)).count();
        assert_eq!(n, seam_edges);
        // First: the side nearer u = 0 (the left edge, 0.2); Second: the
        // right edge (0.22). One whole side, never a mix.
        assert!((total - want).abs() < 1e-5, "{rule:?}: seam {total} vs {want}");
    }
    let first = |rule| {
        let rest = ClothRest::from_panels(RestPanels::from_sewn(&s).with_seam_length(rule));
        let sim = ClothSim::with_rest(&m, &rest, &[], &opts).unwrap();
        sim.edges.iter().filter(|e| on_seam(e.0, e.1)).map(|e| e.2 as f64).sum::<f64>()
    };
    assert!((first(SeamLength::First) - first(SeamLength::Second)).abs() > 0.01);
    // A seam angle reaches the self-seam's hinges, by panel ids or islands.
    for clear in [false, true] {
        let mut p = RestPanels::from_sewn(&s);
        if clear {
            p.panel.clear();
        }
        let sim = ClothSim::with_rest(&m, &ClothRest::from_panels(p).with_seam_bend(0.5), &[], &opts).unwrap();
        assert_eq!(sim.bend.items.len(), seam_edges, "islands: {clear}");
        assert!(sim.bend.items.iter().all(|b| b.rest.abs() == 0.5));
    }
}

#[test]
fn pattern_rest_is_deterministic() {
    let (s, m) = book(0.21, |x, y| 0.2 * x * y);
    let opts = ClothOptions::default();
    let r = ClothRest::from_panels(RestPanels::from_sewn(&s)).with_seam_bend(0.2);
    let run = || {
        let mut sim = ClothSim::with_rest(&m, &r, &[0], &opts).unwrap();
        for _ in 0..12 {
            sim.step_frame(&[]).unwrap();
        }
        hash(sim.positions())
    };
    assert_eq!(run(), run());
}

/// The bending model by the start: a hinge bent at the start but flat at
/// rest keeps the dihedral model (bending towards flat); by the target it
/// turns isometric. The colour batches differ; each choice is
/// deterministic.
#[test]
fn bend_model_by_the_start_keeps_bent_hinges_dihedral() {
    let (s, m) = book(0.2, |x, _| 0.8 * x * x);
    let opts = ClothOptions::default();
    let start = ClothSim::new(&m, &[], &opts).unwrap();
    assert!(!start.bend.items.is_empty() && !start.iso.items.is_empty());
    let flat = ClothRest::from_panels(RestPanels::from_sewn(&s));
    let target = ClothSim::with_rest(&m, &flat, &[], &opts).unwrap();
    let by_start = ClothSim::with_rest(&m, &flat.clone().with_bend_model(BendModel::Start), &[], &opts).unwrap();
    // Target (the default): every hinge isometric.
    assert_eq!(target.bend.items.len(), 0);
    // Start: the hinges bent at the start stay dihedral, now resting flat;
    // those flat at the start stay isometric.
    assert_eq!(by_start.bend.items.len(), start.bend.items.len());
    assert_eq!(by_start.iso.items.len(), start.iso.items.len());
    assert!(by_start.bend.items.iter().all(|b| b.rest == 0.0));
    // The choices batch differently; each colour batch is independent: no two of its
    // hinges share a vertex (so a batch's projections never race).
    for sim in [&target, &by_start] {
        // (The overflow range past MAX_COLORS is solved one by one.)
        let check = |ranges: &[(usize, usize)], serial: usize, v: &dyn Fn(usize) -> [u32; 4]| {
            for &(a, b) in ranges.iter().filter(|r| r.0 < serial) {
                let mut seen = std::collections::HashSet::new();
                for i in a..b {
                    for x in v(i).into_iter().filter(|&x| x != u32::MAX) {
                        assert!(seen.insert(x), "vertex {x} twice in batch {a}..{b}");
                    }
                }
            }
        };
        check(&sim.bend.ranges, sim.bend.serial_from, &|i| sim.bend.items[i].v);
        check(&sim.iso.ranges, sim.iso.serial_from, &|i| sim.iso.items[i].v);
        let total: usize = sim.bend.ranges.iter().chain(&sim.iso.ranges).map(|r| r.1 - r.0).sum();
        assert_eq!(total, sim.bend.items.len() + sim.iso.items.len());
    }
    // A given shape decides instead of the start: a flat one makes them
    // all isometric again.
    let flat_shape: Vec<Point3> = m.positions().iter().map(|p| [p[0], p[1], 0.0]).collect();
    let shaped = ClothSim::with_rest(&m, &flat.clone().with_bend_model(BendModel::Start).with_shape(flat_shape), &[], &opts).unwrap();
    assert_eq!(shaped.bend.items.len(), 0);
    // Deterministic, and the two choices settle differently.
    let run = |r: &ClothRest| {
        let mut sim = ClothSim::with_rest(&m, r, &[0, 1], &opts).unwrap();
        for _ in 0..6 {
            sim.step_frame(&[]).unwrap();
        }
        hash(sim.positions())
    };
    let st = flat.clone().with_bend_model(BendModel::Start);
    assert_eq!(run(&st), run(&st));
    assert_eq!(run(&flat), run(&flat));
    assert_ne!(run(&st), run(&flat));
}
