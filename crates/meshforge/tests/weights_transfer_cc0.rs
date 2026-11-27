//! W3 `transfer_weights` on the CC0 MakeHuman body (testdata/cc0/makehuman):
//! garments built on the body (sleeve with split seams and 2–20 mm offset,
//! shirt, collar, trousers with open hems, a rigid bracer, a far accessory)
//! plus the real CC0 base-layer garments (shorts, top), transferred from the
//! body and compared with the nearest-vertex copy on poke-through after LBS
//! in key poses, seam differences and weight gradients.
//!
//! Until W2's `auto_weights` lands, the body carries a stand-in weighting:
//! inverse-distance to the bone segments (power 8), smoothed on the robust
//! Laplacian. It is not a production weighting, only a smooth source.
//!
//! **No image or file is produced** (the CC0 body is nude: owner's rule).
//! Numbers only. Run with `--release -- --nocapture` for the tables.

#[path = "support/xfer.rs"]
mod xfer;

use meshforge::weights::laplacian::{robust_laplacian, LaplacianOptions};
use meshforge::weights::post::{finalize4, smooth, FinalizeOptions};
use meshforge::weights::weld::weld;
use meshforge::weights::{
    transfer_weights_detailed, transfer_weights_prepared, Influences4, PartMode, PartRule,
    PartSelector, ShellMethod, SkinnedMeshRef, TransferOptions, TransferSource, TriMeshRef,
};
use meshforge::{Influence, Point3, SkinWeights};
use std::path::PathBuf;
use std::time::Instant;
use xfer::*;

fn dir() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../testdata/cc0/makehuman")
}

fn load_rig() -> Option<Rig> {
    let text = std::fs::read_to_string(dir().join("skeleton.txt")).ok()?;
    let mut r = Rig::default();
    for line in text
        .lines()
        .filter(|l| !l.starts_with('#') && !l.trim().is_empty())
    {
        let f: Vec<&str> = line.split_whitespace().collect();
        let p: i64 = f[1].parse().unwrap();
        r.names.push(f[0].to_string());
        r.parent.push((p >= 0).then_some(p as usize));
        r.pos.push([
            f[2].parse().unwrap(),
            f[3].parse().unwrap(),
            f[4].parse().unwrap(),
        ]);
    }
    Some(r)
}

fn load(name: &str) -> Option<Soup> {
    Some(read_obj(&std::fs::read_to_string(dir().join(name)).ok()?))
}

fn deforms(n: &str) -> bool {
    let n = n.strip_prefix("mixamorig:").unwrap_or(n);
    !(n == "Root"
        || n.starts_with("ik_")
        || n.starts_with("socket_")
        || n.starts_with("hand_")
        || n.ends_with("_End")
        || n.ends_with('4') && n.contains("Hand")
        || n.contains("Eye")
        || n.starts_with("tongue")
        || n == "Jaw")
}

fn seg_d2(p: Point3, a: Point3, b: Point3) -> f32 {
    let d = sub3(b, a);
    let w = sub3(p, a);
    let dd = d[0] * d[0] + d[1] * d[1] + d[2] * d[2];
    let t = if dd > 0.0 {
        ((w[0] * d[0] + w[1] * d[1] + w[2] * d[2]) / dd).clamp(0.0, 1.0)
    } else {
        0.0
    };
    let e = [w[0] - t * d[0], w[1] - t * d[1], w[2] - t * d[2]];
    e[0] * e[0] + e[1] * e[1] + e[2] * e[2]
}

/// Stand-in body weights (see the module doc).
fn standin_weights(body: &Soup, rig: &Rig) -> Vec<Influences4> {
    let mut segs: Vec<(usize, Point3, Point3)> = Vec::new();
    for c in 0..rig.names.len() {
        let Some(p) = rig.parent[c] else { continue };
        let child_ok =
            deforms(&rig.names[c]) || rig.names[c].ends_with("_End") || rig.names[c].ends_with('4');
        if deforms(&rig.names[p]) && child_ok {
            segs.push((p, rig.pos[p], rig.pos[c]));
        }
    }
    let mut sw = SkinWeights::default();
    let mut best: Vec<(u16, f64)> = Vec::new();
    for &q in &body.p {
        best.clear();
        for &(j, a, b) in &segs {
            let d2 = seg_d2(q, a, b).max(1e-8) as f64;
            let w = d2.powi(-4);
            if let Some(e) = best.iter_mut().find(|e| e.0 == j as u16) {
                e.1 = e.1.max(w);
            } else {
                best.push((j as u16, w));
            }
        }
        best.sort_by(|a, b| b.1.total_cmp(&a.1));
        best.truncate(4);
        let s: f64 = best.iter().map(|e| e.1).sum();
        let row: Vec<Influence> = best
            .iter()
            .map(|e| Influence {
                bone: e.0,
                weight: (e.1 / s) as f32,
            })
            .collect();
        sw.push(&row).unwrap();
    }
    let w = weld(&TriMeshRef::new(&body.p, &body.i), 1e-5);
    assert_eq!(
        w.num_vertices(),
        body.p.len(),
        "CC0 bodies are already welded"
    );
    let lap = robust_laplacian(&w.positions, &w.tris, &LaplacianOptions::default());
    // The weld keeps input order for an already-welded mesh.
    smooth(&mut sw, &lap.stiffness, 8, 0.5, None);
    finalize4(&sw, &FinalizeOptions::default()).0
}

/// Garment made by offsetting the body triangles whose vertices are all
/// dominated by `joints`, by `d(p)` along the body normal.
fn offset_region(
    body: &Soup,
    bw: &[Influences4],
    joints: &[usize],
    d: impl Fn(Point3) -> f32,
) -> Soup {
    let nrm = vertex_normals(&body.p, &body.i);
    let mut map = vec![u32::MAX; body.p.len()];
    let mut g = Soup::default();
    for t in body.i.chunks_exact(3) {
        if !t
            .iter()
            .all(|&v| joints.contains(&(bw[v as usize].0[0] as usize)))
        {
            continue;
        }
        for &v in t {
            if map[v as usize] == u32::MAX {
                map[v as usize] = g.p.len() as u32;
                let p = body.p[v as usize];
                let o = d(p);
                let n = nrm[v as usize];
                g.p.push([p[0] + o * n[0], p[1] + o * n[1], p[2] + o * n[2]]);
            }
            g.i.push(map[v as usize]);
        }
    }
    g
}

struct Garment {
    name: &'static str,
    soup: Soup,
    /// Poses to test (index into `poses`).
    poses: Vec<usize>,
    opts: TransferOptions,
}

fn garments(body: &Soup, bw: &[Influences4], rig: &Rig) -> Vec<Garment> {
    let j = |n: &str| rig.find(n);
    let mut out = Vec::new();
    let arm_l = [
        j("LeftArm"),
        j("LeftArmTwist"),
        j("LeftForeArm"),
        j("LeftForeArmTwist"),
    ];
    let mut sleeve = offset_region(body, bw, &arm_l, |p| {
        0.011 + 0.009 * (40.0 * p[1]).sin() * (30.0 * p[2] + 1.0).cos()
    });
    let zc = rig.pos[j("LeftForeArm")][2];
    split_seam(&mut sleeve, [0.0, 0.0, 1.0], zc);
    out.push(Garment {
        name: "sleeve L (2-20mm)",
        soup: sleeve,
        poses: vec![1, 2],
        opts: TransferOptions::default(),
    });

    let torso = [
        j("Spine"),
        j("Spine1"),
        j("Spine2"),
        j("LeftShoulder"),
        j("RightShoulder"),
        j("LeftArm"),
        j("RightArm"),
    ];
    let mut shirt = offset_region(body, bw, &torso, |_| 0.006);
    split_seam(&mut shirt, [1.0, 0.0, 0.0], 0.0);
    out.push(Garment {
        name: "shirt (6mm)",
        soup: shirt,
        poses: vec![3],
        opts: TransferOptions::default(),
    });

    let neck_top = rig.pos[j("Head")][1];
    let neck_base = rig.pos[j("Neck")][1];
    let mut collar = offset_region(body, bw, &[j("Neck")], |p| {
        0.005 + 0.02 * smoothstep(neck_top, neck_base, p[1])
    });
    split_seam(&mut collar, [1.0, 0.0, 0.0], 0.0);
    out.push(Garment {
        name: "collar (5-25mm)",
        soup: collar,
        poses: vec![5],
        opts: TransferOptions::default(),
    });

    let legs = [
        j("Hips"),
        j("LeftUpLeg"),
        j("LeftUpLegTwist"),
        j("LeftLeg"),
        j("LeftLegTwist"),
        j("RightUpLeg"),
        j("RightUpLegTwist"),
        j("RightLeg"),
        j("RightLegTwist"),
    ];
    let mut trousers = offset_region(body, bw, &legs, |_| 0.008);
    split_seam(&mut trousers, [1.0, 0.0, 0.0], 0.0);
    out.push(Garment {
        name: "trousers (8mm)",
        soup: trousers,
        poses: vec![4],
        opts: TransferOptions::default(),
    });

    let bracer = offset_region(body, bw, &[j("LeftForeArmTwist")], |_| 0.012);
    out.push(Garment {
        name: "bracer rigid",
        soup: bracer,
        poses: vec![1, 2],
        opts: TransferOptions {
            parts: vec![PartRule {
                select: PartSelector::All,
                mode: PartMode::RigidTo(j("LeftForeArmTwist") as u16),
            }],
            ..Default::default()
        },
    });

    let mut acc = Soup::default();
    let idx = surface(&mut acc, 6, 8, false, false, |u, v| {
        let th = std::f32::consts::PI * (0.1 + 0.8 * u);
        [
            0.03 * th.sin() * v.cos(),
            0.5 + 0.03 * th.cos(),
            1.5 + 0.03 * th.sin() * v.sin(),
        ]
    });
    let _ = idx;
    out.push(Garment {
        name: "far accessory",
        soup: acc,
        poses: vec![],
        opts: TransferOptions::default(),
    });

    for (name, file, poses) in [
        ("CC0 shorts", "shorts.obj", vec![4]),
        ("CC0 top", "top.obj", vec![3]),
    ] {
        if let Some(s) = load(file) {
            out.push(Garment {
                name,
                soup: s,
                poses,
                opts: TransferOptions::default(),
            });
        }
    }
    out
}

/// Pose table: 0 bind, 1 elbow 90°, 2 elbow 135°, 3 arms overhead 135°,
/// 4 knee 90°, 5 neck/head 40° forward.
fn poses(rig: &Rig) -> Vec<(&'static str, Vec<Xf>)> {
    let j = |n: &str| rig.find(n);
    let elbow = |deg: f32| {
        let u = sub3(rig.pos[j("LeftForeArm")], rig.pos[j("LeftArm")]);
        let axis = normalize3(cross3(u, [0.0, 0.0, 1.0]));
        rig.pose(&[(j("LeftForeArm"), axis, deg)])
    };
    let knee = {
        let u = sub3(rig.pos[j("LeftLeg")], rig.pos[j("LeftUpLeg")]);
        let axis = normalize3(cross3(u, [0.0, 0.0, -1.0]));
        rig.pose(&[(j("LeftLeg"), axis, 90.0)])
    };
    vec![
        ("bind", rig.pose(&[])),
        ("elbow 90", elbow(90.0)),
        ("elbow 135", elbow(135.0)),
        (
            "arms overhead",
            rig.pose(&[
                (j("LeftArm"), [0.0, 0.0, 1.0], 135.0),
                (j("RightArm"), [0.0, 0.0, 1.0], -135.0),
            ]),
        ),
        ("knee 90", knee),
        (
            "neck 40",
            rig.pose(&[
                (j("Neck"), [1.0, 0.0, 0.0], 20.0),
                (j("Head"), [1.0, 0.0, 0.0], 20.0),
            ]),
        ),
    ]
}

#[test]
fn cc0_garment_transfer() {
    let (Some(rig), Some(body)) = (load_rig(), load("body_phone.obj")) else {
        eprintln!("SKIP: testdata/cc0/makehuman not found");
        return;
    };
    let bw = standin_weights(&body, &rig);
    assert_rows_valid(&bw, "stand-in");
    let poses = poses(&rig);
    let src = SkinnedMeshRef {
        mesh: TriMeshRef::new(&body.p, &body.i),
        weights: &bw,
    };
    eprintln!(
        "\nCC0 body_phone ({} tris), stand-in source weights. Poke-through = garment vertices inside the posed body (u8 LBS), bind subtracted; depth in mm.",
        body.i.len() / 3
    );
    eprintln!(
        "{:<20} {:>5} {:>7} {:>5}/{:>5}/{:>5} | {:<14} {:>12} {:>12} | {:>8} {:>8} | {:>6}",
        "garment",
        "verts",
        "ms",
        "match",
        "exact",
        "inp",
        "pose",
        "near poke",
        "ours poke",
        "near grd",
        "ours grd",
        "seam"
    );
    for g in garments(&body, &bw, &rig) {
        let dst = TriMeshRef::new(&g.soup.p, &g.soup.i);
        let t = Instant::now();
        let (out, st) = transfer_weights_detailed(&src, &dst, &g.opts).unwrap();
        let ms = t.elapsed().as_secs_f64() * 1e3;
        let ours = &out.weights;
        assert_eq!(ours.len(), g.soup.p.len());
        assert_rows_valid(ours, g.name);
        let seam = seam_max_diff(&g.soup.p, ours);
        assert_eq!(seam, 0.0, "{}: seam weights differ", g.name);
        let near = nearest_vertex_copy(&body.p, &bw, &g.soup.p);
        let all = |_: usize| true;
        let (ng, _) = edge_gradient(&g.soup.p, &g.soup.i, &near, &all);
        let (og, _) = edge_gradient(&g.soup.p, &g.soup.i, ours, &all);
        let (m, e, inp) = st.shells.iter().fold((0, 0, 0), |a, s| {
            (a.0 + s.matched, a.1 + s.exact, a.2 + s.inpainted)
        });
        let head = format!(
            "{:<20} {:>5} {:>7.2} {:>5}/{:>5}/{:>5}",
            g.name,
            g.soup.p.len(),
            ms,
            m,
            e,
            inp
        );
        if g.name == "far accessory" {
            assert!(out.report.fallback_used);
            assert!(out
                .report
                .shells
                .iter()
                .all(|s| s.method == ShellMethod::ClosestPoint));
            eprintln!(
                "{head} | {:<14} {:>12} {:>12} | {:>8.1} {:>8.1} | {:>6.3}",
                "(fallback)", "-", "-", ng, og, seam
            );
            continue;
        }
        if g.name == "bracer rigid" {
            let jt = rig.find("LeftForeArmTwist") as u16;
            assert!(ours.iter().all(|r| r.0[0] == jt && r.1[0] == 1.0));
        }
        let bind_b = lbs(&body.p, &bw, &poses[0].1);
        let in_bind_near =
            poke_through(&bind_b, &body.i, &lbs(&g.soup.p, &near, &poses[0].1), None);
        let in_bind_ours = poke_through(&bind_b, &body.i, &lbs(&g.soup.p, ours, &poses[0].1), None);
        for (k, &pi) in g.poses.iter().enumerate() {
            let (pname, xf) = &poses[pi];
            let pb = lbs(&body.p, &bw, xf);
            let count = |w: &[Influences4], bind: &[bool]| {
                let gp = lbs(&g.soup.p, w, xf);
                let inside = poke_through(&pb, &body.i, &gp, None);
                let fresh: Vec<bool> = inside.iter().zip(bind).map(|(a, b)| *a && !*b).collect();
                (
                    fresh.iter().filter(|&&x| x).count(),
                    1e3 * max_depth(&pb, &body.i, &gp, &fresh),
                )
            };
            let (nc, nd) = count(&near, &in_bind_near);
            let (oc, od) = count(ours, &in_bind_ours);
            let h = if k == 0 {
                head.clone()
            } else {
                format!("{:<20} {:>5} {:>7} {:>17}", "", "", "", "")
            };
            eprintln!(
                "{h} | {:<14} {:>5} {:>5.1}mm {:>5} {:>5.1}mm | {:>8.1} {:>8.1} | {:>6.3}",
                pname, nc, nd, oc, od, ng, og, seam
            );
            if g.name != "bracer rigid" {
                assert!(
                    oc <= nc + nc / 10 + 2,
                    "{} {pname}: ours {oc} vs nearest {nc}",
                    g.name
                );
            }
        }
    }
}

/// Transfer time from each CC0 body tier to all synthetic garments together.
#[test]
fn cc0_transfer_timing() {
    let Some(rig) = load_rig() else {
        eprintln!("SKIP: testdata/cc0/makehuman not found");
        return;
    };
    for tier in ["body_phone.obj", "body_game.obj", "body_full.obj"] {
        let Some(body) = load(tier) else { continue };
        let bw = standin_weights(&body, &rig);
        let src = SkinnedMeshRef {
            mesh: TriMeshRef::new(&body.p, &body.i),
            weights: &bw,
        };
        let gs = garments(&body, &bw, &rig);
        // hlab's path: one prepared source, one call per part.
        let t = Instant::now();
        let prep = TransferSource::new(&src).unwrap();
        let t_prep = t.elapsed().as_secs_f64() * 1e3;
        let t = Instant::now();
        for g in &gs {
            let dst = TriMeshRef::new(&g.soup.p, &g.soup.i);
            let (o, _) = transfer_weights_prepared(&prep, &dst, &g.opts).unwrap();
            assert_eq!(o.weights.len(), g.soup.p.len());
        }
        let t_parts = t.elapsed().as_secs_f64() * 1e3;
        eprintln!(
            "{tier}: prepare source {t_prep:.2} ms, {} parts one by one {t_parts:.2} ms",
            gs.len()
        );
        let mut all = Soup::default();
        for g in &gs {
            all.append(&g.soup);
        }
        let dst = TriMeshRef::new(&all.p, &all.i);
        let t = Instant::now();
        let (out, _) = transfer_weights_detailed(&src, &dst, &TransferOptions::default()).unwrap();
        let ms = t.elapsed().as_secs_f64() * 1e3;
        assert_rows_valid(&out.weights, tier);
        eprintln!(
            "{tier}: {} body tris -> {} garment verts in {} shells: {ms:.1} ms ({:?})",
            body.i.len() / 3,
            all.p.len(),
            out.report.shells.len(),
            out.report.timings_ms
        );
    }
}
