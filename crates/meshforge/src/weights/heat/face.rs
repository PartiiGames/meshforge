//! Face pass (design §19): the jaw owns the lower lip, the chin and the jaw
//! line, the rest of the face stays on the head, and the neck keeps off
//! the face (hlab's head-down fold report, 2026-12-02).
//!
//! Why a pass and not the heat solve: hlab's `Jaw` joint (MakeHuman's
//! placement) sits in the middle of the head, 4 cm below the eyes and 2 cm
//! in front of `Head`, and has no tip joint, so its bone is a stub of a few
//! millimetres pointing wherever `Head → Jaw` points. Every face vertex is
//! 7–11 cm from both the jaw stub and the head bone (which runs up the back
//! of the skull), so under [BP07]'s `H = 1/d²` heat gives the jaw a blob in
//! the middle of the face (0.1–0.25 on the nose, the upper lip and the
//! cheeks) and almost nothing on the chin (0–0.1, where MakeHuman's artist
//! weights have 0.8–0.9). The face is also weakly pinned compared with the
//! neck (5 cm from its bones), so the neck's heat reaches the whole face
//! (0.1–0.3 neck weight up to the eyes). MakeHuman's face is rigid: `Head`
//! 1.0 down to the lip seam, `Jaw` 0.8–0.9 on the lower lip and the chin,
//! rising from the mouth corners down the cheek to the jaw line, and the
//! neck only below the jaw. `Jaw` is a child of `Head`, so its share only
//! matters when the jaw opens; the neck share on the face matters in every
//! head pose (hlab's "head down forward" bends the neck 20° and the head
//! 15°: the eye corner folded 84° on the athlete with 0.12 neck weight).
//!
//! Landmarks: the eye joints give the interocular distance `E` (the unit of
//! every constant below) and the hint for the lip seam, found the way
//! [`crate::face`]'s mouth detector does (written here again so the weights
//! build does not need the `face` feature): within `SEAM_R·E` of a point
//! `SEAM_Y·E` below the eyes on the front of the face, body vertices closer
//! than `EPS·E` to each other but more than `GEO_RATIO` times that plus
//! `GEO_SLACK·E` apart over the surface are the lips touching. Their mean is
//! the seam `M`. With no contact (an open mouth, a head without a mouth
//! slit), `M` is the hint itself.
//!
//! The rule, for a body row at `p` (glTF +Y up, +Z front, as the other
//! passes): `T` is its share of the head's joints (`Head` and every
//! deforming joint under it), `N` the rest (the neck, the spine, the
//! shoulders), `back = M_z − p_z` its depth behind the seam, and
//! `q = 1 − smoothstep((back − Z0·E) / ((Z1 − Z0)·E))` fades the pass out
//! towards the ears, so the back of the head and the nape keep their heat
//! rows (rows with `q = 0` are not written).
//! - Spine under the jaw: the share of joints outside the head and the
//!   neck chain (the joints named `*neck*` under `Head`) moves to the neck
//!   chain by `q·smoothstep((T − ST0) / (ST1 − ST0))`. The top spine bone
//!   ends at the neck's root, so heat gives it 0.2–0.5 on the throat under
//!   the chin on some bodies (person-1113-01, the baseline man), and in a
//!   head bend that row stays with the chest while its neighbours turn with
//!   the head. Fading by the head's share instead of by height keeps the
//!   change where the head's own heat already is: rows without head weight
//!   (the neck's root, the chest) are never read. Rows without a neck chain
//!   joint take it on the chain's top joint.
//! - Neck: `N` is scaled by `1 − q·max(g, h)`, where
//!   `g = smoothstep((p_y − M_y + GD·E) / (GW·E))` takes it off the lips and
//!   everything above them (the mouth's inside too), and
//!   `h = smoothstep((T − T0) / (T1 − T0))` wherever the head already holds
//!   most of the row (the chin's front, the cheeks, the jaw line). Under the
//!   jaw, where the head holds less, the heat blend stays. What the neck
//!   loses goes to the head's share.
//! - Jaw: of the (new) head share, the jaw (with its children) gets
//!   `R·q·(a·smoothstep(b / (L0·E)) + (1 − a)·smoothstep(b / L))` and the rest
//!   of the head the remainder, each group keeping its own proportions.
//!   `b = (M_y − p_y) − S·e` is how far below the mouth line `p` lies, where
//!   `e = max(0, |p_x − M_x| − H·E)` is the lateral offset beyond the mouth
//!   corners: the line runs level between the corners and rises at slope
//!   `S` beyond them, along the cheek. The first term is a step of a few
//!   millimetres at the lips (the seam is a slit, so the step falls inside
//!   the mouth); `a` keeps it to the middle of the mouth (full up to `A0` of
//!   the half-width, none at the corners) and to the lips' front (gone from
//!   `AB0` to `AB0 + AB1` behind the seam). The second is a ramp of length
//!   `L = L1·E + KL·e`: a centimetre or two at the corners and several
//!   centimetres down the cheek (MakeHuman: the jaw rises from 0 at the
//!   corners' height to 0.8 at the jaw line, 4 cm beyond the corners).
//!
//! Then the changed rows, grown by `RING_R·E` within the head's rows, are
//! smoothed with the cotan Laplacian (`2·(SMOOTH_R·E/ē)²` Jacobi steps, the
//! same physical radius on every tier) and get the continuous top-`k`.
//! Rows with hand or finger weight and the rings around them are never
//! written (see `clavicle::protected_rows`), and rows with no head weight
//! are never read, so the arms, the hands, the chest and the legs keep
//! their weights bit for bit.

use super::clavicle::{hand_joints, protected_rows, soft_top_k};
use super::set_row;
use super::smoothstep;
use crate::math::{length, sub, Point3};
use crate::skin::{Influence, Skeleton, SkinWeights};
use crate::weights::api::JointRole;
use crate::weights::post::smooth;
use crate::weights::skeleton_roles::{base_name, Rig};
use crate::weights::sparse::SymCsc;

/// Seam hint: this many interocular distances `E` below the eyes (hlab's
/// heads: 1.08–1.27, CC0 1.1), searched within `SEAM_R·E`.
const SEAM_Y: f32 = 1.2;
const SEAM_R: f32 = 0.5;
/// Lip contact (in `E`): closer than `EPS` (4 mm on a 6 cm interocular
/// distance) and more than `GEO_RATIO`× that plus `GEO_SLACK` apart over
/// the surface.
const EPS: f32 = 0.067;
const GEO_RATIO: f32 = 3.0;
const GEO_SLACK: f32 = 0.033;
/// Jaw share at full ramp, of the head's share (MakeHuman: 0.8–0.9 on the
/// lower lip and the chin).
const R: f32 = 0.9;
/// Mouth half-width (in `E`), slope of the mouth line beyond the corners,
/// and the ramp's length at the lips (in `E`) and its growth per unit of
/// lateral offset beyond the corners.
const H: f32 = 0.36;
const S: f32 = 1.0;
const L0: f32 = 0.05;
const KL: f32 = 3.0;
/// Back fade (in `E` behind the seam): full jaw and neck cap down to `Z0`,
/// none from `Z1` (MakeHuman's jaw: 0.5 at 6–7 cm behind the lips, 0 at 11).
const Z0: f32 = 0.85;
const Z1: f32 = 2.0;
/// Slow ramp's length at the corners (in `E`).
const L1: f32 = 0.2;
/// Neck cap: everywhere above `GD·E` below the seam (ramped over `GW·E`
/// below that), and where the head's share of the row is over `T1`
/// (ramped from `T0`).
const GD: f32 = 0.25;
const GW: f32 = 0.2;
const T0: f32 = 0.3;
const T1: f32 = 0.6;
/// The step at the lips: full up to `A0` of the half-width, gone at the
/// corners, and only on the lips' front: gone `AB0 + AB1` (in `E`, about
/// 9 mm) behind the seam. Deeper, inside the mouth, the slow ramp alone
/// sets the jaw's share, so the mouth's inner wall bends over a centimetre
/// instead of a millimetre when the jaw opens (with the step reaching 2.4 E
/// back, jaw-open folded 150° inside the heavy man's mouth; 103° with this,
/// MakeHuman 91°).
const A0: f32 = 0.6;
const AB0: f32 = 0.0;
const AB1: f32 = 0.15;
/// Spine share under the jaw: none of it stays where the head holds over
/// `ST1` of a row, all of it where the head holds under `ST0`.
const ST0: f32 = 0.1;
const ST1: f32 = 0.4;
/// Smoothing radii (in `E`): the mask grows by `RING_R` and is smoothed
/// over about `SMOOTH_R`.
const RING_R: f32 = 0.2;
const SMOOTH_R: f32 = 0.2;
/// Lip sides (design §19.1): within `LIP_R·E` of the seam, each vertex is
/// on the upper or the lower lip by its distance over the surface to the
/// two lips' anchors: front vertices (less than `LIP_ZB·E` behind the
/// seam) within `LIP_X` of the mouth's half-width of the middle, `LIP_Y0`
/// to `LIP_Y1` (in `E`) over and under the seam.
const LIP_R: f32 = 0.6;
const LIP_X: f32 = 0.5;
const LIP_Y0: f32 = 0.12;
const LIP_Y1: f32 = 0.3;
const LIP_ZB: f32 = 0.3;
/// Under the chin (design §19.2): the rows' place on the chain, `n + 2h`
/// (`h` the head's share, `n` the neck chain's), may fall by at most 1
/// over `TL·E` over the surface, between `TY0·E` and `TY1·E` below the
/// seam; the raise fades in from `TZ0·E` in front of the neck chain's root
/// over `TZW·E`, so the back of the neck keeps its rows.
const TL: f32 = 1.5;
const TY0: f32 = 0.3;
const TY1: f32 = 3.0;
const TZ0: f32 = -0.3;
const TZW: f32 = 0.6;
/// ... and from the clavicles' heads (`TC·E` above them) over `TCW·E`, so
/// the neck's base and the trunk keep their rows.
const TC: f32 = 0.0;
const TCW: f32 = 0.5;

/// Development overrides (`MF_FACE2_<NAME>`); removed before merge.
fn tun(name: &str, v: f32) -> f32 {
    std::env::var(format!("MF_FACE2_{name}"))
        .ok()
        .and_then(|s| s.parse().ok())
        .unwrap_or(v)
}

struct Face {
    /// Joints at or under `Head` (deforming), and those at or under `Jaw`.
    head_set: Vec<bool>,
    jaw_set: Vec<bool>,
    head: u16,
    jaw: u16,
    /// The neck chain under `Head` (joints named `*neck*` from the head's
    /// parent down), and its top joint.
    neck_set: Vec<bool>,
    neck_top: Option<u16>,
    /// The neck chain's lowest joint.
    neck_root: Option<u16>,
    /// Interocular distance and the seam.
    e: f32,
    m: Point3,
    /// Per vertex: 1 on the upper lip, -1 on the lower, 0 unknown or away
    /// from the mouth (see [`lip_sides`]).
    side: Vec<i8>,
}

fn subtree(skel: &Skeleton, root: usize) -> Vec<bool> {
    let n = skel.len();
    (0..n)
        .map(|j| {
            let mut x = Some(j);
            let mut steps = 0;
            while let Some(y) = x {
                if y == root {
                    return true;
                }
                steps += 1;
                if steps > n {
                    break;
                }
                x = skel.bones[y].parent.map(|p| p as usize).filter(|&p| p < n);
            }
            false
        })
        .collect()
}

/// The lip seam (see the module docs), or the hint when no contact is found.
fn seam(pos: &[Point3], tris: &[[u32; 3]], hint_xy: (f32, f32), e: f32) -> Point3 {
    let (hx, hy) = hint_xy;
    // Front of the face at the hint's height.
    let near = 0.15 * e;
    let zf = pos
        .iter()
        .filter(|p| (p[0] - hx).abs() < near && (p[1] - hy).abs() < near)
        .map(|p| p[2])
        .fold(f32::NEG_INFINITY, f32::max);
    if !zf.is_finite() {
        return [hx, hy, 0.0];
    }
    let c = [hx, hy, zf - 0.08 * e];
    let rad = SEAM_R * e;
    let n = pos.len();
    let ball: Vec<u32> = {
        let mut b: Vec<u32> = (0..n as u32)
            .filter(|&v| length(sub(pos[v as usize], c)) < rad)
            .collect();
        b.sort_by(|&a, &b| pos[a as usize][0].total_cmp(&pos[b as usize][0]).then(a.cmp(&b)));
        b
    };
    if ball.is_empty() {
        return c;
    }
    // Adjacency over the triangles touching the ball's neighbourhood.
    let reach = rad + (GEO_RATIO * EPS + GEO_SLACK) * e * 2.0;
    let mut local: Vec<(u32, u32)> = Vec::new();
    for t in tris {
        if t.iter().any(|&v| length(sub(pos[v as usize], c)) < reach) {
            for k in 0..3 {
                let (a, b) = (t[k], t[(k + 1) % 3]);
                if a != b {
                    local.push((a, b));
                    local.push((b, a));
                }
            }
        }
    }
    local.sort_unstable();
    local.dedup();
    let nb = |v: u32| -> &[(u32, u32)] {
        let lo = local.partition_point(|x| x.0 < v);
        let hi = local.partition_point(|x| x.0 <= v);
        &local[lo..hi]
    };
    let eps = EPS * e;
    let mut contact = vec![false; n];
    let mut dist: Vec<f32> = vec![f32::INFINITY; n];
    let mut stamp: Vec<u32> = vec![u32::MAX; n];
    let mut heap: std::collections::BinaryHeap<(std::cmp::Reverse<u32>, u32)> =
        std::collections::BinaryHeap::new();
    for (ia, &a) in ball.iter().enumerate() {
        let pa = pos[a as usize];
        let partners: Vec<(u32, f32)> = ball[ia + 1..]
            .iter()
            .take_while(|&&b| pos[b as usize][0] - pa[0] < eps)
            .map(|&b| (b, length(sub(pos[b as usize], pa))))
            .filter(|&(_, d)| d < eps)
            .collect();
        if partners.is_empty() {
            continue;
        }
        let cutoff = partners
            .iter()
            .map(|&(_, d)| GEO_RATIO * d + GEO_SLACK * e)
            .fold(0f32, f32::max);
        heap.clear();
        dist[a as usize] = 0.0;
        stamp[a as usize] = a;
        heap.push((std::cmp::Reverse(0f32.to_bits()), a));
        while let Some((std::cmp::Reverse(kb), v)) = heap.pop() {
            let dv = f32::from_bits(kb);
            if dv > dist[v as usize] || dv > cutoff {
                continue;
            }
            for &(_, u) in nb(v) {
                let du = dv + length(sub(pos[u as usize], pos[v as usize]));
                if stamp[u as usize] != a || du < dist[u as usize] {
                    stamp[u as usize] = a;
                    dist[u as usize] = du;
                    if du <= cutoff {
                        heap.push((std::cmp::Reverse(du.to_bits()), u));
                    }
                }
            }
        }
        for (b, d) in partners {
            let g = if stamp[b as usize] == a {
                dist[b as usize]
            } else {
                f32::INFINITY
            };
            if g > GEO_RATIO * d + GEO_SLACK * e {
                contact[a as usize] = true;
                contact[b as usize] = true;
            }
        }
    }
    let (mut s, mut k) = ([0f64; 3], 0usize);
    for v in 0..n {
        if contact[v] {
            for d in 0..3 {
                s[d] += pos[v][d] as f64;
            }
            k += 1;
        }
    }
    if k == 0 {
        return c;
    }
    [hx, (s[1] / k as f64) as f32, (s[2] / k as f64) as f32]
}

/// Vertex adjacency over the triangles (sorted, no duplicates).
struct Adj {
    start: Vec<u32>,
    nb: Vec<u32>,
}

impl Adj {
    fn new(n: usize, tris: &[[u32; 3]]) -> Adj {
        let mut e: Vec<(u32, u32)> = Vec::with_capacity(tris.len() * 6);
        for t in tris {
            for k in 0..3 {
                let (a, b) = (t[k], t[(k + 1) % 3]);
                if a != b && (a as usize) < n && (b as usize) < n {
                    e.push((a, b));
                    e.push((b, a));
                }
            }
        }
        e.sort_unstable();
        e.dedup();
        let mut start = vec![0u32; n + 1];
        for &(a, _) in &e {
            start[a as usize + 1] += 1;
        }
        for v in 0..n {
            start[v + 1] += start[v];
        }
        Adj {
            start,
            nb: e.into_iter().map(|x| x.1).collect(),
        }
    }
    fn of(&self, v: usize) -> &[u32] {
        &self.nb[self.start[v] as usize..self.start[v + 1] as usize]
    }
}

/// Surface distance (over the edges, within `inside`) from `sources`.
fn edge_dist(pos: &[Point3], adj: &Adj, inside: &[bool], sources: &[u32]) -> Vec<f32> {
    let mut d = vec![f32::INFINITY; pos.len()];
    let mut heap: std::collections::BinaryHeap<(std::cmp::Reverse<u32>, std::cmp::Reverse<u32>)> =
        std::collections::BinaryHeap::new();
    for &s in sources {
        d[s as usize] = 0.0;
        heap.push((std::cmp::Reverse(0f32.to_bits()), std::cmp::Reverse(s)));
    }
    while let Some((std::cmp::Reverse(kb), std::cmp::Reverse(v))) = heap.pop() {
        let dv = f32::from_bits(kb);
        if dv > d[v as usize] {
            continue;
        }
        for &u in adj.of(v as usize) {
            if !inside[u as usize] {
                continue;
            }
            let du = dv + length(sub(pos[u as usize], pos[v as usize]));
            if du < d[u as usize] {
                d[u as usize] = du;
                heap.push((std::cmp::Reverse(du.to_bits()), std::cmp::Reverse(u)));
            }
        }
    }
    d
}

/// Upper (1) or lower (-1) lip, per vertex within `LIP_R·E` of the seam
/// `m` (0 elsewhere, or where neither lip's anchors are reached). The lips
/// touch at a closed mouth, so height alone cannot tell the two rows of
/// seam vertices apart (the upper lip's middle hangs below the seam's mean
/// height); over the surface they are a lip's height apart, joined only at
/// the corners and inside the mouth.
fn lip_sides(pos: &[Point3], adj: &Adj, m: Point3, e: f32) -> Vec<i8> {
    let n = pos.len();
    let mut side = vec![0i8; n];
    if tun("LIP", 1.0) == 0.0 {
        return side;
    }
    let (r, hx) = (tun("LIP_R", LIP_R) * e, tun("LIP_X", LIP_X) * H * e);
    let (y0, y1, zb) = (LIP_Y0 * e, LIP_Y1 * e, LIP_ZB * e);
    let inside: Vec<bool> = pos.iter().map(|p| length(sub(*p, m)) < r).collect();
    let (mut up, mut lo) = (Vec::new(), Vec::new());
    for v in 0..n {
        let p = pos[v];
        if !inside[v] || (p[0] - m[0]).abs() > hx || m[2] - p[2] > zb {
            continue;
        }
        let dy = p[1] - m[1];
        if dy >= y0 && dy <= y1 {
            up.push(v as u32);
        } else if -dy >= y0 && -dy <= y1 {
            lo.push(v as u32);
        }
    }
    if up.is_empty() || lo.is_empty() {
        return side;
    }
    let du = edge_dist(pos, adj, &inside, &up);
    let dl = edge_dist(pos, adj, &inside, &lo);
    for v in 0..n {
        if inside[v] && (du[v].is_finite() || dl[v].is_finite()) {
            side[v] = if du[v] < dl[v] { 1 } else { -1 };
        }
    }
    side
}

/// The jaw's fraction of the head's share at `p` (see the module docs);
/// `side` from [`lip_sides`] replaces the height step on the lips' front.
fn jaw_fraction(p: Point3, f: &Face, side: i8) -> f32 {
    let e = f.e;
    let back = f.m[2] - p[2];
    let q = 1.0 - smoothstep((back - Z0 * e) / ((Z1 - Z0) * e));
    if q <= 0.0 {
        return 0.0;
    }
    let dx = (p[0] - f.m[0]).abs();
    let hw = H * e;
    let lat = (dx - hw).max(0.0);
    let a = (1.0 - smoothstep((dx / hw - A0) / (1.0 - A0)))
        * (1.0 - smoothstep((back - AB0 * e) / (AB1 * e)));
    let b = (f.m[1] - p[1]) - S * lat;
    let l1 = L1 * e + KL * lat;
    let ramp = if b > 0.0 { smoothstep(b / l1) } else { 0.0 };
    let step = match side {
        1 => 0.0,
        -1 => 1.0,
        _ if b > 0.0 => smoothstep(b / (L0 * e)),
        _ => 0.0,
    };
    R * q * (a * step + (1.0 - a) * ramp)
}

fn face(
    rig: &Rig,
    skel: &Skeleton,
    pos: &[Point3],
    tris: &[[u32; 3]],
    adj: &Adj,
) -> Option<Face> {
    let head = rig.head? as usize;
    let jaw = rig.jaw? as usize;
    if rig.roles[head] != JointRole::Deform || rig.roles[jaw] != JointRole::Deform {
        return None;
    }
    if rig.eyes.len() != 2 {
        return None;
    }
    let (a, b) = (rig.pos[rig.eyes[0] as usize], rig.pos[rig.eyes[1] as usize]);
    let e = length(sub(a, b));
    if e <= 0.0 {
        return None;
    }
    let head_all = subtree(skel, head);
    if !head_all[jaw] {
        return None;
    }
    let deform = |j: usize| matches!(rig.roles[j], JointRole::Deform | JointRole::Twist);
    let head_set: Vec<bool> = (0..skel.len()).map(|j| head_all[j] && deform(j)).collect();
    let jaw_all = subtree(skel, jaw);
    let jaw_set: Vec<bool> = (0..skel.len()).map(|j| jaw_all[j] && deform(j)).collect();
    let mut neck_set = vec![false; skel.len()];
    let mut neck_top = None;
    let mut neck_root = None;
    let mut x = skel.bones[head].parent.map(|p| p as usize);
    while let Some(j) = x.filter(|&j| j < skel.len()) {
        if neck_set[j]
            || !base_name(&skel.bones[j].name).to_ascii_lowercase().contains("neck")
            || !deform(j)
        {
            break;
        }
        neck_set[j] = true;
        neck_top.get_or_insert(j as u16);
        neck_root = Some(j as u16);
        x = skel.bones[j].parent.map(|p| p as usize);
    }
    let mx = 0.5 * (a[0] + b[0]);
    let my = 0.5 * (a[1] + b[1]) - SEAM_Y * e;
    let m = seam(pos, tris, (mx, my), e);
    let side = lip_sides(pos, adj, m, e);
    Some(Face {
        head_set,
        jaw_set,
        head: head as u16,
        jaw: jaw as u16,
        neck_set,
        neck_top,
        neck_root,
        e,
        m,
        side,
    })
}

/// New row for `p` (see the module docs), or `None` where it does not change.
fn face_row(
    row0: &[Influence],
    p: Point3,
    side: i8,
    f: &Face,
    out: &mut Vec<Influence>,
) -> bool {
    let row = row0;
    let t: f32 = row
        .iter()
        .filter(|x| f.head_set[x.bone as usize])
        .map(|x| x.weight)
        .sum();
    if t <= 0.0 {
        return false;
    }
    let e = f.e;
    let (z0, z1) = (Z0, Z1);
    let back = f.m[2] - p[2];
    let q = 1.0 - smoothstep((back - z0 * e) / ((z1 - z0) * e));
    if q <= 0.0 {
        // Behind the jaw: the heat rows stay, jaw weight included (the
        // jaw's heat share there is small).
        return false;
    }
    // Under the jaw: the spine's share (heat reaches the throat from the
    // top of the spine bone, which ends at the neck's root) goes to the
    // neck chain, fading out down the neck.
    let total0: f32 = row.iter().map(|x| x.weight).sum();
    let sp = q * smoothstep((t / total0 - ST0) / (ST1 - ST0));
    let mut moved: Vec<Influence>;
    let row: &[Influence] = match f.neck_top {
        Some(top) if sp > 0.0 => {
            let other = |j: usize| !f.head_set[j] && !f.neck_set[j];
            let s: f32 = row.iter().filter(|x| other(x.bone as usize)).map(|x| x.weight).sum();
            if s <= 0.0 {
                row
            } else {
                let nk: f32 = row.iter().filter(|x| f.neck_set[x.bone as usize]).map(|x| x.weight).sum();
                let give = s * sp;
                moved = row
                    .iter()
                    .map(|x| {
                        let j = x.bone as usize;
                        let w = if other(j) {
                            x.weight * (1.0 - sp)
                        } else if f.neck_set[j] {
                            x.weight + give * x.weight / nk
                        } else {
                            x.weight
                        };
                        Influence { bone: x.bone, weight: w }
                    })
                    .collect();
                if nk <= 0.0 {
                    moved.push(Influence { bone: top, weight: give });
                }
                &moved
            }
        }
        _ => row,
    };
    let total: f32 = row.iter().map(|x| x.weight).sum();
    let nk = total - t;
    // Neck: off on the lips and above them, and wherever the head holds
    // most of the row (the chin, the cheeks, the jaw line); under the jaw
    // the heat blend stays.
    let geo = smoothstep((p[1] - f.m[1] + GD * e) / (GW * e));
    let (t0, t1) = (T0, T1);
    let by_t = smoothstep((t / total - t0) / (t1 - t0));
    let keep_n = 1.0 - q * geo.max(by_t);
    let n_new = nk * keep_n;
    let t_new = t + (nk - n_new);
    // Jaw fraction: a step at the lips (the lower lip's rows; the seam is
    // a slit there), fading out towards the corners, and a long ramp down
    // the cheek.
    let r = jaw_fraction(p, f, side);
    let jaw_old: f32 = row
        .iter()
        .filter(|x| f.jaw_set[x.bone as usize])
        .map(|x| x.weight)
        .sum();
    let head_old = t - jaw_old;
    let (jaw_new, head_new) = (t_new * r, t_new * (1.0 - r));
    out.clear();
    for x in row {
        let j = x.bone as usize;
        let w = if f.jaw_set[j] {
            x.weight * jaw_new / jaw_old
        } else if f.head_set[j] {
            x.weight * head_new / head_old
        } else {
            x.weight * keep_n
        };
        out.push(Influence { bone: x.bone, weight: w });
    }
    if jaw_old <= 0.0 && jaw_new > 0.0 {
        out.push(Influence { bone: f.jaw, weight: jaw_new });
    }
    if head_old <= 0.0 && head_new > 0.0 {
        out.push(Influence { bone: f.head, weight: head_new });
    }
    out.len() != row0.len()
        || out
            .iter()
            .zip(row0)
            .any(|(a, b)| a.bone != b.bone || (a.weight - b.weight).abs() > 1e-6)
}

/// The pass (see the module docs). Returns the number of rows it wrote.
pub(super) fn face_jaw_pass(
    w: &mut SkinWeights,
    pos: &[Point3],
    tris: &[[u32; 3]],
    rig: &Rig,
    skel: &Skeleton,
    stiffness: &SymCsc,
    k_out: usize,
) -> usize {
    let adj = Adj::new(pos.len(), tris);
    let Some(f) = face(rig, skel, pos, tris, &adj) else {
        return 0;
    };
    let keep_out = protected_rows(w, tris, stiffness, &hand_joints(rig, skel));
    let n = w.len().min(pos.len());
    let mut mask = vec![false; w.len()];
    // Rows the pass may write: some head weight, not protected.
    let region: Vec<bool> = (0..w.len())
        .map(|v| {
            v < n
                && !keep_out[v]
                && w.get(v).iter().any(|x| f.head_set[x.bone as usize])
        })
        .collect();
    let mut buf: Vec<Influence> = Vec::with_capacity(8);
    for v in 0..n {
        if !region[v] {
            continue;
        }
        let row = w.get(v).to_vec();
        if face_row(&row, pos[v], f.side.get(v).copied().unwrap_or(0), &f, &mut buf) {
            let b = buf.clone();
            set_row(w, v, &b);
            mask[v] = true;
        }
    }
    if !mask.contains(&true) || stiffness.n() != mask.len() {
        let t = throat_pass(w, pos, &adj, &f, rig, &keep_out, k_out);
        return mask.iter().filter(|&&m| m).count() + t;
    }
    let (mut el, mut ne) = (0f64, 0usize);
    for t in tris {
        if t.iter().any(|&v| mask[v as usize]) {
            for k in 0..3 {
                let (a, b) = (t[k] as usize, t[(k + 1) % 3] as usize);
                el += length(sub(pos[a], pos[b])) as f64;
                ne += 1;
            }
        }
    }
    let ebar = if ne > 0 { (el / ne as f64) as f32 } else { f.e };
    let rel = if ebar > 0.0 { f.e / ebar } else { 1.0 };
    let rings = (RING_R * rel).ceil().clamp(0.0, 32.0) as usize;
    let iters = (2.0 * (SMOOTH_R * rel).powi(2)).ceil().clamp(0.0, 256.0) as usize;
    for _ in 0..rings {
        let seed = mask.clone();
        for t in tris {
            if t.iter().any(|&v| seed[v as usize]) {
                for &v in t {
                    mask[v as usize] |= region[v as usize];
                }
            }
        }
    }
    if iters > 0 {
        smooth(w, stiffness, iters, 0.5, Some(&mask));
    }
    soft_top_k(w, &mask, k_out);
    let t = throat_pass(w, pos, &adj, &f, rig, &keep_out, k_out);
    mask.iter().filter(|&&m| m).count() + t
}

/// Under the chin (design §19.2): the rows' place on the chain from the
/// trunk to the head, `c = n + 2h` (`h` the head's share, `n` the neck
/// chain's), falls by at most 1 per `TL·E` over the surface, between
/// `TY0·E` and `TY1·E` below the seam and in front of the neck: `c` is
/// raised to `max_u c(u) − d(u, v)/(TL·E)` (a max-plus distance transform
/// from every row). Heat ends the head's share a centimetre or two under
/// the chin and gives the top spine bone the throat right under it
/// (person-1113-01: Spine2 0.6 1.5 cm under the chin, `c` 2 → 0.4 over
/// 2 cm); in a head bend the chin turns with the head and its underside
/// folds against the throat. MakeHuman's rows run from the jaw to the
/// neck and the spine over 5–7 cm. A raise of `c` takes the trunk's share
/// (every joint outside the head and the neck chain) to the neck chain
/// first, then the neck chain's to the head, split between the jaw and the
/// rest of the head by [`jaw_fraction`]. Fades in from `TZ0·E` in front of
/// the neck chain's root over `TZW·E`. Returns the rows written.
fn throat_pass(
    w: &mut SkinWeights,
    pos: &[Point3],
    adj: &Adj,
    f: &Face,
    rig: &Rig,
    keep_out: &[bool],
    k_out: usize,
) -> usize {
    let (Some(top), Some(root)) = (f.neck_top, f.neck_root) else {
        return 0;
    };
    let e = f.e;
    let (tl, ty0, ty1) = (tun("TL", TL), tun("TY0", TY0), tun("TY1", TY1));
    let (tz0, tzw) = (tun("TZ0", TZ0), tun("TZW", TZW));
    if tl <= 0.0 {
        return 0;
    }
    let zr = rig.pos[root as usize][2];
    let (tc, tcw) = (tun("TC", TC), tun("TCW", TCW));
    let yc = if rig.shoulders.is_empty() {
        f32::MIN
    } else {
        rig.shoulders.iter().map(|s| rig.pos[s.clavicle as usize][1]).sum::<f32>()
            / rig.shoulders.len() as f32
            + tc * e
    };
    let n = w.len().min(pos.len());
    let rank = |row: &[Influence]| -> (f32, f32, f32, f32) {
        let (mut h, mut nk, mut tot) = (0f32, 0f32, 0f32);
        for x in row {
            let j = x.bone as usize;
            tot += x.weight;
            if f.head_set[j] {
                h += x.weight;
            } else if f.neck_set[j] {
                nk += x.weight;
            }
        }
        if tot <= 0.0 {
            return (0.0, 0.0, 0.0, 0.0);
        }
        let (h, nk) = (h / tot, nk / tot);
        (nk + 2.0 * h, h, nk, 1.0 - h - nk)
    };
    let region: Vec<bool> = (0..pos.len())
        .map(|v| {
            let p = pos[v];
            let dy = f.m[1] - p[1];
            v < n
                && !keep_out[v]
                && dy > ty0 * e
                && dy < ty1 * e
                && p[2] > zr + tz0 * e
                && p[1] > yc
        })
        .collect();
    if !region.contains(&true) {
        return 0;
    }
    let c0: Vec<f32> = (0..pos.len())
        .map(|v| if v < n { rank(w.get(v)).0 } else { 0.0 })
        .collect();
    // Max-plus transform: the largest c(u) − d(u, v)/L reaching v through
    // the region (sources anywhere).
    let mut c = c0.clone();
    let mut heap: std::collections::BinaryHeap<(u32, std::cmp::Reverse<u32>)> =
        std::collections::BinaryHeap::new();
    for v in 0..pos.len() {
        if c[v] > 0.0 && adj.of(v).iter().any(|&u| region[u as usize]) {
            heap.push((c[v].to_bits(), std::cmp::Reverse(v as u32)));
        }
    }
    let l = tl * e;
    while let Some((kb, std::cmp::Reverse(v))) = heap.pop() {
        let cv = f32::from_bits(kb);
        if cv < c[v as usize] {
            continue;
        }
        for &u in adj.of(v as usize) {
            let u = u as usize;
            if !region[u] {
                continue;
            }
            let cu = cv - length(sub(pos[u], pos[v as usize])) / l;
            if cu > c[u] {
                c[u] = cu;
                heap.push((cu.to_bits(), std::cmp::Reverse(u as u32)));
            }
        }
    }
    let mut mask = vec![false; w.len()];
    let mut out: Vec<Influence> = Vec::with_capacity(12);
    for v in 0..n {
        if !region[v] {
            continue;
        }
        let p = pos[v];
        let add = (c[v] - c0[v]).max(0.0)
            * smoothstep((p[2] - (zr + tz0 * e)) / (tzw * e))
            * smoothstep((p[1] - yc) / (tcw * e));
        if add <= 1e-4 {
            continue;
        }
        let row = w.get(v).to_vec();
        let tot: f32 = row.iter().map(|x| x.weight).sum();
        let (_, h, nk, s) = rank(&row);
        // Trunk → neck chain, then neck chain → head (fractions of the row).
        let m1 = add.min(s);
        let m2 = (add - m1).min(nk + m1);
        let rj = jaw_fraction(p, f, 0);
        let jaw_old: f32 = row
            .iter()
            .filter(|x| f.jaw_set[x.bone as usize])
            .map(|x| x.weight / tot)
            .sum();
        let head_old = h - jaw_old;
        let neck_new = nk + m1 - m2;
        out.clear();
        for x in &row {
            let j = x.bone as usize;
            let x0 = x.weight / tot;
            let wv = if f.jaw_set[j] {
                if jaw_old > 0.0 {
                    x0 + m2 * rj * x0 / jaw_old
                } else {
                    x0
                }
            } else if f.head_set[j] {
                if head_old > 0.0 {
                    x0 + m2 * (1.0 - rj) * x0 / head_old
                } else {
                    x0
                }
            } else if f.neck_set[j] {
                if nk > 0.0 {
                    x0 * neck_new / nk
                } else {
                    0.0
                }
            } else if s > 0.0 {
                x0 * (1.0 - m1 / s)
            } else {
                x0
            };
            out.push(Influence { bone: x.bone, weight: wv });
        }
        if nk <= 0.0 && neck_new > 0.0 {
            out.push(Influence { bone: top, weight: neck_new });
        }
        if jaw_old <= 0.0 && m2 * rj > 0.0 {
            out.push(Influence { bone: f.jaw, weight: m2 * rj });
        }
        if head_old <= 0.0 && m2 * (1.0 - rj) > 0.0 {
            out.push(Influence { bone: f.head, weight: m2 * (1.0 - rj) });
        }
        set_row(w, v, &out);
        mask[v] = true;
    }
    soft_top_k(w, &mask, k_out);
    mask.iter().filter(|&&m| m).count()
}
