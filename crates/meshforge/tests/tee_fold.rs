//! hlab's tee fold (m40 chest3, 2026-12-02): with meshforge 1ee2048's body
//! weights hlab's tee folds more than 10° worse than with MakeHuman's in 47
//! game and 43 hero cells. The tee takes its rows from the body's through
//! hlab's garment steps; with MakeHuman's body rows on the same code the
//! numbers are MakeHuman's, so the body rows going in are the cause.
//!
//! What is measured here (all of it numeric, nothing is written out):
//! - `tee_cells`: hlab's own fold measure, ported (see [`tee_fold`]), on
//!   hlab's tee GLBs as shipped with MakeHuman's and with 1ee2048's rows,
//!   for hlab's nine probe poses and our shoulders back (see [`POSES`]); printed beside hlab's own
//!   numbers from their `cells.txt` when it is given.
//! - `tee_profile`: the spine chain's share (Hips … UpperChest, the neck,
//!   the shoulder girdle, the legs) on the tee and the skin along the front
//!   midline, the front of each armpit and the back midline, binned by
//!   height, for both files; and the rows at hlab's cell spots.
//! - `tee_body`: the same profile on hlab's uncut baseline bodies for
//!   MakeHuman's rows and ours with each pass on or off, the skin fold under
//!   the tee with hlab's measure, and the tee fold through an approximation
//!   of hlab's body-to-tee steps ([`tee_rows`]).
//!
//! The fold (hlab-export `hero_tee::measure`): the largest growth, posed
//! against bind, of the dihedral angle of an edge shared by exactly two of
//! the clothes' triangles (vertices welded by position rounded to 10 µm),
//! over the chest panel: triangles with every vertex at |x| < 0.85 of the
//! upper arm joint's |x| and above the hips joint + 0.14 m (1.75 m body),
//! with no upper limit, so the collar counts. LBS on the file's 4 weights.
//!
//! Inputs are hlab data, never committed: `TEE_GLB` (the folder of
//! `<body>-tee-<tier>-{makehuman,1ee2048}.glb`), `TEE_CELLS` (hlab's
//! `cells.txt`), `MESHFORGE_BASELINE` (hlab's uncut baseline). Each test
//! prints a note and passes without them.
#![cfg(all(feature = "gltf", feature = "face"))]
#![allow(clippy::needless_range_loop, clippy::type_complexity, clippy::too_many_arguments)]

mod common;
#[path = "support/correctives.rs"]
mod correctives;
#[path = "support/gltf_anim.rs"]
mod gltf_anim;

use meshforge::io::gltf::{import_with, ImportOptions};
use meshforge::math::{cross, dot, length, mat4_mul, normalize, sub, Mat4};
use meshforge::weights::metrics::skin_lbs;
use meshforge::weights::{auto_weights_with, AutoWeightsOptions, Influences4, TriMeshRef};
use meshforge::{Point3, Skeleton};
use std::collections::HashMap;
use std::path::{Path, PathBuf};

// ------------------------------------------------------------------ bodies

struct Body {
    name: String,
    pos: Vec<Point3>,
    tris: Vec<[u32; 3]>,
    weights: Vec<Influences4>,
    skel: Skeleton,
    /// Skin vertices (the `skin` material, or the uncut skin part).
    skin: Vec<bool>,
    /// Clothes vertices (the `clothes` material, or an appended garment).
    cloth: Vec<bool>,
    /// Triangles of the clothes.
    cloth_tris: Vec<[u32; 3]>,
    /// Vertices and triangles the weight solve sees.
    solve_n: usize,
    solve_tris: usize,
    /// hlab's corrective shapes and their runtime rules (shipped files).
    corr: Option<correctives::Correctives>,
}

fn import(bytes: &[u8]) -> (Vec<Point3>, Vec<[u32; 3]>, Vec<Influences4>, Skeleton, Vec<i32>) {
    let (scene, _) = import_with(bytes, &ImportOptions::default(), None).unwrap();
    // Every skinned object on the first skinned object's skeleton, merged
    // (game files hold one mesh; hero files split the body and the clothes).
    let first = scene.objects.iter().find(|o| o.mesh.skin_weights().is_some()).unwrap();
    let sk = first.skeleton.unwrap();
    let skel = scene.skeletons[sk].clone();
    let (mut pos, mut tris, mut weights, mut tri_mat) = (Vec::new(), Vec::new(), Vec::new(), Vec::new());
    for o in scene.objects.iter().filter(|o| o.skeleton == Some(sk) && o.mesh.skin_weights().is_some()) {
        let m = &o.mesh;
        let off = pos.len() as u32;
        let (j, w) = m.skin_weights().unwrap().to_fixed4();
        let layer = m.attr(meshforge::AttrDomain::Face, "material").and_then(|a| a.as_i32());
        for f in m.faces() {
            let vs: Vec<u32> = m.face_vertices(f).map(|v| v.index() as u32 + off).collect();
            for t in 1..vs.len() - 1 {
                tris.push([vs[0], vs[t], vs[t + 1]]);
                tri_mat.push(layer.map(|l| l[f.index()]).unwrap_or(0));
            }
        }
        pos.extend_from_slice(m.positions());
        weights.extend(j.into_iter().zip(w));
    }
    (pos, tris, weights, skel, tri_mat)
}

/// A shipped tier file: `skin`, `clothes` and `hair` materials.
fn load_shipped(name: &str, bytes: &[u8]) -> Body {
    let (pos, tris, weights, skel, tri_mat) = import(bytes);
    let mats = meshforge::io::gltf::read_materials(bytes).unwrap_or_default();
    // game files: `skin`, `clothes`, `hair`; hero files: `skin` (twice),
    // `garments`, `eyes`, `groom`
    let is = |m: i32, names: &[&str]| mats.get(m as usize).is_some_and(|x| names.contains(&x.name.as_str()));
    let mut skin = vec![false; pos.len()];
    let mut cloth = vec![false; pos.len()];
    let mut cloth_tris = Vec::new();
    for (t, &m) in tris.iter().zip(&tri_mat) {
        if is(m, &["skin"]) {
            t.iter().for_each(|&v| skin[v as usize] = true);
        } else if is(m, &["clothes", "garments"]) {
            t.iter().for_each(|&v| cloth[v as usize] = true);
            cloth_tris.push(*t);
        }
    }
    let corr = load_correctives(bytes, &pos);
    Body { name: name.into(), solve_n: pos.len(), solve_tris: tris.len(), pos, tris, weights, skel, skin, cloth, cloth_tris, corr }
}

/// hlab's corrective targets and rules from a shipped file (meshopt
/// compressed: decoded with meshforge's own `read_primitive`), matched to
/// the imported vertices by exact position.
fn load_correctives(bytes: &[u8], imported: &[Point3]) -> Option<correctives::Correctives> {
    let g = gltf_anim::Glb::parse(bytes)?;
    let mesh = &g.json["meshes"][0];
    let names: Vec<String> = mesh["extras"]["targetNames"].as_array()?.iter().map(|x| x.as_str().unwrap_or("").to_string()).collect();
    let rules = mesh["extras"]["hlab_correctives"].as_array().cloned().unwrap_or_default();
    if rules.is_empty() {
        return None;
    }
    let key = |p: Point3| p.map(f32::to_bits);
    let mut of: HashMap<[u32; 3], u32> = HashMap::new();
    for (i, p) in imported.iter().enumerate() {
        of.entry(key(*p)).or_insert(i as u32);
    }
    let mut deltas: Vec<Vec<(u32, Point3)>> = vec![Vec::new(); names.len()];
    let mut seen: Vec<std::collections::HashSet<u32>> = vec![Default::default(); names.len()];
    let (mut hit, mut miss) = (0usize, 0usize);
    for pi in 0..mesh["primitives"].as_array()?.len() {
        // a primitive that does not decode (the game files' hair) is
        // skipped, not the whole file's correctives
        let prim = match meshforge::io::gltf::read_primitive(bytes, 0, pi) {
            Ok(p) => p,
            Err(e) => {
                eprintln!("  correctives: primitive {pi} not read ({e:?}); skipped");
                continue;
            }
        };
        let Some(gpos) = prim.attribute("POSITION") else { continue };
        let gmap: Vec<Option<u32>> = gpos.chunks(3).map(|c| of.get(&key([c[0], c[1], c[2]])).copied()).collect();
        hit += gmap.iter().filter(|x| x.is_some()).count();
        miss += gmap.iter().filter(|x| x.is_none()).count();
        for (k, t) in prim.targets.iter().enumerate().take(names.len()) {
            let Some(ch) = t.iter().find(|c| c.name == "POSITION") else { continue };
            for (&gv, &dv) in ch.deltas.indices.iter().zip(&ch.deltas.values) {
                if let Some(Some(iv)) = gmap.get(gv as usize) {
                    if seen[k].insert(*iv) {
                        deltas[k].push((*iv, dv));
                    }
                }
            }
        }
    }
    if miss > 0 {
        eprintln!("  correctives: {hit} file vertices matched, {miss} not");
    }
    Some(correctives::Correctives::from_parts(names, deltas, rules))
}

/// hlab's uncut baseline body (skin first, then the fused base layer; see
/// the baseline README) with a garment file appended as the clothes.
fn load_baseline(name: &str, bytes: &[u8], top: Option<&[u8]>) -> Body {
    let (pos, tris, weights, skel, _) = import(bytes);
    // The skin part's vertex count, from the scene extras.
    let skin_n = baseline_skin_count(bytes).unwrap_or(pos.len());
    let mut skin = vec![false; pos.len()];
    skin[..skin_n].iter_mut().for_each(|x| *x = true);
    let mut b = Body {
        name: name.into(),
        solve_n: pos.len(),
        solve_tris: tris.len(),
        cloth: vec![false; pos.len()],
        cloth_tris: Vec::new(),
        pos,
        tris,
        weights,
        skel,
        skin,
        corr: None,
    };
    if let Some(g) = top {
        let (gp, gt, gw, gs, _) = import(g);
        let jmap: Vec<u16> = gs.bones.iter().map(|x| b.skel.find(&x.name).unwrap_or(0)).collect();
        let off = b.pos.len() as u32;
        b.pos.extend_from_slice(&gp);
        let gt: Vec<[u32; 3]> = gt.iter().map(|t| t.map(|v| v + off)).collect();
        b.tris.extend_from_slice(&gt);
        b.cloth_tris = gt;
        b.weights.extend(gw.iter().map(|(j, w)| (j.map(|x| jmap[x as usize]), *w)));
        b.skin.extend(std::iter::repeat_n(false, gp.len()));
        b.cloth.extend(std::iter::repeat_n(true, gp.len()));
    }
    b
}

fn baseline_skin_count(bytes: &[u8]) -> Option<usize> {
    let len = u32::from_le_bytes(bytes.get(12..16)?.try_into().ok()?) as usize;
    let j: serde_json::Value = serde_json::from_slice(bytes.get(20..20 + len)?).ok()?;
    let parts = j["scenes"][0]["extras"]["hlab_baseline"]["skin_and_base_layer"].as_array()?;
    let s = parts.iter().find(|p| p["part"].as_str().is_some_and(|n| n.contains("skin") || n == "body"))?;
    Some(s["first_vertex"].as_u64()? as usize + s["vertices"].as_u64()? as usize)
}

/// Body height scale (1.75 m body = 1): skin and clothes, not hair.
fn scale_of(b: &Body) -> f32 {
    let (lo, hi) = (0..b.pos.len())
        .filter(|&v| b.skin[v] || b.cloth[v])
        .fold((f32::MAX, f32::MIN), |(l, h), v| (l.min(b.pos[v][1]), h.max(b.pos[v][1])));
    (hi - lo) / 1.75
}

// ------------------------------------------------------------------ joints

/// hlab's default joint name → the GLBs' Mixamo base name.
fn mx(name: &str) -> String {
    match name {
        "Spine2" => "Spine1".into(),
        "UpperChest" => "Spine2".into(),
        "Spine1" => "hl_spine04".into(),
        "Chest" => "hl_spine02".into(),
        "Neck1" => "hl_neck02".into(),
        "Neck2" => "hl_neck03".into(),
        n => n.replace("UpperArm", "Arm").replace("LowerArm", "ForeArm").replace("UpperLeg", "UpLeg").replace("LowerLeg", "Leg"),
    }
}

fn find(s: &Skeleton, hlab_name: &str) -> Option<usize> {
    common::humanoid::find(s, &mx(hlab_name))
}

fn jp(s: &Skeleton, j: usize) -> Point3 {
    let m = &s.bones[j].bind;
    [m[12], m[13], m[14]]
}

fn below(s: &Skeleton, roots: &[usize]) -> Vec<bool> {
    let mut out = vec![false; s.len()];
    for j in 0..s.len() {
        let mut x = Some(j);
        while let Some(y) = x {
            if roots.contains(&y) {
                out[j] = true;
                break;
            }
            x = s.bones[y].parent.map(|p| p as usize);
        }
    }
    out
}

/// Share groups, hlab's names: the spine chain one by one, the neck chain,
/// the girdle (clavicles and everything below), the legs, the rest.
const GROUPS: [&str; 11] = ["Hips", "Spine", "Spine1", "Spine2", "Chest", "UpperChest", "Neck", "Neck1+", "girdle", "legs", "other"];

fn group_of(s: &Skeleton) -> Vec<usize> {
    let r = |n: &str| find(s, n);
    let gird = below(s, &[r("LeftShoulder").unwrap(), r("RightShoulder").unwrap()]);
    let legs = below(s, &[r("LeftUpperLeg").unwrap(), r("RightUpperLeg").unwrap()]);
    let neck1 = below(s, &[r("Neck1").or(r("Head")).unwrap()]);
    (0..s.len())
        .map(|j| {
            for (g, n) in GROUPS[..7].iter().enumerate() {
                if r(n) == Some(j) {
                    return g;
                }
            }
            if neck1[j] {
                7
            } else if gird[j] {
                8
            } else if legs[j] {
                9
            } else {
                10
            }
        })
        .collect()
}

fn shares(w: &Influences4, g: &[usize]) -> [f32; 11] {
    let mut out = [0f32; 11];
    for k in 0..4 {
        if w.1[k] > 0.0 {
            out[g[w.0[k] as usize]] += w.1[k];
        }
    }
    out
}

fn fmt_shares(x: &[f32; 11]) -> String {
    GROUPS
        .iter()
        .zip(x)
        .filter(|(_, &v)| v >= 0.005)
        .map(|(n, v)| format!("{n} {v:.2}"))
        .collect::<Vec<_>>()
        .join(" ")
}

fn row_names(s: &Skeleton, w: &Influences4) -> String {
    (0..4)
        .filter(|&k| w.1[k] > 0.004)
        .map(|k| format!("{} {:.2}", s.bones[w.0[k] as usize].name.rsplit(':').next().unwrap_or(""), w.1[k]))
        .collect::<Vec<_>>()
        .join(" ")
}

// ------------------------------------------------------------------- poses

type M3 = [[f32; 3]; 3];
const ID3: M3 = [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]];

fn m3_axis(axis: [f32; 3], deg: f32) -> M3 {
    let [x, y, z] = normalize(axis);
    let (s, c) = deg.to_radians().sin_cos();
    let t = 1.0 - c;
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

fn m3_arc(f: [f32; 3], t: [f32; 3]) -> M3 {
    let c = dot(f, t).clamp(-1.0, 1.0);
    let ax = cross(f, t);
    if length(ax) < 1e-7 {
        return ID3;
    }
    m3_axis(ax, c.acos().to_degrees())
}

const X: [f32; 3] = [1.0, 0.0, 0.0];
const Y: [f32; 3] = [0.0, 1.0, 0.0];
const Z: [f32; 3] = [0.0, 0.0, 1.0];

/// hlab's nine probe poses (`hero_tee::poses()` at hlab 74b9862d0, as data
/// in their poses.json): arms (lift, heading) and world-frame turns by
/// hlab's default joint names; then "shoulders back", ours (hlab's gate has
/// the cell, their poses.json at 74b9862d0 does not): the clavicles turned
/// 20° back, the mirror of "shoulders forward down"'s turn.
const POSES: [(&str, Option<(f32, f32)>, &[(&str, [f32; 3], f32)]); 10] = [
    (
        "shoulders forward down",
        Some((8.0, 15.0)),
        &[("LeftShoulder", Y, -20.0), ("RightShoulder", Y, 20.0), ("LeftShoulder", Z, -8.0), ("RightShoulder", Z, 8.0)],
    ),
    (
        "head down forward",
        Some((15.0, 30.0)),
        &[("Neck", X, 20.0), ("Head", X, 15.0), ("LeftShoulder", Y, -20.0), ("RightShoulder", Y, 20.0), ("Spine2", X, 8.0)],
    ),
    ("reach to camera", Some((80.0, 85.0)), &[("LeftShoulder", Y, -25.0), ("RightShoulder", Y, 25.0), ("Spine2", X, 6.0)]),
    ("reach forward", Some((90.0, 85.0)), &[]),
    (
        "hunch",
        Some((10.0, 10.0)),
        &[("LeftShoulder", Y, -15.0), ("RightShoulder", Y, 15.0), ("Spine1", X, 8.0), ("Spine2", X, 8.0)],
    ),
    (
        "forward raised twist",
        Some((15.0, 30.0)),
        &[
            ("LeftShoulder", Y, -25.0),
            ("RightShoulder", Y, 25.0),
            ("LeftShoulder", Z, 12.0),
            ("RightShoulder", Z, -12.0),
            ("Spine1", Y, 8.0),
            ("Spine2", Y, 8.0),
        ],
    ),
    ("bow", None, &[("Spine", X, 14.0), ("Spine1", X, 12.0), ("Spine2", X, 12.0), ("Chest", X, 10.0), ("UpperChest", X, 8.0)]),
    ("arms raised", Some((170.0, 10.0)), &[]),
    ("big shrug", Some((10.0, 10.0)), &[("LeftShoulder", Z, 28.0), ("RightShoulder", Z, -28.0)]),
    ("shoulders back", Some((8.0, -15.0)), &[("LeftShoulder", Y, 20.0), ("RightShoulder", Y, -20.0)]),
];

/// hlab's pose (`hero_tee::animation`): world-frame turns per joint (own =
/// R · own, in list order), world = parent's world · own, root first; the
/// upper arms set to `arm_direction(lift, heading, side)` in the parent's
/// frame by the shortest arc from the bind bone direction. Posed world
/// matrices for [`skin_lbs`].
fn hlab_pose(s: &Skeleton, arms: Option<(f32, f32)>, turns: &[(&str, [f32; 3], f32)]) -> Vec<Mat4> {
    let n = s.len();
    let mut own = vec![ID3; n];
    for &(name, axis, deg) in turns {
        if let Some(j) = find(s, name) {
            own[j] = m3_mul(&m3_axis(axis, deg), &own[j]);
        }
    }
    let arm = [find(s, "LeftUpperArm"), find(s, "RightUpperArm")];
    let fore = [find(s, "LeftLowerArm"), find(s, "RightLowerArm")];
    let mut world = vec![ID3; n];
    let mut ph = vec![[0f32; 3]; n];
    for j in 0..n {
        let p = s.bones[j].parent.map(|p| p as usize).filter(|&p| p < j);
        let up = p.map_or(ID3, |p| world[p]);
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

// ------------------------------------------------------------------ measure

/// The panel's edges: pairs of triangles (of `tris`) sharing a welded edge
/// that exactly two of `tris` share, both inside hlab's chest panel.
fn panel_edges(b: &Body, tris: &[[u32; 3]], keep: impl Fn(u32) -> bool) -> Vec<([u32; 3], [u32; 3])> {
    let s = &b.skel;
    let k = scale_of(b);
    let hips = jp(s, find(s, "Hips").unwrap())[1] + 0.14 * k;
    let ax = jp(s, find(s, "LeftUpperArm").unwrap())[0].abs();
    let inp = |v: u32| {
        let p = b.pos[v as usize];
        p[0].abs() < 0.85 * ax && p[1] > hips && keep(v)
    };
    let key = |p: Point3| p.map(|x| (x * 1e5).round() as i32);
    let mut weld: HashMap<[i32; 3], u32> = HashMap::new();
    let mut id = HashMap::new();
    for t in tris {
        for &v in t {
            let n = weld.len() as u32;
            id.insert(v, *weld.entry(key(b.pos[v as usize])).or_insert(n));
        }
    }
    let mut edges: HashMap<(u32, u32), Vec<usize>> = HashMap::new();
    for (f, t) in tris.iter().enumerate() {
        for q in 0..3 {
            let (x, y) = (id[&t[q]], id[&t[(q + 1) % 3]]);
            if x != y {
                edges.entry((x.min(y), x.max(y))).or_default().push(f);
            }
        }
    }
    let panel: Vec<bool> = tris.iter().map(|t| t.iter().all(|&v| inp(v))).collect();
    let mut out: Vec<_> = edges
        .into_iter()
        .filter(|(_, f)| f.len() == 2 && panel[f[0]] && panel[f[1]])
        .map(|(e, f)| (e, tris[f[0]], tris[f[1]]))
        .collect();
    out.sort_unstable_by_key(|x| x.0);
    out.into_iter().map(|(_, a, c)| (a, c)).collect()
}

fn unit_n(p: &[Point3], t: [u32; 3]) -> Option<Point3> {
    let [a, b, c] = t.map(|i| p[i as usize]);
    let n = cross(sub(b, a), sub(c, a));
    let l = length(n);
    (l > 1e-12).then(|| n.map(|x| x / l))
}

/// Largest dihedral growth (degrees), the rest centroid of its first face,
/// and the edge.
fn tee_fold(rest: &[Point3], posed: &[Point3], edges: &[([u32; 3], [u32; 3])]) -> (f32, Point3, Option<([u32; 3], [u32; 3])>) {
    let mut best = (0.0f32, [0.0; 3], None);
    for &(a, c) in edges {
        let (Some(a0), Some(c0), Some(a1), Some(c1)) = (unit_n(rest, a), unit_n(rest, c), unit_n(posed, a), unit_n(posed, c)) else {
            continue;
        };
        let ang = |x: Point3, y: Point3| dot(x, y).clamp(-1.0, 1.0).acos().to_degrees();
        let d = ang(a1, c1) - ang(a0, c0);
        if d > best.0 {
            let m = a.iter().fold([0f32; 3], |s, &v| {
                let q = rest[v as usize];
                [s[0] + q[0] / 3.0, s[1] + q[1] / 3.0, s[2] + q[2] / 3.0]
            });
            best = (d, m, Some((a, c)));
        }
    }
    best
}

/// Fold per probe pose: (fold, where). Plain LBS.
fn pose_folds(b: &Body, w: &[Influences4], edges: &[([u32; 3], [u32; 3])]) -> Vec<(f32, Point3)> {
    pose_folds_c(b, w, edges, false)
}

/// [`pose_folds`], with hlab's correctives keyed by their runtime rules
/// (added in bind space before skinning) when `keyed` and the file has them.
fn pose_folds_c(b: &Body, w: &[Influences4], edges: &[([u32; 3], [u32; 3])], keyed: bool) -> Vec<(f32, Point3)> {
    POSES
        .iter()
        .map(|(_, arms, turns)| {
            let pose = hlab_pose(&b.skel, *arms, turns);
            let src = match (&b.corr, keyed) {
                (Some(c), true) => c.rules_only(&b.skel, &pose, &b.pos),
                _ => b.pos.clone(),
            };
            let q = skin_lbs(&src, w, &b.skel, &pose);
            let (f, at, _) = tee_fold(&b.pos, &q, edges);
            (f, at)
        })
        .collect()
}

fn cm(p: Point3) -> String {
    format!("[{:.0},{:.0},{:.0}]", p[0] * 100.0, p[1] * 100.0, p[2] * 100.0)
}

/// hlab's cells: (body, tier, pose) → (overnight, 1ee2048).
fn hlab_cells() -> HashMap<(String, String, String), (f32, f32)> {
    let mut out = HashMap::new();
    let Some(p) = std::env::var_os("TEE_CELLS") else { return out };
    let Ok(text) = std::fs::read_to_string(p) else { return out };
    for l in text.lines() {
        let f: Vec<&str> = l.split(" | ").collect();
        if f.len() != 4 || !f[3].starts_with("overnight") {
            continue;
        }
        let nums: Vec<f32> = f[3].split_whitespace().filter_map(|x| x.parse().ok()).collect();
        if nums.len() >= 2 {
            out.insert((f[0].to_string(), f[1].to_string(), f[2].to_string()), (nums[0], nums[1]));
        }
    }
    out
}

/// hlab's listed corners per cell: (body, tier, pose) → [(which, point
/// in m, hlab's row text)], `which` = "1ee2048 worst" or "MH at the same spot".
fn hlab_corners() -> HashMap<(String, String, String), Vec<(String, Point3, String)>> {
    let mut out: HashMap<_, Vec<_>> = HashMap::new();
    let Some(p) = std::env::var_os("TEE_CELLS") else { return out };
    let Ok(text) = std::fs::read_to_string(p) else { return out };
    let mut cur: Option<(String, String, String)> = None;
    for l in text.lines() {
        let f: Vec<&str> = l.split(" | ").collect();
        if f.len() == 4 && f[3].starts_with("overnight") {
            cur = Some((f[0].to_string(), f[1].to_string(), f[2].to_string()));
            continue;
        }
        let Some(c) = &cur else { continue };
        let t = l.trim();
        let which = if t.starts_with("1ee2048 worst") {
            "1ee2048"
        } else if t.starts_with("MH at the same spot") {
            "MH"
        } else {
            continue;
        };
        // the corners: "[x,y,z] Name w Name w ..." separated by " ; " after the last '|'
        let tail = t.rsplit(" | ").next().unwrap_or("");
        for corner in tail.split(" ; ") {
            let Some(end) = corner.find(']') else { continue };
            let xyz: Vec<f32> = corner[1..end].split(',').filter_map(|x| x.trim().parse().ok()).collect();
            if xyz.len() == 3 {
                out.entry(c.clone()).or_default().push((which.to_string(), [xyz[0] / 100.0, xyz[1] / 100.0, xyz[2] / 100.0], corner[end + 1..].trim().to_string()));
            }
        }
    }
    out
}

fn glb_pairs() -> Option<(PathBuf, Vec<(String, String)>)> {
    let dir = PathBuf::from(std::env::var_os("TEE_GLB")?);
    let only = std::env::var("TEE_ONLY").ok();
    let mut out = Vec::new();
    for body in ["man", "athlete", "heavy", "older", "tall", "r51_random2"] {
        for tier in ["game", "hero"] {
            if only.as_ref().is_some_and(|o| !o.split(',').any(|x| x == body || x == tier || x == format!("{body}-{tier}"))) {
                continue;
            }
            if dir.join(format!("{body}-tee-{tier}-makehuman.glb")).exists() && dir.join(format!("{body}-tee-{tier}-1ee2048.glb")).exists() {
                out.push((body.to_string(), tier.to_string()));
            }
        }
    }
    Some((dir, out))
}

fn read_pair(dir: &Path, body: &str, tier: &str) -> (Body, Body) {
    let rd = |v: &str| {
        let p = dir.join(format!("{body}-tee-{tier}-{v}.glb"));
        load_shipped(&format!("{body} {tier} {v}"), &std::fs::read(&p).unwrap())
    };
    (rd("makehuman"), rd("1ee2048"))
}

/// hlab's measure on hlab's tee files, against hlab's numbers.
#[test]
fn tee_cells() {
    let Some((dir, pairs)) = glb_pairs() else {
        eprintln!("tee_cells: TEE_GLB unset; skipped");
        return;
    };
    assert!(!pairs.is_empty(), "TEE_GLB has no tee GLB pairs");
    let cells = hlab_cells();
    let corners = hlab_corners();
    let mut worst_gap = 0f32;
    for (body, tier) in pairs {
        let (mh, ours) = read_pair(&dir, &body, &tier);
        let same_mesh = mh.pos.len() == ours.pos.len() && mh.pos.iter().zip(&ours.pos).all(|(a, b)| a == b);
        eprintln!(
            "{body} {tier}: {} verts ({} skin, {} cloth, {} cloth tris), same mesh in both files: {same_mesh}, scale {:.3}",
            mh.pos.len(),
            mh.skin.iter().filter(|&&x| x).count(),
            mh.cloth.iter().filter(|&&x| x).count(),
            mh.cloth_tris.len(),
            scale_of(&mh)
        );
        let nc = |b: &Body| b.cloth.iter().filter(|&&x| x).count();
        let cl_same = nc(&mh) == nc(&ours) && (0..mh.pos.len().min(ours.pos.len())).filter(|&v| mh.cloth[v]).all(|v| mh.pos[v] == ours.pos[v]);
        eprintln!("  cloth verts MH {} / 1ee2048 {}, cloth positions identical: {cl_same}", nc(&mh), nc(&ours));
        // the files' rows at hlab's listed corners (first listed pose of this body and tier)
        if std::env::var("TEE_ROWS").is_ok() {
            let mut seen = std::collections::HashSet::new();
            for ((cb, ct, cp), list) in &corners {
                if *cb != body || *ct != tier {
                    continue;
                }
                for (which, p, txt) in list {
                    if !seen.insert((which.clone(), p.map(|x| (x * 1e3) as i32))) {
                        continue;
                    }
                    let f = if which == "MH" { &mh } else { &ours };
                    let v = (0..f.pos.len()).filter(|&v| f.cloth[v]).min_by(|&a, &c| length(sub(f.pos[a], *p)).total_cmp(&length(sub(f.pos[c], *p)))).unwrap();
                    eprintln!(
                        "    row {which:<7} {} ({cp}): file v{v} at {:.1} mm: {} | hlab: {txt}",
                        cm(*p),
                        length(sub(f.pos[v], *p)) * 1e3,
                        row_names(&f.skel, &f.weights[v])
                    );
                }
            }
        }
        let e_mh = panel_edges(&mh, &mh.cloth_tris, |_| true);
        let e_ours = panel_edges(&ours, &ours.cloth_tris, |_| true);
        // TEE_NEAR=x,y,z (cm): the edges near that point, per pose, both files
        if let Some(c) = std::env::var("TEE_NEAR").ok().map(|t| t.split(',').filter_map(|x| x.parse::<f32>().ok()).map(|x| x / 100.0).collect::<Vec<_>>()) {
            let c = [c[0], c[1], c[2]];
            for (lab, f, e) in [("MH", &mh, &e_mh), ("1ee2048", &ours, &e_ours)] {
                let near: Vec<_> = e.iter().filter(|(a, _)| length(sub(f.pos[a[0] as usize], c)) < 0.03).copied().collect();
                // every cloth tri near c, and how many faces each welded edge has
                let key = |p: Point3| p.map(|x| (x * 1e5).round() as i32);
                let mut cnt: HashMap<([i32; 3], [i32; 3]), usize> = HashMap::new();
                for t in &f.cloth_tris {
                    for q in 0..3 {
                        let (a, b) = (key(f.pos[t[q] as usize]), key(f.pos[t[(q + 1) % 3] as usize]));
                        if a != b {
                            *cnt.entry((a.min(b), a.max(b))).or_default() += 1;
                        }
                    }
                }
                let mut hist = [0usize; 5];
                for t in f.cloth_tris.iter().filter(|t| length(sub(f.pos[t[0] as usize], c)) < 0.03) {
                    for q in 0..3 {
                        let (a, b) = (key(f.pos[t[q] as usize]), key(f.pos[t[(q + 1) % 3] as usize]));
                        hist[cnt[&(a.min(b), a.max(b))].min(4)] += 1;
                    }
                }
                eprintln!("  near {} {lab}: {} panel edges; face counts of edges of tris near (0..4+) {hist:?}", cm(c), near.len());
                for (pname, arms, turns) in POSES.iter().take(3) {
                    let pose = hlab_pose(&f.skel, *arms, turns);
                    let src = f.corr.as_ref().map_or_else(|| f.pos.clone(), |c| c.rules_only(&f.skel, &pose, &f.pos));
                    let q = skin_lbs(&src, &f.weights, &f.skel, &pose);
                    let mut g: Vec<(f32, [u32; 3], [u32; 3])> = near.iter().map(|&(a, b)| (tee_fold(&f.pos, &q, &[(a, b)]).0, a, b)).collect();
                    g.sort_by(|x, y| y.0.total_cmp(&x.0));
                    for (d, a, b) in g.iter().take(3) {
                        let mv = |v: u32| length(sub(q[v as usize], f.pos[v as usize])) * 1e3;
                        eprintln!("    {pname:<22} {d:6.1} faces {a:?} {b:?} moved {:.0}/{:.0}/{:.0} mm; rows {} | {} | {}", mv(a[0]), mv(a[1]), mv(a[2]), row_names(&f.skel, &f.weights[a[0] as usize]), row_names(&f.skel, &f.weights[a[1] as usize]), row_names(&f.skel, &f.weights[a[2] as usize]));
                    }
                }
            }
        }
        let f_mh = pose_folds(&mh, &mh.weights, &e_mh);
        let f_ours = pose_folds(&ours, &ours.weights, &e_ours);
        let k_mh = pose_folds_c(&mh, &mh.weights, &e_mh, true);
        let k_ours = pose_folds_c(&ours, &ours.weights, &e_ours, true);
        eprintln!("  correctives: MH {} rules, 1ee2048 {} rules", mh.corr.as_ref().map_or(0, |c| c.rules.len()), ours.corr.as_ref().map_or(0, |c| c.rules.len()));
        for (i, (pname, _, _)) in POSES.iter().enumerate() {
            let h = cells.get(&(body.clone(), tier.clone(), pname.to_string()));
            let hs = h.map_or(String::from("(not a listed cell)"), |(a, b)| format!("hlab {a:5.1} -> {b:5.1}"));
            if let Some((a, b)) = h {
                worst_gap = worst_gap.max((a - k_mh[i].0).abs()).max((b - k_ours[i].0).abs());
            }
            eprintln!(
                "  {pname:<22} LBS MH {:5.1} -> 1ee2048 {:5.1} | keyed MH {:5.1} @{} -> 1ee2048 {:5.1} @{}   {hs}",
                f_mh[i].0,
                f_ours[i].0,
                k_mh[i].0,
                cm(k_mh[i].1),
                k_ours[i].0,
                cm(k_ours[i].1)
            );
        }
    }
    eprintln!("tee_cells: largest gap to hlab's listed cells {worst_gap:.1} deg");
}

// ----------------------------------------------------------------- profile

/// Profile lines over vertices in `mask`: (label, vertices per height bin).
fn lines(b: &Body, mask: &[bool]) -> Vec<(String, Vec<(f32, Vec<usize>)>)> {
    let s = &b.skel;
    let k = scale_of(b);
    let hips = jp(s, find(s, "Hips").unwrap());
    let neck = jp(s, find(s, "Neck").unwrap());
    let ax = jp(s, find(s, "LeftUpperArm").unwrap())[0].abs();
    let step = 0.03 * k;
    let nb = ((neck[1] + 0.06 * k - hips[1]) / step).ceil() as usize;
    let mut out = Vec::new();
    // front midline, front of each armpit (0.75 of the arm joint's x), back midline
    for (label, xc, front) in [("front mid", 0.0f32, true), ("front x=+0.75A", 0.75 * ax, true), ("back mid", 0.0, false), ("back x=+0.5A", 0.5 * ax, false), ("back x=+0.75A", 0.75 * ax, false), ("back x=+1.0A", 1.0 * ax, false)] {
        let mut bins = vec![Vec::new(); nb];
        for v in 0..b.pos.len() {
            let p = b.pos[v];
            if !mask[v] || (p[0] - xc).abs() > 0.015 * k || p[1] < hips[1] {
                continue;
            }
            let i = ((p[1] - hips[1]) / step) as usize;
            if i >= nb {
                continue;
            }
            bins[i].push(v);
        }
        // the outermost surface only: the front (back) half of the bin's z range
        let bins = bins
            .into_iter()
            .enumerate()
            .map(|(i, vs)| {
                let (lo, hi) = vs.iter().fold((f32::MAX, f32::MIN), |(l, h), &v| (l.min(b.pos[v][2]), h.max(b.pos[v][2])));
                let mid = 0.5 * (lo + hi);
                let vs: Vec<usize> = vs.into_iter().filter(|&v| if front { b.pos[v][2] > mid } else { b.pos[v][2] < mid }).collect();
                (hips[1] + (i as f32 + 0.5) * step, vs)
            })
            .collect();
        out.push((label.to_string(), bins));
    }
    out
}

fn mean_shares(w: &[Influences4], g: &[usize], vs: &[usize]) -> [f32; 11] {
    let mut a = [0f32; 11];
    for &v in vs {
        let s = shares(&w[v], g);
        for i in 0..11 {
            a[i] += s[i] / vs.len() as f32;
        }
    }
    a
}

fn print_profile(b: &Body, mask: &[bool], sets: &[(&str, &[Influences4])]) {
    let g = group_of(&b.skel);
    for (label, bins) in lines(b, mask) {
        eprintln!("   -- {label}");
        for (y, vs) in bins.iter().rev() {
            if vs.is_empty() {
                continue;
            }
            let z = vs.iter().map(|&v| b.pos[v][2]).sum::<f32>() / vs.len() as f32;
            for (n, w) in sets {
                eprintln!("      y {:5.1} z {:5.1} ({:2}) {n:<10} {}", y * 100.0, z * 100.0, vs.len(), fmt_shares(&mean_shares(w, &g, vs)));
            }
        }
    }
}

/// hlab's cell spots (cm, the bodies named): (body, label, point).
const SPOTS: [(&str, &str, [f32; 3]); 14] = [
    // the man's worst bow skin edges (full: upper chest front; game: belly)
    ("man", "chest front R", [-10.5, 136.0, 14.0]),
    ("man", "belly", [-1.5, 114.5, 14.0]),
    ("man", "collar", [-7.7, 156.5, 2.2]),
    // hlab's worst hero edges on eda9df1: shoulders back (back armpit) and
    // bow (front armpit)
    ("man", "armpit back L", [14.0, 137.0, -7.0]),
    ("man", "armpit front R", [-15.0, 134.0, 11.0]),
    ("woman", "armpit back R", [-12.8, 127.1, -4.0]),
    ("man", "collar L", [7.7, 156.5, 2.2]),
    ("athlete", "armpit front", [16.0, 142.9, 12.9]),
    ("heavy", "chest", [-10.4, 129.7, 14.8]),
    ("r51_random2", "chest", [11.7, 125.0, 13.1]),
    ("older", "belt front", [-4.8, 113.2, 16.4]),
    ("r51_random2", "belt front", [1.2, 109.3, 14.7]),
    ("tall", "back", [-1.1, 134.9, -5.8]),
    ("heavy", "belt front", [0.0, 113.0, 17.0]),
];

fn near_rows(b: &Body, mask: &[bool], c: Point3, r: f32) -> Vec<usize> {
    (0..b.pos.len()).filter(|&v| mask[v] && length(sub(b.pos[v], c)) < r).collect()
}

/// The chain profile on hlab's tee files, both weights.
#[test]
fn tee_profile() {
    let Some((dir, pairs)) = glb_pairs() else {
        eprintln!("tee_profile: TEE_GLB unset; skipped");
        return;
    };
    for (body, tier) in pairs {
        let (mh, ours) = read_pair(&dir, &body, &tier);
        let s = &mh.skel;
        let joints: Vec<String> = ["Hips", "Spine", "Spine1", "Spine2", "Chest", "UpperChest", "Neck", "Neck1", "LeftShoulder", "LeftUpperArm", "LeftUpperLeg"]
            .iter()
            .map(|n| format!("{n} {}", cm(jp(s, find(s, n).unwrap()))))
            .collect();
        eprintln!("== {body} {tier}: joints {}", joints.join(", "));
        // The two files' meshes differ (1ee2048's has a few more vertices):
        // 1ee2048's rows on MakeHuman's vertices, by the nearest vertex of the
        // same layer, joints by name.
        let jm: Vec<u16> = ours.skel.bones.iter().map(|x| s.find(&x.name).unwrap_or(0)).collect();
        let (gs, gc) = (
            Grid::new(&ours.pos, (0..ours.pos.len()).filter(|&v| ours.skin[v]), 0.02),
            Grid::new(&ours.pos, (0..ours.pos.len()).filter(|&v| ours.cloth[v]), 0.02),
        );
        let mut far = 0usize;
        let ow: Vec<Influences4> = (0..mh.pos.len())
            .map(|v| {
                let g = if mh.cloth[v] { &gc } else if mh.skin[v] { &gs } else { return ([0; 4], [0.0; 4]) };
                let Some(&(d, u)) = g.knn(&ours.pos, mh.pos[v], 1).first() else { return ([0; 4], [0.0; 4]) };
                far += (d > 1e-4) as usize;
                let r = &ours.weights[u as usize];
                (r.0.map(|j| jm[j as usize]), r.1)
            })
            .collect();
        eprintln!("   1ee2048 rows on MakeHuman's vertices ({} vs {} vertices; {far} matched farther than 0.1 mm)", mh.pos.len(), ours.pos.len());
        let ours = Body { weights: ow, ..ours };
        let g = group_of(s);
        for (sb, label, c) in SPOTS {
            if sb != body {
                continue;
            }
            let c = c.map(|x| x / 100.0);
            for (lay, m) in [("tee", &mh.cloth), ("skin", &mh.skin)] {
                let ids = near_rows(&mh, m, c, 0.03);
                if ids.is_empty() {
                    continue;
                }
                eprintln!(
                    "   spot {label} {} {lay} ({} v): MH {} | 1ee2048 {}",
                    cm(c),
                    ids.len(),
                    fmt_shares(&mean_shares(&mh.weights, &g, &ids)),
                    fmt_shares(&mean_shares(&ours.weights, &g, &ids))
                );
            }
        }
        eprintln!("  tee profile");
        print_profile(&mh, &mh.cloth, &[("MH", &mh.weights), ("1ee2048", &ours.weights)]);
        if std::env::var("TEE_SKIN").is_ok() {
            eprintln!("  skin profile (cut skin)");
            print_profile(&mh, &mh.skin, &[("MH", &mh.weights), ("1ee2048", &ours.weights)]);
        }
    }
}

// --------------------------------------------------------- body-to-tee rows

/// A uniform grid for nearest-vertex queries.
struct Grid {
    cell: f32,
    map: HashMap<[i32; 3], Vec<u32>>,
}

impl Grid {
    fn new(pos: &[Point3], ids: impl Iterator<Item = usize>, cell: f32) -> Self {
        let mut map: HashMap<[i32; 3], Vec<u32>> = HashMap::new();
        for v in ids {
            map.entry(pos[v].map(|x| (x / cell).floor() as i32)).or_default().push(v as u32);
        }
        Grid { cell, map }
    }

    /// The `k` nearest (distance, vertex), nearest first.
    fn knn(&self, pos: &[Point3], p: Point3, k: usize) -> Vec<(f32, u32)> {
        let c = p.map(|x| (x / self.cell).floor() as i32);
        let mut best: Vec<(f32, u32)> = Vec::new();
        for r in 0..64i32 {
            for dx in -r..=r {
                for dy in -r..=r {
                    for dz in -r..=r {
                        if dx.abs().max(dy.abs()).max(dz.abs()) != r {
                            continue;
                        }
                        for &v in self.map.get(&[c[0] + dx, c[1] + dy, c[2] + dz]).map(Vec::as_slice).unwrap_or(&[]) {
                            best.push((length(sub(pos[v as usize], p)), v));
                        }
                    }
                }
            }
            best.sort_by(|a, b| a.0.total_cmp(&b.0).then(a.1.cmp(&b.1)));
            best.truncate(k);
            if best.len() == k && best[k - 1].0 <= r as f32 * self.cell {
                break;
            }
        }
        best
    }
}

type Row = Vec<(u16, f32)>;

fn row_of(w: &Influences4) -> Row {
    (0..4).filter(|&k| w.1[k] > 0.0).map(|k| (w.0[k], w.1[k])).collect()
}

fn blend(parts: &[(&Row, f32)]) -> Row {
    let mut acc: Row = Vec::new();
    for (r, t) in parts {
        for &(j, w) in r.iter() {
            match acc.iter_mut().find(|a| a.0 == j) {
                Some(a) => a.1 += w * t,
                None => acc.push((j, w * t)),
            }
        }
    }
    acc.sort_by(|a, b| b.1.total_cmp(&a.1).then(a.0.cmp(&b.0)));
    acc.truncate(8);
    let t: f32 = acc.iter().map(|a| a.1).sum();
    acc.iter_mut().for_each(|a| a.1 /= t.max(1e-9));
    acc
}

/// hlab's `smooth_skins`: each active vertex takes half its own row and
/// half its neighbours' mean, `rounds` times (8 joints kept).
fn smooth(nbr: &[Vec<u32>], rows: &mut [Row], rounds: usize, only: &dyn Fn(usize) -> bool) {
    let active: Vec<usize> = (0..rows.len()).filter(|&i| !nbr[i].is_empty() && only(i)).collect();
    for _ in 0..rounds {
        let next: Vec<Row> = active
            .iter()
            .map(|&i| {
                let sh = 0.5 / nbr[i].len() as f32;
                let mut parts: Vec<(&Row, f32)> = vec![(&rows[i], 0.5)];
                parts.extend(nbr[i].iter().map(|&o| (&rows[o as usize], sh)));
                blend(&parts)
            })
            .collect();
        for (&i, r) in active.iter().zip(next) {
            rows[i] = r;
        }
    }
}

/// hlab's `smooth_skins` writes every vertex back as its top 4,
/// renormalised, at the end of each call.
fn top4(rows: &mut [Row]) {
    for r in rows.iter_mut() {
        r.truncate(4);
        let t: f32 = r.iter().map(|a| a.1).sum();
        r.iter_mut().for_each(|a| a.1 /= t.max(1e-9));
    }
}

fn smoothstep01(x: f32) -> f32 {
    let x = x.clamp(0.0, 1.0);
    x * x * (3.0 - 2.0 * x)
}

/// An approximation of hlab's body-to-tee steps (`mhclo::garment_skin`
/// for a library crew tee, hlab 74b9862d0): each cloth vertex blends the
/// three nearest skin vertices (inverse distance; hlab blends the `.mhclo`
/// binding's three), then the skin smoothing (8 rounds), the armpits (80
/// rounds within `ARMPIT_REACH` of a point `ARMPIT_DROP` under each
/// shoulder joint; hlab's constants are not in the excerpt, 0.10 and 0.08
/// m here), the collar's one-piece mean (within 0.15 m of the neck, all of
/// it inside 0.6 of that), the collar (40 rounds), and the neck glue
/// (cloth within 8–22 mm of the skin within 0.19 m of the neck takes the
/// skin's trunk share). The elbows, sleeves and the hem ride are left out:
/// they are off the chest panel.
fn tee_rows(b: &Body, w: &[Influences4]) -> Vec<Influences4> {
    let k = scale_of(b);
    let s = &b.skel;
    let skin_grid = Grid::new(&b.pos, (0..b.solve_n).filter(|&v| b.skin[v]), 0.02);
    let cloth: Vec<usize> = (0..b.pos.len()).filter(|&v| b.cloth[v]).collect();
    let local: HashMap<usize, usize> = cloth.iter().enumerate().map(|(i, &v)| (v, i)).collect();
    let mut nbr: Vec<Vec<u32>> = vec![Vec::new(); cloth.len()];
    for t in &b.cloth_tris {
        for q in 0..3 {
            let (a, c) = (local[&(t[q] as usize)], local[&(t[(q + 1) % 3] as usize)]);
            if a != c {
                nbr[a].push(c as u32);
                nbr[c].push(a as u32);
            }
        }
    }
    // weld by position so split seams smooth across
    let key = |p: Point3| p.map(|x| (x * 1e5).round() as i32);
    let mut same: HashMap<[i32; 3], Vec<usize>> = HashMap::new();
    for (i, &v) in cloth.iter().enumerate() {
        same.entry(key(b.pos[v])).or_default().push(i);
    }
    for g in same.values().filter(|g| g.len() > 1) {
        let all: Vec<u32> = g.iter().flat_map(|&i| nbr[i].clone()).collect();
        for &i in g {
            nbr[i] = all.clone();
        }
    }
    for n in nbr.iter_mut() {
        n.sort_unstable();
        n.dedup();
    }
    let geo: Vec<Point3> = cloth.iter().map(|&v| b.pos[v]).collect();
    let mut rows: Vec<Row> = geo
        .iter()
        .map(|&p| {
            let nn = skin_grid.knn(&b.pos, p, 3);
            let ws: Vec<f32> = nn.iter().map(|(d, _)| 1.0 / d.max(1e-4)).collect();
            let rr: Vec<Row> = nn.iter().map(|(_, v)| row_of(&w[*v as usize])).collect();
            let t: f32 = ws.iter().sum();
            blend(&rr.iter().zip(&ws).map(|(r, x)| (r, x / t)).collect::<Vec<_>>())
        })
        .collect();
    // TEE_PORT_STOP (test diagnostics): 0 the binding blend only, 1 + the
    // smoothing, 2 + the armpits, 3 + the collar, 4 (default) + the neck glue
    // TEE_ROUND_SCALE: rounds per hlab round on a finer mesh (hlab's hero
    // tier tee is the `.mhclo` mesh split 1 to 4: 4 rounds there diffuse as
    // far as 1 on hlab's mesh)
    let rs: usize = std::env::var("TEE_ROUND_SCALE").ok().and_then(|x| x.parse().ok()).unwrap_or(1);
    let stop: u32 = std::env::var("TEE_PORT_STOP").ok().and_then(|x| x.parse().ok()).unwrap_or(4);
    if stop >= 1 {
        smooth(&nbr, &mut rows, 8 * rs, &|_| true);
        top4(&mut rows);
    }
    let arms: Vec<Point3> = ["LeftUpperArm", "RightUpperArm"].iter().filter_map(|n| find(s, n)).map(|j| jp(s, j)).collect();
    let pit = |p: Point3| arms.iter().any(|a| length(sub(p, [a[0], a[1] - 0.08 * k, a[2]])) < 0.10 * k);
    if stop >= 2 {
        smooth(&nbr, &mut rows, 80 * rs, &|i| pit(geo[i]));
        top4(&mut rows);
    }
    let neck = jp(s, find(s, "Neck").unwrap());
    // collar_rigid: the zone's mean, all of it inside 0.6 of the reach
    let r = 0.15 * k;
    let inner = 0.6 * r;
    let t_of = |p: Point3| 1.0 - smoothstep01((length(sub(p, neck)) - inner) / (r - inner));
    // the zone's weighted mean
    let mut acc: HashMap<u16, f32> = HashMap::new();
    for (i, &p) in geo.iter().enumerate() {
        let t = t_of(p);
        if t > 0.0 {
            for &(j, x) in &rows[i] {
                *acc.entry(j).or_default() += x * t;
            }
        }
    }
    let tot: f32 = acc.values().sum();
    if tot > 0.0 && stop >= 3 {
        let mut mean: Row = acc.into_iter().map(|(j, x)| (j, x / tot)).collect();
        mean.sort_by(|a, b| b.1.total_cmp(&a.1).then(a.0.cmp(&b.0)));
        for (i, &p) in geo.iter().enumerate() {
            let t = t_of(p);
            if t > 0.0 {
                let own = rows[i].clone();
                let mut x = blend(&[(&mean, t), (&own, 1.0 - t)]);
                x.truncate(4);
                rows[i] = blend(&[(&x, 1.0)]);
            }
        }
    }
    if stop >= 3 {
        smooth(&nbr, &mut rows, 40 * rs, &|i| length(sub(geo[i], neck)) < r);
        top4(&mut rows);
    }
    // neck_glue
    let gr = 0.19 * k;
    let ginner = 0.7 * gr;
    let (near, far) = (0.008 * k, 0.022 * k);
    let neckish = below(s, &[find(s, "Neck1").or(find(s, "Head")).unwrap()]);
    let mut glue = vec![0f32; geo.len()];
    let mut under: Vec<Option<Row>> = vec![None; geo.len()];
    for (i, &p) in geo.iter().enumerate() {
        let zone = 1.0 - smoothstep01((length(sub(p, neck)) - ginner) / (gr - ginner));
        if zone <= 0.0 || stop < 4 {
            continue;
        }
        let nn = skin_grid.knn(&b.pos, p, 1);
        let Some(&(h, v)) = nn.first() else { continue };
        glue[i] = zone * (1.0 - smoothstep01((h - near) / (far - near)));
        under[i] = Some(row_of(&w[v as usize]));
    }
    for _ in 0..6 * rs {
        let prev = glue.clone();
        for i in 0..geo.len() {
            if !nbr[i].is_empty() {
                glue[i] = 0.5 * prev[i] + 0.5 * nbr[i].iter().map(|&o| prev[o as usize]).sum::<f32>() / nbr[i].len() as f32;
            }
        }
    }
    for i in 0..geo.len() {
        let Some(u) = &under[i] else { continue };
        if glue[i] <= 0.0 {
            continue;
        }
        let on_neck: f32 = u.iter().filter(|a| neckish[a.0 as usize]).map(|a| a.1).sum();
        if on_neck > 0.999 {
            continue;
        }
        let trunk: Row = u.iter().filter(|a| !neckish[a.0 as usize]).map(|&(j, x)| (j, x / (1.0 - on_neck))).collect();
        let own = rows[i].clone();
        let to = blend(&[(&trunk, 1.0 - on_neck), (&own, on_neck)]);
        rows[i] = blend(&[(&own, 1.0 - glue[i]), (&to, glue[i])]);
    }
    let mut out = w.to_vec();
    for (i, &v) in cloth.iter().enumerate() {
        let r = &rows[i];
        let t: f32 = r.iter().take(4).map(|a| a.1).sum();
        let mut x: Influences4 = ([0; 4], [0.0; 4]);
        for (q, &(j, wt)) in r.iter().take(4).enumerate() {
            x.0[q] = j;
            x.1[q] = wt / t.max(1e-9);
        }
        out[v] = x;
    }
    out
}

/// Mean absolute weight difference per joint (half the L1 distance) over
/// `vs`, between two row sets.
fn row_gap(a: &[Influences4], b: &[Influences4], vs: &[usize]) -> f32 {
    let mut sum = 0.0;
    for &v in vs {
        let mut m: HashMap<u16, f32> = HashMap::new();
        for k in 0..4 {
            *m.entry(a[v].0[k]).or_default() += a[v].1[k];
            *m.entry(b[v].0[k]).or_default() -= b[v].1[k];
        }
        sum += 0.5 * m.values().map(|x| x.abs()).sum::<f32>();
    }
    sum / vs.len().max(1) as f32
}

fn solve(b: &Body, o: &AutoWeightsOptions) -> Vec<Influences4> {
    let idx = common::flat(&b.tris[..b.solve_tris]);
    let mesh = TriMeshRef::new(&b.pos[..b.solve_n], &idx);
    let mut w = auto_weights_with(&mesh, &b.skel, o).unwrap().weights;
    w.resize(b.pos.len(), ([0; 4], [0.0; 4]));
    w
}

/// The weight sets compared on a baseline body (label, options or MH).
/// `TEE_VARIANTS` picks them.
fn variants() -> Vec<(&'static str, Option<AutoWeightsOptions>)> {
    let p = AutoWeightsOptions::for_correctives_runtime;
    let all = std::env::var("TEE_VARIANTS").unwrap_or_else(|_| "MH,1ee,main,new,hip off,clav off".into());
    let mut v: Vec<(&'static str, Option<AutoWeightsOptions>)> = vec![
        ("MH", None),
        ("1ee", Some(AutoWeightsOptions { face_jaw: false, spine_spread: false, ..p() })),
        ("main", Some(AutoWeightsOptions { spine_spread: false, ..p() })),
        ("new", Some(p())),
        ("hip off", Some(AutoWeightsOptions { hip_crease: false, ..p() })),
        ("clav off", Some(AutoWeightsOptions { clavicle_sternum: false, ..p() })),
        ("passes off", Some(AutoWeightsOptions { hip_crease: false, clavicle_sternum: false, face_jaw: false, spine_spread: false, ..p() })),
    ];
    v.retain(|(n, _)| all.split(',').any(|x| x == *n));
    v
}

/// The skin under the clothes: skin vertices within `r` of a cloth vertex.
fn under_cloth(b: &Body, r: f32) -> Vec<bool> {
    let g = Grid::new(&b.pos, (0..b.pos.len()).filter(|&v| b.cloth[v]), 0.02);
    (0..b.pos.len())
        .map(|v| b.skin[v] && g.knn(&b.pos, b.pos[v], 1).first().is_some_and(|x| x.0 < r))
        .collect()
}

/// hlab's uncut baseline bodies: the chain profile and hlab's fold on the
/// skin under the top and on the top through [`tee_rows`], for MakeHuman's
/// rows and ours with each pass on or off. With `TEE_GLB`, the man's game
/// body is also checked against hlab's man tee file (same body?) and the
/// tee rows approximation against both of hlab's tee files.
#[test]
fn tee_body() {
    let Some(bl) = std::env::var_os("MESHFORGE_BASELINE").map(PathBuf::from) else {
        eprintln!("tee_body: MESHFORGE_BASELINE unset; skipped");
        return;
    };
    let tiers = std::env::var("TEE_TIERS").unwrap_or_else(|_| "game,full,phone".into());
    let whos = std::env::var("TEE_WHO").unwrap_or_else(|_| "hero-man,hero-woman,tall".into());
    let mut n = 0;
    for who in whos.split(',') {
        for (t, f, g) in [("phone", "phone/body.glb", Some("phone")), ("game", "game/body.glb", Some("game")), ("full", "body_full.glb", None)] {
            if !tiers.split(',').any(|x| x == t) {
                continue;
            }
            let Ok(bytes) = std::fs::read(bl.join(who).join(f)) else { continue };
            // the man's crew tee, the woman's crew sweatshirt (the full tier
            // has none: the game tier's)
            let gdir = g.unwrap_or("game");
            let top = ["tee-crew", "sweatshirt-crew"].iter().find_map(|n| std::fs::read(bl.join(who).join(gdir).join(format!("garment_mh_{n}-crowd.glb"))).ok());
            let b = load_baseline(&format!("baseline {who} {t}"), &bytes, top.as_deref());
            n += 1;
            body_report(&b, t);
        }
    }
    assert!(n > 0, "MESHFORGE_BASELINE has no body");
}

fn body_report(b: &Body, tier: &str) {
    let s = &b.skel;
    eprintln!(
        "== {}: {} verts ({} skin, solve {}), {} cloth verts, scale {:.3}; Hips {} Spine {} Spine1 {} Spine2 {} Chest {} UpperChest {} Neck {} LeftShoulder {} LeftUpperArm {} LeftUpperLeg {}",
        b.name,
        b.pos.len(),
        b.skin.iter().filter(|&&x| x).count(),
        b.solve_n,
        b.cloth.iter().filter(|&&x| x).count(),
        scale_of(b),
        cm(jp(s, find(s, "Hips").unwrap())),
        cm(jp(s, find(s, "Spine").unwrap())),
        cm(jp(s, find(s, "Spine1").unwrap())),
        cm(jp(s, find(s, "Spine2").unwrap())),
        cm(jp(s, find(s, "Chest").unwrap())),
        cm(jp(s, find(s, "UpperChest").unwrap())),
        cm(jp(s, find(s, "Neck").unwrap())),
        cm(jp(s, find(s, "LeftShoulder").unwrap())),
        cm(jp(s, find(s, "LeftUpperArm").unwrap())),
        cm(jp(s, find(s, "LeftUpperLeg").unwrap())),
    );
    let t0 = std::time::Instant::now();
    let sets: Vec<(&str, Vec<Influences4>)> = variants()
        .into_iter()
        .map(|(n, o)| (n, o.map_or_else(|| b.weights[..].to_vec(), |o| solve(b, &o))))
        .collect();
    eprintln!("   solves {:.1} s", t0.elapsed().as_secs_f32());
    let g = group_of(s);
    let skin_front: Vec<bool> = b.skin.clone();
    let refs: Vec<(&str, &[Influences4])> = sets.iter().map(|(n, w)| (*n, &w[..])).collect();
    // the cell spots (the man's; hlab's man is the hero-man preset)
    for (sb, label, c) in SPOTS {
        if !(sb == "man" && b.name.contains("hero-man")) && !(sb == "woman" && b.name.contains("hero-woman")) && !(label == "belt front" && sb == "heavy") && !(sb == "tall" && b.name.contains("tall")) {
            continue;
        }
        let c = c.map(|x| x / 100.0);
        let ids = near_rows(b, &b.skin, c, 0.025);
        for (nm, w) in &refs {
            eprintln!("   spot {label} {} skin ({} v) {nm:<10} {}", cm(c), ids.len(), fmt_shares(&mean_shares(w, &g, &ids)));
        }
    }
    if std::env::var("TEE_NO_PROFILE").is_err() {
        print_profile(b, &skin_front, &refs);
    }
    neck_table(b, &refs);
    // the skin under the top (or the torso when there is none), hlab's fold
    let skin_tris: Vec<[u32; 3]> = b.tris[..b.solve_tris].iter().filter(|t| t.iter().all(|&v| b.skin[v as usize])).copied().collect();
    let has_top = b.cloth.iter().any(|&x| x);
    let under = if has_top { under_cloth(b, 0.04) } else { b.skin.clone() };
    let neck_y = jp(s, find(s, "Neck").unwrap())[1];
    let head = below(s, &[find(s, "Neck1").or(find(s, "Head")).unwrap()]);
    let hands = below(s, &[find(s, "LeftHand").unwrap(), find(s, "RightHand").unwrap()]);
    // without a top: up to the neck joint + 6 cm, off the head and hands
    let keep_skin = |v: u32| {
        let v = v as usize;
        under[v] && (has_top || b.pos[v][1] < neck_y + 0.06) && {
            let w = &b.weights[v];
            (0..4).filter(|&k| head[w.0[k] as usize] || hands[w.0[k] as usize]).map(|k| w.1[k]).sum::<f32>() < 0.5
        }
    };
    let e_skin = panel_edges(b, &skin_tris, keep_skin);
    let e_tee = panel_edges(b, &b.cloth_tris, |_| true);
    eprintln!("   skin panel edges {} (under the top: {has_top}), tee panel edges {}", e_skin.len(), e_tee.len());
    let mut rows = String::new();
    let mut skin_folds: Vec<(&str, Vec<f32>)> = Vec::new();
    for (nm, w) in &refs {
        let fs = pose_folds(b, w, &e_skin);
        skin_folds.push((nm, fs.iter().map(|x| x.0).collect()));
        rows += &format!("   skin {nm:<10}");
        for (f, _) in &fs {
            rows += &format!(" {f:5.1}");
        }
        rows += &format!("   worst @{}\n", cm(fs.iter().max_by(|a, c| a.0.total_cmp(&c.0)).unwrap().1));
        if std::env::var("TEE_WHERE").is_ok() {
            rows += &format!("        @ {}\n", fs.iter().map(|x| cm(x.1)).collect::<Vec<_>>().join(" "));
        }
        // TEE_EDGE=<pose>: the worst skin edge's rows in that pose
        if let Ok(pn) = std::env::var("TEE_EDGE") {
            if let Some(i) = POSES.iter().position(|p| p.0 == pn) {
                let (fd, ed) = worst_edge(b, w, &e_skin, i);
                if let Some((a, c)) = ed {
                    let mut vs: Vec<u32> = a.iter().chain(c.iter()).copied().collect();
                    vs.sort_unstable();
                    vs.dedup();
                    rows += &format!("        {pn} worst skin edge {fd:.1}:\n");
                    for v in vs {
                        rows += &format!("          v{v} {}: {} | MH {}\n", cm(b.pos[v as usize]), row_names(s, &w[v as usize]), row_names(s, &b.weights[v as usize]));
                    }
                }
            }
        }
        if has_top {
            let tw = tee_rows(b, w);
            let ft = pose_folds(b, &tw, &e_tee);
            rows += &format!("   tee  {nm:<10}");
            for (f, _) in &ft {
                rows += &format!(" {f:5.1}");
            }
            rows += &format!("   worst @{}\n", cm(ft.iter().max_by(|a, c| a.0.total_cmp(&c.0)).unwrap().1));
            if std::env::var("TEE_WHERE").is_ok() {
                rows += &format!("        tee @ {}\n", ft.iter().map(|x| cm(x.1)).collect::<Vec<_>>().join(" "));
            }
            // TEE_TEE_EDGE=<pose>: the worst tee edge's rows in that pose,
            // beside the skin row nearest each vertex
            if let Ok(pn) = std::env::var("TEE_TEE_EDGE") {
                if let Some(i) = POSES.iter().position(|p| p.0 == pn) {
                    let (fd, ed) = worst_edge(b, &tw, &e_tee, i);
                    if let Some((a, c)) = ed {
                        let mut vs: Vec<u32> = a.iter().chain(c.iter()).copied().collect();
                        vs.sort_unstable();
                        vs.dedup();
                        let sg = Grid::new(&b.pos, (0..b.solve_n).filter(|&v| b.skin[v]), 0.02);
                        let tw_mh = tee_rows(b, &b.weights);
                        rows += &format!("        {pn} worst tee edge {fd:.1}:\n");
                        for v in vs {
                            let p = b.pos[v as usize];
                            let sk = sg.knn(&b.pos, p, 1).first().map(|x| x.1 as usize).unwrap();
                            rows += &format!("          v{v} {}: {} | MH port {} || skin {} ({:.1} cm): {} | MH skin {}\n", cm(p), row_names(s, &tw[v as usize]), row_names(s, &tw_mh[v as usize]), cm(b.pos[sk]), length(sub(b.pos[sk], p)) * 100.0, row_names(s, &w[sk]), row_names(s, &b.weights[sk]));
                        }
                    }
                }
            }
            if *nm == "MH" {
                let fs = pose_folds(b, &b.weights, &e_tee);
                rows += "   tee  MH file   ";
                for (f, _) in &fs {
                    rows += &format!(" {f:5.1}");
                }
                let cl: Vec<usize> = (0..b.pos.len()).filter(|&v| b.cloth[v]).collect();
                rows += &format!("   (tee_rows(MH) vs the file's tee rows: mean row gap {:.3})\n", row_gap(&tw, &b.weights, &cl));
            }
        }
    }
    let names: Vec<String> = POSES.iter().map(|p| p.0.split_whitespace().map(|w| &w[..w.len().min(5)]).collect::<Vec<_>>().join("_")).collect();
    eprintln!("   hlab fold, {tier}: {}", names.join(" "));
    eprint!("{rows}");
    // design §20.4: on hlab's tall body the skin under the tee folds no
    // more than MakeHuman's in arms raised and big shrug (game and full:
    // hlab's phone and crowd tiers ship MakeHuman's weights in every build,
    // so the phone row is reported, not gated)
    if b.name.contains("tall") && tier != "phone" {
        let get = |n: &str| skin_folds.iter().find(|x| x.0 == n).map(|x| &x.1);
        if let (Some(mh), Some(new)) = (get("MH"), get("new")) {
            for p in ["arms raised", "big shrug"] {
                let i = POSES.iter().position(|x| x.0.starts_with(p)).unwrap();
                assert!(new[i] <= mh[i] + 0.5, "{} {tier}: {p} skin fold {:.1} over MakeHuman's {:.1}", b.name, new[i], mh[i]);
            }
        }
    }
    // with hlab's man tee files: is the GLB man this body, and how close is tee_rows?
    if b.name.contains("hero-man") {
        if let Some((dir, pairs)) = glb_pairs() {
            let gt = if tier == "full" { "hero" } else { tier };
            if pairs.iter().any(|(x, y)| x == "man" && y == gt) {
                glb_check(b, &dir, gt, &sets);
            }
        }
    }
}

/// The neck base: girdle / neck share on the skin by |x| (2 cm bins) and
/// height under the neck joint, on the top of the shoulder (z within 3 cm
/// of the neck joint's).
fn neck_table(b: &Body, sets: &[(&str, &[Influences4])]) {
    let s = &b.skel;
    let k = scale_of(b);
    let n = jp(s, find(s, "Neck").unwrap());
    let g = group_of(s);
    eprintln!("   neck base (girdle/Neck, |x| 3,5,..,15 cm; dy from the neck joint)");
    for dy in [4i32, 2, 0, -2, -4, -6, -8] {
        for (nm, w) in sets {
            let mut line = format!("      dy {dy:+3} {nm:<10}");
            for xb in 0..7 {
                let x0 = (0.02 + 0.02 * xb as f32) * k;
                let ids: Vec<usize> = (0..b.solve_n)
                    .filter(|&v| {
                        let p = b.pos[v];
                        b.skin[v] && p[0].abs() >= x0 && p[0].abs() < x0 + 0.02 * k && (p[1] - n[1] - dy as f32 * 0.01 * k).abs() < 0.01 * k && (p[2] - n[2]).abs() < 0.03 * k
                    })
                    .collect();
                if ids.is_empty() {
                    line += "    -    ";
                } else {
                    let m = mean_shares(w, &g, &ids);
                    line += &format!(" {:.2}/{:.2}", m[8], m[6]);
                }
            }
            eprintln!("{line}");
        }
    }
}

/// `a + (c − d)` per joint, clamped at 0, top 4, normalised: hlab's tee rows
/// `a` moved by the change our approximation of their steps sees between
/// two body row sets.
fn delta_rows(a: &[Influences4], c: &[Influences4], d: &[Influences4], vs: &[usize]) -> Vec<Influences4> {
    let mut out = a.to_vec();
    for &v in vs {
        let mut m: HashMap<u16, f32> = HashMap::new();
        for k in 0..4 {
            *m.entry(a[v].0[k]).or_default() += a[v].1[k];
            *m.entry(c[v].0[k]).or_default() += c[v].1[k];
            *m.entry(d[v].0[k]).or_default() -= d[v].1[k];
        }
        let mut r: Vec<(u16, f32)> = m.into_iter().filter(|x| x.1 > 1e-4).collect();
        r.sort_by(|x, y| y.1.total_cmp(&x.1).then(x.0.cmp(&y.0)));
        r.truncate(4);
        let t: f32 = r.iter().map(|x| x.1).sum();
        let mut row: Influences4 = ([0; 4], [0.0; 4]);
        for (q, (j, x)) in r.into_iter().enumerate() {
            row.0[q] = j;
            row.1[q] = x / t.max(1e-9);
        }
        out[v] = row;
    }
    out
}

/// hlab's man tee files against this uncut body: vertex match, then the
/// GLB's tee rows against [`tee_rows`] of this body's rows put onto the
/// GLB's tee.
fn glb_check(b: &Body, dir: &Path, tier: &str, sets: &[(&str, Vec<Influences4>)]) {
    let (mh, ours) = read_pair(dir, "man", tier);
    let grid = Grid::new(&b.pos, (0..b.solve_n).filter(|&v| b.skin[v]), 0.02);
    let skin: Vec<usize> = (0..mh.pos.len()).filter(|&v| mh.skin[v]).collect();
    let mut d: Vec<(f32, u32)> = skin.iter().map(|&v| grid.knn(&b.pos, mh.pos[v], 1)[0]).collect();
    let same_row = skin.iter().zip(&d).filter(|(&v, x)| x.0 < 1e-4 && b.weights[x.1 as usize] == mh.weights[v]).count();
    d.sort_by(|a, c| a.0.total_cmp(&c.0));
    eprintln!(
        "   man {tier} GLB skin ({} v) vs this body: median {:.2} mm, p95 {:.2} mm, max {:.2} mm; MH rows equal on {same_row}",
        skin.len(),
        d[d.len() / 2].0 * 1e3,
        d[d.len() * 95 / 100].0 * 1e3,
        d.last().unwrap().0 * 1e3
    );
    if d[d.len() / 2].0 > 2e-3 {
        eprintln!("   (not the same body: no tee check)");
        return;
    }
    // Build a body: this baseline's skin (uncut) + the GLB's clothes.
    let off = b.solve_n as u32;
    let mut pos = b.pos[..b.solve_n].to_vec();
    let mut tris = b.tris[..b.solve_tris].to_vec();
    let cl: Vec<usize> = (0..mh.pos.len()).filter(|&v| mh.cloth[v]).collect();
    let map: HashMap<usize, u32> = cl.iter().enumerate().map(|(i, &v)| (v, off + i as u32)).collect();
    pos.extend(cl.iter().map(|&v| mh.pos[v]));
    let ctris: Vec<[u32; 3]> = mh.cloth_tris.iter().map(|t| t.map(|v| map[&(v as usize)])).collect();
    tris.extend_from_slice(&ctris);
    let jm_of = |sk: &Skeleton| -> Vec<u16> { sk.bones.iter().map(|x| b.skel.find(&x.name).unwrap_or(0)).collect() };
    let (jm, jo) = (jm_of(&mh.skel), jm_of(&ours.skel));
    let remap = |w: &Influences4| -> Influences4 { (w.0.map(|j| jm[j as usize]), w.1) };
    let remap_o = |w: &Influences4| -> Influences4 { (w.0.map(|j| jo[j as usize]), w.1) };
    // our re-solves against the 1ee2048 file's skin rows (vertices at the same place)
    let og = Grid::new(&ours.pos, (0..ours.pos.len()).filter(|&v| ours.skin[v]), 0.02);
    let pairs: Vec<(usize, usize)> = (0..b.solve_n)
        .filter(|&v| b.skin[v])
        .filter_map(|v| og.knn(&ours.pos, b.pos[v], 1).first().filter(|x| x.0 < 1e-5).map(|x| (v, x.1 as usize)))
        .collect();
    for (nm, w) in sets {
        let gap = pairs.iter().map(|&(v, u)| row_gap(&[w[v]], &[remap_o(&ours.weights[u])], &[0])).sum::<f32>() / pairs.len().max(1) as f32;
        let close = pairs.iter().filter(|&&(v, u)| row_gap(&[w[v]], &[remap_o(&ours.weights[u])], &[0]) < 0.02).count();
        eprintln!("   skin rows {nm:<10} vs 1ee2048 file on {} shared skin verts: mean row gap {gap:.3}, within 0.02 on {close}", pairs.len());
    }
    let mut cloth = vec![false; pos.len()];
    cloth[b.solve_n..].iter_mut().for_each(|x| *x = true);
    let mut skin_m = b.skin[..b.solve_n].to_vec();
    skin_m.resize(pos.len(), false);
    let mut gw_mh = b.weights[..b.solve_n].to_vec();
    gw_mh.extend(cl.iter().map(|&v| remap(&mh.weights[v])));
    let mut gw_ours = b.weights[..b.solve_n].to_vec();
    let oc = Grid::new(&ours.pos, (0..ours.pos.len()).filter(|&v| ours.cloth[v]), 0.02);
    let mut far = 0usize;
    gw_ours.extend(cl.iter().map(|&v| {
        let (d, u) = oc.knn(&ours.pos, mh.pos[v], 1)[0];
        far += (d > 1e-4) as usize;
        remap_o(&ours.weights[u as usize])
    }));
    eprintln!("   1ee2048 cloth rows matched by position ({far} of {} farther than 0.1 mm)", cl.len());
    let gb = Body {
        name: format!("man {tier} glb tee on baseline skin"),
        pos,
        tris,
        weights: gw_mh.clone(),
        skel: b.skel.clone(),
        skin: skin_m,
        cloth,
        cloth_tris: ctris,
        solve_n: b.solve_n,
        solve_tris: b.solve_tris,
        corr: None,
    };
    let e = panel_edges(&gb, &gb.cloth_tris, |_| true);
    let cv: Vec<usize> = (b.solve_n..gb.pos.len()).collect();
    let line = |label: &str, w: &[Influences4]| {
        let fs = pose_folds(&gb, w, &e);
        let mut s = format!("   glb tee {label:<22}");
        for (f, _) in &fs {
            s += &format!(" {f:5.1}");
        }
        s += &format!("   worst @{}", cm(fs.iter().max_by(|a, c| a.0.total_cmp(&c.0)).unwrap().1));
        eprintln!("{s}");
    };
    line("MH file", &gw_mh);
    line("1ee2048 file", &gw_ours);
    // hlab's 1ee2048 tee rows moved by our approximation's change from the
    // 1ee rows to each set's (the approximation's own error cancels to first
    // order); MH's estimate this way against MH's file is the check.
    let body_rows = |w: &[Influences4]| {
        let mut ww = w[..b.solve_n].to_vec();
        ww.resize(gb.pos.len(), ([0; 4], [0.0; 4]));
        tee_rows(&gb, &ww)
    };
    if let Some((_, w1)) = sets.iter().find(|(n, _)| *n == "1ee") {
        let p1 = body_rows(w1);
        for (nm, w) in sets {
            let est = delta_rows(&gw_ours, &body_rows(w), &p1, &cv);
            line(&format!("est({nm})"), &est);
            if *nm == "MH" {
                eprintln!("      est(MH) row gap to the MH file {:.3} (1ee2048 file to MH file {:.3})", row_gap(&est, &gw_mh, &cv), row_gap(&gw_ours, &gw_mh, &cv));
            }
        }
    }
    for (nm, w) in sets {
        let mut ww = w[..b.solve_n].to_vec();
        ww.resize(gb.pos.len(), ([0; 4], [0.0; 4]));
        let tw = tee_rows(&gb, &ww);
        let gap = |f: &[Influences4]| row_gap(&tw, f, &cv);
        eprint!("   ");
        line(&format!("tee_rows({nm})"), &tw);
        eprintln!("      row gap to MH file {:.3}, to 1ee2048 file {:.3}", gap(&gw_mh), gap(&gw_ours));
    }
}

/// Our weights solved on the skin of hlab's 1ee2048 tee files (every body
/// in `TEE_GLB`, `TEE_ONLY`), per variant: the re-solve of 1ee2048's
/// options against the file's skin rows (is it hlab's input?), hlab's fold
/// on the skin under the tee (MH's file rows, keyed) and the tee estimate
/// `file tee rows + tee_rows(variant) − tee_rows(1ee)` (keyed).
#[test]
#[ignore = "the tee files' skin is cut under the tee: a solve on it is not hlab's input (design §20.1, item 4)"]
fn tee_glb_solve() {
    let Some((dir, pairs)) = glb_pairs() else {
        eprintln!("tee_glb_solve: TEE_GLB unset; skipped");
        return;
    };
    let names: Vec<String> = POSES.iter().map(|p| p.0.split_whitespace().map(|w| &w[..w.len().min(5)]).collect::<Vec<_>>().join("_")).collect();
    for (body, tier) in pairs {
        let (mh, f) = read_pair(&dir, &body, &tier);
        // the skin as its own mesh (the file's hair and clothes left out)
        let sv: Vec<usize> = (0..f.pos.len()).filter(|&v| f.skin[v]).collect();
        let mut map = vec![u32::MAX; f.pos.len()];
        sv.iter().enumerate().for_each(|(i, &v)| map[v] = i as u32);
        let st: Vec<[u32; 3]> = f.tris.iter().filter(|t| t.iter().all(|&v| f.skin[v as usize])).copied().collect();
        let idx: Vec<u32> = st.iter().flat_map(|t| t.map(|v| map[v as usize])).collect();
        let spos: Vec<Point3> = sv.iter().map(|&v| f.pos[v]).collect();
        let mesh = TriMeshRef::new(&spos, &idx);
        let t0 = std::time::Instant::now();
        let mut sets: Vec<(&str, Vec<Influences4>)> = Vec::new();
        let jm: Vec<u16> = mh.skel.bones.iter().map(|x| f.skel.find(&x.name).unwrap_or(0)).collect();
        let mh_rows: Vec<Influences4> = if mh.pos == f.pos { mh.weights.iter().map(|w| (w.0.map(|j| jm[j as usize]), w.1)).collect() } else { Vec::new() };
        for (nm, o) in variants() {
            let full = match o {
                None if !mh_rows.is_empty() => mh_rows.clone(),
                None => continue,
                Some(o) => {
                    let w = auto_weights_with(&mesh, &f.skel, &o).unwrap().weights;
                    let mut full = f.weights.clone();
                    sv.iter().enumerate().for_each(|(i, &v)| full[v] = w[i]);
                    full
                }
            };
            sets.push((nm, full));
        }
        eprintln!("== {body} {tier}: {} verts ({} skin, {} skin tris), same mesh as MH file {}; solves {:.1} s", f.pos.len(), sv.len(), st.len(), !mh_rows.is_empty(), t0.elapsed().as_secs_f32());
        for (nm, w) in &sets {
            let gap = row_gap(w, &f.weights, &sv);
            let close = sv.iter().filter(|&&v| row_gap(&[w[v]], &[f.weights[v]], &[0]) < 0.02).count();
            eprintln!("   skin rows {nm:<10} vs the 1ee2048 file: mean row gap {gap:.3}, within 0.02 on {close} of {}", sv.len());
        }
        let under = under_cloth(&f, 0.04);
        let s = &f.skel;
        let head = below(s, &[find(s, "Neck1").or(find(s, "Head")).unwrap()]);
        let hands = below(s, &[find(s, "LeftHand").unwrap(), find(s, "RightHand").unwrap()]);
        let fw = f.weights.clone();
        let keep = |v: u32| {
            let v = v as usize;
            under[v] && {
                let w = &fw[v];
                (0..4).filter(|&k| head[w.0[k] as usize] || hands[w.0[k] as usize]).map(|k| w.1[k]).sum::<f32>() < 0.5
            }
        };
        let e_skin = panel_edges(&f, &st, keep);
        let e_tee = panel_edges(&f, &f.cloth_tris, |_| true);
        let cv: Vec<usize> = (0..f.pos.len()).filter(|&v| f.cloth[v]).collect();
        eprintln!("   hlab fold (keyed), {tier}: {}", names.join(" "));
        let row = |label: String, w: &[Influences4], e: &[([u32; 3], [u32; 3])]| {
            let fs = pose_folds_c(&f, w, e, true);
            let mut s = format!("   {label:<22}");
            for (x, _) in &fs {
                s += &format!(" {x:5.1}");
            }
            s += &format!("   worst @{}", cm(fs.iter().max_by(|a, c| a.0.total_cmp(&c.0)).unwrap().1));
            eprintln!("{s}");
        };
        for (nm, w) in &sets {
            row(format!("skin {nm}"), w, &e_skin);
        }
        row("skin 1ee2048 file".into(), &f.weights, &e_skin);
        row("tee 1ee2048 file".into(), &f.weights, &e_tee);
        if !mh_rows.is_empty() {
            row("tee MH file".into(), &mh_rows, &e_tee);
        }
        let Some((_, w1)) = sets.iter().find(|(n, _)| *n == "1ee") else {
            continue;
        };
        let p1 = tee_rows(&f, w1);
        for (nm, w) in &sets {
            let est = delta_rows(&f.weights, &tee_rows(&f, w), &p1, &cv);
            row(format!("tee est({nm})"), &est, &e_tee);
            if *nm == "MH" && !mh_rows.is_empty() {
                eprintln!("      est(MH) row gap to the MH file {:.3} (1ee2048 file to MH file {:.3})", row_gap(&est, &mh_rows, &cv), row_gap(&f.weights, &mh_rows, &cv));
            }
        }
    }
}

// ------------------------------------------------------------ tee collar

/// The full-resolution tee (hlab skins the `.mhclo` mesh, then the tier cuts
/// it): the components of `cand` (triangles over `pos`) whose median
/// vertex distance to `near` (the tier's tee, decimated) is under 3 cm, as
/// their own mesh.
fn tee_part(pos: &[Point3], cand: &[[u32; 3]], near: &[Point3]) -> (Vec<Point3>, Vec<[u32; 3]>) {
    let g = Grid::new(near, 0..near.len(), 0.02);
    // components over triangles, positions welded
    let key = |p: Point3| p.map(|x| (x * 1e5).round() as i32);
    let mut id: HashMap<[i32; 3], usize> = HashMap::new();
    let mut par: Vec<usize> = Vec::new();
    fn root(par: &mut [usize], mut x: usize) -> usize {
        while par[x] != x {
            par[x] = par[par[x]];
            x = par[x];
        }
        x
    }
    let mut vid = |v: u32, par: &mut Vec<usize>| {
        let n = id.len();
        let i = *id.entry(key(pos[v as usize])).or_insert(n);
        if i == par.len() {
            par.push(i);
        }
        i
    };
    let tv: Vec<[usize; 3]> = cand.iter().map(|t| t.map(|v| vid(v, &mut par))).collect();
    for t in &tv {
        for q in 1..3 {
            let (a, b) = (root(&mut par, t[0]), root(&mut par, t[q]));
            par[a] = b;
        }
    }
    let mut comp: HashMap<usize, Vec<usize>> = HashMap::new();
    for (f, t) in tv.iter().enumerate() {
        let r = root(&mut par, t[0]);
        comp.entry(r).or_default().push(f);
    }
    let mut keep = vec![false; cand.len()];
    for fs in comp.values() {
        let mut d: Vec<f32> = fs.iter().map(|&f| g.knn(near, pos[cand[f][0] as usize], 1)[0].0).collect();
        d.sort_by(f32::total_cmp);
        if d[d.len() / 2] < 0.03 {
            fs.iter().for_each(|&f| keep[f] = true);
        }
    }
    let mut map: HashMap<u32, u32> = HashMap::new();
    let mut out_p = Vec::new();
    let mut out_t = Vec::new();
    for (f, t) in cand.iter().enumerate().filter(|x| keep[x.0]) {
        let _ = f;
        out_t.push(t.map(|v| {
            *map.entry(v).or_insert_with(|| {
                out_p.push(pos[v as usize]);
                (out_p.len() - 1) as u32
            })
        }));
    }
    (out_p, out_t)
}

/// `b`'s skin part (no cloth) with `geo` / `tris` as its cloth.
fn with_cloth(b: &Body, geo: &[Point3], tris: &[[u32; 3]]) -> Body {
    let n = b.solve_n;
    let mut pos = b.pos[..n].to_vec();
    pos.extend_from_slice(geo);
    let off = n as u32;
    let ct: Vec<[u32; 3]> = tris.iter().map(|t| t.map(|v| v + off)).collect();
    let mut all = b.tris[..b.solve_tris].to_vec();
    all.extend_from_slice(&ct);
    let mut weights = b.weights[..n].to_vec();
    weights.resize(pos.len(), ([0; 4], [1.0, 0.0, 0.0, 0.0]));
    let mut skin = b.skin[..n].to_vec();
    skin.resize(pos.len(), false);
    let mut cloth = vec![false; n];
    cloth.resize(pos.len(), true);
    Body { name: b.name.clone(), pos, tris: all, weights, skel: b.skel.clone(), skin, cloth, cloth_tris: ct, solve_n: n, solve_tris: b.solve_tris, corr: None }
}

/// Area-weighted vertex normals over `tris`.
fn vertex_normals(pos: &[Point3], tris: &[[u32; 3]]) -> Vec<Point3> {
    let mut n = vec![[0f32; 3]; pos.len()];
    for t in tris {
        let [a, b, c] = t.map(|i| pos[i as usize]);
        let f = cross(sub(b, a), sub(c, a));
        for &i in t {
            for q in 0..3 {
                n[i as usize][q] += f[q];
            }
        }
    }
    n.iter().map(|x| if length(*x) > 0.0 { normalize(*x) } else { *x }).collect()
}

/// `dst`'s cloth vertices within `r` of `src`'s cloth take a `src` row
/// (joints matched by name): the vertex at the same position if there is
/// one (hlab's decimator keeps vertices where they are), else the nearest
/// of the 8 nearest whose normal faces the same way (the rib's two layers
/// lie millimetres apart), else the nearest. Prints how many matched how.
fn carry_rows(src: &Body, rows: &[Influences4], dst: &Body, r: f32) -> Vec<Influences4> {
    let g = Grid::new(&src.pos, (0..src.pos.len()).filter(|&v| src.cloth[v]), 0.02);
    let jm: Vec<u16> = src.skel.bones.iter().map(|x| dst.skel.find(&x.name).unwrap_or(0)).collect();
    let ns = vertex_normals(&src.pos, &src.cloth_tris);
    let nd = vertex_normals(&dst.pos, &dst.cloth_tris);
    let mut out = dst.weights.clone();
    let (mut exact, mut facing, mut plain) = (0, 0, 0);
    for v in (0..dst.pos.len()).filter(|&v| dst.cloth[v]) {
        let nn = g.knn(&src.pos, dst.pos[v], 8);
        let Some(&(d0, u0)) = nn.first() else { continue };
        if d0 >= r {
            continue;
        }
        let u = if d0 < 1e-4 {
            exact += 1;
            u0
        } else if let Some(&(_, u)) = nn.iter().find(|(d, u)| *d < r && dot(ns[*u as usize], nd[v]) > 0.3) {
            facing += 1;
            u
        } else {
            plain += 1;
            u0
        };
        let w = rows[u as usize];
        out[v] = (w.0.map(|j| jm[j as usize]), w.1);
    }
    if std::env::var("TEE_DIAG").is_ok() {
        eprintln!("      carry: {exact} at the same position, {facing} by facing, {plain} nearest");
    }
    out
}

/// The worst panel edge of pose `i`: (fold, the two faces).
fn worst_edge(b: &Body, w: &[Influences4], edges: &[([u32; 3], [u32; 3])], i: usize) -> (f32, Option<([u32; 3], [u32; 3])>) {
    let (_, arms, turns) = POSES[i];
    let pose = hlab_pose(&b.skel, arms, turns);
    let src = b.corr.as_ref().map_or_else(|| b.pos.clone(), |c| c.rules_only(&b.skel, &pose, &b.pos));
    let q = skin_lbs(&src, w, &b.skel, &pose);
    let (f, _, e) = tee_fold(&b.pos, &q, edges);
    (f, e)
}

/// hlab's crew-collar steps (`collar_rigid`, 40 collar rounds, `neck_glue`,
/// through [`tee_rows`]) run on the full-resolution tee over a body's
/// rows, carried to the tier's tee, and measured with hlab's fold, against
/// the shipped files' own rows. `TEE_GLB` (hlab's tee files) and
/// `MESHFORGE_BASELINE` (the uncut bodies).
#[test]
fn tee_collar() {
    let (Some(bl), Some((dir, _))) = (std::env::var_os("MESHFORGE_BASELINE").map(PathBuf::from), glb_pairs()) else {
        eprintln!("tee_collar: MESHFORGE_BASELINE or TEE_GLB unset; skipped");
        return;
    };
    let whos = std::env::var("TEE_COLLAR").unwrap_or_else(|_| "man,tall".into());
    let mut n = 0;
    for who in whos.split(',') {
        let base = if who == "man" { "hero-man" } else { who };
        // TEE_BODY_FULL: the body's rows from the uncut full body (before the tier's cut)
        let bpath = if std::env::var("TEE_BODY_FULL").is_ok() { "body_full.glb" } else { "game/body.glb" };
        let (Ok(body), Ok(top)) = (std::fs::read(bl.join(base).join(bpath)), std::fs::read(bl.join(base).join("game/garment_mh_tee-crew-crowd.glb"))) else { continue };
        let b = load_baseline(&format!("baseline {base} {bpath}"), &body, Some(&top));
        let near: Vec<Point3> = (0..b.pos.len()).filter(|&v| b.cloth[v]).map(|v| b.pos[v]).collect();
        // the full tee: hlab's hero file (man) or the full body's fused tee (tall)
        let (geo, tris) = if let Ok(h) = std::fs::read(dir.join(format!("{who}-tee-hero-makehuman.glb"))) {
            let f = load_shipped("hero", &h);
            tee_part(&f.pos, &f.cloth_tris, &near)
        } else if let Ok(h) = std::fs::read(bl.join(base).join("body_full.glb")) {
            let (pos, t, _, _, _) = import(&h);
            let sk = baseline_skin_count(&h).unwrap_or(pos.len()) as u32;
            let cand: Vec<[u32; 3]> = t.into_iter().filter(|t| t.iter().all(|&v| v >= sk)).collect();
            tee_part(&pos, &cand, &near)
        } else {
            continue;
        };
        n += 1;
        let k = scale_of(&b);
        let neck = jp(&b.skel, find(&b.skel, "Neck").unwrap());
        // TEE_TIER=hero: measure on hlab's hero files (not decimated: the
        // port's rows land on the same vertices)
        let tier = std::env::var("TEE_TIER").unwrap_or_else(|_| "game".into());
        let ship: Vec<(String, Body)> = ["makehuman", "1ee2048"]
            .iter()
            .filter_map(|v| std::fs::read(dir.join(format!("{who}-tee-{tier}-{v}.glb"))).ok().map(|x| (v.to_string(), load_shipped(v, &x))))
            .collect();
        eprintln!("== {who}: game tee {} verts, full tee {} verts / {} tris; shipped files {}", near.len(), geo.len(), tris.len(), ship.len());
        let bf = with_cloth(&b, &geo, &tris);
        let names: Vec<String> = POSES.iter().map(|p| p.0.split_whitespace().map(|w| &w[..w.len().min(5)]).collect::<Vec<_>>().join("_")).collect();
        eprintln!("   poses: {}", names.join(" "));
        // the files' own rows first
        for (lab, f) in &ship {
            let e = panel_edges(f, &f.cloth_tris, |_| true);
            let fs = pose_folds_c(f, &f.weights, &e, true);
            let fl = pose_folds(f, &f.weights, &e);
            eprintln!("   file {lab:<9} on its tee: {}   big shrug @{}   ({} corrective rules; LBS alone {})", fs.iter().map(|x| format!("{:5.1}", x.0)).collect::<Vec<_>>().join(" "), cm(fs[8].1), f.corr.as_ref().map_or(0, |c| c.rules.len()), fl.iter().map(|x| format!("{:.0}", x.0)).collect::<Vec<_>>().join(" "));
            eprintln!("        worst @ {}", fs.iter().map(|x| cm(x.1)).collect::<Vec<_>>().join(" "));
        }
        let probe = [-0.077 * k / 1.04, 1.565 * k / 1.04, 0.022 * k / 1.04];
        for (lab, opts) in variants() {
            let w = match &opts {
                None => b.weights.clone(),
                Some(o) => solve(&b, o),
            };
            let mut wf = w[..b.solve_n].to_vec();
            wf.resize(bf.pos.len(), ([0; 4], [1.0, 0.0, 0.0, 0.0]));
            let rows = tee_rows(&bf, &wf);
            // on the baseline's own game tee
            let wb = carry_rows(&bf, &rows, &b, 0.02 * k);
            let eb = panel_edges(&b, &b.cloth_tris, |_| true);
            let fb = pose_folds(&b, &wb, &eb);
            eprintln!("   {lab:<9} port, baseline tee: {}   big shrug @{}", fb.iter().map(|x| format!("{:5.1}", x.0)).collect::<Vec<_>>().join(" "), cm(fb[8].1));
            for (flab, f) in &ship {
                let wf2 = carry_rows(&bf, &rows, f, 0.01 * k);
                let e = panel_edges(f, &f.cloth_tris, |_| true);
                let fs = pose_folds_c(f, &wf2, &e, true);
                let collar: Vec<usize> = (0..f.pos.len()).filter(|&v| f.cloth[v] && length(sub(f.pos[v], neck)) < 0.15 * k).collect();
                let v = collar.iter().copied().min_by(|&a, &c| length(sub(f.pos[a], probe)).total_cmp(&length(sub(f.pos[c], probe))));
                if std::env::var("TEE_DIAG").is_ok() && ((lab == "MH" && flab == "makehuman") || (lab == "1ee" && flab == "1ee2048")) {
                    // where the port's rows differ from the file's on the panel, and the worst edges
                    let panel: std::collections::HashSet<u32> = e.iter().flat_map(|(a, c)| a.iter().chain(c.iter()).copied()).collect();
                    let mut gaps: Vec<(f32, u32)> = panel.iter().map(|&v| (row_gap(&wf2, &f.weights, &[v as usize]), v)).collect();
                    gaps.sort_by(|a, c| c.0.total_cmp(&a.0));
                    let mean = gaps.iter().map(|x| x.0).sum::<f32>() / gaps.len().max(1) as f32;
                    let over = |t: f32| gaps.iter().filter(|x| x.0 > t).count();
                    eprintln!("      panel row gap: mean {mean:.3}, over 0.1 {}, over 0.2 {}, over 0.3 {} of {}", over(0.1), over(0.2), over(0.3), gaps.len());
                    for (g, v) in gaps.iter().take(8) {
                        eprintln!("        gap {g:.2} at {}: port {} | file {}", cm(f.pos[*v as usize]), row_names(&f.skel, &wf2[*v as usize]), row_names(&f.skel, &f.weights[*v as usize]));
                    }
                    for i in [0usize, 2, 8] {
                        let (fd, ed) = worst_edge(f, &wf2, &e, i);
                        if let Some((a, c)) = ed {
                            let mut vs: Vec<u32> = a.iter().chain(c.iter()).copied().collect();
                            vs.sort_unstable();
                            vs.dedup();
                            eprintln!("      {} port worst {fd:.1}:", POSES[i].0);
                            for v in vs {
                                eprintln!("        v{v} {}: port {} | file {}", cm(f.pos[v as usize]), row_names(&f.skel, &wf2[v as usize]), row_names(&f.skel, &f.weights[v as usize]));
                            }
                        }
                    }
                }
                // the back panel spots of hlab's reach-to-camera cell
                if std::env::var("TEE_SPOTS").is_ok() && flab == "makehuman" {
                    for c in [[0.0f32, 1.374, -0.096], [-0.108, 1.415, -0.093], [0.108, 1.415, -0.093], [0.025, 1.462, -0.092], [-0.05, 1.40, -0.095], [0.0, 1.43, -0.095]] {
                        let c = c.map(|x| x * k / 1.04);
                        let v = (0..f.pos.len()).filter(|&v| f.cloth[v]).min_by(|&a, &d| length(sub(f.pos[a], c)).total_cmp(&length(sub(f.pos[d], c)))).unwrap();
                        eprintln!("      spot {} v{v}: port {} | MH file {}", cm(c), row_names(&f.skel, &wf2[v]), row_names(&f.skel, &f.weights[v]));
                    }
                }
                eprintln!(
                    "   {lab:<9} port, {flab:<9} tee: {}   big shrug @{}; collar row gap to the file {:.3}; at {}: port {} | file {}",
                    fs.iter().map(|x| format!("{:5.1}", x.0)).collect::<Vec<_>>().join(" "),
                    cm(fs[8].1),
                    row_gap(&wf2, &f.weights, &collar),
                    cm(probe),
                    v.map_or(String::new(), |v| row_names(&f.skel, &wf2[v])),
                    v.map_or(String::new(), |v| row_names(&f.skel, &f.weights[v])),
                );
            }
        }
    }
    if n == 0 {
        eprintln!("tee_collar: no body with a full tee; skipped");
    }
}

/// hlab's older body at the hero tier (`TEE_OLDER`: the shipped file with
/// MakeHuman's weights, hlab data, never committed): the bow cell's belly
/// edge. Our weights solved on the file's skin, both carried to its tee by
/// `tee_rows`; the rows at hlab's worst-edge vertices (`TEE_OLDER_P`, by
/// position, each within 0.5 cm) beside the file's own rows,
/// the skin under them, and the tee's bow fold (LBS, no correctives).
#[test]
fn tee_older() {
    let Some(path) = std::env::var_os("TEE_OLDER") else {
        eprintln!("tee_older: TEE_OLDER unset; skipped");
        return;
    };
    let f = load_shipped("older hero", &std::fs::read(path).unwrap());
    // hlab's worst-edge vertices by their rest positions (cm, as hlab
    // printed them; `TEE_OLDER_P` = "label x y z;..."), matched to the
    // file's garment vertices within 0.5 cm: indices differ between builds.
    let spots = std::env::var("TEE_OLDER_P").unwrap_or_else(|_| {
        "v8403 0.0 113.8 16.8;v8404 1.9 113.8 16.8;v8439 -0.0 114.9 16.9;v8440 2.0 114.9 16.9;v8477 2.0 115.8 17.0;v8478 3.9 115.9 16.9;v8513 3.8 116.2 17.0".into()
    });
    let mut labels: Vec<String> = Vec::new();
    let mut ids: Vec<usize> = Vec::new();
    for sp in spots.split(';') {
        let t: Vec<&str> = sp.split_whitespace().collect();
        let c: Point3 = [0, 1, 2].map(|i| t[i + 1].parse::<f32>().unwrap() / 100.0);
        let v = (0..f.pos.len()).filter(|&v| f.cloth[v]).min_by(|&a, &d| length(sub(f.pos[a], c)).total_cmp(&length(sub(f.pos[d], c)))).unwrap();
        let d = length(sub(f.pos[v], c));
        assert!(d < 0.005, "{} {}: nearest garment vertex v{v} {} is {:.2} cm off", t[0], cm(c), cm(f.pos[v]), d * 100.0);
        labels.push(t[0].to_string());
        ids.push(v);
    }
    // the skin alone, reindexed, so the solve sees only the body
    let mut map = vec![u32::MAX; f.pos.len()];
    let mut pos = Vec::new();
    for v in 0..f.pos.len() {
        if f.skin[v] {
            map[v] = pos.len() as u32;
            pos.push(f.pos[v]);
        }
    }
    let tris: Vec<[u32; 3]> = f.tris.iter().filter(|t| t.iter().all(|&v| f.skin[v as usize])).map(|t| t.map(|v| map[v as usize])).collect();
    let weights: Vec<Influences4> = (0..f.pos.len()).filter(|&v| f.skin[v]).map(|v| f.weights[v]).collect();
    // TEE_OLDER_BODY: the uncut body (hlab's body_full.glb: the whole skin,
    // the chinos fused), since the hero file culls the skin under the tee
    let sb = match std::env::var_os("TEE_OLDER_BODY") {
        Some(p) => load_baseline("older body_full", &std::fs::read(p).unwrap(), None),
        None => {
            let n = pos.len();
            Body { name: "older hero skin".into(), solve_n: n, solve_tris: tris.len(), pos, tris, weights, skel: f.skel.clone(), skin: vec![true; n], cloth: vec![false; n], cloth_tris: Vec::new(), corr: None }
        }
    };
    let n = sb.solve_n;
    assert!(sb.skel.bones.iter().zip(&f.skel.bones).all(|(a, c)| a.name == c.name), "body and hero file skeletons differ");
    // the tee: the garment part holding hlab's vertices
    let near: Vec<Point3> = ids.iter().filter(|&&v| f.cloth[v]).map(|&v| f.pos[v]).collect();
    // the garment component (welded by position) holding hlab's vertices
    let key = |p: Point3| p.map(|x| (x * 1e5).round() as i32);
    let mut wid: HashMap<[i32; 3], usize> = HashMap::new();
    let wv: Vec<usize> = (0..f.pos.len()).map(|v| { let k = wid.len(); *wid.entry(key(f.pos[v])).or_insert(k) }).collect();
    let mut par: Vec<usize> = (0..wid.len()).collect();
    fn root(par: &mut [usize], mut x: usize) -> usize {
        while par[x] != x {
            par[x] = par[par[x]];
            x = par[x];
        }
        x
    }
    for t in &f.cloth_tris {
        for q in 1..3 {
            let (a, c) = (root(&mut par, wv[t[0] as usize]), root(&mut par, wv[t[q] as usize]));
            par[a] = c;
        }
    }
    let roots: Vec<usize> = ids.iter().filter(|&&v| f.cloth[v]).map(|&v| root(&mut par, wv[v])).collect();
    let mut gmap: HashMap<u32, u32> = HashMap::new();
    let mut geo: Vec<Point3> = Vec::new();
    let mut ttris: Vec<[u32; 3]> = Vec::new();
    for t in &f.cloth_tris {
        if roots.contains(&root(&mut par, wv[t[0] as usize])) {
            ttris.push(t.map(|v| *gmap.entry(v).or_insert_with(|| { geo.push(f.pos[v as usize]); geo.len() as u32 - 1 })));
        }
    }
    let _ = &near;
    assert!(ttris.len() > 1000, "tee: only {} triangles", ttris.len());
    let ty = geo.iter().map(|p| p[1]).fold((f32::MAX, f32::MIN), |(l, h), y| (l.min(y), h.max(y)));
    eprintln!("   tee y {:.0}..{:.0} cm", ty.0 * 100.0, ty.1 * 100.0);
    let bf = with_cloth(&sb, &geo, &ttris);
    eprintln!("== older hero: {} skin verts / {} tris, tee {} verts / {} tris; hlab vertices on the tee {} of {}", n, sb.solve_tris, geo.len(), ttris.len(), near.len(), ids.len());
    let e = panel_edges(&bf, &bf.cloth_tris, |_| true);
    let bow = POSES.iter().position(|p| p.0 == "bow").unwrap();
    let skin_grid = Grid::new(&sb.pos, (0..n).filter(|&v| sb.skin[v]), 0.02);
    for (lab, opts) in variants() {
        let w = match &opts {
            None => sb.weights.clone(),
            Some(o) => solve(&sb, o),
        };
        let mut wf = w.clone();
        wf.resize(bf.pos.len(), ([0; 4], [1.0, 0.0, 0.0, 0.0]));
        let rows = tee_rows(&bf, &wf);
        let fs = pose_folds(&bf, &rows, &e);
        eprintln!("   {lab:<9} port: bow {:.1} @{}; all {}", fs[bow].0, cm(fs[bow].1), fs.iter().map(|x| format!("{:.1}", x.0)).collect::<Vec<_>>().join(" "));
        for (lab_v, &v) in labels.iter().zip(&ids) {
            let p = f.pos[v];
            let t = (n..bf.pos.len()).min_by(|&a, &c| length(sub(bf.pos[a], p)).total_cmp(&length(sub(bf.pos[c], p)))).unwrap();
            let sk = skin_grid.knn(&sb.pos, p, 1).first().map(|x| x.1 as usize).unwrap();
            assert!(length(sub(sb.pos[sk], p)) < 0.05, "{lab_v}: the nearest skin is {:.1} cm away", length(sub(sb.pos[sk], p)) * 100.0);
            eprintln!(
                "      {lab_v} (file v{v}) {} ({:.1} cm off): port {} | file {} || skin {} ({:.1} cm in): {}",
                cm(p),
                length(sub(bf.pos[t], p)) * 100.0,
                row_names(&f.skel, &rows[t]),
                row_names(&f.skel, &f.weights[v]),
                cm(sb.pos[sk]),
                length(sub(sb.pos[sk], p)) * 100.0,
                row_names(&f.skel, &w[sk]),
            );
        }
    }
}

/// hlab's older hero bow measure, reproduced (`hero_tee` as hlab described
/// it): the tee panel's largest dihedral growth in the bow pose, over the
/// whole panel (front and back, without the sleeves). `TEE_OLDER`: hlab's
/// older-tee hero file as shipped (MakeHuman, face identity on, the
/// library tee-crew); `TEE_OLDER_BODY`: its uncut body. hlab's panel: all
/// three rest vertices at |x| < 0.85 of the LeftUpperArm head's |x| and
/// above the waist (Hips head y + 0.08·k) + 0.06·k. Prints:
/// - the file's own tee rows, plain LBS and with the correctives keyed;
/// - MakeHuman's and our body rows carried to the tee by [`tee_rows`].
///
/// For each, the worst edge: where it is, its four vertices' rest
/// positions and rows, beside the file's (MakeHuman's) rows there.
#[test]
fn tee_older_panel() {
    let (Some(path), Some(bp)) = (std::env::var_os("TEE_OLDER"), std::env::var_os("TEE_OLDER_BODY")) else {
        eprintln!("tee_older_panel: TEE_OLDER / TEE_OLDER_BODY unset; skipped");
        return;
    };
    let f = load_shipped("older hero", &std::fs::read(path).unwrap());
    let sb = load_baseline("older body_full", &std::fs::read(bp).unwrap(), None);
    assert!(sb.skel.bones.iter().zip(&f.skel.bones).all(|(a, c)| a.name == c.name), "body and hero file skeletons differ");
    let s = &f.skel;
    let k = scale_of(&f);
    // the tee: garment components (welded by position) reaching above the
    // upper arm joints less 5 cm (the chinos and shoes stay below)
    let key = |p: Point3| p.map(|x| (x * 1e5).round() as i32);
    let mut wid: HashMap<[i32; 3], usize> = HashMap::new();
    let wv: Vec<usize> = (0..f.pos.len()).map(|v| { let n = wid.len(); *wid.entry(key(f.pos[v])).or_insert(n) }).collect();
    let mut par: Vec<usize> = (0..wid.len()).collect();
    fn root(par: &mut [usize], mut x: usize) -> usize {
        while par[x] != x {
            par[x] = par[par[x]];
            x = par[x];
        }
        x
    }
    for t in &f.cloth_tris {
        for q in 1..3 {
            let (a, c) = (root(&mut par, wv[t[0] as usize]), root(&mut par, wv[t[q] as usize]));
            par[a] = c;
        }
    }
    let arm_y = jp(s, find(s, "LeftUpperArm").unwrap())[1];
    let mut top: HashMap<usize, f32> = HashMap::new();
    for v in (0..f.pos.len()).filter(|&v| f.cloth[v]) {
        let r = root(&mut par, wv[v]);
        let e = top.entry(r).or_insert(f32::MIN);
        *e = e.max(f.pos[v][1]);
    }
    let tee_tris: Vec<[u32; 3]> = f.cloth_tris.iter().copied().filter(|t| top[&root(&mut par, wv[t[0] as usize])] > arm_y - 0.05 * k).collect();
    let mut gmap: HashMap<u32, u32> = HashMap::new();
    let mut geo: Vec<Point3> = Vec::new();
    let ttris: Vec<[u32; 3]> = tee_tris.iter().map(|t| t.map(|v| *gmap.entry(v).or_insert_with(|| { geo.push(f.pos[v as usize]); geo.len() as u32 - 1 }))).collect();
    let ty = geo.iter().map(|p| p[1]).fold((f32::MAX, f32::MIN), |(l, h), y| (l.min(y), h.max(y)));
    eprintln!("== older hero tee: {} verts / {} tris, y {:.1}..{:.1} cm; scale {k:.3}; correctives in file: {}", geo.len(), ttris.len(), ty.0 * 100.0, ty.1 * 100.0, f.corr.is_some());
    for j in ["Hips", "Spine", "Spine1", "Spine2", "Chest", "UpperChest", "LeftUpperArm"] {
        if let Some(i) = find(s, j) {
            eprintln!("   joint {j:<12} {} cm", cm(jp(s, i)));
        }
    }
    let bf = with_cloth(&sb, &geo, &ttris);
    let n = bf.solve_n;
    let bow = POSES.iter().position(|p| p.0 == "bow").unwrap();
    let (_, arms, turns) = POSES[bow];
    let pose = hlab_pose(s, arms, turns);
    let ax = jp(s, find(s, "LeftUpperArm").unwrap())[0].abs();
    let mid_z = jp(s, find(s, "Spine2").unwrap())[2];
    // hlab's panel floor: waist = the Hips joint head's y + 0.08·k, floor =
    // waist + 0.06·k, k = height / 1.75 (`TEE_HEIGHT_M`, the spec's height;
    // else the mesh's span)
    let kh = std::env::var("TEE_HEIGHT_M").ok().and_then(|x| x.parse::<f32>().ok()).map_or(k, |h| h / 1.75);
    let hy = jp(s, find(s, "Hips").unwrap())[1];
    let floors: Vec<(String, f32)> = vec![(format!("hlab waist+6 (k {kh:.3})"), hy + 0.08 * kh + 0.06 * kh)];
    // the edges of a panel with floor `fy` over triangles `tris` of `pos`
    let edges_at = |pos: &[Point3], tris: &[[u32; 3]], fy: f32| -> Vec<([u32; 3], [u32; 3])> {
        let inp = |v: u32| {
            let p = pos[v as usize];
            p[0].abs() < 0.85 * ax && p[1] > fy
        };
        let mut weld: HashMap<[i32; 3], u32> = HashMap::new();
        let mut id = HashMap::new();
        for t in tris {
            for &v in t {
                let m = weld.len() as u32;
                id.insert(v, *weld.entry(key(pos[v as usize])).or_insert(m));
            }
        }
        let mut em: HashMap<(u32, u32), Vec<usize>> = HashMap::new();
        for (fi, t) in tris.iter().enumerate() {
            for q in 0..3 {
                let (x, y) = (id[&t[q]], id[&t[(q + 1) % 3]]);
                if x != y {
                    em.entry((x.min(y), x.max(y))).or_default().push(fi);
                }
            }
        }
        let panel: Vec<bool> = tris.iter().map(|t| t.iter().all(|&v| inp(v))).collect();
        let mut out: Vec<_> = em.into_iter().filter(|(_, fs)| fs.len() == 2 && panel[fs[0]] && panel[fs[1]]).map(|(e, fs)| (e, tris[fs[0]], tris[fs[1]])).collect();
        out.sort_unstable_by_key(|x| x.0);
        out.into_iter().map(|(_, a, c)| (a, c)).collect()
    };
    // the file's MakeHuman row at the file vertex nearest `p`
    let file_row = |p: Point3| -> String {
        let v = tee_tris.iter().flatten().min_by(|&&a, &&c| length(sub(f.pos[a as usize], p)).total_cmp(&length(sub(f.pos[c as usize], p)))).unwrap();
        row_names(s, &f.weights[*v as usize])
    };
    let report = |lab: &str, pos: &[Point3], w: &[Influences4], posed: &[Point3], edges: &[([u32; 3], [u32; 3])]| {
        let (d, at, e) = tee_fold(pos, posed, edges);
        let side = if at[2] > mid_z { "front" } else { "back" };
        eprintln!("   {lab:<26} bow {d:.1} @{} ({side}; {} edges)", cm(at), edges.len());
        if let Some((a, c)) = e {
            let mut vs: Vec<u32> = a.iter().chain(c.iter()).copied().collect();
            vs.sort_unstable();
            vs.dedup();
            for v in vs {
                let p = pos[v as usize];
                let mv = sub(posed[v as usize], p);
                eprintln!("      v{v} {} moved {}: {} || file (MH) {}", cm(p), cm(mv), row_names(s, &w[v as usize]), file_row(p));
            }
        }
    };
    for (fl, fy) in &floors {
        eprintln!("-- panel floor {fl}: y > {:.1} cm", fy * 100.0);
        let fe = edges_at(&f.pos, &tee_tris, *fy);
        let plain = skin_lbs(&f.pos, &f.weights, s, &pose);
        report("file MH as shipped, LBS", &f.pos, &f.weights, &plain, &fe);
        if let Some(c) = &f.corr {
            let src = c.rules_only(s, &pose, &f.pos);
            let keyed = skin_lbs(&src, &f.weights, s, &pose);
            report("file MH as shipped, keyed", &f.pos, &f.weights, &keyed, &fe);
        }
        // `TEE_OLDER_MF`: hlab's same character built with meshforge's
        // weights; its own tee rows, on the same vertices as `TEE_OLDER`
        if let Some(p2) = std::env::var_os("TEE_OLDER_MF") {
            let g = load_shipped("older hero (meshforge)", &std::fs::read(p2).unwrap());
            assert!(g.pos.len() == f.pos.len() && g.pos.iter().zip(&f.pos).all(|(a, c)| length(sub(*a, *c)) < 1e-5), "TEE_OLDER_MF: vertices differ from TEE_OLDER");
            let plain = skin_lbs(&g.pos, &g.weights, &g.skel, &pose);
            report("file meshforge as shipped, LBS", &g.pos, &g.weights, &plain, &fe);
            if let Some(c) = &g.corr {
                let src = c.rules_only(&g.skel, &pose, &g.pos);
                let keyed = skin_lbs(&src, &g.weights, &g.skel, &pose);
                report("file meshforge, keyed", &g.pos, &g.weights, &keyed, &fe);
            }
        }
        let be = edges_at(&bf.pos, &bf.cloth_tris, *fy);
        for (lab, opts) in variants() {
            let w = match &opts {
                None => sb.weights.clone(),
                Some(o) => solve(&sb, o),
            };
            let mut wf = w.clone();
            wf.resize(bf.pos.len(), ([0; 4], [1.0, 0.0, 0.0, 0.0]));
            let rows = tee_rows(&bf, &wf);
            let q = skin_lbs(&bf.pos, &rows, s, &pose);
            report(&format!("{lab} body -> port tee, LBS"), &bf.pos, &rows, &q, &be);
        }
    }
    let _ = n;
}
