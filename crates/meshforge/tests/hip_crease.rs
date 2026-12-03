//! hlab's squat acceptance check (hlab m40, 2026-11-29): in a deep squat
//! (both upper legs turned 90° about −x, knees bent 120°) the lower-belly
//! skin above the groin crease must stay with the torso, as under
//! MakeHuman's weights. hlab measured hero-man game skin v6633 (bind
//! [0.0213, 1.0044, 0.1342]) moving 129.4 mm under meshforge ea4a5ea
//! against 5.5 mm under MakeHuman's, LBS, correctives off, and the tee's
//! front hem (bind y 0.93–0.96, near the centre) 95 mm against 12 mm.
//!
//! Measured here, LBS on u8 weights, no correctives:
//! - `belly`: front skin (normal z > 0.5) with |x| < 0.5 × the hip joints'
//!   half-spacing, from the hip joints' height up 0.2 upper-leg lengths;
//! - `pubic`: the same front strip from 0.12 upper-leg lengths below the hip
//!   joints up to their height (the crease band, under the tee's hem);
//! - the named vertex (the bind point above, when a skin vertex lies within
//!   5 mm of it);
//! - `hem`: garment vertices (not the skin shell) in hlab's hem box, with
//!   hlab's helper rule (the nearest skin vertex's weights) when the body
//!   weights are ours, and as shipped otherwise.
//!
//! Per band: mean / max displacement in mm and the mean leg share (weight
//! on the upper legs and every joint below them).
//!
//! Bodies: hlab's report GLBs (`HIP_TEE_DIR`, default the modelii inbox
//! folder: `man-default-mh.glb` with MakeHuman's weights, `-mf.glb` with
//! meshforge ea4a5ea's), hlab's rc samples (`MESHFORGE_HLAB`, default
//! `testdata/hlab`) and hlab's baseline (`MESHFORGE_BASELINE`). All of it is
//! hlab data (never committed). Without any of it the test prints a note and
//! passes; with one of the variables set but no body there, it fails. Run
//! with `cargo test --release --features gltf --test hip_crease -- --nocapture`;
//! `HIP_TIERS=game,phone` limits the sample tiers (default all).
#![cfg(feature = "gltf")]
#![allow(clippy::needless_range_loop)]

mod common;
#[path = "support/gltf_anim.rs"]
mod gltf_anim;

use meshforge::io::gltf::{import_with, ImportOptions};
use meshforge::math::{cross, length, normalize, sub, Mat4};
use meshforge::weights::metrics::{fk, local_rotation_for_world_axis, skin_lbs};
use meshforge::weights::weld::{weld, Shells};
use meshforge::weights::{auto_weights_with, AutoWeightsOptions, Influences4, TriMeshRef};
use meshforge::{Point3, Skeleton};
use std::path::{Path, PathBuf};

/// hlab's named vertex on hero-man game (bind position).
const NAMED: Point3 = [0.0213, 1.0044, 0.1342];
/// hlab's tee hem box (hero-man): bind y, |x| and z ranges.
const HEM_Y: (f32, f32) = (0.93, 0.96);
const HEM_X: f32 = 0.04;
const HEM_Z: f32 = 0.13;

/// Gate on the correctives preset and the default: belly mean and the named
/// vertex within this many mm of MakeHuman's (hlab: "within a few mm").
const GATE_MM: f32 = 8.0;
/// The crowd tier's band is 2–9 vertices on triangles a hand wide, so one
/// vertex's 0.05 of leg weight moves its mean by 7 mm: it gets this gate
/// instead (measured worst: person-1113-00 crowd, 10.7 mm vs 2.5; 134 mm
/// with the crease off).
const GATE_MM_CROWD: f32 = 12.0;

struct Body {
    name: String,
    pos: Vec<Point3>,
    tris: Vec<[u32; 3]>,
    weights: Vec<Influences4>,
    skel: Skeleton,
    /// Input vertices on the skin: the `skin` material, else the largest
    /// welded shell.
    skin: Vec<bool>,
    /// Hero-man bodies carry hlab's named vertex and hem.
    hero_man: bool,
    glb: Vec<u8>,
}

fn load(name: &str, bytes: &[u8]) -> Body {
    let (scene, _) = import_with(bytes, &ImportOptions::default(), None).unwrap();
    let o = scene
        .objects
        .iter()
        .find(|o| o.mesh.skin_weights().is_some())
        .unwrap();
    let skel = scene.skeletons[o.skeleton.unwrap()].clone();
    let m = &o.mesh;
    let (j, w) = m.skin_weights().unwrap().to_fixed4();
    let mut tris = Vec::new();
    for f in m.faces() {
        let vs: Vec<u32> = m.face_vertices(f).map(|v| v.index() as u32).collect();
        for t in 1..vs.len() - 1 {
            tris.push([vs[0], vs[t], vs[t + 1]]);
        }
    }
    let pos = m.positions().to_vec();
    // The skin: the `skin` material's faces when the file names one (hlab's
    // shipped files cut the skin into several shells under the clothes),
    // else the largest welded shell (the baseline's uncut skin).
    let mats = meshforge::io::gltf::read_materials(bytes).unwrap_or_default();
    let skin_mat = mats.iter().position(|x| x.name == "skin").filter(|_| mats.len() > 1);
    let mut skin = vec![false; pos.len()];
    if let (Some(k), Some(layer)) = (
        skin_mat,
        m.attr(meshforge::AttrDomain::Face, "material").and_then(|a| a.as_i32()),
    ) {
        for f in m.faces() {
            if layer[f.index()] == k as i32 {
                for v in m.face_vertices(f) {
                    skin[v.index()] = true;
                }
            }
        }
    } else {
        let idx = common::flat(&tris);
        let wd = weld(&TriMeshRef::new(&pos, &idx), 1e-5);
        let sh = Shells::new(&wd.positions, &wd.tris);
        let big = sh.largest().unwrap() as u32;
        for (t, &src) in wd.tri_src.iter().enumerate() {
            if sh.tri_shell[t] == big {
                for &v in &tris[src as usize] {
                    skin[v as usize] = true;
                }
            }
        }
    }
    Body {
        name: name.to_string(),
        pos,
        tris,
        weights: j.into_iter().zip(w).collect(),
        skel,
        skin,
        hero_man: name.contains("man") && !name.contains("woman"),
        glb: bytes.to_vec(),
    }
}

/// A joint by any of hlab's two naming schemes (`LeftUpLeg` / `LeftUpperLeg`).
fn joint(s: &Skeleton, names: &[&str]) -> Option<usize> {
    names.iter().find_map(|n| common::humanoid::find(s, n))
}

fn jp(s: &Skeleton, j: usize) -> Point3 {
    let m = &s.bones[j].bind;
    [m[12], m[13], m[14]]
}

struct Legs {
    up: [usize; 2],
    low: [usize; 2],
    /// Joints at or below either upper leg.
    in_leg: Vec<bool>,
}

fn legs(s: &Skeleton) -> Option<Legs> {
    let up = [
        joint(s, &["LeftUpLeg", "LeftUpperLeg"])?,
        joint(s, &["RightUpLeg", "RightUpperLeg"])?,
    ];
    let low = [
        joint(s, &["LeftLeg", "LeftLowerLeg"])?,
        joint(s, &["RightLeg", "RightLowerLeg"])?,
    ];
    let in_leg = (0..s.len())
        .map(|j| {
            let mut x = Some(j);
            while let Some(y) = x {
                if up.contains(&y) {
                    return true;
                }
                x = s.bones[y].parent.map(|p| p as usize);
            }
            false
        })
        .collect();
    Some(Legs { up, low, in_leg })
}

/// hlab's far_squat_side legs: upper legs 90° about −x, knees 120° about +x.
fn squat(s: &Skeleton, l: &Legs) -> Vec<Mat4> {
    let mut local: Vec<Option<Mat4>> = vec![None; s.len()];
    for k in 0..2 {
        local[l.up[k]] = Some(local_rotation_for_world_axis(
            s,
            l.up[k],
            [-1.0, 0.0, 0.0],
            90f32.to_radians(),
        ));
        local[l.low[k]] = Some(local_rotation_for_world_axis(
            s,
            l.low[k],
            [1.0, 0.0, 0.0],
            120f32.to_radians(),
        ));
    }
    fk(s, &local)
}

fn normals(pos: &[Point3], tris: &[[u32; 3]], skin: &[bool]) -> Vec<Point3> {
    let mut n = vec![[0f32; 3]; pos.len()];
    for t in tris {
        if !t.iter().all(|&v| skin[v as usize]) {
            continue;
        }
        let [a, b, c] = t.map(|i| pos[i as usize]);
        let f = cross(sub(b, a), sub(c, a));
        for &v in t {
            for k in 0..3 {
                n[v as usize][k] += f[k];
            }
        }
    }
    n.into_iter()
        .map(|x| if length(x) > 0.0 { normalize(x) } else { x })
        .collect()
}

/// (belly, pubic) skin vertex lists.
fn bands(b: &Body, l: &Legs) -> (Vec<usize>, Vec<usize>) {
    let s = &b.skel;
    let (lu, ru) = (jp(s, l.up[0]), jp(s, l.up[1]));
    let hw = 0.5 * (lu[0] - ru[0]).abs();
    let cx = 0.5 * (lu[0] + ru[0]);
    let hy = 0.5 * (lu[1] + ru[1]);
    let len = length(sub(jp(s, l.low[0]), lu));
    let n = normals(&b.pos, &b.tris, &b.skin);
    let (mut belly, mut pubic) = (Vec::new(), Vec::new());
    for v in 0..b.pos.len() {
        let p = b.pos[v];
        if !b.skin[v] || n[v][2] <= 0.5 || (p[0] - cx).abs() >= 0.5 * hw {
            continue;
        }
        let dy = p[1] - hy;
        if (0.0..0.2 * len).contains(&dy) {
            belly.push(v);
        } else if (-0.12 * len..0.0).contains(&dy) {
            pubic.push(v);
        }
    }
    (belly, pubic)
}

fn wsum(r: &Influences4, f: impl Fn(usize) -> bool) -> f32 {
    (0..4)
        .filter(|&k| r.1[k] > 0.0 && f(r.0[k] as usize))
        .map(|k| r.1[k])
        .sum()
}

#[derive(Clone, Copy, Default)]
struct Band {
    n: usize,
    mean: f32,
    max: f32,
    leg: f32,
}

fn band(ids: &[usize], disp: &[f32], w: &[Influences4], l: &Legs) -> Band {
    if ids.is_empty() {
        return Band::default();
    }
    let n = ids.len() as f32;
    Band {
        n: ids.len(),
        mean: ids.iter().map(|&v| disp[v]).sum::<f32>() / n,
        max: ids.iter().map(|&v| disp[v]).fold(0.0, f32::max),
        leg: ids.iter().map(|&v| wsum(&w[v], |j| l.in_leg[j])).sum::<f32>() / n,
    }
}

fn nearest(pos: &[Point3], mask: &[bool], p: Point3) -> Option<(usize, f32)> {
    (0..pos.len())
        .filter(|&v| mask[v])
        .map(|v| (v, length(sub(pos[v], p))))
        .min_by(|a, b| a.1.total_cmp(&b.1))
}

/// One weight set's numbers on a body.
struct Row {
    belly: Band,
    pubic: Band,
    named: Option<f32>,
    hem: Option<(usize, f32, f32)>,
}

/// `helpers`: garment rows take the nearest skin vertex's weights (hlab's
/// helper rule); otherwise the given rows are used as they are.
fn measure(b: &Body, l: &Legs, w: &[Influences4], helpers: bool) -> Row {
    let pose = squat(&b.skel, l);
    let mut rows = w.to_vec();
    let hem: Vec<usize> = (0..b.pos.len())
        .filter(|&v| {
            let p = b.pos[v];
            b.hero_man
                && !b.skin[v]
                && (HEM_Y.0..=HEM_Y.1).contains(&p[1])
                && p[0].abs() < HEM_X
                && p[2] > HEM_Z
        })
        .collect();
    if helpers {
        for &v in &hem {
            if let Some((s, _)) = nearest(&b.pos, &b.skin, b.pos[v]) {
                rows[v] = w[s];
            }
        }
    }
    let posed = skin_lbs(&b.pos, &rows, &b.skel, &pose);
    let disp: Vec<f32> = (0..b.pos.len())
        .map(|v| 1e3 * length(sub(posed[v], b.pos[v])))
        .collect();
    let (be, pu) = bands(b, l);
    let named = b
        .hero_man
        .then(|| nearest(&b.pos, &b.skin, NAMED))
        .flatten()
        .filter(|&(_, d)| d < 0.005)
        .map(|(v, _)| disp[v]);
    let hem = (!hem.is_empty()).then(|| {
        let n = hem.len() as f32;
        (
            hem.len(),
            hem.iter().map(|&v| disp[v]).sum::<f32>() / n,
            hem.iter().map(|&v| disp[v]).fold(0.0, f32::max),
        )
    });
    Row {
        belly: band(&be, &disp, &rows, l),
        pubic: band(&pu, &disp, &rows, l),
        named,
        hem,
    }
}

fn fmt(r: &Row) -> String {
    let b = |x: &Band| format!("{:5.1} / {:5.1} mm leg {:.2}", x.mean, x.max, x.leg);
    let mut s = format!("belly {}  pubic {}", b(&r.belly), b(&r.pubic));
    if let Some(n) = r.named {
        s += &format!("  v6633 {n:5.1} mm");
    }
    if let Some((n, m, x)) = r.hem {
        s += &format!("  hem({n}) {m:5.1} / {x:5.1} mm");
    }
    s
}

fn env_dir(var: &str, default: PathBuf) -> (PathBuf, bool) {
    match std::env::var_os(var) {
        Some(p) => (PathBuf::from(p), true),
        None => (default, false),
    }
}

fn home() -> PathBuf {
    PathBuf::from(std::env::var_os("HOME").unwrap_or_default())
}

/// (reference body with MakeHuman's / hlab's weights, ea4a5ea's weights
/// matched onto it if known).
fn bodies() -> Vec<(Body, Option<Vec<Influences4>>)> {
    let mut out = Vec::new();
    let read = |p: &Path| std::fs::read(p).ok();
    // hlab's report GLBs.
    let (tee, tee_set) = env_dir(
        "HIP_TEE_DIR",
        home().join("k2-agents/modelii/.k2/inbox/hlab-tee-poke-numbers-squat-belly-on-the-thigh-our-helpers-twist-sleeve-lag.files"),
    );
    let mut n_tee = 0;
    if let Some(mh) = read(&tee.join("man-default-mh.glb")) {
        let mh = load("report hero-man game (MH)", &mh);
        let mf = read(&tee.join("man-default-mf.glb")).map(|bytes| {
            let mf = load("mf", &bytes);
            (0..mh.pos.len())
                .map(|v| match nearest(&mf.pos, &mf.skin, mh.pos[v]) {
                    Some((u, d)) if mh.skin[v] && d < 2e-4 => mf.weights[u],
                    _ => ([0; 4], [0.0; 4]),
                })
                .collect::<Vec<_>>()
        });
        out.push((mh, mf));
        n_tee += 1;
    }
    eprintln!("hip_crease: {n_tee} report bodies from {}", tee.display());
    assert!(!tee_set || n_tee > 0, "HIP_TEE_DIR has no man-default-mh.glb");
    // rc samples.
    let (hl, hl_set) = env_dir(
        "MESHFORGE_HLAB",
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../testdata/hlab"),
    );
    let tiers: Vec<String> = std::env::var("HIP_TIERS")
        .unwrap_or_else(|_| "crowd,phone,game,mobile,hero".into())
        .split(',')
        .map(str::to_string)
        .collect();
    let mut n_hl = 0;
    for who in ["hero-man", "hero-woman", "person-1113-00", "person-1113-01"] {
        for t in &tiers {
            if let Some(bytes) = read(&hl.join(who).join(format!("{t}.glb"))) {
                out.push((load(&format!("sample {who} {t}"), &bytes), None));
                n_hl += 1;
            }
        }
    }
    eprintln!("hip_crease: {n_hl} rc sample bodies from {}", hl.display());
    assert!(!hl_set || n_hl > 0, "MESHFORGE_HLAB has no sample GLB");
    // Baseline (uncut skin plus the fused base layer).
    let (bl, bl_set) = env_dir(
        "MESHFORGE_BASELINE",
        home().join("NonCloud/PAZA/Projects/humanoid-lab/out/modelii-baseline"),
    );
    let mut n_bl = 0;
    for who in ["hero-man", "hero-woman"] {
        for (t, f) in [
            ("phone", "phone/body.glb"),
            ("game", "game/body.glb"),
            ("full", "body_full.glb"),
        ] {
            if !tiers.iter().any(|x| x == t) && !(t == "full" && tiers.iter().any(|x| x == "hero"))
            {
                continue;
            }
            if let Some(bytes) = read(&bl.join(who).join(f)) {
                let mut b = load(&format!("baseline {who} {t}"), &bytes);
                b.hero_man = false; // no tee in the baseline
                out.push((b, None));
                n_bl += 1;
            }
        }
    }
    eprintln!("hip_crease: {n_bl} baseline bodies from {}", bl.display());
    assert!(!bl_set || n_bl > 0, "MESHFORGE_BASELINE has no body");
    out
}

#[test]
fn squat_belly_stays_on_torso() {
    let bs = bodies();
    if bs.is_empty() {
        eprintln!("hip_crease: no hlab data; skipped");
        return;
    }
    let mut fails = Vec::new();
    for (b, mf) in &bs {
        let Some(l) = legs(&b.skel) else {
            fails.push(format!("{}: no legs found", b.name));
            continue;
        };
        let idx = common::flat(&b.tris);
        let mesh = TriMeshRef::new(&b.pos, &idx);
        let reference = measure(b, &l, &b.weights, false);
        eprintln!("{} [{} / {} band verts]", b.name, reference.belly.n, reference.pubic.n);
        eprintln!("  MakeHuman/hlab  {}", fmt(&reference));
        if let Some(mf) = mf {
            eprintln!("  ea4a5ea (file)  {}", fmt(&measure(b, &l, mf, true)));
        }
        let off = AutoWeightsOptions {
            hip_crease: false,
            ..AutoWeightsOptions::default()
        };
        let w = auto_weights_with(&mesh, &b.skel, &off).unwrap().weights;
        eprintln!("  crease off      {}", fmt(&measure(b, &l, &w, true)));
        for (label, o) in [
            ("default", AutoWeightsOptions::default()),
            ("preset ", AutoWeightsOptions::for_correctives_runtime()),
        ] {
            let w = auto_weights_with(&mesh, &b.skel, &o).unwrap().weights;
            let r = measure(b, &l, &w, true);
            eprintln!("  {label}         {}", fmt(&r));
            let gate = if b.name.ends_with(" crowd") { GATE_MM_CROWD } else { GATE_MM };
            let tol = |ours: f32, mh: f32| ours <= mh + gate;
            if !tol(r.belly.mean, reference.belly.mean) {
                fails.push(format!(
                    "{} {label}: belly mean {:.1} mm vs {:.1}",
                    b.name, r.belly.mean, reference.belly.mean
                ));
            }
            if let (Some(a), Some(m)) = (r.named, reference.named) {
                if !tol(a, m) {
                    fails.push(format!("{} {label}: v6633 {a:.1} mm vs {m:.1}", b.name));
                }
            }
        }
    }
    assert!(fails.is_empty(), "squat belly: {fails:#?}");
}


// ------------------------------------------------------------ bend tests

/// A pose: (joint, world axis, degrees) on the bind skeleton.
fn pose_of(s: &Skeleton, rots: &[(usize, [f32; 3], f32)]) -> Vec<Mat4> {
    let mut local: Vec<Option<Mat4>> = vec![None; s.len()];
    for &(j, axis, deg) in rots {
        let r = local_rotation_for_world_axis(s, j, axis, deg.to_radians());
        local[j] = Some(match local[j] {
            Some(m) => meshforge::math::mat4_mul(&m, &r),
            None => r,
        });
    }
    fk(s, &local)
}

/// The lower-body bend tests: synthetic poses on the bind skeleton plus the
/// worst frame of hlab's walk / run / jump clips (baseline files only: the
/// shipped files are meshopt-compressed).
fn bend_poses(b: &Body, l: &Legs) -> Vec<(String, Vec<Vec<Mat4>>)> {
    let s = &b.skel;
    let (ul, ur, kl, kr) = (l.up[0], l.up[1], l.low[0], l.low[1]);
    let (fwd, back, out_l) = ([-1.0, 0.0, 0.0], [1.0, 0.0, 0.0], [0.0, 0.0, 1.0]);
    let mut out: Vec<(String, Vec<Vec<Mat4>>)> = [
        ("hipflex90", vec![(ul, fwd, 90.0)]),
        ("kick110", vec![(ul, fwd, 110.0)]),
        ("backkick30", vec![(ul, back, 30.0)]),
        ("sidekick60", vec![(ul, out_l, 60.0)]),
        ("knee120", vec![(kl, back, 120.0)]),
        ("sit", vec![(ul, fwd, 90.0), (ur, fwd, 90.0), (kl, back, 90.0), (kr, back, 90.0)]),
        ("squat", vec![(ul, fwd, 90.0), (ur, fwd, 90.0), (kl, back, 120.0), (kr, back, 120.0)]),
        ("deepsquat", vec![(ul, fwd, 120.0), (ur, fwd, 120.0), (kl, back, 140.0), (kr, back, 140.0)]),
    ]
    .into_iter()
    .map(|(n, r)| (n.to_string(), vec![pose_of(s, &r)]))
    .collect();
    if let Some(g) = gltf_anim::Glb::parse(&b.glb) {
        let names = g.animation_names();
        let nodes = g.node_names();
        for clip in ["walk", "run", "jump"] {
            let Some(ai) = names.iter().position(|n| n == clip) else {
                continue;
            };
            let dur = g.duration(ai).unwrap_or(0.0);
            let frames: Vec<Vec<Mat4>> = (0..9)
                .filter_map(|k| {
                    let world = g.world_at(Some(ai), dur * k as f32 / 8.0)?;
                    Some(
                        s.bones
                            .iter()
                            .map(|bn| {
                                nodes
                                    .iter()
                                    .position(|n| *n == bn.name)
                                    .map(|i| world[i])
                                    .unwrap_or(bn.bind)
                            })
                            .collect(),
                    )
                })
                .collect();
            if !frames.is_empty() {
                out.push((format!("clip {clip}"), frames));
            }
        }
    }
    out
}

/// Lower-body metrics of one weight set at one pose (worst over frames):
/// - `ridge`: skin edges in the region whose dihedral grows by more than 40°;
/// - `estr`: region edges stretched over 1.5× or under 0.5×;
/// - `crum`: region triangles under 15 % of their rest area;
/// - `butt` / `groin`: smallest ratio of posed to rest distance from the
///   (posed) hip joint over the back / front skin within 0.5 upper-leg
///   lengths of a hip joint (the buttock flattening, the crease pinching);
/// - `dV`: whole-skin volume change in % (uncut skins only).
#[derive(Clone, Copy, Default)]
struct Bend {
    ridge: usize,
    estr: usize,
    crum: usize,
    butt: f32,
    groin: f32,
    dv: f64,
}

/// An edge (vertex, vertex) and its two faces (indices into `Region::tris`)
/// when it has exactly two.
type Edge = (u32, u32, Option<(usize, usize)>);

struct Region {
    tris: Vec<[u32; 3]>,
    edges: Vec<Edge>,
    /// (vertex, hip joint, back?)
    near_hip: Vec<(usize, usize, bool)>,
    closed: bool,
}

fn region(b: &Body, l: &Legs) -> Region {
    let s = &b.skel;
    let hip = [jp(s, l.up[0]), jp(s, l.up[1])];
    let len = length(sub(jp(s, l.low[0]), hip[0]));
    let y_hi = hip[0][1] + 0.3 * len;
    let y_lo = jp(s, l.low[0])[1] - 0.15 * len;
    let inr = |v: u32| {
        let p = b.pos[v as usize];
        b.skin[v as usize] && p[1] <= y_hi && p[1] >= y_lo && p[0].abs() < 0.6 * len
    };
    let tris: Vec<[u32; 3]> = b
        .tris
        .iter()
        .copied()
        .filter(|t| t.iter().all(|&v| inr(v)))
        .collect();
    let mut map: std::collections::HashMap<(u32, u32), Vec<usize>> = Default::default();
    for (i, t) in tris.iter().enumerate() {
        for k in 0..3 {
            let (a, c) = (t[k], t[(k + 1) % 3]);
            map.entry((a.min(c), a.max(c))).or_default().push(i);
        }
    }
    let mut edges: Vec<Edge> = map
        .into_iter()
        .map(|((a, c), f)| (a, c, (f.len() == 2).then(|| (f[0], f[1]))))
        .collect();
    edges.sort_unstable_by_key(|e| (e.0, e.1));
    let mut near_hip = Vec::new();
    for v in 0..b.pos.len() {
        if !b.skin[v] {
            continue;
        }
        for (k, h) in hip.iter().enumerate() {
            let d = sub(b.pos[v], *h);
            // Own side of the body only.
            if length(d) < 0.5 * len && d[0] * h[0] >= -0.02 * len {
                near_hip.push((v, l.up[k], d[2] < 0.0));
            }
        }
    }
    // Closed when every edge of the whole skin has two faces.
    let mut all: std::collections::HashMap<(u32, u32), u32> = Default::default();
    for t in b.tris.iter().filter(|t| t.iter().all(|&v| b.skin[v as usize])) {
        for k in 0..3 {
            let (a, c) = (t[k], t[(k + 1) % 3]);
            *all.entry((a.min(c), a.max(c))).or_default() += 1;
        }
    }
    let closed = !all.is_empty() && all.values().all(|&c| c == 2);
    Region {
        tris,
        edges,
        near_hip,
        closed,
    }
}

fn tri_normal(p: &[Point3], t: [u32; 3]) -> (Point3, f32) {
    let [a, b, c] = t.map(|i| p[i as usize]);
    let n = cross(sub(b, a), sub(c, a));
    let l = length(n);
    (if l > 0.0 { n.map(|x| x / l) } else { n }, 0.5 * l)
}

fn bend(b: &Body, r: &Region, w: &[Influences4], frames: &[Vec<Mat4>]) -> Bend {
    let skin_tris: Vec<[u32; 3]> = b
        .tris
        .iter()
        .copied()
        .filter(|t| t.iter().all(|&v| b.skin[v as usize]))
        .collect();
    let v0 = meshforge::weights::metrics::volume(&b.pos, &skin_tris);
    let rest: Vec<(Point3, f32)> = r.tris.iter().map(|&t| tri_normal(&b.pos, t)).collect();
    let mut out = Bend {
        butt: f32::INFINITY,
        groin: f32::INFINITY,
        ..Default::default()
    };
    for pose in frames {
        let q = skin_lbs(&b.pos, w, &b.skel, pose);
        let now: Vec<(Point3, f32)> = r.tris.iter().map(|&t| tri_normal(&q, t)).collect();
        let (mut ridge, mut estr) = (0, 0);
        for &(a, c, f) in &r.edges {
            let l0 = length(sub(b.pos[a as usize], b.pos[c as usize]));
            let l1 = length(sub(q[a as usize], q[c as usize]));
            if l0 > 0.0 && (l1 > 1.5 * l0 || l1 < 0.5 * l0) {
                estr += 1;
            }
            if let Some((f0, f1)) = f {
                let ang = |x: Point3, y: Point3| {
                    (x[0] * y[0] + x[1] * y[1] + x[2] * y[2]).clamp(-1.0, 1.0).acos()
                };
                let d0 = ang(rest[f0].0, rest[f1].0);
                let d1 = ang(now[f0].0, now[f1].0);
                if d1 - d0 > 40f32.to_radians() {
                    ridge += 1;
                }
            }
        }
        let crum = rest
            .iter()
            .zip(&now)
            .filter(|(r0, r1)| r0.1 > 0.0 && r1.1 < 0.15 * r0.1)
            .count();
        let (mut butt, mut groin) = (f32::INFINITY, f32::INFINITY);
        for &(v, j, is_back) in &r.near_hip {
            let h0 = jp(&b.skel, j);
            let h1 = [pose[j][12], pose[j][13], pose[j][14]];
            let d0 = length(sub(b.pos[v], h0));
            if d0 <= 0.0 {
                continue;
            }
            let ratio = length(sub(q[v], h1)) / d0;
            if is_back {
                butt = butt.min(ratio);
            } else {
                groin = groin.min(ratio);
            }
        }
        let dv = if r.closed && v0.abs() > 0.0 {
            100.0 * (meshforge::weights::metrics::volume(&q, &skin_tris) / v0 - 1.0)
        } else {
            0.0
        };
        out.ridge = out.ridge.max(ridge);
        out.estr = out.estr.max(estr);
        out.crum = out.crum.max(crum);
        out.butt = out.butt.min(butt);
        out.groin = out.groin.min(groin);
        if dv.abs() > out.dv.abs() {
            out.dv = dv;
        }
    }
    out
}

fn fmt_bend(x: &Bend) -> String {
    format!(
        "ridge {:3} estr {:3} crum {:3} butt {:.3} groin {:.3} dV {:+.2}%",
        x.ridge, x.estr, x.crum, x.butt, x.groin, x.dv
    )
}

/// The hip crease pass against the other lower-body bend tests (hip flex,
/// kick, back and side kick, knee, sit, squat, deep squat, hlab's walk /
/// run / jump clips): no metric worse than both the pass-off weights and
/// MakeHuman's by more than a small slack, numbers printed per body and pose.
/// Also checks that the pass is local: every row outside the pelvis and the
/// top of the thighs (bind height above 0.6 upper-leg lengths below the hip
/// joints, within 0.9 lengths of the midline), the hands and fingers among
/// them, is bit-identical with the pass on and off.
#[test]
fn hip_crease_bend_tests() {
    let bs = bodies();
    if bs.is_empty() {
        eprintln!("hip_crease: no hlab data; skipped");
        return;
    }
    let mut fails = Vec::new();
    for (b, _) in &bs {
        let Some(l) = legs(&b.skel) else {
            fails.push(format!("{}: no legs found", b.name));
            continue;
        };
        let idx = common::flat(&b.tris);
        let mesh = TriMeshRef::new(&b.pos, &idx);
        let off_opts = AutoWeightsOptions {
            hip_crease: false,
            ..AutoWeightsOptions::default()
        };
        let off = auto_weights_with(&mesh, &b.skel, &off_opts).unwrap().weights;
        let on = auto_weights_with(&mesh, &b.skel, &AutoWeightsOptions::default())
            .unwrap()
            .weights;
        let pre = auto_weights_with(&mesh, &b.skel, &AutoWeightsOptions::for_correctives_runtime())
            .unwrap()
            .weights;
        // Locality.
        let s = &b.skel;
        let hip = jp(s, l.up[0]);
        let len = length(sub(jp(s, l.low[0]), hip));
        let (mut changed, mut outside, mut out_max) = (0, 0, 0.0f32);
        for v in 0..b.pos.len() {
            let p = b.pos[v];
            let away = p[1] < hip[1] - 0.6 * len || p[0].abs() > 0.9 * len;
            if away {
                out_max = out_max.max(common::row_delta(&on[v], &off[v]));
            }
            if common::row_changed(&on[v], &off[v]) {
                changed += 1;
                if away {
                    outside += 1;
                }
            }
        }
        let pre_diff = (0..b.pos.len())
            .filter(|&v| {
                let p = b.pos[v];
                p[1] < hip[1] + 0.3 * len && p[1] > hip[1] - 0.6 * len && p[0].abs() < 0.6 * len
            })
            .filter(|&v| pre[v] != on[v])
            .count();
        eprintln!(
            "{}: hip crease changed {changed} rows, {outside} outside the pelvis (largest difference there {out_max:.1e}); preset differs from default on {pre_diff} lower-body rows",
            b.name
        );
        if outside > 0 {
            fails.push(format!("{}: {outside} rows changed outside the pelvis", b.name));
        }
        let r = region(b, &l);
        for (pose, frames) in bend_poses(b, &l) {
            let (m, o, n) = (
                bend(b, &r, &b.weights, &frames),
                bend(b, &r, &off, &frames),
                bend(b, &r, &on, &frames),
            );
            eprintln!("{} {pose}", b.name);
            eprintln!("  MakeHuman/hlab {}", fmt_bend(&m));
            eprintln!("  before         {}", fmt_bend(&o));
            eprintln!("  after          {}", fmt_bend(&n));
            // Gated: the silhouette ratios and the volume, against the worse
            // of the pass-off weights and MakeHuman's. Fold counts (ridge,
            // estr, crum) are gated loosely: a crease that stays at the
            // groin folds there, where the pass-off weights dragged the belly
            // down instead (design §16 has the numbers).
            let worse_n = |a: usize, x: usize, y: usize| a > 2 * x.max(y) + 10;
            let worse_r = |a: f32, x: f32, y: f32| a < x.min(y) - 0.02;
            for (what, bad) in [
                ("ridge", worse_n(n.ridge, o.ridge, m.ridge)),
                ("estr", worse_n(n.estr, o.estr, m.estr)),
                ("crum", worse_n(n.crum, o.crum, m.crum)),
                ("butt", worse_r(n.butt, o.butt, m.butt)),
                ("groin", worse_r(n.groin, o.groin, m.groin)),
                ("dV", n.dv.abs() > o.dv.abs().max(m.dv.abs()) + 1.5),
            ] {
                if bad {
                    fails.push(format!("{} {pose}: {what} regressed", b.name));
                }
            }
        }
    }
    assert!(fails.is_empty(), "hip crease bend tests: {fails:#?}");
}

/// Leg share by axial position along the left upper leg (s, cm from the hip
/// joint, + down the leg) and side, MakeHuman's (the file) vs ours, with
/// the pass off and on (`HIP_GLB=<body.glb>`).
#[test]
#[ignore]
fn hip_diag_map() {
    let p = std::env::var("HIP_GLB").expect("HIP_GLB");
    let b = load("diag", &std::fs::read(p).unwrap());
    let l = legs(&b.skel).unwrap();
    let idx = common::flat(&b.tris);
    let mesh = TriMeshRef::new(&b.pos, &idx);
    let off_opts = AutoWeightsOptions {
        hip_crease: false,
        ..AutoWeightsOptions::default()
    };
    let off = auto_weights_with(&mesh, &b.skel, &off_opts).unwrap().weights;
    let on = auto_weights_with(&mesh, &b.skel, &AutoWeightsOptions::default())
        .unwrap()
        .weights;
    let j = jp(&b.skel, l.up[0]);
    let u = normalize(sub(jp(&b.skel, l.low[0]), j));
    let leg = |w: &Influences4| wsum(w, |k| l.in_leg[k]);
    let mut tab = std::collections::BTreeMap::new();
    for v in 0..b.pos.len() {
        if !b.skin[v] || b.pos[v][0] < 0.0 {
            continue;
        }
        let d = sub(b.pos[v], j);
        let s = meshforge::math::dot(d, u);
        if !(-0.12..0.16).contains(&s) {
            continue;
        }
        let r = sub(d, u.map(|c| c * s));
        if length(r) > 0.25 {
            continue;
        }
        let side = if r[2].abs() > r[0].abs() {
            if r[2] > 0.0 {
                "front"
            } else {
                "back"
            }
        } else if r[0] > 0.0 {
            "lat"
        } else {
            "med"
        };
        let sb = (s * 100.0 / 2.0).floor() as i32 * 2;
        let e = tab.entry((side, sb)).or_insert((0usize, 0f32, 0f32, 0f32));
        e.0 += 1;
        e.1 += leg(&b.weights[v]);
        e.2 += leg(&off[v]);
        e.3 += leg(&on[v]);
    }
    for ((side, sb), (n, a, o, x)) in tab {
        let n2 = n as f32;
        eprintln!(
            "{side:5} s {sb:+3}..{:+3} cm  n {n:3}  leg: MH {:.2}  off {:.2}  on {:.2}",
            sb + 2,
            a / n2,
            o / n2,
            x / n2
        );
    }
}
