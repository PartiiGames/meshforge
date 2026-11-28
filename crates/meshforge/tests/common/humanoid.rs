//! Humanoid metrics (design §6.2) on a Mixamo-named body. Every metric takes
//! posed world matrices, so a synthetic pose ([`fist_pose`] etc.) and a
//! glTF clip's key frame plug in the same way. Numeric only: nothing here
//! renders or writes a file.
#![allow(dead_code, clippy::needless_range_loop, clippy::too_many_arguments)]

use meshforge::math::{cross, dot, length, normalize, sub, Mat4, Vec3};
use meshforge::weights::metrics::{
    bone_lengths, cross_section_area, dominant_flip_vertices, dominant_islands, fk,
    local_rotation_for_world_axis, polyline_distance, radial_excess, radius_ratio, skin_lbs,
    volume, weight_gradient,
};
use meshforge::weights::Influences4;
use meshforge::{Point3, Skeleton};

pub const FINGERS: [&str; 4] = ["Index", "Middle", "Ring", "Pinky"];

/// Finds a joint by Mixamo base name (`LeftArm`), with or without namespace.
pub fn find(s: &Skeleton, base: &str) -> Option<usize> {
    s.bones
        .iter()
        .position(|b| b.name.rsplit(':').next() == Some(base))
}

pub fn jpos(s: &Skeleton, j: usize) -> Point3 {
    let m = &s.bones[j].bind;
    [m[12], m[13], m[14]]
}

pub fn ppos(pose: &[Mat4], j: usize) -> Point3 {
    [pose[j][12], pose[j][13], pose[j][14]]
}

fn lerp(a: Point3, b: Point3, t: f32) -> Point3 {
    [
        a[0] + (b[0] - a[0]) * t,
        a[1] + (b[1] - a[1]) * t,
        a[2] + (b[2] - a[2]) * t,
    ]
}

/// Finger chain joints `Hand, F1, F2, F3, F4?` of `side` (`Left`/`Right`).
pub fn finger_chain(s: &Skeleton, side: &str, f: &str) -> Option<Vec<usize>> {
    let mut v = vec![find(s, &format!("{side}Hand"))?];
    for k in 1..=4 {
        if let Some(j) = find(s, &format!("{side}Hand{f}{k}")) {
            v.push(j);
        }
    }
    (v.len() >= 4).then_some(v)
}

/// Palm-side unit direction of a finger: perpendicular to the finger, on
/// the side where the thumb tip lies.
pub fn palm_dir(s: &Skeleton, side: &str, chain: &[usize]) -> Option<Vec3> {
    let i1 = jpos(s, find(s, &format!("{side}HandIndex1"))?);
    let p1 = jpos(s, find(s, &format!("{side}HandPinky1"))?);
    let thumb = jpos(
        s,
        find(s, &format!("{side}HandThumb3")).or(find(s, &format!("{side}HandThumb2")))?,
    );
    let dir = normalize(sub(jpos(s, chain[chain.len() - 1]), jpos(s, chain[1])));
    let across = sub(i1, p1);
    let mut n = normalize(cross(across, dir));
    let mid = lerp(i1, p1, 0.5);
    if dot(sub(thumb, mid), n) < 0.0 {
        n = n.map(|c| -c);
    }
    // Remove any component along the finger.
    let n = sub(n, dir.map(|c| c * dot(n, dir)));
    Some(normalize(n))
}

/// Fist: joints 1–3 of the four fingers of `side` curled `deg` each towards
/// the palm.
pub fn fist_pose(s: &Skeleton, side: &str, deg: f32) -> Vec<Option<Mat4>> {
    let mut local = vec![None; s.len()];
    for f in FINGERS {
        let Some(ch) = finger_chain(s, side, f) else {
            continue;
        };
        let Some(palm) = palm_dir(s, side, &ch) else {
            continue;
        };
        let dir = normalize(sub(jpos(s, ch[ch.len() - 1]), jpos(s, ch[1])));
        let axis = cross(dir, palm);
        for &j in &ch[1..4] {
            local[j] = Some(local_rotation_for_world_axis(s, j, axis, deg.to_radians()));
        }
    }
    local
}

/// Upper arm of `side` raised from its rest direction towards straight up
/// by `deg` (in the plane of the rest direction and +Y).
pub fn arm_raise_pose(s: &Skeleton, side: &str, deg: f32) -> Vec<Option<Mat4>> {
    let mut local = vec![None; s.len()];
    let (Some(a), Some(f)) = (
        find(s, &format!("{side}Arm")),
        find(s, &format!("{side}ForeArm")),
    ) else {
        return local;
    };
    let d = normalize(sub(jpos(s, f), jpos(s, a)));
    let axis = cross(d, [0.0, 1.0, 0.0]);
    local[a] = Some(local_rotation_for_world_axis(s, a, axis, deg.to_radians()));
    local
}

/// Forearm roll of `deg` with half on `ForeArmTwist` and the rest on `Hand`
/// (hlab's test clip).
pub fn forearm_twist_pose(s: &Skeleton, side: &str, deg: f32) -> Vec<Option<Mat4>> {
    let mut local = vec![None; s.len()];
    let (Some(fa), Some(h)) = (
        find(s, &format!("{side}ForeArm")),
        find(s, &format!("{side}Hand")),
    ) else {
        return local;
    };
    let axis = normalize(sub(jpos(s, h), jpos(s, fa)));
    let half = 0.5 * deg.to_radians();
    if let Some(tw) = find(s, &format!("{side}ForeArmTwist")) {
        local[tw] = Some(local_rotation_for_world_axis(s, tw, axis, half));
        local[h] = Some(local_rotation_for_world_axis(s, h, axis, half));
    } else {
        local[h] = Some(local_rotation_for_world_axis(s, h, axis, 2.0 * half));
    }
    local
}

pub fn posed(s: &Skeleton, local: &[Option<Mat4>]) -> Vec<Mat4> {
    fk(s, local)
}

/// Fist knuckle collapse: minimum and mean radius ratio of the dorsal and
/// side vertices within one finger radius (along the finger) of each
/// finger's joints 2 and 3. Finger vertices are those within `1.6 ×` the
/// finger's median radius of its rest polyline.
pub fn knuckle_ratio(
    pos: &[Point3],
    w: &[Influences4],
    s: &Skeleton,
    side: &str,
    pose: &[Mat4],
) -> (f32, f32) {
    knuckle_ratio_src(pos, pos, w, s, side, pose)
}

/// [`knuckle_ratio`] skinning `src` (e.g. the rest plus corrective shapes)
/// and measuring against the rest `pos`.
pub fn knuckle_ratio_src(
    pos: &[Point3],
    src: &[Point3],
    w: &[Influences4],
    s: &Skeleton,
    side: &str,
    pose: &[Mat4],
) -> (f32, f32) {
    let q = skin_lbs(src, w, s, pose);
    let (mut mn, mut sum, mut n) = (f32::INFINITY, 0f32, 0usize);
    for (_, mask, rest, pc) in knuckle_masks(pos, s, side, pose) {
        let (a, m) = radius_ratio(pos, &q, &mask, &rest, &pc);
        let cnt = mask.iter().filter(|&&b| b).count();
        if cnt > 0 {
            mn = mn.min(a);
            sum += m * cnt as f32;
            n += cnt;
        }
    }
    (mn, if n > 0 { sum / n as f32 } else { 1.0 })
}

/// (finger, knuckle mask, rest polyline, posed polyline).
pub type FingerMask = (&'static str, Vec<bool>, Vec<Point3>, Vec<Point3>);

/// Per finger of `side`: the masks and polylines [`knuckle_ratio`] uses.
pub fn knuckle_masks(pos: &[Point3], s: &Skeleton, side: &str, pose: &[Mat4]) -> Vec<FingerMask> {
    let mut out = Vec::new();
    for f in FINGERS {
        let Some(ch) = finger_chain(s, side, f) else {
            continue;
        };
        // The inner side of the bend this pose makes (the palm for a fist
        // that closes; the back of the hand if the pose bends the fingers
        // backwards), else the rig's palm side.
        let Some(palm) = bend_side(s, &ch, pose).or_else(|| palm_dir(s, side, &ch)) else {
            continue;
        };
        let rest: Vec<Point3> = ch[1..].iter().map(|&j| jpos(s, j)).collect();
        let pc: Vec<Point3> = ch[1..].iter().map(|&j| ppos(pose, j)).collect();
        // Finger radius: median distance of vertices near segment 2.
        let mid = lerp(rest[1], rest[2], 0.5);
        let seg = length(sub(rest[2], rest[1]));
        let mut near: Vec<f32> = pos
            .iter()
            .filter(|p| length(sub(**p, mid)) < 0.6 * seg)
            .map(|p| polyline_distance(&rest, *p))
            .collect();
        if near.is_empty() {
            continue;
        }
        near.sort_by(f32::total_cmp);
        let r = near[near.len() / 2];
        let mask: Vec<bool> = pos
            .iter()
            .map(|p| {
                let d = polyline_distance(&rest, *p);
                if d > 1.6 * r {
                    return false;
                }
                let near_knuckle = [rest[1], rest[2]].iter().any(|k| {
                    let along = dot(sub(*p, *k), normalize(sub(rest[2], rest[0])));
                    along.abs() < r
                });
                // Dorsal half and sides: offset not towards the palm.
                let (t, _) = meshforge::weights::skeleton_roles::seg_closest(
                    rest[0],
                    rest[rest.len() - 1],
                    *p,
                );
                let c = lerp(rest[0], rest[rest.len() - 1], t);
                near_knuckle && dot(sub(*p, c), palm) < 0.3 * r
            })
            .collect();
        out.push((f, mask, rest, pc));
    }
    out
}

/// Unit direction, in the rest frame and perpendicular to the finger, in
/// which `pose` moves the finger's last joint relative to its first
/// phalanx: the inner side of the bend. `None` when the finger is straight.
pub fn bend_side(s: &Skeleton, chain: &[usize], pose: &[Mat4]) -> Option<Vec3> {
    let (f1, fl) = (chain[1], chain[chain.len() - 1]);
    let sk = meshforge::math::mat4_mul(&pose[f1], &s.inverse_bind(f1)?);
    let inv = meshforge::math::mat4_inverse(&sk)?;
    let p = meshforge::math::mat4_transform_point(&inv, ppos(pose, fl));
    let (r1, rl) = (jpos(s, f1), jpos(s, fl));
    let d = normalize(sub(rl, r1));
    let disp = sub(p, rl);
    let q = sub(disp, d.map(|c| c * dot(disp, d)));
    (length(q) > 0.05 * length(sub(rl, r1))).then(|| normalize(q))
}

/// Shoulder balloon (garment-free): outward excess of the shoulder-region
/// body surface around the posed upper-arm axis, beyond its rest radius
/// around the rest axis. Region: within `1.5 ×` the upper arm's median
/// radius of the upper arm's first half. Returns `(max, p95)` in model units.
pub fn shoulder_balloon(
    pos: &[Point3],
    w: &[Influences4],
    s: &Skeleton,
    side: &str,
    pose: &[Mat4],
) -> (f32, f32) {
    shoulder_balloon_src(pos, pos, w, s, side, pose)
}

/// [`shoulder_balloon`] skinning `src` against the rest `pos`.
pub fn shoulder_balloon_src(
    pos: &[Point3],
    src: &[Point3],
    w: &[Influences4],
    s: &Skeleton,
    side: &str,
    pose: &[Mat4],
) -> (f32, f32) {
    let (Some(a), Some(f)) = (
        find(s, &format!("{side}Arm")),
        find(s, &format!("{side}ForeArm")),
    ) else {
        return (0.0, 0.0);
    };
    let (a0, a1) = (jpos(s, a), jpos(s, f));
    let mid = lerp(a0, a1, 0.5);
    let mut near: Vec<f32> = pos
        .iter()
        .filter(|p| length(sub(**p, mid)) < 0.25 * length(sub(a1, a0)))
        .map(|p| {
            meshforge::weights::skeleton_roles::seg_closest(a0, a1, *p)
                .1
                .sqrt()
        })
        .collect();
    if near.is_empty() {
        return (0.0, 0.0);
    }
    near.sort_by(f32::total_cmp);
    let r = near[near.len() / 2];
    let mask: Vec<bool> = pos
        .iter()
        .map(|p| {
            let (t, d2) = meshforge::weights::skeleton_roles::seg_closest(a0, a1, *p);
            t < 0.5 && d2.sqrt() < 1.5 * r
        })
        .collect();
    let q = skin_lbs(src, w, s, pose);
    radial_excess(pos, &q, &mask, (a0, a1), (ppos(pose, a), ppos(pose, f)))
}

/// Candy-wrapper: minimum section area ratio along the forearm (planes
/// perpendicular to the forearm, 10%–100% of elbow→wrist, radius-limited).
pub fn forearm_section_ratio(
    pos: &[Point3],
    tris: &[[u32; 3]],
    w: &[Influences4],
    s: &Skeleton,
    side: &str,
    pose: &[Mat4],
) -> f32 {
    forearm_section_ratio_src(pos, pos, tris, w, s, side, pose)
}

/// [`forearm_section_ratio`] skinning `src` against the rest `pos`.
pub fn forearm_section_ratio_src(
    pos: &[Point3],
    src: &[Point3],
    tris: &[[u32; 3]],
    w: &[Influences4],
    s: &Skeleton,
    side: &str,
    pose: &[Mat4],
) -> f32 {
    let (Some(fa), Some(h)) = (
        find(s, &format!("{side}ForeArm")),
        find(s, &format!("{side}Hand")),
    ) else {
        return 1.0;
    };
    let q = skin_lbs(src, w, s, pose);
    let (e0, h0) = (jpos(s, fa), jpos(s, h));
    let (e1, h1) = (ppos(pose, fa), ppos(pose, h));
    let len = length(sub(h0, e0));
    let mut worst = f32::INFINITY;
    for i in 1..=10 {
        let t = i as f32 / 10.0;
        let rest = cross_section_area(pos, tris, lerp(e0, h0, t), sub(h0, e0), 0.35 * len);
        let now = cross_section_area(&q, tris, lerp(e1, h1, t), sub(h1, e1), 0.35 * len);
        if rest > 0.0 {
            worst = worst.min((now / rest) as f32);
        }
    }
    worst
}

/// Volume change of a closed body under `pose`.
pub fn volume_change(
    pos: &[Point3],
    tris: &[[u32; 3]],
    w: &[Influences4],
    s: &Skeleton,
    pose: &[Mat4],
) -> f64 {
    volume_change_src(pos, pos, tris, w, s, pose)
}

/// [`volume_change`] skinning `src` against the rest `pos`.
pub fn volume_change_src(
    pos: &[Point3],
    src: &[Point3],
    tris: &[[u32; 3]],
    w: &[Influences4],
    s: &Skeleton,
    pose: &[Mat4],
) -> f64 {
    let q = skin_lbs(src, w, s, pose);
    volume(&q, tris) / volume(pos, tris) - 1.0
}

/// Rest-pose quality: dominant flip vertices, islands under 3 vertices, max
/// and p99 weight gradient.
pub fn rest_quality(
    pos: &[Point3],
    tris: &[[u32; 3]],
    w: &[Influences4],
    s: &Skeleton,
) -> (usize, usize, f32, f32) {
    let (g, g99) = weight_gradient(pos, tris, w, &bone_lengths(s));
    (
        dominant_flip_vertices(pos.len(), tris, w),
        dominant_islands(pos.len(), tris, w),
        g,
        g99,
    )
}
