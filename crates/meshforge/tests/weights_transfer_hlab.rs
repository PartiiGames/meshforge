//! W3 `transfer_weights` on hlab data (all-rights-reserved, never committed;
//! every test skips when the data is absent).
//!
//! 1. `hlab_samples_transfer`: the rc7.1 samples in `testdata/hlab/`
//!    (`scripts/fetch-hlab-samples.sh`) are merged body + garments with hlab's
//!    weights. Identity check (skin primitive onto itself), transfer from the
//!    whole mesh onto its clothes/hair (near-identity), and from the (cut)
//!    skin onto the clothes, with timing, agreement with hlab's weights and
//!    seam differences.
//! 2. `hlab_baseline_before_after`: hlab's baseline export (default
//!    `~/NonCloud/PAZA/Projects/humanoid-lab/out/meshforge-baseline/`, or
//!    `MESHFORGE_BASELINE`): per tier `body.glb` (uncut, base layer fused) and
//!    one GLB per garment with hlab's current weights. Our transfer body →
//!    garment against hlab's garment weights: poke-through after u8 LBS in the
//!    key poses of the test clips (and synthetic elbow/overhead/knee poses),
//!    seam weight differences, weight gradients. Aggregate numbers only.
//!
//! Numbers only: nothing is rendered or exported (owner's clothing rule).
#![cfg(feature = "gltf")]
#![allow(clippy::type_complexity)]

#[path = "support/gltf_anim.rs"]
mod gltf_anim;
#[path = "support/xfer.rs"]
mod xfer;

use gltf_anim::Glb;
use meshforge::io::gltf::{import_with, ImportOptions};
use meshforge::math::{mat4_inverse, Mat4, MAT4_IDENTITY};
use meshforge::weights::bvh::Bvh;
use meshforge::weights::{
    transfer_weights_detailed, transfer_weights_prepared, Influences4, SkinnedMeshRef,
    TransferOptions, TransferSource, TriMeshRef,
};
use meshforge::{AttrDomain, Point3};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::time::Instant;
use xfer::*;

/// A triangle mesh with weights and its skeleton.
struct Part {
    p: Vec<Point3>,
    i: Vec<u32>,
    w: Vec<Influences4>,
}

struct Loaded {
    /// All faces, then one part per material index.
    all: Part,
    by_material: Vec<Part>,
    rig: Rig,
    /// World bind matrix per skeleton bone.
    bind: Vec<Mat4>,
}

fn load_glb(bytes: &[u8]) -> Option<Loaded> {
    let (scene, _) = import_with(bytes, &ImportOptions::default(), None).ok()?;
    let obj = scene
        .objects
        .iter()
        .find(|o| o.mesh.skin_weights().is_some())?;
    let sk = &scene.skeletons[obj.skeleton?];
    let m = &obj.mesh;
    let (j, w) = m.skin_weights()?.to_fixed4();
    let rows: Vec<Influences4> = j.into_iter().zip(w).collect();
    let mat = m
        .attr(AttrDomain::Face, "material")
        .and_then(|a| a.as_i32());
    let mut faces: Vec<(i32, [u32; 3])> = Vec::new();
    for f in m.faces() {
        let vs: Vec<u32> = m.face_vertices(f).map(|v| v.index() as u32).collect();
        let k = mat.map_or(0, |a| a[f.index()]);
        for t in 1..vs.len().saturating_sub(1) {
            faces.push((k, [vs[0], vs[t], vs[t + 1]]));
        }
    }
    let pos = m.positions();
    let sub = |keep: &dyn Fn(i32) -> bool| {
        let mut map = vec![u32::MAX; pos.len()];
        let mut part = Part {
            p: Vec::new(),
            i: Vec::new(),
            w: Vec::new(),
        };
        for (k, t) in &faces {
            if !keep(*k) {
                continue;
            }
            for &v in t {
                if map[v as usize] == u32::MAX {
                    map[v as usize] = part.p.len() as u32;
                    part.p.push(pos[v as usize]);
                    part.w.push(rows[v as usize]);
                }
                part.i.push(map[v as usize]);
            }
        }
        part
    };
    let nmat = faces.iter().map(|f| f.0).max().unwrap_or(0).max(0) as usize + 1;
    let by_material = (0..nmat as i32).map(|k| sub(&|x| x == k)).collect();
    let all = sub(&|_| true);
    let rig = Rig {
        names: sk.bones.iter().map(|b| b.name.clone()).collect(),
        parent: sk
            .bones
            .iter()
            .map(|b| b.parent.map(|p| p as usize))
            .collect(),
        pos: sk
            .bones
            .iter()
            .map(|b| [b.bind[12], b.bind[13], b.bind[14]])
            .collect(),
    };
    let bind = sk.bones.iter().map(|b| b.bind).collect();
    Some(Loaded {
        all,
        by_material,
        rig,
        bind,
    })
}

fn src_of(p: &Part) -> SkinnedMeshRef<'_> {
    SkinnedMeshRef {
        mesh: TriMeshRef::new(&p.p, &p.i),
        weights: &p.w,
    }
}

fn mean_max_l1(a: &[Influences4], b: &[Influences4]) -> (f32, f32) {
    let d: Vec<f32> = a.iter().zip(b).map(|(x, y)| row_l1(x, y)).collect();
    let mx = d.iter().copied().fold(0f32, f32::max);
    (d.iter().sum::<f32>() / d.len().max(1) as f32, mx)
}

fn hair_joints(rig: &Rig) -> Vec<u16> {
    rig.names
        .iter()
        .enumerate()
        .filter(|(_, n)| n.starts_with("hair_"))
        .map(|(i, _)| i as u16)
        .collect()
}

#[test]
fn hlab_samples_transfer() {
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../testdata/hlab");
    let Ok(rd) = std::fs::read_dir(&root) else {
        eprintln!("SKIP: testdata/hlab not found (run scripts/fetch-hlab-samples.sh)");
        return;
    };
    let mut dirs: Vec<PathBuf> = rd
        .filter_map(|d| d.ok())
        .map(|d| d.path())
        .filter(|p| p.is_dir())
        .collect();
    dirs.sort();
    let tiers: &[&str] = if std::env::var_os("MESHFORGE_HERO").is_some() {
        &["phone", "game", "hero"]
    } else {
        &["phone", "game"]
    };
    eprintln!(
        "\n{:<24} {:<22} {:>6} {:>8} {:>17} | {:>8} {:>8} | {:>9} {:>9}",
        "sample",
        "transfer",
        "verts",
        "ms",
        "match/exact/inp",
        "L1 mean",
        "L1 max",
        "seam hlab",
        "seam ours"
    );
    for d in dirs {
        for tier in tiers {
            let Ok(bytes) = std::fs::read(d.join(format!("{tier}.glb"))) else {
                continue;
            };
            let Some(l) = load_glb(&bytes) else { continue };
            let label = format!("{}/{tier}", d.file_name().unwrap().to_string_lossy());
            let skin = &l.by_material[0];
            let hair = hair_joints(&l.rig);
            let row = |what: &str,
                       src: &Part,
                       dst: &Part,
                       opts: &TransferOptions,
                       check_identity: bool| {
                let t = Instant::now();
                let (out, st) =
                    transfer_weights_detailed(&src_of(src), &TriMeshRef::new(&dst.p, &dst.i), opts)
                        .unwrap();
                let ms = t.elapsed().as_secs_f64() * 1e3;
                assert_rows_valid(&out.weights, &label);
                let (m, e, inp) = st.shells.iter().fold((0, 0, 0), |a, s| {
                    (a.0 + s.matched, a.1 + s.exact, a.2 + s.inpainted)
                });
                let (l1, l1x) = mean_max_l1(&out.weights, &dst.w);
                let (sh, so) = (
                    seam_max_diff(&dst.p, &dst.w),
                    seam_max_diff(&dst.p, &out.weights),
                );
                eprintln!(
                    "{label:<24} {what:<22} {:>6} {ms:>8.2} {m:>7}/{e:>5}/{inp:>4} | {l1:>8.4} {l1x:>8.4} | {sh:>9.3} {so:>9.3}",
                    dst.p.len()
                );
                assert_eq!(so, 0.0, "{label} {what}: our seam weights differ");
                if check_identity {
                    assert!(
                        l1 < 0.02,
                        "{label} {what}: identity transfer differs, mean L1 {l1}"
                    );
                }
            };
            row(
                "skin -> skin (ident.)",
                skin,
                skin,
                &TransferOptions::default(),
                true,
            );
            for (k, name) in [(1usize, "clothes"), (2, "hair")] {
                let Some(dst) = l.by_material.get(k).filter(|p| !p.p.is_empty()) else {
                    continue;
                };
                row(
                    &format!("all -> {name}"),
                    &l.all,
                    dst,
                    &TransferOptions::default(),
                    true,
                );
                let opts = TransferOptions {
                    exclude_joints: if k == 1 { hair.clone() } else { Vec::new() },
                    ..Default::default()
                };
                row(&format!("skin(cut) -> {name}"), skin, dst, &opts, false);
            }
            // hlab's path: one prepared source, every part in turn.
            let t = Instant::now();
            let prep = TransferSource::new(&src_of(&l.all)).unwrap();
            let t_prep = t.elapsed().as_secs_f64() * 1e3;
            let t = Instant::now();
            for part in &l.by_material {
                let (o, _) = transfer_weights_prepared(
                    &prep,
                    &TriMeshRef::new(&part.p, &part.i),
                    &TransferOptions::default(),
                )
                .unwrap();
                if std::env::var_os("MESHFORGE_TIMINGS").is_some() {
                    eprintln!("    {} verts: {:?}", part.p.len(), o.report.timings_ms);
                }
            }
            eprintln!(
                "{label:<24} {:<22} {:>6} {:>8.2}   (prepare {t_prep:.2} ms + {} parts)",
                "all parts, prepared",
                l.all.p.len(),
                t.elapsed().as_secs_f64() * 1e3,
                l.by_material.len()
            );
        }
    }
}

// ---------------------------------------------------------------------------
// Baseline before/after.

fn baseline_root() -> PathBuf {
    if let Some(p) = std::env::var_os("MESHFORGE_BASELINE") {
        return PathBuf::from(p);
    }
    let home = std::env::var_os("HOME")
        .map(PathBuf::from)
        .unwrap_or_default();
    home.join("NonCloud/PAZA/Projects/humanoid-lab/out/meshforge-baseline")
}

fn find_body_dirs(d: &Path, out: &mut Vec<PathBuf>) {
    let Ok(rd) = std::fs::read_dir(d) else { return };
    let mut entries: Vec<PathBuf> = rd.filter_map(|e| e.ok()).map(|e| e.path()).collect();
    entries.sort();
    if entries
        .iter()
        .any(|p| p.file_name().is_some_and(|n| n == "body.glb"))
    {
        out.push(d.to_path_buf());
    }
    for p in entries {
        if p.is_dir() {
            find_body_dirs(&p, out);
        }
    }
}

const CLIPS: [&str; 4] = [
    "test_arms_overhead",
    "test_fist_curl",
    "test_forearm_twist",
    "grip_fist",
];
const TIERS: [&str; 5] = ["crowd", "phone", "game", "mobile", "hero"];

/// Skinning matrices per bone of `rig` (identity for joints the pose lacks).
fn mats_for(rig: &Rig, skin: &HashMap<String, Mat4>) -> Vec<Mat4> {
    rig.names
        .iter()
        .map(|n| skin.get(n).copied().unwrap_or(MAT4_IDENTITY))
        .collect()
}

/// Synthetic poses as Xf per bone (pivots at bind positions).
fn synthetic_poses(rig: &Rig) -> Vec<(String, Vec<Xf>)> {
    let has = |n: &str| {
        rig.names
            .iter()
            .any(|x| x == n || x.strip_prefix("mixamorig:") == Some(n))
    };
    let mut out = Vec::new();
    if has("LeftForeArm") && has("LeftArm") {
        let u = sub3(
            rig.pos[rig.find("LeftForeArm")],
            rig.pos[rig.find("LeftArm")],
        );
        let axis = normalize3(cross3(u, [0.0, 0.0, 1.0]));
        for deg in [90.0f32, 135.0] {
            out.push((
                format!("syn elbow {deg}"),
                rig.pose(&[(rig.find("LeftForeArm"), axis, deg)]),
            ));
        }
        out.push((
            "syn arms overhead".into(),
            rig.pose(&[
                (rig.find("LeftArm"), [0.0, 0.0, 1.0], 135.0),
                (rig.find("RightArm"), [0.0, 0.0, 1.0], -135.0),
            ]),
        ));
    }
    if has("LeftLeg") && has("LeftUpLeg") {
        let u = sub3(rig.pos[rig.find("LeftLeg")], rig.pos[rig.find("LeftUpLeg")]);
        let axis = normalize3(cross3(u, [0.0, 0.0, -1.0]));
        out.push((
            "syn knee 90".into(),
            rig.pose(&[(rig.find("LeftLeg"), axis, 90.0)]),
        ));
    }
    out
}

/// (fresh garment vertices inside the posed body, max depth mm).
fn poke(
    body_posed: &[Point3],
    body_i: &[u32],
    garment_posed: &[Point3],
    rest_inside: &[bool],
) -> (usize, f32) {
    let bvh = Bvh::from_indices(body_posed, body_i);
    let mut n = 0;
    let mut depth = 0f32;
    for (v, &q) in garment_posed.iter().enumerate() {
        if rest_inside[v] || !inside_by_rays(&bvh, q) {
            continue;
        }
        n += 1;
        if let Some(h) = bvh.closest_point(q, f32::INFINITY) {
            depth = depth.max(h.dist2.sqrt());
        }
    }
    (n, depth * 1e3)
}

#[test]
fn hlab_baseline_before_after() {
    let root = baseline_root();
    let mut dirs = Vec::new();
    find_body_dirs(&root, &mut dirs);
    if dirs.is_empty() {
        eprintln!(
            "SKIP: hlab baseline not found at {} (set MESHFORGE_BASELINE)",
            root.display()
        );
        return;
    }
    for dir in dirs {
        let label = dir
            .strip_prefix(&root)
            .unwrap_or(&dir)
            .display()
            .to_string();
        let Some(body_bytes) = std::fs::read(dir.join("body.glb")).ok() else {
            continue;
        };
        let Some(body) = load_glb(&body_bytes) else {
            eprintln!("{label}: body.glb has no skinned mesh");
            continue;
        };
        let body_glb = Glb::parse(&body_bytes);
        // Clip file: any GLB here (or up to the root) with a test clip.
        let mut clip_src: Option<(PathBuf, Glb)> = None;
        let mut garments: Vec<(String, Vec<u8>)> = Vec::new();
        let mut entries: Vec<PathBuf> = std::fs::read_dir(&dir)
            .unwrap()
            .filter_map(|e| e.ok())
            .map(|e| e.path())
            .collect();
        entries.sort();
        // Clips may also sit next to the tier folders.
        if let Some(parent) = dir.parent().filter(|p| p.starts_with(&root)) {
            if let Ok(rd) = std::fs::read_dir(parent) {
                let mut more: Vec<PathBuf> = rd
                    .filter_map(|e| e.ok())
                    .map(|e| e.path())
                    .filter(|p| p.is_file())
                    .collect();
                more.sort();
                entries.extend(more);
            }
        }
        for p in &entries {
            if p.extension().is_none_or(|e| e != "glb") {
                continue;
            }
            let name = p.file_stem().unwrap().to_string_lossy().to_string();
            let Ok(bytes) = std::fs::read(p) else {
                continue;
            };
            let glb = Glb::parse(&bytes);
            let has_clip = glb.as_ref().is_some_and(|g| {
                g.animation_names()
                    .iter()
                    .any(|a| CLIPS.contains(&a.as_str()))
            });
            if has_clip && clip_src.is_none() {
                clip_src = glb.map(|g| (p.clone(), g));
            }
            let is_tier = TIERS.iter().any(|t| {
                name == *t || name.ends_with(&format!("_{t}")) || name.ends_with(&format!("-{t}"))
            });
            if p.parent() == Some(dir.as_path()) && !name.starts_with("body") && !is_tier {
                garments.push((name, bytes));
            }
        }
        eprintln!(
            "\n=== {label}: body {} verts / {} tris; garments: {:?}; clips from {:?}",
            body.all.p.len(),
            body.all.i.len() / 3,
            garments.iter().map(|g| &g.0).collect::<Vec<_>>(),
            clip_src.as_ref().map(|c| c.0.display().to_string())
        );
        let t = Instant::now();
        let prep = TransferSource::new(&src_of(&body.all)).unwrap();
        let t_prep = t.elapsed().as_secs_f64() * 1e3;

        // Poses: clip key frames (9 evenly spaced samples, report the worst)
        // as skinning matrices by joint name, and synthetic poses.
        struct Pose {
            name: String,
            by_name: Option<HashMap<String, Mat4>>,
            syn: Option<Vec<Xf>>,
        }
        let mut poses: Vec<Vec<Pose>> = Vec::new(); // groups: one per clip, frames inside
        if let Some((_, g)) = &clip_src {
            let names = g.animation_names();
            for clip in CLIPS {
                let Some(ai) = names.iter().position(|n| n == clip) else {
                    continue;
                };
                let dur = g.duration(ai).unwrap_or(0.0);
                let mut frames = Vec::new();
                let node_names = g.node_names();
                for k in 0..9 {
                    let tt = dur * k as f32 / 8.0;
                    let Some(world) = g.world_at(Some(ai), tt) else {
                        break;
                    };
                    let by_name = node_names.iter().cloned().zip(world).collect();
                    frames.push(Pose {
                        name: format!("{clip} t={tt:.2}"),
                        by_name: Some(by_name),
                        syn: None,
                    });
                }
                if !frames.is_empty() {
                    poses.push(frames);
                }
            }
        }
        for (n, xf) in synthetic_poses(&body.rig) {
            poses.push(vec![Pose {
                name: n,
                by_name: None,
                syn: Some(xf),
            }]);
        }
        let body_ibm = body_glb
            .as_ref()
            .map(|g| g.inverse_binds())
            .unwrap_or_default();

        // Skinning matrices for a part's skeleton at a pose.
        let skin_mats =
            |rig: &Rig, bind: &[Mat4], ibm: &HashMap<String, Mat4>, pose: &Pose| -> Vec<Mat4> {
                if let Some(world) = &pose.by_name {
                    let skin: HashMap<String, Mat4> = rig
                        .names
                        .iter()
                        .enumerate()
                        .filter_map(|(i, n)| {
                            let w = world.get(n)?;
                            let inv = ibm.get(n).copied().or_else(|| mat4_inverse(&bind[i]))?;
                            Some((n.clone(), meshforge::math::mat4_mul(w, &inv)))
                        })
                        .collect();
                    mats_for(rig, &skin)
                } else {
                    // Synthetic: Xf by name from the body rig.
                    let xf = pose.syn.as_ref().unwrap();
                    rig.names
                        .iter()
                        .map(|n| {
                            let x = body
                                .rig
                                .names
                                .iter()
                                .position(|b| b == n)
                                .map_or(Xf::ID, |b| xf[b]);
                            [
                                x.r[0][0], x.r[1][0], x.r[2][0], 0.0, x.r[0][1], x.r[1][1],
                                x.r[2][1], 0.0, x.r[0][2], x.r[1][2], x.r[2][2], 0.0, x.t[0],
                                x.t[1], x.t[2], 1.0,
                            ]
                        })
                        .collect()
                }
            };

        eprintln!("prepare body source: {t_prep:.2} ms");
        eprintln!(
            "{:<18} {:>6} {:>7} | {:<28} {:>11} {:>11} | {:>7} {:>7} | {:>8} {:>8}",
            "garment",
            "verts",
            "ms",
            "pose (worst frame)",
            "hlab poke",
            "ours poke",
            "seam A",
            "seam C",
            "grad A",
            "grad C"
        );
        let rest = Pose {
            name: "rest".into(),
            by_name: None,
            syn: Some(vec![Xf::ID; body.rig.names.len()]),
        };
        let body_rest_mats = skin_mats(&body.rig, &body.bind, &body_ibm, &rest);
        let body_rest = lbs_mats(&body.all.p, &body.all.w, &body_rest_mats);
        let rest_bvh = Bvh::from_indices(&body_rest, &body.all.i);
        for (gname, gbytes) in &garments {
            let Some(g) = load_glb(gbytes) else {
                eprintln!("{gname}: no skinned mesh");
                continue;
            };
            let g_ibm = Glb::parse(gbytes)
                .map(|x| x.inverse_binds())
                .unwrap_or_default();
            let gp = &g.all;
            let t = Instant::now();
            let (out, _) = transfer_weights_prepared(
                &prep,
                &TriMeshRef::new(&gp.p, &gp.i),
                &TransferOptions::default(),
            )
            .unwrap();
            let ms = t.elapsed().as_secs_f64() * 1e3;
            let ours = &out.weights;
            assert_rows_valid(ours, gname);
            let (sa, sc) = (seam_max_diff(&gp.p, &gp.w), seam_max_diff(&gp.p, ours));
            assert_eq!(sc, 0.0);
            let all = |_: usize| true;
            let (ga, _) = edge_gradient(&gp.p, &gp.i, &gp.w, &all);
            let (gc, _) = edge_gradient(&gp.p, &gp.i, ours, &all);
            // Rest-pose insides (subtracted).
            let rest_a: Vec<bool> =
                lbs_mats(&gp.p, &gp.w, &skin_mats(&g.rig, &g.bind, &g_ibm, &rest))
                    .iter()
                    .map(|&q| inside_by_rays(&rest_bvh, q))
                    .collect();
            let rest_c: Vec<bool> = lbs_mats(&gp.p, ours, &body_rest_mats)
                .iter()
                .map(|&q| inside_by_rays(&rest_bvh, q))
                .collect();
            let mut first = true;
            for group in &poses {
                let mut worst: Option<(String, (usize, f32), (usize, f32))> = None;
                for pose in group {
                    let bm = skin_mats(&body.rig, &body.bind, &body_ibm, pose);
                    let bp = lbs_mats(&body.all.p, &body.all.w, &bm);
                    let a = poke(
                        &bp,
                        &body.all.i,
                        &lbs_mats(&gp.p, &gp.w, &skin_mats(&g.rig, &g.bind, &g_ibm, pose)),
                        &rest_a,
                    );
                    let c = poke(&bp, &body.all.i, &lbs_mats(&gp.p, ours, &bm), &rest_c);
                    if worst
                        .as_ref()
                        .is_none_or(|w| a.0.max(c.0) > w.1 .0.max(w.2 .0))
                    {
                        worst = Some((pose.name.clone(), a, c));
                    }
                }
                let Some((pn, a, c)) = worst else { continue };
                let head = if first {
                    format!("{gname:<18} {:>6} {ms:>7.2}", gp.p.len())
                } else {
                    format!("{:<18} {:>6} {:>7}", "", "", "")
                };
                first = false;
                eprintln!(
                    "{head} | {pn:<28} {:>5} {:>4.1}mm {:>5} {:>4.1}mm | {sa:>7.3} {sc:>7.3} | {ga:>8.1} {gc:>8.1}",
                    a.0, a.1, c.0, c.1
                );
            }
        }
    }
}

/// The clip reader on a hand-made GLB: a two-node chain whose root rotates
/// 90° about z over one second.
#[test]
fn gltf_anim_reader_samples_rotation() {
    let s = std::f32::consts::FRAC_1_SQRT_2;
    let mut bin: Vec<u8> = Vec::new();
    for x in [0.0f32, 1.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, s, s] {
        bin.extend_from_slice(&x.to_le_bytes());
    }
    let json = serde_json::json!({
        "asset": {"version": "2.0"},
        "nodes": [
            {"name": "A", "children": [1], "translation": [0.0, 1.0, 0.0]},
            {"name": "B", "translation": [0.0, 1.0, 0.0]}
        ],
        "buffers": [{"byteLength": bin.len()}],
        "bufferViews": [
            {"buffer": 0, "byteOffset": 0, "byteLength": 8},
            {"buffer": 0, "byteOffset": 8, "byteLength": 32}
        ],
        "accessors": [
            {"bufferView": 0, "componentType": 5126, "count": 2, "type": "SCALAR"},
            {"bufferView": 1, "componentType": 5126, "count": 2, "type": "VEC4"}
        ],
        "animations": [{"name": "test_arms_overhead",
            "samplers": [{"input": 0, "output": 1}],
            "channels": [{"sampler": 0, "target": {"node": 0, "path": "rotation"}}]}]
    });
    let mut j = serde_json::to_vec(&json).unwrap();
    while j.len() % 4 != 0 {
        j.push(b' ');
    }
    let mut glb = Vec::new();
    glb.extend_from_slice(b"glTF");
    glb.extend_from_slice(&2u32.to_le_bytes());
    glb.extend_from_slice(&((12 + 8 + j.len() + 8 + bin.len()) as u32).to_le_bytes());
    glb.extend_from_slice(&(j.len() as u32).to_le_bytes());
    glb.extend_from_slice(b"JSON");
    glb.extend_from_slice(&j);
    glb.extend_from_slice(&(bin.len() as u32).to_le_bytes());
    glb.extend_from_slice(b"BIN\0");
    glb.extend_from_slice(&bin);
    let g = Glb::parse(&glb).unwrap();
    assert_eq!(g.animation_names(), vec!["test_arms_overhead"]);
    assert_eq!(g.duration(0), Some(1.0));
    let w = g.world_at(Some(0), 1.0).unwrap();
    let b = [w[1][12], w[1][13], w[1][14]];
    assert!(
        (b[0] + 1.0).abs() < 1e-5 && (b[1] - 1.0).abs() < 1e-5 && b[2].abs() < 1e-5,
        "{b:?}"
    );
    let half = g.world_at(Some(0), 0.5).unwrap();
    let r = (half[1][12].powi(2) + (half[1][13] - 1.0).powi(2)).sqrt();
    assert!(
        (r - 1.0).abs() < 1e-4,
        "slerp-like interpolation keeps the radius: {r}"
    );
}
