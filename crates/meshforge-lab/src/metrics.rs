//! The council metrics of `crates/meshforge/tests/w6_council.rs` (W6 hand,
//! cuff and show-through metrics) and of the W7 branch's `w7_rows` (ridge,
//! umbrella fins, armpit show-through, cuff kink), ported as functions over
//! a cached [`Body`] so nothing that only depends on the rest pose is
//! recomputed per run. Numbers match the tests' definitions; the doc
//! comments say what each one counts. Units: mm where named `_mm`, cm² for
//! `_cm2`, degrees for `_max` of creases, percent for `dv_pct`.
#![allow(clippy::needless_range_loop, clippy::too_many_arguments)]

use crate::bodies::Body;
use crate::humanoid::{
    find, forearm_section_ratio_src, jpos, knuckle_ratio_src, ppos, shoulder_balloon_src,
    volume_change_src,
};
use crate::params::selects;
use crate::xfer;
use meshforge::math::{
    add, cross, dot, length, mat4_mul, mat4_transform_point, mat4_transform_vector, normalize,
    scale, sub, Mat4,
};
use meshforge::weights::bvh::Bvh;
use meshforge::weights::metrics::{polyline_distance, skin_lbs};
use meshforge::weights::skeleton_roles::seg_closest;
use meshforge::weights::Influences4;
use meshforge::{Point3, Skeleton};
use std::collections::{BTreeMap, HashMap, HashSet};

const HAND: [&str; 27] = [
    "fist_min",
    "leak",
    "leak_max",
    "flip",
    "crumple",
    "pen",
    "xpen",
    "tip_mm",
    "estr",
    "palm_n",
    "palm_mm",
    "punch_n",
    "punch_mm",
    "crum_root",
    "fold",
    "fold_max",
    "round_min",
    "flat_n",
    "gap_min",
    "gap_n",
    "spike_n",
    "spike_mm",
    "ucrowd_n",
    "ugap_min",
    "spike_v",
    "spike_rest",
    "spike_val",
];
const OVERHEAD: [&str; 8] = [
    "ridge",
    "ridge_max",
    "umb",
    "umb_n",
    "armpit_n",
    "armpit_cm2",
    "balloon_mm",
    "dv_pct",
];
const TWIST: [&str; 10] = [
    "kink",
    "kink_max",
    "skin_kink",
    "skin_kink_max",
    "sleeve_through",
    "arm_through",
    "poke",
    "poke_mm",
    "flare",
    "section_min",
];
const GARMENT: [&str; 3] = ["poke", "poke_mm", "flare"];

/// Pose of each metric group.
pub const GROUPS: [(&str, &str); 6] = [
    ("grip", "grip_fist"),
    ("sfist", "sfist"),
    ("curl", "test_fist_curl"),
    ("overhead", "test_arms_overhead"),
    ("twist", "test_forearm_twist"),
    ("garment", "test_forearm_twist"),
];

/// Every metric name, `<group>.<metric>`.
pub static ALL: std::sync::LazyLock<Vec<String>> = std::sync::LazyLock::new(|| {
    let mut v = Vec::new();
    for g in ["grip", "sfist", "curl"] {
        v.extend(HAND.iter().map(|m| format!("{g}.{m}")));
    }
    v.extend(OVERHEAD.iter().map(|m| format!("overhead.{m}")));
    v.extend(TWIST.iter().map(|m| format!("twist.{m}")));
    v.extend(GARMENT.iter().map(|m| format!("garment.{m}")));
    v
});

/// True when a larger value is better (ratios of kept size).
pub fn higher_is_better(name: &str) -> bool {
    name.ends_with("fist_min")
        || name.ends_with("section_min")
        || name.ends_with("round_min")
        || name.ends_with("gap_min")
        || name.ends_with("ugap_min")
}

/// |value| is what counts (signed volume change).
pub fn abs_counts(name: &str) -> bool {
    name.ends_with("dv_pct")
}

// ------------------------------------------------------------ geometry

/// Skeleton segments (parent joint → child joint), owned by the parent.
pub fn segments(s: &Skeleton) -> Vec<(usize, Point3, Point3)> {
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

pub fn base_name(s: &Skeleton, j: usize) -> &str {
    s.bones[j].name.rsplit(':').next().unwrap_or("")
}

/// Joint owning the nearest skeleton segment, per point.
pub fn nearest_owner(pts: &[Point3], segs: &[(usize, Point3, Point3)]) -> Vec<usize> {
    pts.iter()
        .map(|&p| {
            segs.iter()
                .map(|&(o, a, b)| (seg_closest(a, b, p).1, o))
                .min_by(|x, y| x.0.total_cmp(&y.0))
                .map_or(usize::MAX, |x| x.1)
        })
        .collect()
}

pub struct Finger {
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
                let (a, b) = (pts[1], pts[2]);
                pts.push([2.0 * b[0] - a[0], 2.0 * b[1] - a[1], 2.0 * b[2] - a[2]]);
            }
            let mid = scale(add(pts[1], pts[2]), 0.5);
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
            let Some(&(d0, i)) = d.first() else {
                return u32::MAX;
            };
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

/// Intersecting pairs among `tris` (welded, so seam copies are adjacent).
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

/// Triangle pairs sharing an edge (edges with exactly two triangles).
pub fn edge_pairs(tris: &[[u32; 3]]) -> Vec<(usize, usize)> {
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
/// vertices, the growth (degrees) of the angle between the two normals from
/// rest to posed. Returns (max, edges over `thr`).
fn crease(
    tris: &[[u32; 3]],
    pairs: &[(usize, usize)],
    rest: &[Point3],
    posed: &[Point3],
    mask: &[bool],
    thr: f32,
) -> (f32, usize) {
    let (mut mx, mut cnt) = (0f32, 0usize);
    for &(a, b) in pairs {
        let (ta, tb) = (&tris[a], &tris[b]);
        if !ta.iter().chain(tb.iter()).all(|&v| mask[v as usize]) {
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
    mask: &[bool],
) -> (f32, usize) {
    let umb = |q: &[Point3], v: usize| {
        let r = &ring[v];
        let m = r.iter().fold([0.0f32; 3], |a, &u| add(a, q[u as usize]));
        sub(q[v], scale(m, 1.0 / r.len() as f32))
    };
    let (mut mx, mut cnt) = (0f32, 0usize);
    for v in 0..ring.len() {
        if ring[v].len() < 3 || !mask[v] {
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

pub fn rings(n: usize, tris: &[[u32; 3]]) -> Vec<Vec<u32>> {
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

/// Shoulder and wrist regions per welded skin vertex.
#[derive(Default)]
pub struct Regions {
    /// Within 0.15 m of either upper-arm joint.
    pub shoulder: Vec<bool>,
    /// Wrist band: 0.6 of the forearm to 0.25 forearm lengths past the wrist.
    pub wrist: Vec<bool>,
}

pub fn wrist_band(skel: &Skeleton, p: Point3) -> bool {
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

pub fn regions(skel: &Skeleton, wpos: &[Point3]) -> Regions {
    let arms: Vec<Point3> = ["LeftArm", "RightArm"]
        .iter()
        .filter_map(|n| find(skel, n))
        .map(|j| jpos(skel, j))
        .collect();
    Regions {
        shoulder: wpos
            .iter()
            .map(|&p| arms.iter().any(|&a| length(sub(p, a)) < 0.15))
            .collect(),
        wrist: wpos.iter().map(|&p| wrist_band(skel, p)).collect(),
    }
}

// ------------------------------------------------------------ hand

#[derive(Default)]
pub struct HandCtx {
    tris: Vec<[u32; 3]>,
    tri_bones: Vec<(usize, usize)>,
    label: Vec<u32>,
    fingers: Vec<Finger>,
    chain_of: Vec<u32>,
    edges: Vec<(u32, u32)>,
    on_hand: Vec<bool>,
    /// Left palm skin (LeftHand-owned, welded flat indices); punch wall.
    palm: Vec<u32>,
    wall: Vec<[u32; 3]>,
}

pub fn hand_ctx(b: &Body) -> HandCtx {
    let segs = segments(&b.skel);
    let owner = &b.owner;
    let is_hand = |j: usize| j != usize::MAX && base_name(&b.skel, j).contains("Hand");
    let mut tris = Vec::new();
    let mut tri_bones = Vec::new();
    for t in &b.skin {
        if t.iter().all(|&v| is_hand(owner[v as usize])) {
            let c = scale(
                add(
                    add(b.wpos[t[0] as usize], b.wpos[t[1] as usize]),
                    b.wpos[t[2] as usize],
                ),
                1.0 / 3.0,
            );
            let o = nearest_owner(&[c], &segs)[0];
            let par = b.skel.bones[o].parent.map_or(o, |p| p as usize);
            tris.push(*t);
            tri_bones.push((o, par));
        }
    }
    let fs = fingers(&b.skel, &b.wpos);
    let label = finger_labels(&b.wpos, &fs);
    let mut chain_of = vec![u32::MAX; b.skel.len()];
    for (c, f) in fs.iter().enumerate() {
        for &j in &f.joints {
            chain_of[j] = c as u32;
        }
    }
    let mut es = HashSet::new();
    let mut on_hand = vec![false; b.wpos.len()];
    for t in &tris {
        for k in 0..3 {
            on_hand[t[k] as usize] = true;
            let (u, v) = (t[k].min(t[(k + 1) % 3]), t[k].max(t[(k + 1) % 3]));
            es.insert((u, v));
        }
    }
    let mut edges: Vec<(u32, u32)> = es.into_iter().collect();
    edges.sort_unstable();
    let hand = find(&b.skel, "LeftHand");
    let palm: Vec<u32> = b
        .skin
        .iter()
        .filter(|t| t.iter().all(|&v| Some(owner[v as usize]) == hand))
        .flatten()
        .copied()
        .collect();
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
    HandCtx {
        tris,
        tri_bones,
        label,
        fingers: fs,
        chain_of,
        edges,
        on_hand,
        palm,
        wall,
    }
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
    crum_root: usize,
    fold: usize,
    fold_max: f32,
    round_min: f32,
    flat_n: usize,
    /// mm; 0 = not measured, a measured 0 is stored as 1e-4.
    gap_min: f32,
    gap_n: usize,
    spike_n: usize,
    spike_mm: f32,
    /// The worst spike: welded vertex, rest umbrella / mean rest edge
    /// (pointy at rest = mesh shape), valence.
    spike_v: usize,
    spike_rest: f32,
    spike_val: usize,
    ucrowd_n: usize,
    /// mm; 0 = not measured, a measured 0 is stored as 1e-4.
    ugap_min: f32,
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
            crum_root: self.crum_root.max(o.crum_root),
            fold: self.fold.max(o.fold),
            fold_max: self.fold_max.max(o.fold_max),
            // 0 = not measured (Hand::default()).
            round_min: if self.round_min == 0.0 {
                o.round_min
            } else if o.round_min == 0.0 {
                self.round_min
            } else {
                self.round_min.min(o.round_min)
            },
            flat_n: self.flat_n.max(o.flat_n),
            gap_min: if self.gap_min == 0.0 {
                o.gap_min
            } else if o.gap_min == 0.0 {
                self.gap_min
            } else {
                self.gap_min.min(o.gap_min)
            },
            gap_n: self.gap_n.max(o.gap_n),
            spike_n: self.spike_n.max(o.spike_n),
            spike_mm: self.spike_mm.max(o.spike_mm),
            spike_v: if o.spike_mm > self.spike_mm { o.spike_v } else { self.spike_v },
            spike_rest: if o.spike_mm > self.spike_mm { o.spike_rest } else { self.spike_rest },
            spike_val: if o.spike_mm > self.spike_mm { o.spike_val } else { self.spike_val },
            ucrowd_n: self.ucrowd_n.max(o.ucrowd_n),
            ugap_min: if self.ugap_min == 0.0 {
                o.ugap_min
            } else if o.ugap_min == 0.0 {
                self.ugap_min
            } else {
                self.ugap_min.min(o.ugap_min)
            },
        }
    }
}

/// W6 hand metrics of welded posed skin `q` (from `ww`, welded weights).
fn hand_metrics(
    b: &Body,
    h: &HandCtx,
    ww: &[Influences4],
    pose: &[Mat4],
    q: &[Point3],
    want: &dyn Fn(&str) -> bool,
) -> Hand {
    let wpos = &b.wpos;
    let skm = |j: usize| mat4_mul(&pose[j], &b.skel.inverse_bind(j).unwrap());
    let mut out = Hand::default();
    if want("leak") || want("leak_max") {
        for v in 0..wpos.len() {
            let c = h.label[v];
            if c == u32::MAX || !h.on_hand[v] {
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
    }
    if want("flip") || want("crumple") {
        for (t, &(o, par)) in h.tris.iter().zip(&h.tri_bones) {
            let (n0, a0) = tri_normal(wpos, t);
            let (n1, a1) = tri_normal(q, t);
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
                if base_name(&b.skel, o).ends_with("Hand") {
                    out.crum_root += 1;
                }
            }
        }
    }
    if want("pen") || want("xpen") {
        for (a, c) in self_intersections(q, &h.tris) {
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
    }
    if want("tip_mm") {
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
    }
    if want("fold") || want("fold_max") {
        // Hand skin edges whose dihedral grows > 60° (grip: knuckle-row
        // creases).
        let (mx, cnt) = crease(&b.skin, &b.skin_pairs, wpos, q, &h.on_hand, 60.0);
        out.fold = cnt;
        out.fold_max = mx;
    }
    if want("round_min") || want("flat_n") {
        let (r, n) = finger_roundness(b, h, q, &skm);
        out.round_min = r;
        out.flat_n = n;
    }
    if want("spike_n") || want("spike_mm") || want("spike_v") {
        // Spikes and jagged rows: growth of the umbrella vector (vertex minus
        // its hand-neighbour mean), rigid-invariant; counted past 0.2 of
        // the vertex's mean rest edge.
        let n = wpos.len();
        let (mut s0, mut s1) = (vec![[0f32; 3]; n], vec![[0f32; 3]; n]);
        let (mut cnt, mut el) = (vec![0u32; n], vec![0f32; n]);
        for &(u, v) in &h.edges {
            let (u, v) = (u as usize, v as usize);
            let l = length(sub(wpos[u], wpos[v]));
            for (a, b) in [(u, v), (v, u)] {
                for k in 0..3 {
                    s0[a][k] += wpos[b][k];
                    s1[a][k] += q[b][k];
                }
                cnt[a] += 1;
                el[a] += l;
            }
        }
        for v in 0..n {
            if cnt[v] < 3 || !h.on_hand[v] {
                continue;
            }
            let c = cnt[v] as f32;
            let l0 = length(sub(wpos[v], scale(s0[v], 1.0 / c)));
            let l1 = length(sub(q[v], scale(s1[v], 1.0 / c)));
            let grow = l1 - l0;
            if grow > 0.2 * el[v] / c {
                out.spike_n += 1;
            }
            if 1e3 * grow > out.spike_mm {
                out.spike_mm = 1e3 * grow;
                out.spike_v = v;
                out.spike_rest = l0 / (el[v] / c);
                out.spike_val = cnt[v] as usize;
            }
        }
    }
    if want("ucrowd_n") || want("ugap_min") {
        let (n, g) = underside_crowding(b, h, q);
        out.ucrowd_n = n;
        out.ugap_min = g.max(1e-4);
    }
    if want("gap_min") || want("gap_n") {
        let (g, n) = finger_gaps(b, h, q);
        out.gap_min = g.max(1e-4);
        out.gap_n = n;
    }
    if want("estr") {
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
    }
    out
}

/// Cross-section aspect (sqrt of the 2D covariance eigenvalue ratio, 1 =
/// round) of the skin around the middle of segment `a`-`b` (axis
/// positions 0.3-0.7, within 2 radii), for the vertices `idx` at `p`.
fn section_aspect(p: &[Point3], idx: &[usize], a: Point3, b: Point3) -> Option<f32> {
    let d = sub(b, a);
    let l = length(d);
    if l <= 0.0 || idx.len() < 6 {
        return None;
    }
    let d = scale(d, 1.0 / l);
    let t = if d[0].abs() < 0.9 { [1.0, 0.0, 0.0] } else { [0.0, 1.0, 0.0] };
    let u = normalize(cross(d, t));
    let v = cross(d, u);
    let pts: Vec<(f32, f32)> = idx
        .iter()
        .map(|&i| {
            let o = sub(p[i], a);
            (dot(o, u), dot(o, v))
        })
        .collect();
    let n = pts.len() as f32;
    let (mx, my) = pts.iter().fold((0.0, 0.0), |s, q| (s.0 + q.0 / n, s.1 + q.1 / n));
    let (mut sa, mut sb, mut sc) = (0f32, 0f32, 0f32);
    for &(x, y) in &pts {
        let (x, y) = (x - mx, y - my);
        sa += x * x;
        sb += x * y;
        sc += y * y;
    }
    let h = 0.5 * (sa + sc);
    let r = (0.25 * (sa - sc) * (sa - sc) + sb * sb).sqrt();
    let (l1, l2) = (h + r, (h - r).max(0.0));
    (l1 > 0.0).then(|| (l2 / l1).sqrt())
}

/// Finger roundness (grip: flat, crowded fingers): per phalanx of every
/// finger, the posed cross-section aspect over the rest one (the posed
/// axis rides with the phalanx's bone). (min ratio, phalanges below 0.85).
fn finger_roundness(
    b: &Body,
    h: &HandCtx,
    q: &[Point3],
    skm: &dyn Fn(usize) -> Mat4,
) -> (f32, usize) {
    let (mut mn, mut flat) = (1f32, 0usize);
    for (c, f) in h.fingers.iter().enumerate() {
        for k in 0..f.pts.len() - 1 {
            let (a, e) = (f.pts[k], f.pts[k + 1]);
            let d = sub(e, a);
            let l2 = dot(d, d);
            if l2 <= 0.0 {
                continue;
            }
            let idx: Vec<usize> = (0..b.wpos.len())
                .filter(|&v| {
                    if h.label[v] != c as u32 || !h.on_hand[v] {
                        return false;
                    }
                    let o = sub(b.wpos[v], a);
                    let t = dot(o, d) / l2;
                    let r = length(sub(o, scale(d, t)));
                    (0.3..=0.7).contains(&t) && r < 2.0 * f.radius
                })
                .collect();
            let j = f.joints[k.min(f.joints.len() - 1)];
            let m = skm(j);
            let (pa, pe) = (mat4_transform_point(&m, a), mat4_transform_point(&m, e));
            if let (Some(r0), Some(r1)) =
                (section_aspect(&b.wpos, &idx, a, e), section_aspect(q, &idx, pa, pe))
            {
                if r0 > 0.05 {
                    let ratio = r1 / r0;
                    mn = mn.min(ratio);
                    flat += (ratio < 0.85) as usize;
                }
            }
        }
    }
    (mn, flat)
}

/// Underside crowding (council 8: "fingers crowded and creased in the
/// underside view"): left non-thumb finger vertices on the proximal and
/// middle phalanges whose posed offset from their bone axis faces the posed
/// palm (hand-owned skin centroid), and the distance from each to the
/// nearest vertex of a neighbouring finger. (vertices closer than half
/// their rest distance, rest under 3 finger radii; smallest posed distance
/// mm.)
fn underside_crowding(b: &Body, h: &HandCtx, q: &[Point3]) -> (usize, f32) {
    if h.palm.is_empty() {
        return (0, 0.0);
    }
    let mut pc = [0f32; 3];
    for &v in &h.palm {
        pc = add(pc, q[v as usize]);
    }
    let pc = scale(pc, 1.0 / h.palm.len() as f32);
    let name = |c: usize| base_name(&b.skel, h.fingers[c].joints[0]).to_string();
    let order = ["Index", "Middle", "Ring", "Pinky"];
    let find = |f: &str| (0..h.fingers.len()).find(|&c| name(c).starts_with(&format!("LeftHand{f}")));
    let chains: Vec<Option<usize>> = order.iter().map(|f| find(f)).collect();
    let verts = |c: usize| -> Vec<usize> {
        (0..b.wpos.len()).filter(|&v| h.label[v] == c as u32 && h.on_hand[v]).collect()
    };
    let (mut n, mut mn) = (0usize, f32::INFINITY);
    for (i, ci) in chains.iter().enumerate() {
        let Some(c) = *ci else { continue };
        let f = &h.fingers[c];
        if f.pts.len() < 3 {
            continue;
        }
        let mine = verts(c);
        let mut others = Vec::new();
        for j in [i.wrapping_sub(1), i + 1] {
            if let Some(Some(o)) = chains.get(j) {
                others.extend(verts(*o));
            }
        }
        if others.is_empty() {
            continue;
        }
        for &v in &mine {
            // Proximal or middle phalanx (axis position before the last joint).
            let (p0, p2) = (f.pts[0], f.pts[2]);
            let d = sub(p2, p0);
            let t = dot(sub(b.wpos[v], p0), d) / dot(d, d).max(1e-12);
            if !(0.0..=1.0).contains(&t) {
                continue;
            }
            // Its rest axis point on the phalanx it sits on.
            let seg = if t < 0.5 * (length(sub(f.pts[1], p0)) / length(d).max(1e-9)) { 0 } else { 1 };
            let (a, e) = (f.pts[seg], f.pts[seg + 1]);
            let de = sub(e, a);
            let ts = (dot(sub(b.wpos[v], a), de) / dot(de, de).max(1e-12)).clamp(0.0, 1.0);
            let axis_rest = add(a, scale(de, ts));
            // Facing, posed: the offset from the posed centroid of the
            // finger skin around that axis point, towards the palm.
            let off_rest = sub(b.wpos[v], axis_rest);
            let r = length(off_rest);
            if r <= 1e-6 {
                continue;
            }
            let mut cen = [0f32; 3];
            let mut k = 0usize;
            for &u in &mine {
                if length(sub(b.wpos[u], axis_rest)) < 1.5 * r {
                    cen = add(cen, q[u]);
                    k += 1;
                }
            }
            if k < 3 {
                continue;
            }
            let cen = scale(cen, 1.0 / k as f32);
            let off = sub(q[v], cen);
            let to_palm = sub(pc, cen);
            let (lo, lp) = (length(off), length(to_palm));
            if lo <= 1e-6 || lp <= 1e-6 || dot(off, to_palm) < 0.3 * lo * lp {
                continue;
            }
            let (mut d0, mut d1) = (f32::INFINITY, f32::INFINITY);
            for &u in &others {
                d0 = d0.min(length(sub(b.wpos[v], b.wpos[u])));
                d1 = d1.min(length(sub(q[v], q[u])));
            }
            if d0 < 3.0 * f.radius {
                mn = mn.min(1e3 * d1);
                n += (d1 < 0.5 * d0) as usize;
            }
        }
    }
    (n, if mn.is_finite() { mn } else { 0.0 })
}

/// Neighbour-finger gaps (crowding): for each pair of adjacent non-thumb
/// fingers, the smallest posed distance (mm) from the middle phalanx skin
/// (axis 0.2-0.8) of one to any skin of the other. (min over pairs, number
/// of pairs below half their rest gap.)
fn finger_gaps(b: &Body, h: &HandCtx, q: &[Point3]) -> (f32, usize) {
    let name = |c: usize| base_name(&b.skel, h.fingers[c].joints[0]).to_string();
    let order = ["Index", "Middle", "Ring", "Pinky"];
    let (mut mn, mut crowded) = (f32::INFINITY, 0usize);
    for side in ["Left", "Right"] {
        let find = |f: &str| {
            (0..h.fingers.len()).find(|&c| {
                let n = name(c);
                n.starts_with(&format!("{side}Hand{f}"))
            })
        };
        for w in order.windows(2) {
            let (Some(a), Some(c)) = (find(w[0]), find(w[1])) else {
                continue;
            };
            let f = &h.fingers[a];
            if f.pts.len() < 3 {
                continue;
            }
            let (p0, p1) = (f.pts[1], f.pts[2]);
            let d = sub(p1, p0);
            let l2 = dot(d, d).max(1e-12);
            let mid: Vec<usize> = (0..b.wpos.len())
                .filter(|&v| {
                    h.label[v] == a as u32 && h.on_hand[v] && {
                        let t = dot(sub(b.wpos[v], p0), d) / l2;
                        (0.2..=0.8).contains(&t)
                    }
                })
                .collect();
            let other: Vec<usize> = (0..b.wpos.len())
                .filter(|&v| h.label[v] == c as u32 && h.on_hand[v])
                .collect();
            if mid.is_empty() || other.is_empty() {
                continue;
            }
            let gap = |p: &[Point3]| {
                let mut g = f32::INFINITY;
                for &u in &mid {
                    for &v in &other {
                        g = g.min(length(sub(p[u], p[v])));
                    }
                }
                g
            };
            let (g0, g1) = (gap(&b.wpos), gap(q));
            mn = mn.min(1e3 * g1);
            crowded += (g1 < 0.5 * g0) as usize;
        }
    }
    (if mn.is_finite() { mn } else { 0.0 }, crowded)
}

fn left_phalanx(b: &Body, o: usize) -> bool {
    if o == usize::MAX {
        return false;
    }
    let nm = base_name(&b.skel, o);
    nm.starts_with("LeftHand") && nm != "LeftHand" && !nm.ends_with('1')
}

/// Fingertip through the hand (W6 `through_palm`): left finger vertices
/// (phalanx 2..4) behind the posed palm (LeftHand-owned skin), within
/// 15 mm of it. (count, max depth mm).
fn through_palm(b: &Body, h: &HandCtx, q: &[Point3]) -> (usize, f32) {
    if h.palm.is_empty() {
        return (0, 0.0);
    }
    let bvh = Bvh::from_indices(q, &h.palm);
    let (mut n, mut d) = (0usize, 0.0f32);
    for v in 0..q.len() {
        if !left_phalanx(b, b.owner[v]) {
            continue;
        }
        let Some(hit) = bvh.closest_point(q[v], 0.015 * 0.015) else {
            continue;
        };
        let t = &h.palm[3 * hit.tri as usize..3 * hit.tri as usize + 3];
        let nn = normalize(cross(
            sub(q[t[1] as usize], q[t[0] as usize]),
            sub(q[t[2] as usize], q[t[0] as usize]),
        ));
        let s = dot(sub(q[v], hit.point), nn);
        if s < -0.0005 && hit.bary.iter().all(|&x| x > 0.01) {
            n += 1;
            d = d.max(-s);
        }
    }
    (n, 1e3 * d)
}

/// Punch-through (W6 `punch_through`): left finger vertices whose segment
/// from their posed bone axis crosses the palm / proximal-phalanx skin an
/// odd number of times. (count, max mm past the crossing).
fn punch_through(
    b: &Body,
    h: &HandCtx,
    q: &[Point3],
    pose: &[Mat4],
    segs: &[(usize, Point3, Point3)],
) -> (usize, f32) {
    let skinned = |j: usize, p: Point3| {
        let m = mat4_mul(&pose[j], &b.skel.inverse_bind(j).unwrap());
        mat4_transform_point(&m, p)
    };
    let (mut cnt, mut worst) = (0usize, 0.0f32);
    for v in 0..q.len() {
        let o = b.owner[v];
        if !left_phalanx(b, o) {
            continue;
        }
        let Some(&(_, a, c)) = segs.iter().find(|s| s.0 == o) else {
            continue;
        };
        let (t, _) = seg_closest(a, c, b.wpos[v]);
        let axis = skinned(o, add(a, scale(sub(c, a), t)));
        let dir = sub(q[v], axis);
        let len = length(dir);
        if len <= 1e-6 {
            continue;
        }
        let (mut hits, mut last) = (0usize, 0.0f32);
        for tri in &h.wall {
            let (p0, p1, p2) = (q[tri[0] as usize], q[tri[1] as usize], q[tri[2] as usize]);
            let (e1, e2) = (sub(p1, p0), sub(p2, p0));
            let hh = cross(dir, e2);
            let det = dot(e1, hh);
            if det.abs() < 1e-14 {
                continue;
            }
            let s = sub(axis, p0);
            let u = dot(s, hh) / det;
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

// ------------------------------------------------------------ show-through

/// Rest half of a show-through metric: welded skin vertices under the base
/// layer at rest, and the cloth winding sign.
#[derive(Default)]
pub struct Under {
    mask: Vec<bool>,
    sgn: f32,
}

fn offset(bvh: &Bvh, idx: &[u32], p: &[Point3], x: Point3, r: f32) -> Option<f32> {
    let h = bvh.closest_point(x, r * r)?;
    let t = &idx[3 * h.tri as usize..3 * h.tri as usize + 3];
    let n = unit_normal(p, &[t[0], t[1], t[2]])?;
    Some(dot(sub(x, h.point), n))
}

fn under_of(b: &Body, region: &[bool], r: f32) -> Under {
    if b.base_tris.is_empty() {
        return Under::default();
    }
    let idx: Vec<u32> = b.base_tris.iter().flatten().copied().collect();
    let bvh = Bvh::from_indices(&b.pos, &idx);
    let offs: Vec<Option<f32>> = (0..b.wpos.len())
        .map(|v| {
            if region[v] {
                offset(&bvh, &idx, &b.pos, b.wpos[v], r)
            } else {
                None
            }
        })
        .collect();
    let neg = offs.iter().flatten().filter(|&&x| x < 0.0).count();
    let pn = offs.iter().flatten().filter(|&&x| x > 0.0).count();
    let sgn = if neg >= pn { 1.0 } else { -1.0 };
    Under {
        mask: offs
            .iter()
            .map(|o| o.is_some_and(|x| sgn * x < 0.0))
            .collect(),
        sgn,
    }
}

/// W6 `skin_through` rest half: arm skin (nearest an `Arm`/`ForeArm*` bone).
pub fn arm_under(b: &Body) -> Under {
    let region: Vec<bool> = (0..b.wpos.len())
        .map(|v| {
            let o = b.owner[v];
            let n = if o == usize::MAX {
                ""
            } else {
                base_name(&b.skel, o)
            };
            n.ends_with("Arm") || n.contains("ForeArm")
        })
        .collect();
    under_of(b, &region, 0.02)
}

/// W7 `through_region` rest half over `region`.
pub fn region_under(b: &Body, region: &[bool]) -> Under {
    under_of(b, region, 0.02)
}

/// Skin under the cloth at rest that is on its outer side when posed
/// (nearest posed cloth triangle within `r`). (vertices, area cm²).
fn through(
    b: &Body,
    u: &Under,
    ws: &[Point3],
    q: &[Point3],
    r: f32,
    area: Option<&[f32]>,
) -> (usize, f32) {
    if u.mask.is_empty() {
        return (0, 0.0);
    }
    let idx: Vec<u32> = b.base_tris.iter().flatten().copied().collect();
    let bvh = Bvh::from_indices(q, &idx);
    let (mut n, mut a) = (0usize, 0f32);
    for v in 0..ws.len() {
        if u.mask[v] && offset(&bvh, &idx, q, ws[v], r).is_some_and(|x| u.sgn * x > 0.0) {
            n += 1;
            if let Some(ar) = area {
                a += ar[v];
            }
        }
    }
    (n, 1e4 * a)
}

#[derive(Default, Clone, Copy)]
struct Cuff {
    poke: usize,
    pkmm: f32,
    flare: f32,
}

impl Cuff {
    fn worst(self, c: Cuff) -> Cuff {
        Cuff {
            poke: self.poke.max(c.poke),
            pkmm: self.pkmm.max(c.pkmm),
            flare: self.flare.max(c.flare),
        }
    }
}

/// Sleeve metrics for cloth vertices `gp` (rest) / `gq` (posed), `owner` the
/// rest owner joint per cloth vertex, against the posed skin BVH.
fn cuff_metrics(
    skel: &Skeleton,
    pose: &[Mat4],
    skin_bvh: &Bvh,
    rest_bvh: &Bvh,
    owner: &[usize],
    gp: &[Point3],
    gq: &[Point3],
) -> Cuff {
    let mut out = Cuff::default();
    for side in ["Left", "Right"] {
        let (Some(fa), Some(h)) = (
            find(skel, &format!("{side}ForeArm")),
            find(skel, &format!("{side}Hand")),
        ) else {
            continue;
        };
        let (e0, h0, e1, h1) = (jpos(skel, fa), jpos(skel, h), ppos(pose, fa), ppos(pose, h));
        let (pf, ph) = (format!("{side}ForeArm"), format!("{side}Hand"));
        for v in 0..gp.len() {
            let o = owner[v];
            if o == usize::MAX {
                continue;
            }
            let n = base_name(skel, o);
            if !(n.starts_with(&pf) || n.starts_with(&ph)) {
                continue;
            }
            if xfer::inside_by_rays(skin_bvh, gq[v]) && !xfer::inside_by_rays(rest_bvh, gp[v]) {
                out.poke += 1;
                let d = skin_bvh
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

// ------------------------------------------------------------ evaluation

/// Every selected metric of weights `w` (per input vertex) on `b`, with
/// hlab's shipped correctives on when `shipped`. `garment_w`: the garment
/// file's weights for this column (hlab's for A, transferred for B).
pub fn eval(
    b: &Body,
    w: &[Influences4],
    shipped: bool,
    poses: &[String],
    sel: &[String],
    garment_w: Option<&[Influences4]>,
    over: Option<&HashMap<String, Vec<Vec<Point3>>>>,
) -> BTreeMap<String, f64> {
    let mut out = BTreeMap::new();
    let ww: Vec<Influences4> = b.rep.iter().map(|&i| w[i]).collect();
    let segs = segments(&b.skel);
    let shipped = shipped && b.has_correctives();
    // `over`: a skinning source per pose and frame replacing the body's
    // (the `rebuilt` correctives mode).
    let bsrc = |pose: &str, k: usize| -> &[Point3] {
        match over {
            Some(m) => &m[pose][k],
            None => b.src(pose, k, shipped),
        }
    };
    let welded = |src: &[Point3]| -> Vec<Point3> { b.rep.iter().map(|&i| src[i]).collect() };
    for (group, pose) in GROUPS {
        if !poses.iter().any(|p| p == pose) {
            continue;
        }
        let want_g = |m: &str| {
            let n = format!("{group}.{m}");
            sel.iter().any(|s| selects(s, &n))
        };
        let frames = &b.frames[pose];
        if frames.is_empty() {
            continue;
        }
        let mut put = |m: &str, x: f64| {
            if want_g(m) {
                out.insert(format!("{group}.{m}"), x);
            }
        };
        match group {
            "grip" | "sfist" | "curl" => {
                if !HAND.iter().any(|m| want_g(m)) {
                    continue;
                }
                let (mut hw, mut kn, mut palm, mut punch) = (
                    Hand::default(),
                    f32::INFINITY,
                    (0usize, 0f32),
                    (0usize, 0f32),
                );
                for (k, p) in frames.iter().enumerate() {
                    let src = bsrc(pose, k);
                    let q = skin_lbs(&welded(src), &ww, &b.skel, p);
                    hw = hw.worst(hand_metrics(b, &b.hand, &ww, p, &q, &want_g));
                    if want_g("fist_min") {
                        let l = knuckle_ratio_src(&b.pos, src, w, &b.skel, "Left", p).0;
                        let r = knuckle_ratio_src(&b.pos, src, w, &b.skel, "Right", p).0;
                        kn = kn.min(l.min(r));
                    }
                    if want_g("palm_n") || want_g("palm_mm") {
                        let x = through_palm(b, &b.hand, &q);
                        if x.0 > palm.0 || (x.0 == palm.0 && x.1 > palm.1) {
                            palm = x;
                        }
                    }
                    if want_g("punch_n") || want_g("punch_mm") {
                        let x = punch_through(b, &b.hand, &q, p, &segs);
                        if x.0 > punch.0 || (x.0 == punch.0 && x.1 > punch.1) {
                            punch = x;
                        }
                    }
                }
                put("fist_min", kn as f64);
                put("leak", hw.leak as f64);
                put("leak_max", hw.leakmx as f64);
                put("flip", hw.flip as f64);
                put("crumple", hw.crum as f64);
                put("pen", hw.pen as f64);
                put("xpen", hw.xpen as f64);
                put("tip_mm", hw.tip as f64);
                put("estr", hw.estr as f64);
                put("crum_root", hw.crum_root as f64);
                put("fold", hw.fold as f64);
                put("fold_max", hw.fold_max as f64);
                put("round_min", hw.round_min as f64);
                put("flat_n", hw.flat_n as f64);
                put("gap_min", hw.gap_min as f64);
                put("gap_n", hw.gap_n as f64);
                put("spike_n", hw.spike_n as f64);
                put("spike_mm", hw.spike_mm as f64);
                put("spike_v", hw.spike_v as f64);
                put("spike_rest", hw.spike_rest as f64);
                put("spike_val", hw.spike_val as f64);
                put("ucrowd_n", hw.ucrowd_n as f64);
                put("ugap_min", hw.ugap_min as f64);
                put("palm_n", palm.0 as f64);
                put("palm_mm", palm.1 as f64);
                put("punch_n", punch.0 as f64);
                put("punch_mm", punch.1 as f64);
            }
            "overhead" => {
                if !OVERHEAD.iter().any(|m| want_g(m)) {
                    continue;
                }
                let skin_in: Vec<[u32; 3]> = b
                    .skin
                    .iter()
                    .map(|t| t.map(|v| b.rep[v as usize] as u32))
                    .collect();
                let mut area = vec![0f32; b.wpos.len()];
                for t in &b.skin {
                    let (_, a) = tri_normal(&b.wpos, t);
                    for &v in t {
                        area[v as usize] += a / 3.0;
                    }
                }
                let (mut ridge, mut rmax, mut umb, mut umbn, mut bal) =
                    (0usize, 0f32, 0f32, 0usize, 0f32);
                let (mut thn, mut tha, mut dv) = (0usize, 0f32, f64::NAN);
                for (k, p) in frames.iter().enumerate() {
                    let sp = bsrc(pose, k);
                    let ws = skin_lbs(&welded(sp), &ww, &b.skel, p);
                    if want_g("ridge") || want_g("ridge_max") {
                        let (m, n) =
                            crease(&b.skin, &b.skin_pairs, &b.wpos, &ws, &b.reg.shoulder, 40.0);
                        ridge = ridge.max(n);
                        rmax = rmax.max(m);
                    }
                    if want_g("umb") || want_g("umb_n") {
                        let (m, n) = umbrella_fins(&b.ring, &b.wpos, &ws, &b.reg.shoulder);
                        umb = umb.max(m);
                        umbn = umbn.max(n);
                    }
                    if want_g("armpit_n") || want_g("armpit_cm2") {
                        let q = skin_lbs(sp, w, &b.skel, p);
                        let (n, a) = through(b, &b.shoulder_under, &ws, &q, 0.03, Some(&area));
                        if n > thn {
                            thn = n;
                            tha = a;
                        }
                    }
                    if want_g("balloon_mm") {
                        for side in ["Left", "Right"] {
                            bal = bal.max(shoulder_balloon_src(&b.pos, sp, w, &b.skel, side, p).0);
                        }
                    }
                    if want_g("dv_pct") {
                        let v = 100.0 * volume_change_src(&b.pos, sp, &skin_in, w, &b.skel, p);
                        if dv.is_nan() || v.abs() > dv.abs() {
                            dv = v;
                        }
                    }
                }
                put("ridge", ridge as f64);
                put("ridge_max", rmax as f64);
                put("umb", umb as f64);
                put("umb_n", umbn as f64);
                put("armpit_n", thn as f64);
                put("armpit_cm2", tha as f64);
                put("balloon_mm", 1e3 * bal as f64);
                put("dv_pct", dv);
            }
            "twist" => {
                if !TWIST.iter().any(|m| want_g(m)) {
                    continue;
                }
                let bp: Vec<Point3> = b.base_verts.iter().map(|&v| b.pos[v]).collect();
                let bowner = nearest_owner(&bp, &segs);
                let skin_in: Vec<[u32; 3]> = b
                    .skin
                    .iter()
                    .map(|t| t.map(|v| b.rep[v as usize] as u32))
                    .collect();
                let (mut kink, mut kmax, mut skink, mut skmax) = (0usize, 0f32, 0usize, 0f32);
                let (mut thru, mut athru, mut cuff, mut sec) =
                    (0usize, 0usize, Cuff::default(), f32::INFINITY);
                for (k, p) in frames.iter().enumerate() {
                    let sp = bsrc(pose, k);
                    let ws = skin_lbs(&welded(sp), &ww, &b.skel, p);
                    let q = skin_lbs(sp, w, &b.skel, p);
                    if want_g("kink") || want_g("kink_max") {
                        let (m, n) =
                            crease(&b.base_tris, &b.base_pairs, &b.pos, &q, &b.base_wrist, 30.0);
                        kink = kink.max(n);
                        kmax = kmax.max(m);
                    }
                    if want_g("skin_kink") || want_g("skin_kink_max") {
                        let (m, n) =
                            crease(&b.skin, &b.skin_pairs, &b.wpos, &ws, &b.reg.wrist, 30.0);
                        skink = skink.max(n);
                        skmax = skmax.max(m);
                    }
                    if want_g("sleeve_through") {
                        thru = thru.max(through(b, &b.forearm_under, &ws, &q, 0.03, None).0);
                    }
                    if want_g("arm_through") {
                        athru = athru.max(through(b, &b.arm_under, &ws, &q, 0.02, None).0);
                    }
                    if want_g("poke") || want_g("poke_mm") || want_g("flare") {
                        let bq: Vec<Point3> = b.base_verts.iter().map(|&v| q[v]).collect();
                        let sb = Bvh::from_indices(&ws, &b.sidx);
                        cuff = cuff.worst(cuff_metrics(
                            &b.skel,
                            p,
                            &sb,
                            &b.rest_bvh,
                            &bowner,
                            &bp,
                            &bq,
                        ));
                    }
                    if want_g("section_min") {
                        for side in ["Left", "Right"] {
                            sec = sec.min(forearm_section_ratio_src(
                                &b.pos, sp, &skin_in, w, &b.skel, side, p,
                            ));
                        }
                    }
                }
                put("kink", kink as f64);
                put("kink_max", kmax as f64);
                put("skin_kink", skink as f64);
                put("skin_kink_max", skmax as f64);
                put("sleeve_through", thru as f64);
                put("arm_through", athru as f64);
                put("poke", cuff.poke as f64);
                put("poke_mm", cuff.pkmm as f64);
                put("flare", cuff.flare as f64);
                put("section_min", sec as f64);
            }
            "garment" => {
                let (Some(g), Some(gw)) = (&b.garment, garment_w) else {
                    continue;
                };
                if !GARMENT.iter().any(|m| want_g(m)) {
                    continue;
                }
                let gowner = nearest_owner(&g.pos, &segs);
                let mut c = Cuff::default();
                for (k, p) in frames.iter().enumerate() {
                    let sp = bsrc(pose, k);
                    let ws = skin_lbs(&welded(sp), &ww, &b.skel, p);
                    let sb = Bvh::from_indices(&ws, &b.sidx);
                    let gq = skin_lbs(&g.pos, gw, &b.skel, p);
                    c = c.worst(cuff_metrics(
                        &b.skel,
                        p,
                        &sb,
                        &b.rest_bvh,
                        &gowner,
                        &g.pos,
                        &gq,
                    ));
                }
                put("poke", c.poke as f64);
                put("poke_mm", c.pkmm as f64);
                put("flare", c.flare as f64);
            }
            _ => {}
        }
    }
    out
}
