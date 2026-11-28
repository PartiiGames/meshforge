//! W6: metrics for what the W5 blind council saw and the W5 metrics missed
//! (design §12). hlab's baseline is all-rights-reserved, never committed;
//! the test skips when it is absent. Numbers only, printed to stderr;
//! nothing here renders or writes a mesh.
//!
//! Run with `cargo test --release --features gltf --test w6_council -- --ignored --nocapture`
//! (`MESHFORGE_BASELINE=<dir>` to point elsewhere).
//!
//! Per body (hero × tier, A = hlab's weights, B = `auto_weights`), worst over
//! the 9 frames of `grip_fist` (hlab's palmward fist) and over a synthetic
//! 90° palmward fist, both hands:
//! - `leak`: hand vertices that lie on one finger (geometrically) but carry
//!   more than 0.05 weight from another finger's joints; `leakmx` the
//!   largest such weight.
//! - `flip`: hand triangles whose posed normal points away from the rest
//!   normal carried by both the nearest bone and its parent (an inverted
//!   face); `crum`: hand triangles whose area shrinks below 15 %.
//! - `pen`: intersecting pairs of non-adjacent hand triangles; `xpen` the
//!   pairs that lie on two different fingers (fingers through fingers).
//! - `tip`: distal phalanges that do not follow their bone: the largest
//!   per-finger mean distance (mm) between the skinned vertex and the
//!   vertex moved rigidly by the last finger joint.
//! - `estr`: hand edges stretched beyond 2× or squashed below 0.4×.
//!
//! Forearm, worst over `test_forearm_twist`, on the fused base layer (the
//! woman's sweatshirt sleeves) and on the separate sweatshirt garment file
//! (transferred from the body's weights with default options):
//! - `poke`: sleeve vertices of the forearm/hand region inside the posed
//!   skin that were outside it at rest; `pkmm` the deepest (mm).
//! - `flare`: largest ratio, over sleeve vertices in the last quarter of the
//!   forearm, of the posed to rest distance to the forearm axis.
#![cfg(feature = "gltf")]
#![allow(clippy::needless_range_loop, clippy::type_complexity)]

#[path = "support/blender_weights.rs"]
mod blender_weights;
mod common;
#[path = "support/correctives.rs"]
mod correctives;
#[path = "support/gltf_anim.rs"]
mod gltf_anim;
#[path = "support/rebuild.rs"]
mod rebuild;
#[path = "support/xfer.rs"]
mod xfer;

use common::humanoid::{find, fist_pose, jpos, posed, ppos};
use meshforge::io::gltf::{import_with, ImportOptions};
use meshforge::math::{
    add, cross, dot, length, mat4_mul, mat4_transform_point, mat4_transform_vector, normalize,
    scale, sub, Mat4,
};
use meshforge::weights::bvh::Bvh;
use meshforge::weights::metrics::{polyline_distance, skin_lbs};
use meshforge::weights::skeleton_roles::seg_closest;
use meshforge::weights::weld::{weld, Shells};
use meshforge::weights::{
    auto_weights_with, transfer_weights_prepared, AutoWeightsOptions, Influences4, SkinnedMeshRef,
    TransferOptions, TransferSource, TriMeshRef,
};
use meshforge::{Point3, Skeleton};
use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::time::Instant;

fn root() -> PathBuf {
    std::env::var_os("MESHFORGE_BASELINE")
        .map(PathBuf::from)
        .unwrap_or_else(|| {
            PathBuf::from(std::env::var_os("HOME").unwrap_or_default())
                .join("NonCloud/PAZA/Projects/humanoid-lab/out/modelii-baseline")
        })
}

/// Every skinned object merged: positions, triangles, weights, skeleton.
fn load_body(bytes: &[u8]) -> (Vec<Point3>, Vec<[u32; 3]>, Vec<Influences4>, Skeleton) {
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
    (
        m.positions().to_vec(),
        tris,
        j.into_iter().zip(w).collect(),
        skel,
    )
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

/// A clip GLB: the body itself, else a sibling `body.glb` one tier down.
fn clips_for(bytes: &[u8], file: &std::path::Path) -> Option<gltf_anim::Glb> {
    let has = |g: &gltf_anim::Glb| g.animation_names().iter().any(|a| a == "grip_fist");
    if let Some(g) = gltf_anim::Glb::parse(bytes).filter(has) {
        return Some(g);
    }
    let dir = file.parent()?;
    for t in ["game", "phone"] {
        if let Some(g) = std::fs::read(dir.join(t).join("body.glb"))
            .ok()
            .and_then(|b| gltf_anim::Glb::parse(&b))
            .filter(has)
        {
            return Some(g);
        }
    }
    None
}

// ------------------------------------------------------------ geometry

/// Skeleton segments (parent joint → child joint), owned by the parent.
fn segments(s: &Skeleton) -> Vec<(usize, Point3, Point3)> {
    let mut out = Vec::new();
    for (j, b) in s.bones.iter().enumerate() {
        if let Some(p) = b.parent {
            let (a, c) = (jpos(s, p as usize), jpos(s, j));
            if length(sub(c, a)) > 1e-4 {
                out.push((p as usize, a, c));
            }
        }
    }
    out
}

fn base_name(s: &Skeleton, j: usize) -> &str {
    s.bones[j].name.rsplit(':').next().unwrap_or("")
}

/// Joint owning the nearest skeleton segment, per point.
fn nearest_owner(pts: &[Point3], segs: &[(usize, Point3, Point3)]) -> Vec<usize> {
    pts.iter()
        .map(|&p| {
            segs.iter()
                .map(|&(o, a, b)| (seg_closest(a, b, p).1, o))
                .min_by(|x, y| x.0.total_cmp(&y.0))
                .map_or(usize::MAX, |x| x.1)
        })
        .collect()
}

struct Finger {
    joints: Vec<usize>,
    pts: Vec<Point3>,
    radius: f32,
}

/// Finger chains of both hands (thumb included): joints `F1..F4`.
fn fingers(s: &Skeleton, pos: &[Point3]) -> Vec<Finger> {
    let mut out = Vec::new();
    for side in ["Left", "Right"] {
        for f in ["Thumb", "Index", "Middle", "Ring", "Pinky"] {
            let joints: Vec<usize> = (1..=4)
                .filter_map(|k| find(s, &format!("{side}Hand{f}{k}")))
                .collect();
            if joints.len() < 3 {
                continue;
            }
            let mut pts: Vec<Point3> = joints.iter().map(|&j| jpos(s, j)).collect();
            if joints.len() == 3 {
                // No tip joint: extend the last phalanx by its own length.
                let (a, b) = (pts[1], pts[2]);
                pts.push([2.0 * b[0] - a[0], 2.0 * b[1] - a[1], 2.0 * b[2] - a[2]]);
            }
            let mid = [
                0.5 * (pts[1][0] + pts[2][0]),
                0.5 * (pts[1][1] + pts[2][1]),
                0.5 * (pts[1][2] + pts[2][2]),
            ];
            let seg = length(sub(pts[2], pts[1]));
            let mut near: Vec<f32> = pos
                .iter()
                .filter(|p| length(sub(**p, mid)) < 0.6 * seg)
                .map(|p| polyline_distance(&pts, *p))
                .collect();
            if near.is_empty() {
                continue;
            }
            near.sort_by(f32::total_cmp);
            out.push(Finger {
                joints,
                pts,
                radius: near[near.len() / 2],
            });
        }
    }
    out
}

/// Finger label per vertex: the finger whose polyline is within 1.5 radii,
/// clearly nearer than any other (1.3×), and past its first joint.
fn finger_labels(pos: &[Point3], fs: &[Finger]) -> Vec<u32> {
    pos.iter()
        .map(|&p| {
            let mut d: Vec<(f32, usize)> = fs
                .iter()
                .enumerate()
                .map(|(i, f)| (polyline_distance(&f.pts, p), i))
                .collect();
            d.sort_by(|a, b| a.0.total_cmp(&b.0));
            let (d0, i) = d[0];
            let f = &fs[i];
            let dir = normalize(sub(f.pts[1], f.pts[0]));
            let ok = d0 < 1.5 * f.radius
                && d.get(1).is_none_or(|x| x.0 > 1.3 * d0)
                && dot(sub(p, f.pts[0]), dir) > 0.0;
            if ok {
                i as u32
            } else {
                u32::MAX
            }
        })
        .collect()
}

fn tri_normal(p: &[Point3], t: &[u32; 3]) -> (Point3, f32) {
    let n = cross(
        sub(p[t[1] as usize], p[t[0] as usize]),
        sub(p[t[2] as usize], p[t[0] as usize]),
    );
    let l = length(n);
    (if l > 0.0 { n.map(|c| c / l) } else { n }, 0.5 * l)
}

fn seg_hits_tri(p: Point3, q: Point3, a: Point3, b: Point3, c: Point3) -> bool {
    // Möller–Trumbore on the segment p→q.
    let d = sub(q, p);
    let e1 = sub(b, a);
    let e2 = sub(c, a);
    let h = cross(d, e2);
    let det = dot(e1, h);
    if det.abs() < 1e-14 {
        return false;
    }
    let f = 1.0 / det;
    let s = sub(p, a);
    let u = f * dot(s, h);
    if !(0.0..=1.0).contains(&u) {
        return false;
    }
    let qv = cross(s, e1);
    let v = f * dot(d, qv);
    if v < 0.0 || u + v > 1.0 {
        return false;
    }
    let t = f * dot(e2, qv);
    (1e-5..=1.0 - 1e-5).contains(&t)
}

fn tris_intersect(p: &[Point3], t: &[u32; 3], u: &[u32; 3]) -> bool {
    let g = |i: u32| p[i as usize];
    for k in 0..3 {
        if seg_hits_tri(g(t[k]), g(t[(k + 1) % 3]), g(u[0]), g(u[1]), g(u[2])) {
            return true;
        }
        if seg_hits_tri(g(u[k]), g(u[(k + 1) % 3]), g(t[0]), g(t[1]), g(t[2])) {
            return true;
        }
    }
    false
}

/// Intersecting pairs among `tris` (welded indices, so seam copies count as
/// adjacent), by a uniform grid. Returns the pairs.
fn self_intersections(p: &[Point3], tris: &[[u32; 3]]) -> Vec<(u32, u32)> {
    if tris.is_empty() {
        return Vec::new();
    }
    let mut el = 0f32;
    for t in tris {
        el += length(sub(p[t[0] as usize], p[t[1] as usize]));
    }
    let cell = 2.0 * el / tris.len() as f32;
    let mut grid: HashMap<[i32; 3], Vec<u32>> = HashMap::new();
    for (i, t) in tris.iter().enumerate() {
        let mut lo = [f32::INFINITY; 3];
        let mut hi = [f32::NEG_INFINITY; 3];
        for &v in t {
            for c in 0..3 {
                lo[c] = lo[c].min(p[v as usize][c]);
                hi[c] = hi[c].max(p[v as usize][c]);
            }
        }
        let a = lo.map(|x| (x / cell).floor() as i32);
        let b = hi.map(|x| (x / cell).floor() as i32);
        for x in a[0]..=b[0] {
            for y in a[1]..=b[1] {
                for z in a[2]..=b[2] {
                    grid.entry([x, y, z]).or_default().push(i as u32);
                }
            }
        }
    }
    let mut seen = HashSet::new();
    let mut out = Vec::new();
    for v in grid.values() {
        for i in 0..v.len() {
            for j in i + 1..v.len() {
                let (a, b) = (v[i].min(v[j]), v[i].max(v[j]));
                let (ta, tb) = (&tris[a as usize], &tris[b as usize]);
                if ta.iter().any(|x| tb.contains(x)) || !seen.insert((a, b)) {
                    continue;
                }
                if tris_intersect(p, ta, tb) {
                    out.push((a, b));
                }
            }
        }
    }
    out
}

// ------------------------------------------------------------ body

struct Body {
    label: String,
    hero: String,
    tier: String,
    pos: Vec<Point3>,
    wa: Vec<Influences4>,
    skel: Skeleton,
    /// Welded index per input vertex, and welded positions.
    vmap: Vec<u32>,
    /// One input vertex per welded vertex.
    rep: Vec<usize>,
    /// Skin triangles (welded indices) and base-layer vertices (input).
    skin: Vec<[u32; 3]>,
    base_verts: Vec<usize>,
    /// Base-layer triangles (input indices).
    base_tris: Vec<[u32; 3]>,
    clips: Option<gltf_anim::Glb>,
    idx: Vec<u32>,
}

fn load(file: &std::path::Path, root: &std::path::Path) -> Option<Body> {
    let bytes = std::fs::read(file).ok()?;
    let (pos, tris, wa, skel) = load_body(&bytes);
    let idx: Vec<u32> = tris.iter().flatten().copied().collect();
    let wd = weld(&TriMeshRef::new(&pos, &idx), 1e-5);
    let sh = Shells::new(&wd.positions, &wd.tris);
    let s = sh.largest()? as u32;
    let mut rep = vec![usize::MAX; wd.positions.len()];
    for (i, &m) in wd.vert_map.iter().enumerate() {
        if (m as usize) < rep.len() && rep[m as usize] == usize::MAX {
            rep[m as usize] = i;
        }
    }
    let skin: Vec<[u32; 3]> = (0..wd.tris.len())
        .filter(|&t| sh.tri_shell[t] == s)
        .map(|t| wd.tris[t])
        .collect();
    let mut is_skin = vec![false; pos.len()];
    for t in &skin {
        for &v in t {
            is_skin[rep[v as usize]] = true;
        }
    }
    let mut on_base = vec![false; pos.len()];
    for (t, &src) in wd.tri_src.iter().enumerate() {
        if sh.tri_shell[t] != s {
            for &v in &tris[src as usize] {
                on_base[v as usize] = true;
            }
        }
    }
    let base_verts: Vec<usize> = (0..pos.len()).filter(|&v| on_base[v]).collect();
    let base_tris: Vec<[u32; 3]> = wd
        .tri_src
        .iter()
        .enumerate()
        .filter(|&(t, _)| sh.tri_shell[t] != s)
        .map(|(_, &src)| tris[src as usize])
        .collect();
    let rel = file.strip_prefix(root).unwrap_or(file);
    let comps: Vec<String> = rel
        .iter()
        .map(|c| c.to_string_lossy().to_string())
        .collect();
    let hero = comps[0].clone();
    let tier = if comps.len() > 2 {
        comps[1].clone()
    } else {
        "full".into()
    };
    let clips = clips_for(&bytes, file);
    Some(Body {
        label: format!("{hero}/{tier}"),
        hero,
        tier,
        pos,
        wa,
        skel,
        vmap: wd.vert_map,
        rep,
        skin,
        base_verts,
        base_tris,
        clips,
        idx,
    })
}

#[derive(Default, Clone, Copy)]
struct Hand {
    leak: usize,
    leakmx: f32,
    flip: usize,
    crum: usize,
    pen: usize,
    xpen: usize,
    tip: f32,
    estr: usize,
}

impl Hand {
    fn worst(self, o: Hand) -> Hand {
        Hand {
            leak: self.leak.max(o.leak),
            leakmx: self.leakmx.max(o.leakmx),
            flip: self.flip.max(o.flip),
            crum: self.crum.max(o.crum),
            pen: self.pen.max(o.pen),
            xpen: self.xpen.max(o.xpen),
            tip: self.tip.max(o.tip),
            estr: self.estr.max(o.estr),
        }
    }
}

struct HandCtx {
    /// Welded skin triangles of the hand region.
    tris: Vec<[u32; 3]>,
    /// Nearest owner joint and its parent per hand triangle.
    tri_bones: Vec<(usize, usize)>,
    /// Finger label per welded vertex.
    label: Vec<u32>,
    fingers: Vec<Finger>,
    chain_of: Vec<u32>,
    edges: Vec<(u32, u32)>,
}

fn hand_ctx(b: &Body) -> HandCtx {
    let wpos: Vec<Point3> = b.rep.iter().map(|&i| b.pos[i]).collect();
    let segs = segments(&b.skel);
    let owner = nearest_owner(&wpos, &segs);
    let is_hand = |j: usize| j != usize::MAX && base_name(&b.skel, j).contains("Hand");
    let mut tris = Vec::new();
    let mut tri_bones = Vec::new();
    for t in &b.skin {
        if t.iter().all(|&v| is_hand(owner[v as usize])) {
            let c = [0, 1, 2].map(|k| {
                (wpos[t[0] as usize][k] + wpos[t[1] as usize][k] + wpos[t[2] as usize][k]) / 3.0
            });
            let o = nearest_owner(&[c], &segs)[0];
            let par = b.skel.bones[o].parent.map_or(o, |p| p as usize);
            tris.push(*t);
            tri_bones.push((o, par));
        }
    }
    let fs = fingers(&b.skel, &wpos);
    let label = finger_labels(&wpos, &fs);
    let mut chain_of = vec![u32::MAX; b.skel.len()];
    for (c, f) in fs.iter().enumerate() {
        for &j in &f.joints {
            chain_of[j] = c as u32;
        }
    }
    let mut es = HashSet::new();
    for t in &tris {
        for k in 0..3 {
            let (u, v) = (t[k].min(t[(k + 1) % 3]), t[k].max(t[(k + 1) % 3]));
            es.insert((u, v));
        }
    }
    HandCtx {
        tris,
        tri_bones,
        label,
        fingers: fs,
        chain_of,
        edges: es.into_iter().collect(),
    }
}

/// `src`: the input positions to skin (the rest, or the rest plus hlab's
/// corrective shapes); every reference stays the plain rest.
fn hand_metrics(b: &Body, h: &HandCtx, w: &[Influences4], pose: &[Mat4], src: &[Point3]) -> Hand {
    let wpos: Vec<Point3> = b.rep.iter().map(|&i| b.pos[i]).collect();
    let wsrc: Vec<Point3> = b.rep.iter().map(|&i| src[i]).collect();
    let ww: Vec<Influences4> = b.rep.iter().map(|&i| w[i]).collect();
    let q = skin_lbs(&wsrc, &ww, &b.skel, pose);
    let skm = |j: usize| mat4_mul(&pose[j], &b.skel.inverse_bind(j).unwrap());
    let mut out = Hand::default();
    // Leak.
    let mut on_hand = vec![false; wpos.len()];
    for t in &h.tris {
        for &v in t {
            on_hand[v as usize] = true;
        }
    }
    for v in 0..wpos.len() {
        let c = h.label[v];
        if c == u32::MAX || !on_hand[v] {
            continue;
        }
        let other: f32 = (0..4)
            .filter(|&k| {
                let cj = h.chain_of[ww[v].0[k] as usize];
                cj != u32::MAX && cj != c
            })
            .map(|k| ww[v].1[k])
            .sum();
        if other > 0.05 {
            out.leak += 1;
        }
        out.leakmx = out.leakmx.max(other);
    }
    // Flips and crumples.
    for (t, &(o, par)) in h.tris.iter().zip(&h.tri_bones) {
        let (n0, a0) = tri_normal(&wpos, t);
        let (n1, a1) = tri_normal(&q, t);
        if a0 <= 0.0 {
            continue;
        }
        let r1 = normalize(mat4_transform_vector(&skm(o), n0));
        let r2 = normalize(mat4_transform_vector(&skm(par), n0));
        if dot(n1, r1) < 0.0 && dot(n1, r2) < 0.0 {
            out.flip += 1;
        }
        if a1 < 0.15 * a0 {
            out.crum += 1;
        }
    }
    // Penetration.
    for (a, c) in self_intersections(&q, &h.tris) {
        out.pen += 1;
        let la = h.tris[a as usize].map(|v| h.label[v as usize]);
        let lc = h.tris[c as usize].map(|v| h.label[v as usize]);
        let fa = la.iter().find(|&&x| x != u32::MAX);
        let fc = lc.iter().find(|&&x| x != u32::MAX);
        if let (Some(x), Some(y)) = (fa, fc) {
            if x != y {
                out.xpen += 1;
            }
        }
    }
    // Tip following.
    for (c, f) in h.fingers.iter().enumerate() {
        let last = f.joints[2.min(f.joints.len() - 1)];
        let p3 = jpos(&b.skel, last);
        let dir = normalize(sub(p3, f.pts[1]));
        let m = skm(last);
        let (mut s, mut n) = (0f32, 0usize);
        for v in 0..wpos.len() {
            if h.label[v] == c as u32 && dot(sub(wpos[v], p3), dir) > 0.0 {
                s += length(sub(q[v], mat4_transform_point(&m, wpos[v])));
                n += 1;
            }
        }
        if n > 0 {
            out.tip = out.tip.max(1e3 * s / n as f32);
        }
    }
    // Edge stretch.
    for &(u, v) in &h.edges {
        let r = length(sub(wpos[u as usize], wpos[v as usize]));
        if r <= 0.0 {
            continue;
        }
        let k = length(sub(q[u as usize], q[v as usize])) / r;
        if !(0.4..=2.0).contains(&k) {
            out.estr += 1;
        }
    }
    out
}

/// Arm skin (welded vertices nearest an `Arm`/`ForeArm*` bone) that lies
/// behind the base layer at rest (within 20 mm, on the inner side of the
/// nearest cloth triangle) and in front of it when posed: skin showing
/// through the sleeve. Returns the per-vertex rest set and the posed count.
fn skin_through(
    skel: &Skeleton,
    wpos: &[Point3],
    ws: &[Point3],
    pos: &[Point3],
    q: &[Point3],
    base_tris: &[[u32; 3]],
    under: &mut Option<Vec<bool>>,
) -> usize {
    if base_tris.is_empty() {
        return 0;
    }
    let idx: Vec<u32> = base_tris.iter().flatten().copied().collect();
    let offset = |bvh: &Bvh, p: &[Point3], x: Point3| -> Option<f32> {
        let h = bvh.closest_point(x, 0.02 * 0.02)?;
        let t = &idx[3 * h.tri as usize..3 * h.tri as usize + 3];
        let n = normalize(cross(
            sub(p[t[1] as usize], p[t[0] as usize]),
            sub(p[t[2] as usize], p[t[0] as usize]),
        ));
        Some(dot(sub(x, h.point), n))
    };
    if under.is_none() {
        let segs = segments(skel);
        let owner = nearest_owner(wpos, &segs);
        let bvh = Bvh::from_indices(pos, &idx);
        // Cloth winding: the sign most arm skin has.
        let offs: Vec<Option<f32>> = (0..wpos.len())
            .map(|v| {
                let o = owner[v];
                let n = if o == usize::MAX {
                    ""
                } else {
                    base_name(skel, o)
                };
                if n.ends_with("Arm") || n.contains("ForeArm") {
                    offset(&bvh, pos, wpos[v])
                } else {
                    None
                }
            })
            .collect();
        let neg = offs.iter().flatten().filter(|&&x| x < 0.0).count();
        let pos_n = offs.iter().flatten().filter(|&&x| x > 0.0).count();
        let sgn = if neg >= pos_n { 1.0 } else { -1.0 };
        *under = Some(
            offs.iter()
                .map(|o| o.is_some_and(|x| sgn * x < 0.0))
                .collect(),
        );
        SIGN.with(|c| c.set(sgn));
    }
    let u = under.as_ref().unwrap();
    let sgn = SIGN.with(|c| c.get());
    let bvh = Bvh::from_indices(q, &idx);
    (0..ws.len())
        .filter(|&v| u[v] && offset(&bvh, q, ws[v]).is_some_and(|x| sgn * x > 0.0))
        .count()
}

thread_local! {
    static SIGN: std::cell::Cell<f32> = const { std::cell::Cell::new(1.0) };
}

#[derive(Default, Clone, Copy)]
struct Cuff {
    poke: usize,
    pkmm: f32,
    flare: f32,
}

/// Sleeve metrics for garment vertices `gp` (rest) / `gq` (posed) against
/// the skin (welded `wpos` rest, `ws` posed).
#[allow(clippy::too_many_arguments)]
fn cuff_metrics(
    skel: &Skeleton,
    pose: &[Mat4],
    wpos: &[Point3],
    ws: &[Point3],
    skin: &[[u32; 3]],
    rest_bvh: &Bvh,
    gp: &[Point3],
    gq: &[Point3],
) -> Cuff {
    let segs = segments(skel);
    let owner = nearest_owner(gp, &segs);
    let idx: Vec<u32> = skin.iter().flatten().copied().collect();
    let bvh = Bvh::from_indices(ws, &idx);
    let _ = wpos;
    let mut out = Cuff::default();
    for side in ["Left", "Right"] {
        let (Some(fa), Some(h)) = (
            find(skel, &format!("{side}ForeArm")),
            find(skel, &format!("{side}Hand")),
        ) else {
            continue;
        };
        let (e0, h0, e1, h1) = (jpos(skel, fa), jpos(skel, h), ppos(pose, fa), ppos(pose, h));
        for v in 0..gp.len() {
            let o = owner[v];
            if o == usize::MAX {
                continue;
            }
            let n = base_name(skel, o);
            if !(n.starts_with(&format!("{side}ForeArm")) || n.starts_with(&format!("{side}Hand")))
            {
                continue;
            }
            if xfer::inside_by_rays(&bvh, gq[v]) && !xfer::inside_by_rays(rest_bvh, gp[v]) {
                out.poke += 1;
                let d = bvh
                    .closest_point(gq[v], f32::INFINITY)
                    .map_or(0.0, |x| x.dist2.sqrt());
                out.pkmm = out.pkmm.max(1e3 * d);
            }
            let (t, d0) = seg_closest(e0, h0, gp[v]);
            if t > 0.75 && d0 > 0.0 {
                let (_, d1) = seg_closest(e1, h1, gq[v]);
                out.flare = out.flare.max((d1 / d0).sqrt());
            }
        }
    }
    out
}

/// Defaults, or the W6_BLEND / W6_DORSAL / W6_FSMOOTH / W6_CUFF overrides (sweeps).
fn opts() -> AutoWeightsOptions {
    let mut o = AutoWeightsOptions::default();
    let env = |k: &str| std::env::var(k).ok().and_then(|x| x.parse::<f32>().ok());
    if let Some(x) = env("W6_BLEND") {
        o.finger_blend = x;
    }
    if let Some(x) = env("W6_DORSAL") {
        o.finger_dorsal_shift = x;
    }
    if let Some(x) = env("W6_FSMOOTH") {
        o.finger_smoothing = x as u32;
    }
    if let Some(x) = env("W6_TIPLAG") {
        o.finger_tip_lag = x;
    }
    if std::env::var("W6_SHOULDER").is_ok_and(|v| v == "hlab") {
        o.shoulder_style = meshforge::weights::ShoulderStyle::Hlab;
    }
    if let Some(x) = env("W6_CUFF") {
        o.sleeve_hand_cap = x;
    }
    if let Some(x) = env("W7_SSMOOTH") {
        o.shoulder_smoothing = x as u32;
    }
    if let Some(x) = env("W7_LOOSE") {
        o.transfer.loose_blend = x;
    }
    o
}

#[test]
#[ignore]
fn w6_council_metrics() {
    let r = root();
    let files: Vec<PathBuf> = [
        "hero-man/body_full.glb",
        "hero-man/game/body.glb",
        "hero-man/phone/body.glb",
        "hero-woman/body_full.glb",
        "hero-woman/game/body.glb",
        "hero-woman/phone/body.glb",
    ]
    .iter()
    .map(|f| r.join(f))
    .filter(|p| p.exists())
    .collect();
    if files.is_empty() {
        eprintln!(
            "SKIP: hlab baseline not found at {} (set MESHFORGE_BASELINE)",
            r.display()
        );
        return;
    }
    eprintln!(
        "\n{:<18} {:>1} | {:>15} | {:>4} {:>4} {:>5} {:>5} {:>5} {:>5} {:>5} {:>5} | {:>4} {:>4} {:>5} {:>5} {:>5} {:>5} {:>5} {:>5} | {:>9}",
        "body", "", "", "leak", "lkmx", "flip", "crum", "pen", "xpen", "tipmm", "estr", "leak", "lkmx", "flip", "crum", "pen", "xpen", "tipmm", "estr", "ms"
    );
    eprintln!(
        "{:<18}   | {:>15} | {:^47} | {:^47} |",
        "", "", "grip_fist (9 frames, worst)", "synthetic 90° fist"
    );
    let mut cuff_rows = Vec::new();
    for file in files {
        let Some(b) = load(&file, &r) else { continue };
        let t = Instant::now();
        let wb = auto_weights_with(&TriMeshRef::new(&b.pos, &b.idx), &b.skel, &opts())
            .unwrap()
            .weights;
        let ms = t.elapsed().as_secs_f64() * 1e3;
        let h = hand_ctx(&b);
        let grip = b
            .clips
            .as_ref()
            .map(|g| clip_frames(g, "grip_fist", &b.skel))
            .unwrap_or_default();
        let sfist = {
            let mut local = fist_pose(&b.skel, "Left", 90.0);
            for (j, l) in fist_pose(&b.skel, "Right", 90.0).into_iter().enumerate() {
                if l.is_some() {
                    local[j] = l;
                }
            }
            posed(&b.skel, &local)
        };
        let bytes = std::fs::read(&file).unwrap();
        let corr =
            gltf_anim::Glb::parse(&bytes).and_then(|g| correctives::Correctives::load(&g, &b.pos));
        let bl = blender_weights::load(&b.hero, &b.tier, &b.pos, &b.skel);
        if let Some(c) = &bl {
            eprintln!(
                "{:<18} C   | Blender auto weights: {:.1} s, {} unmatched, {} with no weight, warnings: {}",
                b.label, c.seconds, c.unmatched, c.empty, if c.warnings.is_empty() { "none".to_string() } else { c.warnings.join(" / ") }
            );
        }
        let mut cols: Vec<(&str, &Vec<Influences4>, bool)> =
            vec![("A", &b.wa, false), ("B", &wb, false)];
        if let Some(c) = &bl {
            cols.push(("C", &c.weights, false));
        }
        if corr.is_some() {
            cols.push(("A+c", &b.wa, true));
            cols.push(("B+c", &wb, true));
            if let Some(c) = &bl {
                cols.push(("C+c", &c.weights, true));
            }
        }
        for (col, w, with_c) in cols {
            let src_grip = |k: usize, p: &[Mat4]| match (&corr, &b.clips) {
                (Some(c), Some(g)) if with_c => c.morphed_at(g, "grip_fist", k, &b.skel, p, &b.pos),
                _ => b.pos.clone(),
            };
            let src_sf = match &corr {
                Some(c) if with_c => c.rules_only(&b.skel, &sfist, &b.pos),
                _ => b.pos.clone(),
            };
            let g = grip
                .iter()
                .enumerate()
                .map(|(k, p)| hand_metrics(&b, &h, w, p, &src_grip(k, p)))
                .fold(Hand::default(), Hand::worst);
            let s = hand_metrics(&b, &h, w, &sfist, &src_sf);
            let kn = |src: &[Point3], p: &[Mat4]| {
                let l = common::humanoid::knuckle_ratio_src(&b.pos, src, w, &b.skel, "Left", p);
                let r = common::humanoid::knuckle_ratio_src(&b.pos, src, w, &b.skel, "Right", p);
                l.0.min(r.0)
            };
            let kg = grip
                .iter()
                .enumerate()
                .map(|(k, p)| kn(&src_grip(k, p), p))
                .fold(f32::INFINITY, f32::min);
            let ks = kn(&src_sf, &sfist);
            eprintln!(
                "{:<18} {:<3} | {:>15} | {:>4} {:>4.2} {:>5} {:>5} {:>5} {:>5} {:>5.1} {:>5} | {:>4} {:>4.2} {:>5} {:>5} {:>5} {:>5} {:>5.1} {:>5} | {:>9} kn {:.3}/{:.3}",
                b.label, col, format!("{} hand tris", h.tris.len()),
                g.leak, g.leakmx, g.flip, g.crum, g.pen, g.xpen, g.tip, g.estr,
                s.leak, s.leakmx, s.flip, s.crum, s.pen, s.xpen, s.tip, s.estr,
                if col == "B" { format!("{ms:.0}") } else { String::new() }, kg, ks
            );
        }
        // Forearm twist: fused base layer, then the sweatshirt garment file.
        let twist = b
            .clips
            .as_ref()
            .map(|g| clip_frames(g, "test_forearm_twist", &b.skel))
            .unwrap_or_default();
        if twist.is_empty() {
            continue;
        }
        let wpos: Vec<Point3> = b.rep.iter().map(|&i| b.pos[i]).collect();
        let sidx: Vec<u32> = b.skin.iter().flatten().copied().collect();
        let rest_bvh = Bvh::from_indices(&wpos, &sidx);
        let gfile = file
            .parent()
            .unwrap()
            .join("garment_mh_sweatshirt-crew-crowd.glb");
        let garment = std::fs::read(&gfile).ok().map(|gb| {
            let (gp, gt, gw, gskel) = load_body(&gb);
            let jmap: Vec<u16> = gskel
                .bones
                .iter()
                .map(|x| b.skel.find(&x.name).unwrap_or(0))
                .collect();
            let gw: Vec<Influences4> = gw
                .iter()
                .map(|(j, w)| (j.map(|x| jmap[x as usize]), *w))
                .collect();
            (gp, gt, gw)
        });
        let mut ccols: Vec<(&str, &Vec<Influences4>)> = vec![("A", &b.wa), ("B", &wb)];
        if let Some(c) = &bl {
            ccols.push(("C", &c.weights));
        }
        for (col, w) in ccols {
            let ww: Vec<Influences4> = b.rep.iter().map(|&i| w[i]).collect();
            let mut fused = Cuff::default();
            let mut gar = Cuff::default();
            let mut under = None;
            let mut through = 0usize;
            let mut through_rest = 0usize;
            let bp: Vec<Point3> = b.base_verts.iter().map(|&v| b.pos[v]).collect();
            let gwb = garment.as_ref().map(|(gp, gt, gw)| {
                if col == "A" {
                    gw.clone()
                } else {
                    let src = SkinnedMeshRef {
                        mesh: TriMeshRef::new(&wpos, &sidx),
                        weights: &ww,
                    };
                    let gidx: Vec<u32> = gt.iter().flatten().copied().collect();
                    transfer_weights_prepared(
                        &TransferSource::new(&src).unwrap(),
                        &TriMeshRef::new(gp, &gidx),
                        &TransferOptions::default(),
                    )
                    .unwrap()
                    .0
                    .weights
                }
            });
            for pose in &twist {
                let ws = skin_lbs(&wpos, &ww, &b.skel, pose);
                let q = skin_lbs(&b.pos, w, &b.skel, pose);
                let bq: Vec<Point3> = b.base_verts.iter().map(|&v| q[v]).collect();
                if under.is_none() {
                    // Rest: the same test against the rest pose (skin already showing).
                    let mut u0 = None;
                    through_rest =
                        skin_through(&b.skel, &wpos, &wpos, &b.pos, &b.pos, &b.base_tris, &mut u0);
                }
                through = through.max(skin_through(
                    &b.skel,
                    &wpos,
                    &ws,
                    &b.pos,
                    &q,
                    &b.base_tris,
                    &mut under,
                ));
                let c = cuff_metrics(&b.skel, pose, &wpos, &ws, &b.skin, &rest_bvh, &bp, &bq);
                fused = Cuff {
                    poke: fused.poke.max(c.poke),
                    pkmm: fused.pkmm.max(c.pkmm),
                    flare: fused.flare.max(c.flare),
                };
                if let (Some((gp, _, _)), Some(gw)) = (&garment, &gwb) {
                    let gq = skin_lbs(gp, gw, &b.skel, pose);
                    let c = cuff_metrics(&b.skel, pose, &wpos, &ws, &b.skin, &rest_bvh, gp, &gq);
                    gar = Cuff {
                        poke: gar.poke.max(c.poke),
                        pkmm: gar.pkmm.max(c.pkmm),
                        flare: gar.flare.max(c.flare),
                    };
                }
            }
            cuff_rows.push(format!(
                "{:<18} {} | {:>5} {:>6.1} {:>5.2} {:>6} | {:>5} {:>6.1} {:>5.2}",
                b.label,
                col,
                fused.poke,
                fused.pkmm,
                fused.flare,
                format!("{through}/{through_rest}"),
                if garment.is_some() {
                    gar.poke.to_string()
                } else {
                    "-".into()
                },
                gar.pkmm,
                gar.flare
            ));
        }
        let _ = (&b.hero, &b.tier, &b.vmap);
    }
    eprintln!(
        "\n{:<18}   | {:^25} | {:^18}",
        "forearm twist", "fused base layer", "sweatshirt garment"
    );
    eprintln!(
        "{:<18}   | {:>5} {:>6} {:>5} {:>6} | {:>5} {:>6} {:>5}",
        "", "poke", "pkmm", "flare", "skin/r", "poke", "pkmm", "flare"
    );
    for row in cuff_rows {
        eprintln!("{row}");
    }
}

/// Where the bad hand edges / crumpled triangles sit: by the nearest
/// bone's owner joint, worst grip frame and the synthetic fist.
#[test]
#[ignore]
fn w6_hand_where() {
    let r = root();
    let f = std::env::var("W6_BODY").unwrap_or_else(|_| "hero-woman/game/body.glb".into());
    let Some(b) = load(&r.join(&f), &r) else {
        return;
    };
    let wb = auto_weights_with(&TriMeshRef::new(&b.pos, &b.idx), &b.skel, &opts())
        .unwrap()
        .weights;
    let h = hand_ctx(&b);
    let wpos: Vec<Point3> = b.rep.iter().map(|&i| b.pos[i]).collect();
    let segs = segments(&b.skel);
    let owner = nearest_owner(&wpos, &segs);
    let grip = b
        .clips
        .as_ref()
        .map(|g| clip_frames(g, "grip_fist", &b.skel))
        .unwrap_or_default();
    let pose = if std::env::var("W6_SFIST").is_ok() {
        let mut local = fist_pose(&b.skel, "Left", 90.0);
        for (j, l) in fist_pose(&b.skel, "Right", 90.0).into_iter().enumerate() {
            if l.is_some() {
                local[j] = l;
            }
        }
        posed(&b.skel, &local)
    } else {
        grip.last().cloned().unwrap()
    };
    let key = |j: usize| {
        base_name(&b.skel, j)
            .replace("Left", "L.")
            .replace("Right", "R.")
            .replace("Hand", "")
    };
    for (col, w) in [("A", &b.wa), ("B", &wb)] {
        let ww: Vec<Influences4> = b.rep.iter().map(|&i| w[i]).collect();
        let q = skin_lbs(&wpos, &ww, &b.skel, &pose);
        let mut m: std::collections::BTreeMap<String, [usize; 3]> = Default::default();
        for &(u, v) in &h.edges {
            let rl = length(sub(wpos[u as usize], wpos[v as usize]));
            let k = length(sub(q[u as usize], q[v as usize])) / rl.max(1e-9);
            if !(0.4..=2.0).contains(&k) {
                m.entry(key(owner[u as usize])).or_default()[0] += 1;
            }
        }
        for (t, &(o, _)) in h.tris.iter().zip(&h.tri_bones) {
            let (_, a0) = tri_normal(&wpos, t);
            let (_, a1) = tri_normal(&q, t);
            if a1 < 0.15 * a0 {
                m.entry(key(o)).or_default()[1] += 1;
            }
        }
        for (a, _) in self_intersections(&q, &h.tris) {
            m.entry(key(h.tri_bones[a as usize].0)).or_default()[2] += 1;
        }
        eprintln!("{f} {col} grip last frame [estr, crum, pen] by owner: {m:?}");
    }
    // Sample weight rows along the left index finger's dorsal line.
    let jn = |j: u16| key(j as usize);
    let row = |w: &Influences4| {
        (0..4)
            .filter(|&k| w.1[k] > 0.004)
            .map(|k| format!("{}:{:.2}", jn(w.0[k]), w.1[k]))
            .collect::<Vec<_>>()
            .join(" ")
    };
    for fname in ["Index", "Thumb"] {
        let Some(fi) = h
            .fingers
            .iter()
            .position(|x| base_name(&b.skel, x.joints[0]) == format!("LeftHand{fname}1"))
        else {
            continue;
        };
        let fg = &h.fingers[fi];
        let mut vs: Vec<(f32, usize)> = (0..wpos.len())
            .filter(|&v| {
                h.label[v] == fi as u32 || (polyline_distance(&fg.pts, wpos[v]) < 1.3 * fg.radius)
            })
            .map(|v| {
                let (t, _) = seg_closest(fg.pts[0], fg.pts[fg.pts.len() - 1], wpos[v]);
                (t, v)
            })
            .collect();
        vs.sort_by(|a, b| a.0.total_cmp(&b.0));
        eprintln!(
            "\nLeft {fname}: {} verts, rows every ~8th (t along F1..F_last | A | B):",
            vs.len()
        );
        for &(t, v) in vs.iter().step_by((vs.len() / 30).max(1)) {
            let i = b.rep[v];
            eprintln!(
                "  t {t:+.2} d {:.1}mm | A[{}] | B[{}]",
                1e3 * polyline_distance(&fg.pts, wpos[v]),
                row(&b.wa[i]),
                row(&wb[i])
            );
        }
    }
}

/// Every vertex hlab weights to the left index chain: our rows beside theirs.
#[test]
#[ignore]
fn w6_index_rows() {
    let r = root();
    let f = std::env::var("W6_BODY").unwrap_or_else(|_| "hero-woman/phone/body.glb".into());
    let fname = std::env::var("W6_FINGER").unwrap_or_else(|_| "Index".into());
    let Some(b) = load(&r.join(&f), &r) else {
        return;
    };
    let out = auto_weights_with(&TriMeshRef::new(&b.pos, &b.idx), &b.skel, &opts()).unwrap();
    let wb = out.weights;
    let key = |j: usize| {
        base_name(&b.skel, j)
            .replace("Left", "L.")
            .replace("Right", "R.")
            .replace("Hand", "")
    };
    let row = |w: &Influences4| {
        (0..4)
            .filter(|&k| w.1[k] > 0.004)
            .map(|k| format!("{}:{:.2}", key(w.0[k] as usize), w.1[k]))
            .collect::<Vec<_>>()
            .join(" ")
    };
    let js: Vec<usize> = (1..=4)
        .filter_map(|k| find(&b.skel, &format!("LeftHand{fname}{k}")))
        .collect();
    let pts: Vec<Point3> = js.iter().map(|&j| jpos(&b.skel, j)).collect();
    let mut seen = HashSet::new();
    let mut rows = Vec::new();
    for v in 0..b.pos.len() {
        let w = &b.wa[v];
        let s: f32 = (0..4)
            .filter(|&k| js.contains(&(w.0[k] as usize)))
            .map(|k| w.1[k])
            .sum();
        if s < 0.3 || !seen.insert(b.vmap[v]) {
            continue;
        }
        let (t, _) = seg_closest(pts[0], pts[pts.len() - 1], b.pos[v]);
        rows.push((t, v));
    }
    rows.sort_by(|a, c| a.0.total_cmp(&c.0));
    eprintln!(
        "{f}: {} welded verts on left {fname} (A share >= 0.3); joints at t = {:?}",
        rows.len(),
        pts.iter()
            .map(|p| seg_closest(pts[0], pts[pts.len() - 1], *p).0)
            .collect::<Vec<_>>()
    );
    for (t, v) in rows {
        eprintln!(
            "  t {t:+.2} d {:.1}mm | A[{}] | B[{}]",
            1e3 * polyline_distance(&pts, b.pos[v]),
            row(&b.wa[v]),
            row(&wb[v])
        );
    }
}

/// The corrective evaluator against hlab's own numbers: rule weights at rest
/// (all should be ~0) and the clip-baked knuckle/fist weights at grip_fist
/// (the rules must reproduce them), plus the overhead/twist rule weights.
#[test]
#[ignore]
fn w6_correctives_check() {
    let r = root();
    for f in [
        "hero-man/game/body.glb",
        "hero-woman/phone/body.glb",
        "hero-woman/body_full.glb",
    ] {
        let Ok(bytes) = std::fs::read(r.join(f)) else {
            continue;
        };
        let g = gltf_anim::Glb::parse(&bytes).unwrap();
        let (pos, _, _, skel) = load_body(&bytes);
        let Some(c) = correctives::Correctives::load(&g, &pos) else {
            eprintln!("{f}: no correctives");
            continue;
        };
        let mapped: usize = c.deltas.iter().map(|d| d.len()).sum();
        eprintln!(
            "\n=== {f}: {} targets, {mapped} mapped deltas",
            c.names.len()
        );
        let show = |w: &[f32]| {
            c.names
                .iter()
                .zip(w)
                .filter(|(n, x)| **x > 0.005 && !n.starts_with("muscle"))
                .map(|(n, x)| format!("{n}:{x:.2}"))
                .collect::<Vec<_>>()
                .join(" ")
        };
        let rest: Vec<Mat4> = skel.bones.iter().map(|b| b.bind).collect();
        let mut w = vec![0f32; c.names.len()];
        c.apply_rules(&skel, &rest, &mut w);
        eprintln!(" rest rules: [{}]", show(&w));
        for clip in [
            "grip_fist",
            "test_fist_curl",
            "test_arms_overhead",
            "test_forearm_twist",
        ] {
            let names = g.animation_names();
            let Some(ai) = names.iter().position(|n| n == clip) else {
                continue;
            };
            let frames = clip_frames(&g, clip, &skel);
            let k = frames.len() - 1;
            let dur = g.duration(ai).unwrap_or(0.0);
            let baked = c.clip_weights(&g, ai, dur);
            let mut ruled = vec![0f32; c.names.len()];
            c.apply_rules(&skel, &frames[k], &mut ruled);
            eprintln!(
                " {clip}: baked [{}]\n {:>w$}  rules [{}]",
                show(&baked),
                "",
                show(&ruled),
                w = clip.len()
            );
        }
    }
}

/// grip_fist: local rotation per hand joint, and the mean distance between
/// A's and B's posed vertices grouped by A's dominant joint (where B's
/// fist differs from hlab's).
#[test]
#[ignore]
fn w6_grip_diff() {
    let r = root();
    let f = std::env::var("W6_BODY").unwrap_or_else(|_| "hero-man/game/body.glb".into());
    let Some(b) = load(&r.join(&f), &r) else {
        return;
    };
    let wb = auto_weights_with(&TriMeshRef::new(&b.pos, &b.idx), &b.skel, &opts())
        .unwrap()
        .weights;
    let pose = b
        .clips
        .as_ref()
        .map(|g| clip_frames(g, "grip_fist", &b.skel))
        .unwrap()
        .pop()
        .unwrap();
    let key = |j: usize| base_name(&b.skel, j).to_string();
    for j in 0..b.skel.len() {
        let n = key(j);
        if !n.starts_with("LeftHand") {
            continue;
        }
        let p = b.skel.bones[j].parent.unwrap() as usize;
        let lr = mat4_mul(&meshforge::math::mat4_inverse(&pose[p]).unwrap(), &pose[j]);
        let lb = mat4_mul(
            &meshforge::math::mat4_inverse(&b.skel.bones[p].bind).unwrap(),
            &b.skel.bones[j].bind,
        );
        let c = |m: &Mat4, k: usize| normalize([m[4 * k], m[4 * k + 1], m[4 * k + 2]]);
        let tr = dot(c(&lr, 0), c(&lb, 0)) + dot(c(&lr, 1), c(&lb, 1)) + dot(c(&lr, 2), c(&lb, 2));
        eprint!(
            "{n}:{:.0}° ",
            ((tr - 1.0) * 0.5).clamp(-1.0, 1.0).acos().to_degrees()
        );
    }
    eprintln!();
    let qa = skin_lbs(&b.pos, &b.wa, &b.skel, &pose);
    let qb = skin_lbs(&b.pos, &wb, &b.skel, &pose);
    let mut m: std::collections::BTreeMap<String, (f32, f32, usize)> = Default::default();
    for v in 0..b.pos.len() {
        let w = &b.wa[v];
        let top = (0..4).max_by(|&x, &y| w.1[x].total_cmp(&w.1[y])).unwrap();
        let n = key(w.0[top] as usize);
        if !n.starts_with("LeftHand") {
            continue;
        }
        let d = 1e3 * length(sub(qa[v], qb[v]));
        let e = m.entry(n).or_default();
        e.0 += d;
        e.1 = e.1.max(d);
        e.2 += 1;
    }
    for (n, (s, mx, c)) in m {
        eprintln!(
            "  {n:<22} n {c:>4} mean {:>5.1} mm max {:>5.1} mm",
            s / c as f32,
            mx
        );
    }
    let sh = |j: u16| key(j as usize).replace("LeftHand", "").replace("Left", "L");
    let row = |w: &Influences4| {
        (0..4)
            .filter(|&k| w.1[k] > 0.004)
            .map(|k| format!("{}:{:.2}", sh(w.0[k]), w.1[k]))
            .collect::<Vec<_>>()
            .join(" ")
    };
    let hand = find(&b.skel, "LeftHand").unwrap();
    let mut worst: Vec<(f32, usize)> = (0..b.pos.len())
        .filter(|&v| (0..4).any(|k| b.wa[v].0[k] as usize == hand && b.wa[v].1[k] > 0.5))
        .map(|v| (length(sub(qa[v], qb[v])), v))
        .collect();
    worst.sort_by(|x, y| y.0.total_cmp(&x.0));
    let (t1, i1) = (
        jpos(&b.skel, find(&b.skel, "LeftHandThumb1").unwrap()),
        jpos(&b.skel, find(&b.skel, "LeftHandIndex1").unwrap()),
    );
    for &(d, v) in worst.iter().take(12) {
        eprintln!(
            "  {:.1}mm v{v} to Thumb1 {:.0}mm to Index1 {:.0}mm | A[{}] | B[{}]",
            1e3 * d,
            1e3 * length(sub(b.pos[v], t1)),
            1e3 * length(sub(b.pos[v], i1)),
            row(&b.wa[v]),
            row(&wb[v])
        );
    }
}

/// Sleeve weights near the left wrist on the fused base layer: hand,
/// twist and forearm shares by position along the forearm, A vs B.
#[test]
#[ignore]
fn w6_cuff_rows() {
    let r = root();
    let f = std::env::var("W6_BODY").unwrap_or_else(|_| "hero-woman/game/body.glb".into());
    let Some(b) = load(&r.join(&f), &r) else {
        return;
    };
    let wb = auto_weights_with(&TriMeshRef::new(&b.pos, &b.idx), &b.skel, &opts())
        .unwrap()
        .weights;
    let (fa, h) = (
        find(&b.skel, "LeftForeArm").unwrap(),
        find(&b.skel, "LeftHand").unwrap(),
    );
    let (e0, h0) = (jpos(&b.skel, fa), jpos(&b.skel, h));
    let name = |j: u16| base_name(&b.skel, j as usize).to_string();
    let mut bins: std::collections::BTreeMap<i32, [[f32; 4]; 2]> = Default::default();
    for &v in &b.base_verts {
        let (t, d2) = seg_closest(e0, h0, b.pos[v]);
        if d2.sqrt() > 0.08 || t <= 0.0 {
            continue;
        }
        let (_, raw) = (
            0,
            meshforge::math::dot(sub(b.pos[v], e0), normalize(sub(h0, e0))) / length(sub(h0, e0)),
        );
        if !(0.3..=1.3).contains(&raw) {
            continue;
        }
        let bin = (raw * 10.0).floor() as i32;
        let e = bins.entry(bin).or_default();
        for (c, w) in [(0, &b.wa[v]), (1, &wb[v])] {
            for k in 0..4 {
                let n = name(w.0[k]);
                let slot = if n == "LeftHand" || n.starts_with("LeftHand") {
                    0
                } else if n.contains("ForeArmTwist") {
                    1
                } else if n == "LeftForeArm" {
                    2
                } else {
                    3
                };
                e[c][slot] += w.1[k];
            }
        }
        let _ = t;
    }
    for (bin, e) in bins {
        let norm = |x: [f32; 4]| {
            let s: f32 = x.iter().sum();
            x.map(|y| y / s.max(1e-6))
        };
        let (a, bb) = (norm(e[0]), norm(e[1]));
        eprintln!(
            "  t {:.1}: A hand {:.2} twist {:.2} fore {:.2} | B hand {:.2} twist {:.2} fore {:.2}",
            bin as f32 / 10.0,
            a[0],
            a[1],
            a[2],
            bb[0],
            bb[1],
            bb[2]
        );
    }
    let twists: Vec<String> = b
        .skel
        .bones
        .iter()
        .map(|x| x.name.clone())
        .filter(|n| n.contains("LeftForeArmTwist"))
        .collect();
    eprintln!("twist joints: {twists:?}");
}

/// Which arm skin shows through the fused sleeve in the twist clip (worst
/// frame), with the skin's and the nearest cloth vertex's weights.
#[test]
#[ignore]
fn w6_skin_through_rows() {
    let r = root();
    let f = std::env::var("W6_BODY").unwrap_or_else(|_| "hero-woman/phone/body.glb".into());
    let Some(b) = load(&r.join(&f), &r) else {
        return;
    };
    let wb = auto_weights_with(&TriMeshRef::new(&b.pos, &b.idx), &b.skel, &opts())
        .unwrap()
        .weights;
    let frames = b
        .clips
        .as_ref()
        .map(|g| clip_frames(g, "test_forearm_twist", &b.skel))
        .unwrap();
    let wpos: Vec<Point3> = b.rep.iter().map(|&i| b.pos[i]).collect();
    let idx: Vec<u32> = b.base_tris.iter().flatten().copied().collect();
    let name = |j: u16| {
        base_name(&b.skel, j as usize)
            .replace("Left", "L.")
            .replace("Right", "R.")
    };
    let row = |w: &Influences4| {
        (0..4)
            .filter(|&k| w.1[k] > 0.004)
            .map(|k| format!("{}:{:.2}", name(w.0[k]), w.1[k]))
            .collect::<Vec<_>>()
            .join(" ")
    };
    let rest_bvh = Bvh::from_indices(&b.pos, &idx);
    let segs = segments(&b.skel);
    let owner = nearest_owner(&wpos, &segs);
    for (col, w) in [("A", &b.wa), ("B", &wb)] {
        let ww: Vec<Influences4> = b.rep.iter().map(|&i| w[i]).collect();
        let mut best: (usize, usize, Vec<String>) = (0, 0, Vec::new());
        for (k, pose) in frames.iter().enumerate() {
            let q = skin_lbs(&b.pos, w, &b.skel, pose);
            let ws = skin_lbs(&wpos, &ww, &b.skel, pose);
            let bvh = Bvh::from_indices(&q, &idx);
            let mut lines = Vec::new();
            for v in 0..wpos.len() {
                let o = owner[v];
                let n = if o == usize::MAX {
                    ""
                } else {
                    base_name(&b.skel, o)
                };
                if !(n.ends_with("Arm") || n.contains("ForeArm")) {
                    continue;
                }
                let Some(h0) = rest_bvh.closest_point(wpos[v], 0.02 * 0.02) else {
                    continue;
                };
                let t0 = &idx[3 * h0.tri as usize..3 * h0.tri as usize + 3];
                let n0 = normalize(cross(
                    sub(b.pos[t0[1] as usize], b.pos[t0[0] as usize]),
                    sub(b.pos[t0[2] as usize], b.pos[t0[0] as usize]),
                ));
                let o0 = dot(sub(wpos[v], h0.point), n0);
                let Some(h1) = bvh.closest_point(ws[v], 0.02 * 0.02) else {
                    continue;
                };
                let t1 = &idx[3 * h1.tri as usize..3 * h1.tri as usize + 3];
                let n1 = normalize(cross(
                    sub(q[t1[1] as usize], q[t1[0] as usize]),
                    sub(q[t1[2] as usize], q[t1[0] as usize]),
                ));
                let o1 = dot(sub(ws[v], h1.point), n1);
                // Cloth outward = the side most arm skin is not on: inner skin has o < 0.
                if o0 < 0.0 && o1 > 0.0 {
                    let cv = t0
                        .iter()
                        .zip(h0.bary)
                        .max_by(|a, c| a.1.total_cmp(&c.1))
                        .unwrap()
                        .0;
                    lines.push(format!(
                        "  {n:<14} rest gap {:.1}mm posed {:+.1}mm | skin[{}] | cloth[{}]",
                        -1e3 * o0,
                        1e3 * o1,
                        row(&ww[v]),
                        row(&w[*cv as usize])
                    ));
                }
            }
            if lines.len() > best.1 {
                best = (k, lines.len(), lines);
            }
        }
        eprintln!(
            "{f} {col}: worst frame {} with {} skin vertices through",
            best.0, best.1
        );
        for l in best.2 {
            eprintln!("{l}");
        }
    }
}

/// Every non-body shell: size, role, owner bone at its centroid, and how far
/// its weights are from the nearest body-skin vertex (L1 over influences),
/// for A (hlab) and B (ours).
#[test]
#[ignore]
fn w6_shells() {
    let r = root();
    let f = std::env::var("W6_BODY").unwrap_or_else(|_| "hero-man/game/body.glb".into());
    let Some(b) = load(&r.join(&f), &r) else {
        return;
    };
    let idx: Vec<u32> = {
        let (_, t, _, _) = load_body(&std::fs::read(r.join(&f)).unwrap());
        t.iter().flatten().copied().collect()
    };
    let out = auto_weights_with(&TriMeshRef::new(&b.pos, &idx), &b.skel, &opts()).unwrap();
    let wb = out.weights;
    let wd = weld(&TriMeshRef::new(&b.pos, &idx), 1e-5);
    let sh = Shells::new(&wd.positions, &wd.tris);
    let big = sh.largest().unwrap();
    let skin_v: Vec<usize> = (0..wd.positions.len())
        .filter(|&v| sh.vert_shell[v] as usize == big)
        .collect();
    let skin_p: Vec<Point3> = skin_v.iter().map(|&v| wd.positions[v]).collect();
    let segs = segments(&b.skel);
    let l1 = |a: &Influences4, c: &Influences4| {
        let mut m: HashMap<u16, f32> = HashMap::new();
        for k in 0..4 {
            *m.entry(a.0[k]).or_default() += a.1[k];
            *m.entry(c.0[k]).or_default() -= c.1[k];
        }
        m.values().map(|x| x.abs()).sum::<f32>()
    };
    let rep = |v: usize| wd.vert_map.iter().position(|&m| m as usize == v).unwrap();
    for s in 0..sh.count() {
        if s == big {
            continue;
        }
        let vs: Vec<usize> = (0..wd.positions.len())
            .filter(|&v| sh.vert_shell[v] as usize == s)
            .collect();
        let mut c = [0.0f32; 3];
        for &v in &vs {
            c = meshforge::math::add(c, wd.positions[v]);
        }
        c = meshforge::math::scale(c, 1.0 / vs.len() as f32);
        let o = nearest_owner(&[c], &segs)[0];
        let (mut da, mut db, mut dist) = (0.0f32, 0.0f32, 0.0f32);
        for &v in &vs {
            let p = wd.positions[v];
            let (k, d2) = skin_p
                .iter()
                .enumerate()
                .map(|(k, q)| (k, dot(sub(p, *q), sub(p, *q))))
                .min_by(|a, c| a.1.total_cmp(&c.1))
                .unwrap();
            let (iv, is) = (rep(v), rep(skin_v[k]));
            da = da.max(l1(&b.wa[iv], &b.wa[is]));
            db = db.max(l1(&wb[iv], &wb[is]));
            dist = dist.max(d2.sqrt());
        }
        let rr = &out.report.shells[s];
        eprintln!(
            "shell {s:>3} {:>5}v {:?}/{:?} at {:<22} max gap to skin {:5.1}mm | max L1 vs nearest skin A {:.2} B {:.2}",
            vs.len(), rr.role, rr.method, if o == usize::MAX { "?" } else { base_name(&b.skel, o) }, 1e3 * dist, da, db
        );
    }
}

/// Spikes: hand skin vertices whose umbrella vector (vertex minus one-ring
/// mean) changes most between rest and the worst test_fist_curl frame,
/// relative to the local edge length. Prints location and weights vs ring.
#[test]
#[ignore]
fn w6_spikes() {
    let r = root();
    let f = std::env::var("W6_BODY").unwrap_or_else(|_| "hero-man/game/body.glb".into());
    let clip = std::env::var("W6_CLIP").unwrap_or_else(|_| "test_fist_curl".into());
    let Some(b) = load(&r.join(&f), &r) else {
        return;
    };
    let wb = auto_weights_with(&TriMeshRef::new(&b.pos, &b.idx), &b.skel, &opts())
        .unwrap()
        .weights;
    let frames = b
        .clips
        .as_ref()
        .map(|g| clip_frames(g, &clip, &b.skel))
        .unwrap();
    let wpos: Vec<Point3> = b.rep.iter().map(|&i| b.pos[i]).collect();
    let n = wpos.len();
    let mut ring: Vec<HashSet<u32>> = vec![HashSet::new(); n];
    for t in &b.skin {
        for k in 0..3 {
            ring[t[k] as usize].insert(t[(k + 1) % 3]);
            ring[t[k] as usize].insert(t[(k + 2) % 3]);
        }
    }
    let segs = segments(&b.skel);
    let owner = nearest_owner(&wpos, &segs);
    let name = |j: u16| {
        base_name(&b.skel, j as usize)
            .replace("Left", "L.")
            .replace("Right", "R.")
    };
    let row = |w: &Influences4| {
        (0..4)
            .filter(|&k| w.1[k] > 0.004)
            .map(|k| format!("{}:{:.2}", name(w.0[k]), w.1[k]))
            .collect::<Vec<_>>()
            .join(" ")
    };
    let umb = |p: &[Point3], v: usize| {
        let mut c = [0.0f32; 3];
        for &u in &ring[v] {
            c = meshforge::math::add(c, p[u as usize]);
        }
        let c = meshforge::math::scale(c, 1.0 / ring[v].len().max(1) as f32);
        sub(p[v], c)
    };
    let elen = |v: usize| {
        ring[v]
            .iter()
            .map(|&u| length(sub(wpos[v], wpos[u as usize])))
            .sum::<f32>()
            / ring[v].len().max(1) as f32
    };
    for (col, w) in [("A", &b.wa), ("B", &wb)] {
        let ww: Vec<Influences4> = b.rep.iter().map(|&i| w[i]).collect();
        let mut best: Vec<(f32, usize, usize)> = Vec::new();
        for (k, pose) in frames.iter().enumerate() {
            let q = skin_lbs(&wpos, &ww, &b.skel, pose);
            for v in 0..n {
                let o = owner[v];
                if o == usize::MAX || ring[v].is_empty() {
                    continue;
                }
                let nm = base_name(&b.skel, o);
                if !nm.starts_with("Left") || !(nm.contains("Hand")) {
                    continue;
                }
                // How far v lands from where its neighbours' blends put it.
                let mut m = [0.0f32; 3];
                for &u in &ring[v] {
                    let pu = skin_lbs(&[wpos[v]], &[ww[u as usize]], &b.skel, pose)[0];
                    m = meshforge::math::add(m, pu);
                }
                let m = meshforge::math::scale(m, 1.0 / ring[v].len() as f32);
                let _ = umb;
                let s = length(sub(q[v], m)) / elen(v).max(1e-6);
                best.push((s, v, k));
            }
        }
        best.sort_by(|a, c| c.0.total_cmp(&a.0));
        let mut seen = HashSet::new();
        let mut cnt = [0usize; 3];
        for &(s, v, _) in &best {
            if seen.insert(v) {
                if s > 0.5 {
                    cnt[0] += 1
                }
                if s > 1.0 {
                    cnt[1] += 1
                }
                if s > 2.0 {
                    cnt[2] += 1
                }
            }
        }
        eprintln!("{f} {col} {clip}: spike vertices (off neighbours' blend / edge) >0.5: {} >1: {} >2: {}", cnt[0], cnt[1], cnt[2]);
        let mut shown = HashSet::new();
        for &(s, v, k) in best.iter().take(400) {
            if shown.len() >= 10 || !shown.insert(v) {
                continue;
            }
            let ring_rows: Vec<String> = ring[v]
                .iter()
                .take(3)
                .map(|&u| row(&ww[u as usize]))
                .collect();
            eprintln!(
                "  v{v} f{k} {:.2} at {} edge {:.1}mm | {} | ring: {}",
                s,
                base_name(&b.skel, owner[v]),
                1e3 * elen(v),
                row(&ww[v]),
                ring_rows.join(" ; ")
            );
        }
    }
}

/// Left-hand skin vertices that end up inside the posed hand (winding
/// number of a point 0.5 mm / 2 mm out along the vertex normal > 0.5),
/// split by where they sit: distal phalanx (3/4), middle (2), proximal (1),
/// hand. Worst frame of the clip.
#[test]
#[ignore]
fn w6_inside() {
    let r = root();
    let clip = std::env::var("W6_CLIP").unwrap_or_else(|_| "test_fist_curl".into());
    for f in [
        "hero-man/game/body.glb",
        "hero-man/phone/body.glb",
        "hero-woman/game/body.glb",
        "hero-woman/phone/body.glb",
    ]
    .map(|x| r.join(x))
    {
        let Some(b) = load(&f, &r) else { continue };
        let wb = auto_weights_with(&TriMeshRef::new(&b.pos, &b.idx), &b.skel, &opts())
            .unwrap()
            .weights;
        let Some(frames) = b.clips.as_ref().map(|g| clip_frames(g, &clip, &b.skel)) else {
            continue;
        };
        let wpos: Vec<Point3> = b.rep.iter().map(|&i| b.pos[i]).collect();
        let segs = segments(&b.skel);
        let owner = nearest_owner(&wpos, &segs);
        let is_lhand = |j: usize| j != usize::MAX && base_name(&b.skel, j).starts_with("LeftHand");
        let htris: Vec<[u32; 3]> = b
            .skin
            .iter()
            .filter(|t| t.iter().any(|&v| is_lhand(owner[v as usize])))
            .copied()
            .collect();
        let hv: Vec<usize> = (0..wpos.len()).filter(|&v| is_lhand(owner[v])).collect();
        let idx: Vec<u32> = htris.iter().flatten().copied().collect();
        let cls = |v: usize| {
            let n = base_name(&b.skel, owner[v]);
            if n.ends_with('3') || n.ends_with('4') {
                0
            } else if n.ends_with('2') {
                1
            } else if n.ends_with('1') {
                2
            } else {
                3
            }
        };
        for (col, w) in [("A", &b.wa), ("B", &wb)] {
            let ww: Vec<Influences4> = b.rep.iter().map(|&i| w[i]).collect();
            let mut worst = ([0usize; 4], [0usize; 4], 0usize);
            for (k, pose) in frames.iter().enumerate() {
                let q = skin_lbs(&wpos, &ww, &b.skel, pose);
                let mut nrm = vec![[0.0f32; 3]; q.len()];
                for t in &htris {
                    let n = cross(
                        sub(q[t[1] as usize], q[t[0] as usize]),
                        sub(q[t[2] as usize], q[t[0] as usize]),
                    );
                    for &v in t {
                        nrm[v as usize] = meshforge::math::add(nrm[v as usize], n);
                    }
                }
                let (mut a, mut d) = ([0usize; 4], [0usize; 4]);
                for &v in &hv {
                    let n = normalize(nrm[v]);
                    let p1 = meshforge::math::add(q[v], meshforge::math::scale(n, 0.0005));
                    if xfer::winding(&q, &idx, p1).abs() > 0.5 {
                        a[cls(v)] += 1;
                        let p2 = meshforge::math::add(q[v], meshforge::math::scale(n, 0.002));
                        if xfer::winding(&q, &idx, p2).abs() > 0.5 {
                            d[cls(v)] += 1;
                        }
                    }
                }
                if a.iter().sum::<usize>() > worst.0.iter().sum::<usize>() {
                    worst = (a, d, k);
                }
            }
            eprintln!(
                "{:<18} {col} {clip}: inside (0.5mm) tip/mid/prox/hand {:?}  deep (2mm) {:?}  frame {}",
                b.label, worst.0, worst.1, worst.2
            );
        }
    }
}

/// Fingers through the palm: left finger vertices (phalanx 2..4, thumb 2..3)
/// that end up behind the posed palm surface (skin triangles owned by
/// LeftHand), within 15 mm of it. Count and max depth (mm).
fn through_palm(b: &Body, q: &[Point3], owner: &[usize]) -> (usize, f32) {
    let hand = find(&b.skel, "LeftHand").unwrap();
    let palm: Vec<u32> = b
        .skin
        .iter()
        .filter(|t| t.iter().all(|&v| owner[v as usize] == hand))
        .flatten()
        .copied()
        .collect();
    if palm.is_empty() {
        return (0, 0.0);
    }
    let bvh = Bvh::from_indices(q, &palm);
    let (mut n, mut d) = (0usize, 0.0f32);
    for v in 0..q.len() {
        let o = owner[v];
        if o == usize::MAX {
            continue;
        }
        let nm = base_name(&b.skel, o);
        if !nm.starts_with("LeftHand") || nm == "LeftHand" || nm.ends_with('1') {
            continue;
        }
        let Some(h) = bvh.closest_point(q[v], 0.015 * 0.015) else {
            continue;
        };
        let t = &palm[3 * h.tri as usize..3 * h.tri as usize + 3];
        let nn = normalize(cross(
            sub(q[t[1] as usize], q[t[0] as usize]),
            sub(q[t[2] as usize], q[t[0] as usize]),
        ));
        let s = dot(sub(q[v], h.point), nn);
        // Behind the palm, and the closest point is inside the triangle
        // (not grazing an edge from the side).
        if s < -0.0005 && h.bary.iter().all(|&x| x > 0.01) {
            n += 1;
            d = d.max(-s);
        }
    }
    (n, 1e3 * d)
}

#[test]
#[ignore]
fn w6_through_palm() {
    let r = root();
    for f in [
        "hero-man/game/body.glb",
        "hero-man/phone/body.glb",
        "hero-woman/game/body.glb",
        "hero-woman/phone/body.glb",
    ] {
        let Some(b) = load(&r.join(f), &r) else {
            continue;
        };
        let wb = auto_weights_with(&TriMeshRef::new(&b.pos, &b.idx), &b.skel, &opts())
            .unwrap()
            .weights;
        let wpos: Vec<Point3> = b.rep.iter().map(|&i| b.pos[i]).collect();
        let owner = nearest_owner(&wpos, &segments(&b.skel));
        let bytes = std::fs::read(r.join(f)).unwrap();
        let g = gltf_anim::Glb::parse(&bytes).unwrap();
        let corr = correctives::Correctives::load(&g, &b.pos);
        let mut line = format!("{:<16}", b.label);
        for clip in ["test_fist_curl", "grip_fist"] {
            let frames = b
                .clips
                .as_ref()
                .map(|g| clip_frames(g, clip, &b.skel))
                .unwrap_or_default();
            for (col, w, wc) in [
                ("A", &b.wa, false),
                ("B", &wb, false),
                ("A+c", &b.wa, true),
                ("B+c", &wb, true),
            ] {
                let ww: Vec<Influences4> = b.rep.iter().map(|&i| w[i]).collect();
                let rest = through_palm(&b, &wpos, &owner);
                let mut worst = (0usize, 0.0f32);
                for (k, pose) in frames.iter().enumerate() {
                    let src: Vec<Point3> = match (&corr, b.clips.as_ref()) {
                        (Some(c), Some(gc)) if wc => {
                            let m = c.morphed_at(gc, clip, k, &b.skel, pose, &b.pos);
                            b.rep.iter().map(|&i| m[i]).collect()
                        }
                        _ => wpos.clone(),
                    };
                    let q = skin_lbs(&src, &ww, &b.skel, pose);
                    let x = through_palm(&b, &q, &owner);
                    if x.0 > worst.0 {
                        worst = x;
                    }
                }
                let _ = rest;
                line += &format!(" | {} {col} {:>4} {:>5.1}", &clip[..6], worst.0, worst.1);
            }
        }
        eprintln!("{line}");
    }
}

/// The deepest finger vertices behind the palm in the last test_fist_curl
/// frame (B), with A's and B's weights and both posed positions' depth.
#[test]
#[ignore]
fn w6_through_rows() {
    let r = root();
    let f = std::env::var("W6_BODY").unwrap_or_else(|_| "hero-man/game/body.glb".into());
    let Some(b) = load(&r.join(&f), &r) else {
        return;
    };
    let wb = auto_weights_with(&TriMeshRef::new(&b.pos, &b.idx), &b.skel, &opts())
        .unwrap()
        .weights;
    let wpos: Vec<Point3> = b.rep.iter().map(|&i| b.pos[i]).collect();
    let owner = nearest_owner(&wpos, &segments(&b.skel));
    let pose = b
        .clips
        .as_ref()
        .map(|g| clip_frames(g, "test_fist_curl", &b.skel))
        .unwrap()
        .pop()
        .unwrap();
    let name = |j: u16| base_name(&b.skel, j as usize).replace("LeftHand", "");
    let row = |w: &Influences4| {
        (0..4)
            .filter(|&k| w.1[k] > 0.004)
            .map(|k| format!("{}:{:.2}", name(w.0[k]), w.1[k]))
            .collect::<Vec<_>>()
            .join(" ")
    };
    let hand = find(&b.skel, "LeftHand").unwrap();
    let palm: Vec<u32> = b
        .skin
        .iter()
        .filter(|t| t.iter().all(|&v| owner[v as usize] == hand))
        .flatten()
        .copied()
        .collect();
    let depth = |q: &[Point3], v: usize| -> f32 {
        let bvh = Bvh::from_indices(q, &palm);
        let Some(h) = bvh.closest_point(q[v], 0.02 * 0.02) else {
            return 0.0;
        };
        let t = &palm[3 * h.tri as usize..3 * h.tri as usize + 3];
        let nn = normalize(cross(
            sub(q[t[1] as usize], q[t[0] as usize]),
            sub(q[t[2] as usize], q[t[0] as usize]),
        ));
        -1e3 * dot(sub(q[v], h.point), nn)
    };
    let wa: Vec<Influences4> = b.rep.iter().map(|&i| b.wa[i]).collect();
    let wbb: Vec<Influences4> = b.rep.iter().map(|&i| wb[i]).collect();
    let qa = skin_lbs(&wpos, &wa, &b.skel, &pose);
    let qb = skin_lbs(&wpos, &wbb, &b.skel, &pose);
    let mut rows: Vec<(f32, usize)> = (0..wpos.len())
        .filter(|&v| {
            let o = owner[v];
            o != usize::MAX && base_name(&b.skel, o).starts_with("LeftHand") && o != hand
        })
        .map(|v| (depth(&qb, v), v))
        .collect();
    rows.sort_by(|a, c| c.0.total_cmp(&a.0));
    for &(d, v) in rows.iter().take(25) {
        eprintln!(
            "v{v:<5} {:<10} B depth {:5.1} A depth {:5.1} |AB| {:4.1}mm | A[{}] | B[{}]",
            name(owner[v] as u16),
            d,
            depth(&qa, v),
            1e3 * length(sub(qa[v], qb[v])),
            row(&wa[v]),
            row(&wbb[v])
        );
    }
}

/// Punch-through: left finger vertices (phalanx 2..4) whose segment from
/// their own posed bone axis crosses the posed hand skin (triangles owned by
/// LeftHand or a proximal phalanx) an odd number of times: the vertex shows
/// outside the hand on the far side, a chip. Count, max mm past the
/// crossing.
fn punch_through(
    b: &Body,
    q: &[Point3],
    owner: &[usize],
    wpos: &[Point3],
    pose: &[Mat4],
) -> (usize, f32) {
    let skinned = |j: usize, p: Point3| {
        let m = mat4_mul(&pose[j], &b.skel.inverse_bind(j).unwrap());
        mat4_transform_point(&m, p)
    };
    let segs = segments(&b.skel);
    let is_wall = |j: usize| {
        if j == usize::MAX {
            return false;
        }
        let n = base_name(&b.skel, j);
        n == "LeftHand" || (n.starts_with("LeftHand") && n.ends_with('1'))
    };
    let wall: Vec<[u32; 3]> = b
        .skin
        .iter()
        .filter(|t| t.iter().all(|&v| is_wall(owner[v as usize])))
        .copied()
        .collect();
    let (mut cnt, mut worst) = (0usize, 0.0f32);
    for v in 0..q.len() {
        let o = owner[v];
        if o == usize::MAX {
            continue;
        }
        let n = base_name(&b.skel, o);
        if !n.starts_with("LeftHand") || n == "LeftHand" || n.ends_with('1') {
            continue;
        }
        let Some(&(_, a, c)) = segs.iter().find(|s| s.0 == o) else {
            continue;
        };
        let (t, _) = seg_closest(a, c, wpos[v]);
        let axis = skinned(
            o,
            meshforge::math::add(a, meshforge::math::scale(sub(c, a), t)),
        );
        let dir = sub(q[v], axis);
        let len = length(dir);
        if len <= 1e-6 {
            continue;
        }
        let (mut hits, mut last) = (0usize, 0.0f32);
        for tri in &wall {
            let (p0, p1, p2) = (q[tri[0] as usize], q[tri[1] as usize], q[tri[2] as usize]);
            let (e1, e2) = (sub(p1, p0), sub(p2, p0));
            let h = cross(dir, e2);
            let det = dot(e1, h);
            if det.abs() < 1e-14 {
                continue;
            }
            let s = sub(axis, p0);
            let u = dot(s, h) / det;
            if !(0.0..=1.0).contains(&u) {
                continue;
            }
            let qq = cross(s, e1);
            let w = dot(dir, qq) / det;
            if w < 0.0 || u + w > 1.0 {
                continue;
            }
            let tt = dot(e2, qq) / det;
            if tt > 0.0 && tt < 1.0 {
                hits += 1;
                last = last.max(tt);
            }
        }
        if hits % 2 == 1 {
            cnt += 1;
            worst = worst.max((1.0 - last) * len);
        }
    }
    (cnt, 1e3 * worst)
}

#[test]
#[ignore]
fn w6_punch() {
    let r = root();
    for f in [
        "hero-man/game/body.glb",
        "hero-man/phone/body.glb",
        "hero-woman/game/body.glb",
        "hero-woman/phone/body.glb",
    ] {
        let Some(b) = load(&r.join(f), &r) else {
            continue;
        };
        let wb = auto_weights_with(&TriMeshRef::new(&b.pos, &b.idx), &b.skel, &opts())
            .unwrap()
            .weights;
        let wpos: Vec<Point3> = b.rep.iter().map(|&i| b.pos[i]).collect();
        let owner = nearest_owner(&wpos, &segments(&b.skel));
        let g = gltf_anim::Glb::parse(&std::fs::read(r.join(f)).unwrap()).unwrap();
        let corr = correctives::Correctives::load(&g, &b.pos);
        let mut line = format!("{:<16}", b.label);
        for clip in ["test_fist_curl", "grip_fist"] {
            let frames = b
                .clips
                .as_ref()
                .map(|g| clip_frames(g, clip, &b.skel))
                .unwrap_or_default();
            for (col, w, wc) in [
                ("A", &b.wa, false),
                ("B", &wb, false),
                ("A+c", &b.wa, true),
                ("B+c", &wb, true),
            ] {
                let ww: Vec<Influences4> = b.rep.iter().map(|&i| w[i]).collect();
                let mut worst = (0usize, 0.0f32);
                for (k, pose) in frames.iter().enumerate() {
                    let src: Vec<Point3> = match (&corr, b.clips.as_ref()) {
                        (Some(c), Some(gc)) if wc => {
                            let m = c.morphed_at(gc, clip, k, &b.skel, pose, &b.pos);
                            b.rep.iter().map(|&i| m[i]).collect()
                        }
                        _ => wpos.clone(),
                    };
                    let q = skin_lbs(&src, &ww, &b.skel, pose);
                    let x = punch_through(&b, &q, &owner, &wpos, pose);
                    if x.0 > worst.0 {
                        worst = x;
                    }
                }
                line += &format!(" | {} {col} {:>4} {:>5.1}", &clip[..6], worst.0, worst.1);
            }
        }
        eprintln!("{line}");
    }
}

/// Arms overhead with hlab's correctives: the vertices around the left
/// shoulder where B+c sits farthest outside A+c (radially from the posed
/// upper-arm axis), with the corrective delta size and both weight rows.
#[test]
#[ignore]
fn w6_shoulder_rows() {
    let r = root();
    let f = std::env::var("W6_BODY").unwrap_or_else(|_| "hero-man/game/body.glb".into());
    let Some(b) = load(&r.join(&f), &r) else {
        return;
    };
    let wb = auto_weights_with(&TriMeshRef::new(&b.pos, &b.idx), &b.skel, &opts())
        .unwrap()
        .weights;
    let g = gltf_anim::Glb::parse(&std::fs::read(r.join(&f)).unwrap()).unwrap();
    let c = correctives::Correctives::load(&g, &b.pos).unwrap();
    let gc = b.clips.as_ref().unwrap();
    let frames = clip_frames(gc, "test_arms_overhead", &b.skel);
    let k = frames.len() - 1;
    let pose = &frames[k];
    let src = c.morphed_at(gc, "test_arms_overhead", k, &b.skel, pose, &b.pos);
    let qa = skin_lbs(&src, &b.wa, &b.skel, pose);
    let qb = skin_lbs(&src, &wb, &b.skel, pose);
    let qa0 = skin_lbs(&b.pos, &b.wa, &b.skel, pose);
    let qb0 = skin_lbs(&b.pos, &wb, &b.skel, pose);
    let (a, fo) = (
        find(&b.skel, "LeftArm").unwrap(),
        find(&b.skel, "LeftForeArm").unwrap(),
    );
    let (p0, p1) = (ppos(pose, a), ppos(pose, fo));
    let (r0, r1) = (jpos(&b.skel, a), jpos(&b.skel, fo));
    let rad = |p: Point3| seg_closest(p0, p1, p).1.sqrt();
    let name = |j: u16| base_name(&b.skel, j as usize).replace("Left", "L.");
    let row = |w: &Influences4| {
        (0..4)
            .filter(|&k| w.1[k] > 0.004)
            .map(|k| format!("{}:{:.2}", name(w.0[k]), w.1[k]))
            .collect::<Vec<_>>()
            .join(" ")
    };
    let mut rows: Vec<(f32, usize)> = (0..b.pos.len())
        .filter(|&v| {
            let (t, d2) = seg_closest(r0, r1, b.pos[v]);
            t < 0.6 && d2.sqrt() < 0.12 && b.pos[v][0] > 0.0
        })
        .map(|v| (rad(qb[v]) - rad(qa[v]), v))
        .collect();
    rows.sort_by(|x, y| y.0.total_cmp(&x.0));
    let mut seen = HashSet::new();
    let (mut n5, mut n10) = (0, 0);
    for &(d, _) in &rows {
        if d > 0.005 {
            n5 += 1
        }
        if d > 0.010 {
            n10 += 1
        }
    }
    eprintln!(
        "{f}: B+c outside A+c by >5mm {n5}, >10mm {n10} (input vertices, seams counted twice)"
    );
    // Balloon (worst frame, both sides) and volume change (last frame).
    let wpos: Vec<Point3> = b.rep.iter().map(|&i| b.pos[i]).collect();
    let mut summary = String::new();
    // Fins: umbrella-vector change (rest -> last frame) over the mean ring
    // edge, on welded vertices within 0.2 m of either shoulder joint.
    let nw = wpos.len();
    let mut ring: Vec<HashSet<u32>> = vec![HashSet::new(); nw];
    for t in &b.skin {
        for k in 0..3 {
            ring[t[k] as usize].insert(t[(k + 1) % 3]);
            ring[t[(k + 1) % 3] as usize].insert(t[k]);
        }
    }
    let arms: Vec<Point3> = ["LeftArm", "RightArm"]
        .iter()
        .map(|n| jpos(&b.skel, find(&b.skel, n).unwrap()))
        .collect();
    let umb = |q: &[Point3], v: usize| {
        let r = &ring[v];
        let m = r.iter().fold([0.0f32; 3], |a, &u| add(a, q[u as usize]));
        sub(q[v], scale(m, 1.0 / r.len() as f32))
    };
    let fins = |q: &[Point3]| {
        let (mut mx, mut cnt) = (0.0f32, 0);
        for v in 0..nw {
            if ring[v].len() < 3 || !arms.iter().any(|&a| length(sub(wpos[v], a)) < 0.2) {
                continue;
            }
            let e = ring[v]
                .iter()
                .map(|&u| length(sub(wpos[u as usize], wpos[v])))
                .sum::<f32>()
                / ring[v].len() as f32;
            let x = length(sub(umb(q, v), umb(&wpos, v))) / e.max(1e-6);
            mx = mx.max(x);
            cnt += (x > 0.5) as usize;
        }
        (mx, cnt)
    };
    for (col, w, wc) in [
        ("A", &b.wa, false),
        ("B", &wb, false),
        ("A+c", &b.wa, true),
        ("B+c", &wb, true),
    ] {
        let mut bal = 0.0f32;
        let mut dv = 0.0f64;
        let mut fin = (0.0f32, 0usize);
        for (k, p) in frames.iter().enumerate() {
            let sp = if wc {
                c.morphed_at(gc, "test_arms_overhead", k, &b.skel, p, &b.pos)
            } else {
                b.pos.clone()
            };
            for side in ["Left", "Right"] {
                bal = bal.max(
                    common::humanoid::shoulder_balloon_src(&b.pos, &sp, w, &b.skel, side, p).0,
                );
            }
            if k == frames.len() - 1 {
                let ww: Vec<Influences4> = b.rep.iter().map(|&i| w[i]).collect();
                let spw: Vec<Point3> = b.rep.iter().map(|&i| sp[i]).collect();
                dv = 100.0
                    * common::humanoid::volume_change_src(&wpos, &spw, &b.skin, &ww, &b.skel, p);
                fin = fins(&skin_lbs(&spw, &ww, &b.skel, p));
            }
        }
        summary += &format!(
            " | {col} bal {:5.1}mm dV {:+5.2}% fin {:.2}/{}",
            1e3 * bal,
            dv,
            fin.0,
            fin.1
        );
    }
    eprintln!("SHOULDER {f}{summary}");
    if std::env::var("W6_FINS").is_ok() {
        // Worst fin vertices with B+c vs A+c, last frame.
        let ww = |w: &[Influences4]| b.rep.iter().map(|&i| w[i]).collect::<Vec<_>>();
        let spw: Vec<Point3> = b.rep.iter().map(|&i| src[i]).collect();
        let (wwa, wwb) = (ww(&b.wa), ww(&wb));
        let (qa, qb) = (
            skin_lbs(&spw, &wwa, &b.skel, pose),
            skin_lbs(&spw, &wwb, &b.skel, pose),
        );
        let mut v_f: Vec<(f32, f32, usize)> = (0..nw)
            .filter(|&v| ring[v].len() >= 3 && arms.iter().any(|&a| length(sub(wpos[v], a)) < 0.2))
            .map(|v| {
                let e = ring[v]
                    .iter()
                    .map(|&u| length(sub(wpos[u as usize], wpos[v])))
                    .sum::<f32>()
                    / ring[v].len() as f32;
                (
                    length(sub(umb(&qb, v), umb(&wpos, v))) / e,
                    length(sub(umb(&qa, v), umb(&wpos, v))) / e,
                    v,
                )
            })
            .collect();
        v_f.sort_by(|x, y| y.0.total_cmp(&x.0));
        for &(fb, fa, v) in v_f.iter().take(8) {
            let (t, d2) = seg_closest(r0, r1, wpos[v]);
            eprintln!(
                "fin w{v} B {fb:.2} A {fa:.2} pos {:+.3} {:+.3} {:+.3} t {t:.2} r {:.0}mm delta {:.1}mm | A[{}] | B[{}]",
                wpos[v][0], wpos[v][1], wpos[v][2], 1e3 * d2.sqrt(), 1e3 * length(sub(spw[v], wpos[v])), row(&wwa[v]), row(&wwb[v])
            );
            for &u in ring[v].iter().take(6) {
                eprintln!(
                    "      ring w{u} delta {:.1}mm B[{}]",
                    1e3 * length(sub(spw[u as usize], wpos[u as usize])),
                    row(&wwb[u as usize])
                );
            }
        }
    }
    for &(d, v) in rows.iter().take(40) {
        if !seen.insert((b.pos[v][0] * 1e4) as i32 * 7 + (b.pos[v][1] * 1e4) as i32) {
            continue;
        }
        let delta = length(sub(src[v], b.pos[v]));
        eprintln!(
            "v{v:<5} +{:4.1}mm (plain B-A {:+4.1}) delta {:4.1}mm t {:.2} | A[{}] | B[{}]",
            1e3 * d,
            1e3 * (rad(qb0[v]) - rad(qa0[v])),
            1e3 * delta,
            seg_closest(r0, r1, b.pos[v]).0,
            row(&b.wa[v]),
            row(&wb[v])
        );
    }
}

/// Upper-arm weight (Arm + ArmTwist) around the left shoulder joint, bucketed
/// by signed position along the arm (mm from the joint) and by side
/// (top: above the arm axis; bottom: armpit), for A and B.
#[test]
#[ignore]
fn w6_arm_falloff() {
    let r = root();
    let f = std::env::var("W6_BODY").unwrap_or_else(|_| "hero-man/game/body.glb".into());
    let Some(b) = load(&r.join(&f), &r) else {
        return;
    };
    let wb = auto_weights_with(&TriMeshRef::new(&b.pos, &b.idx), &b.skel, &opts())
        .unwrap()
        .weights;
    let (a, fo) = (
        find(&b.skel, "LeftArm").unwrap(),
        find(&b.skel, "LeftForeArm").unwrap(),
    );
    let tw = find(&b.skel, "LeftArmTwist");
    let (r0, r1) = (jpos(&b.skel, a), jpos(&b.skel, fo));
    let d = normalize(sub(r1, r0));
    let arm_w = |w: &Influences4| {
        (0..4)
            .filter(|&k| w.0[k] as usize == a || Some(w.0[k] as usize) == tw)
            .map(|k| w.1[k])
            .sum::<f32>()
    };
    let mut buckets: std::collections::BTreeMap<(i32, bool), (f32, f32, usize)> =
        Default::default();
    for v in 0..b.pos.len() {
        let rel = sub(b.pos[v], r0);
        let s = dot(rel, d);
        let radial = sub(rel, meshforge::math::scale(d, s));
        if length(radial) > 0.09 || !(-0.08..0.08).contains(&s) {
            continue;
        }
        let top = radial[1] > 0.0;
        let e = buckets
            .entry(((s * 100.0).floor() as i32, top))
            .or_default();
        e.0 += arm_w(&b.wa[v]);
        e.1 += arm_w(&wb[v]);
        e.2 += 1;
    }
    eprintln!("{f}: arm weight by position along the arm (cm from the joint)");
    for ((cm, top), (sa, sb, n)) in buckets {
        eprintln!(
            "  {:>3} cm {:<6} n {:>4}  A {:.2}  B {:.2}",
            cm,
            if top { "top" } else { "bottom" },
            n,
            sa / n as f32,
            sb / n as f32
        );
    }
}

/// hlab's (A) and our (B) shoulder falloff: mean weight of clavicle (C),
/// upper arm (U), arm twist (T), the clavicle's parent (P), the neck (N) and
/// the rest (O), by position along the upper arm (s in upper-arm lengths
/// from the shoulder joint) and side around the arm axis (top/front/back/
/// bottom; glTF +Y up, +Z front), within 0.45 arm lengths of the axis.
#[test]
#[ignore]
fn w6_shoulder_profile() {
    let r = root();
    let f = std::env::var("W6_BODY").unwrap_or_else(|_| "hero-man/game/body.glb".into());
    let Some(b) = load(&r.join(&f), &r) else {
        return;
    };
    let wb = auto_weights_with(&TriMeshRef::new(&b.pos, &b.idx), &b.skel, &opts())
        .unwrap()
        .weights;
    let j = |n: &str| find(&b.skel, n).unwrap();
    let (c, u, t, p, n, e) = (
        j("LeftShoulder"),
        j("LeftArm"),
        j("LeftArmTwist"),
        j("Spine2"),
        j("Neck"),
        j("LeftForeArm"),
    );
    let (a0, a1) = (jpos(&b.skel, u), jpos(&b.skel, e));
    let l = length(sub(a1, a0));
    let d = normalize(sub(a1, a0));
    let groups = |w: &Influences4| {
        let mut g = [0.0f32; 6];
        for k in 0..4 {
            let x = w.0[k] as usize;
            let i = if x == c {
                0
            } else if x == u {
                1
            } else if x == t {
                2
            } else if x == p {
                3
            } else if x == n {
                4
            } else {
                5
            };
            g[i] += w.1[k];
        }
        g
    };
    let mut acc: std::collections::BTreeMap<(i32, usize), ([f32; 6], [f32; 6], usize)> =
        Default::default();
    for v in 0..b.pos.len() {
        if b.pos[v][0] <= 0.02 {
            continue; // left side only (character's left = +X)
        }
        let rel = sub(b.pos[v], a0);
        let s = dot(rel, d) / l;
        let rv = sub(rel, meshforge::math::scale(d, s * l));
        if length(rv) > 0.45 * l || !(-0.7..0.6).contains(&s) {
            continue;
        }
        let side = if rv[1].abs() >= rv[2].abs() {
            if rv[1] > 0.0 {
                0
            } else {
                3
            }
        } else if rv[2] > 0.0 {
            1
        } else {
            2
        };
        let e = acc
            .entry(((s * 10.0).floor() as i32, side))
            .or_insert(([0.0; 6], [0.0; 6], 0));
        let (ga, gb) = (groups(&b.wa[v]), groups(&wb[v]));
        for k in 0..6 {
            e.0[k] += ga[k];
            e.1[k] += gb[k];
        }
        e.2 += 1;
    }
    eprintln!("{f}: L = {:.0} mm. Columns C U T P N O (clavicle, arm, arm twist, spine parent, neck, other)", 1e3 * l);
    let names = ["top", "front", "back", "bottom"];
    for ((s, side), (ga, gb, cnt)) in acc {
        let fm = |g: [f32; 6]| {
            g.iter()
                .map(|x| format!("{:.2}", x / cnt as f32))
                .collect::<Vec<_>>()
                .join(" ")
        };
        eprintln!(
            "  s {:+.1} {:<6} n {:>3} | A {} | B {}",
            s as f32 / 10.0,
            names[side],
            cnt,
            fm(ga),
            fm(gb)
        );
    }
}

/// The balloon metric's own vertices (left upper arm, t < 0.5, within 1.5
/// median radii of the axis): top radial excess for B+c at the last
/// arms-overhead frame, with A+c's at the same vertex and both rows.
#[test]
#[ignore]
fn w6_balloon_rows() {
    let r = root();
    let f = std::env::var("W6_BODY").unwrap_or_else(|_| "hero-man/game/body.glb".into());
    let Some(b) = load(&r.join(&f), &r) else {
        return;
    };
    let wb = auto_weights_with(&TriMeshRef::new(&b.pos, &b.idx), &b.skel, &opts())
        .unwrap()
        .weights;
    let g = gltf_anim::Glb::parse(&std::fs::read(r.join(&f)).unwrap()).unwrap();
    let c = correctives::Correctives::load(&g, &b.pos).unwrap();
    let gc = b.clips.as_ref().unwrap();
    let frames = clip_frames(gc, "test_arms_overhead", &b.skel);
    let (a, fo) = (
        find(&b.skel, "LeftArm").unwrap(),
        find(&b.skel, "LeftForeArm").unwrap(),
    );
    let (a0, a1) = (jpos(&b.skel, a), jpos(&b.skel, fo));
    let mid = meshforge::math::add(a0, meshforge::math::scale(sub(a1, a0), 0.5));
    let mut near: Vec<f32> = b
        .pos
        .iter()
        .filter(|p| length(sub(**p, mid)) < 0.25 * length(sub(a1, a0)))
        .map(|p| seg_closest(a0, a1, *p).1.sqrt())
        .collect();
    near.sort_by(f32::total_cmp);
    let rr = near[near.len() / 2];
    let name = |j: u16| base_name(&b.skel, j as usize).replace("Left", "L.");
    let row = |w: &Influences4| {
        (0..4)
            .filter(|&k| w.1[k] > 0.004)
            .map(|k| format!("{}:{:.2}", name(w.0[k]), w.1[k]))
            .collect::<Vec<_>>()
            .join(" ")
    };
    let mut best: Vec<(f32, f32, usize, usize, f32)> = Vec::new();
    for (k, pose) in frames.iter().enumerate() {
        let src = c.morphed_at(gc, "test_arms_overhead", k, &b.skel, pose, &b.pos);
        let qa = skin_lbs(&src, &b.wa, &b.skel, pose);
        let qb = skin_lbs(&src, &wb, &b.skel, pose);
        let (p0, p1) = (ppos(pose, a), ppos(pose, fo));
        for v in 0..b.pos.len() {
            let (t, d2) = seg_closest(a0, a1, b.pos[v]);
            if !(t < 0.5 && d2.sqrt() < 1.5 * rr) {
                continue;
            }
            let r0 = d2.sqrt();
            let ea = seg_closest(p0, p1, qa[v]).1.sqrt() - r0;
            let eb = seg_closest(p0, p1, qb[v]).1.sqrt() - r0;
            best.push((eb, ea, v, k, t));
        }
    }
    best.sort_by(|x, y| y.0.total_cmp(&x.0));
    let mut seen = HashSet::new();
    let mut n = 0;
    for &(eb, ea, v, k, t) in &best {
        if n >= 12 || !seen.insert(v) {
            continue;
        }
        n += 1;
        let delta = length(sub(
            c.morphed_at(gc, "test_arms_overhead", k, &b.skel, &frames[k], &b.pos)[v],
            b.pos[v],
        ));
        eprintln!(
            "v{v:<5} f{k} t {t:.2} B+c {:5.1}mm A+c {:5.1}mm delta {:4.1}mm | A[{}] | B[{}]",
            1e3 * eb,
            1e3 * ea,
            1e3 * delta,
            row(&b.wa[v]),
            row(&wb[v])
        );
    }
}

/// How far each joint's skinning transform moves a point 10 cm from it in
/// the last arms-overhead frame (mm), for the spine/shoulder joints and
/// hlab's helper joints.
#[test]
#[ignore]
fn w6_helper_motion() {
    let r = root();
    let f = std::env::var("W6_BODY").unwrap_or_else(|_| "hero-man/game/body.glb".into());
    let Some(b) = load(&r.join(&f), &r) else {
        return;
    };
    let clip = std::env::var("W6_CLIP").unwrap_or_else(|_| "test_arms_overhead".into());
    let pose = clip_frames(b.clips.as_ref().unwrap(), &clip, &b.skel)
        .pop()
        .unwrap();
    for j in 0..b.skel.bones.len() {
        let n = base_name(&b.skel, j);
        if !(n.starts_with("hl_")
            || n.starts_with("Spine")
            || n == "Neck"
            || n.contains("Shoulder")
            || n == "LeftArm")
        {
            continue;
        }
        let m = mat4_mul(&pose[j], &b.skel.inverse_bind(j).unwrap());
        let p = jpos(&b.skel, j);
        let mv = |o: Point3| {
            let q = meshforge::math::add(p, o);
            1e3 * length(sub(mat4_transform_point(&m, q), q))
        };
        let parent = b.skel.bones[j]
            .parent
            .map(|x| base_name(&b.skel, x as usize).to_string())
            .unwrap_or_default();
        eprintln!(
            "{n:<14} parent {parent:<14} moves +x {:6.1} +y {:6.1} +z {:6.1} mm",
            mv([0.1, 0.0, 0.0]),
            mv([0.0, 0.1, 0.0]),
            mv([0.0, 0.0, 0.1])
        );
    }
}

/// Where grip_fist crumples (triangle area under 15 % of rest) and flips,
/// by the triangle's nearest joint, worst frame, A vs B.
#[test]
#[ignore]
fn w6_crumple_where() {
    let r = root();
    let f = std::env::var("W6_BODY").unwrap_or_else(|_| "hero-man/game/body.glb".into());
    let clip = std::env::var("W6_CLIP").unwrap_or_else(|_| "grip_fist".into());
    let Some(b) = load(&r.join(&f), &r) else {
        return;
    };
    let wb = auto_weights_with(&TriMeshRef::new(&b.pos, &b.idx), &b.skel, &opts())
        .unwrap()
        .weights;
    let h = hand_ctx(&b);
    let frames = clip_frames(b.clips.as_ref().unwrap(), &clip, &b.skel);
    let wpos: Vec<Point3> = b.rep.iter().map(|&i| b.pos[i]).collect();
    for (col, w) in [("A", &b.wa), ("B", &wb)] {
        let ww: Vec<Influences4> = b.rep.iter().map(|&i| w[i]).collect();
        let mut best: (usize, std::collections::BTreeMap<String, usize>) = (0, Default::default());
        for pose in &frames {
            let q = skin_lbs(&wpos, &ww, &b.skel, pose);
            let mut m: std::collections::BTreeMap<String, usize> = Default::default();
            let mut n = 0;
            for (t, &(o, _)) in h.tris.iter().zip(&h.tri_bones) {
                let (_, a0) = tri_normal(&wpos, t);
                let (_, a1) = tri_normal(&q, t);
                if a0 > 0.0 && a1 < 0.15 * a0 {
                    *m.entry(base_name(&b.skel, o).to_string()).or_default() += 1;
                    n += 1;
                }
            }
            if n > best.0 {
                best = (n, m);
            }
        }
        eprintln!("{f} {col} {clip}: crumpled {} -> {:?}", best.0, best.1);
    }
}

/// Forearm twist share along the forearm (elbow 0 → wrist 1, 0.1 bins):
/// mean ForeArmTwist / (ForeArm + ForeArmTwist), and mean hand weight, for
/// A and B; then the forearm section ratio near the wrist in the twist clip
/// with hlab's correctives on (A+c, B+c, worst frame).
#[test]
#[ignore]
fn w6_forearm_profile() {
    let r = root();
    let f = std::env::var("W6_BODY").unwrap_or_else(|_| "hero-woman/game/body.glb".into());
    let Some(b) = load(&r.join(&f), &r) else {
        return;
    };
    let wb = auto_weights_with(&TriMeshRef::new(&b.pos, &b.idx), &b.skel, &opts())
        .unwrap()
        .weights;
    let j = |n: &str| find(&b.skel, n).unwrap();
    let (fa, tw, hd) = (j("LeftForeArm"), j("LeftForeArmTwist"), j("LeftHand"));
    let (a0, a1) = (jpos(&b.skel, fa), jpos(&b.skel, hd));
    let l = length(sub(a1, a0));
    let mut acc = [[0.0f32; 5]; 13];
    for v in 0..b.pos.len() {
        let (_, d2) = seg_closest(a0, a1, b.pos[v]);
        if d2.sqrt() > 0.25 * l {
            continue;
        }
        let t = dot(sub(b.pos[v], a0), normalize(sub(a1, a0))) / l;
        if !(-0.1..1.15).contains(&t) {
            continue;
        }
        let bin = ((t + 0.1) * 10.0).floor() as usize;
        let g = |w: &Influences4, x: usize| {
            (0..4)
                .filter(|&k| w.0[k] as usize == x)
                .map(|k| w.1[k])
                .sum::<f32>()
        };
        for (o, w) in [(0, &b.wa[v]), (2, &wb[v])] {
            let (f0, t0) = (g(w, fa), g(w, tw));
            if f0 + t0 > 0.05 {
                acc[bin][o] += t0 / (f0 + t0);
            }
            acc[bin][o + 1] += g(w, hd);
        }
        acc[bin][4] += 1.0;
    }
    eprintln!(
        "{f}: forearm L {:.0} mm; per bin: twist share A, hand A | twist share B, hand B",
        1e3 * l
    );
    for (k, a) in acc.iter().enumerate() {
        if a[4] > 0.0 {
            eprintln!(
                "  t {:+.1} n {:>3} | A {:.2} {:.2} | B {:.2} {:.2}",
                k as f32 / 10.0 - 0.1,
                a[4],
                a[0] / a[4],
                a[1] / a[4],
                a[2] / a[4],
                a[3] / a[4]
            );
        }
    }
    // Section ratio near the wrist, with and without correctives.
    let g = gltf_anim::Glb::parse(&std::fs::read(r.join(&f)).unwrap()).unwrap();
    let c = correctives::Correctives::load(&g, &b.pos);
    let gc = b.clips.as_ref().unwrap();
    let frames = clip_frames(gc, "test_forearm_twist", &b.skel);
    let tris: Vec<[u32; 3]> = b
        .skin
        .iter()
        .map(|t| t.map(|v| b.rep[v as usize] as u32))
        .collect();
    for (col, w, wc) in [
        ("A", &b.wa, false),
        ("B", &wb, false),
        ("A+c", &b.wa, true),
        ("B+c", &wb, true),
    ] {
        let mut worst = f32::INFINITY;
        for (k, pose) in frames.iter().enumerate() {
            let src = match &c {
                Some(c) if wc => c.morphed_at(gc, "test_forearm_twist", k, &b.skel, pose, &b.pos),
                _ => b.pos.clone(),
            };
            let x = common::humanoid::forearm_section_ratio_src(
                &b.pos, &src, &tris, w, &b.skel, "Left", pose,
            );
            worst = worst.min(x);
        }
        eprintln!("  twist section ratio (min over frames) {col}: {worst:.3}");
    }
}

/// Which hlab correctives a clip drives (max weight over its frames, from
/// the clip tracks plus the runtime rules), with each target's vertex count
/// and largest delta.
#[test]
#[ignore]
fn w6_clip_correctives() {
    let r = root();
    let f = std::env::var("W6_BODY").unwrap_or_else(|_| "hero-woman/game/body.glb".into());
    let clip = std::env::var("W6_CLIP").unwrap_or_else(|_| "test_forearm_twist".into());
    let Some(b) = load(&r.join(&f), &r) else {
        return;
    };
    let g = gltf_anim::Glb::parse(&std::fs::read(r.join(&f)).unwrap()).unwrap();
    let c = correctives::Correctives::load(&g, &b.pos).unwrap();
    let gc = b.clips.as_ref().unwrap();
    let frames = clip_frames(gc, &clip, &b.skel);
    let n = c.names.len();
    let mut mx = vec![0.0f32; n];
    for (k, pose) in frames.iter().enumerate() {
        let m = c.morphed_at(gc, &clip, k, &b.skel, pose, &b.pos);
        let _ = m;
        let names = gc.animation_names();
        let mut w = names
            .iter()
            .position(|x| *x == clip)
            .map(|ai| c.clip_weights(gc, ai, gc.duration(ai).unwrap_or(0.0) * k as f32 / 8.0))
            .unwrap_or_else(|| vec![0.0; n]);
        c.apply_rules(&b.skel, pose, &mut w);
        for t in 0..n {
            mx[t] = mx[t].max(w[t].abs());
        }
    }
    for t in 0..n {
        if mx[t] > 0.01 {
            let one: Vec<f32> = (0..n).map(|x| if x == t { 1.0 } else { 0.0 }).collect();
            let m = c.morph(&b.pos, &one);
            let (cnt, big) = m.iter().zip(&b.pos).fold((0, 0.0f32), |(c0, b0), (p, q)| {
                let d = length(sub(*p, *q));
                (c0 + (d > 1e-5) as usize, b0.max(d))
            });
            eprintln!(
                "  {:<28} max weight {:.2}  {} vertices, max delta {:.1} mm",
                c.names[t],
                mx[t],
                cnt,
                1e3 * big
            );
        }
    }
}

// ------------------------------------------------------------ W7

/// Triangle pairs sharing an edge (edges with exactly two triangles).
fn edge_pairs(tris: &[[u32; 3]]) -> Vec<(usize, usize)> {
    let mut m: HashMap<(u32, u32), Vec<usize>> = HashMap::new();
    for (i, t) in tris.iter().enumerate() {
        for k in 0..3 {
            let (a, b) = (t[k], t[(k + 1) % 3]);
            m.entry((a.min(b), a.max(b))).or_default().push(i);
        }
    }
    let mut out: Vec<(usize, usize)> = m
        .into_values()
        .filter(|v| v.len() == 2)
        .map(|v| (v[0], v[1]))
        .collect();
    out.sort_unstable();
    out
}

fn unit_normal(p: &[Point3], t: &[u32; 3]) -> Option<Point3> {
    let n = cross(
        sub(p[t[1] as usize], p[t[0] as usize]),
        sub(p[t[2] as usize], p[t[0] as usize]),
    );
    let l = length(n);
    (l > 1e-12).then(|| scale(n, 1.0 / l))
}

/// Ridges and folds: per edge pair whose triangles touch only masked
/// vertices, the increase (degrees) of the angle between the two normals
/// from rest to posed. Returns (max, edges over `thr`).
fn crease(
    tris: &[[u32; 3]],
    pairs: &[(usize, usize)],
    rest: &[Point3],
    posed: &[Point3],
    mask: &dyn Fn(u32) -> bool,
    thr: f32,
) -> (f32, usize) {
    let (mut mx, mut cnt) = (0f32, 0usize);
    for &(a, b) in pairs {
        let (ta, tb) = (&tris[a], &tris[b]);
        if !ta.iter().chain(tb.iter()).all(|&v| mask(v)) {
            continue;
        }
        let ang = |p: &[Point3]| -> Option<f32> {
            Some(
                dot(unit_normal(p, ta)?, unit_normal(p, tb)?)
                    .clamp(-1.0, 1.0)
                    .acos()
                    .to_degrees(),
            )
        };
        let (Some(r), Some(q)) = (ang(rest), ang(posed)) else {
            continue;
        };
        let d = q - r;
        mx = mx.max(d);
        cnt += (d > thr) as usize;
    }
    (mx, cnt)
}

/// Umbrella-vector change (rest → posed) over the mean ring edge: the W6
/// fin measure. Returns (max, vertices over 0.5).
fn umbrella_fins(
    ring: &[Vec<u32>],
    rest: &[Point3],
    posed: &[Point3],
    mask: &dyn Fn(u32) -> bool,
) -> (f32, usize) {
    let umb = |q: &[Point3], v: usize| {
        let r = &ring[v];
        let m = r.iter().fold([0.0f32; 3], |a, &u| add(a, q[u as usize]));
        sub(q[v], scale(m, 1.0 / r.len() as f32))
    };
    let (mut mx, mut cnt) = (0f32, 0usize);
    for v in 0..ring.len() {
        if ring[v].len() < 3 || !mask(v as u32) {
            continue;
        }
        let e = ring[v]
            .iter()
            .map(|&u| length(sub(rest[u as usize], rest[v])))
            .sum::<f32>()
            / ring[v].len() as f32;
        let x = length(sub(umb(posed, v), umb(rest, v))) / e.max(1e-6);
        mx = mx.max(x);
        cnt += (x > 0.5) as usize;
    }
    (mx, cnt)
}

fn rings(n: usize, tris: &[[u32; 3]]) -> Vec<Vec<u32>> {
    let mut r: Vec<Vec<u32>> = vec![Vec::new(); n];
    for t in tris {
        for k in 0..3 {
            let (a, b) = (t[k], t[(k + 1) % 3]);
            if !r[a as usize].contains(&b) {
                r[a as usize].push(b);
            }
            if !r[b as usize].contains(&a) {
                r[b as usize].push(a);
            }
        }
    }
    r
}

/// Skin under the base layer at rest that shows through it when posed, in
/// a region: welded skin vertices `region` within 20 mm under the nearest
/// cloth triangle at rest (inner side), and on its outer side when posed
/// (nearest posed cloth triangle within 30 mm). Returns (vertices, area cm²
/// as a third of the adjacent skin triangles' rest area, rest count).
#[allow(clippy::too_many_arguments)]
fn through_region(
    wpos: &[Point3],
    ws: &[Point3],
    skin: &[[u32; 3]],
    pos: &[Point3],
    q: &[Point3],
    base_tris: &[[u32; 3]],
    region: &[bool],
    under: &mut Option<(Vec<bool>, f32)>,
) -> (usize, f32) {
    if base_tris.is_empty() {
        return (0, 0.0);
    }
    let idx: Vec<u32> = base_tris.iter().flatten().copied().collect();
    let offset = |bvh: &Bvh, p: &[Point3], x: Point3, r: f32| -> Option<f32> {
        let h = bvh.closest_point(x, r * r)?;
        let t = &idx[3 * h.tri as usize..3 * h.tri as usize + 3];
        let n = unit_normal(p, &[t[0], t[1], t[2]])?;
        Some(dot(sub(x, h.point), n))
    };
    if under.is_none() {
        let bvh = Bvh::from_indices(pos, &idx);
        let offs: Vec<Option<f32>> = (0..wpos.len())
            .map(|v| {
                if region[v] {
                    offset(&bvh, pos, wpos[v], 0.02)
                } else {
                    None
                }
            })
            .collect();
        let neg = offs.iter().flatten().filter(|&&x| x < 0.0).count();
        let pn = offs.iter().flatten().filter(|&&x| x > 0.0).count();
        let sgn = if neg >= pn { 1.0 } else { -1.0 };
        *under = Some((
            offs.iter().map(|o| o.is_some_and(|x| sgn * x < 0.0)).collect(),
            sgn,
        ));
    }
    let (u, sgn) = under.as_ref().unwrap();
    let mut area = vec![0f32; wpos.len()];
    for t in skin {
        let a = 0.5
            * length(cross(
                sub(wpos[t[1] as usize], wpos[t[0] as usize]),
                sub(wpos[t[2] as usize], wpos[t[0] as usize]),
            ));
        for &v in t {
            area[v as usize] += a / 3.0;
        }
    }
    let bvh = Bvh::from_indices(q, &idx);
    let mut n = 0;
    let mut a = 0f32;
    for v in 0..ws.len() {
        if u[v] && offset(&bvh, q, ws[v], 0.03).is_some_and(|x| sgn * x > 0.0) {
            n += 1;
            a += area[v];
        }
    }
    (n, 1e4 * a)
}

/// Shoulder and wrist regions per welded skin vertex / base-layer vertex.
struct Regions {
    /// Welded skin vertex within 0.15 m of either upper-arm joint.
    shoulder: Vec<bool>,
    /// Welded skin vertex in the wrist band: nearest the forearm/hand,
    /// from 0.6 of the forearm to 0.25 forearm lengths past the wrist.
    wrist: Vec<bool>,
}

fn wrist_band(skel: &Skeleton, p: Point3) -> bool {
    for side in ["Left", "Right"] {
        let (Some(fa), Some(h)) = (
            find(skel, &format!("{side}ForeArm")),
            find(skel, &format!("{side}Hand")),
        ) else {
            continue;
        };
        let (a, b) = (jpos(skel, fa), jpos(skel, h));
        let l = length(sub(b, a));
        let d = normalize(sub(b, a));
        let s = dot(sub(p, a), d) / l;
        let r = length(sub(sub(p, a), scale(d, s * l)));
        if (0.6..1.25).contains(&s) && r < 0.35 * l {
            return true;
        }
    }
    false
}

fn regions(b: &Body, wpos: &[Point3]) -> Regions {
    let arms: Vec<Point3> = ["LeftArm", "RightArm"]
        .iter()
        .filter_map(|n| find(&b.skel, n))
        .map(|j| jpos(&b.skel, j))
        .collect();
    Regions {
        shoulder: wpos
            .iter()
            .map(|&p| arms.iter().any(|&a| length(sub(p, a)) < 0.15))
            .collect(),
        wrist: wpos.iter().map(|&p| wrist_band(&b.skel, p)).collect(),
    }
}

/// The base layer's vertices on the shoulder (0.15 m) or in the wrist band.
fn base_mask(b: &Body, wrist: bool) -> Vec<bool> {
    let arms: Vec<Point3> = ["LeftArm", "RightArm"]
        .iter()
        .filter_map(|n| find(&b.skel, n))
        .map(|j| jpos(&b.skel, j))
        .collect();
    b.pos
        .iter()
        .map(|&p| {
            if wrist {
                wrist_band(&b.skel, p)
            } else {
                arms.iter().any(|&a| length(sub(p, a)) < 0.15)
            }
        })
        .collect()
}

/// Delta targets of the shipped correctives on skin vs base-layer vertices,
/// then the rebuild (DQS − LBS, `support/rebuild.rs`) applied to hlab's own
/// weights against hlab's shipped deltas: how faithful the rebuild is.
#[test]
#[ignore]
fn w7_rebuild_check() {
    let r = root();
    for f in [
        "hero-man/game/body.glb",
        "hero-woman/game/body.glb",
        "hero-woman/phone/body.glb",
    ] {
        let Some(b) = load(&r.join(f), &r) else {
            eprintln!("SKIP {f}");
            continue;
        };
        let g = gltf_anim::Glb::parse(&std::fs::read(r.join(f)).unwrap()).unwrap();
        let c = correctives::Correctives::load(&g, &b.pos).unwrap();
        let on_base: HashSet<usize> = b.base_verts.iter().copied().collect();
        for (t, n) in c.names.iter().enumerate() {
            if !n.starts_with("corrective_") {
                continue;
            }
            let nb = c.deltas[t].iter().filter(|x| on_base.contains(&(x.0 as usize))).count();
            eprintln!(
                "{f} {n:<30} {} verts ({} on base layer), max {:.1} mm",
                c.deltas[t].len(),
                nb,
                1e3 * c.max_delta(t)
            );
        }
        for (t, n) in c.names.iter().enumerate() {
            if n.starts_with("corrective_") {
                let m = c.max_delta(t);
                let near = c.deltas[t].iter().filter(|x| length(x.1) > 0.98 * m).count();
                eprintln!("  shipped {n:<30} {near} vertices at >= 98% of the max");
            }
        }
        let all: Vec<usize> = (0..b.pos.len()).collect();
        for (mode, cap) in [
            (rebuild::Mode::Ls, false),
            (rebuild::Mode::Ls, true),
            (rebuild::Mode::Peak, false),
            (rebuild::Mode::Peak, true),
        ] {
            let t0 = Instant::now();
            let rb = rebuild::rebuild_with(&c, &b.skel, &b.pos, &b.wa, &all, mode, cap);
            eprintln!(
                "  rebuild from hlab weights ({mode:?}, cap {cap}): {:.0} ms",
                t0.elapsed().as_secs_f64() * 1e3
            );
            for (n, ms, mr, rel, cos) in rb.check(&c) {
                eprintln!("    {n:<30} shipped max {ms:5.1} mm, rebuilt max {mr:5.1} mm, rel err {rel:.2}, cos {cos:.3}");
            }
        }
    }
}

/// W7 metrics for the council-4 losses (design §13), A = hlab, B = ours:
/// shoulders overhead (worst of the 9 frames of `test_arms_overhead`) and
/// forearm twist (`test_forearm_twist`), plain and with correctives
/// (`A+c` hlab's shipped correctives on hlab's weights, `B+c` correctives
/// rebuilt from our weights with hlab's rule, `B+cA` hlab's shipped
/// correctives on our weights, the council-4 condition).
///
/// - `ridge`: shoulder skin edges whose dihedral angle grows more than 40°
///   (fins and ridges at the deltoid), and the largest growth (degrees);
/// - `umb`: the W6 umbrella fin measure (max, vertices over 0.5);
/// - `thru`: shoulder skin under the base layer at rest that shows through
///   it when posed (vertices / area cm²), the armpit show-through;
/// - `bal`: W5 balloon (mm);
/// - twist `kink`: base-layer edges in the wrist band whose dihedral grows
///   more than 30° (the cuff folding into a fin), largest growth; `skink`
///   the same on wrist skin; `thru` forearm skin through the sleeve;
///   `poke` sleeve inside the skin.
#[test]
#[ignore]
fn w7_council_metrics() {
    let r = root();
    let files: Vec<&str> = match std::env::var("W7_BODY") {
        Ok(f) => vec![Box::leak(f.into_boxed_str())],
        Err(_) => vec![
            "hero-man/game/body.glb",
            "hero-man/phone/body.glb",
            "hero-woman/game/body.glb",
            "hero-woman/phone/body.glb",
        ],
    };
    eprintln!(
        "\n{:<18} {:<5}| {:>5} {:>6} {:>5} {:>4} {:>11} {:>6} | {:>5} {:>5} {:>5} {:>5} {:>5} {:>5}",
        "overhead / twist", "col", "ridge", "rmax", "umb", "umbn", "thru n/cm2", "bal", "kink", "kmax", "skink", "skmax", "thru", "poke"
    );
    for f in files {
        let Some(b) = load(&r.join(f), &r) else {
            eprintln!("SKIP {f}");
            continue;
        };
        let g = gltf_anim::Glb::parse(&std::fs::read(r.join(f)).unwrap()).unwrap();
        let shipped = correctives::Correctives::load(&g, &b.pos).unwrap();
        let wb = auto_weights_with(&TriMeshRef::new(&b.pos, &b.idx), &b.skel, &opts())
            .unwrap()
            .weights;
        // Same coverage as hlab's targets: every vertex (the woman's shipped
        // shoulder targets move the fused sweatshirt too).
        let all: Vec<usize> = (0..b.pos.len()).collect();
        let rebuilt_b = rebuild::rebuild(&shipped, &b.skel, &b.pos, &wb, &all).corr;
        let rebuilt_a = rebuild::rebuild(&shipped, &b.skel, &b.pos, &b.wa, &all).corr;
        w7_rows(&b, &g, &[
            ("A", &b.wa, None),
            ("B", &wb, None),
            ("A+c", &b.wa, Some(&shipped)),
            ("B+c", &wb, Some(&rebuilt_b)),
            ("B+cA", &wb, Some(&shipped)),
            ("A+cR", &b.wa, Some(&rebuilt_a)),
        ]);
    }
}

fn w7_rows(
    b: &Body,
    g: &gltf_anim::Glb,
    cols: &[(&str, &Vec<Influences4>, Option<&correctives::Correctives>)],
) {
    let gc = b.clips.as_ref().unwrap_or(g);
    let over = clip_frames(gc, "test_arms_overhead", &b.skel);
    let twist = clip_frames(gc, "test_forearm_twist", &b.skel);
    let wpos: Vec<Point3> = b.rep.iter().map(|&i| b.pos[i]).collect();
    let reg = regions(b, &wpos);
    let skin_pairs = edge_pairs(&b.skin);
    let base_pairs = edge_pairs(&b.base_tris);
    let ring = rings(wpos.len(), &b.skin);
    let bm_sh = base_mask(b, false);
    let bm_wr = base_mask(b, true);
    let segs = segments(&b.skel);
    let owner = nearest_owner(&wpos, &segs);
    let forearm: Vec<bool> = (0..wpos.len())
        .map(|v| owner[v] != usize::MAX && base_name(&b.skel, owner[v]).contains("ForeArm"))
        .collect();
    let sidx_rest = Bvh::from_indices(&wpos, &b.skin.iter().flatten().copied().collect::<Vec<_>>());
    for &(col, w, corr) in cols {
        let ww: Vec<Influences4> = b.rep.iter().map(|&i| w[i]).collect();
        let src = |clip: &str, k: usize, p: &[Mat4]| match corr {
            Some(c) => c.morphed_at(gc, clip, k, &b.skel, p, &b.pos),
            None => b.pos.clone(),
        };
        // Overhead.
        let (mut ridge, mut rmax, mut umb, mut umbn, mut bal) = (0usize, 0f32, 0f32, 0usize, 0f32);
        let (mut thn, mut tha) = (0usize, 0f32);
        let mut under = None;
        let _ = &bm_sh;
        for (k, p) in over.iter().enumerate() {
            let sp = src("test_arms_overhead", k, p);
            let spw: Vec<Point3> = b.rep.iter().map(|&i| sp[i]).collect();
            let ws = skin_lbs(&spw, &ww, &b.skel, p);
            let q = skin_lbs(&sp, w, &b.skel, p);
            let (m, n) = crease(&b.skin, &skin_pairs, &wpos, &ws, &|v| reg.shoulder[v as usize], 40.0);
            ridge = ridge.max(n);
            rmax = rmax.max(m);
            let (m, n) = umbrella_fins(&ring, &wpos, &ws, &|v| reg.shoulder[v as usize]);
            umb = umb.max(m);
            umbn = umbn.max(n);
            let (n, a) = through_region(&wpos, &ws, &b.skin, &b.pos, &q, &b.base_tris, &reg.shoulder, &mut under);
            if n > thn {
                thn = n;
                tha = a;
            }
            for side in ["Left", "Right"] {
                bal = bal.max(common::humanoid::shoulder_balloon_src(&b.pos, &sp, w, &b.skel, side, p).0);
            }
        }
        // Twist.
        let (mut kink, mut kmax, mut skink, mut skmax, mut thru, mut poke) = (0usize, 0f32, 0usize, 0f32, 0usize, 0usize);
        let mut under2 = None;
        for (k, p) in twist.iter().enumerate() {
            let sp = src("test_forearm_twist", k, p);
            let spw: Vec<Point3> = b.rep.iter().map(|&i| sp[i]).collect();
            let ws = skin_lbs(&spw, &ww, &b.skel, p);
            let q = skin_lbs(&sp, w, &b.skel, p);
            let (m, n) = crease(&b.base_tris, &base_pairs, &b.pos, &q, &|v| bm_wr[v as usize], 30.0);
            kink = kink.max(n);
            kmax = kmax.max(m);
            let (m, n) = crease(&b.skin, &skin_pairs, &wpos, &ws, &|v| reg.wrist[v as usize], 30.0);
            skink = skink.max(n);
            skmax = skmax.max(m);
            let (n, _) = through_region(&wpos, &ws, &b.skin, &b.pos, &q, &b.base_tris, &forearm, &mut under2);
            thru = thru.max(n);
            let bp: Vec<Point3> = b.base_verts.iter().map(|&v| b.pos[v]).collect();
            let bq: Vec<Point3> = b.base_verts.iter().map(|&v| q[v]).collect();
            poke = poke.max(cuff_metrics(&b.skel, p, &wpos, &ws, &b.skin, &sidx_rest, &bp, &bq).poke);
        }
        eprintln!(
            "{:<18} {:<5}| {:>5} {:>6.1} {:>5.2} {:>4} {:>11} {:>6.1} | {:>5} {:>5.1} {:>5} {:>5.1} {:>5} {:>5}",
            b.label, col, ridge, rmax, umb, umbn, format!("{thn}/{tha:.1}"), 1e3 * bal, kink, kmax, skink, skmax, thru, poke
        );
    }
}

/// Where the cuff folds in `test_forearm_twist` (W7_BODY, default the game
/// woman): the worst base-layer edges of the wrist band by dihedral growth,
/// with each vertex's position along the forearm (t), its radius and its
/// hand / twist / forearm shares for A and B.
#[test]
#[ignore]
fn w7_kink_rows() {
    let r = root();
    let f = std::env::var("W7_BODY").unwrap_or_else(|_| "hero-woman/game/body.glb".into());
    let Some(b) = load(&r.join(&f), &r) else {
        return;
    };
    let wb = auto_weights_with(&TriMeshRef::new(&b.pos, &b.idx), &b.skel, &opts())
        .unwrap()
        .weights;
    let gc = b.clips.as_ref().unwrap();
    let frames = clip_frames(gc, "test_forearm_twist", &b.skel);
    let pose = frames.last().unwrap();
    let pairs = edge_pairs(&b.base_tris);
    let bm = base_mask(&b, true);
    let (fa, h) = (find(&b.skel, "LeftForeArm").unwrap(), find(&b.skel, "LeftHand").unwrap());
    let (e0, h0) = (jpos(&b.skel, fa), jpos(&b.skel, h));
    let l = length(sub(h0, e0));
    let d = normalize(sub(h0, e0));
    let shares = |w: &Influences4| {
        let mut s = [0f32; 4];
        for k in 0..4 {
            let n = base_name(&b.skel, w.0[k] as usize);
            let slot = if n.starts_with("LeftHand") {
                0
            } else if n.contains("ForeArmTwist") {
                1
            } else if n == "LeftForeArm" {
                2
            } else {
                3
            };
            s[slot] += w.1[k];
        }
        s
    };
    for (col, w) in [("A", &b.wa), ("B", &wb)] {
        let q = skin_lbs(&b.pos, w, &b.skel, pose);
        let mut rows: Vec<(f32, usize, usize)> = pairs
            .iter()
            .filter(|&&(x, y)| {
                b.base_tris[x].iter().chain(b.base_tris[y].iter()).all(|&v| bm[v as usize])
                    && b.pos[b.base_tris[x][0] as usize][0] > 0.0
            })
            .filter_map(|&(x, y)| {
                let ang = |p: &[Point3]| {
                    Some(dot(unit_normal(p, &b.base_tris[x])?, unit_normal(p, &b.base_tris[y])?).clamp(-1.0, 1.0).acos().to_degrees())
                };
                Some((ang(&q)? - ang(&b.pos)?, x, y))
            })
            .collect();
        rows.sort_by(|a, b| b.0.total_cmp(&a.0));
        eprintln!("{f} {col}: worst left-cuff edges");
        for &(g, x, y) in rows.iter().take(6) {
            let mut vs: Vec<u32> = b.base_tris[x].iter().chain(b.base_tris[y].iter()).copied().collect();
            vs.sort_unstable();
            vs.dedup();
            eprintln!("  +{g:.0} deg");
            for v in vs {
                let p = b.pos[v as usize];
                let t = dot(sub(p, e0), d) / l;
                let rr = length(sub(sub(p, e0), scale(d, t * l)));
                let (sa, sb) = (shares(&b.wa[v as usize]), shares(&wb[v as usize]));
                eprintln!(
                    "    v{v:<5} t {t:.2} r {:.0}mm | A h {:.2} tw {:.2} fa {:.2} o {:.2} | B h {:.2} tw {:.2} fa {:.2} o {:.2}",
                    1e3 * rr, sa[0], sa[1], sa[2], sa[3], sb[0], sb[1], sb[2], sb[3]
                );
            }
        }
    }
}
