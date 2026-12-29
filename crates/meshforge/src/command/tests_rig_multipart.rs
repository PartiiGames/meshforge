//! `auto_weights` over several objects in one call, on the demo mannequin
//! (testdata/synth/rig_mannequin.json: meshforge commands only, mirror-built,
//! dressed from the first step). One call must weight it symmetrically,
//! parts that hold their own joints (hands, head, trousers) must match a
//! per-part call, and the armpit report measures arm weight on the torso.
//! Every test builds the mannequin, whose parts are joined with `boolean`.
#![cfg(all(feature = "weights", feature = "boolean"))]

use super::*;
use crate::weights::bvh::Bvh;
use serde_json::Value;
use std::collections::BTreeMap;

const MANNEQUIN: &str = include_str!("../../../../testdata/synth/rig_mannequin.json");

/// Every part of the mannequin (7 objects, 12 shells).
const PARTS: [&str; 7] = [
    "trousers", "shoes", "shirt", "collar", "buttons", "hands", "head",
];
/// The parts the demo weights with `auto_weights` (collar and buttons copy
/// the shirt there).
const SOLIDS: [&str; 5] = ["trousers", "shoes", "shirt", "hands", "head"];

fn apply(s: &mut Session, cmd: &Value) -> Value {
    let out: Value = serde_json::from_str(&s.apply_json(&cmd.to_string())).unwrap();
    assert_eq!(out["ok"], true, "command failed: {out}");
    out
}

fn mannequin_cmds() -> Vec<Value> {
    serde_json::from_str::<Value>(MANNEQUIN)
        .unwrap()
        .as_array()
        .unwrap()
        .clone()
}

fn mannequin() -> Session {
    let mut s = Session::new();
    apply(&mut s, &Value::Array(mannequin_cmds()));
    s
}

fn one_call(parts: &[&str]) -> Session {
    let mut s = mannequin();
    apply(
        &mut s,
        &json!({"op":"auto_weights","objects":parts,"skeleton":"rig"}),
    );
    s
}

fn per_part(parts: &[&str]) -> Session {
    per_part_profile(parts, "default")
}

fn per_part_profile(parts: &[&str], profile: &str) -> Session {
    let mut s = mannequin();
    for p in parts {
        apply(
            &mut s,
            &json!({"op":"auto_weights","objects":[p],"skeleton":"rig","profile":profile}),
        );
    }
    s
}

type Row = (Point3, BTreeMap<String, f32>);

/// Live vertices of `object` with their weights by joint name.
fn rows(s: &Session, object: &str) -> Vec<Row> {
    let o = s.object(object).unwrap();
    let skel = s.skeleton(o.skeleton.as_deref().unwrap()).unwrap();
    let w = o.mesh.skin_weights().expect("skinned");
    o.mesh
        .vertices()
        .map(|v| {
            let mut m = BTreeMap::new();
            for x in w.get(v.index()).iter().filter(|x| x.weight > 0.0) {
                *m.entry(skel.bones[x.bone as usize].name.clone())
                    .or_insert(0.0) += x.weight;
            }
            (o.mesh.positions()[v.index()], m)
        })
        .collect()
}

/// Per joint: the vertices whose largest weight is on it.
fn dominant(rows: &[Row]) -> BTreeMap<String, usize> {
    let mut out = BTreeMap::new();
    for (_, m) in rows {
        let top = m
            .iter()
            .max_by(|a, b| a.1.total_cmp(b.1).then(b.0.cmp(a.0)))
            .expect("weighted");
        *out.entry(top.0.clone()).or_insert(0) += 1;
    }
    out
}

fn mirror_name(j: &str) -> String {
    if let Some(r) = j.strip_prefix("L_") {
        format!("R_{r}")
    } else if let Some(r) = j.strip_prefix("R_") {
        format!("L_{r}")
    } else {
        j.to_string()
    }
}

/// `(paired vertices, unpaired, per paired vertex its largest weight
/// difference, ascending)` between each vertex and the vertex at its
/// mirror image (x -> -x), joints mirrored.
fn mirror_stats(rows: &[Row]) -> (usize, usize, Vec<f32>) {
    let (mut paired, mut unpaired, mut diffs) = (0, 0, Vec::new());
    for (p, m) in rows {
        let q = [-p[0], p[1], p[2]];
        let best = rows
            .iter()
            .map(|(r, n)| (length(sub(*r, q)), n))
            .min_by(|a, b| a.0.total_cmp(&b.0))
            .unwrap();
        if best.0 > 1e-4 {
            unpaired += 1;
            continue;
        }
        paired += 1;
        let n = best.1;
        let mut worst = 0f32;
        let mut keys: Vec<String> = m.keys().map(|k| mirror_name(k)).collect();
        keys.extend(n.keys().cloned());
        for k in keys {
            let a = m.get(&mirror_name(&k)).copied().unwrap_or(0.0);
            let b = n.get(&k).copied().unwrap_or(0.0);
            worst = worst.max((a - b).abs());
        }
        diffs.push(worst);
    }
    diffs.sort_by(f32::total_cmp);
    (paired, unpaired, diffs)
}

fn length(a: Point3) -> f32 {
    (a[0] * a[0] + a[1] * a[1] + a[2] * a[2]).sqrt()
}

fn sub(a: Point3, b: Point3) -> Point3 {
    [a[0] - b[0], a[1] - b[1], a[2] - b[2]]
}

/// Mirrored joint pairs have dominant counts within `tol` of each other.
fn assert_counts_symmetric(what: &str, d: &BTreeMap<String, usize>, tol: usize) {
    for (j, &n) in d {
        let m = d.get(&mirror_name(j)).copied().unwrap_or(0);
        assert!(
            n.abs_diff(m) <= tol,
            "{what}: {j} has {n} vertices, {} has {m}: {d:?}",
            mirror_name(j)
        );
    }
}

/// The bug: all parts in one call gave one hand no `*_hand` vertices
/// (the wrist joint sits on the sleeve's end cap, where the shirt's winding
/// number is about 0.5 and differs between the mirrored sides).
#[test]
fn one_call_on_a_mirrored_figure_is_symmetric() {
    for parts in [&PARTS[..], &SOLIDS[..]] {
        let s = one_call(parts);
        let mut all = BTreeMap::new();
        for p in parts {
            let r = rows(&s, p);
            let d = dominant(&r);
            assert_counts_symmetric(p, &d, 2);
            for (j, n) in d {
                *all.entry(j).or_insert(0) += n;
            }
            let (paired, unpaired, diffs) = mirror_stats(&r);
            let worst = diffs.last().copied().unwrap_or(0.0);
            let p99 = diffs[diffs.len() * 99 / 100];
            eprintln!(
                "mirror {p}: paired {paired} unpaired {unpaired} max {worst:.4} p99 {p99:.4}"
            );
            // The booleans leave the trousers and head a little off mirror
            // symmetry (43 and 16 vertices without an image); the shoes and
            // collar copy those parts' weights, so they inherit it. The
            // other parts must be near exact.
            let boolean_made = ["trousers", "head", "shoes", "collar"].contains(p);
            let (unpaired_frac, off_frac) = if boolean_made { (10, 20) } else { (200, 200) };
            assert!(
                unpaired * unpaired_frac <= paired + unpaired,
                "{p}: {unpaired} of {} vertices have no mirror image",
                paired + unpaired
            );
            let off = diffs.iter().filter(|&&x| x > 0.08).count();
            assert!(
                off * off_frac <= diffs.len(),
                "{p}: {off} of {} mirrored vertices differ by more than 0.08",
                diffs.len()
            );
            // The collar copies the asymmetric boolean parts' weights: its
            // worst mirrored pair differs by 0.208 under the default profile
            // (0.147 under hlab; boat run bx_8sskxh2u).
            let worst_max = if *p == "collar" { 0.25 } else { 0.2 };
            assert!(worst < worst_max, "{p}: mirrored weights differ by {worst}");
        }
        assert_counts_symmetric("all parts", &all, 4);
        let hands = dominant(&rows(&s, "hands"));
        for h in ["L_hand", "R_hand"] {
            assert!(
                hands.get(h).copied().unwrap_or(0) >= 40,
                "{parts:?}: the hands follow {h}: {hands:?}"
            );
        }
    }
}

/// Parts that enclose their own joints (hands, head, trousers) weight
/// about the same in one call as alone: the same joints dominate, the
/// counts within 5% (the reach cap measures each joint's region over the
/// whole call, and the sleeve's cap hides the forearm from the wrist).
/// The hlab profile, without the reach cap, matches exactly. Small parts
/// that enclose no joint (shoes, collar, buttons) take the weights of the
/// body under them instead.
#[test]
fn one_call_matches_per_part_for_parts_holding_their_joints() {
    let one = one_call(&PARTS);
    let per = per_part(&PARTS);
    for p in ["trousers", "hands", "head"] {
        let (a, b) = (dominant(&rows(&one, p)), dominant(&rows(&per, p)));
        let total: usize = b.values().sum();
        assert_eq!(
            a.keys().collect::<Vec<_>>(),
            b.keys().collect::<Vec<_>>(),
            "{p}: one call {a:?}, per part {b:?}"
        );
        for (j, &n) in &b {
            assert!(
                a[j].abs_diff(n) * 20 <= total,
                "{p}: {j} one call {a:?}, per part {b:?}"
            );
        }
    }
    let mut old = mannequin();
    apply(
        &mut old,
        &json!({"op":"auto_weights","objects":PARTS,"skeleton":"rig","profile":"hlab"}),
    );
    let old_per = per_part_profile(&PARTS, "hlab");
    for p in ["trousers", "hands", "head"] {
        let (a, b) = (dominant(&rows(&old, p)), dominant(&rows(&old_per, p)));
        assert_eq!(a, b, "hlab {p}: one call {a:?}, per part {b:?}");
    }
    // The collar rides the shirt's neck line, not the neck bone alone.
    let collar = dominant(&rows(&one, "collar"));
    assert!(
        collar.keys().all(|j| j != "head"),
        "collar took head weight: {collar:?}"
    );
}

// ------------------------------------------------------------ armpit report

/// The figure's commands for one object, renamed (the shirt's torso loft
/// and the sleeve pipe as built, before their union).
fn ref_part(s: &mut Session, src: &str, op: &str, name: &str) {
    let cmds = mannequin_cmds();
    let mut c = cmds
        .iter()
        .find(|c| c["op"] == op && c["name"] == src)
        .unwrap()
        .clone();
    c["name"] = json!(name);
    apply(s, &c);
}

fn bvh_of(s: &Session, object: &str) -> (Vec<Point3>, Vec<[u32; 3]>) {
    let m = &s.object(object).unwrap().mesh;
    (m.positions().to_vec(), m.to_triangles())
}

fn dist(b: &Bvh, p: Point3) -> f32 {
    b.closest_point(p, f32::INFINITY)
        .map_or(f32::INFINITY, |h| h.dist2.sqrt())
}

/// Rotation about +z by `deg` around `c`.
fn rot_z(p: Point3, c: Point3, deg: f32) -> Point3 {
    let (sn, cs) = deg.to_radians().sin_cos();
    let d = sub(p, c);
    [
        c[0] + cs * d[0] - sn * d[1],
        c[1] + sn * d[0] + cs * d[1],
        p[2],
    ]
}

/// Armpit metrics of one weighting of the shirt: torso vertices (on the
/// torso loft, off the sleeves) below the lowest armpit seam point of their
/// side; those with more than 0.05 upper-arm weight, their distance to the
/// sleeve surface, and the displacement of every one of them with both
/// arms raised 150 degrees at the upper-arm joints (linear blend skinning).
struct Armpit {
    torso_below: usize,
    leaked: usize,
    max_arm_w: f32,
    leak_dist: (f32, f32, f32),
    disp_max: f32,
    disp_mean: f32,
    moved_1mm: usize,
}

fn armpit(rows: &[Row], torso: &Bvh, sleeve: &Bvh) -> Armpit {
    let on = 1e-4;
    // Seam: on both surfaces; per side, its lowest point.
    let mut seam_y = [f32::INFINITY; 2];
    for (p, _) in rows {
        if dist(torso, *p) < on && dist(sleeve, *p) < on {
            let k = (p[0] < 0.0) as usize;
            seam_y[k] = seam_y[k].min(p[1]);
        }
    }
    assert!(seam_y.iter().all(|y| y.is_finite()), "no armpit seam");
    let shoulder = |side: usize| -> Point3 {
        let x = if side == 0 { 0.2 } else { -0.2 };
        [x, 1.335, 0.0]
    };
    let mut a = Armpit {
        torso_below: 0,
        leaked: 0,
        max_arm_w: 0.0,
        leak_dist: (f32::INFINITY, 0.0, 0.0),
        disp_max: 0.0,
        disp_mean: 0.0,
        moved_1mm: 0,
    };
    let mut leak_d = Vec::new();
    for (p, m) in rows {
        let k = (p[0] < 0.0) as usize;
        if !(dist(torso, *p) < on && dist(sleeve, *p) > on && p[1] < seam_y[k]) {
            continue;
        }
        a.torso_below += 1;
        let pre = if k == 0 { "L_" } else { "R_" };
        let arm_w: f32 = ["upperarm", "forearm", "hand"]
            .iter()
            .map(|j| m.get(&format!("{pre}{j}")).copied().unwrap_or(0.0))
            .sum();
        let up = m.get(&format!("{pre}upperarm")).copied().unwrap_or(0.0);
        a.max_arm_w = a.max_arm_w.max(arm_w);
        if up > 0.05 {
            a.leaked += 1;
            leak_d.push(dist(sleeve, *p));
        }
        // Both arms up 150 degrees: every joint of an arm below the
        // shoulder turns about its upper-arm joint.
        let mut q = [0f32; 3];
        let mut tot = 0.0;
        for (j, &w) in m {
            let arm = ["upperarm", "forearm", "hand", "hand_end"]
                .iter()
                .find_map(|n| {
                    if j == &format!("L_{n}") {
                        Some(0)
                    } else if j == &format!("R_{n}") {
                        Some(1)
                    } else {
                        None
                    }
                });
            let r = match arm {
                Some(0) => rot_z(*p, shoulder(0), 150.0),
                Some(_) => rot_z(*p, shoulder(1), -150.0),
                None => *p,
            };
            for i in 0..3 {
                q[i] += w * r[i];
            }
            tot += w;
        }
        let q = q.map(|x| x / tot.max(1e-12));
        let d = length(sub(q, *p));
        a.disp_max = a.disp_max.max(d);
        a.disp_mean += d;
        if d > 1e-3 {
            a.moved_1mm += 1;
        }
    }
    a.disp_mean /= a.torso_below.max(1) as f32;
    if !leak_d.is_empty() {
        leak_d.sort_by(f32::total_cmp);
        a.leak_dist = (
            leak_d[0],
            leak_d[leak_d.len() / 2],
            leak_d[leak_d.len() - 1],
        );
    }
    a
}

fn report(what: &str, a: &Armpit) {
    eprintln!(
        "ARMPIT {what}: torso vertices below the seam {}, with upper-arm weight > 0.05: {} \
         (sleeve distance min/median/max {:.4}/{:.4}/{:.4} m), largest arm weight {:.3}; \
         arms up 150 deg: displacement max {:.4} m mean {:.4} m, {} moved > 1 mm",
        a.torso_below,
        a.leaked,
        a.leak_dist.0,
        a.leak_dist.1,
        a.leak_dist.2,
        a.max_arm_w,
        a.disp_max,
        a.disp_mean,
        a.moved_1mm
    );
}

/// Gate (design §21): torso vertices below the armpit seam move at most
/// this far (m) with both arms raised 150 degrees.
const ARMPIT_MAX_DISP: f32 = 0.001;

/// The torso loft and the sleeves as built, for the armpit metrics.
fn refs() -> (Bvh, Bvh) {
    let mut r = Session::new();
    ref_part(&mut r, "shirt", "loft", "torso");
    ref_part(&mut r, "sleeve", "pipe", "sleeve");
    apply(&mut r, &json!({"op":"mirror","object":"sleeve","axis":"x"}));
    let (tp, tt) = bvh_of(&r, "torso");
    let (sp, st) = bvh_of(&r, "sleeve");
    (Bvh::new(&tp, &tt), Bvh::new(&sp, &st))
}

/// Prints the armpit metrics of the shirt (per part, as the demo weights
/// it, and in one call), writes the figure and its weights for the Blender
/// comparison when `MF_ARMPIT_DUMP` names a file, and measures Blender's
/// weights when `MF_ARMPIT_BLENDER` names its dump.
#[test]
fn mannequin_armpit_report() {
    let (torso, sleeve) = refs();
    let per = per_part(&SOLIDS);
    let one = one_call(&PARTS);
    let old = per_part_profile(&SOLIDS, "hlab");
    let (rp, ro, rh) = (
        rows(&per, "shirt"),
        rows(&one, "shirt"),
        rows(&old, "shirt"),
    );
    let (ap, ao) = (armpit(&rp, &torso, &sleeve), armpit(&ro, &torso, &sleeve));
    let ah = armpit(&rh, &torso, &sleeve);
    report("meshforge per part", &ap);
    report("meshforge one call", &ao);
    report(
        "meshforge hlab profile (the default before 0.4), per part",
        &ah,
    );
    // The hlab profile (no reach cap): the arm's heat diffuses over the
    // sleeve seam down the torso side (docs/auto-weights-design.md §20).
    assert_eq!(ah.torso_below, 112, "the figure changed");
    assert!(
        ah.disp_mean < 0.04 && ah.disp_max < 0.12,
        "hlab armpit changed"
    );
    // The default (§21): the torso below the armpit stays put.
    for a in [&ap, &ao] {
        assert_eq!(a.torso_below, 112, "the figure changed");
        assert!(
            a.disp_max < ARMPIT_MAX_DISP,
            "armpit: torso moves {} m",
            a.disp_max
        );
    }
    if let Ok(path) = std::env::var("MF_ARMPIT_DUMP") {
        let mut objs = Vec::new();
        for p in PARTS {
            let o = per.object(p).unwrap();
            let m = &o.mesh;
            let slot: BTreeMap<usize, usize> = m
                .vertices()
                .enumerate()
                .map(|(i, v)| (v.index(), i))
                .collect();
            let pos: Vec<Point3> = m.vertices().map(|v| m.positions()[v.index()]).collect();
            let faces: Vec<Vec<usize>> = m
                .to_triangles()
                .iter()
                .map(|t| t.iter().map(|&i| slot[&(i as usize)]).collect())
                .collect();
            let w = |s: &Session| -> Value {
                if s.object(p).unwrap().skeleton.is_none() {
                    return Value::Null;
                }
                json!(rows(s, p).into_iter().map(|r| r.1).collect::<Vec<_>>())
            };
            let color = mannequin_cmds()
                .into_iter()
                .find(|c| c["op"] == "set_material" && c["object"] == p)
                .map(|c| c["color"].clone());
            objs.push(json!({"name":p,"positions":pos,"faces":faces,"color":color,
                "weights":{"before":w(&old),"after":w(&per)}}));
        }
        let joints = mannequin_cmds()
            .into_iter()
            .find(|c| c["op"] == "create_skeleton")
            .unwrap()["joints"]
            .clone();
        std::fs::write(&path, json!({"joints":joints,"objects":objs}).to_string()).unwrap();
        eprintln!("wrote {path}");
    }
    if let Ok(path) = std::env::var("MF_ARMPIT_BLENDER") {
        // Blender's weights of the shirt, one row per vertex in our order.
        let v: Value = serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
        let bw = v["shirt"].as_array().unwrap();
        assert_eq!(bw.len(), rp.len());
        let rb: Vec<Row> = rp
            .iter()
            .zip(bw)
            .map(|((p, _), w)| {
                let mut m: BTreeMap<String, f32> = BTreeMap::new();
                for (k, x) in w.as_object().unwrap() {
                    m.insert(k.clone(), x.as_f64().unwrap() as f32);
                }
                let t: f32 = m.values().sum();
                if t > 0.0 {
                    m.values_mut().for_each(|x| *x /= t);
                }
                (*p, m)
            })
            .collect();
        report("blender", &armpit(&rb, &torso, &sleeve));
    }
}
