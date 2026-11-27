//! W3 `transfer_weights` on synthetic garments (design §6.1 T3/T5): a
//! cylinder arm with a sleeve offset 2–20 mm (open hems, split seam,
//! non-manifold hem, flipped lining, an unmatched puff), a collar on a neck,
//! a rigid bracer, a far-away accessory. Metrics (design §6.2): poke-through
//! after LBS with u8 weights at 90° and 135°, weight differences across
//! welded seams, weight gradients on the inpainted region, edge stretch on
//! the collar. Synthetic shapes only (no body, so the clothing rule does not
//! apply); nothing is rendered or exported.
//!
//! Run with `-- --nocapture` to see the metric tables.

#[path = "support/xfer.rs"]
mod xfer;

use meshforge::weights::{
    transfer_weights, transfer_weights_detailed, transfer_weights_with, Influences4, InpaintEnergy,
    PartMode, PartRule, PartSelector, ShellMethod, ShellSelector, SkinnedMeshRef, TransferOptions,
    TriMeshRef, WeightsError,
};
use meshforge::Point3;
use xfer::*;

const R: f32 = 0.04; // arm radius (m)
const ELBOW: f32 = 0.3;
const NV: u32 = 24;

/// Capped cylinder arm along x in [0, 0.6]; joints 1 (upper arm) and 2
/// (forearm, pivot at the elbow); joint 3 is a "hair" joint near the shoulder.
fn arm() -> (Soup, Vec<Influences4>) {
    let mut s = Soup::default();
    let nu = 30;
    let idx = surface(&mut s, nu, NV, false, false, |u, v| {
        [0.6 * u, R * v.cos(), R * v.sin()]
    });
    cap(&mut s, &idx, 0, NV, [0.0, 0.0, 0.0], false);
    cap(&mut s, &idx, nu, NV, [0.6, 0.0, 0.0], true);
    let w =
        s.p.iter()
            .map(|p| {
                if p[0] < 0.1 {
                    // Shoulder region carries some weight of a hair joint.
                    two(1, 3, 0.4 * (1.0 - p[0] / 0.1))
                } else {
                    two(1, 2, smoothstep(ELBOW - 0.05, ELBOW + 0.05, p[0]))
                }
            })
            .collect();
    (s, w)
}

fn sleeve_offset(v: f32) -> f32 {
    // Tight (2 mm) on the inner elbow (+y, v = 0), loose (20 mm) outside.
    0.002 + 0.018 * (1.0 - v.cos()) * 0.5
}

fn puff(x: f32, v: f32) -> f32 {
    // A 5 cm puff over the outer elbow, beyond the match distance.
    let b = (std::f32::consts::PI * ((x - 0.24) / 0.12)).sin().max(0.0);
    if (0.24..=0.36).contains(&x) {
        0.05 * b * (-v.cos()).max(0.0)
    } else {
        0.0
    }
}

struct Sleeve {
    s: Soup,
    /// Outer layer vertex range (the part with the puff).
    outer: std::ops::Range<usize>,
}

/// Sleeve: outer layer with split seam and puff, open hems; two flaps on the
/// wrist hem ring (3 faces per hem edge: non-manifold); a flipped lining.
fn sleeve() -> Sleeve {
    let mut s = Soup::default();
    let nu = 30;
    let (x0, x1) = (0.05, 0.55);
    let idx = surface(&mut s, nu, NV, true, false, |u, v| {
        let x = x0 + (x1 - x0) * u;
        let r = R + sleeve_offset(v) + puff(x, v);
        [x, r * v.cos(), r * v.sin()]
    });
    let outer = 0..s.p.len();
    // Flaps sharing the hem ring (ring nu, columns 0..=NV).
    for (dx, dr) in [(0.012f32, 0.012f32), (-0.015, -0.004)] {
        let base = s.p.len() as u32;
        for c in 0..=NV {
            let v = 2.0 * std::f32::consts::PI * (c % NV) as f32 / NV as f32;
            // The inward fold stays at least 1 mm off the arm.
            let r = R + (sleeve_offset(v) + dr).max(0.001);
            s.p.push([x1 + dx, r * v.cos(), r * v.sin()]);
        }
        for c in 0..NV {
            let (a, b) = (idx(nu, c), idx(nu, c + 1));
            let (d, e) = (base + c, base + c + 1);
            s.tri(a, b, e, false);
            s.tri(a, e, d, false);
        }
    }
    // Lining: inside the outer layer, reversed winding (normals point in).
    let _ = surface(&mut s, nu, NV, true, true, |u, v| {
        let x = x0 + 0.01 + (x1 - x0 - 0.02) * u;
        let r = R + (sleeve_offset(v) - 0.0015).max(0.001);
        [x, r * v.cos(), r * v.sin()]
    });
    Sleeve { s, outer }
}

fn src<'a>(a: &'a Soup, w: &'a [Influences4]) -> SkinnedMeshRef<'a> {
    SkinnedMeshRef {
        mesh: TriMeshRef::new(&a.p, &a.i),
        weights: w,
    }
}

fn bend(deg: f32) -> Vec<Xf> {
    vec![
        Xf::ID,
        Xf::ID,
        Xf::rot([0.0, 0.0, 1.0], deg, [ELBOW, 0.0, 0.0]),
        Xf::ID,
    ]
}

/// (vertices inside the posed arm, max depth in mm).
fn poke_count(
    arm: &Soup,
    arm_w: &[Influences4],
    g: &Soup,
    gw: &[Influences4],
    deg: f32,
) -> (usize, f32) {
    let xf = bend(deg);
    let ap = lbs(&arm.p, arm_w, &xf);
    let gp = lbs(&g.p, gw, &xf);
    let inside = poke_through(&ap, &arm.i, &gp, None);
    (
        inside.iter().filter(|&&b| b).count(),
        max_depth(&ap, &arm.i, &gp, &inside) * 1e3,
    )
}

#[test]
fn sleeve_transfer_metrics() {
    let (a, aw) = arm();
    let sl = sleeve();
    let g = &sl.s;
    let dst = TriMeshRef::new(&g.p, &g.i);

    let (ours, stats) =
        transfer_weights_detailed(&src(&a, &aw), &dst, &TransferOptions::default()).unwrap();
    let w_ours = &ours.weights;
    assert_eq!(w_ours.len(), g.p.len());
    assert_rows_valid(w_ours, "ours");
    eprintln!("report: {:?}\nstats: {:?}", ours.report.shells, stats);
    // Outer+flaps is one shell, the lining another; both transferred.
    assert_eq!(ours.report.shells.len(), 2);
    assert!(ours
        .report
        .shells
        .iter()
        .all(|s| s.method == ShellMethod::Transfer));
    assert!(stats.shells[0].inpainted > 0, "the puff is inpainted");
    assert!(!ours.report.fallback_used);

    let w_lap = transfer_weights(
        &src(&a, &aw),
        &dst,
        &TransferOptions {
            energy: InpaintEnergy::Laplacian,
            ..Default::default()
        },
    );
    let w_noexact = transfer_weights(
        &src(&a, &aw),
        &dst,
        &TransferOptions {
            exact_distance: Some(0.0),
            ..Default::default()
        },
    );
    let w_near = nearest_vertex_copy(&a.p, &aw, &g.p);

    // Seams: split copies must be identical (exactly).
    let seam = seam_max_diff(&g.p, w_ours);
    assert_eq!(seam, 0.0, "weights differ across a welded seam");

    // Smoothness on the inpainted puff.
    let in_puff = |v: usize| {
        sl.outer.contains(&v) && {
            let p = g.p[v];
            let v_ang = p[2].atan2(p[1]);
            puff(p[0], v_ang) > 0.02
        }
    };
    let gr = |w: &[Influences4]| edge_gradient(&g.p, &g.i, w, &in_puff);

    // Poke-through after LBS (u8 weights), bind pose subtracted.
    let methods: [(&str, &[Influences4]); 4] = [
        ("nearest vertex (current)", &w_near),
        ("ours biharmonic", w_ours),
        ("ours laplacian", &w_lap),
        ("ours, no exact band", &w_noexact),
    ];
    eprintln!(
        "\n{:<26} {:>5} {:>5} {:>8} {:>5} {:>8} | {:>9} {:>9} | {:>6}",
        "sleeve", "bind", "90°", "depth mm", "135°", "depth mm", "grad max", "grad mean", "seam"
    );
    let mut pokes = Vec::new();
    for (name, w) in methods {
        let (b, _) = poke_count(&a, &aw, g, w, 0.0);
        let (p90, d90) = poke_count(&a, &aw, g, w, 90.0);
        let (p135, d135) = poke_count(&a, &aw, g, w, 135.0);
        let (p90, p135) = (p90.saturating_sub(b), p135.saturating_sub(b));
        let (gm, ga) = gr(w);
        eprintln!(
            "{:<26} {:>5} {:>5} {:>8.2} {:>5} {:>8.2} | {:>9.2} {:>9.2} | {:>6.3}",
            name,
            b,
            p90,
            d90,
            p135,
            d135,
            gm,
            ga,
            seam_max_diff(&g.p, w)
        );
        assert_eq!(b, 0, "{name}: garment inside the arm in bind pose");
        pokes.push((p90, p135, gm));
    }
    eprintln!("({} sleeve vertices)", g.p.len());
    let (near, ours_m) = (pokes[0], pokes[1]);
    assert!(
        ours_m.0 <= near.0 && ours_m.1 <= near.1,
        "ours pokes more than nearest copy"
    );
    // Biharmonic fill is smoother than the nearest-vertex jump.
    assert!(
        ours_m.2 < near.2,
        "inpainted region not smoother than nearest copy"
    );

    // Deterministic.
    let again = transfer_weights(&src(&a, &aw), &dst, &TransferOptions::default());
    assert_eq!(&again, w_ours);
}

#[test]
fn flipped_lining_needs_flip_option() {
    let (a, aw) = arm();
    let sl = sleeve();
    let g = &sl.s;
    let dst = TriMeshRef::new(&g.p, &g.i);
    let (no_flip, nf) = transfer_weights_detailed(
        &src(&a, &aw),
        &dst,
        &TransferOptions {
            allow_flipped_normals: false,
            exact_distance: Some(0.0),
            ..Default::default()
        },
    )
    .unwrap();
    let (flip, fl) = transfer_weights_detailed(
        &src(&a, &aw),
        &dst,
        &TransferOptions {
            exact_distance: Some(0.0),
            ..Default::default()
        },
    )
    .unwrap();
    assert_eq!(
        nf.shells[1].matched, 0,
        "flipped lining must not match without the option"
    );
    assert_eq!(no_flip.report.shells[1].method, ShellMethod::ClosestPoint);
    assert!(fl.shells[1].matched * 10 >= flip.report.shells[1].vertices * 9);
}

#[test]
fn exclude_joints_never_appear() {
    let (a, aw) = arm();
    let sl = sleeve();
    let dst = TriMeshRef::new(&sl.s.p, &sl.s.i);
    let with = transfer_weights(&src(&a, &aw), &dst, &TransferOptions::default());
    assert!(with
        .iter()
        .any(|r| r.0.contains(&3) && r.1[r.0.iter().position(|&j| j == 3).unwrap()] > 0.0));
    let w = transfer_weights(
        &src(&a, &aw),
        &dst,
        &TransferOptions {
            exclude_joints: vec![3],
            ..Default::default()
        },
    );
    assert_rows_valid(&w, "exclude");
    for r in &w {
        for k in 0..4 {
            assert!(!(r.0[k] == 3 && r.1[k] > 0.0), "excluded joint got weight");
        }
    }
}

/// Body: torso (vertical capped cylinder, r 0.15, y in [-0.4, 0]) and neck
/// (r 0.06, y in [-0.02, 0.15]). Joints: 1 spine, 2 neck (pivot y = 0),
/// 3 head (pivot y = 0.12).
fn neck_body() -> (Soup, Vec<Influences4>) {
    let mut s = Soup::default();
    let nu = 12;
    let t = surface(&mut s, nu, NV, false, true, |u, v| {
        [0.15 * v.cos(), -0.4 + 0.4 * u, 0.15 * v.sin()]
    });
    cap(&mut s, &t, 0, NV, [0.0, -0.4, 0.0], true);
    cap(&mut s, &t, nu, NV, [0.0, 0.0, 0.0], false);
    let torso_n = s.p.len();
    let nk = surface(&mut s, 10, NV, false, true, |u, v| {
        [0.06 * v.cos(), -0.02 + 0.17 * u, 0.06 * v.sin()]
    });
    cap(&mut s, &nk, 0, NV, [0.0, -0.02, 0.0], true);
    cap(&mut s, &nk, 10, NV, [0.0, 0.15, 0.0], false);
    let w =
        s.p.iter()
            .enumerate()
            .map(|(i, p)| {
                if i < torso_n {
                    // Torso and shoulders: spine only.
                    ([1, 0, 0, 0], [1.0, 0.0, 0.0, 0.0])
                } else if p[1] < 0.08 {
                    two(1, 2, smoothstep(-0.02, 0.04, p[1]))
                } else {
                    two(2, 3, smoothstep(0.10, 0.14, p[1]))
                }
            })
            .collect();
    (s, w)
}

/// A collar rolled out from the neck over the shoulders, split seam.
fn collar() -> Soup {
    let mut s = Soup::default();
    let _ = surface(&mut s, 12, 32, true, true, |u, v| {
        let r = 0.066 + 0.10 * u;
        let y = 0.06 - 0.066 * u.sqrt();
        [r * v.cos(), y, r * v.sin()]
    });
    s
}

#[test]
fn collar_does_not_tear() {
    let (b, bw) = neck_body();
    let c = collar();
    let dst = TriMeshRef::new(&c.p, &c.i);
    let (out, st) =
        transfer_weights_detailed(&src(&b, &bw), &dst, &TransferOptions::default()).unwrap();
    let ours = &out.weights;
    assert_rows_valid(ours, "collar");
    assert_eq!(seam_max_diff(&c.p, ours), 0.0);
    let near = nearest_vertex_copy(&b.p, &bw, &c.p);
    let xf = vec![
        Xf::ID,
        Xf::ID,
        Xf::rot([1.0, 0.0, 0.0], 40.0, [0.0, 0.0, 0.0]),
        Xf::rot([1.0, 0.0, 0.0], 40.0, [0.0, 0.0, 0.0]),
    ];
    let all = |_: usize| true;
    eprintln!(
        "\n{:<26} {:>9} {:>9} {:>12}",
        "collar", "grad max", "grad mean", "stretch 40°"
    );
    let mut res = Vec::new();
    for (name, w) in [("nearest vertex (current)", &near), ("ours", ours)] {
        let (gm, ga) = edge_gradient(&c.p, &c.i, w, &all);
        let st = max_edge_stretch(&c.p, &lbs(&c.p, w, &xf), &c.i);
        eprintln!("{:<26} {:>9.2} {:>9.2} {:>12.3}", name, gm, ga, st);
        res.push((gm, st));
    }
    eprintln!("report: {:?} {:?}", out.report.shells, st.shells);
    assert!(
        res[1].0 <= res[0].0 * 1.0001,
        "collar weights jump more than nearest copy"
    );
    assert!(
        res[1].1 <= res[0].1 + 1e-4,
        "collar stretches more than nearest copy"
    );
}

#[test]
fn bracer_rigid_modes_and_far_accessory() {
    let (a, aw) = arm();
    let mut g = Soup::default();
    // Bracer: two layers around the forearm (two shells).
    let _ = surface(&mut g, 4, NV, true, false, |u, v| {
        let r = R + 0.010;
        [0.42 + 0.08 * u, r * v.cos(), r * v.sin()]
    });
    let _ = surface(&mut g, 4, NV, true, true, |u, v| {
        let r = R + 0.006;
        [0.42 + 0.08 * u, r * v.cos(), r * v.sin()]
    });
    let bracer_n = g.p.len();
    // A far-away accessory (UV sphere with pole duplicates: degenerate triangles).
    let _ = surface(&mut g, 6, 8, true, false, |u, v| {
        let th = std::f32::consts::PI * u;
        [
            2.0 + 0.03 * th.sin() * v.cos(),
            0.03 * th.cos(),
            0.03 * th.sin() * v.sin(),
        ]
    });
    let dst = TriMeshRef::new(&g.p, &g.i);

    let plain = transfer_weights_with(&src(&a, &aw), &dst, &TransferOptions::default()).unwrap();
    assert_rows_valid(&plain.weights, "plain");
    assert!(plain.report.fallback_used);
    assert_eq!(plain.report.shells.len(), 3);
    assert_eq!(plain.report.shells[2].method, ShellMethod::ClosestPoint);
    assert!(plain.report.unattached_vertices > 0);
    // The accessory copies the nearest arm end: the forearm.
    assert!(plain.weights[bracer_n..].iter().all(|r| r.0[0] == 2));

    let rigid_to = transfer_weights_with(
        &src(&a, &aw),
        &dst,
        &TransferOptions {
            parts: vec![PartRule {
                select: PartSelector::VertexRange(0..bracer_n as u32),
                mode: PartMode::RigidTo(2),
            }],
            ..Default::default()
        },
    )
    .unwrap();
    assert!(rigid_to.weights[..bracer_n]
        .iter()
        .all(|r| *r == ([2, 0, 0, 0], [1.0, 0.0, 0.0, 0.0])));
    assert_eq!(rigid_to.report.shells[0].method, ShellMethod::Rigid);
    assert_eq!(rigid_to.report.shells[1].method, ShellMethod::Rigid);

    let rigid = transfer_weights(
        &src(&a, &aw),
        &dst,
        &TransferOptions {
            rigid_shells: vec![
                ShellSelector::Index(0),
                ShellSelector::ContainsVertex(bracer_n as u32 - 1),
            ],
            ..Default::default()
        },
    );
    let first = rigid[0];
    assert!(rigid[..bracer_n / 2].iter().all(|r| *r == first));

    let blend = transfer_weights(
        &src(&a, &aw),
        &dst,
        &TransferOptions {
            parts: vec![PartRule {
                select: PartSelector::All,
                mode: PartMode::BlendTo {
                    joint: 1,
                    amount: 0.5,
                },
            }],
            ..Default::default()
        },
    );
    assert!(blend.iter().all(|r| r.0.contains(&1)));

    let capped = transfer_weights(
        &src(&a, &aw),
        &dst,
        &TransferOptions {
            parts: vec![PartRule {
                select: PartSelector::All,
                mode: PartMode::CapJoints {
                    joints: vec![2],
                    max_share: 0.3,
                    fallback: 1,
                    smoothing_iters: 5,
                },
            }],
            ..Default::default()
        },
    );
    assert_rows_valid(&capped, "capped");
    for r in &capped {
        let s: f32 = (0..4).filter(|&k| r.0[k] == 2).map(|k| r.1[k]).sum();
        assert!(s <= 0.3 + 1e-5, "capped share {s}");
    }
}

#[test]
fn eight_influences_and_quantise() {
    let (a, aw) = arm();
    let sl = sleeve();
    let dst = TriMeshRef::new(&sl.s.p, &sl.s.i);
    let o = transfer_weights_with(
        &src(&a, &aw),
        &dst,
        &TransferOptions {
            max_influences: 8,
            ..Default::default()
        },
    )
    .unwrap();
    let w8 = o.weights8.as_ref().expect("8-wide output");
    assert_eq!(w8.len(), sl.s.p.len());
    for r in w8 {
        assert!((r.1.iter().sum::<f32>() - 1.0).abs() < 1e-5);
    }
    for r in &o.weights {
        let q = meshforge::weights::quantize_u8_255(&r.1);
        assert_eq!(q.iter().map(|&x| x as u32).sum::<u32>(), 255);
    }
}

#[test]
fn robustness_never_panics() {
    let (a, aw) = arm();
    // Bad index.
    let p: Vec<Point3> = vec![[0.0; 3], [1.0, 0.0, 0.0], [0.0, 1.0, 0.0]];
    let bad = [0u32, 1, 7];
    let r = transfer_weights_with(
        &src(&a, &aw),
        &TriMeshRef::new(&p, &bad),
        &TransferOptions::default(),
    );
    assert!(matches!(r, Err(WeightsError::IndexOutOfRange { .. })));
    assert_eq!(
        transfer_weights(
            &src(&a, &aw),
            &TriMeshRef::new(&p, &bad),
            &TransferOptions::default()
        )
        .len(),
        3
    );
    // Weight count mismatch.
    let r = transfer_weights_with(
        &SkinnedMeshRef {
            mesh: TriMeshRef::new(&a.p, &a.i),
            weights: &aw[1..],
        },
        &TriMeshRef::new(&p, &[0, 1, 2]),
        &TransferOptions::default(),
    );
    assert!(matches!(r, Err(WeightsError::WeightCount { .. })));
    // NaN position in dst.
    let pn: Vec<Point3> = vec![[f32::NAN, 0.0, 0.0], [1.0, 0.0, 0.0], [0.0, 1.0, 0.0]];
    let w = transfer_weights(
        &src(&a, &aw),
        &TriMeshRef::new(&pn, &[0, 1, 2]),
        &TransferOptions::default(),
    );
    assert_eq!(w.len(), 3);
    // Empty destination.
    let e = transfer_weights_with(
        &src(&a, &aw),
        &TriMeshRef::new(&[], &[]),
        &TransferOptions::default(),
    )
    .unwrap();
    assert!(e.weights.is_empty());
    // Unreferenced vertices, degenerate and duplicate triangles, a 3-face edge.
    let mut q: Vec<Point3> = vec![
        [0.1, 0.05, 0.0],
        [0.2, 0.05, 0.0],
        [0.15, 0.05, 0.01],
        [0.15, 0.05, -0.01],
        [0.15, 0.06, 0.0],
        [5.0, 5.0, 5.0], // unreferenced, far
    ];
    q.push(q[0]); // seam duplicate of 0
    let idx = [0u32, 1, 2, 0, 1, 3, 1, 0, 4, 0, 0, 1, 0, 1, 2, 6, 1, 2];
    let w = transfer_weights_with(
        &src(&a, &aw),
        &TriMeshRef::new(&q, &idx),
        &TransferOptions::default(),
    )
    .unwrap();
    assert_rows_valid(&w.weights, "degenerate");
    assert_eq!(w.weights[0], w.weights[6]);
    // Source without triangles: nearest source vertex.
    let w = transfer_weights_with(
        &SkinnedMeshRef {
            mesh: TriMeshRef::new(&a.p, &[]),
            weights: &aw,
        },
        &TriMeshRef::new(&q, &idx),
        &TransferOptions::default(),
    )
    .unwrap();
    assert_rows_valid(&w.weights, "no source triangles");
    // Empty source.
    let r = transfer_weights_with(
        &SkinnedMeshRef {
            mesh: TriMeshRef::new(&[], &[]),
            weights: &[],
        },
        &TriMeshRef::new(&q, &idx),
        &TransferOptions::default(),
    );
    let r = r.unwrap();
    assert!(r.report.fallback_used);
    assert!(r.weights.iter().all(|x| x.1[0] == 1.0));
}
