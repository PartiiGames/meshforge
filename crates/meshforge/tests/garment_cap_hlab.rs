//! Garment transfer at the sleeve ends on hlab data (design §15). hlab's
//! data is all-rights-reserved and never committed. Numbers only, printed
//! to stderr; nothing here renders or writes a mesh (owner's clothing rule).
//!
//! Run with
//! `cargo test --release --features gltf --test garment_cap_hlab -- --ignored --nocapture`.
//!
//! Data: hlab's baseline (`MESHFORGE_BASELINE`, default
//! `~/NonCloud/PAZA/Projects/humanoid-lab/out/modelii-baseline/`): per tier
//! `body.glb` (uncut skin, base layer fused) and one GLB per library garment
//! with hlab's weights. When `MESHFORGE_BASELINE` is set and holds no body
//! with a garment, the test fails; unset and absent, it skips.
//!
//! Per body: our body weights (`auto_weights_with`, default), the skin (the
//! largest welded shell) as the transfer source. Per garment, columns:
//! - `A` hlab's own garment weights (skin posed with hlab's body weights);
//! - `P` plain `TransferOptions::default()` (what hlab ran on ea4a5ea);
//! - `L` plain + `loose_blend` 1.0;
//! - `C` plain + `cuff_cap` 0.45 only;
//! - `G` `TransferOptions::for_garments` (cap + loose blend + hair/eye/tongue
//!   joints excluded);
//! - `K` the combined call: `auto_weights_with` on skin + garment (skin
//!   posed with that call's own skin rows).
//!
//! Poses (synthetic, on the bind skeleton; hlab's `tools/council/sheets.py`
//! far-bend shots as close as the rig allows, the left arm):
//! - `twist+90` / `twist-90`: upper arm 78° from down, elbow 20°, the hand
//!   rolled ±90° about the forearm with 0.7 of it on `LeftForeArmTwist`
//!   (hlab's `web/twist.js` HAND_SHARE): `far_twist_in` / `far_twist_out`;
//! - `elbow135`: upper arm 88° from down, elbow 135° towards the front;
//! - `squat`: both hips 90°, knees 120°, arms 50° forwards;
//! - `clip_twist`: hlab's `test_forearm_twist` clip, worst of 9 frames.
//!
//! Metrics per garment, pose and column (worst frame for the clip):
//! - `poke`: garment vertices inside the posed skin that were outside it at
//!   rest; `>1` of them deeper than 1 mm (hlab's graze rule); `mm` deepest;
//! - `show`: skin vertices under the cloth at rest (within 20 mm, inner
//!   side) that stand more than 1 mm outside it posed (skin showing through:
//!   the "skin spot"); `mm` the largest. Cloth triangles of the hem band
//!   (below) do not count, at rest or posed: skin past an opening is not
//!   skin through the cloth;
//! - `str`: largest garment edge stretch (posed / rest length);
//! - each of these over the whole garment (`all`) and over the cuffs only
//!   (garment vertices nearest a forearm or hand bone, skin of the forearms
//!   and hands);
//! - `hem`: largest stretch of an edge within one ring of an open boundary
//!   (hems, cuffs, collar edge): the "tear";
//! - `gap`: largest opening (mm) between vertices of different shells that
//!   lie within 3 mm at rest (a collar or band that is its own shell).
#![cfg(feature = "gltf")]
#![allow(clippy::needless_range_loop, clippy::type_complexity)]

mod common;
#[path = "support/gltf_anim.rs"]
mod gltf_anim;
#[path = "support/xfer.rs"]
mod xfer;

use common::humanoid::{find, jpos};
use meshforge::io::gltf::{import_with, ImportOptions};
use meshforge::math::{cross, dot, length, normalize, sub, Mat4};
use meshforge::weights::bvh::Bvh;
use meshforge::weights::metrics::{fk, local_rotation_for_world_axis, skin_lbs};
use meshforge::weights::weld::{weld, Shells};
use meshforge::weights::{
    auto_weights_with, transfer_weights_prepared, AutoWeightsOptions, CuffCap, Influences4,
    SkinnedMeshRef, TransferOptions, TransferSource, TriMeshRef,
};
use meshforge::{Point3, Skeleton};
use std::path::{Path, PathBuf};
use std::time::Instant;

fn root() -> (PathBuf, bool) {
    match std::env::var_os("MESHFORGE_BASELINE") {
        Some(p) => (PathBuf::from(p), true),
        None => (
            PathBuf::from(std::env::var_os("HOME").unwrap_or_default())
                .join("NonCloud/PAZA/Projects/humanoid-lab/out/modelii-baseline"),
            false,
        ),
    }
}

/// The skinned mesh of a GLB: positions, triangles, weights, skeleton.
fn load(bytes: &[u8]) -> Option<(Vec<Point3>, Vec<u32>, Vec<Influences4>, Skeleton)> {
    let (scene, _) = import_with(bytes, &ImportOptions::default(), None).ok()?;
    let o = scene
        .objects
        .iter()
        .find(|o| o.mesh.skin_weights().is_some())?;
    let skel = scene.skeletons[o.skeleton?].clone();
    let m = &o.mesh;
    let (j, w) = m.skin_weights()?.to_fixed4();
    let mut idx = Vec::new();
    for f in m.faces() {
        let vs: Vec<u32> = m.face_vertices(f).map(|v| v.index() as u32).collect();
        for t in 1..vs.len() - 1 {
            idx.extend([vs[0], vs[t], vs[t + 1]]);
        }
    }
    Some((
        m.positions().to_vec(),
        idx,
        j.into_iter().zip(w).collect(),
        skel,
    ))
}

/// The largest welded shell: (positions, indices, input vertex of each).
fn largest_shell(p: &[Point3], idx: &[u32]) -> (Vec<Point3>, Vec<u32>, Vec<u32>) {
    let wd = weld(&TriMeshRef::new(p, idx), 1e-5);
    let sh = Shells::new(&wd.positions, &wd.tris);
    let s = sh.largest().unwrap();
    let mut map = vec![u32::MAX; p.len()];
    let (mut q, mut qi, mut src) = (Vec::new(), Vec::new(), Vec::new());
    for &t in sh.shell_tris(s) {
        let ti = wd.tri_src[t as usize] as usize;
        for k in 0..3 {
            let v = idx[3 * ti + k] as usize;
            if map[v] == u32::MAX {
                map[v] = q.len() as u32;
                q.push(p[v]);
                src.push(v as u32);
            }
            qi.push(map[v]);
        }
    }
    (q, qi, src)
}

// ------------------------------------------------------------------ poses

fn base_dir(s: &Skeleton, a: &str, b: &str) -> Option<[f32; 3]> {
    Some(normalize(sub(jpos(s, find(s, b)?), jpos(s, find(s, a)?))))
}

/// Character forward (horizontal foot → toe), else +Z.
fn forward(s: &Skeleton) -> [f32; 3] {
    match base_dir(s, "LeftFoot", "LeftToeBase") {
        Some(d) if (d[0] * d[0] + d[2] * d[2]) > 1e-4 => normalize([d[0], 0.0, d[2]]),
        _ => [0.0, 0.0, 1.0],
    }
}

fn rot(s: &Skeleton, local: &mut [Option<Mat4>], j: usize, axis: [f32; 3], deg: f32) {
    let r = local_rotation_for_world_axis(s, j, normalize(axis), deg.to_radians());
    local[j] = Some(match local[j] {
        Some(m) => meshforge::math::mat4_mul(&m, &r),
        None => r,
    });
}

/// Upper arm of `side` from its rest direction to `from_down` degrees from
/// straight down (in the plane of its rest direction and up).
fn aim_arm(s: &Skeleton, local: &mut [Option<Mat4>], side: &str, from_down: f32) -> Option<()> {
    let a = find(s, &format!("{side}Arm"))?;
    let d = base_dir(s, &format!("{side}Arm"), &format!("{side}ForeArm"))?;
    let rest = dot(d, [0.0, -1.0, 0.0])
        .clamp(-1.0, 1.0)
        .acos()
        .to_degrees();
    rot(s, local, a, cross(d, [0.0, 1.0, 0.0]), from_down - rest);
    Some(())
}

/// Elbow bent `deg` towards the front.
fn bend_elbow(s: &Skeleton, local: &mut [Option<Mat4>], side: &str, deg: f32) -> Option<()> {
    let f = find(s, &format!("{side}ForeArm"))?;
    let d = base_dir(s, &format!("{side}ForeArm"), &format!("{side}Hand"))?;
    rot(s, local, f, cross(d, forward(s)), deg);
    Some(())
}

/// Forearm roll: `deg` about the forearm, `share` of it on the twist joint.
fn roll_forearm(s: &Skeleton, local: &mut [Option<Mat4>], side: &str, deg: f32) -> Option<()> {
    const HAND_SHARE: f32 = 0.7;
    let h = find(s, &format!("{side}Hand"))?;
    let d = base_dir(s, &format!("{side}ForeArm"), &format!("{side}Hand"))?;
    match find(s, &format!("{side}ForeArmTwist")) {
        Some(tw) => {
            rot(s, local, tw, d, HAND_SHARE * deg);
            rot(s, local, h, d, (1.0 - HAND_SHARE) * deg);
        }
        None => rot(s, local, h, d, deg),
    }
    Some(())
}

fn synthetic_poses(s: &Skeleton) -> Vec<(String, Vec<Mat4>)> {
    let mut out = Vec::new();
    let none = || vec![None; s.len()];
    for (name, deg) in [("twist+90", 90.0), ("twist-90", -90.0)] {
        let mut l = none();
        let ok = aim_arm(s, &mut l, "Left", 78.0)
            .and_then(|_| bend_elbow(s, &mut l, "Left", 20.0))
            .and_then(|_| roll_forearm(s, &mut l, "Left", deg));
        if ok.is_some() {
            out.push((name.to_string(), fk(s, &l)));
        }
    }
    let mut l = none();
    if aim_arm(s, &mut l, "Left", 88.0)
        .and_then(|_| bend_elbow(s, &mut l, "Left", 135.0))
        .is_some()
    {
        out.push(("elbow135".into(), fk(s, &l)));
    }
    let mut l = none();
    let fw = forward(s);
    let mut ok = true;
    for side in ["Left", "Right"] {
        let (Some(hip), Some(knee), Some(thigh), Some(shin), Some(arm), Some(ad)) = (
            find(s, &format!("{side}UpLeg")),
            find(s, &format!("{side}Leg")),
            base_dir(s, &format!("{side}UpLeg"), &format!("{side}Leg")),
            base_dir(s, &format!("{side}Leg"), &format!("{side}Foot")),
            find(s, &format!("{side}Arm")),
            base_dir(s, &format!("{side}Arm"), &format!("{side}ForeArm")),
        ) else {
            ok = false;
            break;
        };
        rot(s, &mut l, hip, cross(thigh, fw), 90.0);
        rot(s, &mut l, knee, cross(shin, fw.map(|c| -c)), 120.0);
        rot(s, &mut l, arm, cross(ad, fw), 50.0);
    }
    if ok {
        out.push(("squat".into(), fk(s, &l)));
    }
    out
}

fn clip_frames(g: &gltf_anim::Glb, name: &str, s: &Skeleton) -> Vec<Vec<Mat4>> {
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

// ---------------------------------------------------------------- metrics

#[derive(Clone, Copy, Default, Debug)]
struct Part {
    poke: usize,
    poke1: usize,
    poke_mm: f32,
    show: usize,
    show_mm: f32,
    stretch: f32,
}

impl Part {
    fn worst(self, o: Part) -> Part {
        Part {
            poke: self.poke.max(o.poke),
            poke1: self.poke1.max(o.poke1),
            poke_mm: self.poke_mm.max(o.poke_mm),
            show: self.show.max(o.show),
            show_mm: self.show_mm.max(o.show_mm),
            stretch: self.stretch.max(o.stretch),
        }
    }
    fn cell(&self) -> String {
        format!(
            "{:>3}/{:<3}{:>5.1} {:>3}{:>5.1} {:>4.2}",
            self.poke, self.poke1, self.poke_mm, self.show, self.show_mm, self.stretch
        )
    }
    fn tsv(&self) -> String {
        format!(
            "{}\t{}\t{:.2}\t{}\t{:.2}\t{:.3}",
            self.poke, self.poke1, self.poke_mm, self.show, self.show_mm, self.stretch
        )
    }
}

/// Metrics of one frame (or the worst of several).
#[derive(Clone, Copy, Default, Debug)]
struct M {
    /// The whole garment and every skin vertex under it.
    all: Part,
    /// The cuffs: garment vertices nearest a forearm or hand bone, skin
    /// vertices of the forearms and hands.
    cuff: Part,
    /// Largest stretch of an edge within one ring of an open boundary (hems,
    /// cuffs, collar edges).
    hem: f32,
    /// Largest opening (mm) between vertices of different shells closer than
    /// 3 mm at rest (a collar or band sewn on as its own shell).
    gap_mm: f32,
}

impl M {
    fn worst(self, o: M) -> M {
        M {
            all: self.all.worst(o.all),
            cuff: self.cuff.worst(o.cuff),
            hem: self.hem.max(o.hem),
            gap_mm: self.gap_mm.max(o.gap_mm),
        }
    }
    fn cell(&self) -> String {
        format!(
            "{} {:>4.2} {:>4.1}",
            self.cuff.cell(),
            self.hem,
            self.gap_mm
        )
    }
}

/// Signed offset of `x` from the closest garment triangle within 20 mm,
/// `None` when that triangle touches the hem band (an opening: skin past
/// a cuff's end is not skin showing through the cloth).
fn offset(bvh: &Bvh, p: &[Point3], idx: &[u32], hem: &[bool], x: Point3) -> Option<f32> {
    let h = bvh.closest_point(x, 0.02 * 0.02)?;
    let t = &idx[3 * h.tri as usize..3 * h.tri as usize + 3];
    if t.iter().any(|&v| hem[v as usize]) {
        return None;
    }
    let n = cross(
        sub(p[t[1] as usize], p[t[0] as usize]),
        sub(p[t[2] as usize], p[t[0] as usize]),
    );
    if length(n) <= 0.0 {
        return None;
    }
    Some(dot(sub(x, h.point), normalize(n)))
}

/// Rest-pose facts per garment.
struct Rest {
    /// Garment vertices inside the rest skin.
    inside: Vec<bool>,
    /// Skin vertices under the cloth (inner side, within 20 mm).
    under: Vec<bool>,
    /// Inner side sign of the cloth offset.
    sgn: f32,
    /// Cuff garment and skin vertices (see [`M::cuff`]).
    cuff_g: Vec<bool>,
    cuff_s: Vec<bool>,
    /// Garment vertices within one ring of an open boundary.
    hem: Vec<bool>,
    /// Close vertex pairs across shells and their rest distance.
    pairs: Vec<(usize, usize, f32)>,
}

fn is_cuff(name: &str) -> bool {
    name.contains("ForeArm") || name.starts_with("LeftHand") || name.starts_with("RightHand")
}

fn rest_facts(skel: &Skeleton, sp: &[Point3], si: &[u32], gp: &[Point3], gi: &[u32]) -> Rest {
    // Open boundary of the welded garment, then one ring.
    let wd = weld(&TriMeshRef::new(gp, gi), 1e-5);
    let mut edges: std::collections::HashMap<(u32, u32), u32> = Default::default();
    for t in &wd.tris {
        for k in 0..3 {
            let (a, b) = (t[k], t[(k + 1) % 3]);
            *edges.entry((a.min(b), a.max(b))).or_default() += 1;
        }
    }
    let mut bnd = vec![false; wd.positions.len()];
    for (&(a, b), &c) in &edges {
        if c == 1 {
            bnd[a as usize] = true;
            bnd[b as usize] = true;
        }
    }
    let mut ring = bnd.clone();
    for t in &wd.tris {
        if t.iter().any(|&v| bnd[v as usize]) {
            for &v in t {
                ring[v as usize] = true;
            }
        }
    }
    let hem: Vec<bool> = wd
        .vert_map
        .iter()
        .map(|&m| m != meshforge::weights::weld::UNMAPPED && ring[m as usize])
        .collect();
    let sb = Bvh::from_indices(sp, si);
    let inside = gp.iter().map(|&q| xfer::inside_by_rays(&sb, q)).collect();
    let gb = Bvh::from_indices(gp, gi);
    let offs: Vec<Option<f32>> = sp.iter().map(|&x| offset(&gb, gp, gi, &hem, x)).collect();
    let neg = offs.iter().flatten().filter(|&&x| x < 0.0).count();
    let pos = offs.iter().flatten().filter(|&&x| x > 0.0).count();
    // Most skin near the cloth lies under it.
    let sgn = if neg >= pos { 1.0 } else { -1.0 };
    let under = offs
        .iter()
        .map(|o| o.is_some_and(|x| sgn * x <= 0.0))
        .collect();
    let cuff_g = gp.iter().map(|&p| is_cuff(&owner(skel, p))).collect();
    let cuff_s = sp.iter().map(|&p| is_cuff(&owner(skel, p))).collect();
    let sh = Shells::new(&wd.positions, &wd.tris);
    let mut pairs = Vec::new();
    let n = wd.positions.len();
    for a in 0..n {
        for b in a + 1..n {
            if sh.vert_shell[a] == sh.vert_shell[b] {
                continue;
            }
            let d = xfer::dist(wd.positions[a], wd.positions[b]);
            if d < 0.003 {
                pairs.push((wd.vert_src[a] as usize, wd.vert_src[b] as usize, d));
            }
        }
    }
    Rest {
        inside,
        under,
        sgn,
        cuff_g,
        cuff_s,
        hem,
        pairs,
    }
}

#[allow(clippy::too_many_arguments)]
fn measure(rest: &Rest, sq: &[Point3], si: &[u32], gp: &[Point3], gq: &[Point3], gi: &[u32]) -> M {
    let mut m = M::default();
    let sb = Bvh::from_indices(sq, si);
    for (v, &q) in gq.iter().enumerate() {
        if rest.inside[v] || !xfer::inside_by_rays(&sb, q) {
            continue;
        }
        let d = sb
            .closest_point(q, f32::INFINITY)
            .map_or(0.0, |h| h.dist2.sqrt() * 1e3);
        for (part, on) in [(&mut m.all, true), (&mut m.cuff, rest.cuff_g[v])] {
            if on {
                part.poke += 1;
                part.poke1 += (d > 1.0) as usize;
                part.poke_mm = part.poke_mm.max(d);
            }
        }
    }
    let gb = Bvh::from_indices(gq, gi);
    for (v, &x) in sq.iter().enumerate() {
        if !rest.under[v] {
            continue;
        }
        if let Some(o) = offset(&gb, gq, gi, &rest.hem, x) {
            let out_mm = rest.sgn * o * 1e3;
            if out_mm > 1.0 {
                for (part, on) in [(&mut m.all, true), (&mut m.cuff, rest.cuff_s[v])] {
                    if on {
                        part.show += 1;
                        part.show_mm = part.show_mm.max(out_mm);
                    }
                }
            }
        }
    }
    for t in gi.chunks_exact(3) {
        for k in 0..3 {
            let (a, b) = (t[k] as usize, t[(k + 1) % 3] as usize);
            let d0 = xfer::dist(gp[a], gp[b]);
            if d0 > 1e-9 {
                let r = xfer::dist(gq[a], gq[b]) / d0;
                m.all.stretch = m.all.stretch.max(r);
                if rest.cuff_g[a] && rest.cuff_g[b] {
                    m.cuff.stretch = m.cuff.stretch.max(r);
                }
                if rest.hem[a] && rest.hem[b] {
                    m.hem = m.hem.max(r);
                }
            }
        }
    }
    for &(a, b, d0) in &rest.pairs {
        m.gap_mm = m.gap_mm.max((xfer::dist(gq[a], gq[b]) - d0) * 1e3);
    }
    m
}

/// Base name of the joint owning the bone segment nearest `p`.
fn owner(s: &Skeleton, p: Point3) -> String {
    let mut best = (f32::INFINITY, 0usize);
    let roles = meshforge::weights::skeleton_roles::default_roles(s);
    for (j, b) in s.bones.iter().enumerate() {
        let Some(par) = b.parent else { continue };
        if !matches!(
            roles[par as usize],
            meshforge::weights::JointRole::Deform
                | meshforge::weights::JointRole::Twist
                | meshforge::weights::JointRole::Finger
        ) {
            continue;
        }
        let (_, d2) =
            meshforge::weights::skeleton_roles::seg_closest(jpos(s, par as usize), jpos(s, j), p);
        if d2 < best.0 {
            best = (d2, par as usize);
        }
    }
    s.bones[best.1]
        .name
        .rsplit(':')
        .next()
        .unwrap_or("")
        .to_string()
}

/// Hand + finger joints of the skeleton (both sides).
fn hand_joints(s: &Skeleton) -> Vec<u16> {
    (0..s.len())
        .filter(|&j| {
            let n = s.bones[j].name.rsplit(':').next().unwrap_or("");
            n.starts_with("LeftHand") || n.starts_with("RightHand")
        })
        .map(|j| j as u16)
        .collect()
}

/// (largest hand share of any row, rows over 0.45).
fn hand_share(w: &[Influences4], hands: &[u16]) -> (f32, usize) {
    let mut mx = 0f32;
    let mut n = 0;
    for (j, x) in w {
        let s: f32 = (0..4)
            .filter(|&k| hands.contains(&j[k]))
            .map(|k| x[k])
            .sum();
        mx = mx.max(s);
        n += (s > 0.45 + 1e-3) as usize;
    }
    (mx, n)
}

fn body_dirs(d: &Path, out: &mut Vec<PathBuf>) {
    let Ok(rd) = std::fs::read_dir(d) else { return };
    let mut e: Vec<PathBuf> = rd.filter_map(|e| e.ok()).map(|e| e.path()).collect();
    e.sort();
    let garment = |p: &PathBuf| {
        p.file_name()
            .is_some_and(|n| n.to_string_lossy().starts_with("garment_"))
    };
    if e.iter().any(|p| p.ends_with("body.glb")) && e.iter().any(garment) {
        out.push(d.to_path_buf());
    }
    for p in e {
        if p.is_dir() {
            body_dirs(&p, out);
        }
    }
}

#[test]
#[ignore]
fn garment_cap_before_after() {
    let (root, set) = root();
    let mut dirs = Vec::new();
    body_dirs(&root, &mut dirs);
    let n_garments: usize = dirs
        .iter()
        .map(|d| {
            std::fs::read_dir(d)
                .map(|r| {
                    r.filter_map(|e| e.ok())
                        .filter(|e| e.file_name().to_string_lossy().starts_with("garment_"))
                        .count()
                })
                .unwrap_or(0)
        })
        .sum();
    eprintln!(
        "hlab baseline {}: {} bodies, {} garments",
        root.display(),
        dirs.len(),
        n_garments
    );
    if dirs.is_empty() {
        assert!(
            !set,
            "MESHFORGE_BASELINE={} holds no body.glb with garments",
            root.display()
        );
        eprintln!("SKIP: hlab baseline not found (set MESHFORGE_BASELINE)");
        return;
    }
    let cols = ["A", "P", "L", "C", "G", "K"];
    // Filters for quick runs: GARMENT_ONLY (garment name part), GARMENT_BODY
    // (body label part, e.g. `hero-man/phone`).
    let only: Option<String> = std::env::var("GARMENT_ONLY").ok();
    let only_body: Option<String> = std::env::var("GARMENT_BODY").ok();
    for dir in dirs {
        let label = dir
            .strip_prefix(&root)
            .unwrap_or(&dir)
            .display()
            .to_string();
        if only_body
            .as_ref()
            .is_some_and(|o| !label.contains(o.as_str()))
        {
            continue;
        }
        let bbytes = std::fs::read(dir.join("body.glb")).unwrap();
        let (bp, bi, bwa, skel) = load(&bbytes).expect("body.glb has a skinned mesh");
        let (sp, si, ssrc) = largest_shell(&bp, &bi);
        let t = Instant::now();
        let auto = auto_weights_with(
            &TriMeshRef::new(&bp, &bi),
            &skel,
            &AutoWeightsOptions::default(),
        )
        .unwrap();
        let t_auto = t.elapsed().as_secs_f64();
        let sw_ours: Vec<Influences4> = ssrc.iter().map(|&v| auto.weights[v as usize]).collect();
        let sw_hlab: Vec<Influences4> = ssrc.iter().map(|&v| bwa[v as usize]).collect();
        let prep = TransferSource::new(&SkinnedMeshRef {
            mesh: TriMeshRef::new(&sp, &si),
            weights: &sw_ours,
        })
        .unwrap();
        let mut poses: Vec<(String, Vec<Vec<Mat4>>)> = synthetic_poses(&skel)
            .into_iter()
            .map(|(n, p)| (n, vec![p]))
            .collect();
        if let Some(g) = gltf_anim::Glb::parse(&bbytes) {
            let f = clip_frames(&g, "test_forearm_twist", &skel);
            if !f.is_empty() {
                poses.push(("clip_twist".into(), f));
            }
        }
        let hands = hand_joints(&skel);
        let forearms: Vec<u16> = (0..skel.len())
            .filter(|&j| skel.bones[j].name.contains("ForeArm"))
            .map(|j| j as u16)
            .collect();
        eprintln!(
            "\n=== {label}: skin {} verts; auto_weights {t_auto:.2} s; poses {:?}",
            sp.len(),
            poses.iter().map(|p| &p.0).collect::<Vec<_>>()
        );
        let mut garments: Vec<PathBuf> = std::fs::read_dir(&dir)
            .unwrap()
            .filter_map(|e| e.ok())
            .map(|e| e.path())
            .filter(|p| {
                p.file_name()
                    .is_some_and(|n| n.to_string_lossy().starts_with("garment_"))
            })
            .collect();
        garments.sort();
        for gpath in garments {
            let gname = gpath.file_stem().unwrap().to_string_lossy().to_string();
            if only.as_ref().is_some_and(|o| !gname.contains(o.as_str())) {
                continue;
            }
            let (gp, gi, gw, gskel) = load(&std::fs::read(&gpath).unwrap()).unwrap();
            let jmap: Vec<u16> = gskel
                .bones
                .iter()
                .map(|b| skel.find(&b.name).expect("garment joint on the body"))
                .collect();
            let gw_a: Vec<Influences4> = gw
                .iter()
                .map(|(j, w)| (j.map(|x| jmap[x as usize]), *w))
                .collect();
            let dst = TriMeshRef::new(&gp, &gi);
            let run = |o: &TransferOptions| transfer_weights_prepared(&prep, &dst, o).unwrap().0;
            let t = Instant::now();
            let p = run(&TransferOptions::default()).weights;
            let ms_p = t.elapsed().as_secs_f64() * 1e3;
            let l = run(&TransferOptions {
                loose_blend: 1.0,
                ..Default::default()
            })
            .weights;
            let c = run(&TransferOptions {
                cuff_cap: Some(CuffCap {
                    skeleton: skel.clone(),
                    joint_roles: None,
                    max_hand_share: 0.45,
                }),
                ..Default::default()
            })
            .weights;
            let t = Instant::now();
            // Sweep knobs for the G column: GARMENT_CAP, GARMENT_LOOSE.
            let mut gopts = TransferOptions::for_garments(&skel);
            let envf = |k: &str| std::env::var(k).ok().and_then(|x| x.parse::<f32>().ok());
            if let Some(x) = envf("GARMENT_CAP") {
                gopts.cuff_cap.as_mut().unwrap().max_hand_share = x;
            }
            if let Some(x) = envf("GARMENT_LOOSE") {
                gopts.loose_blend = x;
            }
            let go = run(&gopts);
            let ms_g = t.elapsed().as_secs_f64() * 1e3;
            let g = go.weights;
            // Combined: skin + garment in one auto_weights call.
            let mut kp = sp.clone();
            let mut ki = si.clone();
            let off = kp.len() as u32;
            kp.extend_from_slice(&gp);
            ki.extend(gi.iter().map(|&v| v + off));
            let t = Instant::now();
            let ko = auto_weights_with(
                &TriMeshRef::new(&kp, &ki),
                &skel,
                &AutoWeightsOptions::default(),
            )
            .unwrap();
            let s_k = t.elapsed().as_secs_f64();
            let k_skin = ko.weights[..sp.len()].to_vec();
            let k = ko.weights[sp.len()..].to_vec();
            let roles: Vec<String> = ko
                .report
                .shells
                .iter()
                .map(|s| format!("{:?}/{:?}", s.role, s.method))
                .collect();
            let gws: [(&[Influences4], &[Influences4]); 6] = [
                (&gw_a, &sw_hlab),
                (&p, &sw_ours),
                (&l, &sw_ours),
                (&c, &sw_ours),
                (&g, &sw_ours),
                (&k, &k_skin),
            ];
            for (n, (w, _)) in cols.iter().zip(&gws) {
                xfer::assert_rows_valid(w, &format!("{gname} {n}"));
            }
            let rest = rest_facts(&skel, &sp, &si, &gp, &gi);
            eprintln!(
                "    regions: cuff {} garment / {} skin verts, hem band {} verts, cross-shell pairs {}",
                rest.cuff_g.iter().filter(|&&x| x).count(),
                rest.cuff_s.iter().filter(|&&x| x).count(),
                rest.hem.iter().filter(|&&x| x).count(),
                rest.pairs.len()
            );
            let shares: Vec<String> = gws
                .iter()
                .zip(cols)
                .map(|((w, _), n)| {
                    let (mx, cnt) = hand_share(w, &hands);
                    let (fa, _) = hand_share(w, &forearms);
                    format!("{n} {mx:.2}/{cnt} fa {fa:.2}")
                })
                .collect();
            eprintln!(
                "--- {gname}: {} verts, {} tris; P {ms_p:.1} ms, G {ms_g:.1} ms, K {s_k:.2} s; K shells {:?}",
                gp.len(),
                gi.len() / 3,
                roles
            );
            eprintln!(
                "    hand share (max / rows > 0.45; fa = max forearm + twist share): {}",
                shares.join(" | ")
            );
            eprintln!(
                "    {:<10} | {}",
                "pose",
                cols.iter()
                    .map(|c| format!("{c:<36}"))
                    .collect::<Vec<_>>()
                    .join("| ")
            );
            eprintln!(
                "    {:<10} | {}",
                "cuff:",
                cols.iter()
                    .map(|_| format!("{:<36}", "poke/>1  mm show  mm  str  hem  gap"))
                    .collect::<Vec<_>>()
                    .join("| ")
            );
            let mut tot = [M::default(); 6];
            for (pname, frames) in &poses {
                let mut ms = [M::default(); 6];
                for pose in frames {
                    for (k, (gw, sw)) in gws.iter().enumerate() {
                        let sq = skin_lbs(&sp, sw, &skel, pose);
                        let gq = skin_lbs(&gp, gw, &skel, pose);
                        ms[k] = ms[k].worst(measure(&rest, &sq, &si, &gp, &gq, &gi));
                    }
                }
                for k in 0..6 {
                    tot[k] = tot[k].worst(ms[k]);
                }
                eprintln!(
                    "    {pname:<10} | {}",
                    ms.iter()
                        .map(|m| format!("{:<36}", m.cell()))
                        .collect::<Vec<_>>()
                        .join("| ")
                );
                eprintln!(
                    "    {:<10} | {}",
                    " (all)",
                    ms.iter()
                        .map(|m| format!("{:<36}", m.all.cell()))
                        .collect::<Vec<_>>()
                        .join("| ")
                );
                for (k, n) in cols.iter().enumerate() {
                    eprintln!(
                        "ROW\t{label}\t{gname}\t{pname}\t{n}\t{}\t{}\t{:.3}\t{:.2}",
                        ms[k].all.tsv(),
                        ms[k].cuff.tsv(),
                        ms[k].hem,
                        ms[k].gap_mm
                    );
                }
            }
            eprintln!(
                "    {:<10} | {}",
                "WORST",
                tot.iter()
                    .map(|m| format!("{:<36}", m.cell()))
                    .collect::<Vec<_>>()
                    .join("| ")
            );
        }
    }
}

/// The skinned mesh of a GLB split by material: (positions, indices,
/// weights) per material index.
fn load_by_material(
    bytes: &[u8],
) -> Option<(Vec<(Vec<Point3>, Vec<u32>, Vec<Influences4>)>, Skeleton)> {
    let (scene, _) = import_with(bytes, &ImportOptions::default(), None).ok()?;
    let o = scene
        .objects
        .iter()
        .find(|o| o.mesh.skin_weights().is_some())?;
    let skel = scene.skeletons[o.skeleton?].clone();
    let m = &o.mesh;
    let (j, w) = m.skin_weights()?.to_fixed4();
    let rows: Vec<Influences4> = j.into_iter().zip(w).collect();
    let mat = m
        .attr(meshforge::AttrDomain::Face, "material")
        .and_then(|a| a.as_i32());
    let pos = m.positions();
    let mut parts: Vec<(Vec<Point3>, Vec<u32>, Vec<Influences4>, Vec<u32>)> = Vec::new();
    for f in m.faces() {
        let k = mat.map_or(0, |a| a[f.index()]).max(0) as usize;
        while parts.len() <= k {
            parts.push((
                Vec::new(),
                Vec::new(),
                Vec::new(),
                vec![u32::MAX; pos.len()],
            ));
        }
        let part = &mut parts[k];
        let vs: Vec<u32> = m.face_vertices(f).map(|v| v.index() as u32).collect();
        for t in 1..vs.len().saturating_sub(1) {
            for v in [vs[0], vs[t], vs[t + 1]] {
                if part.3[v as usize] == u32::MAX {
                    part.3[v as usize] = part.0.len() as u32;
                    part.0.push(pos[v as usize]);
                    part.2.push(rows[v as usize]);
                }
                let i = part.3[v as usize];
                part.1.push(i);
            }
        }
    }
    Some((parts.into_iter().map(|p| (p.0, p.1, p.2)).collect(), skel))
}

/// The rc7.1 samples in `testdata/hlab/` (`scripts/fetch-hlab-samples.sh`):
/// merged skin (cut under the clothes) + clothes + hair with hlab's
/// weights. The cut skin makes poke and show-through tests meaningless, so
/// this reports the hand share and the edge stretch of the clothes only.
/// Columns as in [`garment_cap_before_after`]; `K` is `auto_weights_with`
/// on the whole sample (clothes weighted as garment shells), and P/L/C/G
/// transfer from that call's skin rows. Fails when `testdata/hlab` exists
/// but holds no sample.
#[test]
#[ignore]
fn garment_cap_samples() {
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../testdata/hlab");
    let Ok(rd) = std::fs::read_dir(&root) else {
        eprintln!("SKIP: testdata/hlab not found (run scripts/fetch-hlab-samples.sh)");
        return;
    };
    let mut files: Vec<(String, PathBuf)> = Vec::new();
    let mut dirs: Vec<PathBuf> = rd
        .filter_map(|e| e.ok())
        .map(|e| e.path())
        .filter(|p| p.is_dir())
        .collect();
    dirs.sort();
    for d in &dirs {
        for tier in ["phone", "game"] {
            let f = d.join(format!("{tier}.glb"));
            if f.exists() {
                files.push((
                    format!("{}/{tier}", d.file_name().unwrap().to_string_lossy()),
                    f,
                ));
            }
        }
    }
    eprintln!(
        "hlab samples {}: {} samples, {} files",
        root.display(),
        dirs.len(),
        files.len()
    );
    assert!(!files.is_empty(), "testdata/hlab holds no sample");
    let cols = ["A", "P", "L", "C", "G", "K"];
    for (label, f) in files {
        let bytes = std::fs::read(&f).unwrap();
        let (parts, skel) = load_by_material(&bytes).expect("a skinned mesh");
        if parts.len() < 2 || parts[1].0.is_empty() {
            eprintln!("{label}: no clothes material");
            continue;
        }
        // One mesh: every part, in order (vertex offsets per part).
        let mut ap = Vec::new();
        let mut ai = Vec::new();
        let mut offs = Vec::new();
        for (p, i, _) in &parts {
            let o = ap.len() as u32;
            offs.push(o as usize);
            ap.extend_from_slice(p);
            ai.extend(i.iter().map(|&v| v + o));
        }
        let auto = auto_weights_with(
            &TriMeshRef::new(&ap, &ai),
            &skel,
            &AutoWeightsOptions::default(),
        )
        .unwrap();
        let (sp, si, _) = &parts[0];
        let (cp, ci, cw) = &parts[1];
        let sw: Vec<Influences4> = auto.weights[offs[0]..offs[0] + sp.len()].to_vec();
        let k: Vec<Influences4> = auto.weights[offs[1]..offs[1] + cp.len()].to_vec();
        let prep = TransferSource::new(&SkinnedMeshRef {
            mesh: TriMeshRef::new(sp, si),
            weights: &sw,
        })
        .unwrap();
        let dst = TriMeshRef::new(cp, ci);
        let run =
            |o: &TransferOptions| transfer_weights_prepared(&prep, &dst, o).unwrap().0.weights;
        let p = run(&TransferOptions::default());
        let l = run(&TransferOptions {
            loose_blend: 1.0,
            ..Default::default()
        });
        let c = run(&TransferOptions {
            cuff_cap: Some(CuffCap {
                skeleton: skel.clone(),
                joint_roles: None,
                max_hand_share: 0.45,
            }),
            ..Default::default()
        });
        let g = run(&TransferOptions::for_garments(&skel));
        let ws: [&[Influences4]; 6] = [cw, &p, &l, &c, &g, &k];
        let hands = hand_joints(&skel);
        let shares: Vec<String> = ws
            .iter()
            .zip(cols)
            .map(|(w, n)| {
                let (mx, cnt) = hand_share(w, &hands);
                format!("{n} {mx:.2}/{cnt}")
            })
            .collect();
        eprintln!(
            "\n=== {label}: clothes {} verts; hand share (max / rows > 0.45): {}",
            cp.len(),
            shares.join(" | ")
        );
        let mut poses: Vec<(String, Vec<Vec<Mat4>>)> = synthetic_poses(&skel)
            .into_iter()
            .map(|(n, p)| (n, vec![p]))
            .collect();
        if let Some(gl) = gltf_anim::Glb::parse(&bytes) {
            let fr = clip_frames(&gl, "test_forearm_twist", &skel);
            if !fr.is_empty() {
                poses.push(("clip_twist".into(), fr));
            }
        }
        eprintln!(
            "    {:<10} | {}",
            "str",
            cols.iter()
                .map(|c| format!("{c:>6}"))
                .collect::<Vec<_>>()
                .join(" ")
        );
        for (pname, frames) in &poses {
            let mut st = [0f32; 6];
            for pose in frames {
                for (kk, w) in ws.iter().enumerate() {
                    let q = skin_lbs(cp, w, &skel, pose);
                    st[kk] = st[kk].max(xfer::max_edge_stretch(cp, &q, ci));
                }
            }
            eprintln!(
                "    {pname:<10} | {}",
                st.iter()
                    .map(|x| format!("{x:>6.2}"))
                    .collect::<Vec<_>>()
                    .join(" ")
            );
            for (kk, n) in cols.iter().enumerate() {
                eprintln!("SROW\t{label}\t{pname}\t{n}\t{:.3}", st[kk]);
            }
        }
    }
}

/// Shell structure of each baseline garment (welded shells: vertices,
/// triangles, the joints owning their vertices most), and close vertex
/// pairs across shells (a hem band or lip that is a separate shell).
#[test]
#[ignore]
fn garment_shells() {
    let (root, _) = root();
    let mut dirs = Vec::new();
    body_dirs(&root, &mut dirs);
    for dir in dirs {
        let (_, _, _, skel) = load(&std::fs::read(dir.join("body.glb")).unwrap()).unwrap();
        let mut gs: Vec<PathBuf> = std::fs::read_dir(&dir)
            .unwrap()
            .filter_map(|e| e.ok())
            .map(|e| e.path())
            .filter(|p| {
                p.file_name()
                    .is_some_and(|n| n.to_string_lossy().starts_with("garment_"))
            })
            .collect();
        gs.sort();
        for g in gs {
            let (gp, gi, _, _) = load(&std::fs::read(&g).unwrap()).unwrap();
            let wd = weld(&TriMeshRef::new(&gp, &gi), 1e-5);
            let sh = Shells::new(&wd.positions, &wd.tris);
            let mut line = format!(
                "{} {}: {} shells",
                dir.display(),
                g.file_stem().unwrap().to_string_lossy(),
                sh.count()
            );
            for s in 0..sh.count() {
                let mut own: std::collections::BTreeMap<String, usize> = Default::default();
                for (v, &vs) in sh.vert_shell.iter().enumerate() {
                    if vs as usize == s {
                        *own.entry(owner(&skel, wd.positions[v])).or_default() += 1;
                    }
                }
                let mut o: Vec<(String, usize)> = own.into_iter().collect();
                o.sort_by_key(|x| std::cmp::Reverse(x.1));
                o.truncate(4);
                line += &format!(
                    " | s{s}: {} v {} t {:?}",
                    sh.vertex_count[s],
                    sh.shell_tris(s).len(),
                    o
                );
            }
            // Close pairs across shells (within 3 mm).
            let mut close = 0;
            let mut cut = 0;
            let n = wd.positions.len();
            for a in 0..n {
                for b in a + 1..n {
                    let d = xfer::dist(wd.positions[a], wd.positions[b]);
                    if d < 0.003 {
                        if sh.vert_shell[a] != sh.vert_shell[b] {
                            close += 1;
                        } else {
                            cut += 1;
                        }
                    }
                }
            }
            line += &format!(" | pairs < 3 mm: across shells {close}, same shell {cut}");
            eprintln!("{line}");
        }
    }
}
