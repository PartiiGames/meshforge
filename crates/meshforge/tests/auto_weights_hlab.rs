//! auto_weights on hlab data (all-rights-reserved, never committed; tests
//! skip when absent). Numeric only: nothing here renders or exports a body.
//!
//! 1. The shipped samples (`testdata/hlab/<char>/<tier>.glb`, fetched by
//!    `scripts/fetch-hlab-samples.sh`): body CUT under the clothes (head and
//!    hands only) merged with the garments. Used for validity, timing and the
//!    hands: fist knuckle collapse, our weights vs hlab's shipped weights.
//! 2. The uncut baseline (`~/NonCloud/PAZA/Projects/humanoid-lab/out/
//!    modelii-baseline/` (hlab's folder name), or `MESHFORGE_BASELINE`): per tier `body.glb` with
//!    hlab's current weights and the base layer fused in, plus the clips
//!    `test_arms_overhead`, `test_fist_curl`, `grip_fist`,
//!    `test_forearm_twist`. Metrics at 9 evenly spaced frames of each clip
//!    (worst reported): A = hlab's weights, B = auto_weights on the body.
#![cfg(feature = "gltf")]
#![allow(clippy::needless_range_loop)]

#[path = "support/blender_weights.rs"]
mod blender_weights;
mod common;
#[path = "support/correctives.rs"]
mod correctives;
#[path = "support/gltf_anim.rs"]
mod gltf_anim;

use common::humanoid::*;
use common::*;
use gltf_anim::Glb;
use meshforge::io::gltf::{import_with, ImportOptions};
use meshforge::math::Mat4;
use meshforge::weights::weld::{weld, Shells};
use meshforge::weights::{auto_weights_with, AutoWeightsOptions, Influences4, TriMeshRef};
use meshforge::{Point3, Skeleton};
use std::path::{Path, PathBuf};
use std::time::Instant;

struct Body {
    pos: Vec<Point3>,
    tris: Vec<[u32; 3]>,
    w: Vec<Influences4>,
    skel: Skeleton,
}

/// Every skinned object merged (positions, triangles, shipped weights).
/// A per-frame metric on (skinned positions, pose): (max, p95)-style pair.
type Metric<'a> = dyn Fn(&[Point3], &[Mat4]) -> (f32, f32) + 'a;

fn load(bytes: &[u8]) -> Option<Body> {
    let (scene, _) = import_with(bytes, &ImportOptions::default(), None).ok()?;
    let mut b = Body {
        pos: Vec::new(),
        tris: Vec::new(),
        w: Vec::new(),
        skel: Skeleton::new(),
    };
    for o in &scene.objects {
        let Some(sw) = o.mesh.skin_weights() else {
            continue;
        };
        if b.skel.is_empty() {
            b.skel = scene.skeletons[o.skeleton?].clone();
        }
        let m = &o.mesh;
        let off = b.pos.len() as u32;
        let (j, w) = sw.to_fixed4();
        b.pos.extend_from_slice(m.positions());
        b.w.extend(j.into_iter().zip(w));
        for f in m.faces() {
            let vs: Vec<u32> = m.face_vertices(f).map(|v| v.index() as u32 + off).collect();
            for t in 1..vs.len().saturating_sub(1) {
                b.tris.push([vs[0], vs[t], vs[t + 1]]);
            }
        }
    }
    (!b.pos.is_empty()).then_some(b)
}

fn shell_summary(r: &meshforge::weights::WeightsReport) -> String {
    let mut m: std::collections::BTreeMap<String, (usize, usize)> = Default::default();
    for s in &r.shells {
        let e = m.entry(format!("{:?}/{:?}", s.role, s.method)).or_default();
        e.0 += 1;
        e.1 += s.vertices;
    }
    m.iter()
        .map(|(k, (n, v))| format!("{k}: {n} shells {v}v"))
        .collect::<Vec<_>>()
        .join(", ")
}

fn sample_paths(tiers: &[&str]) -> Vec<PathBuf> {
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../testdata/hlab");
    let Ok(rd) = std::fs::read_dir(&root) else {
        return Vec::new();
    };
    let mut dirs: Vec<PathBuf> = rd
        .filter_map(|d| d.ok())
        .map(|d| d.path())
        .filter(|p| p.is_dir())
        .collect();
    dirs.sort();
    let mut out = Vec::new();
    for d in dirs {
        for t in tiers {
            let p = d.join(format!("{t}.glb"));
            if p.exists() {
                out.push(p);
            }
        }
    }
    out
}

fn label(p: &Path) -> String {
    format!(
        "{}/{}",
        p.parent()
            .and_then(|d| d.file_name())
            .unwrap()
            .to_string_lossy(),
        p.file_stem().unwrap().to_string_lossy()
    )
}

/// Vertices that mix two fingers' joints while a finger dominates.
fn cross_finger(w: &[Influences4], s: &Skeleton) -> usize {
    let chains: Vec<Vec<usize>> = ["Thumb", "Index", "Middle", "Ring", "Pinky"]
        .iter()
        .flat_map(|f| ["Left", "Right"].map(|side| finger_chain(s, side, f)))
        .flatten()
        .map(|c| c[1..].to_vec())
        .collect();
    let chain_of = |j: u16| chains.iter().position(|c| c.contains(&(j as usize)));
    w.iter()
        .filter(|row| {
            chain_of(row.0[0]).is_some() && {
                let f: Vec<usize> = (0..4)
                    .filter(|&k| row.1[k] > 0.0)
                    .filter_map(|k| chain_of(row.0[k]))
                    .collect();
                f.windows(2).any(|p| p[0] != p[1])
            }
        })
        .count()
}

#[test]
fn hlab_samples_auto_weights() {
    let tiers: &[&str] = if cfg!(debug_assertions) {
        &["phone"]
    } else {
        &["phone", "game", "hero"]
    };
    let paths = sample_paths(tiers);
    let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../testdata/hlab");
    if paths.is_empty() {
        // A present but empty samples folder is a broken setup, not a skip.
        let present = std::fs::read_dir(&dir).is_ok_and(|mut d| d.next().is_some());
        assert!(!present, "{} exists but holds no hlab samples", dir.display());
        eprintln!("SKIP: testdata/hlab not found (run scripts/fetch-hlab-samples.sh)");
        return;
    }
    eprintln!("hlab: {} samples ({})", paths.len(), tiers.join(", "));
    eprintln!(
        "\n{:<26} {:>7} {:>7} {:>6} {:>8} | {:>9} {:>9} {:>9} {:>9} | {:>7} {:>7}",
        "sample (cut body + garments)",
        "tris",
        "verts",
        "unatt%",
        "ms",
        "A fist mn",
        "A fist av",
        "B fist mn",
        "B fist av",
        "A xfing",
        "B xfing"
    );
    let mut fails = Vec::new();
    for p in paths {
        let b = load(&std::fs::read(&p).unwrap()).unwrap();
        let idx = flat(&b.tris);
        let mesh = TriMeshRef::new(&b.pos, &idx);
        let t = Instant::now();
        // W6_FINGER_SMOOTH overrides `finger_smoothing` for diagnosis.
        let mut o = AutoWeightsOptions::default();
        if let Some(x) = std::env::var("W6_FINGER_SMOOTH").ok().and_then(|v| v.parse().ok()) {
            o.finger_smoothing = x;
        }
        if let Some(x) = std::env::var("W6_TIP_LAG").ok().and_then(|v| v.parse().ok()) {
            o.finger_tip_lag = x;
        }
        if let Some(x) = std::env::var("W6_DORSAL").ok().and_then(|v| v.parse().ok()) {
            o.finger_dorsal_shift = x;
        }
        if let Some(x) = std::env::var("W6_BLEND").ok().and_then(|v| v.parse().ok()) {
            o.finger_blend = x;
        }
        let out = auto_weights_with(&mesh, &b.skel, &o).unwrap();
        let ms = t.elapsed().as_secs_f64() * 1e3;
        check_rows(&out.weights, b.skel.len());
        let mut fist_a = (f32::INFINITY, 0f32);
        let mut fist_b = (f32::INFINITY, 0f32);
        for side in ["Left", "Right"] {
            let pose = posed(&b.skel, &fist_pose(&b.skel, side, 90.0));
            let a = knuckle_ratio(&b.pos, &b.w, &b.skel, side, &pose);
            let o = knuckle_ratio(&b.pos, &out.weights, &b.skel, side, &pose);
            fist_a = (fist_a.0.min(a.0), fist_a.1 + 0.5 * a.1);
            fist_b = (fist_b.0.min(o.0), fist_b.1 + 0.5 * o.1);
        }
        eprintln!(
            "{:<26} {:>7} {:>7} {:>6.1} {:>8.1} | {:>9.3} {:>9.3} {:>9.3} {:>9.3} | {:>7} {:>7}",
            label(&p),
            b.tris.len(),
            b.pos.len(),
            100.0 * out.report.unattached_vertices as f32 / b.pos.len() as f32,
            ms,
            fist_a.0,
            fist_a.1,
            fist_b.0,
            fist_b.1,
            cross_finger(&b.w, &b.skel),
            cross_finger(&out.weights, &b.skel),
        );
        eprintln!(
            "    shells: {}; timings {:?}",
            shell_summary(&out.report),
            out.report
                .timings_ms
                .iter()
                .map(|(n, t)| format!("{n} {t:.1}"))
                .collect::<Vec<_>>()
        );
        assert_eq!(cross_finger(&out.weights, &b.skel), 0, "{}", label(&p));
        // The dorsal knuckle shift keeps the fist above a 50/50 knuckle ring.
        // Per tier: hero hands (5–10 rings per phalanx) keep W6's fingertip
        // lag, which keeps the fingertips out of the hand in a fist (council
        // 4: 12–0; without it council 5 lost the game fists) at a cost of
        // ~0.01 of knuckle min there. hlab's own hero weights score 0.37.
        let gate = if label(&p).ends_with("/hero") { 0.71 } else { 0.72 };
        if fist_b.0 <= gate {
            fails.push(format!("{}: fist min {}", label(&p), fist_b.0));
        }
    }
    assert!(fails.is_empty(), "{fails:?}");
}

// ---------------------------------------------------------------- baseline

fn baseline_root() -> PathBuf {
    if let Some(p) = std::env::var_os("MESHFORGE_BASELINE") {
        return PathBuf::from(p);
    }
    std::env::var_os("HOME")
        .map(PathBuf::from)
        .unwrap_or_default()
        .join("NonCloud/PAZA/Projects/humanoid-lab/out/modelii-baseline")
}

/// Every `body.glb` (tier) and `body_full.glb` (the full-resolution exact
/// baseline) under `d`.
fn body_files(d: &Path, out: &mut Vec<PathBuf>) {
    let Ok(rd) = std::fs::read_dir(d) else { return };
    let mut e: Vec<PathBuf> = rd.filter_map(|x| x.ok()).map(|x| x.path()).collect();
    e.sort();
    for p in &e {
        if p.file_name()
            .is_some_and(|n| n == "body.glb" || n == "body_full.glb")
        {
            out.push(p.clone());
        }
    }
    for p in e {
        if p.is_dir() {
            body_files(&p, out);
        }
    }
}

/// A clip GLB next to the body (or one level up).
fn clip_glb(dir: &Path, root: &Path) -> Option<Glb> {
    let mut cands: Vec<PathBuf> = Vec::new();
    for d in [Some(dir), dir.parent().filter(|p| p.starts_with(root))]
        .into_iter()
        .flatten()
    {
        if let Ok(rd) = std::fs::read_dir(d) {
            let mut v: Vec<PathBuf> = rd
                .filter_map(|x| x.ok())
                .map(|x| x.path())
                .filter(|p| p.extension().is_some_and(|e| e == "glb"))
                .collect();
            v.sort();
            cands.extend(v);
        }
    }
    cands.into_iter().find_map(|p| {
        let g = Glb::parse(&std::fs::read(&p).ok()?)?;
        g.animation_names()
            .iter()
            .any(|a| a.starts_with("test_") || a == "grip_fist")
            .then_some(g)
    })
}

/// Posed world matrices per skeleton joint at 9 frames of clip `name`.
fn clip_frames(g: &Glb, name: &str, s: &Skeleton) -> Vec<Vec<Mat4>> {
    let names = g.animation_names();
    let Some(ai) = names.iter().position(|n| n == name) else {
        return Vec::new();
    };
    let dur = g.duration(ai).unwrap_or(0.0);
    let nodes = g.node_names();
    (0..9)
        .filter_map(|k| {
            let world = g.world_at(Some(ai), dur * k as f32 / 8.0)?;
            Some(
                s.bones
                    .iter()
                    .map(|b| {
                        nodes
                            .iter()
                            .position(|n| *n == b.name)
                            .map(|i| world[i])
                            .unwrap_or(b.bind)
                    })
                    .collect(),
            )
        })
        .collect()
}

#[test]
fn hlab_baseline_auto_weights() {
    let root = baseline_root();
    let mut files = Vec::new();
    body_files(&root, &mut files);
    if files.is_empty() {
        // MESHFORGE_BASELINE set but no bodies under it is a broken setup.
        assert!(
            std::env::var_os("MESHFORGE_BASELINE").is_none(),
            "MESHFORGE_BASELINE={} holds no hlab baseline bodies",
            root.display()
        );
        eprintln!(
            "SKIP: hlab baseline not found at {} (set MESHFORGE_BASELINE)",
            root.display()
        );
        return;
    }
    eprintln!("hlab baseline: {} bodies", files.len());
    // fist: hlab's test_fist_curl clip (it bends the fingers backwards, see
    // design doc §11); grip: the shipped grip_fist; sfist: a synthetic
    // 90° fist towards the palm. The knuckle metric masks the outer side of
    // whatever bend the pose makes.
    eprintln!(
        "\n{:<28} {:>3} | {:>6} {:>6} | {:>6} {:>6} | {:>6} {:>6} | {:>6} {:>6} | {:>6} {:>6} | {:>5} {:>6} | {:>6} {:>6}",
        "baseline body (uncut)", "", "bal mx", "balp95", "fistmn", "fistav", "gripmn", "gripav", "sfstmn", "sfstav", "twist", "dV%up", "islnd", "grad99", "ms", "unat%"
    );
    for file in files {
        let dir = file.parent().unwrap().to_path_buf();
        let lab = file
            .strip_prefix(&root)
            .unwrap_or(&file)
            .with_extension("")
            .display()
            .to_string();
        let Ok(bytes) = std::fs::read(&file) else {
            continue;
        };
        let Some(b) = load(&bytes) else { continue };
        let idx = flat(&b.tris);
        let t = Instant::now();
        // MESHFORGE_HEAT_C: explore the heat constant (default 1, [BP07]).
        let mut opts = AutoWeightsOptions::default();
        if let Some(c) = std::env::var("MESHFORGE_HEAT_C")
            .ok()
            .and_then(|x| x.parse().ok())
        {
            opts.heat_c = c;
        }
        let out = match auto_weights_with(&TriMeshRef::new(&b.pos, &idx), &b.skel, &opts) {
            Ok(o) => o,
            Err(e) => panic!("{lab}: {e}"),
        };
        let ms = t.elapsed().as_secs_f64() * 1e3;
        check_rows(&out.weights, b.skel.len());
        let clips = Glb::parse(&bytes)
            .filter(|g| g.animation_names().iter().any(|a| a.starts_with("test_")))
            .or_else(|| clip_glb(&dir, &root));
        let skin_tris: Vec<[u32; 3]> = {
            let wd = weld(&TriMeshRef::new(&b.pos, &idx), 1e-5);
            let sh = Shells::new(&wd.positions, &wd.tris);
            let s = sh.largest().unwrap();
            sh.shell_tris(s)
                .iter()
                .map(|&t| b.tris[wd.tri_src[t as usize] as usize])
                .collect()
        };
        let body_verts: usize = out
            .report
            .shells
            .iter()
            .filter(|s| s.role == meshforge::weights::ShellRole::Body)
            .map(|s| s.vertices)
            .sum();
        // "+c": hlab's corrective shapes on (tests/support/correctives.rs,
        // from hlab's CORRECTIVES.md), added in bind space before skinning.
        let corr = Glb::parse(&bytes).and_then(|g| correctives::Correctives::load(&g, &b.pos));
        // "C": Blender's automatic weights, when bench-blender/run_auto_weights.sh
        // has written them (local only).
        let comps: Vec<&str> = lab.split('/').collect();
        let tier = if comps.len() > 2 { comps[1] } else { "full" };
        let bl = blender_weights::load(comps[0], tier, &b.pos, &b.skel);
        let mut cols: Vec<(&str, &Vec<Influences4>, bool)> =
            vec![("A", &b.w, false), ("B", &out.weights, false)];
        if let Some(c) = &bl {
            cols.push(("C", &c.weights, false));
        }
        if corr.is_some() {
            cols.push(("A+c", &b.w, true));
            cols.push(("B+c", &out.weights, true));
            if let Some(c) = &bl {
                cols.push(("C+c", &c.weights, true));
            }
        }
        for (col, w, with_c) in cols {
            let src_at = |clip: &str, k: usize, pose: &[Mat4]| -> Vec<Point3> {
                match (&corr, clips.as_ref()) {
                    (Some(c), Some(g)) if with_c => c.morphed_at(g, clip, k, &b.skel, pose, &b.pos),
                    (Some(c), None) if with_c => c.rules_only(&b.skel, pose, &b.pos),
                    _ => b.pos.clone(),
                }
            };
            let worst = |clip: &str, f: &Metric, lower_is_worse: bool| -> (f32, f32) {
                let frames = clips
                    .as_ref()
                    .map(|g| clip_frames(g, clip, &b.skel))
                    .unwrap_or_default();
                let mut acc = if lower_is_worse {
                    (f32::INFINITY, f32::INFINITY)
                } else {
                    (0.0, 0.0)
                };
                for (k, pose) in frames.iter().enumerate() {
                    let src = src_at(clip, k, pose);
                    let v = f(&src, pose);
                    acc = if lower_is_worse {
                        (acc.0.min(v.0), acc.1.min(v.1))
                    } else {
                        (acc.0.max(v.0), acc.1.max(v.1))
                    };
                }
                if frames.is_empty() {
                    (f32::NAN, f32::NAN)
                } else {
                    acc
                }
            };
            let bal = worst(
                "test_arms_overhead",
                &|src, p| {
                    let l = shoulder_balloon_src(&b.pos, src, w, &b.skel, "Left", p);
                    let r = shoulder_balloon_src(&b.pos, src, w, &b.skel, "Right", p);
                    (l.0.max(r.0), l.1.max(r.1))
                },
                false,
            );
            let fist_of = |src: &[Point3], p: &[Mat4]| {
                let l = knuckle_ratio_src(&b.pos, src, w, &b.skel, "Left", p);
                let r = knuckle_ratio_src(&b.pos, src, w, &b.skel, "Right", p);
                (l.0.min(r.0), 0.5 * (l.1 + r.1))
            };
            let fist = worst("test_fist_curl", &fist_of, true);
            let grip = worst("grip_fist", &fist_of, true);
            let sfist = {
                let (pl, pr) = (
                    posed(&b.skel, &fist_pose(&b.skel, "Left", 90.0)),
                    posed(&b.skel, &fist_pose(&b.skel, "Right", 90.0)),
                );
                let rules = |p: &[Mat4]| match &corr {
                    Some(c) if with_c => c.rules_only(&b.skel, p, &b.pos),
                    _ => b.pos.clone(),
                };
                let l = knuckle_ratio_src(&b.pos, &rules(&pl), w, &b.skel, "Left", &pl);
                let r = knuckle_ratio_src(&b.pos, &rules(&pr), w, &b.skel, "Right", &pr);
                (l.0.min(r.0), 0.5 * (l.1 + r.1))
            };
            let twist = worst(
                "test_forearm_twist",
                &|src, p| {
                    let l = forearm_section_ratio_src(&b.pos, src, &b.tris, w, &b.skel, "Left", p);
                    let r = forearm_section_ratio_src(&b.pos, src, &b.tris, w, &b.skel, "Right", p);
                    (l.min(r), 0.0)
                },
                true,
            );
            // Volume change of the skin (the closed body shell; the fused
            // base layer is open). Signed: the frame with the largest |dV|.
            let dv = {
                let frames = clips
                    .as_ref()
                    .map(|g| clip_frames(g, "test_arms_overhead", &b.skel))
                    .unwrap_or_default();
                let mut best = f32::NAN;
                for (k, pose) in frames.iter().enumerate() {
                    let src = src_at("test_arms_overhead", k, pose);
                    let v = (100.0 * volume_change_src(&b.pos, &src, &skin_tris, w, &b.skel, pose))
                        as f32;
                    if best.is_nan() || v.abs() > best.abs() {
                        best = v;
                    }
                }
                (best, 0.0)
            };
            let (_, islands, _, g99) = rest_quality(&b.pos, &b.tris, w, &b.skel);
            eprintln!(
                "{:<28} {:>3} | {:>6.1} {:>6.1} | {:>6.3} {:>6.3} | {:>6.3} {:>6.3} | {:>6.3} {:>6.3} | {:>6.3} {:>6.2} | {:>5} {:>6.2} | {:>6} {:>6}",
                lab,
                col,
                1000.0 * bal.0,
                1000.0 * bal.1,
                fist.0,
                fist.1,
                grip.0,
                grip.1,
                sfist.0,
                sfist.1,
                twist.0,
                dv.0,
                islands,
                g99,
                if col == "B" { format!("{ms:.0}") } else { String::new() },
                if col == "B" {
                    // Of the body (heat) shell's welded vertices; the fused
                    // base layer is transferred, never attached.
                    format!("{:.1}", 100.0 * out.report.unattached_vertices as f32 / body_verts.max(1) as f32)
                } else {
                    String::new()
                },
            );
        }
        eprintln!("    shells: {}", shell_summary(&out.report));
    }
}
