//! Garment weights for generated garments (design §21.5): the product test
//! for Partii's clothing generator. Four synthetic garments with no tags (a
//! tee with sleeves, a skirt, a cape, a hooded top; `support/garments.rs`)
//! fitted to the CC0 MakeHuman body, plus the CC0 base-layer top and
//! shorts, take the body's weights through `TransferOptions::
//! for_garments_v2` (the W2 rules). Asserted:
//! - the transfer stays within its time budget (release builds);
//! - the collar rule finds a neck opening exactly on the garments that have
//!   one (not the skirt);
//! - in five standard poses no garment edge folds by more than
//!   [`FOLD_MAX`] more than at rest, and never by more than the plain
//!   garment preset does plus [`FOLD_SLACK`].
//!
//! Determinism (native = wasm32) is in `determinism.rs` (`cc0/garment/*`).
//! Numeric only: nothing renders or exports the (nude) CC0 body.
#![allow(clippy::type_complexity)]

mod common;
#[path = "support/garments.rs"]
mod garments;

use common::*;
use meshforge::math::{cross, dot, length, sub, Mat4};
use meshforge::weights::metrics::skin_lbs;
use meshforge::weights::{auto_weights_with, transfer_weights_detailed, AutoWeightsOptions, Influences4, SkinnedMeshRef, TransferOptions, TriMeshRef};
use meshforge::{Point3, Skeleton};
use std::collections::HashMap;

/// The largest dihedral growth allowed on a garment edge in a pose (degrees).
const FOLD_MAX: f32 = 120.0;
/// How much worse than the plain garment preset a pose may fold (degrees).
const FOLD_SLACK: f32 = 15.0;
/// Time budget per garment transfer, release builds (ms).
const BUDGET_MS: f32 = 500.0;

type M3 = [[f32; 3]; 3];

fn rot(axis: Point3, deg: f32) -> M3 {
    let (s, c) = deg.to_radians().sin_cos();
    let [x, y, z] = axis;
    let t = 1.0 - c;
    [[t * x * x + c, t * x * y - s * z, t * x * z + s * y], [t * x * y + s * z, t * y * y + c, t * y * z - s * x], [t * x * z - s * y, t * y * z + s * x, t * z * z + c]]
}

fn mul(a: &M3, b: &M3) -> M3 {
    let mut o = [[0.0; 3]; 3];
    for i in 0..3 {
        for j in 0..3 {
            o[i][j] = (0..3).map(|k| a[i][k] * b[k][j]).sum();
        }
    }
    o
}

fn apply(a: &M3, v: Point3) -> Point3 {
    [0, 1, 2].map(|i| (0..3).map(|k| a[i][k] * v[k]).sum())
}

/// Posed world matrices: each listed joint turns its subtree by a
/// world-frame rotation about its own head (the CC0 binds are translations).
fn pose(s: &Skeleton, turns: &[(&str, Point3, f32)]) -> Vec<Mat4> {
    let n = s.len();
    let mut world = vec![[[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]]; n];
    let mut head = vec![[0.0f32; 3]; n];
    for j in 0..n {
        let h = [s.bones[j].bind[12], s.bones[j].bind[13], s.bones[j].bind[14]];
        let own = turns.iter().filter(|t| s.bones[j].name.rsplit(':').next() == Some(t.0)).fold([[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]], |m, t| mul(&rot(t.1, t.2), &m));
        match s.bones[j].parent.map(|p| p as usize) {
            Some(p) => {
                let hp = [s.bones[p].bind[12], s.bones[p].bind[13], s.bones[p].bind[14]];
                let d = apply(&world[p], sub(h, hp));
                head[j] = [head[p][0] + d[0], head[p][1] + d[1], head[p][2] + d[2]];
                world[j] = mul(&own, &world[p]);
            }
            None => {
                head[j] = h;
                world[j] = own;
            }
        }
    }
    (0..n)
        .map(|j| {
            let r = world[j];
            let mut m = [0.0f32; 16];
            for c in 0..3 {
                for rr in 0..3 {
                    m[c * 4 + rr] = r[rr][c];
                }
            }
            m[12] = head[j][0];
            m[13] = head[j][1];
            m[14] = head[j][2];
            m[15] = 1.0;
            m
        })
        .collect()
}

const X: Point3 = [1.0, 0.0, 0.0];
const Y: Point3 = [0.0, 1.0, 0.0];
const Z: Point3 = [0.0, 0.0, 1.0];

fn poses() -> Vec<(&'static str, Vec<(&'static str, Point3, f32)>)> {
    vec![
        ("arms down", vec![("LeftArm", Z, -30.0), ("RightArm", Z, 30.0)]),
        ("arms up", vec![("LeftArm", Z, 60.0), ("RightArm", Z, -60.0)]),
        ("bow", vec![("Spine1", X, 30.0)]),
        ("twist", vec![("Spine1", Y, 30.0)]),
        ("head turn", vec![("Neck", Y, 40.0)]),
    ]
}

/// The largest dihedral growth (degrees) over the garment's interior
/// edges (vertices welded by position).
fn max_fold(rest: &[Point3], posed: &[Point3], tris: &[[u32; 3]]) -> f32 {
    let key = |p: Point3| p.map(|x| (x * 1e5).round() as i32);
    let mut weld: HashMap<[i32; 3], u32> = HashMap::new();
    let id: Vec<u32> = rest.iter().map(|&p| { let n = weld.len() as u32; *weld.entry(key(p)).or_insert(n) }).collect();
    let mut edges: HashMap<(u32, u32), Vec<usize>> = HashMap::new();
    for (f, t) in tris.iter().enumerate() {
        for q in 0..3 {
            let (a, b) = (id[t[q] as usize], id[t[(q + 1) % 3] as usize]);
            if a != b {
                edges.entry((a.min(b), a.max(b))).or_default().push(f);
            }
        }
    }
    let nrm = |p: &[Point3], t: [u32; 3]| {
        let n = cross(sub(p[t[1] as usize], p[t[0] as usize]), sub(p[t[2] as usize], p[t[0] as usize]));
        let l = length(n);
        (l > 1e-12).then(|| n.map(|x| x / l))
    };
    let ang = |a: Point3, b: Point3| dot(a, b).clamp(-1.0, 1.0).acos().to_degrees();
    let mut best = 0.0f32;
    for fs in edges.values().filter(|f| f.len() == 2) {
        let (t0, t1) = (tris[fs[0]], tris[fs[1]]);
        if let (Some(a0), Some(b0), Some(a1), Some(b1)) = (nrm(rest, t0), nrm(rest, t1), nrm(posed, t0), nrm(posed, t1)) {
            best = best.max(ang(a1, b1) - ang(a0, b0));
        }
    }
    best
}

#[test]
fn generated_garments_take_the_body_weights() {
    let b = cc0_body("game");
    let idx = flat(&b.tris);
    let body_w = auto_weights_with(&TriMeshRef::new(&b.positions, &idx), &b.skel, &AutoWeightsOptions::default()).unwrap().weights;
    let src = SkinnedMeshRef { mesh: TriMeshRef::new(&b.positions, &idx), weights: &body_w };
    let mut list: Vec<(String, Vec<Point3>, Vec<[u32; 3]>, Option<bool>)> = garments::synth_garments(&b.positions, &b.skel).into_iter().map(|g| (g.name.to_string(), g.positions, g.tris, Some(g.neck_opening))).collect();
    for g in ["top", "shorts"] {
        let (p, t) = load_obj(&std::fs::read_to_string(cc0_dir().join(format!("{g}.obj"))).unwrap());
        // the CC0 base layer: the shorts have no neck opening; the top's is
        // not asserted (a strap top)
        list.push((format!("cc0 {g}"), p, t, (g == "shorts").then_some(false)));
    }
    let mut fails = Vec::new();
    for (name, pos, tris, opening) in &list {
        let gi = flat(tris);
        let dst = TriMeshRef::new(pos, &gi);
        let t0 = std::time::Instant::now();
        // GS_VARIANT (diagnostic): w2 (the default, `for_garments_v2`), or
        // w5 / w5a (+ the collar rules v5, with / without the standoff band)
        let mut opts = TransferOptions::for_garments_v2(&b.skel);
        let var = std::env::var("GS_VARIANT").unwrap_or_default();
        opts.collar_v5 = var == "w5" || var == "w5a";
        opts.collar_standoff = var == "w5";
        opts.collar_sphere = var == "w6" || var == "w7";
        opts.glue_trunk = var == "w7";
        opts.collar_sphere |= var == "w8";
        opts.neck_drop = var == "w8";
        opts.collar_sphere |= var == "w9";
        opts.collar_skin_cap = var == "w9";
        opts.collar_sphere |= var == "w10" || var == "w10f";
        opts.neck_fold_parent = match var.as_str() { "w10" => 1, "w10f" => 2, _ => 0 };
        let (out, stats) = transfer_weights_detailed(&src, &dst, &opts).unwrap();
        let ms = t0.elapsed().as_secs_f32() * 1e3;
        let (base, _) = transfer_weights_detailed(&src, &dst, &TransferOptions::for_garments(&b.skel)).unwrap();
        check_rows(&out.weights, b.skel.len());
        let w2: &[Influences4] = &out.weights;
        let mut line = format!("{name}: {} v / {} tris, {ms:.0} ms, collar {} v", pos.len(), tris.len(), stats.collar_vertices);
        if !cfg!(debug_assertions) && ms > BUDGET_MS {
            fails.push(format!("{name}: {ms:.0} ms over the {BUDGET_MS} ms budget"));
        }
        if let Some(o) = opening {
            if *o != (stats.collar_vertices > 0) {
                fails.push(format!("{name}: neck opening expected {o}, collar vertices {}", stats.collar_vertices));
            }
        }
        for (pn, turns) in poses() {
            let m = pose(&b.skel, &turns);
            let f2 = max_fold(pos, &skin_lbs(pos, w2, &b.skel, &m), tris);
            let f0 = max_fold(pos, &skin_lbs(pos, &base.weights, &b.skel, &m), tris);
            line += &format!(" | {pn} {f2:.1} (preset {f0:.1})");
            if f2 > FOLD_MAX {
                fails.push(format!("{name} {pn}: fold {f2:.1} over {FOLD_MAX}"));
            }
            if f2 > f0 + FOLD_SLACK {
                fails.push(format!("{name} {pn}: fold {f2:.1}, the plain preset {f0:.1}"));
            }
        }
        eprintln!("{line}");
    }
    assert!(fails.is_empty(), "{fails:#?}");
}
