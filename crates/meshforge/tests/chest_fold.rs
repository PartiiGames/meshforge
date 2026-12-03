//! hlab's chest fold-over report (hlab m40, 2026-11-29): with the
//! correctives preset at ee07642 the hero man's tee folds over on the chest
//! when the clavicles move (hlab-export
//! `hero_tee::a_heros_top_does_not_fold_over_on_the_chest`: on the chest
//! panel, no welded edge may fold more than 80° beyond its rest angle). The
//! clavicle joints sit at the sternal notch and took the sternum and the
//! upper chest: sternum [0, 1.48, 0.11] LeftShoulder 0.42 / RightShoulder
//! 0.42 (MakeHuman's: UpperChest 0.67 / Neck1 0.27).
//!
//! Measured here, LBS on u8 weights, no correctives:
//! - clavicle share (both clavicles) and the far clavicle's share on three
//!   front skin bands, from the shoulder joints' half-span `H` (upper arms)
//!   and the clavicle heads `C`: `sternum` |x| < 0.2 H, y from C − 0.9 H to
//!   C + 0.1 H; `upper` 0.2 H ≤ |x| < 0.55 H, y from C − 0.6 H to C + 0.1 H;
//!   `pecs` |x| < 0.85 H, y from C − 1.3 H to C − 0.6 H;
//! - the fold: the largest growth (degrees) of the dihedral angle of a
//!   welded edge on the chest panel (in front of the clavicles' parent,
//!   |x| < 0.85 H, above the waist: the second spine joint's height, and
//!   below the neck joint, so the collar is left out; on the skin only
//!   front-facing vertices, rest normal z > 0.3),
//!   posed against bind, for hlab's four poses (below). On the skin, and on
//!   the garment: in a shipped file (skin cut under the clothes) with the
//!   rows `auto_weights` gives the clothes shells (transfer from the body),
//!   and for the baseline's separate tee file with each tee vertex given its
//!   nearest skin vertex's weights (hlab's helper rule); MakeHuman's as
//!   shipped.
//!
//! hlab's poses (world axes; glTF +Y up, +Z front, the body's left at +X):
//! - `fwd_down` "shoulders forward down": LeftShoulder −20° about +Y and −8°
//!   about +Z, RightShoulder +20° about +Y and +8° about +Z (from the report);
//! - `reach` "reach to camera": the shoulders ±25° about Y as above, Spine2
//!   6° about +X (from the report; Spine2 is the third joint above the hips
//!   in hlab's export names, `mixamorig:Spine1` in the samples);
//! - `head_down` "head down forward": approximated as Neck, the neck joint
//!   above it and Head 15° each about +X (45° in all);
//! - `hunch`: approximated as the top two spine joints 10° each about +X and
//!   the shoulders 15° forward and 5° down (as in `fwd_down`).
//!
//! Bodies: hlab's report GLBs (`CHEST_DIR`, default the modelii inbox
//! folder: `hero-man-game-makehuman.glb` with MakeHuman's weights,
//! `hero-man-game-ee07642.glb` with the preset's at ee07642), hlab's rc
//! samples (`MESHFORGE_HLAB`, default `testdata/hlab`; `CHEST_TIERS`, default
//! all) and hlab's baseline (`MESHFORGE_BASELINE`, with its crew top garment
//! files: the man's tee, the woman's sweatshirt; `CHEST_ONLY` picks the
//! sources). All of it is hlab data (never committed). Without any of it the
//! tests print a note and pass; with one of the variables set but no body
//! there, they fail. Run with
//! `cargo test --release --features gltf --test chest_fold -- --nocapture`.
#![cfg(feature = "gltf")]
#![allow(clippy::needless_range_loop, clippy::type_complexity)]

mod common;
#[path = "support/correctives.rs"]
mod correctives;
#[path = "support/gltf_anim.rs"]
mod gltf_anim;

use meshforge::io::gltf::{import_with, ImportOptions};
use meshforge::math::{cross, dot, length, mat4_mul, normalize, sub, Mat4};
use meshforge::weights::metrics::{fk, local_rotation_for_world_axis, skin_lbs};
use meshforge::weights::weld::{weld, Shells};
use meshforge::weights::{auto_weights_with, AutoWeightsOptions, Influences4, TriMeshRef};
use meshforge::{Point3, Skeleton};
use std::collections::HashMap;
use std::path::{Path, PathBuf};

/// hlab's gate: no chest edge folds more than this beyond its rest angle.
const FOLD_GATE: f32 = 80.0;

struct Body {
    name: String,
    pos: Vec<Point3>,
    tris: Vec<[u32; 3]>,
    weights: Vec<Influences4>,
    skel: Skeleton,
    skin: Vec<bool>,
    /// Garment vertices measured for the tee fold (the `clothes` material,
    /// or a separate garment file appended after the body).
    cloth: Vec<bool>,
    /// Vertices that take part in the weight solve (the body file itself;
    /// an appended garment does not).
    solve_n: usize,
    solve_tris: usize,
    glb: Vec<u8>,
    hero_man: bool,
    /// A shipped file: the skin is cut away under the clothes, so the heat
    /// solve sees skin fragments (hlab solves on the uncut body).
    cut: bool,
}

fn import(bytes: &[u8]) -> (Vec<Point3>, Vec<[u32; 3]>, Vec<Influences4>, Skeleton, Vec<i32>) {
    let (scene, _) = import_with(bytes, &ImportOptions::default(), None).unwrap();
    let o = scene
        .objects
        .iter()
        .find(|o| o.mesh.skin_weights().is_some())
        .unwrap();
    let skel = scene.skeletons[o.skeleton.unwrap()].clone();
    let m = &o.mesh;
    let (j, w) = m.skin_weights().unwrap().to_fixed4();
    let layer = m
        .attr(meshforge::AttrDomain::Face, "material")
        .and_then(|a| a.as_i32());
    let mut tris = Vec::new();
    let mut tri_mat = Vec::new();
    for f in m.faces() {
        let vs: Vec<u32> = m.face_vertices(f).map(|v| v.index() as u32).collect();
        for t in 1..vs.len() - 1 {
            tris.push([vs[0], vs[t], vs[t + 1]]);
            tri_mat.push(layer.map(|l| l[f.index()]).unwrap_or(0));
        }
    }
    (
        m.positions().to_vec(),
        tris,
        j.into_iter().zip(w).collect(),
        skel,
        tri_mat,
    )
}

fn load(name: &str, bytes: &[u8]) -> Body {
    let (pos, tris, weights, skel, tri_mat) = import(bytes);
    let mats = meshforge::io::gltf::read_materials(bytes).unwrap_or_default();
    let idx_of = |n: &str| mats.iter().position(|x| x.name == n).filter(|_| mats.len() > 1);
    let mut skin = vec![false; pos.len()];
    let mut cloth = vec![false; pos.len()];
    let cut = idx_of("skin").is_some();
    if let Some(k) = idx_of("skin") {
        let c = idx_of("clothes");
        for (t, &m) in tris.iter().zip(&tri_mat) {
            for &v in t {
                if m == k as i32 {
                    skin[v as usize] = true;
                } else if Some(m as usize) == c {
                    cloth[v as usize] = true;
                }
            }
        }
    } else {
        // Uncut skin: the largest welded shell.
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
        solve_n: pos.len(),
        solve_tris: tris.len(),
        pos,
        tris,
        weights,
        skel,
        skin,
        cloth,
        glb: bytes.to_vec(),
        hero_man: name.contains("man") && !name.contains("woman"),
        cut,
    }
}

/// Appends a separate garment file (the baseline's tee) as cloth vertices,
/// its joints mapped onto the body's by name.
fn append_garment(b: &mut Body, bytes: &[u8]) {
    let (gp, gt, gw, gs, _) = import(bytes);
    let jmap: Vec<u16> = gs
        .bones
        .iter()
        .map(|x| b.skel.find(&x.name).unwrap_or(0))
        .collect();
    let off = b.pos.len() as u32;
    b.pos.extend_from_slice(&gp);
    b.tris.extend(gt.iter().map(|t| t.map(|v| v + off)));
    b.weights
        .extend(gw.iter().map(|(j, w)| (j.map(|x| jmap[x as usize]), *w)));
    b.skin.extend(std::iter::repeat_n(false, gp.len()));
    b.cloth.extend(std::iter::repeat_n(true, gp.len()));
}

fn joint(s: &Skeleton, names: &[&str]) -> Option<usize> {
    names.iter().find_map(|n| common::humanoid::find(s, n))
}

fn jp(s: &Skeleton, j: usize) -> Point3 {
    let m = &s.bones[j].bind;
    [m[12], m[13], m[14]]
}

fn ancestors(s: &Skeleton, j: usize) -> Vec<usize> {
    let mut out = Vec::new();
    let mut x = s.bones[j].parent.map(|p| p as usize);
    while let Some(y) = x {
        out.push(y);
        x = s.bones[y].parent.map(|p| p as usize);
    }
    out
}

fn below(s: &Skeleton, roots: &[usize]) -> Vec<bool> {
    (0..s.len())
        .map(|j| roots.contains(&j) || ancestors(s, j).iter().any(|a| roots.contains(a)))
        .collect()
}

/// The upper body's joints, by either of hlab's naming schemes.
struct Upper {
    clav: [usize; 2],
    arm: [usize; 2],
    fore: [usize; 2],
    /// Spine joints from the hips' child up to the clavicles' parent.
    spine: Vec<usize>,
    neck: Option<usize>,
    neck1: Option<usize>,
    head: Option<usize>,
    in_hand: Vec<bool>,
    in_leg: Vec<bool>,
    /// Geometry: shoulder half-span, centre x, clavicle head height, waist
    /// height, neck joint height, chest (clavicle parent) depth.
    h: f32,
    cx: f32,
    cy: f32,
    waist: f32,
    neck_y: f32,
    chest_z: f32,
}

fn upper(s: &Skeleton) -> Option<Upper> {
    let clav = [joint(s, &["LeftShoulder"])?, joint(s, &["RightShoulder"])?];
    let arm = [
        joint(s, &["LeftArm", "LeftUpperArm"])?,
        joint(s, &["RightArm", "RightUpperArm"])?,
    ];
    let fore = [
        joint(s, &["LeftForeArm", "LeftLowerArm"])?,
        joint(s, &["RightForeArm", "RightLowerArm"])?,
    ];
    let hand = [joint(s, &["LeftHand"])?, joint(s, &["RightHand"])?];
    let hips = joint(s, &["Hips"])?;
    let chest = s.bones[clav[0]].parent? as usize;
    let mut spine: Vec<usize> = std::iter::once(chest)
        .chain(ancestors(s, chest).into_iter().take_while(|&a| a != hips))
        .collect();
    spine.reverse();
    let neck = joint(s, &["Neck"]);
    let head = joint(s, &["Head"]);
    let neck1 = match (neck, head) {
        (Some(n), Some(hd)) => ancestors(s, hd)
            .into_iter()
            .find(|&a| s.bones[a].parent == Some(n as u16)),
        _ => None,
    };
    let legs: Vec<usize> = ["LeftUpLeg", "LeftUpperLeg", "RightUpLeg", "RightUpperLeg"]
        .iter()
        .filter_map(|n| common::humanoid::find(s, n))
        .collect();
    let (al, ar) = (jp(s, arm[0]), jp(s, arm[1]));
    let (cl, cr) = (jp(s, clav[0]), jp(s, clav[1]));
    Some(Upper {
        h: 0.5 * (al[0] - ar[0]).abs(),
        cx: 0.5 * (al[0] + ar[0]),
        cy: 0.5 * (cl[1] + cr[1]),
        waist: jp(s, *spine.get(1).unwrap_or(&spine[0]))[1],
        neck_y: neck.map(|n| jp(s, n)[1]).unwrap_or(cl[1]),
        chest_z: jp(s, chest)[2],
        in_hand: below(s, &hand),
        in_leg: below(s, &legs),
        clav,
        arm,
        fore,
        spine,
        neck,
        neck1,
        head,
    })
}

/// A pose: (joint, world axis, degrees) on the bind skeleton.
fn pose_of(s: &Skeleton, rots: &[(usize, [f32; 3], f32)]) -> Vec<Mat4> {
    let mut local: Vec<Option<Mat4>> = vec![None; s.len()];
    for &(j, axis, deg) in rots {
        let r = local_rotation_for_world_axis(s, j, axis, deg.to_radians());
        local[j] = Some(match local[j] {
            Some(m) => mat4_mul(&m, &r),
            None => r,
        });
    }
    fk(s, &local)
}

const X: [f32; 3] = [1.0, 0.0, 0.0];
const Y: [f32; 3] = [0.0, 1.0, 0.0];
const Z: [f32; 3] = [0.0, 0.0, 1.0];

/// Shoulders forward by `fwd` and down by `down` degrees (hlab's signs).
fn shoulders(u: &Upper, fwd: f32, down: f32) -> Vec<(usize, [f32; 3], f32)> {
    let mut r = vec![(u.clav[0], Y, -fwd), (u.clav[1], Y, fwd)];
    if down != 0.0 {
        r.push((u.clav[0], Z, -down));
        r.push((u.clav[1], Z, down));
    }
    r
}

/// hlab's four fold poses.
fn fold_poses(s: &Skeleton, u: &Upper) -> Vec<(&'static str, Vec<Mat4>)> {
    let mut out = vec![("fwd_down", pose_of(s, &shoulders(u, 20.0, 8.0)))];
    let mut reach = shoulders(u, 25.0, 0.0);
    if let Some(&sp) = u.spine.get(2) {
        reach.push((sp, X, 6.0));
    }
    out.push(("reach", pose_of(s, &reach)));
    let hd: Vec<_> = [u.neck, u.neck1, u.head]
        .into_iter()
        .flatten()
        .map(|j| (j, X, 15.0))
        .collect();
    out.push(("head_down", pose_of(s, &hd)));
    let mut hunch = shoulders(u, 15.0, 5.0);
    for &j in u.spine.iter().rev().take(2) {
        hunch.push((j, X, 10.0));
    }
    out.push(("hunch", pose_of(s, &hunch)));
    out
}

fn normals(pos: &[Point3], tris: &[[u32; 3]], mask: &[bool]) -> Vec<Point3> {
    let mut n = vec![[0f32; 3]; pos.len()];
    for t in tris {
        if !t.iter().all(|&v| mask[v as usize]) {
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

fn wsum(r: &Influences4, f: impl Fn(usize) -> bool) -> f32 {
    (0..4)
        .filter(|&k| r.1[k] > 0.0 && f(r.0[k] as usize))
        .map(|k| r.1[k])
        .sum()
}

/// Front skin bands: (sternum, upper chest, pecs) vertex lists.
fn bands(b: &Body, u: &Upper) -> [Vec<usize>; 3] {
    let n = normals(&b.pos, &b.tris, &b.skin);
    let mut out: [Vec<usize>; 3] = Default::default();
    for v in 0..b.pos.len() {
        let p = b.pos[v];
        if !b.skin[v] || n[v][2] <= 0.3 || p[2] <= u.chest_z {
            continue;
        }
        let (ax, dy) = ((p[0] - u.cx).abs() / u.h, (p[1] - u.cy) / u.h);
        if ax < 0.2 && (-0.9..0.1).contains(&dy) {
            out[0].push(v);
        } else if (0.2..0.55).contains(&ax) && (-0.6..0.1).contains(&dy) {
            out[1].push(v);
        } else if ax < 0.85 && (-1.3..-0.6).contains(&dy) {
            out[2].push(v);
        }
    }
    out
}

#[derive(Clone, Copy, Default)]
struct Share {
    n: usize,
    clav: f32,
    far: f32,
    clav_max: f32,
}

fn share(b: &Body, u: &Upper, ids: &[usize], w: &[Influences4]) -> Share {
    if ids.is_empty() {
        return Share::default();
    }
    let mut s = Share {
        n: ids.len(),
        ..Default::default()
    };
    for &v in ids {
        let c = wsum(&w[v], |j| u.clav.contains(&j));
        // The far clavicle: the left one on the body's right (x < cx).
        let far = if b.pos[v][0] < u.cx { u.clav[0] } else { u.clav[1] };
        s.clav += c;
        s.far += wsum(&w[v], |j| j == far);
        s.clav_max = s.clav_max.max(c);
    }
    s.clav /= ids.len() as f32;
    s.far /= ids.len() as f32;
    s
}

fn fmt_share(s: &[Share; 3]) -> String {
    s.iter()
        .zip(["sternum", "upper", "pecs"])
        .map(|(x, n)| format!("{n} {:.2} (far {:.2}, max {:.2})", x.clav, x.far, x.clav_max))
        .collect::<Vec<_>>()
        .join("  ")
}

fn nearest(pos: &[Point3], mask: &[bool], p: Point3) -> Option<(usize, f32)> {
    (0..pos.len())
        .filter(|&v| mask[v])
        .map(|v| (v, length(sub(pos[v], p))))
        .min_by(|a, b| a.1.total_cmp(&b.1))
}

/// Garment rows from the nearest skin vertex (hlab's helper rule).
fn with_helpers(b: &Body, w: &[Influences4]) -> Vec<Influences4> {
    let mut rows = w.to_vec();
    let skin_ids: Vec<usize> = (0..b.pos.len()).filter(|&v| b.skin[v]).collect();
    let spts: Vec<Point3> = skin_ids.iter().map(|&v| b.pos[v]).collect();
    // Garments in the file itself are weighted by `auto_weights` (transfer
    // from the body shells), which is what ships; the nearest skin vertex
    // would be wrong there anyway, as the skin under them is cut away. Only
    // an appended garment file (the baseline's tee over the uncut skin) gets
    // hlab's helper rule.
    for v in b.solve_n..b.pos.len() {
        if !b.cloth[v] {
            continue;
        }
        let mut best = (0usize, f32::INFINITY);
        for (k, p) in spts.iter().enumerate() {
            let d = length(sub(*p, b.pos[v]));
            if d < best.1 {
                best = (k, d);
            }
        }
        if best.1.is_finite() {
            rows[v] = w[skin_ids[best.0]];
        }
    }
    rows
}

/// Welded edges with two faces, per layer (skin / cloth), on the chest panel.
struct Panel {
    /// (face a, face b) as vertex triples in input indices.
    skin: Vec<([u32; 3], [u32; 3])>,
    cloth: Vec<([u32; 3], [u32; 3])>,
}

fn panel(b: &Body, u: &Upper) -> Panel {
    let idx = common::flat(&b.tris);
    let wd = weld(&TriMeshRef::new(&b.pos, &idx), 1e-5);
    // Below the neck joint (the collar is the neck's, not the chest's). The
    // skin's chest is also front-facing (rest normal z > 0.3, as the bands),
    // so the torso's sides and the inner arms next to them are left out.
    let n = normals(&b.pos, &b.tris, &b.skin);
    let inp = |v: usize, skin: bool| {
        let p = b.pos[v];
        (p[0] - u.cx).abs() < 0.85 * u.h
            && p[1] > u.waist
            && p[2] > u.chest_z
            && p[1] < u.neck_y
            && (!skin || n[v][2] > 0.3)
    };
    let mut out = Panel {
        skin: Vec::new(),
        cloth: Vec::new(),
    };
    for (layer, want_skin) in [(0, true), (1, false)] {
        let mask = if want_skin { &b.skin } else { &b.cloth };
        let mut map: HashMap<(u32, u32), Vec<usize>> = HashMap::new();
        for (t, wt) in wd.tris.iter().enumerate() {
            let src = b.tris[wd.tri_src[t] as usize];
            if !src
                .iter()
                .all(|&v| mask[v as usize] && inp(v as usize, want_skin))
            {
                continue;
            }
            for k in 0..3 {
                let (a, c) = (wt[k], wt[(k + 1) % 3]);
                map.entry((a.min(c), a.max(c))).or_default().push(t);
            }
        }
        let mut edges: Vec<_> = map
            .into_iter()
            .filter(|(_, f)| f.len() == 2)
            .map(|(e, f)| {
                (
                    e,
                    b.tris[wd.tri_src[f[0]] as usize],
                    b.tris[wd.tri_src[f[1]] as usize],
                )
            })
            .collect();
        edges.sort_unstable_by_key(|e| e.0);
        let list: Vec<_> = edges.into_iter().map(|(_, a, c)| (a, c)).collect();
        if layer == 0 {
            out.skin = list;
        } else {
            out.cloth = list;
        }
    }
    out
}

fn unit_n(p: &[Point3], t: [u32; 3]) -> Point3 {
    let [a, b, c] = t.map(|i| p[i as usize]);
    let n = cross(sub(b, a), sub(c, a));
    let l = length(n);
    if l > 0.0 {
        n.map(|x| x / l)
    } else {
        n
    }
}

fn dihedral(p: &[Point3], a: [u32; 3], c: [u32; 3]) -> f32 {
    dot(unit_n(p, a), unit_n(p, c)).clamp(-1.0, 1.0).acos().to_degrees()
}

/// Largest fold (degrees) and where (bind midpoint of the edge's faces).
fn fold(rest: &[Point3], posed: &[Point3], edges: &[([u32; 3], [u32; 3])]) -> (f32, Point3) {
    let (d, at, _) = fold_edge(rest, posed, edges);
    (d, at)
}

fn fold_edge(
    rest: &[Point3],
    posed: &[Point3],
    edges: &[([u32; 3], [u32; 3])],
) -> (f32, Point3, Option<([u32; 3], [u32; 3])>) {
    let mut best = (0.0f32, [0.0; 3], None);
    for &(a, c) in edges {
        let d = dihedral(posed, a, c) - dihedral(rest, a, c);
        if d > best.0 {
            let m = a.iter().chain(&c).fold([0f32; 3], |s, &v| {
                let q = rest[v as usize];
                [s[0] + q[0] / 6.0, s[1] + q[1] / 6.0, s[2] + q[2] / 6.0]
            });
            best = (d, m, Some((a, c)));
        }
    }
    best
}

/// Fold per pose, (skin, cloth), worst first.
fn folds(b: &Body, u: &Upper, p: &Panel, w: &[Influences4]) -> Vec<(&'static str, f32, f32)> {
    folds_c(b, u, p, w, None)
}

/// [`folds`] with hlab's corrective shapes (the runtime rules for the pose)
/// added in bind space before skinning, when `corr` is given.
fn folds_c(
    b: &Body,
    u: &Upper,
    p: &Panel,
    w: &[Influences4],
    corr: Option<&correctives::Correctives>,
) -> Vec<(&'static str, f32, f32)> {
    let show = std::env::var("CHEST_WHERE").is_ok();
    let name = |r: &Influences4| -> String {
        (0..4)
            .filter(|&k| r.1[k] > 0.0)
            .map(|k| {
                let n = &b.skel.bones[r.0[k] as usize].name;
                format!("{} {:.3}", n.rsplit(':').next().unwrap_or(n), r.1[k])
            })
            .collect::<Vec<_>>()
            .join(", ")
    };
    fold_poses(&b.skel, u)
        .into_iter()
        .map(|(pose_name, pose)| {
            let src = match corr {
                Some(c) => c.rules_only(&b.skel, &pose, &b.pos),
                None => b.pos.clone(),
            };
            let q = skin_lbs(&src, w, &b.skel, &pose);
            let s = fold(&b.pos, &q, &p.skin);
            let c = if p.cloth.is_empty() {
                (f32::NAN, [0.0; 3])
            } else {
                fold(&b.pos, &q, &p.cloth)
            };
            if show {
                // The worst edges per layer (CHEST_TOP, default 1): growth,
                // rest angle and the four vertices' rows.
                let top: usize = std::env::var("CHEST_TOP").ok().and_then(|x| x.parse().ok()).unwrap_or(1);
                let gird = below(&b.skel, &u.clav);
                for (layer, edges) in [("skin", &p.skin), ("tee", &p.cloth)] {
                    let mut grown: Vec<(f32, f32, [u32; 3], [u32; 3])> = edges
                        .iter()
                        .map(|&(a, c)| {
                            let r = dihedral(&b.pos, a, c);
                            (dihedral(&q, a, c) - r, r, a, c)
                        })
                        .collect();
                    grown.sort_unstable_by(|x, y| y.0.total_cmp(&x.0));
                    for (g, r, ta, tc) in grown.into_iter().take(top) {
                        eprintln!("        {pose_name} {layer} edge +{g:.1} (rest {r:.1})");
                        let mut vs: Vec<u32> = ta.iter().chain(&tc).copied().collect();
                        vs.sort_unstable();
                        vs.dedup();
                        for v in vs {
                            let v = v as usize;
                            eprintln!(
                                "          v{v} {:?} girdle {:.3} moved {:.1} mm: {}",
                                b.pos[v].map(|x| (x * 1000.0).round() / 1000.0),
                                wsum(&w[v], |j| gird[j]),
                                1e3 * length(sub(q[v], b.pos[v])),
                                name(&w[v])
                            );
                            if layer == "tee" && v >= b.solve_n {
                                let sk: Vec<bool> = (0..b.pos.len()).map(|x| x < b.solve_n && b.skin[x]).collect();
                                if let Some((k, d)) = nearest(&b.pos, &sk, b.pos[v]) {
                                    eprintln!(
                                        "            <- skin v{k} {:?} ({:.1} mm) {}",
                                        b.pos[k].map(|x| (x * 1000.0).round() / 1000.0),
                                        1e3 * d,
                                        clav_geo(&b.skel, b.pos[k])
                                    );
                                }
                            }
                        }
                    }
                }
                for (layer, (deg, at)) in [("skin", s), ("tee", c)] {
                    if deg.is_nan() {
                        continue;
                    }
                    let mask = if layer == "skin" { &b.skin } else { &b.cloth };
                    let v = nearest(&b.pos, mask, at).map(|x| x.0).unwrap_or(0);
                    eprintln!(
                        "      {pose_name} {layer} {deg:5.1} at [{:.3}, {:.3}, {:.3}]: {}",
                        at[0], at[1], at[2], name(&w[v])
                    );
                }
            }
            (pose_name, s.0, c.0)
        })
        .collect()
}

fn fmt_folds(f: &[(&str, f32, f32)]) -> String {
    f.iter()
        .map(|(n, s, c)| {
            if c.is_nan() {
                format!("{n} {s:5.1}")
            } else {
                format!("{n} {s:5.1}/{c:5.1}")
            }
        })
        .collect::<Vec<_>>()
        .join("  ")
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

/// (body with MakeHuman's / hlab's weights, the preset's weights from
/// ee07642 matched onto it when known).
fn bodies() -> Vec<(Body, Option<Vec<Influences4>>)> {
    let mut out = Vec::new();
    // CHEST_ONLY=report,samples,baseline: the sources to read (default all).
    let only = std::env::var("CHEST_ONLY").unwrap_or_else(|_| "report,samples,baseline".into());
    let want = |s: &str| only.split(',').any(|x| x == s);
    let read = |p: &Path| std::fs::read(p).ok();
    let (dir, dir_set) = env_dir(
        "CHEST_DIR",
        home().join("k2-agents/modelii/.k2/inbox/hlab-clavicles-take-the-sternum-tee-folds-163-deg-on-the-chest.files"),
    );
    let mut n_rep = 0;
    if let Some(mh) = read(&dir.join("hero-man-game-makehuman.glb")).filter(|_| want("report")) {
        let mh = load("report hero-man game", &mh);
        let mf = read(&dir.join("hero-man-game-ee07642.glb")).map(|bytes| {
            let mf = load("mf", &bytes);
            let all = vec![true; mf.pos.len()];
            (0..mh.pos.len())
                .map(|v| match nearest(&mf.pos, &all, mh.pos[v]) {
                    Some((u, d)) if d < 2e-4 => mf.weights[u],
                    _ => ([0; 4], [0.0; 4]),
                })
                .collect::<Vec<_>>()
        });
        out.push((mh, mf));
        n_rep += 1;
    }
    eprintln!("chest_fold: {n_rep} report bodies from {}", dir.display());
    assert!(!dir_set || !want("report") || n_rep > 0, "CHEST_DIR has no hero-man-game-makehuman.glb");
    let (hl, hl_set) = env_dir(
        "MESHFORGE_HLAB",
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../testdata/hlab"),
    );
    let tiers: Vec<String> = std::env::var("CHEST_TIERS")
        .unwrap_or_else(|_| "crowd,phone,game,mobile,hero".into())
        .split(',')
        .map(str::to_string)
        .collect();
    let mut n_hl = 0;
    for who in ["hero-man", "hero-woman", "person-1113-00", "person-1113-01"] {
        for t in &tiers {
            if let Some(bytes) = read(&hl.join(who).join(format!("{t}.glb"))).filter(|_| want("samples")) {
                out.push((load(&format!("sample {who} {t}"), &bytes), None));
                n_hl += 1;
            }
        }
    }
    eprintln!("chest_fold: {n_hl} rc sample bodies from {}", hl.display());
    assert!(!hl_set || !want("samples") || n_hl > 0, "MESHFORGE_HLAB has no sample GLB");
    let (bl, bl_set) = env_dir(
        "MESHFORGE_BASELINE",
        home().join("NonCloud/PAZA/Projects/humanoid-lab/out/modelii-baseline"),
    );
    let mut n_bl = 0;
    for who in ["hero-man", "hero-woman"] {
        for (t, f, g) in [
            ("phone", "phone/body.glb", Some("phone")),
            ("game", "game/body.glb", Some("game")),
            ("full", "body_full.glb", None),
        ] {
            let tier_ok = tiers.iter().any(|x| x == t) || (t == "full" && tiers.iter().any(|x| x == "hero"));
            if !tier_ok {
                continue;
            }
            if let Some(bytes) = read(&bl.join(who).join(f)).filter(|_| want("baseline")) {
                let mut b = load(&format!("baseline {who} {t}"), &bytes);
                // The crew top over the uncut skin: the man's tee, the
                // woman's sweatshirt.
                let top = g.and_then(|g| {
                    ["tee-crew", "sweatshirt-crew"]
                        .iter()
                        .find_map(|n| read(&bl.join(who).join(g).join(format!("garment_mh_{n}-crowd.glb"))))
                });
                if let Some(gb) = top {
                    append_garment(&mut b, &gb);
                }
                out.push((b, None));
                n_bl += 1;
            }
        }
    }
    eprintln!("chest_fold: {n_bl} baseline bodies from {}", bl.display());
    assert!(!bl_set || !want("baseline") || n_bl > 0, "MESHFORGE_BASELINE has no body");
    out
}

/// Our weights for the body's own mesh (an appended garment gets the
/// nearest skin vertex's rows, see [`with_helpers`]).
fn solve(b: &Body, o: &AutoWeightsOptions) -> Vec<Influences4> {
    let idx = common::flat(&b.tris[..b.solve_tris]);
    let mesh = TriMeshRef::new(&b.pos[..b.solve_n], &idx);
    let mut w = auto_weights_with(&mesh, &b.skel, o).unwrap().weights;
    w.resize(b.pos.len(), ([0; 4], [0.0; 4]));
    w
}

/// Input vertices on the shells `auto_weights` weights by heat (the rest
/// take their rows from these by transfer, so they follow any change).
fn heat_shell_verts(b: &Body) -> Vec<bool> {
    let idx = common::flat(&b.tris[..b.solve_tris]);
    let mesh = TriMeshRef::new(&b.pos[..b.solve_n], &idx);
    let o = AutoWeightsOptions::default();
    let rep = auto_weights_with(&mesh, &b.skel, &o).unwrap().report;
    let wd = weld(&mesh, o.weld_epsilon_rel);
    let sh = Shells::new(&wd.positions, &wd.tris);
    let mut out = vec![false; b.solve_n];
    for (t, &src) in wd.tri_src.iter().enumerate() {
        let s = sh.tri_shell[t] as usize;
        if rep.shells.get(s).map(|r| r.role) == Some(meshforge::weights::ShellRole::Body) {
            for &v in &b.tris[src as usize] {
                out[v as usize] = true;
            }
        }
    }
    out
}

fn off_opts(base: AutoWeightsOptions) -> AutoWeightsOptions {
    AutoWeightsOptions {
        clavicle_sternum: false,
        ..base
    }
}

/// The weight sets compared on every body: (label, rows, garment rows from
/// the helper rule?).
fn weight_sets(
    b: &Body,
    mf: &Option<Vec<Influences4>>,
) -> Vec<(String, Vec<Influences4>, bool)> {
    let mut v = vec![("MakeHuman/hlab".to_string(), b.weights.clone(), false)];
    // An appended garment: MakeHuman's skin rows through hlab's helper rule
    // too (the garment file's own rows are MakeHuman's garment weights, not
    // the helper rule's), so the tee column compares like with like.
    if b.solve_n < b.pos.len() {
        v.push(("MH skin+helper".to_string(), b.weights.clone(), true));
    }
    if let Some(mf) = mf {
        v.push(("ee07642 (file)".into(), mf.clone(), false));
    }
    v.push((
        "default off".into(),
        solve(b, &off_opts(AutoWeightsOptions::default())),
        true,
    ));
    // CHEST_FAST: the default only (parameter sweeps).
    let fast = std::env::var("CHEST_FAST").is_ok();
    if !fast {
        v.push((
            "preset off".into(),
            solve(b, &off_opts(AutoWeightsOptions::for_correctives_runtime())),
            true,
        ));
    }
    v.push(("default".into(), solve(b, &AutoWeightsOptions::default()), true));
    // CHEST_SWAP=v1,v2,..: the default's rows with MakeHuman's at those skin
    // vertices (which rows a fold hangs on).
    if let Ok(list) = std::env::var("CHEST_SWAP") {
        let mut w = v.last().unwrap().1.clone();
        for x in list.split(['/', ',']).filter_map(|x| x.trim_start_matches('v').parse::<usize>().ok()) {
            if x < b.solve_n {
                w[x] = b.weights[x];
            }
        }
        v.push(("default+swap".into(), w, true));
    }
    if !fast {
        v.push((
            "preset".into(),
            solve(b, &AutoWeightsOptions::for_correctives_runtime()),
            true,
        ));
    }
    v
}

/// Clavicle shares and the four fold poses on every body, before (pass
/// off) and after, against MakeHuman's; gate: after, every pose within
/// hlab's 80° on the skin and the tee, the default and the preset.
#[test]
fn chest_stays_on_spine() {
    let bs = bodies();
    if bs.is_empty() {
        eprintln!("chest_fold: no hlab data; skipped");
        return;
    }
    let mut fails = Vec::new();
    for (b, mf) in &bs {
        let Some(u) = upper(&b.skel) else {
            fails.push(format!("{}: no upper body found", b.name));
            continue;
        };
        let bd = bands(b, &u);
        let p = panel(b, &u);
        // hlab's corrective shapes, on the shipped files that carry them.
        let corr = gltf_anim::Glb::parse(&b.glb)
            .and_then(|g| correctives::Correctives::load_all_prims(&g, &b.pos[..b.solve_n]))
            .filter(|c| !c.rules.is_empty());
        eprintln!(
            "{} [bands {}/{}/{} verts, panel {} skin / {} cloth edges, H {:.3} m]",
            b.name,
            bd[0].len(),
            bd[1].len(),
            bd[2].len(),
            p.skin.len(),
            p.cloth.len(),
            u.h
        );
        let mut before: HashMap<String, Vec<(&str, f32, f32)>> = HashMap::new();
        for (label, w, helpers) in weight_sets(b, mf) {
            let rows = if helpers { with_helpers(b, &w) } else { w };
            let sh = [0, 1, 2].map(|k| share(b, &u, &bd[k], &rows));
            let f = folds(b, &u, &p, &rows);
            eprintln!("  {label:<15} {}", fmt_share(&sh));
            eprintln!("  {:<15} fold skin/tee: {}", "", fmt_folds(&f));
            if let Some(c) = &corr {
                let fc = folds_c(b, &u, &p, &rows, Some(c));
                eprintln!("  {:<15} fold+c skin/tee: {}", "", fmt_folds(&fc));
            }
            if let Some(base) = label.strip_suffix(" off") {
                before.insert(base.to_string(), f);
                continue;
            }
            if label != "default" && label != "preset" {
                continue;
            }
            // hlab's gate, where the pass can answer for it: a fold over
            // 80° fails unless it was there with the pass off (spots the
            // pass leaves alone, such as a collar or the cut skin's edges).
            let prev = before.get(&label);
            for (k, (pose, sk, cl)) in f.iter().enumerate() {
                let (ps, pc) = prev.map(|v| (v[k].1, v[k].2)).unwrap_or((0.0, 0.0));
                // Cut-skin files: their skin fragments and transferred
                // garments shift with any change near them; 10° slack.
                let slack = if b.cut { 10.0 } else { 2.0 };
                let bad = |now: f32, was: f32| !now.is_nan() && now > FOLD_GATE && now > was + slack;
                if bad(*sk, ps) || bad(*cl, pc) {
                    fails.push(format!(
                        "{} {label} {pose}: fold {sk:.1}/{cl:.1} (pass off {ps:.1}/{pc:.1})",
                        b.name
                    ));
                }
            }
            // The clavicles stay off the sternum, and the far one off the
            // other side (MakeHuman's: 0.07-0.19, far 0.01; a crowd body's
            // band is 4 vertices, hence the slack over MakeHuman's).
            let mh_sternum = share(b, &u, &bd[0], &b.weights).clav;
            if sh[0].n > 0 && (sh[0].clav > 0.2f32.max(mh_sternum + 0.15) || sh[0].far > 0.05) {
                fails.push(format!(
                    "{} {label}: sternum clavicle share {:.2} (far {:.2})",
                    b.name, sh[0].clav, sh[0].far
                ));
            }
        }
        if b.hero_man && b.name.contains("game") {
            for (what, q) in [
                ("sternum", [0.0f32, 1.48, 0.11]),
                ("upper chest right", [-0.06, 1.47, 0.10]),
            ] {
                if let Some((v, d)) = nearest(&b.pos, &b.skin, q) {
                    eprintln!("  probe {what} (skin v{v}, {:.1} mm off):", 1e3 * d);
                    for (label, w, _) in weight_sets(b, mf) {
                        let r = w[v];
                        let txt: Vec<String> = (0..4)
                            .filter(|&k| r.1[k] > 0.0)
                            .map(|k| {
                                format!("{} {:.2}", b.skel.bones[r.0[k] as usize].name, r.1[k])
                            })
                            .collect();
                        eprintln!("    {label:<15} {}", txt.join(", "));
                    }
                }
            }
        }
    }
    assert!(fails.is_empty(), "chest fold: {fails:#?}");
}

// ------------------------------------------------------------ bend tests

/// Upper-body poses: synthetic on the bind skeleton plus hlab's
/// `test_arms_overhead` clip when the file has it.
fn bend_poses(b: &Body, u: &Upper) -> Vec<(String, Vec<Vec<Mat4>>)> {
    let s = &b.skel;
    let mut v: Vec<(String, Vec<(usize, [f32; 3], f32)>)> = Vec::new();
    // Arm raise: each upper arm towards straight up (both sides).
    let raise = |deg: f32| -> Vec<(usize, [f32; 3], f32)> {
        (0..2)
            .map(|k| {
                let d = normalize(sub(jp(s, u.fore[k]), jp(s, u.arm[k])));
                (u.arm[k], cross(d, Y), deg)
            })
            .collect()
    };
    v.push(("arm_raise150".into(), raise(150.0)));
    // T-pose (arms to horizontal) and A (arms 30° down from rest).
    let rest_drop = {
        let d = normalize(sub(jp(s, u.fore[0]), jp(s, u.arm[0])));
        (-d[1]).asin().to_degrees()
    };
    v.push(("to_T".into(), raise(rest_drop)));
    v.push(("to_A".into(), raise(-30.0)));
    v.push(("shrug25".into(), vec![(u.clav[0], Z, 25.0), (u.clav[1], Z, -25.0)]));
    let mut reach = shoulders(u, 20.0, 0.0);
    reach.push((u.arm[0], Y, -80.0));
    reach.push((u.arm[1], Y, 80.0));
    v.push(("reach_fwd".into(), reach));
    v.push(("shoulders_back20".into(), shoulders(u, -20.0, 0.0)));
    let mut out: Vec<(String, Vec<Vec<Mat4>>)> = v
        .into_iter()
        .map(|(n, r)| (n, vec![pose_of(s, &r)]))
        .collect();
    if let Some(g) = gltf_anim::Glb::parse(&b.glb) {
        let names = g.animation_names();
        let nodes = g.node_names();
        for clip in ["test_arms_overhead", "flex", "idle_gesture"] {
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

#[derive(Clone, Copy, Default)]
struct Bend {
    ridge: usize,
    estr: usize,
    crum: usize,
    /// Shoulder silhouette: largest outward excess around the posed upper
    /// arm axis (mm), both sides.
    balloon: f32,
    /// Chest panel fold (degrees).
    fold: f32,
}

struct Region {
    tris: Vec<[u32; 3]>,
    edges: Vec<(u32, u32, Option<(usize, usize)>)>,
}

fn region(b: &Body, u: &Upper) -> Region {
    let inr = |v: u32| {
        let p = b.pos[v as usize];
        b.skin[v as usize]
            && p[1] > u.waist
            && p[1] < u.neck_y + 0.3 * u.h
            && (p[0] - u.cx).abs() < 1.6 * u.h
    };
    let tris: Vec<[u32; 3]> = b
        .tris
        .iter()
        .copied()
        .filter(|t| t.iter().all(|&v| inr(v)))
        .collect();
    let mut map: HashMap<(u32, u32), Vec<usize>> = HashMap::new();
    for (i, t) in tris.iter().enumerate() {
        for k in 0..3 {
            let (a, c) = (t[k], t[(k + 1) % 3]);
            map.entry((a.min(c), a.max(c))).or_default().push(i);
        }
    }
    let mut edges: Vec<_> = map
        .into_iter()
        .map(|((a, c), f)| (a, c, (f.len() == 2).then(|| (f[0], f[1]))))
        .collect();
    edges.sort_unstable_by_key(|e| (e.0, e.1));
    Region { tris, edges }
}

fn balloon(b: &Body, u: &Upper, q: &[Point3], pose: &[Mat4]) -> f32 {
    let mut worst = 0.0f32;
    for k in 0..2 {
        let (a0, a1) = (jp(&b.skel, u.arm[k]), jp(&b.skel, u.fore[k]));
        let p0 = [pose[u.arm[k]][12], pose[u.arm[k]][13], pose[u.arm[k]][14]];
        let p1 = [pose[u.fore[k]][12], pose[u.fore[k]][13], pose[u.fore[k]][14]];
        let mid = [
            0.5 * (a0[0] + a1[0]),
            0.5 * (a0[1] + a1[1]),
            0.5 * (a0[2] + a1[2]),
        ];
        let la = length(sub(a1, a0));
        let mut near: Vec<f32> = (0..b.pos.len())
            .filter(|&v| b.skin[v] && length(sub(b.pos[v], mid)) < 0.25 * la)
            .map(|v| meshforge::weights::skeleton_roles::seg_closest(a0, a1, b.pos[v]).1.sqrt())
            .collect();
        if near.is_empty() {
            continue;
        }
        near.sort_by(f32::total_cmp);
        let r = near[near.len() / 2];
        let mask: Vec<bool> = (0..b.pos.len())
            .map(|v| {
                let (t, d2) = meshforge::weights::skeleton_roles::seg_closest(a0, a1, b.pos[v]);
                b.skin[v] && t < 0.5 && d2.sqrt() < 1.5 * r
            })
            .collect();
        let (mx, _) = meshforge::weights::metrics::radial_excess(&b.pos, q, &mask, (a0, a1), (p0, p1));
        worst = worst.max(1e3 * mx);
    }
    worst
}

fn bend(b: &Body, u: &Upper, r: &Region, p: &Panel, w: &[Influences4], frames: &[Vec<Mat4>]) -> Bend {
    let rest: Vec<Point3> = r.tris.iter().map(|&t| unit_n(&b.pos, t)).collect();
    let area = |q: &[Point3], t: [u32; 3]| {
        let [a, bb, c] = t.map(|i| q[i as usize]);
        0.5 * length(cross(sub(bb, a), sub(c, a)))
    };
    let mut out = Bend::default();
    for pose in frames {
        let q = skin_lbs(&b.pos, w, &b.skel, pose);
        let now: Vec<Point3> = r.tris.iter().map(|&t| unit_n(&q, t)).collect();
        let (mut ridge, mut estr) = (0, 0);
        for &(a, c, f) in &r.edges {
            let l0 = length(sub(b.pos[a as usize], b.pos[c as usize]));
            let l1 = length(sub(q[a as usize], q[c as usize]));
            if l0 > 0.0 && (l1 > 1.5 * l0 || l1 < 0.5 * l0) {
                estr += 1;
            }
            if let Some((f0, f1)) = f {
                let ang = |x: Point3, y: Point3| dot(x, y).clamp(-1.0, 1.0).acos();
                if ang(now[f0], now[f1]) - ang(rest[f0], rest[f1]) > 40f32.to_radians() {
                    ridge += 1;
                }
            }
        }
        let crum = r
            .tris
            .iter()
            .filter(|&&t| {
                let a0 = area(&b.pos, t);
                a0 > 0.0 && area(&q, t) < 0.15 * a0
            })
            .count();
        out.ridge = out.ridge.max(ridge);
        out.estr = out.estr.max(estr);
        out.crum = out.crum.max(crum);
        out.balloon = out.balloon.max(balloon(b, u, &q, pose));
        let (fd, at) = fold(&b.pos, &q, &p.skin);
        if fd > out.fold && fd > 80.0 && std::env::var("CHEST_WHERE").is_ok() {
            let v = nearest(&b.pos, &b.skin, at).map(|x| x.0).unwrap_or(0);
            eprintln!("    fold {fd:.1} at {at:?} skin v{v}: {:?}", w[v]);
        }
        out.fold = out.fold.max(fd);
    }
    out
}

fn fmt_bend(x: &Bend) -> String {
    format!(
        "ridge {:3} estr {:3} crum {:3} balloon {:5.1} mm fold {:5.1}",
        x.ridge, x.estr, x.crum, x.balloon, x.fold
    )
}

/// The pass against the upper-body bend tests (arm raise, to T, to A,
/// shrug, reach forward, shoulders back, hlab's arms-overhead / flex /
/// idle-gesture clips): no metric worse than both the pass-off weights and
/// MakeHuman's by more than a small slack, on uncut skin (hlab's baseline;
/// the shipped files' numbers are printed, not gated: their skin is cut
/// under the clothes, so the solve sees fragments). Also the locality check: on the
/// shells the heat solve weights, rows changed by the pass outside the
/// chest (below the waist, beyond the shoulder joints: the shoulder cap,
/// the deltoid and the arm; above the head joint) and on the legs must be
/// 0, and on the hands and fingers 0 on any shell. Transferred shells (cut
/// skin islands, garments, the fused base layer) follow the body rows near
/// them and are only counted.
#[test]
fn chest_bend_tests() {
    let bs = bodies();
    if bs.is_empty() {
        eprintln!("chest_fold: no hlab data; skipped");
        return;
    }
    let mut fails = Vec::new();
    for (b, _) in &bs {
        let Some(u) = upper(&b.skel) else {
            fails.push(format!("{}: no upper body found", b.name));
            continue;
        };
        let n = b.solve_n;
        let heat = heat_shell_verts(b);
        let head_y = u.head.map(|h| jp(&b.skel, h)[1]).unwrap_or(f32::INFINITY);
        for (label, base) in [
            ("default", AutoWeightsOptions::default()),
            ("preset", AutoWeightsOptions::for_correctives_runtime()),
        ] {
            let off = solve(b, &off_opts(base.clone()));
            let on = solve(b, &base);
            // Locality of the clavicle pass alone: the face pass runs after
            // it and reads the neck rows it leaves, so with the face pass on
            // the head's rows differ too (the face pass's own locality is
            // checked in `face_jaw_probes`).
            let no_face = AutoWeightsOptions { face_jaw: false, ..base.clone() };
            let (loff, lon) = (solve(b, &off_opts(no_face.clone())), solve(b, &no_face));
            let (off_all, on_all) = (off, on);
            let (off, on) = (&loff, &lon);
            let (mut changed, mut outside, mut hand, mut leg, mut derived) = (0, 0, 0, 0, 0);
            let (mut beyond, mut beyond_max) = (0, 0.0f32);
            let show = std::env::var("CHEST_WHERE").is_ok();
            for v in 0..n {
                if on[v] == off[v] {
                    continue;
                }
                changed += 1;
                let p = b.pos[v];
                let in_hand = wsum(&off[v], |j| u.in_hand[j]) > 0.0 || wsum(&on[v], |j| u.in_hand[j]) > 0.0;
                if in_hand {
                    // Hands and fingers: on any shell.
                    hand += 1;
                }
                if !heat[v] {
                    // A transferred shell (cut skin islands, garments, the
                    // fused base layer): it follows the body rows near it.
                    derived += 1;
                    continue;
                }
                let ax = (p[0] - u.cx).abs();
                let away = p[1] < u.waist || p[1] > head_y || ax > 1.05 * u.h;
                if ax > u.h {
                    beyond += 1;
                    for k in 0..4 {
                        let d = |r: &Influences4, j: u16| {
                            (0..4).filter(|&i| r.0[i] == j).map(|i| r.1[i]).sum::<f32>()
                        };
                        for j in [on[v].0[k], off[v].0[k]] {
                            beyond_max = beyond_max.max((d(&on[v], j) - d(&off[v], j)).abs());
                        }
                    }
                }
                let in_leg = wsum(&off[v], |j| u.in_leg[j]) > 0.0 || wsum(&on[v], |j| u.in_leg[j]) > 0.0;
                outside += away as usize;
                leg += in_leg as usize;
                if show && (away || in_leg || in_hand) {
                    eprintln!("  row v{v} {p:?}: off {:?} on {:?}", off[v], on[v]);
                }
            }
            eprintln!(
                "{} {label}: pass changed {changed} of {n} rows ({derived} on transferred shells); heat shells: {outside} outside the chest/shoulders, {leg} leg/hip, {beyond} past the shoulder joints' x (largest change {beyond_max:.3}); {hand} hand/finger on any shell",
                b.name
            );
            if outside + hand + leg > 0 {
                fails.push(format!(
                    "{} {label}: rows changed outside the region: {outside} / hand {hand} / leg {leg}",
                    b.name
                ));
            }
            if label == "preset" {
                // The bend tests run on the default (the plain export);
                // the preset only differs on dense hands.
                continue;
            }
            let r = region(b, &u);
            let p = panel(b, &u);
            for (pose, frames) in bend_poses(b, &u) {
                let (m, o, x) = (
                    bend(b, &u, &r, &p, &b.weights, &frames),
                    bend(b, &u, &r, &p, &off_all, &frames),
                    bend(b, &u, &r, &p, &on_all, &frames),
                );
                eprintln!("{} {pose}", b.name);
                eprintln!("  MakeHuman/hlab {}", fmt_bend(&m));
                eprintln!("  before         {}", fmt_bend(&o));
                eprintln!("  after          {}", fmt_bend(&x));
                let worse_n = |a: usize, p: usize, q: usize| a > p.max(q) + p.max(q) / 4 + 5;
                if b.cut {
                    // Reported only: the cut skin's fragments are not the
                    // surface hlab weights (see `Body::cut`).
                    continue;
                }
                for (what, bad) in [
                    ("ridge", worse_n(x.ridge, o.ridge, m.ridge)),
                    ("estr", worse_n(x.estr, o.estr, m.estr)),
                    ("crum", worse_n(x.crum, o.crum, m.crum)),
                    ("balloon", x.balloon > o.balloon.max(m.balloon) + 2.0),
                    // Panel folds: worse than both by 10° and over 60°
                    // (the phone tier's coarse rows reach 35-45° where the
                    // pass-off weights fold 22-26°; hlab's gate is 80°).
                    ("fold", x.fold > o.fold.max(m.fold) + 10.0 && x.fold > 60.0),
                ] {
                    if bad {
                        fails.push(format!("{} {pose}: {what} regressed", b.name));
                    }
                }
            }
        }
    }
    assert!(fails.is_empty(), "chest bend tests: {fails:#?}");
}

/// The clavicle pass's coordinates at `p` (see `weights/heat/clavicle.rs`)
/// for each shoulder: `s` / `sh` along the clavicle (3D / floor plane),
/// the front cosine `f`, `drop` / `rise` below / above the clavicle (in
/// clavicle lengths) and `da`, the distance to the upper arm (in its
/// lengths).
fn clav_geo(s: &Skeleton, p: Point3) -> String {
    use meshforge::weights::skeleton_roles::{default_roles, seg_closest, Rig};
    let rig = Rig::new(s, &default_roles(s));
    rig.shoulders
        .iter()
        .take(2)
        .map(|sh| {
            let c = rig.pos[sh.clavicle as usize];
            let d = sub(rig.pos[sh.arm as usize], c);
            let l = length(d);
            let lh = (d[0] * d[0] + d[2] * d[2]).sqrt();
            let u = d.map(|x| x / l);
            let q = sub(p, c);
            let a = dot(q, u);
            let r = sub(q, u.map(|x| x * a));
            let la = length(sub(rig.pos[sh.elbow as usize], rig.pos[sh.arm as usize]));
            let da = seg_closest(rig.pos[sh.arm as usize], rig.pos[sh.elbow as usize], p).1.sqrt() / la;
            format!(
                "[{}: s {:.2} sh {:.2} f {:.2} drop {:.2} rise {:.2} da {:.2}]",
                s.bones[sh.clavicle as usize].name.rsplit(':').next().unwrap_or(""),
                a / l,
                (q[0] * d[0] + q[2] * d[2]) / lh / lh,
                r[2] / length(r),
                (-r[1]).max(0.0) / l,
                r[1].max(0.0) / l,
                da
            )
        })
        .collect::<Vec<_>>()
        .join(" ")
}

/// Clavicle, spine and arm shares on a front grid (2 cm cells, x from the
/// midline, y down from the clavicle heads) for MakeHuman's weights and
/// ours, before and after (`CHEST_GLB=<body.glb>`; default the report's
/// MakeHuman file).
#[test]
#[ignore]
fn chest_diag_map() {
    let path = std::env::var("CHEST_GLB").map(PathBuf::from).unwrap_or_else(|_| {
        home().join("k2-agents/modelii/.k2/inbox/hlab-clavicles-take-the-sternum-tee-folds-163-deg-on-the-chest.files/hero-man-game-makehuman.glb")
    });
    let b = load("diag", &std::fs::read(&path).unwrap());
    let u = upper(&b.skel).unwrap();
    let s = &b.skel;
    if std::env::var("CHEST_NAMES").is_ok() {
        for (i, bn) in s.bones.iter().enumerate() {
            eprintln!("bone {i} {}", bn.name);
        }
    }
    eprintln!(
        "H {:.3} cx {:.3} cy {:.3} waist {:.3} neck {:.3} chest_z {:.3}",
        u.h, u.cx, u.cy, u.waist, u.neck_y, u.chest_z
    );
    for &j in u.spine.iter().chain(&u.clav).chain(&u.arm).chain(u.neck.iter()).chain(u.neck1.iter()) {
        eprintln!("  joint {:<28} {:?}", s.bones[j].name, jp(s, j));
    }
    let off = solve(&b, &off_opts(AutoWeightsOptions::default()));
    let on = solve(&b, &AutoWeightsOptions::default());
    if let Ok(list) = std::env::var("CHEST_ROWS") {
        let idx = common::flat(&b.tris[..b.solve_tris]);
        let mesh = TriMeshRef::new(&b.pos[..b.solve_n], &idx);
        let o8 = AutoWeightsOptions {
            max_influences: 8,
            ..AutoWeightsOptions::default()
        };
        let w8 = auto_weights_with(&mesh, &b.skel, &o8).unwrap().weights8.unwrap();
        let nm = |j: u16| {
            let n = &s.bones[j as usize].name;
            n.rsplit(':').next().unwrap_or(n).to_string()
        };
        for v in list.split(',').filter_map(|x| x.trim_start_matches('v').parse::<usize>().ok()) {
            let r = &w8[v];
            let t8: Vec<String> = (0..8).filter(|&k| r.1[k] > 0.0).map(|k| format!("{} {:.3}", nm(r.0[k]), r.1[k])).collect();
            let r4 = &on[v];
            let t4: Vec<String> = (0..4).filter(|&k| r4.1[k] > 0.0).map(|k| format!("{} {:.3}", nm(r4.0[k]), r4.1[k])).collect();
            let r0 = &off[v];
            let t0: Vec<String> = (0..4).filter(|&k| r0.1[k] > 0.0).map(|k| format!("{} {:.3}", nm(r0.0[k]), r0.1[k])).collect();
            eprintln!("v{v} {:?}\n  8: {}\n  4: {}\n  off: {}", b.pos[v], t8.join(", "), t4.join(", "), t0.join(", "));
            eprintln!("  {}", clav_geo(s, b.pos[v]));
        }
    }
    // CHEST_ARMPIT: the front of each armpit (|x| 0.75-1.15 of the upper arm
    // joint's, 0-10 cm under it, in front of it by 3 cm or more): mean and
    // max upper arm (arm joint and below) and girdle share, MakeHuman / off / on.
    if std::env::var("CHEST_ARMPIT").is_ok() {
        let gird = below(s, &u.clav);
        for (k, side) in ["L", "R"].iter().enumerate() {
            let Some(aj) = joint(s, if k == 0 { &["LeftArm", "LeftUpperArm"] } else { &["RightArm", "RightUpperArm"] }) else { continue };
            let a = jp(s, aj);
            let upper = below(s, &[aj]);
            let ids: Vec<usize> = (0..b.solve_n)
                .filter(|&v| {
                    let p = b.pos[v];
                    let r = p[0] / a[0];
                    b.skin[v] && (0.75..1.15).contains(&r) && (a[1] - 0.10..a[1]).contains(&p[1]) && p[2] > a[2] + 0.03
                })
                .collect();
            if ids.is_empty() {
                continue;
            }
            let st = |w: &[Influences4], f: &dyn Fn(usize) -> bool| {
                let xs: Vec<f32> = ids.iter().map(|&v| wsum(&w[v], f)).collect();
                (xs.iter().sum::<f32>() / xs.len() as f32, xs.iter().copied().fold(0f32, f32::max))
            };
            let ua = |j: usize| upper[j];
            let gd = |j: usize| gird[j];
            let (m, o, n) = (st(&b.weights, &ua), st(&off, &ua), st(&on, &ua));
            let (gm, go, gn) = (st(&b.weights, &gd), st(&off, &gd), st(&on, &gd));
            eprintln!(
                "armpit {side} {} ({} skin v): upper arm MH {:.2}/{:.2} off {:.2}/{:.2} on {:.2}/{:.2} (mean/max); girdle MH {:.2} off {:.2} on {:.2}",
                b.name, ids.len(), m.0, m.1, o.0, o.1, n.0, n.1, gm.0, go.0, gn.0
            );
        }
    }
    // CHEST_BOX=x0,x1,y0,y1,z0: skin rows in the box (MakeHuman / off / on
    // girdle and the pass's coordinates).
    if let Ok(bx) = std::env::var("CHEST_BOX") {
        let c: Vec<f32> = bx.split(['/', ',']).filter_map(|x| x.parse().ok()).collect();
        let gird = below(s, &u.clav);
        let nm = |r: &Influences4| -> String {
            (0..4)
                .filter(|&k| r.1[k] > 0.0)
                .map(|k| format!("{} {:.2}", s.bones[r.0[k] as usize].name.rsplit(':').next().unwrap_or(""), r.1[k]))
                .collect::<Vec<_>>()
                .join(", ")
        };
        for v in 0..b.solve_n {
            let p = b.pos[v];
            if b.skin[v] && c.len() == 5 && (c[0]..c[1]).contains(&p[0]) && (c[2]..c[3]).contains(&p[1]) && p[2] > c[4] {
                eprintln!(
                    "box v{v} {:?} girdle MH {:.2} off {:.2} on {:.2} | on: {} | {}",
                    p.map(|x| (x * 1000.0).round() / 1000.0),
                    wsum(&b.weights[v], |j| gird[j]),
                    wsum(&off[v], |j| gird[j]),
                    wsum(&on[v], |j| gird[j]),
                    nm(&on[v]),
                    clav_geo(s, p)
                );
            }
        }
    }
    let n = normals(&b.pos, &b.tris, &b.skin);
    let chest = *u.spine.last().unwrap();
    let mut tab: std::collections::BTreeMap<(i32, i32), [f32; 10]> = Default::default();
    for v in 0..b.pos.len() {
        let p = b.pos[v];
        if !b.skin[v] || n[v][2] <= 0.3 || p[2] <= u.chest_z || p[0] > u.cx + 0.01 {
            continue;
        }
        let dx = ((u.cx - p[0]) * 50.0).floor() as i32; // the body's right side
        let dy = ((u.cy - p[1]) * 50.0).floor() as i32;
        if dx > 12 || !(-3..16).contains(&dy) {
            continue;
        }
        if std::env::var("CHEST_CELL").ok() == Some(format!("{dy},{dx}")) {
            let c = jp(s, u.clav[1]);
            let d = sub(jp(s, u.arm[1]), c);
            let l = length(d);
            let uu = d.map(|x| x / l);
            let dd = sub(p, c);
            let a = dot(dd, uu);
            let r = sub(dd, uu.map(|x| x * a));
            let name = |w: &Influences4| -> String {
                (0..4)
                    .filter(|&k| w.1[k] > 0.0)
                    .map(|k| format!("{} {:.2}", s.bones[w.0[k] as usize].name.trim_start_matches("mixamorig:"), w.1[k]))
                    .collect::<Vec<_>>()
                    .join(", ")
            };
            eprintln!(
                "v{v} p {p:?} n {:?} s {:.2} f {:.2} drop {:.2} | off: {} | on: {}",
                n[v],
                a / l,
                r[2] / length(r),
                -r[1] / l,
                name(&off[v]),
                name(&on[v])
            );
        }
        let e = tab.entry((dy, dx)).or_default();
        let c = |w: &Influences4| wsum(w, |j| u.clav.contains(&j));
        e[0] += 1.0;
        e[1] += c(&b.weights[v]);
        e[2] += c(&off[v]);
        e[3] += c(&on[v]);
        e[4] += wsum(&b.weights[v], |j| j == chest);
        e[5] += wsum(&on[v], |j| j == chest);
        e[6] += wsum(&off[v], |j| j == u.arm[1]);
        let gird = below(s, &u.clav);
        e[7] += wsum(&b.weights[v], |j| gird[j]);
        e[8] += wsum(&off[v], |j| gird[j]);
        e[9] += wsum(&on[v], |j| gird[j]);
    }
    eprintln!("clavicle share MH / off / on (spine-top MH / on) [right arm off], body's right side; rows: cm below clavicle heads, cols: cm from midline");
    let mut last = i32::MIN;
    let mut line = String::new();
    for ((dy, dx), e) in &tab {
        if *dy != last {
            if !line.is_empty() {
                eprintln!("{line}");
            }
            line = format!("{:+3}cm:", 2 * dy);
            last = *dy;
        }
        let k = e[0];
        if std::env::var("CHEST_GIRDLE").is_ok() {
            line += &format!(
                " | x{:2} {:.2}/{:.2}/{:.2}",
                2 * dx,
                e[7] / k,
                e[8] / k,
                e[9] / k
            );
        } else {
            line += &format!(
                " | x{:2} {:.2}/{:.2}/{:.2} ({:.2}/{:.2}) [{:.2}]",
                2 * dx,
                e[1] / k,
                e[2] / k,
                e[3] / k,
                e[4] / k,
                e[5] / k,
                e[6] / k
            );
        }
    }
    eprintln!("{line}");
    // Distances from hlab's probe points to the nearest bone segments.
    let rig = meshforge::weights::skeleton_roles::Rig::new(
        s,
        &meshforge::weights::skeleton_roles::default_roles(s),
    );
    for q in [[0.0f32, 1.48, 0.11], [-0.06, 1.47, 0.10], [-0.13, 1.33, 0.12]] {
        let mut d: Vec<(f32, String)> = rig
            .bones
            .iter()
            .map(|bs| {
                let (t, d2) = meshforge::weights::skeleton_roles::seg_closest(bs.a, bs.b, q);
                (d2.sqrt(), format!("{} t={t:.2}", s.bones[bs.joint as usize].name))
            })
            .collect();
        d.sort_by(|a, b| a.0.total_cmp(&b.0));
        eprintln!(
            "probe {q:?}: {}",
            d.iter()
                .take(5)
                .map(|(x, n)| format!("{n} {:.1} cm", 100.0 * x))
                .collect::<Vec<_>>()
                .join(", ")
        );
    }
}

// ------------------------------------------------- hlab's probe (2026-12-02)

type M3 = [[f32; 3]; 3];

fn m3_axis(axis: [f32; 3], deg: f32) -> M3 {
    let a = normalize(axis);
    let (s, c) = deg.to_radians().sin_cos();
    let t = 1.0 - c;
    let [x, y, z] = a;
    [
        [t * x * x + c, t * x * y - s * z, t * x * z + s * y],
        [t * x * y + s * z, t * y * y + c, t * y * z - s * x],
        [t * x * z - s * y, t * y * z + s * x, t * z * z + c],
    ]
}

fn m3_mul(a: &M3, b: &M3) -> M3 {
    let mut r = [[0f32; 3]; 3];
    for i in 0..3 {
        for j in 0..3 {
            r[i][j] = (0..3).map(|k| a[i][k] * b[k][j]).sum();
        }
    }
    r
}

fn m3_apply(a: &M3, v: [f32; 3]) -> [f32; 3] {
    [0, 1, 2].map(|i| a[i][0] * v[0] + a[i][1] * v[1] + a[i][2] * v[2])
}

/// The shortest-arc rotation taking unit `f` to unit `t`.
fn m3_arc(f: [f32; 3], t: [f32; 3]) -> M3 {
    let c = dot(f, t).clamp(-1.0, 1.0);
    let ax = cross(f, t);
    if length(ax) < 1e-7 {
        return [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]];
    }
    m3_axis(ax, c.acos().to_degrees())
}

/// hlab's probe pose (hero_tee.rs `animation`): world-frame turns per joint
/// (own = R · own, in list order), world = parent's world · own, and the
/// upper arms set to `arm_direction(lift, heading)` in the parent's frame by
/// the shortest arc from the bind bone direction. Returns posed world
/// matrices for [`skin_lbs`].
fn hlab_pose(s: &Skeleton, arms: Option<(f32, f32)>, turns: &[(&str, [f32; 3], f32)]) -> Vec<Mat4> {
    let n = s.len();
    let id: M3 = [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]];
    let mut own = vec![id; n];
    for &(name, axis, deg) in turns {
        if let Some(j) = common::humanoid::find(s, name) {
            own[j] = m3_mul(&m3_axis(axis, deg), &own[j]);
        }
    }
    let arm = [joint(s, &["LeftArm", "LeftUpperArm"]), joint(s, &["RightArm", "RightUpperArm"])];
    let fore = [joint(s, &["LeftForeArm", "LeftLowerArm"]), joint(s, &["RightForeArm", "RightLowerArm"])];
    let mut world = vec![id; n];
    let mut ph = vec![[0f32; 3]; n];
    for j in 0..n {
        let p = s.bones[j].parent.map(|p| p as usize).filter(|&p| p < j);
        let up = p.map_or(id, |p| world[p]);
        world[j] = m3_mul(&up, &own[j]);
        let h = jp(s, j);
        ph[j] = match p {
            Some(p) => {
                let d = m3_apply(&world[p], sub(h, jp(s, p)));
                [ph[p][0] + d[0], ph[p][1] + d[1], ph[p][2] + d[2]]
            }
            None => h,
        };
        if let Some((lift, heading)) = arms {
            for k in 0..2 {
                if arm[k] == Some(j) {
                    let sign = if k == 0 { 1.0 } else { -1.0 };
                    let from = m3_apply(&up, normalize(sub(jp(s, fore[k].unwrap()), h)));
                    let (l, hd) = (lift.to_radians(), heading.to_radians());
                    let dir = normalize([sign * hd.cos() * l.sin(), -l.cos(), hd.sin() * l.sin()]);
                    let to = m3_apply(&up, dir);
                    world[j] = m3_mul(&m3_arc(normalize(from), normalize(to)), &up);
                }
            }
        }
    }
    (0..n)
        .map(|j| {
            // S(p) = world · (p − head) + posed head, then · bind.
            let r = world[j];
            let h = jp(s, j);
            let rh = m3_apply(&r, h);
            let t = [ph[j][0] - rh[0], ph[j][1] - rh[1], ph[j][2] - rh[2]];
            let mut sm = [0f32; 16];
            for c in 0..3 {
                for rr in 0..3 {
                    sm[c * 4 + rr] = r[rr][c];
                }
            }
            sm[12] = t[0];
            sm[13] = t[1];
            sm[14] = t[2];
            sm[15] = 1.0;
            mat4_mul(&sm, &s.bones[j].bind)
        })
        .collect()
}

/// hlab's fold measure: welded edges with every vertex of both faces at
/// |x| < 0.85 of the upper arm joint's |x| and y above the hips + 0.14 m
/// (1.75 m body), no upper limit; over the vertices in `mask`.
/// Teeth, gums and tongue in hlab's files: vertices whose `COLOR_0` alpha
/// is under 255 (hlab marks them 253 and 254). hlab writes their rows
/// itself (one joint each, or the tongue chain), so a re-solve of a cut
/// file (where our shell classifier may miss the teeth) copies the file's
/// rows there, as hlab's export does.
#[cfg(not(feature = "face"))]
fn hlab_marked(b: &Body) -> Vec<bool> {
    vec![false; b.pos.len()]
}

#[cfg(feature = "face")]
fn hlab_marked(b: &Body) -> Vec<bool> {
    let key = |p: [f32; 3]| [(p[0] * 1e5).round() as i64, (p[1] * 1e5).round() as i64, (p[2] * 1e5).round() as i64];
    let mut set = std::collections::HashSet::new();
    for pi in 0.. {
        let Ok(raw) = meshforge::io::gltf::read_primitive(&b.glb, 0, pi) else {
            break;
        };
        let (Some(pos), Some(col)) = (raw.attribute("POSITION"), raw.attribute("COLOR_0")) else {
            continue;
        };
        for (p, c) in pos.chunks_exact(3).zip(col.chunks_exact(4)) {
            if (c[3] * 255.0).round() < 255.0 {
                set.insert(key([p[0], p[1], p[2]]));
            }
        }
    }
    b.pos.iter().map(|p| set.contains(&key(*p))).collect()
}

fn keep_marked(b: &Body, w: &mut [Influences4], refw: &[Influences4]) {
    if !b.cut {
        return;
    }
    for (v, m) in hlab_marked(b).into_iter().enumerate() {
        if m && v < w.len() && v < refw.len() {
            w[v] = refw[v];
        }
    }
}

/// hlab's panel above the clavicles' heads: the chin, the throat and the
/// neck (the head-down fold hlab reported sits there; the whole panel's
/// maximum can be on the trunk when the rows are re-solved on a cut mesh).
fn chin_panel(b: &Body) -> Vec<([u32; 3], [u32; 3])> {
    let cy = upper(&b.skel).map_or(f32::MIN, |u| u.cy);
    let m: Vec<bool> = (0..b.pos.len()).map(|v| b.skin[v] && b.pos[v][1] > cy).collect();
    hlab_panel(b, &m)
}

fn hlab_panel(b: &Body, mask: &[bool]) -> Vec<([u32; 3], [u32; 3])> {
    let s = &b.skel;
    let (lo, hi) = b.pos.iter().fold((f32::MAX, f32::MIN), |(l, h), p| (l.min(p[1]), h.max(p[1])));
    let k = (hi - lo) / 1.75;
    let hips = jp(s, joint(s, &["Hips"]).unwrap())[1] + 0.14 * k;
    let ax = jp(s, joint(s, &["LeftArm", "LeftUpperArm"]).unwrap())[0].abs();
    let inp = |v: u32| {
        let p = b.pos[v as usize];
        mask[v as usize] && p[0].abs() < 0.85 * ax && p[1] > hips
    };
    let idx = common::flat(&b.tris);
    let wd = weld(&TriMeshRef::new(&b.pos, &idx), 1e-5);
    let mut map: HashMap<(u32, u32), Vec<usize>> = HashMap::new();
    for (t, wt) in wd.tris.iter().enumerate() {
        let src = b.tris[wd.tri_src[t] as usize];
        if !src.iter().all(|&v| inp(v)) {
            continue;
        }
        for q in 0..3 {
            let (a, c) = (wt[q], wt[(q + 1) % 3]);
            if a != c {
                map.entry((a.min(c), a.max(c))).or_default().push(t);
            }
        }
    }
    let mut e: Vec<_> = map
        .into_iter()
        .filter(|(_, f)| f.len() == 2)
        .map(|(k, f)| (k, b.tris[wd.tri_src[f[0]] as usize], b.tris[wd.tri_src[f[1]] as usize]))
        .collect();
    e.sort_unstable_by_key(|x| x.0);
    e.into_iter().map(|(_, a, c)| (a, c)).collect()
}

/// hlab's regression cells (CHEST2_DIR: `{athlete,heavy}-tee-game-{main,92c5c72}.glb`,
/// hlab data, never committed): skin and tee fold under hlab's own "head
/// down forward" and "reach to camera" poses and panel, for MakeHuman's
/// rows (main), the rows shipped at 92c5c72, and re-solved rows (clavicle
/// pass off, face pass off, default); plus the upper arm share at the front
/// of the armpit.
#[test]
fn hlab_probe_cells() {
    let Some(dir) = std::env::var_os("CHEST2_DIR").map(PathBuf::from) else {
        eprintln!("hlab_probe_cells: CHEST2_DIR unset; skipped");
        return;
    };
    let poses: [(&str, (f32, f32), Vec<(&str, [f32; 3], f32)>); 2] = [
        (
            "head_down_fwd",
            (15.0, 30.0),
            vec![("Neck", X, 20.0), ("Head", X, 15.0), ("LeftShoulder", Y, -20.0), ("RightShoulder", Y, 20.0), ("Spine1", X, 8.0)],
        ),
        ("reach_cam", (80.0, 85.0), vec![("LeftShoulder", Y, -25.0), ("RightShoulder", Y, 25.0), ("Spine1", X, 6.0)]),
    ];
    let mut fails = Vec::new();
    let show = std::env::var("CHEST_WHERE").is_ok();
    for who in ["athlete", "heavy"] {
        let read = |t: &str| std::fs::read(dir.join(format!("{who}-tee-game-{t}.glb"))).unwrap();
        let bm = load(&format!("{who} main"), &read("main"));
        let b = load(&format!("{who} 92c5c72"), &read("92c5c72"));
        let off = solve(&b, &off_opts(AutoWeightsOptions::default()));
        let on = solve(&b, &AutoWeightsOptions::default());
        let face_off = solve(&b, &AutoWeightsOptions { face_jaw: false, ..Default::default() });
        let eq = (0..b.pos.len()).filter(|&v| on[v] == b.weights[v]).count();
        let close = (0..b.pos.len()).filter(|&v| (0..4).all(|k| (on[v].1[k] - b.weights[v].1[k]).abs() < 0.02 && on[v].0[k] == b.weights[v].0[k])).count();
        eprintln!(
            "{who}: {} verts ({} skin, {} cloth; main file {}); re-solved default = 92c5c72 file rows on {eq} (same joints within 0.02 on {close})",
            b.pos.len(),
            b.skin.iter().filter(|&&x| x).count(),
            b.cloth.iter().filter(|&&x| x).count(),
            bm.pos.len()
        );
        let mut cells: HashMap<String, f32> = HashMap::new();
        for (label, bb, w) in [("main (MH)", &bm, &bm.weights), ("92c5c72 file", &b, &b.weights), ("solve off", &b, &off), ("solve face off", &b, &face_off), ("solve default", &b, &on)] {
            let skin_p = hlab_panel(bb, &bb.skin);
            let cloth_p = hlab_panel(bb, &bb.cloth);
            let sk = &bb.skel;
            let upper = below(sk, &[joint(sk, &["LeftArm"]).unwrap(), joint(sk, &["RightArm"]).unwrap()]);
            let gird = below(sk, &[joint(sk, &["LeftShoulder"]).unwrap(), joint(sk, &["RightShoulder"]).unwrap()]);
            let nm = |r: &Influences4| -> String {
                (0..4)
                    .filter(|&k| r.1[k] > 0.0)
                    .map(|k| format!("{} {:.2}", sk.bones[r.0[k] as usize].name.rsplit(':').next().unwrap_or(""), r.1[k]))
                    .collect::<Vec<_>>()
                    .join(", ")
            };
            let mut line = format!("  {label:<14}");
            for (pname, arms, turns) in &poses {
                let pose = hlab_pose(sk, Some(*arms), turns);
                let q = skin_lbs(&bb.pos, w, sk, &pose);
                let (fs, ats, es) = fold_edge(&bb.pos, &q, &skin_p);
                let (fc, atc, _) = fold_edge(&bb.pos, &q, &cloth_p);
                line += &format!(
                    "  {pname} skin {fs:5.1} @[{:.0},{:.0},{:.0}] tee {fc:5.1} @[{:.0},{:.0},{:.0}]",
                    ats[0] * 100.0, ats[1] * 100.0, ats[2] * 100.0, atc[0] * 100.0, atc[1] * 100.0, atc[2] * 100.0
                );
                if show {
                    if let Some((ta, tc)) = es {
                        let mut vs: Vec<u32> = ta.iter().chain(&tc).copied().collect();
                        vs.sort_unstable();
                        vs.dedup();
                        for v in vs {
                            let v = v as usize;
                            line += &format!("\n      {pname} v{v} {:?} moved {:.1} mm: {}", bb.pos[v].map(|x| (x * 1000.0).round() / 1000.0), 1e3 * length(sub(q[v], bb.pos[v])), nm(&w[v]));
                        }
                    }
                }
                cells.insert(format!("{label} {pname}"), fs);
            }
            // Upper arm (arm joints and below) and girdle share within 3 cm
            // of the front of each armpit (hlab: 16, 143, 13 cm on the athlete).
            for side in [1.0f32, -1.0] {
                let c = [0.16 * side, 1.43, 0.13];
                for (lay, m) in [("skin", &bb.skin), ("cloth", &bb.cloth)] {
                    let ids: Vec<usize> = (0..bb.pos.len()).filter(|&v| m[v] && length(sub(bb.pos[v], c)) < 0.04).collect();
                    if ids.is_empty() {
                        continue;
                    }
                    let ua = ids.iter().map(|&v| wsum(&w[v], |j| upper[j])).sum::<f32>() / ids.len() as f32;
                    let ua_max = ids.iter().map(|&v| wsum(&w[v], |j| upper[j])).fold(0f32, f32::max);
                    let g = ids.iter().map(|&v| wsum(&w[v], |j| gird[j])).sum::<f32>() / ids.len() as f32;
                    line += &format!("\n      armpit {} {lay} ({} v): upper arm {ua:.2} (max {ua_max:.2}), girdle {g:.2}", if side > 0.0 { "L" } else { "R" }, ids.len());
                }
            }
            eprintln!("{line}");
        }
        // Gate: re-solved default no worse than MakeHuman's + 2°, or the
        // pass off where that is lower than 80°.
        if std::env::var("CHEST2_GATE").is_ok() {
            for (pname, _, _) in &poses {
                let (m, x) = (cells[&format!("main (MH) {pname}")], cells[&format!("solve default {pname}")]);
                let o = cells[&format!("solve off {pname}")];
                if x > m.max(o.min(80.0)) + 2.0 {
                    fails.push(format!("{who} {pname}: skin {x:.1} (MakeHuman {m:.1}, off {o:.1})"));
                }
            }
        }
    }
    assert!(fails.is_empty(), "hlab probe cells: {fails:#?}");
}

/// Face diag (FACE_DIAG=1; hlab data): the jaw's share on the face's
/// midline and cheek profiles, for MakeHuman's rows, the shipped file's and
/// re-solved ones, with the head and jaw bones as the heat solve sees them.
#[test]
#[ignore]
fn face_jaw_diag() {
    use meshforge::weights::bvh::Bvh;
    use meshforge::weights::skeleton_roles::{default_roles, Rig};
    let mut sets: Vec<(String, Body, Vec<(String, Vec<Influences4>)>)> = Vec::new();
    if let Some(dir) = std::env::var_os("CHEST2_DIR").map(PathBuf::from) {
        for who in ["athlete", "heavy"] {
            let read = |t: &str| std::fs::read(dir.join(format!("{who}-tee-game-{t}.glb"))).unwrap();
            let bm = load(&format!("{who} main"), &read("main"));
            let b = load(&format!("{who} 92c5c72"), &read("92c5c72"));
            let on = solve(&b, &AutoWeightsOptions::default());
            let w = b.weights.clone();
            // MakeHuman's rows onto this mesh by nearest vertex.
            let all = vec![true; bm.pos.len()];
            let mh: Vec<Influences4> = (0..b.pos.len())
                .map(|v| match nearest(&bm.pos, &all, b.pos[v]) {
                    Some((u, d)) if d < 1e-3 => bm.weights[u],
                    _ => ([0; 4], [0.0; 4]),
                })
                .collect();
            sets.push((format!("chest2 {who}"), b, vec![("MH".into(), mh), ("92c5c72 file".into(), w), ("re-solved (cut)".into(), on)]));
        }
    }
    std::env::set_var("CHEST_ONLY", std::env::var("FACE_ONLY").unwrap_or_else(|_| "baseline".into()));
    for (b, _) in bodies() {
        let on = solve(&b, &AutoWeightsOptions::default());
        let w = b.weights.clone();
        sets.push((b.name.clone(), b, vec![("hlab file".into(), w), ("default".into(), on)]));
    }
    for (name, b, ws) in &sets {
        let s = &b.skel;
        let roles = default_roles(s);
        let mut rig = Rig::new(s, &roles);
        let skin_tris: Vec<[u32; 3]> = b.tris[..b.solve_tris].iter().copied().filter(|t| t.iter().all(|&v| b.skin[v as usize])).collect();
        let bvh = Bvh::new(&b.pos, &skin_tris);
        rig.fit_leaf_bones(&bvh, 0.75);
        let nm = |j: usize| s.bones[j].name.rsplit(':').next().unwrap_or("").to_string();
        let (Some(head), Some(jaw)) = (joint(s, &["Head"]), joint(s, &["Jaw"])) else { eprintln!("{name}: no head/jaw"); continue };
        let eyes: Vec<usize> = ["LeftEye", "RightEye"].iter().filter_map(|n| joint(s, &[n])).collect();
        let f3 = |p: Point3| format!("[{:.1},{:.1},{:.1}]", p[0] * 100.0, p[1] * 100.0, p[2] * 100.0);
        eprintln!("== {name}");
        for (j, _) in s.bones.iter().enumerate() {
            let n = nm(j);
            if ["Neck", "hl_neck02", "hl_neck03", "Head", "Jaw", "tongue00", "LeftEye"].contains(&n.as_str()) {
                let seg = rig.bones.iter().find(|x| x.joint as usize == j).map(|x| format!(" bone {} -> {}", f3(x.a), f3(x.b))).unwrap_or_default();
                eprintln!("  joint {n} {}{seg}", f3(jp(s, j)));
            }
        }
        let cx = jp(s, head)[0];
        let ey = eyes.iter().map(|&e| jp(s, e)[1]).sum::<f32>() / eyes.len().max(1) as f32;
        let jy = jp(s, jaw)[1];
        mouth_probe(name, b, cx, ey, jy, ws);
        if std::env::var("FACE_MOUTH_ONLY").is_ok() {
            continue;
        }
        let jw = |r: &Influences4, j: usize| (0..4).filter(|&k| r.0[k] as usize == j && r.1[k] > 0.0).map(|k| r.1[k]).sum::<f32>();
        let top = |r: &Influences4| (0..4).filter(|&k| r.1[k] > 0.0).map(|k| format!("{} {:.2}", nm(r.0[k] as usize), r.1[k])).collect::<Vec<_>>().join(" ");
        // Distances from the nose tip to the bones.
        for (lab, x0, x1) in [("mid", 0.0f32, 0.006f32), ("x2.5", 0.02, 0.03), ("x4", 0.035, 0.045), ("x5.5", 0.05, 0.06)] {
            eprintln!("  -- profile {lab} (|x| {:.1}-{:.1} cm), front-most skin vertex per 4 mm of height; eye y {:.1}, jaw y {:.1}", x0 * 100.0, x1 * 100.0, ey * 100.0, jy * 100.0);
            let mut y = ey + 0.03;
            while y > jy - 0.11 {
                let pick = (0..b.solve_n)
                    .filter(|&v| b.skin[v] && (b.pos[v][0] - cx).abs() >= x0 && (b.pos[v][0] - cx).abs() < x1 && b.pos[v][1] <= y && b.pos[v][1] > y - 0.004)
                    .max_by(|&u, &v| b.pos[u][2].total_cmp(&b.pos[v][2]));
                if let Some(v) = pick {
                    let p = b.pos[v];
                    let dj = rig.bones.iter().find(|x| x.joint as usize == jaw).map(|x| x.closest(p).1.sqrt()).unwrap_or(0.0);
                    let dh = rig.bones.iter().find(|x| x.joint as usize == head).map(|x| x.closest(p).1.sqrt()).unwrap_or(0.0);
                    let mut line = format!("  v{v} {} dJ {:.1} dH {:.1} |", f3(p), dj * 100.0, dh * 100.0);
                    for (l, w) in ws {
                        line += &format!(" {l}: J {:.2} ({})", jw(&w[v], jaw), top(&w[v]));
                    }
                    eprintln!("{line}");
                }
                y -= 0.004;
            }
        }
    }
}

/// Lip seam by `face::detect_mouth` from a skeleton hint, against the
/// first weight set's jaw transition on the midline (FACE_DIAG).
#[cfg(feature = "face")]
fn mouth_probe(name: &str, b: &Body, cx: f32, ey: f32, jy: f32, ws: &[(String, Vec<Influences4>)]) {
    use meshforge::face::{detect_mouth, MouthHint, MouthOptions};
    let s = &b.skel;
    let jaw = joint(s, &["Jaw"]).unwrap();
    let span = ey - jy;
    let y0 = jy - 0.85 * span;
    let zf = (0..b.solve_n)
        .filter(|&v| b.skin[v] && (b.pos[v][0] - cx).abs() < 0.01 && (b.pos[v][1] - y0).abs() < 0.01)
        .map(|v| b.pos[v][2])
        .fold(f32::MIN, f32::max);
    let skin_tris: Vec<[u32; 3]> = b.tris[..b.solve_tris].iter().copied().filter(|t| t.iter().all(|&v| b.skin[v as usize])).collect();
    let hint = MouthHint { center: [cx, y0, zf - 0.005], radius: 0.8 * span, up: [0.0, 1.0, 0.0], forward: [0.0, 0.0, 1.0] };
    let m = detect_mouth(&b.pos, &skin_tris, &hint, &MouthOptions::default());
    let f3 = |p: Point3| format!("[{:.1},{:.1},{:.1}]", p[0] * 100.0, p[1] * 100.0, p[2] * 100.0);
    let jw = |r: &Influences4| (0..4).filter(|&k| r.0[k] as usize == jaw && r.1[k] > 0.0).map(|k| r.1[k]).sum::<f32>();
    // The reference seam: on the midline front, the highest vertex whose
    // first set gives Jaw > 0.5, and the lowest above it with Jaw < 0.1.
    let seam = ws.first().map(|(_, w)| {
        let front: Vec<usize> = (0..b.solve_n).filter(|&v| b.skin[v] && (b.pos[v][0] - cx).abs() < 0.004 && b.pos[v][2] > zf - 0.03 && b.pos[v][1] < jy && b.pos[v][1] > jy - 1.5 * span && w[v].1[0] > 0.0).collect();
        let hi_j = front.iter().filter(|&&v| jw(&w[v]) > 0.5).map(|&v| b.pos[v][1]).fold(f32::MIN, f32::max);
        let lo_h = front.iter().filter(|&&v| jw(&w[v]) < 0.1 && b.pos[v][1] > hi_j).map(|&v| b.pos[v][1]).fold(f32::MAX, f32::min);
        (hi_j, lo_h)
    });
    match m {
        Ok(m) => eprintln!(
            "  mouth {name}: hint y {:.1} z {:.1} r {:.1}; centre {} corners {} {} width {:.1} cm, {} contact verts; ref seam (first set) jaw>0.5 up to {:.1}, jaw<0.1 from {:.1}",
            y0 * 100.0, zf * 100.0, 80.0 * span, f3(m.center), f3(m.corner_pos[0]), f3(m.corner_pos[1]), m.width * 100.0, m.contact.len(),
            seam.map_or(0.0, |x| x.0 * 100.0), seam.map_or(0.0, |x| x.1 * 100.0)
        ),
        Err(e) => eprintln!("  mouth {name}: hint y {:.1}: {e}", y0 * 100.0),
    }
}
#[cfg(not(feature = "face"))]
fn mouth_probe(_: &str, _: &Body, _: f32, _: f32, _: f32, _: &[(String, Vec<Influences4>)]) {}

/// CC0 heads: the mouth from the skeleton hint (FACE_DIAG).
#[test]
#[ignore]
#[cfg(feature = "face")]
fn face_mouth_cc0() {
    use meshforge::face::{detect_mouth, MouthHint, MouthOptions};
    for tier in ["full", "game", "phone"] {
        let b = common::cc0_body(tier);
        let s = &b.skel;
        let jy = common::joint_pos(s, "Jaw")[1];
        let ey = common::joint_pos(s, "LeftEye")[1];
        let span = ey - jy;
        let y0 = jy - 0.85 * span;
        let zf = b.positions.iter().filter(|p| p[0].abs() < 0.01 && (p[1] - y0).abs() < 0.01).map(|p| p[2]).fold(f32::MIN, f32::max);
        let hint = MouthHint { center: [0.0, y0, zf - 0.005], radius: 0.8 * span, up: [0.0, 1.0, 0.0], forward: [0.0, 0.0, 1.0] };
        match detect_mouth(&b.positions, &b.tris, &hint, &MouthOptions::default()) {
            Ok(m) => eprintln!("cc0 {tier}: jaw y {:.2} eye y {:.2} hint y {:.2}: centre {:?} corners {:?} width {:.2} cm, {} contacts", jy * 100.0, ey * 100.0, y0 * 100.0, m.center, m.corner_pos, m.width * 100.0, m.contact.len()),
            Err(e) => eprintln!("cc0 {tier}: {e}"),
        }
    }
}

/// The face pass's coordinates on a body with reference rows: the lip seam
/// (where the reference rows' jaw share on the front of the midline goes
/// from under 0.1 above to over 0.5 below), the eyes and the mouth's
/// half-width (0.36 of the interocular distance, as the pass).
struct FaceRef {
    jaw: usize,
    head_set: Vec<bool>,
    cx: f32,
    seam_y: f32,
    seam_z: f32,
    eye_y: f32,
    e: f32,
}

fn face_ref(b: &Body, w: &[Influences4]) -> Option<FaceRef> {
    let s = &b.skel;
    let head = joint(s, &["Head"])?;
    let jaw = joint(s, &["Jaw"])?;
    let eyes = [joint(s, &["LeftEye"])?, joint(s, &["RightEye"])?];
    let (a, c) = (jp(s, eyes[0]), jp(s, eyes[1]));
    let e = length(sub(a, c));
    let cx = 0.5 * (a[0] + c[0]);
    let eye_y = 0.5 * (a[1] + c[1]);
    let head_set = below(s, &[head]);
    let jw = |r: &Influences4| wsum(r, |j| j == jaw);
    let y0 = eye_y - 1.2 * e;
    let zf = (0..b.solve_n)
        .filter(|&v| b.skin[v] && (b.pos[v][0] - cx).abs() < 0.15 * e && (b.pos[v][1] - y0).abs() < 0.15 * e)
        .map(|v| b.pos[v][2])
        .fold(f32::MIN, f32::max);
    let front: Vec<usize> = (0..b.solve_n)
        .filter(|&v| b.skin[v] && w[v].1[0] > 0.0 && (b.pos[v][0] - cx).abs() < 0.07 * e && b.pos[v][2] > zf - 0.4 * e && (b.pos[v][1] - y0).abs() < 0.6 * e)
        .collect();
    let hi_j = front.iter().filter(|&&v| jw(&w[v]) > 0.5).map(|&v| b.pos[v][1]).fold(f32::MIN, f32::max);
    let lo_h = front.iter().filter(|&&v| jw(&w[v]) < 0.1 && b.pos[v][1] > hi_j).map(|&v| b.pos[v][1]).fold(f32::MAX, f32::min);
    if hi_j == f32::MIN || lo_h == f32::MAX {
        return None;
    }
    let seam_y = 0.5 * (hi_j + lo_h);
    let seam_z = front.iter().filter(|&&v| (b.pos[v][1] - seam_y).abs() < 0.1 * e).map(|&v| b.pos[v][2]).fold(f32::MIN, f32::max);
    Some(FaceRef { jaw, head_set, cx, seam_y, seam_z, eye_y, e })
}

/// Probe bands on the skin: nose, upper lip, cheeks above the mouth
/// corners (the jaw should have none), lower lip and chin (the jaw's).
fn face_bands(b: &Body, f: &FaceRef) -> [(&'static str, Vec<usize>); 4] {
    let (e, hw) = (f.e, 0.36 * f.e);
    let mut out: [(&'static str, Vec<usize>); 4] = [("nose", vec![]), ("upper lip", vec![]), ("cheeks", vec![]), ("lower lip+chin", vec![])];
    for v in 0..b.solve_n {
        if !b.skin[v] {
            continue;
        }
        let p = b.pos[v];
        let (x, up, back) = ((p[0] - f.cx).abs(), p[1] - f.seam_y, f.seam_z - p[2]);
        if x < 0.25 * e && up > 0.3 * e && p[1] < f.eye_y - 0.15 * e && back < 0.35 * e {
            out[0].1.push(v);
        } else if x < hw && up > 0.05 * e && up <= 0.3 * e && back < 0.35 * e {
            out[1].1.push(v);
        } else if x > 0.45 * e && x < 0.9 * e && up > 0.15 * e && p[1] < f.eye_y - 0.35 * e && back < 0.8 * e {
            out[2].1.push(v);
        } else if x < hw && up < -0.05 * e && up > -0.6 * e && back < 0.4 * e {
            out[3].1.push(v);
        }
    }
    out
}

/// Jaw open: `Jaw` 20° about +X (the chin down and back).
fn jaw_open_metrics(b: &Body, f: &FaceRef, bands: &[(&str, Vec<usize>); 4], w: &[Influences4]) -> (f32, f32, f32, Point3) {
    let s = &b.skel;
    let pose = hlab_pose(s, None, &[("Jaw", X, 20.0)]);
    let q = skin_lbs(&b.pos, w, s, &pose);
    let rigid = skin_lbs(&b.pos, &vec![([f.jaw as u16, 0, 0, 0], [1.0, 0.0, 0.0, 0.0]); b.pos.len()], s, &pose);
    let ids = &bands[3].1;
    let follow = ids.iter().map(|&v| length(sub(q[v], b.pos[v])) / length(sub(rigid[v], b.pos[v])).max(1e-6)).sum::<f32>() / ids.len().max(1) as f32;
    let above: Vec<usize> = bands[..3].iter().flat_map(|x| x.1.iter().copied()).collect();
    let still = above.iter().map(|&v| length(sub(q[v], b.pos[v]))).sum::<f32>() / above.len().max(1) as f32 * 1000.0;
    // Fold on the face: hlab's measure on the skin above the seam − 1.5 E.
    let lo = f.seam_y - 1.5 * f.e;
    let mask: Vec<bool> = (0..b.pos.len()).map(|v| b.skin[v] && b.pos[v][1] > lo && (b.pos[v][0] - f.cx).abs() < 1.5 * f.e).collect();
    let panel = hlab_panel(b, &mask);
    let (fd, at, edge) = fold_edge(&b.pos, &q, &panel);
    if std::env::var("FACE_WHERE").is_ok() {
        if let Some((ta, tc)) = edge {
            let mut vs: Vec<u32> = ta.iter().chain(&tc).copied().collect();
            vs.sort_unstable();
            vs.dedup();
            for v in vs {
                let v = v as usize;
                let r = &w[v];
                let nm = (0..4).filter(|&k| r.1[k] > 0.0).map(|k| format!("{} {:.2}", s.bones[r.0[k] as usize].name.rsplit(':').next().unwrap_or(""), r.1[k])).collect::<Vec<_>>().join(" ");
                eprintln!("    jo {} v{v} [{:.2},{:.2},{:.2}] back {:.1} {nm}", b.name, b.pos[v][0] * 100.0, b.pos[v][1] * 100.0, b.pos[v][2] * 100.0, (f.seam_z - b.pos[v][2]) * 100.0);
            }
        }
    }
    (follow, still, fd, at)
}

/// The face pass (design §19) on every hlab body with reference rows:
/// the jaw's share and the neck's on the face's probe bands, jaw-open
/// (the chin follows the jaw, the upper face stays) and hlab's head-down
/// fold, for the reference rows (MakeHuman's), the pass off and on; and
/// the locality check (rows the pass changes with hand, finger or leg
/// weight, or below the clavicles: 0). The cut shipped files (CHEST2_DIR)
/// are re-solved on the cut skin, which only approximates hlab's result.
/// Gate (uncut baseline and rc samples): on the bands above the seam the
/// jaw holds at most the reference's + 0.03; the chin follows the jaw at
/// least 0.6 of the way; the bands above the seam move at most 1 mm more
/// than the reference's (mean).
#[test]
fn face_jaw_probes() {
    let mut list: Vec<(Body, Vec<Influences4>)> = bodies().into_iter().map(|(b, _)| {
        let w = b.weights.clone();
        (b, w)
    }).collect();
    if let Some(dir) = std::env::var_os("CHEST2_DIR").map(PathBuf::from) {
        for who in ["athlete", "heavy"] {
            let read = |t: &str| std::fs::read(dir.join(format!("{who}-tee-game-{t}.glb"))).unwrap();
            let bm = load(&format!("chest2 {who} main"), &read("main"));
            let w = bm.weights.clone();
            list.push((bm, w));
        }
    }
    if list.is_empty() {
        eprintln!("face_jaw_probes: no hlab data; skipped");
        return;
    }
    let mut fails = Vec::new();
    for (b, refw) in &list {
        let Some(f) = face_ref(b, refw) else {
            eprintln!("{}: no seam in the reference rows", b.name);
            continue;
        };
        let u = upper(&b.skel);
        let bands = face_bands(b, &f);
        let mut off = solve(b, &AutoWeightsOptions { face_jaw: false, ..Default::default() });
        let mut on = solve(b, &AutoWeightsOptions::default());
        keep_marked(b, &mut off, refw);
        keep_marked(b, &mut on, refw);
        eprintln!(
            "{}: seam y {:.1} z {:.1}, eyes y {:.1}, E {:.1} cm; bands {}",
            b.name, f.seam_y * 100.0, f.seam_z * 100.0, f.eye_y * 100.0, f.e * 100.0,
            bands.iter().map(|x| format!("{} {}", x.0, x.1.len())).collect::<Vec<_>>().join(", ")
        );
        let turns = vec![("Neck", X, 20.0), ("Head", X, 15.0), ("LeftShoulder", Y, -20.0), ("RightShoulder", Y, 20.0), ("Spine1", X, 8.0)];
        let hd_pose = hlab_pose(&b.skel, Some((15.0, 30.0)), &turns);
        let skin_p = hlab_panel(b, &b.skin);
        let chin_p = chin_panel(b);
        let mut jaw_means = Vec::new();
        for (label, w) in [("reference", refw), ("pass off", &off), ("pass on", &on)] {
            let mut line = format!("  {label:<10}");
            let mut jm = Vec::new();
            for (bn, ids) in &bands {
                let n = ids.len().max(1) as f32;
                let j = ids.iter().map(|&v| wsum(&w[v], |k| k == f.jaw)).sum::<f32>() / n;
                let nk = ids.iter().map(|&v| 1.0 - wsum(&w[v], |k| f.head_set[k])).sum::<f32>() / n;
                line += &format!(" | {bn}: jaw {j:.2} neck {nk:.2}");
                jm.push(j);
            }
            let (follow, still, jfold, jat) = jaw_open_metrics(b, &f, &bands, w);
            let q = skin_lbs(&b.pos, w, &b.skel, &hd_pose);
            let (hd, at, edge) = fold_edge(&b.pos, &q, &skin_p);
            let (hc, _, _) = fold_edge(&b.pos, &q, &chin_p);
            if std::env::var("FACE_WHERE").is_ok() {
                if let Some((ta, tc)) = edge {
                    let mut vs: Vec<u32> = ta.iter().chain(&tc).copied().collect();
                    vs.sort_unstable();
                    vs.dedup();
                    for v in vs {
                        let v = v as usize;
                        let r = &w[v];
                        let nm = (0..4).filter(|&k| r.1[k] > 0.0).map(|k| format!("{} {:.2}", b.skel.bones[r.0[k] as usize].name.rsplit(':').next().unwrap_or(""), r.1[k])).collect::<Vec<_>>().join(" ");
                        eprintln!("    hd {label} v{v} [{:.2},{:.2},{:.2}] {nm}", b.pos[v][0] * 100.0, b.pos[v][1] * 100.0, b.pos[v][2] * 100.0);
                    }
                }
            }
            let (um, ux, lm, _, _) = lip_seam(b, &f, w);
            line += &format!(
                " || jaw open: chin follows {follow:.2}, upper face moves {still:.1} mm (mean), face fold {jfold:.1} @[{:.1},{:.1},{:.1}] || head_down skin {hd:.1} @[{:.1},{:.1},{:.1}] chin {hc:.1} || seam rows: upper jaw {um:.2} (max {ux:.2}) lower jaw {lm:.2}",
                jat[0] * 100.0, jat[1] * 100.0, jat[2] * 100.0, at[0] * 100.0, at[1] * 100.0, at[2] * 100.0
            );
            eprintln!("{line}");
            jaw_means.push((jm, follow, still));
        }
        if std::env::var("FACE_WHERE").is_ok() {
            let name = |j: usize| b.skel.bones[j].name.rsplit(':').next().unwrap_or("").to_string();
            let row = |r: &Influences4| (0..4).filter(|&k| r.1[k] > 0.0).map(|k| format!("{} {:.2}", name(r.0[k] as usize), r.1[k])).collect::<Vec<_>>().join(" ");
            let mut js = String::new();
            for j in 0..b.skel.len() {
                let n = name(j);
                if n.contains("pine") || n.contains("eck") || n == "Head" || n == "Jaw" {
                    let p = jp(&b.skel, j);
                    js += &format!(" {n} [{:.1},{:.1},{:.1}]", p[0] * 100.0, (p[1] - f.seam_y) * 100.0, (p[2] - f.seam_z) * 100.0);
                }
            }
            eprintln!("    joints (y, z from the seam, cm):{js}");
            // Under the chin: the front of the neck, 0.6-1.4 E below the seam.
            let ids: Vec<usize> = (0..b.solve_n).filter(|&v| {
                let p = b.pos[v];
                b.skin[v] && (p[0] - f.cx).abs() < 0.5 * f.e && p[1] < f.seam_y - 0.6 * f.e && p[1] > f.seam_y - 1.4 * f.e && p[2] > f.seam_z - 1.0 * f.e
            }).collect();
            for (label, w) in [("reference", refw), ("pass off", &off), ("pass on", &on)] {
                let mut tot = std::collections::BTreeMap::<String, f32>::new();
                for &v in &ids {
                    for k in 0..4 {
                        *tot.entry(name(w[v].0[k] as usize)).or_default() += w[v].1[k] / ids.len().max(1) as f32;
                    }
                }
                let t = tot.iter().filter(|x| *x.1 > 0.01).map(|(k, x)| format!("{k} {x:.2}")).collect::<Vec<_>>().join(" ");
                eprintln!("    under chin ({} rows) {label}: {t}", ids.len());
            }
            let q = skin_lbs(&b.pos, &on, &b.skel, &hd_pose);
            if let (_, _, Some((ta, tc))) = fold_edge(&b.pos, &q, &skin_p) {
                let mut vs: Vec<u32> = ta.iter().chain(&tc).copied().collect();
                vs.sort_unstable();
                vs.dedup();
                for v in vs {
                    let v = v as usize;
                    eprintln!("    hd-on v{v} [{:.1},{:.1},{:.1}] ref: {} | off: {} | on: {}", b.pos[v][0] * 100.0, (b.pos[v][1] - f.seam_y) * 100.0, (b.pos[v][2] - f.seam_z) * 100.0, row(&refw[v]), row(&off[v]), row(&on[v]));
                }
            }
        }
        // Locality.
        let (mut changed, mut hand, mut leg, mut low) = (0, 0, 0, 0);
        if let Some(u) = &u {
            // Changed: some joint's weight moves by more than 1e-4 (the
            // non-body shells share one transfer solve, so a change on the
            // neck can move a sleeve's rows by a few 1e-6).
            let moved = |a: &Influences4, c: &Influences4| {
                let w = |r: &Influences4, j: u16| (0..4).filter(|&k| r.0[k] == j && r.1[k] > 0.0).map(|k| r.1[k]).sum::<f32>();
                a.0.iter().chain(&c.0).any(|&j| (w(a, j) - w(c, j)).abs() > 1e-4)
            };
            for v in 0..b.solve_n {
                if !moved(&on[v], &off[v]) {
                    continue;
                }
                changed += 1;
                let any = |r: &Influences4, m: &[bool]| wsum(r, |j| m[j]) > 0.0;
                hand += (any(&on[v], &u.in_hand) || any(&off[v], &u.in_hand)) as usize;
                leg += (any(&on[v], &u.in_leg) || any(&off[v], &u.in_leg)) as usize;
                if b.pos[v][1] < u.cy {
                    low += 1;
                    if low <= 3 {
                        let p = b.pos[v];
                        let r = |w: &Influences4| (0..4).filter(|&k| w.1[k] > 0.0).map(|k| format!("{} {:.5}", b.skel.bones[w.0[k] as usize].name.rsplit(':').next().unwrap_or(""), w.1[k])).collect::<Vec<_>>().join(" ");
                        eprintln!("    below the clavicles: v{v} [{:.1},{:.1},{:.1}] skin {} | off {} | on {}", p[0] * 100.0, p[1] * 100.0, p[2] * 100.0, b.skin[v], r(&off[v]), r(&on[v]));
                    }
                }
            }
        }
        eprintln!("  locality: pass changed {changed} of {} rows; {hand} hand/finger, {leg} leg/hip, {low} below the clavicles", b.solve_n);
        if hand + leg + low > 0 {
            fails.push(format!("{}: rows changed outside the head: hand {hand} leg {leg} below clavicles {low}", b.name));
        }
        if b.cut {
            continue;
        }
        let (r, x) = (&jaw_means[0], &jaw_means[2]);
        for k in 0..3 {
            if x.0[k] > r.0[k] + 0.03 {
                fails.push(format!("{}: {} jaw {:.2} (reference {:.2})", b.name, bands[k].0, x.0[k], r.0[k]));
            }
        }
        if x.1 < 0.6 {
            fails.push(format!("{}: jaw open, chin follows {:.2}", b.name, x.1));
        }
        if x.2 > r.2 + 1.0 {
            fails.push(format!("{}: jaw open, upper face moves {:.1} mm (reference {:.1})", b.name, x.2, r.2));
        }
    }
    assert!(fails.is_empty(), "face jaw: {fails:#?}");
}

/// The lips' seam rows (design §19.1): skin vertices within 0.1 E of the
/// seam's height, 0.2 E of the middle and 0.15 E of the lips' front, each
/// on the upper or the lower lip by its distance over the (welded) surface
/// to the two lips' anchors (front vertices 0.12–0.3 E over and under the
/// seam). Returns (upper rows' mean and max jaw share, lower rows' mean jaw
/// share, rows on each side).
fn lip_seam(b: &Body, f: &FaceRef, w: &[Influences4]) -> (f32, f32, f32, usize, usize) {
    let e = f.e;
    let idx = common::flat(&b.tris[..b.solve_tris]);
    let wd = weld(&TriMeshRef::new(&b.pos[..b.solve_n], &idx), 1e-5);
    let nw = wd.positions.len();
    let mut nb: Vec<Vec<u32>> = vec![Vec::new(); nw];
    for t in &wd.tris {
        for k in 0..3 {
            let (a, c) = (t[k], t[(k + 1) % 3]);
            if a != c {
                nb[a as usize].push(c);
                nb[c as usize].push(a);
            }
        }
    }
    let m = [f.cx, f.seam_y, f.seam_z];
    let inside: Vec<bool> = wd.positions.iter().map(|p| length(sub(*p, m)) < 0.6 * e).collect();
    let anchor = |p: Point3, up: bool| {
        let dy = if up { p[1] - f.seam_y } else { f.seam_y - p[1] };
        (p[0] - f.cx).abs() < 0.18 * e && f.seam_z - p[2] < 0.3 * e && dy >= 0.12 * e && dy <= 0.3 * e
    };
    let dist = |up: bool| {
        let mut d = vec![f32::INFINITY; nw];
        let mut heap = std::collections::BinaryHeap::new();
        for v in 0..nw {
            if inside[v] && anchor(wd.positions[v], up) {
                d[v] = 0.0;
                heap.push((std::cmp::Reverse(0u32), v));
            }
        }
        while let Some((std::cmp::Reverse(kb), v)) = heap.pop() {
            let dv = f32::from_bits(kb);
            if dv > d[v] {
                continue;
            }
            for &u in &nb[v] {
                let u = u as usize;
                let du = dv + length(sub(wd.positions[u], wd.positions[v]));
                if inside[u] && du < d[u] {
                    d[u] = du;
                    heap.push((std::cmp::Reverse(du.to_bits()), u));
                }
            }
        }
        d
    };
    let (du, dl) = (dist(true), dist(false));
    let (mut su, mut mu, mut nu, mut sl, mut nl) = (0f32, 0f32, 0usize, 0f32, 0usize);
    for v in 0..b.solve_n {
        let p = b.pos[v];
        if !b.skin[v] || (p[0] - f.cx).abs() > 0.2 * e || (p[1] - f.seam_y).abs() > 0.1 * e || f.seam_z - p[2] > 0.15 * e {
            continue;
        }
        let x = wd.vert_map[v] as usize;
        if !du[x].is_finite() && !dl[x].is_finite() {
            continue;
        }
        let j = wsum(&w[v], |k| k == f.jaw);
        if du[x] < dl[x] {
            su += j;
            mu = mu.max(j);
            nu += 1;
        } else {
            sl += j;
            nl += 1;
        }
    }
    (su / nu.max(1) as f32, mu, sl / nl.max(1) as f32, nu, nl)
}

/// hlab's shipped game files for the face pass's follow-up (design §19.1,
/// §19.2; `FACE2_DIR/<who>-game-{makehuman,4eb161b}.glb`, hlab data, never
/// committed): hero man, athlete, heavy and person-1113-01, each with
/// MakeHuman's rows and with meshforge 4eb161b's (hlab's uncut solve, cut
/// and reduced to the game tier by hlab). Per body: "head down forward"
/// (the skin fold over hlab's panel, as `face_jaw_probes`), the lips' seam
/// rows ([`lip_seam`]) and jaw open, for MakeHuman's file, MakeHuman's rows
/// on the 4eb161b file's mesh (nearest vertex: the reduction keeps
/// different vertices for different weights, so the two files' meshes
/// differ), the 4eb161b file's own rows, and the rows re-solved on the
/// 4eb161b file's cut skin with the face pass off, on (the default) and on
/// with the spine cap (`face_throat_cap`, §19.2). Gates against MakeHuman's
/// rows on the same mesh: the default's upper lip seam rows' mean jaw share
/// no more than MakeHuman's + 0.05, the lower lip's at least MakeHuman's −
/// 0.15; with the spine cap, head down (the fold above the clavicles,
/// [`chin_panel`]) no more than 3° over, or under 50°. The default's head
/// down is reported only: hlab's own measure on their rebuilt files gates
/// it.
#[test]
fn face2_shipped() {
    let Some(dir) = std::env::var_os("FACE2_DIR").map(PathBuf::from) else {
        eprintln!("face2_shipped: FACE2_DIR unset; skipped");
        return;
    };
    let mut fails = Vec::new();
    for who in ["hero-man", "athlete", "heavy", "person-1113-01"] {
        let read = |t: &str| std::fs::read(dir.join(format!("{who}-game-{t}.glb"))).ok();
        let (Some(mh), Some(mf)) = (read("makehuman"), read("4eb161b")) else {
            fails.push(format!("{who}: missing files"));
            continue;
        };
        let bm = load(&format!("{who} makehuman"), &mh);
        let bf = load(&format!("{who} 4eb161b"), &mf);
        let all = vec![true; bm.pos.len()];
        let mh_on_f: Vec<Influences4> = (0..bf.pos.len())
            .map(|v| nearest(&bm.pos, &all, bf.pos[v]).map_or(([0; 4], [0.0; 4]), |(u, _)| bm.weights[u]))
            .collect();
        let mut off = solve(&bf, &AutoWeightsOptions { face_jaw: false, ..Default::default() });
        let mut on = solve(&bf, &AutoWeightsOptions::default());
        let mut cap = solve(&bf, &AutoWeightsOptions { face_throat_cap: true, ..Default::default() });
        keep_marked(&bf, &mut off, &bf.weights);
        keep_marked(&bf, &mut on, &bf.weights);
        keep_marked(&bf, &mut cap, &bf.weights);
        let turns = vec![("Neck", X, 20.0), ("Head", X, 15.0), ("LeftShoulder", Y, -20.0), ("RightShoulder", Y, 20.0), ("Spine1", X, 8.0)];
        let row = |label: &str, b: &Body, w: &[Influences4]| -> Option<(f32, f32, f32)> {
            let f = face_ref(b, &b.weights)?;
            let pose = hlab_pose(&b.skel, Some((15.0, 30.0)), &turns);
            let q = skin_lbs(&b.pos, w, &b.skel, &pose);
            let (hd, at, _) = fold_edge(&b.pos, &q, &hlab_panel(b, &b.skin));
            let (hc, ct, _) = fold_edge(&b.pos, &q, &chin_panel(b));
            let (um, ux, lm, nu, nl) = lip_seam(b, &f, w);
            let bands = face_bands(b, &f);
            let (follow, still, jf, _) = jaw_open_metrics(b, &f, &bands, w);
            eprintln!(
                "face2 {who} {label:<16} chin {hc:.1} @[{:.1},{:.1},{:.1}] head_down {hd:.1} @[{:.1},{:.1},{:.1}] | seam rows: upper jaw {um:.2} (max {ux:.2}, {nu}) lower jaw {lm:.2} ({nl}) | jaw open: chin {follow:.2} upper face {still:.1} mm fold {jf:.0}",
                ct[0] * 100.0, ct[1] * 100.0, ct[2] * 100.0, at[0] * 100.0, at[1] * 100.0, at[2] * 100.0
            );
            Some((hc, um, lm))
        };
        let _ = row("makehuman", &bm, &bm.weights);
        let r = row("mh rows on 4eb", &bf, &mh_on_f);
        let _ = row("4eb161b shipped", &bf, &bf.weights);
        let _ = row("solve pass off", &bf, &off);
        let x = row("solve default", &bf, &on);
        let c = row("solve throat cap", &bf, &cap);
        if let (Some(r), Some(c)) = (r, c) {
            if c.0 > r.0 + 3.0 && c.0 > 50.0 {
                fails.push(format!("{who}: throat cap, head down, chin {:.1} (MakeHuman's rows {:.1})", c.0, r.0));
            }
        }
        if let (Some(r), Some(x)) = (r, x) {
            if x.1 > r.1 + 0.05 {
                fails.push(format!("{who}: upper lip seam jaw {:.2} (MakeHuman's {:.2})", x.1, r.1));
            }
            if x.2 < r.2 - 0.15 {
                fails.push(format!("{who}: lower lip seam jaw {:.2} (MakeHuman's {:.2})", x.2, r.2));
            }
        } else {
            fails.push(format!("{who}: no seam"));
        }
    }
    assert!(fails.is_empty(), "face2: {fails:#?}");
}
