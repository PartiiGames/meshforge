//! Shared helpers for the auto_weights tests: synthetic shapes, the CC0
//! MakeHuman body loader, a naive nearest-bone baseline and metric wrappers.
#![allow(dead_code, clippy::needless_range_loop)]

use meshforge::math::{length, sub, Mat4, MAT4_IDENTITY};
use meshforge::weights::skeleton_roles::{default_roles, Rig};
use meshforge::weights::Influences4;
use meshforge::{Point3, Skeleton};
use std::path::PathBuf;

pub type Tris = Vec<[u32; 3]>;

pub fn at(p: Point3) -> Mat4 {
    let mut m = MAT4_IDENTITY;
    m[12] = p[0];
    m[13] = p[1];
    m[14] = p[2];
    m
}

pub fn flat(t: &[[u32; 3]]) -> Vec<u32> {
    t.iter().flatten().copied().collect()
}

/// Capped cylinder along +X from `x0` to `x1`, radius `r`, `seg` sides and
/// ring x-positions `xs` (must start at x0 and end at x1). Outward CCW.
pub fn cylinder_rings(xs: &[f32], r: f32, seg: usize) -> (Vec<Point3>, Tris) {
    let mut p = Vec::new();
    let mut t = Vec::new();
    for &x in xs {
        for k in 0..seg {
            let a = 2.0 * std::f32::consts::PI * k as f32 / seg as f32;
            p.push([x, r * a.cos(), r * a.sin()]);
        }
    }
    let nr = xs.len();
    for i in 0..nr - 1 {
        for k in 0..seg {
            let a = (i * seg + k) as u32;
            let b = (i * seg + (k + 1) % seg) as u32;
            let c = a + seg as u32;
            let d = b + seg as u32;
            t.push([a, b, d]);
            t.push([a, d, c]);
        }
    }
    let c0 = p.len() as u32;
    p.push([xs[0], 0.0, 0.0]);
    let c1 = p.len() as u32;
    p.push([xs[nr - 1], 0.0, 0.0]);
    let last = ((nr - 1) * seg) as u32;
    for k in 0..seg as u32 {
        let k1 = (k + 1) % seg as u32;
        t.push([c0, k1, k]);
        t.push([c1, last + k, last + k1]);
    }
    (p, t)
}

/// Evenly spaced rings.
pub fn cylinder(x0: f32, x1: f32, r: f32, seg: usize, rings: usize) -> (Vec<Point3>, Tris) {
    let xs: Vec<f32> = (0..rings)
        .map(|i| x0 + (x1 - x0) * i as f32 / (rings - 1) as f32)
        .collect();
    cylinder_rings(&xs, r, seg)
}

/// A chain skeleton along +X: `Root`, then `names[i]` at `xs[i]`.
pub fn chain_skeleton(names: &[&str], xs: &[f32]) -> Skeleton {
    let mut s = Skeleton::with_root("Root");
    let mut parent = 0u16;
    for (n, &x) in names.iter().zip(xs) {
        parent = s.add_bone(n, Some(parent), at([x, 0.0, 0.0])).unwrap();
    }
    s
}

/// Surface of a union of voxels (boundary quads, triangulated, welded
/// grid vertices), then `smooth` Laplacian iterations to round it.
pub fn voxel_surface(
    filled: &dyn Fn(i32, i32, i32) -> bool,
    lo: [i32; 3],
    hi: [i32; 3],
    h: f32,
    smooth_iters: usize,
) -> (Vec<Point3>, Tris) {
    use std::collections::HashMap;
    let mut id: HashMap<[i32; 3], u32> = HashMap::new();
    let mut p: Vec<Point3> = Vec::new();
    let mut t: Tris = Vec::new();
    let mut vert = |c: [i32; 3], p: &mut Vec<Point3>| -> u32 {
        *id.entry(c).or_insert_with(|| {
            p.push([c[0] as f32 * h, c[1] as f32 * h, c[2] as f32 * h]);
            (p.len() - 1) as u32
        })
    };
    for x in lo[0]..hi[0] {
        for y in lo[1]..hi[1] {
            for z in lo[2]..hi[2] {
                if !filled(x, y, z) {
                    continue;
                }
                // 6 faces; emit where the neighbour is empty. Corners CCW seen from outside.
                let faces: [([i32; 3], [[i32; 3]; 4]); 6] = [
                    ([1, 0, 0], [[1, 0, 0], [1, 1, 0], [1, 1, 1], [1, 0, 1]]),
                    ([-1, 0, 0], [[0, 0, 0], [0, 0, 1], [0, 1, 1], [0, 1, 0]]),
                    ([0, 1, 0], [[0, 1, 0], [0, 1, 1], [1, 1, 1], [1, 1, 0]]),
                    ([0, -1, 0], [[0, 0, 0], [1, 0, 0], [1, 0, 1], [0, 0, 1]]),
                    ([0, 0, 1], [[0, 0, 1], [1, 0, 1], [1, 1, 1], [0, 1, 1]]),
                    ([0, 0, -1], [[0, 0, 0], [0, 1, 0], [1, 1, 0], [1, 0, 0]]),
                ];
                for (n, q) in faces {
                    if filled(x + n[0], y + n[1], z + n[2]) {
                        continue;
                    }
                    let v = q.map(|c| vert([x + c[0], y + c[1], z + c[2]], &mut p));
                    t.push([v[0], v[1], v[2]]);
                    t.push([v[0], v[2], v[3]]);
                }
            }
        }
    }
    // Umbrella smoothing.
    let n = p.len();
    let mut nb: Vec<Vec<u32>> = vec![Vec::new(); n];
    for tri in &t {
        for k in 0..3 {
            let (a, b) = (tri[k], tri[(k + 1) % 3]);
            if !nb[a as usize].contains(&b) {
                nb[a as usize].push(b);
                nb[b as usize].push(a);
            }
        }
    }
    for _ in 0..smooth_iters {
        let old = p.clone();
        for v in 0..n {
            let mut c = [0f32; 3];
            for &u in &nb[v] {
                for k in 0..3 {
                    c[k] += old[u as usize][k];
                }
            }
            let m = nb[v].len().max(1) as f32;
            for k in 0..3 {
                p[v][k] = 0.5 * old[v][k] + 0.5 * c[k] / m;
            }
        }
    }
    (p, t)
}

// ---------------------------------------------------------------- CC0 body

pub fn cc0_dir() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../testdata/cc0/makehuman")
}

/// Positions and triangles of an OBJ (v / f lines only, faces fanned).
pub fn load_obj(text: &str) -> (Vec<Point3>, Tris) {
    let mut p = Vec::new();
    let mut t = Vec::new();
    for l in text.lines() {
        let mut it = l.split_whitespace();
        match it.next() {
            Some("v") => {
                let v: Vec<f32> = it.take(3).map(|x| x.parse().unwrap()).collect();
                p.push([v[0], v[1], v[2]]);
            }
            Some("f") => {
                let f: Vec<u32> = it
                    .map(|x| x.split('/').next().unwrap().parse::<u32>().unwrap() - 1)
                    .collect();
                for k in 1..f.len() - 1 {
                    t.push([f[0], f[k], f[k + 1]]);
                }
            }
            _ => {}
        }
    }
    (p, t)
}

/// Groups of MakeHuman's original base.obj (decimetres → metres).
pub fn load_obj_groups(text: &str, scale: f32) -> (Vec<Point3>, Vec<(String, Tris)>) {
    let mut p = Vec::new();
    let mut groups: Vec<(String, Tris)> = Vec::new();
    for l in text.lines() {
        let mut it = l.split_whitespace();
        match it.next() {
            Some("v") => {
                let v: Vec<f32> = it
                    .take(3)
                    .map(|x| x.parse::<f32>().unwrap() * scale)
                    .collect();
                p.push([v[0], v[1], v[2]]);
            }
            Some("g") => groups.push((it.next().unwrap_or("").to_string(), Vec::new())),
            Some("f") => {
                let f: Vec<u32> = it
                    .map(|x| x.split('/').next().unwrap().parse::<u32>().unwrap() - 1)
                    .collect();
                let g = &mut groups.last_mut().unwrap().1;
                for k in 1..f.len() - 1 {
                    g.push([f[0], f[k], f[k + 1]]);
                }
            }
            _ => {}
        }
    }
    (p, groups)
}

/// The CC0 skeleton (`name parent x y z` per line).
pub fn load_skeleton(text: &str) -> Skeleton {
    let mut s = Skeleton::new();
    for l in text.lines() {
        if l.starts_with('#') || l.trim().is_empty() {
            continue;
        }
        let f: Vec<&str> = l.split_whitespace().collect();
        let parent: i32 = f[1].parse().unwrap();
        let p = [
            f[2].parse().unwrap(),
            f[3].parse().unwrap(),
            f[4].parse().unwrap(),
        ];
        s.add_bone(f[0], (parent >= 0).then_some(parent as u16), at(p))
            .unwrap();
    }
    s
}

pub struct Cc0 {
    pub positions: Vec<Point3>,
    pub tris: Tris,
    pub skel: Skeleton,
}

/// `tier` in `full`, `game`, `phone`.
pub fn cc0_body(tier: &str) -> Cc0 {
    let d = cc0_dir();
    let (positions, tris) =
        load_obj(&std::fs::read_to_string(d.join(format!("body_{tier}.obj"))).unwrap());
    let skel = load_skeleton(&std::fs::read_to_string(d.join("skeleton.txt")).unwrap());
    Cc0 {
        positions,
        tris,
        skel,
    }
}

// ---------------------------------------------------------------- baseline

/// Naive baseline: every vertex fully on the nearest bone segment (roles
/// Deform/Finger, no visibility, no twist).
pub fn nearest_bone_weights(pos: &[Point3], skel: &Skeleton) -> Vec<Influences4> {
    let rig = Rig::new(skel, &default_roles(skel));
    pos.iter()
        .map(|&p| {
            let b = rig
                .bones
                .iter()
                .min_by(|a, b| a.closest(p).1.total_cmp(&b.closest(p).1))
                .unwrap();
            ([b.joint, 0, 0, 0], [1.0, 0.0, 0.0, 0.0])
        })
        .collect()
}

/// Checks the output contract: rows non-empty, finite, descending, sum 1.
pub fn check_rows(rows: &[Influences4], joints: usize) {
    for (v, (j, w)) in rows.iter().enumerate() {
        let s: f32 = w.iter().sum();
        assert!((s - 1.0).abs() < 1e-5, "row {v} sums to {s}");
        assert!(
            w.iter().all(|x| x.is_finite() && *x >= 0.0),
            "row {v}: {w:?}"
        );
        assert!(w[0] > 0.0, "row {v} empty");
        for k in 1..4 {
            assert!(w[k] <= w[k - 1], "row {v} not descending: {w:?}");
        }
        for k in 0..4 {
            assert!((j[k] as usize) < joints, "row {v} joint {}", j[k]);
        }
    }
}

pub fn dist(a: Point3, b: Point3) -> f32 {
    length(sub(a, b))
}

pub fn joint_pos(s: &Skeleton, name: &str) -> Point3 {
    let j = s.find(name).unwrap_or_else(|| panic!("no joint {name}"));
    let m = &s.bones[j as usize].bind;
    [m[12], m[13], m[14]]
}

pub fn weight_of(row: &Influences4, j: u16) -> f32 {
    (0..4).filter(|&k| row.0[k] == j).map(|k| row.1[k]).sum()
}

/// Locality checks (design §20.8): a row counts as changed when some
/// joint's weight differs by more than this. Below it the difference is
/// f32 rounding carried through a solve (hlab's hero woman: 4 cuff rows at
/// 0.45 vs 0.45000002), while the leaks the checks hunt are near 0.04.
pub const ROW_CHANGE_EPS: f32 = 1e-6;

/// Largest difference of one joint's weight between two rows (joints
/// matched by id, a missing joint weighing 0).
/// The locality gate's `belly` region (design §20.10), shared by
/// `locality_ref` and `cc0_shoulder_style`: between the `Hips` and `Spine2`
/// joints' heights, in front of the `Spine` joint, within 0.7 of the
/// shoulders' half span of the midline, measured as the clavicle pass does
/// (the midline through the `Neck` joint, the half span from it to that
/// side's arm joint). Joints are found by name after any `prefix:`.
pub fn belly_region(s: &Skeleton) -> impl Fn(Point3) -> bool {
    let j = |n: &str| {
        let b = s
            .bones
            .iter()
            .find(|b| b.name.rsplit(':').next() == Some(n))
            .unwrap_or_else(|| panic!("belly region: no {n} joint"));
        [b.bind[12], b.bind[13], b.bind[14]]
    };
    let (hips, spine, s2, la, ra, nk) =
        (j("Hips"), j("Spine"), j("Spine2"), j("LeftArm"), j("RightArm"), j("Neck"));
    let cx = nk[0];
    move |p: Point3| {
        let a = if (p[0] - cx) * (la[0] - cx) > 0.0 { la } else { ra };
        p[1] > hips[1] && p[1] < s2[1] && p[2] > spine[2] && (p[0] - cx).abs() < 0.7 * (a[0] - cx).abs()
    }
}

pub fn row_delta(a: &Influences4, b: &Influences4) -> f32 {
    a.0.iter()
        .chain(&b.0)
        .map(|&j| (weight_of(a, j) - weight_of(b, j)).abs())
        .fold(0.0, f32::max)
}

/// Whether a locality check counts the row as changed ([`ROW_CHANGE_EPS`]).
pub fn row_changed(a: &Influences4, b: &Influences4) -> bool {
    row_delta(a, b) > ROW_CHANGE_EPS
}
pub mod humanoid;
