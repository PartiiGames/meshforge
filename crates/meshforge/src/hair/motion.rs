//! Cards in motion: verlet chains driven by a head clip (see
//! [`physics`](super::physics)), the cards skinned to them, and the
//! mid-run clump flare metric.
//!
//! Each `hair_{k}_{i}` bone follows its chain: rotated by the shortest arc
//! from its bind direction (carried by the head) to the simulated segment,
//! and placed on the simulated joint. The head bone follows the head pose;
//! any other bone follows the body pose. Vertices are skinned linearly.
//!
//! **Flare**: during steady running, every moving vertex's displacement
//! in the head's frame (from the pose just before the run) is compared
//! with the mean
//! displacement of the nearby vertices of *other* cards. Cards that move
//! as one mass score low; a clump that swings off on its own (a stiff
//! card bound to a different chain than its neighbours) scores high.

use super::geom::{dist, Grid};
use super::metrics::card_ids;
use super::physics::{rotate, Colliders, HeadClip, PhysicsOptions, PhysicsReport, Pose};
use super::rig::chains_of;
use crate::math::{add, cross, dot, length, normalize, scale, sub, Point3, Vec3};
use crate::skin::Skeleton;

/// The chains of a skeleton for simulation and skinning.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ChainRig {
    /// Head bone index (`u16::MAX`: none).
    pub head: u16,
    /// Per chain: its bones, root first.
    pub bones: Vec<Vec<u16>>,
    /// Per chain: bind joint positions, then a tip one segment past the
    /// last joint (the simulated polyline).
    pub bind: Vec<Vec<Point3>>,
    /// Per bone: true when it is the head bone or below it (and not a
    /// chain bone), so it follows the head pose.
    pub follows_head: Vec<bool>,
}

impl ChainRig {
    /// Chains (`hair_{k}_{i}`, in k order) and the head bone (`head_name`,
    /// else the first bone whose name ends in "head") of `sk`.
    pub fn from_skeleton(sk: &Skeleton, head_name: &str) -> ChainRig {
        let head = sk
            .find(head_name)
            .or_else(|| sk.bones.iter().position(|b| b.name.to_ascii_lowercase().ends_with("head")).map(|i| i as u16))
            .unwrap_or(u16::MAX);
        let mut rig = ChainRig {
            head,
            ..Default::default()
        };
        for (_, v) in chains_of(sk) {
            let mut l: Vec<Point3> = v.iter().map(|x| x.2).collect();
            if l.len() >= 2 {
                let (a, b) = (l[l.len() - 2], l[l.len() - 1]);
                l.push([2.0 * b[0] - a[0], 2.0 * b[1] - a[1], 2.0 * b[2] - a[2]]);
                rig.bones.push(v.iter().map(|x| x.1).collect());
                rig.bind.push(l);
            }
        }
        let chain_bone: Vec<bool> = {
            let mut c = vec![false; sk.bones.len()];
            for b in rig.bones.iter().flatten() {
                c[*b as usize] = true;
            }
            c
        };
        let mut fh = vec![false; sk.bones.len()];
        for (i, b) in sk.bones.iter().enumerate() {
            if i as u16 == head {
                fh[i] = true;
            } else if let Some(p) = b.parent {
                fh[i] = fh[p as usize] && !chain_bone[i];
            }
        }
        rig.follows_head = fh;
        rig
    }
}

/// Shortest-arc rotation (unit quaternion xyzw) taking unit `a` to unit `b`.
fn arc(a: Vec3, b: Vec3) -> [f32; 4] {
    let d = dot(a, b);
    if d < -0.999_999 {
        let mut ax = cross([1.0, 0.0, 0.0], a);
        if length(ax) < 1e-4 {
            ax = cross([0.0, 1.0, 0.0], a);
        }
        let ax = normalize(ax);
        return [ax[0], ax[1], ax[2], 0.0];
    }
    let c = cross(a, b);
    let q = [c[0], c[1], c[2], 1.0 + d];
    let l = q.iter().map(|v| v * v).sum::<f32>().sqrt().max(1e-12);
    q.map(|v| v / l)
}

fn qmul(a: [f32; 4], b: [f32; 4]) -> [f32; 4] {
    [
        a[3] * b[0] + a[0] * b[3] + a[1] * b[2] - a[2] * b[1],
        a[3] * b[1] - a[0] * b[2] + a[1] * b[3] + a[2] * b[0],
        a[3] * b[2] + a[0] * b[1] - a[1] * b[0] + a[2] * b[3],
        a[3] * b[3] - a[0] * b[0] - a[1] * b[1] - a[2] * b[2],
    ]
}

/// A rigid bone transform `p -> rot * p + t`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct BoneXf {
    /// Rotation, xyzw.
    pub rot: [f32; 4],
    /// Translation.
    pub t: Vec3,
}

impl BoneXf {
    fn of_pose(p: &Pose) -> BoneXf {
        // pivot + R (x - pivot) + tr = R x + (pivot - R pivot + tr)
        BoneXf {
            rot: p.rot,
            t: add(sub(p.pivot, rotate(p.rot, p.pivot)), p.translation),
        }
    }
    /// Applies the transform.
    pub fn apply(&self, p: Point3) -> Point3 {
        add(rotate(self.rot, p), self.t)
    }
}

/// Bone transforms of one frame: chain bones from the simulated particles
/// (`x[chain][particle]`), the head bone (and bones under it) from `head`,
/// every other bone from `body` (identity when `None`).
pub fn bone_transforms(rig: &ChainRig, nbones: usize, x: &[Vec<Point3>], head: &Pose, body: Option<&Pose>) -> Vec<BoneXf> {
    let hx = BoneXf::of_pose(head);
    let bx = body.map(BoneXf::of_pose).unwrap_or(BoneXf { rot: [0.0, 0.0, 0.0, 1.0], t: [0.0; 3] });
    let mut out: Vec<BoneXf> = (0..nbones)
        .map(|i| if rig.follows_head.get(i).copied().unwrap_or(false) { hx } else { bx })
        .collect();
    for (ci, bones) in rig.bones.iter().enumerate() {
        let (Some(bind), Some(xs)) = (rig.bind.get(ci), x.get(ci)) else { continue };
        for (i, &b) in bones.iter().enumerate() {
            if i + 1 >= bind.len() || i + 1 >= xs.len() {
                break;
            }
            let bdir = normalize(rotate(head.rot, sub(bind[i + 1], bind[i])));
            let cdir = normalize(sub(xs[i + 1], xs[i]));
            let rot = qmul(arc(bdir, cdir), head.rot);
            let t = sub(xs[i], rotate(rot, bind[i]));
            if (b as usize) < out.len() {
                out[b as usize] = BoneXf { rot, t };
            }
        }
    }
    out
}

/// Linear blend skinning of bind positions.
pub fn skin(pos: &[Point3], weights: &[([u16; 4], [f32; 4])], xf: &[BoneXf]) -> Vec<Point3> {
    pos.iter()
        .enumerate()
        .map(|(v, &p)| {
            let (j, w) = weights.get(v).copied().unwrap_or(([0; 4], [1.0, 0.0, 0.0, 0.0]));
            let mut acc = [0.0f32; 3];
            let mut tot = 0.0;
            for k in 0..4 {
                if w[k] <= 0.0 {
                    continue;
                }
                if let Some(x) = xf.get(j[k] as usize) {
                    acc = add(acc, scale(x.apply(p), w[k]));
                    tot += w[k];
                }
            }
            if tot > 0.0 {
                scale(acc, 1.0 / tot)
            } else {
                p
            }
        })
        .collect()
}

/// Mid-run flare report.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct FlareReport {
    /// Cards with moving vertices.
    pub cards: u32,
    /// Moving vertices measured.
    pub vertices: u32,
    /// Frames measured.
    pub frames: u32,
    /// Mean relative displacement (vertex vs its neighbours on other
    /// cards), mm.
    pub mean_mm: f32,
    /// 95th percentile, mm.
    pub p95_mm: f32,
    /// Largest, mm.
    pub max_mm: f32,
    /// Cards whose mean relative displacement exceeds the bound on any
    /// measured frame.
    pub flared_cards: u32,
    /// The bound, mm.
    pub bound_mm: f32,
    /// The worst vertices (largest relative displacement over the frames,
    /// one entry per vertex, largest first): where the max comes from.
    pub worst: Vec<FlareOutlier>,
    /// Breakdown (diagnostics): (group, samples, p95 mm), by rest height in
    /// 40 mm bands ("y<mm>") and by the share of moving neighbours ("nbm<0..4>").
    pub groups: Vec<(String, u32, f32)>,
}

/// One vertex behind the flare max.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct FlareOutlier {
    /// Vertex index.
    pub vertex: u32,
    /// Its card (connected component) id.
    pub card: u32,
    /// Index into the measured frames.
    pub frame: u32,
    /// Relative displacement, mm.
    pub mm: f32,
    /// Its own displacement, mm.
    pub own_mm: f32,
    /// Its neighbours' mean displacement, mm.
    pub nb_mm: f32,
    /// Neighbours used, and how many of them move (bound to chains).
    pub neighbours: u32,
    /// Moving neighbours.
    pub moving_neighbours: u32,
    /// Rest position (head frame), m.
    pub rest: Point3,
}

/// How many outliers a [`FlareReport`] keeps.
pub const FLARE_WORST: usize = 12;

/// Flare of the cards over `frames` (skinned positions per frame) against
/// `rest` (the positions just before the run): see the module docs.
/// `moving[v]` marks vertices bound to chains; neighbours are other cards'
/// vertices within `radius` at rest (the nearest 12).
pub fn flare(rest: &[Point3], tris: &[[u32; 3]], moving: &[bool], frames: &[Vec<Point3>], radius: f32, bound: f32) -> FlareReport {
    let (ids, ncards) = card_ids(rest.len(), tris);
    let mut vcard = vec![u32::MAX; rest.len()];
    for (t, &id) in tris.iter().zip(&ids) {
        for &v in t {
            vcard[v as usize] = id;
        }
    }
    let verts: Vec<usize> = (0..rest.len()).filter(|&v| moving.get(v).copied().unwrap_or(false) && vcard[v] != u32::MAX).collect();
    let boxes: Vec<(Point3, Point3)> = rest.iter().map(|p| (*p, *p)).collect();
    let grid = Grid::build(&boxes, radius);
    let mut buf = Vec::new();
    let nb: Vec<Vec<u32>> = verts
        .iter()
        .map(|&v| {
            let p = rest[v];
            grid.query(sub(p, [radius; 3]), add(p, [radius; 3]), &mut buf);
            let mut c: Vec<(f32, u32)> = buf
                .iter()
                .filter(|&&u| vcard[u as usize] != vcard[v] && vcard[u as usize] != u32::MAX)
                .map(|&u| (dist(rest[u as usize], p), u))
                .filter(|x| x.0 <= radius)
                .collect();
            c.sort_by(|a, b| a.0.partial_cmp(&b.0).unwrap_or(std::cmp::Ordering::Equal).then(a.1.cmp(&b.1)));
            c.truncate(12);
            c.into_iter().map(|x| x.1).collect()
        })
        .collect();
    let mut all: Vec<f32> = Vec::new();
    let mut grp: std::collections::BTreeMap<String, Vec<f32>> = std::collections::BTreeMap::new();
    let gkeys: Vec<[String; 2]> = verts
        .iter()
        .enumerate()
        .map(|(k, &v)| {
            let n = nb[k].len().max(1);
            let m = nb[k].iter().filter(|&&u| moving.get(u as usize).copied().unwrap_or(false)).count();
            [format!("y{}", ((rest[v][1] * 1e3 / 40.0).floor() as i32) * 40), format!("nbm{}", (4 * m) / n)]
        })
        .collect();
    // Per measured vertex: its worst (mm, frame, own, nb mean).
    let mut vworst: Vec<(f32, u32, f32, f32)> = vec![(0.0, 0, 0.0, 0.0); verts.len()];
    let mut card_worst = vec![0.0f32; ncards as usize];
    let mut card_moving = vec![false; ncards as usize];
    for &v in &verts {
        card_moving[vcard[v] as usize] = true;
    }
    for (fi, f) in frames.iter().enumerate() {
        let mut sum = vec![0.0f64; ncards as usize];
        let mut cnt = vec![0u32; ncards as usize];
        for (k, &v) in verts.iter().enumerate() {
            if nb[k].is_empty() {
                continue;
            }
            let d = sub(f[v], rest[v]);
            let mut m = [0.0f32; 3];
            for &u in &nb[k] {
                m = add(m, sub(f[u as usize], rest[u as usize]));
            }
            m = scale(m, 1.0 / nb[k].len() as f32);
            let r = length(sub(d, m));
            all.push(r);
            for g in &gkeys[k] {
                grp.entry(g.clone()).or_default().push(r);
            }
            // Own motion by height ("dy<mm>"): how far the hair moves at
            // all, to compare against the bake's per-band motion.
            grp.entry(format!("d{}", gkeys[k][0])).or_default().push(length(d));
            if r > vworst[k].0 {
                vworst[k] = (r, fi as u32, length(d), length(m));
            }
            let c = vcard[v] as usize;
            sum[c] += r as f64;
            cnt[c] += 1;
        }
        for c in 0..ncards as usize {
            if cnt[c] > 0 {
                card_worst[c] = card_worst[c].max((sum[c] / cnt[c] as f64) as f32);
            }
        }
    }
    let mut order: Vec<usize> = (0..verts.len()).filter(|&k| vworst[k].0 > 0.0).collect();
    order.sort_by(|&a, &b| vworst[b].0.partial_cmp(&vworst[a].0).unwrap_or(std::cmp::Ordering::Equal).then(a.cmp(&b)));
    order.truncate(FLARE_WORST);
    let is_moving = |u: u32| moving.get(u as usize).copied().unwrap_or(false);
    let worst = order
        .into_iter()
        .map(|k| {
            let v = verts[k];
            let (mm, frame, own, nbm) = vworst[k];
            FlareOutlier {
                vertex: v as u32,
                card: vcard[v],
                frame,
                mm: mm * 1e3,
                own_mm: own * 1e3,
                nb_mm: nbm * 1e3,
                neighbours: nb[k].len() as u32,
                moving_neighbours: nb[k].iter().filter(|&&u| is_moving(u)).count() as u32,
                rest: rest[v],
            }
        })
        .collect();
    let mean = if all.is_empty() { 0.0 } else { all.iter().map(|&x| x as f64).sum::<f64>() / all.len() as f64 };
    all.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
    FlareReport {
        cards: card_moving.iter().filter(|&&m| m).count() as u32,
        vertices: verts.len() as u32,
        frames: frames.len() as u32,
        mean_mm: mean as f32 * 1e3,
        p95_mm: all.get((all.len() * 95 / 100).min(all.len().saturating_sub(1))).copied().unwrap_or(0.0) * 1e3,
        max_mm: all.last().copied().unwrap_or(0.0) * 1e3,
        flared_cards: card_worst.iter().filter(|&&w| w > bound).count() as u32,
        bound_mm: bound * 1e3,
        worst,
        groups: grp
            .into_iter()
            .map(|(g, mut x)| {
                x.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
                let p = x[(x.len() * 95 / 100).min(x.len() - 1)] * 1e3;
                (g, x.len() as u32, p)
            })
            .collect(),
    }
}

/// One card set run through a clip: the physics report, the flare, and the
/// skinned positions of the frames asked for.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct RunResult {
    /// Chain stability over the clip.
    pub physics: PhysicsReport,
    /// Mid-run flare (steady running frames).
    pub flare: FlareReport,
    /// Skinned positions at `keep_frames`.
    pub kept: Vec<(usize, Vec<Point3>)>,
    /// Vertices that leave their card's reach (over the window and the
    /// kept frames).
    pub excursion: Excursion,
}

/// How far skinned vertices stray from where the head alone would carry
/// them. A vertex can swing at most about its card's own size; anything
/// past `reach + margin` is a broken transform, not hair motion.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Excursion {
    /// Frames checked.
    pub frames: u32,
    /// Vertex-frames past their card's reach plus the margin.
    pub over: u32,
    /// Worst (displacement - reach), mm (negative: all inside).
    pub max_over_mm: f32,
    /// The worst vertex.
    pub vertex: u32,
    /// Its frame.
    pub frame: u32,
    /// Its displacement from the head-carried bind position, mm.
    pub disp_mm: f32,
    /// Its card's reach, mm.
    pub reach_mm: f32,
    /// Vertices weighted to a bone the rig does not have (skinning drops
    /// those influences; with no other, the vertex stays at its bind
    /// position while the head moves on).
    pub unbound: u32,
}

/// Checks `frames` (frame index, skinned positions) against the bind
/// positions carried rigidly by the head pose of that frame. A vertex's
/// reach is its card's bounding-box diagonal; `margin` is added on top.
pub fn excursion(pos: &[Point3], tris: &[[u32; 3]], clip: &HeadClip, frames: &[(usize, Vec<Point3>)], margin: f32) -> Excursion {
    let (ids, ncards) = card_ids(pos.len(), tris);
    let mut vcard = vec![u32::MAX; pos.len()];
    for (t, &id) in tris.iter().zip(&ids) {
        for &v in t {
            vcard[v as usize] = id;
        }
    }
    let mut lo = vec![[f32::INFINITY; 3]; ncards as usize];
    let mut hi = vec![[f32::NEG_INFINITY; 3]; ncards as usize];
    for (v, p) in pos.iter().enumerate() {
        let c = vcard[v];
        if c == u32::MAX {
            continue;
        }
        for k in 0..3 {
            lo[c as usize][k] = lo[c as usize][k].min(p[k]);
            hi[c as usize][k] = hi[c as usize][k].max(p[k]);
        }
    }
    let reach: Vec<f32> = lo.iter().zip(&hi).map(|(a, b)| length(sub(*b, *a))).collect();
    let mut e = Excursion { frames: frames.len() as u32, max_over_mm: f32::NEG_INFINITY, ..Default::default() };
    for (f, ps) in frames {
        let Some(pose) = clip.frames.get(*f) else { continue };
        let hx = BoneXf::of_pose(pose);
        for (v, (p, q)) in pos.iter().zip(ps).enumerate() {
            let r = if vcard[v] == u32::MAX { 0.0 } else { reach[vcard[v] as usize] };
            let d = length(sub(*q, hx.apply(*p)));
            let d = if d.is_finite() { d } else { f32::INFINITY };
            let o = d - r;
            if o > margin {
                e.over += 1;
            }
            if o > e.max_over_mm * 1e-3 || (o.is_infinite() && !e.max_over_mm.is_infinite()) {
                e.max_over_mm = o * 1e3;
                e.vertex = v as u32;
                e.frame = *f as u32;
                e.disp_mm = d * 1e3;
                e.reach_mm = r * 1e3;
            }
        }
    }
    if !e.max_over_mm.is_finite() && e.over == 0 {
        e.max_over_mm = 0.0;
    }
    e
}

/// Simulates `rig`'s chains over `clip`, skins the cards (bind positions,
/// 4 weights per vertex) and measures the flare over `window` (every
/// `step`-th frame) against the frame before it starts. `keep_frames` are
/// returned skinned (for renders).
#[allow(clippy::too_many_arguments)]
pub fn run_cards(
    rig: &ChainRig,
    nbones: usize,
    pos: &[Point3],
    tris: &[[u32; 3]],
    weights: &[([u16; 4], [f32; 4])],
    colliders: &Colliders,
    clip: &HeadClip,
    opts: &PhysicsOptions,
    window: std::ops::Range<usize>,
    step: usize,
    keep_frames: &[usize],
) -> RunResult {
    let (physics, traced) = super::physics::simulate_traced(&rig.bind, colliders, clip, opts, true);
    let at = |f: usize| -> Vec<Point3> {
        let x: &[Vec<Point3>] = traced.get(f).map(|v| v.as_slice()).unwrap_or(&[]);
        let xf = bone_transforms(rig, nbones, x, &clip.frames[f], clip.body.get(f));
        skin(pos, weights, &xf)
    };
    let moving: Vec<bool> = weights
        .iter()
        .map(|(j, w)| (0..4).any(|k| w[k] > 0.05 && rig.bones.iter().any(|c| c.contains(&j[k]))))
        .collect();
    let mut flare_r = FlareReport::default();
    if !clip.frames.is_empty() && !traced.is_empty() && window.start > 0 && window.start < window.end {
        // In the head's frame: the head's own turn and lean would otherwise
        // count as flare wherever a vertex's neighbours lie to one side.
        let local = |f: usize| -> Vec<Point3> {
            let h = BoneXf::of_pose(&clip.frames[f]);
            let q = [-h.rot[0], -h.rot[1], -h.rot[2], h.rot[3]];
            at(f).into_iter().map(|p| rotate(q, sub(p, h.t))).collect()
        };
        let rest = local(window.start - 1);
        let frames: Vec<Vec<Point3>> = window.clone().step_by(step.max(1)).filter(|&f| f < clip.frames.len()).map(local).collect();
        flare_r = flare(&rest, tris, &moving, &frames, 0.015, 0.02);
    }
    let kept: Vec<(usize, Vec<Point3>)> = keep_frames
        .iter()
        .filter(|&&f| f < clip.frames.len())
        .map(|&f| {
            if traced.is_empty() {
                let xf = bone_transforms(rig, nbones, &[], &clip.frames[f], clip.body.get(f));
                (f, skin(pos, weights, &xf))
            } else {
                (f, at(f))
            }
        })
        .collect();
    let mut checked: Vec<(usize, Vec<Point3>)> = Vec::new();
    if !traced.is_empty() {
        for f in window.clone().filter(|&f| f < clip.frames.len()) {
            checked.push((f, at(f)));
        }
    }
    checked.extend(kept.iter().cloned());
    let mut excursion = excursion(pos, tris, clip, &checked, 0.03);
    excursion.unbound = weights.iter().filter(|(j, w)| (0..4).any(|k| w[k] > 0.0 && j[k] as usize >= nbones)).count() as u32;
    RunResult {
        physics,
        flare: flare_r,
        kept,
        excursion,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::math::mat4_from_trs;

    fn rig2() -> (Skeleton, ChainRig) {
        let mut sk = Skeleton::with_root("Root");
        let tr = |p: Point3| mat4_from_trs(p, [0.0, 0.0, 0.0, 1.0], [1.0; 3]);
        let head = sk.add_bone("Head", Some(0), tr([0.0, 1.5, 0.0])).unwrap();
        for k in 0..2u32 {
            let x = if k == 0 { -0.05 } else { 0.05 };
            let mut parent = head;
            for i in 0..3u32 {
                parent = sk.add_bone(&format!("hair_{k}_{i}"), Some(parent), tr([x, 1.6 - 0.1 * i as f32, -0.1])).unwrap();
            }
        }
        let r = ChainRig::from_skeleton(&sk, "Head");
        (sk, r)
    }

    #[test]
    fn bind_pose_skins_to_itself() {
        let (sk, rig) = rig2();
        assert_eq!(rig.bones.len(), 2);
        assert_eq!(rig.bind[0].len(), 4);
        let still = Pose { rot: [0.0, 0.0, 0.0, 1.0], translation: [0.0; 3], pivot: [0.0, 1.5, 0.0] };
        let xf = bone_transforms(&rig, sk.bones.len(), &rig.bind, &still, None);
        let pos = vec![[-0.05, 1.45, -0.1], [0.05, 1.42, -0.1], [0.0, 1.7, 0.0]];
        let w = vec![([2, 3, 0, 0], [0.5, 0.5, 0.0, 0.0]), ([6, 0, 0, 0], [1.0, 0.0, 0.0, 0.0]), ([1, 0, 0, 0], [1.0, 0.0, 0.0, 0.0])];
        let out = skin(&pos, &w, &xf);
        for (a, b) in pos.iter().zip(&out) {
            assert!(dist(*a, *b) < 1e-5, "{a:?} {b:?}");
        }
    }

    #[test]
    fn flare_flags_the_card_that_moves_alone() {
        // Three parallel cards; in the frame, cards 0 and 1 shift together
        // and card 2 swings 5 cm.
        let mut pos = Vec::new();
        let mut tris = Vec::new();
        for c in 0..3 {
            let x = c as f32 * 0.01;
            let b = pos.len() as u32;
            pos.extend([[x, 0.0, 0.0], [x + 0.004, 0.0, 0.0], [x, -0.05, 0.0], [x + 0.004, -0.05, 0.0]]);
            tris.extend([[b, b + 1, b + 2], [b + 1, b + 3, b + 2]]);
        }
        let moving = vec![true; pos.len()];
        let mut f = pos.clone();
        for (v, p) in f.iter_mut().enumerate() {
            p[2] += if v >= 8 { 0.05 } else { 0.01 };
        }
        let r = flare(&pos, &tris, &moving, &[f], 0.015, 0.02);
        assert_eq!(r.cards, 3);
        assert_eq!(r.flared_cards, 1, "{r:?}");
        assert!(r.max_mm > 30.0, "{r:?}");
        // Moving together: no flare.
        let g: Vec<Point3> = pos.iter().map(|p| [p[0], p[1], p[2] + 0.03]).collect();
        let r = flare(&pos, &tris, &moving, &[g], 0.015, 0.02);
        assert_eq!(r.flared_cards, 0);
        assert!(r.max_mm < 1e-3, "{r:?}");
    }
}
