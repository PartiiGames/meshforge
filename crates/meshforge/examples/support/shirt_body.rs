//! A T-shirt draped on a real body mesh (any skinned glTF wearer), and the
//! shoulder-line measures used to judge it. Shared by
//! `examples/shirt_on_body.rs` and `tests/shirt_on_body.rs`.
//!
//! The flow, all with meshforge's own pieces:
//! 1. [`load_body`]: import the glTF, pose its upper arms to `arm_deg`
//!    below horizontal straight out to the sides (linear blend skinning of
//!    the file's own weights, a rotation of the upper-arm bones about their
//!    joints), drop faces of named materials (hair cards), and keep the
//!    rest as one static collider surface. The body is never drawn.
//! 2. [`measure`]: chest, waist, arm girth, shoulder width and height from
//!    the posed mesh and its shoulder joints.
//! 3. [`place_on_body`]: the walker's [`walker::tshirt_on`] sews a shirt of
//!    those sizes on a capsule body of the same sizes (the shirt placer
//!    takes arms up to 45 degrees down, as the capsule's are), the shirt is
//!    moved so the capsule's shoulder joints meet the body's, and any point
//!    left inside the real body is lifted just outside it.
//! 4. [`drape`]: [`ClothSim`] with the shirt's flat pattern as its rest and
//!    no pins: it hangs from the body's shoulders under gravity, first with
//!    little friction (so it slides to where the real shoulders hold it),
//!    then with the knit's own until it is at rest.
//! 5. [`shoulder_profiles`]: rays from each shoulder joint in planes
//!    across the shoulder (front-back offsets) trace the shirt's outline
//!    from the neckline over the shoulder and down the sleeve, and the
//!    body's along the same rays; [`ProfileStats`] gives the largest turn
//!    between 1 cm steps, concave turns, and the dip below the chord from
//!    the neckline to the shoulder top.
//!
//! Y up, facing +Z, the wearer's left on +X (as [`tshirt`](meshforge::ops::garment::tshirt)).

#![allow(dead_code)]

use meshforge::math::{add, cross, dot, length, mat4_inverse, mat4_mul, normalize, scale, sub, Mat4, Point3, Vec3};
use meshforge::ops::cloth::{
    crossings_triangles, ClothCollider, ClothOptions, ClothReport, ClothRest, ClothSim, RestPanels, SelfExclusion, UntangleOptions, UntangleReport,
};
use meshforge::ops::garment::walker::{self, knit_jersey, BodyParams, CapsuleBody};
use meshforge::ops::garment::{Garment, TshirtParams};
use meshforge::{AttrData, AttrDomain, Mesh};

/// How a body file is read and posed.
#[derive(Clone, Debug)]
pub struct LoadOptions {
    /// Upper-arm bones (left, right).
    pub arm_bones: [String; 2],
    /// The bones at the elbows (left, right): the arm runs from the upper
    /// arm's joint to these.
    pub elbow_bones: [String; 2],
    /// Upper arms posed this far below horizontal, straight out to the
    /// sides; None: as they are in the file (its bind pose).
    pub arm_deg: Option<f32>,
    /// Faces whose material name contains one of these (any case) are left
    /// out of the collider (hair cards are open, two-sided strips).
    pub drop_materials: Vec<String>,
}

impl Default for LoadOptions {
    fn default() -> Self {
        LoadOptions {
            arm_bones: ["mixamorig:LeftArm".into(), "mixamorig:RightArm".into()],
            elbow_bones: ["mixamorig:LeftForeArm".into(), "mixamorig:RightForeArm".into()],
            // 40 down: hlab's file pose (about 48) drapes worse (more
            // crossings and strain; HANDOFF round 3).
            arm_deg: Some(walker::REST_ARM_DEG),
            drop_materials: vec!["hair".into()],
        }
    }
}

/// A posed body: the collider surface and its shoulder joints.
#[derive(Clone, Debug)]
pub struct Body {
    /// Posed positions (only those the kept triangles use).
    pub positions: Vec<Point3>,
    /// Kept triangles.
    pub triangles: Vec<[u32; 3]>,
    /// Shoulder joints (left +X, right -X).
    pub shoulders: [Point3; 2],
    /// Elbows after posing.
    pub elbows: [Point3; 2],
    /// The upper arms' angles below horizontal in the file (left, right).
    pub arm_deg_in_file: [f32; 2],
    /// Triangles left out by material.
    pub dropped_triangles: usize,
    /// Per position, the nearest point on the posed skeleton (the segments
    /// from each skinning bone's parent to it): what [`Body::shrunk`]
    /// shrinks towards.
    pub cores: Vec<Point3>,
    /// Per position: its core is on an arm (the upper-arm bone or below).
    pub on_arm: Vec<bool>,
    /// The skeleton segments the cores are on.
    pub segments: Vec<(Point3, Point3)>,
    /// The upper arms' angle below horizontal as posed (mean of the two).
    pub arm_deg: f32,
    /// The file's non-joint nodes parented to a bone (hlab's
    /// `socket_*`), posed with it: (name, position).
    pub sockets: Vec<(String, Point3)>,
}

/// The armpit webs [`Body::with_armpit_webs`] adds: capsules of
/// `radius` from inside the torso (`inboard` in from the shoulder joint,
/// `drop` below it) to inside the upper arm (`along` its length from the
/// joint, 2 cm under its line), one per side. They fill the crease
/// between arm and side, as a shirt's underarm bridges it, so cloth is
/// not squeezed into it (m).
#[derive(Clone, Copy, Debug)]
pub struct ArmpitWebs {
    pub radius: f32,
    pub inboard: f32,
    pub drop: f32,
    pub along: f32,
}

impl Default for ArmpitWebs {
    fn default() -> Self {
        ArmpitWebs { radius: 0.06, inboard: 0.06, drop: 0.10, along: 0.14 }
    }
}

impl Body {
    /// The body with two closed armpit webs ([`ArmpitWebs`]) added to its
    /// surface (each web's core is its own axis, so it grows in with the
    /// body; not on the arms). Human-specific: picked from the shoulder
    /// joints and elbows.
    pub fn with_armpit_webs(&self, w: &ArmpitWebs) -> Body {
        let mut b = self.clone();
        for k in 0..2 {
            let side = if k == 0 { 1.0f32 } else { -1.0 };
            let j = self.shoulders[k];
            let d = normalize(sub(self.elbows[k], j));
            let below = normalize(cross(d, [0.0, 0.0, side]));
            let p1 = [j[0] - side * w.inboard, j[1] - w.drop, j[2]];
            let p2 = add(add(j, scale(d, w.along)), scale(below, 0.02));
            let axis = sub(p2, p1);
            let len = length(axis);
            let u = scale(axis, 1.0 / len);
            let m = Mesh::capsule(w.radius, len + 2.0 * w.radius, 24, 6);
            let k_ax = cross([0.0, 1.0, 0.0], u);
            let ang = libm::atan2f(length(k_ax), u[1]);
            let rot = if length(k_ax) > 1e-6 { mat_rotate(normalize(k_ax), ang) } else { mat_translate([0.0; 3]) };
            let mid = scale(add(p1, p2), 0.5);
            let base = b.positions.len() as u32;
            let mut slot = vec![u32::MAX; m.vertex_slots()];
            for (i, p) in m.positions().iter().enumerate() {
                let q = add(mat_apply(&rot, *p), mid);
                slot[i] = (b.positions.len() as u32) - base;
                b.positions.push(q);
                b.cores.push(nearest_on_segments(q, &[(p1, p2)]).0);
                b.on_arm.push(false);
            }
            for f in m.faces() {
                let vs: Vec<u32> = m.face_vertices(f).map(|v| base + slot[v.index()]).collect();
                for i in 1..vs.len().saturating_sub(1) {
                    b.triangles.push([vs[0], vs[i], vs[i + 1]]);
                }
            }
        }
        b
    }

    /// A socket's posed position by name.
    pub fn socket(&self, name: &str) -> Option<Point3> {
        self.sockets.iter().find(|(n, _)| n == name).map(|(_, p)| *p)
    }

    /// The body with every point moved towards its skeleton core, to `g`
    /// of its distance (1: as it is).
    pub fn shrunk(&self, g: f32) -> Vec<Point3> {
        self.grown(g, g)
    }

    /// As [`Body::shrunk`], the arms (positions [`Body::on_arm`]) to
    /// `arms` and the rest to `rest`.
    pub fn grown(&self, rest: f32, arms: f32) -> Vec<Point3> {
        self.positions
            .iter()
            .zip(&self.cores)
            .zip(&self.on_arm)
            .map(|((p, c), a)| add(*c, scale(sub(*p, *c), if *a { arms } else { rest })))
            .collect()
    }
}

fn nearest_on_segments(p: Point3, segs: &[(Point3, Point3)]) -> (Point3, usize) {
    let mut best = (f32::INFINITY, p, 0);
    for (k, &(a, b)) in segs.iter().enumerate() {
        let ab = sub(b, a);
        let t = (dot(sub(p, a), ab) / dot(ab, ab).max(1e-12)).clamp(0.0, 1.0);
        let q = add(a, scale(ab, t));
        let d = length(sub(p, q));
        if d < best.0 {
            best = (d, q, k);
        }
    }
    (best.1, best.2)
}

fn mat_translate(t: Vec3) -> Mat4 {
    let mut m = [0.0; 16];
    m[0] = 1.0;
    m[5] = 1.0;
    m[10] = 1.0;
    m[15] = 1.0;
    m[12] = t[0];
    m[13] = t[1];
    m[14] = t[2];
    m
}

/// Rotation by `angle` (radians) about unit axis `k`, column-major.
fn mat_rotate(k: Vec3, angle: f32) -> Mat4 {
    let (s, c) = (libm::sinf(angle), libm::cosf(angle));
    let t = 1.0 - c;
    let r = [
        [c + t * k[0] * k[0], t * k[0] * k[1] - s * k[2], t * k[0] * k[2] + s * k[1]],
        [t * k[1] * k[0] + s * k[2], c + t * k[1] * k[1], t * k[1] * k[2] - s * k[0]],
        [t * k[2] * k[0] - s * k[1], t * k[2] * k[1] + s * k[0], c + t * k[2] * k[2]],
    ];
    let mut m = [0.0; 16];
    for row in 0..3 {
        for col in 0..3 {
            m[col * 4 + row] = r[row][col];
        }
    }
    m[15] = 1.0;
    m
}

fn translation(m: &Mat4) -> Point3 {
    [m[12], m[13], m[14]]
}

/// Reads and poses a body; see the module docs.
pub fn load_body(bytes: &[u8], o: &LoadOptions) -> Result<Body, String> {
    let scene = meshforge::io::gltf::import(bytes).map_err(|e| format!("import: {e}"))?;
    let materials: Vec<String> = meshforge::io::gltf::read_materials(bytes)
        .map_err(|e| format!("materials: {e}"))?
        .into_iter()
        .map(|m| m.name.to_lowercase())
        .collect();
    let obj = scene
        .objects
        .iter()
        .find(|ob| ob.skeleton.is_some() && ob.mesh.skin_weights().is_some())
        .ok_or("no skinned object in the file")?;
    let skel = &scene.skeletons[obj.skeleton.unwrap()];
    let mesh = &obj.mesh;
    let bone = |n: &str| {
        skel.find(n).ok_or_else(|| {
            let arms: Vec<&str> = skel.bones.iter().map(|b| b.name.as_str()).filter(|b| b.contains("Arm")).collect();
            format!("no bone {n} (bones with Arm: {arms:?})")
        })
    };
    let mut local: Vec<Option<Mat4>> = vec![None; skel.bones.len()];
    let mut shoulders = [[0.0; 3]; 2];
    let mut arm_deg_in_file = [0.0; 2];
    for k in 0..2 {
        let side = if k == 0 { 1.0f32 } else { -1.0 };
        let (a, e) = (bone(&o.arm_bones[k])? as usize, bone(&o.elbow_bones[k])? as usize);
        let bind = skel.bones[a].bind;
        let j = translation(&bind);
        let d0 = normalize(sub(translation(&skel.bones[e].bind), j));
        if j[0] * side <= 0.0 || d0[0] * side <= 0.0 {
            return Err(format!(
                "the {} arm ({}) is not on the {} side: the body must stand Y up facing +Z, its left on +X",
                if k == 0 { "left" } else { "right" },
                o.arm_bones[k],
                if k == 0 { "+X" } else { "-X" }
            ));
        }
        arm_deg_in_file[k] = libm::asinf(-d0[1]).to_degrees();
        let Some(arm_deg) = o.arm_deg else {
            shoulders[k] = j;
            continue;
        };
        let a1 = arm_deg.to_radians();
        let d1 = [side * libm::cosf(a1), -libm::sinf(a1), 0.0];
        let ax = cross(d0, d1);
        let ang = libm::atan2f(length(ax), dot(d0, d1));
        if length(ax) > 1e-7 {
            // World rotation about the joint, M = T(j) R T(-j); in the
            // bone's bind frame (its parents unposed): bind⁻¹ M bind.
            let m = mat4_mul(&mat4_mul(&mat_translate(j), &mat_rotate(normalize(ax), ang)), &mat_translate(scale(j, -1.0)));
            let inv = mat4_inverse(&bind).ok_or("singular bind")?;
            local[a] = Some(mat4_mul(&mat4_mul(&inv, &m), &bind));
        }
        shoulders[k] = j;
    }
    let world = skel.pose_world(&local);
    let elbows = [0, 1].map(|k| translation(&world[skel.find(&o.elbow_bones[k]).unwrap() as usize]));
    let skin = skel.skin_matrices(&local);
    let mut slots: Vec<Point3> = mesh.positions().to_vec();
    meshforge::skin::skin_positions(&mut slots, mesh.skin_weights().unwrap(), &skin);
    let mat = match mesh.attr(AttrDomain::Face, "material") {
        Some(AttrData::I32(v)) => Some(v),
        _ => None,
    };
    let mut map = vec![u32::MAX; slots.len()];
    let (mut positions, mut triangles) = (Vec::new(), Vec::new());
    let mut dropped = 0;
    for f in mesh.faces() {
        let m = mat.and_then(|m| m.get(f.index())).copied().unwrap_or(-1);
        let name = usize::try_from(m).ok().and_then(|m| materials.get(m)).map(String::as_str).unwrap_or("");
        let vs: Vec<usize> = mesh.face_vertices(f).map(|v| v.index()).collect();
        let tris = vs.len().saturating_sub(2);
        if o.drop_materials.iter().any(|d| !d.is_empty() && name.contains(&d.to_lowercase())) {
            dropped += tris;
            continue;
        }
        for i in 1..vs.len().saturating_sub(1) {
            let t = [vs[0], vs[i], vs[i + 1]].map(|v| {
                if map[v] == u32::MAX {
                    map[v] = positions.len() as u32;
                    positions.push(slots[v]);
                }
                map[v]
            });
            triangles.push(t);
        }
    }
    if triangles.is_empty() {
        return Err("no triangles left".into());
    }
    // Skeleton segments of the bones that skin something.
    let mut used = vec![false; skel.bones.len()];
    for (_, inf) in mesh.skin_weights().unwrap().iter() {
        for i in inf {
            if i.weight > 0.0 {
                if let Some(u) = used.get_mut(i.bone as usize) {
                    *u = true;
                }
            }
        }
    }
    // A bone is on an arm when it is an upper-arm bone or below one.
    let arm_ids = [bone(&o.arm_bones[0])? as usize, bone(&o.arm_bones[1])? as usize];
    let below_arm = |mut j: usize| loop {
        if arm_ids.contains(&j) {
            break true;
        }
        match skel.bones[j].parent {
            Some(pa) => j = pa as usize,
            None => break false,
        }
    };
    let (segs, seg_arm): (Vec<(Point3, Point3)>, Vec<bool>) = skel
        .bones
        .iter()
        .enumerate()
        .filter(|(j, _)| used[*j])
        .filter_map(|(j, bn)| bn.parent.map(|pa| ((translation(&world[pa as usize]), translation(&world[j])), below_arm(j))))
        .filter(|((a, b), _)| length(sub(*a, *b)) > 1e-4)
        .unzip();
    if segs.is_empty() {
        return Err("no skeleton segments".into());
    }
    let (cores, on_arm): (Vec<Point3>, Vec<bool>) = positions
        .iter()
        .map(|p| {
            let (c, k) = nearest_on_segments(*p, &segs);
            (c, seg_arm[k])
        })
        .unzip();
    let sockets = read_sockets(bytes, skel, &skin)?;
    let arm_deg = 0.5 * [0, 1].iter().map(|&k| libm::asinf(-normalize(sub(elbows[k], shoulders[k]))[1]).to_degrees()).sum::<f32>();
    Ok(Body { positions, triangles, shoulders, elbows, arm_deg_in_file, dropped_triangles: dropped, cores, on_arm, segments: segs, arm_deg, sockets })
}

fn mat_apply(m: &Mat4, p: Point3) -> Point3 {
    [0, 1, 2].map(|r| m[r] * p[0] + m[4 + r] * p[1] + m[8 + r] * p[2] + m[12 + r])
}

/// The glTF node's local matrix (column-major), from `matrix` or TRS.
fn node_local(n: &serde_json::Value) -> Mat4 {
    let f = |k: &str, d: &[f32]| -> Vec<f32> {
        n.get(k).and_then(|v| v.as_array()).map(|a| a.iter().map(|x| x.as_f64().unwrap_or(0.0) as f32).collect()).unwrap_or_else(|| d.to_vec())
    };
    if n.get("matrix").is_some() {
        let m = f("matrix", &[0.0; 16]);
        let mut out = [0.0; 16];
        out.copy_from_slice(&m[..16]);
        return out;
    }
    let (t, q, sc) = (f("translation", &[0.0; 3]), f("rotation", &[0.0, 0.0, 0.0, 1.0]), f("scale", &[1.0; 3]));
    let (x, y, z, w) = (q[0], q[1], q[2], q[3]);
    let r = [
        [1.0 - 2.0 * (y * y + z * z), 2.0 * (x * y - z * w), 2.0 * (x * z + y * w)],
        [2.0 * (x * y + z * w), 1.0 - 2.0 * (x * x + z * z), 2.0 * (y * z - x * w)],
        [2.0 * (x * z - y * w), 2.0 * (y * z + x * w), 1.0 - 2.0 * (x * x + y * y)],
    ];
    let mut m = [0.0; 16];
    for row in 0..3 {
        for col in 0..3 {
            m[col * 4 + row] = r[row][col] * sc[col];
        }
        m[12 + row] = t[row];
    }
    m[15] = 1.0;
    m
}

/// The non-joint nodes named `socket_*` whose parent is a bone of `skel`,
/// at their bind position (the node chain) moved by that bone's skin
/// matrix in `skin`.
fn read_sockets(bytes: &[u8], skel: &meshforge::skin::Skeleton, skin: &[Mat4]) -> Result<Vec<(String, Point3)>, String> {
    if bytes.len() < 20 || &bytes[0..4] != b"glTF" {
        return Ok(Vec::new());
    }
    let len = u32::from_le_bytes(bytes[12..16].try_into().unwrap()) as usize;
    let json: serde_json::Value = serde_json::from_slice(&bytes[20..20 + len]).map_err(|e| format!("glTF JSON: {e}"))?;
    let nodes = json.get("nodes").and_then(|v| v.as_array()).cloned().unwrap_or_default();
    let mut parent = vec![usize::MAX; nodes.len()];
    for (i, n) in nodes.iter().enumerate() {
        for c in n.get("children").and_then(|v| v.as_array()).into_iter().flatten() {
            if let Some(c) = c.as_u64() {
                if let Some(p) = parent.get_mut(c as usize) {
                    *p = i;
                }
            }
        }
    }
    let name = |i: usize| nodes[i].get("name").and_then(|v| v.as_str()).unwrap_or("").to_string();
    let mut out = Vec::new();
    for i in 0..nodes.len() {
        let nm = name(i);
        if !nm.starts_with("socket_") || parent[i] == usize::MAX {
            continue;
        }
        let Some(bone) = skel.find(&name(parent[i])) else { continue };
        let mut m = node_local(&nodes[i]);
        let mut j = parent[i];
        while j != usize::MAX {
            m = mat4_mul(&node_local(&nodes[j]), &m);
            j = parent[j];
        }
        out.push((nm, mat_apply(&skin[bone as usize], translation(&m))));
    }
    Ok(out)
}

/// Taubin smoothing (lambda 0.5, mu -0.53, uniform weights over each
/// vertex's edge neighbours), `passes` pairs of passes: rounds off sharp
/// keels and folds of a layered, dressed surface while keeping its volume,
/// for a collision proxy.
pub fn taubin(pos: &[Point3], tris: &[[u32; 3]], passes: usize) -> Vec<Point3> {
    let n = pos.len();
    let mut nbr: Vec<Vec<u32>> = vec![Vec::new(); n];
    for t in tris {
        for k in 0..3 {
            let (a, b) = (t[k] as usize, t[(k + 1) % 3]);
            if !nbr[a].contains(&b) {
                nbr[a].push(b);
                nbr[b as usize].push(t[k]);
            }
        }
    }
    let mut x = pos.to_vec();
    for _ in 0..passes {
        for f in [0.5f32, -0.53] {
            let y: Vec<Point3> = (0..n)
                .map(|i| {
                    if nbr[i].is_empty() {
                        return x[i];
                    }
                    let m = nbr[i].iter().fold([0.0f32; 3], |m, &j| add(m, x[j as usize]));
                    let m = scale(m, 1.0 / nbr[i].len() as f32);
                    add(x[i], scale(sub(m, x[i]), f))
                })
                .collect();
            x = y;
        }
    }
    x
}

/// Shirt vertices more than 1 mm inside `col`, and the deepest (m).
pub fn pokes(x: &[Point3], col: &ClothCollider) -> (usize, f32) {
    let mut n = 0;
    let mut deep = 0.0f32;
    for p in x {
        if let Some(h) = col.query(*p, 0.05).filter(|h| h.signed_distance < 0.0) {
            deep = deep.max(-h.signed_distance);
            if h.signed_distance < -0.001 {
                n += 1;
            }
        }
    }
    (n, deep)
}

/// Perimeter of the convex hull of 2D points.
fn hull_perimeter(mut p: Vec<[f32; 2]>) -> f32 {
    if p.len() < 3 {
        return 0.0;
    }
    p.sort_by(|a, b| a[0].total_cmp(&b[0]).then(a[1].total_cmp(&b[1])));
    let cr = |o: [f32; 2], a: [f32; 2], b: [f32; 2]| (a[0] - o[0]) * (b[1] - o[1]) - (a[1] - o[1]) * (b[0] - o[0]);
    let mut h: Vec<[f32; 2]> = Vec::new();
    for pass in 0..2 {
        let start = h.len();
        let it: Box<dyn Iterator<Item = &[f32; 2]>> = if pass == 0 { Box::new(p.iter()) } else { Box::new(p.iter().rev()) };
        for &q in it {
            while h.len() >= start + 2 && cr(h[h.len() - 2], h[h.len() - 1], q) <= 0.0 {
                h.pop();
            }
            h.push(q);
        }
        h.pop();
    }
    (0..h.len())
        .map(|i| {
            let (a, b) = (h[i], h[(i + 1) % h.len()]);
            ((a[0] - b[0]).powi(2) + (a[1] - b[1]).powi(2)).sqrt()
        })
        .sum()
}

/// Where the triangles' edges cross the plane through `c` with normal `n`.
fn slice(pos: &[Point3], tris: &[[u32; 3]], c: Point3, n: Vec3) -> Vec<Point3> {
    let mut out = Vec::new();
    for t in tris {
        let p = t.map(|i| pos[i as usize]);
        let h = p.map(|q| dot(sub(q, c), n));
        for k in 0..3 {
            let (a, b) = (k, (k + 1) % 3);
            if (h[a] < 0.0) != (h[b] < 0.0) {
                let s = h[a] / (h[a] - h[b]);
                out.push(add(p[a], scale(sub(p[b], p[a]), s)));
            }
        }
    }
    out
}

/// Sizes measured on a posed body.
#[derive(Clone, Debug)]
pub struct Measured {
    pub height: f32,
    /// Largest girth (convex hull) of the chest just below the shoulders.
    pub chest: f32,
    /// Smallest girth between the chest and the hips.
    pub waist: f32,
    /// Mean upper-arm girth at half its length.
    pub arm_girth: f32,
    /// The capsule's shoulder width that puts its joints where the body's are.
    pub shoulder_width: f32,
    /// Per upper arm (left, right): the centre of its cross-sections
    /// (bounding boxes across the arm, from 45 to 75 % of its length) off
    /// the bone line (m, world; a sleeve hanging under the arm puts it
    /// below the bone).
    pub arm_centre: [Vec3; 2],
    /// Mean over the arms of the largest distance from that centre to the
    /// arm's surface in those sections (m): the radius a sleeve tube must
    /// clear.
    pub arm_reach: f32,
    /// Half-width (m from the centre line) of the collar or neck base
    /// in the shoulders' plane: the outermost step where the top outline
    /// falls more steeply than 45 degrees between the neck and 70 % of the
    /// way to the shoulder joint (a crew collar's edge, or where the neck
    /// meets the shoulders). None if there is none.
    pub collar_half: Option<f32>,
    /// The neck-side anchor (x from the centre line, y): the neck's
    /// half-width in the shoulders' plane 2 cm above the neck's front
    /// socket (`socket_neck_front`; without one, 8 cm above the joints).
    pub neck_side: [f32; 2],
}

/// Where the upper arm's cross-sections are measured (fractions of the
/// joint-to-elbow length).
pub const ARM_SECTIONS: [f32; 4] = [0.45, 0.55, 0.65, 0.75];

/// Measures `b`; see [`Measured`].
pub fn measure(b: &Body) -> Measured {
    let lo = b.positions.iter().map(|p| p[1]).fold(f32::INFINITY, f32::min);
    let hi = b.positions.iter().map(|p| p[1]).fold(f32::NEG_INFINITY, f32::max);
    let height = hi - lo;
    let s = height / 1.70;
    let jx = 0.5 * (b.shoulders[0][0] - b.shoulders[1][0]);
    let jy = 0.5 * (b.shoulders[0][1] + b.shoulders[1][1]);
    let girth = |y: f32, xmax: f32| {
        hull_perimeter(
            slice(&b.positions, &b.triangles, [0.0, y, 0.0], [0.0, 1.0, 0.0])
                .into_iter()
                .filter(|p| p[0].abs() < xmax)
                .map(|p| [p[0], p[2]])
                .collect(),
        )
    };
    let chest = (3..9).map(|k| girth(jy - 0.02 * k as f32, 0.9 * jx)).fold(0.0, f32::max);
    let waist = (0..=10)
        .map(|k| girth(jy - (0.30 + 0.02 * k as f32) * s, jx))
        .filter(|g| *g > 0.3)
        .fold(f32::INFINITY, f32::min);
    let mut arm = 0.0;
    let mut arm_centre = [[0.0f32; 3]; 2];
    let mut arm_reach = 0.0;
    for (k, centre) in arm_centre.iter_mut().enumerate() {
        let (j, e) = (b.shoulders[k], b.elbows[k]);
        let d = normalize(sub(e, j));
        let u = normalize(cross(d, [0.0, 0.0, 1.0]));
        let v = cross(d, u);
        let mut reach = 0.0f32;
        let (mut sum, mut n) = ([0.0f32; 3], 0);
        for f in ARM_SECTIONS {
            let c = add(j, scale(sub(e, j), f));
            let q: Vec<[f32; 2]> = slice(&b.positions, &b.triangles, c, d)
                .into_iter()
                .filter(|p| length(sub(*p, c)) < 0.11)
                .map(|p| [dot(sub(p, c), u), dot(sub(p, c), v)])
                .collect();
            if q.is_empty() {
                continue;
            }
            let lo = q.iter().fold([f32::INFINITY; 2], |m, p| [m[0].min(p[0]), m[1].min(p[1])]);
            let hi = q.iter().fold([f32::NEG_INFINITY; 2], |m, p| [m[0].max(p[0]), m[1].max(p[1])]);
            let m = [0.5 * (lo[0] + hi[0]), 0.5 * (lo[1] + hi[1])];
            reach = reach.max(q.iter().map(|p| libm::hypotf(p[0] - m[0], p[1] - m[1])).fold(0.0, f32::max));
            sum = add(sum, add(scale(u, m[0]), scale(v, m[1])));
            n += 1;
        }
        *centre = scale(sum, 1.0 / n.max(1) as f32);
        arm_reach += 0.5 * reach;
    }
    for k in 0..2 {
        let (j, e) = (b.shoulders[k], b.elbows[k]);
        let d = normalize(sub(e, j));
        let c = add(j, scale(sub(e, j), 0.5));
        let u = normalize(cross(d, [0.0, 0.0, 1.0]));
        let v = cross(d, u);
        arm += 0.5
            * hull_perimeter(
                slice(&b.positions, &b.triangles, c, d)
                    .into_iter()
                    .filter(|p| length(sub(*p, c)) < 0.07)
                    .map(|p| [dot(sub(p, c), u), dot(sub(p, c), v)])
                    .collect(),
            );
    }
    let r_arm = arm / std::f32::consts::TAU;
    // The capsule puts its joints at shoulder_width / 2 + 0.25 r_arm
    // (BodyParams::shoulder_inset -0.25).
    let shoulder_width = 2.0 * (jx - 0.25 * r_arm);
    let (collar_half, neck_side) = neck(b, jx);
    Measured { height, chest, waist, arm_girth: arm, shoulder_width, arm_centre, arm_reach, collar_half, neck_side }
}

/// [`Measured::collar_half`] and [`Measured::neck_side`].
fn neck(b: &Body, jx: f32) -> (Option<f32>, [f32; 2]) {
    let jy = 0.5 * (b.shoulders[0][1] + b.shoulders[1][1]);
    let z = 0.5 * (b.shoulders[0][2] + b.shoulders[1][2]);
    let y_nf = b.socket("socket_neck_front").map_or(jy + 0.08, |p| p[1]);
    let pts = slice(&b.positions, &b.triangles, [0.0, 0.0, z], [0.0, 0.0, 1.0]);
    let top = |x: f32| {
        pts.iter()
            .filter(|p| (p[0].abs() - x).abs() < 0.005 && p[1] > y_nf - 0.08 && p[1] < y_nf + 0.06)
            .map(|p| p[1])
            .fold(f32::NEG_INFINITY, f32::max)
    };
    let mut collar = None;
    let mut x = 0.04;
    while x <= 0.7 * jx {
        let (a, c) = (top(x - 0.01), top(x));
        if a.is_finite() && c.is_finite() && a - c > 0.01 {
            collar = Some(x);
        }
        x += 0.01;
    }
    let y = y_nf + 0.02;
    let half = slice(&b.positions, &b.triangles, [0.0, y, 0.0], [0.0, 1.0, 0.0])
        .into_iter()
        .filter(|p| (p[2] - z).abs() < 0.015 && p[0].abs() > 0.01)
        .map(|p| p[0].abs())
        .fold(f32::INFINITY, f32::min);
    (collar, [if half.is_finite() { half } else { 0.06 }, y])
}

/// A capsule body of the measured sizes (clamped to its ranges; the chest
/// eased in until the capsule's shoulder joints clear it). Returns the
/// body and the parameters used.
///
/// With `fit_sleeves` the capsule's upper arms are as thick as the body's
/// arm reach ([`Measured::arm_reach`]), and `b`'s joints are read as the
/// arm centres (the shoulder joint plus [`Measured::arm_centre`]): the
/// capsule's arms, and so the shirt's sleeves, run along the middle of
/// the real arms, not along their bones.
pub fn capsule_for(m: &Measured, b: &Body, o: &PlaceOptions) -> Result<(CapsuleBody, BodyParams), String> {
    let fit_sleeves = o.fit_sleeves;
    let mut p = BodyParams::default();
    if let Some(i) = o.shoulder_inset {
        p.shoulder_inset = i;
    }
    p.height = m.height.clamp(1.2, 2.2);
    p.chest = m.chest.clamp(0.6, 1.6);
    p.waist = m.waist.clamp(0.5, 1.6);
    p.shoulder_width = m.shoulder_width.clamp(0.28, 0.6);
    p.arm_girth = m.arm_girth.clamp(0.18, 0.5);
    if fit_sleeves {
        p.arm_girth = (std::f32::consts::TAU * (m.arm_reach + o.arm_clear)).clamp(0.18, 0.7);
        let r_arm = p.arm_girth / std::f32::consts::TAU;
        let jx = 0.5 * (arm_joints(m, b, true)[0][0] - arm_joints(m, b, true)[1][0]);
        p.shoulder_width = (2.0 * (jx + p.shoulder_inset * r_arm)).clamp(0.28, 0.6);
    }
    for _ in 0..40 {
        match CapsuleBody::new(&p) {
            Ok(b) => return Ok((b, p)),
            Err(_) if p.chest > 0.62 => p.chest = (p.chest * 0.98).max(0.6),
            Err(e) => return Err(e.to_string()),
        }
    }
    CapsuleBody::new(&p).map(|b| (b, p.clone())).map_err(|e| e.to_string())
}

/// The joints the capsule's shoulder joints are moved onto: `b`'s
/// shoulder joints, plus the arm centres' offsets with `fit_sleeves`.
pub fn arm_joints(m: &Measured, b: &Body, fit_sleeves: bool) -> [Point3; 2] {
    [0, 1].map(|k| if fit_sleeves { add(b.shoulders[k], m.arm_centre[k]) } else { b.shoulders[k] })
}

/// The sleeve's widest span across in the pattern (m): its girth at the
/// bicep, or at the cuff on a bell sleeve.
pub fn sleeve_width(g: &Garment) -> f32 {
    let pts = &g.sewn.panel_points[2];
    let lo = pts.iter().map(|p| p[0]).fold(f64::INFINITY, f64::min);
    let hi = pts.iter().map(|p| p[0]).fold(f64::NEG_INFINITY, f64::max);
    (hi - lo) as f32
}

/// How [`lift_out`] went.
#[derive(Clone, Debug, Default)]
pub struct Lift {
    /// Points inside the body before.
    pub inside_before: usize,
    /// Points moved.
    pub lifted: usize,
    /// Largest move (m).
    pub max_move: f32,
    /// Points still inside after.
    pub inside_after: usize,
}

/// Moves the points of `x` (a mesh with triangles `tris`) that are inside
/// `col` (behind its nearest surface, within `reach`) out to `clearance`
/// in front of it, as a sheet: each round, the inside points' moves (out
/// along the surface normal) are spread to their neighbours (a few
/// smoothing passes of the move field, never below each point's own
/// move), so the cloth around a lifted patch comes up with it instead of
/// folding; after [`LIFT_ROUNDS`] rounds any point still inside is put on
/// the surface directly.
pub fn lift_out(x: &mut [Point3], tris: &[[u32; 3]], col: &ClothCollider, clearance: f32, reach: f32) -> Lift {
    let inside = |p: Point3| col.query(p, reach).is_some_and(|h| h.signed_distance < 0.0);
    let mut l = Lift { inside_before: x.iter().filter(|p| inside(**p)).count(), ..Lift::default() };
    let start: Vec<Point3> = x.to_vec();
    let n = x.len();
    let mut nbr: Vec<Vec<u32>> = vec![Vec::new(); n];
    for t in tris {
        for k in 0..3 {
            let (a, b) = (t[k] as usize, t[(k + 1) % 3]);
            if !nbr[a].contains(&b) {
                nbr[a].push(b);
                nbr[b as usize].push(t[k]);
            }
        }
    }
    for _ in 0..LIFT_ROUNDS {
        let raw: Vec<Vec3> = x
            .iter()
            .map(|q| match col.query(*q, reach) {
                Some(h) if h.signed_distance < clearance => scale(h.normal, clearance - h.signed_distance),
                _ => [0.0; 3],
            })
            .collect();
        if raw.iter().zip(x.iter()).all(|(r, q)| *r == [0.0; 3] || !inside(*q)) {
            break;
        }
        let mut d = raw.clone();
        for _ in 0..LIFT_SPREAD {
            let mut e = d.clone();
            for i in 0..n {
                if nbr[i].is_empty() {
                    continue;
                }
                let mut m = [0.0f32; 3];
                for &j in &nbr[i] {
                    m = add(m, d[j as usize]);
                }
                let m = scale(m, 1.0 / nbr[i].len() as f32);
                let s = add(scale(d[i], 0.5), scale(m, 0.5));
                e[i] = if length(s) >= length(raw[i]) { s } else { raw[i] };
            }
            d = e;
        }
        for (q, dd) in x.iter_mut().zip(&d) {
            *q = add(*q, *dd);
        }
    }
    for q in x.iter_mut() {
        if let Some(h) = col.query(*q, reach).filter(|h| h.signed_distance < 0.0) {
            *q = add(h.point, scale(h.normal, clearance));
        }
    }
    for (a, b) in x.iter().zip(&start) {
        let d = length(sub(*a, *b));
        if d > 0.0 {
            l.lifted += 1;
            l.max_move = l.max_move.max(d);
        }
    }
    l.inside_after = x.iter().filter(|p| inside(**p)).count();
    l
}

/// Rounds of [`lift_out`]'s spread lift.
pub const LIFT_ROUNDS: usize = 12;
/// Smoothing passes of the move field per round.
pub const LIFT_SPREAD: usize = 6;

/// How the shirt is placed ([`place_on_body`]).
#[derive(Clone, Debug)]
pub struct PlaceOptions {
    /// Sleeves along the middle of the real arms and sized from their
    /// reach ([`capsule_for`]); off: on the bones, sized from the girth.
    pub fit_sleeves: bool,
    /// With `fit_sleeves`: the cuff is `TAU * (arm reach + sleeve_ease)` (m).
    pub sleeve_ease: f32,
    /// Neck opening from the body: the shirt's `neck_width` is at least
    /// twice ([`Measured::collar_half`] + `neck_ease`), so its neckline
    /// sits outside a collar under it.
    pub fit_neck: bool,
    pub neck_ease: f32,
    /// The sleeve cap height (m; None: the pattern's default; default
    /// [`SHIRT_CAP_HEIGHT`]).
    pub cap_height: Option<f32>,
    /// Instead of lifting the shirt out of a shrunk body: move each point
    /// away from its nearest skeleton segment, as little as puts it
    /// outside the full body, the moves spread over the cloth
    /// ([`inflate_out`]); the drape then starts stretched on the static
    /// body and draws in.
    pub inflate: bool,
    /// The shirt's armhole depth times this (a deeper armhole makes a
    /// wider sleeve at the bicep).
    pub armhole_scale: f32,
    /// The body the shirt is lifted out of, as [`Body::grown`]:
    /// (rest, arms).
    pub grow_from: (f32, f32),
    /// With `fit_sleeves`: the capsule's arms are this much thicker than
    /// the reach (m of radius), so the sleeves are placed clear of the
    /// real arm (the cuff stays reach + `sleeve_ease`).
    pub arm_clear: f32,
    /// The capsule's `shoulder_inset` (None: the walker's default; default
    /// [`SHIRT_SHOULDER_INSET`]), which sets the shirt's shoulder width.
    pub shoulder_inset: Option<f32>,
    /// The shirt's `shoulder_drop` (m; None: the pattern's default).
    pub shoulder_drop: Option<f32>,
}

impl Default for PlaceOptions {
    fn default() -> Self {
        PlaceOptions {
            fit_sleeves: true,
            sleeve_ease: SLEEVE_EASE,
            armhole_scale: SHIRT_ARMHOLE_SCALE,
            fit_neck: false,
            neck_ease: 0.01,
            cap_height: Some(SHIRT_CAP_HEIGHT),
            inflate: false,
            grow_from: (0.5, 0.5),
            arm_clear: 0.0,
            shoulder_inset: Some(SHIRT_SHOULDER_INSET),
            shoulder_drop: None,
        }
    }
}

/// The shirt's sizes for a body measured `m` on a capsule of `bp`, as
/// [`place_on_body`] sews it.
pub fn shirt_params(m: &Measured, bp: &BodyParams, target_vertices: u32, o: &PlaceOptions) -> TshirtParams {
    let mut tp = bp.tshirt_params(target_vertices);
    if o.fit_sleeves {
        tp.cuff = std::f32::consts::TAU * (m.arm_reach + o.sleeve_ease);
    }
    if let Some(d) = o.shoulder_drop {
        tp.shoulder_drop = d;
    }
    tp.armhole_depth *= o.armhole_scale;
    if let (true, Some(c)) = (o.fit_neck, m.collar_half) {
        // The pattern needs 3 cm of shoulder seam each side.
        tp.neck_width = tp.neck_width.max(2.0 * (c + o.neck_ease)).min(tp.shoulder_width - 0.07);
    }
    if let Some(c) = o.cap_height {
        tp.cap_height = c;
    }
    tp
}

/// Default capsule `shoulder_inset` for a real body: the shirt's shoulder
/// seams sit half the arm's reach outside the shoulder joints, out on the
/// top of the arm, so the sleeve leaves the seam already turned along the
/// arm. The walker's default (-0.25, seams inside the joints) places the
/// sleeve cap out flat from a narrow shoulder: a shelf that drapes into
/// a corner 8-13 cm down the sleeve (round 5: worst turn within 2 cm of
/// the joint 46-110 deg against 17-73 with this and [`SHIRT_CAP_HEIGHT`]).
pub const SHIRT_SHOULDER_INSET: f32 = 0.5;

/// Default sleeve cap height for a real body (m; the pattern's default is
/// 0.08): a taller cap angles the sleeve down the arm, and keeps the sleeve
/// from widening with the deeper armhole ([`SHIRT_ARMHOLE_SCALE`]).
pub const SHIRT_CAP_HEIGHT: f32 = 0.14;

/// Default armhole depth for a real body, times the walker's: the wider
/// shoulder ([`SHIRT_SHOULDER_INSET`]) needs a lower underarm, or the
/// underarm corner stretches (round 6: worst strain 0.61-1.05 there at 1.0,
/// 0.16-0.52 at 1.2 with a 14 cm cap).
pub const SHIRT_ARMHOLE_SCALE: f32 = 1.2;

/// Default sleeve ease over the arm reach (m of radius).
pub const SLEEVE_EASE: f32 = 0.012;

/// The shirt for a real body: sized from `m`, sewn on a capsule of those
/// sizes with its arms `arm_deg` down, moved so the capsule's shoulder
/// joints meet [`arm_joints`], and lifted out of the body shrunk to
/// `o.grow_from` ([`Body::grown`]; the drape grows it back, pushing the
/// shirt out). Returns the garment (positions moved and lifted), the
/// capsule parameters and the lift.
pub fn place_on_body(b: &Body, m: &Measured, target_vertices: u32, arm_deg: f32, o: &PlaceOptions) -> Result<(Garment, BodyParams, Lift), String> {
    let col = &ClothCollider::from_triangles(b.grown(o.grow_from.0, o.grow_from.1), b.triangles.clone()).ok_or("body has no triangles")?;
    let (cap, bp) = capsule_for(m, b, o)?;
    let tp = shirt_params(m, &bp, target_vertices, o);
    let mut g = walker::tshirt_on(&cap, &tp, arm_deg).map_err(|e| e.to_string())?;
    let cj = cap.shoulder_joints();
    let aj = arm_joints(m, b, o.fit_sleeves);
    let off = scale(sub(add(aj[0], aj[1]), add(cj[0], cj[1])), 0.5);
    for p in &mut g.positions {
        *p = add(*p, off);
    }
    let lift = if o.inflate {
        let full = ClothCollider::from_triangles(b.positions.clone(), b.triangles.clone()).ok_or("body has no triangles")?;
        inflate_out(&mut g.positions, &g.triangles, &b.segments, &full, 0.004)
    } else {
        lift_out(&mut g.positions, &g.triangles, col, 0.002, 0.06)
    };
    Ok((g, bp, lift))
}

/// Smoothing passes of [`inflate_out`]'s scale field.
pub const INFLATE_SPREAD: usize = 24;

/// Moves the points of `x` (a mesh with triangles `tris`) away from their
/// nearest point on `segs` (a skeleton), each by the smallest scale of its
/// distance from it that puts it `clearance` outside `col`; the scales are
/// then spread over the mesh ([`INFLATE_SPREAD`] smoothing passes, never
/// below a point's own), so the cloth goes out as a whole. Any point
/// still inside is put on the surface.
pub fn inflate_out(x: &mut [Point3], tris: &[[u32; 3]], segs: &[(Point3, Point3)], col: &ClothCollider, clearance: f32) -> Lift {
    let clear = |p: Point3| col.query(p, 0.2).is_none_or(|h| h.signed_distance >= clearance);
    let inside = |p: Point3| col.query(p, 0.2).is_some_and(|h| h.signed_distance < 0.0);
    let mut l = Lift { inside_before: x.iter().filter(|p| inside(**p)).count(), ..Lift::default() };
    let start: Vec<Point3> = x.to_vec();
    let cores: Vec<Point3> = x.iter().map(|p| nearest_on_segments(*p, segs).0).collect();
    let at = |i: usize, k: f32| add(cores[i], scale(sub(start[i], cores[i]), k));
    let raw: Vec<f32> = (0..x.len())
        .map(|i| {
            if clear(start[i]) {
                return 1.0;
            }
            let mut k = 1.0;
            while k < 3.0 && !clear(at(i, k)) {
                k += 0.02;
            }
            k
        })
        .collect();
    let mut nbr: Vec<Vec<u32>> = vec![Vec::new(); x.len()];
    for t in tris {
        for k in 0..3 {
            let (a, b) = (t[k] as usize, t[(k + 1) % 3]);
            if !nbr[a].contains(&b) {
                nbr[a].push(b);
                nbr[b as usize].push(t[k]);
            }
        }
    }
    let mut d = raw.clone();
    for _ in 0..INFLATE_SPREAD {
        let mut e = d.clone();
        for i in 0..x.len() {
            if nbr[i].is_empty() {
                continue;
            }
            let m = nbr[i].iter().map(|&j| d[j as usize]).sum::<f32>() / nbr[i].len() as f32;
            e[i] = (0.5 * d[i] + 0.5 * m).max(raw[i]);
        }
        d = e;
    }
    for (i, q) in x.iter_mut().enumerate() {
        *q = at(i, d[i]);
        if let Some(h) = col.query(*q, 0.2).filter(|h| h.signed_distance < 0.0) {
            *q = add(h.point, scale(h.normal, clearance));
        }
    }
    for (a, b) in x.iter().zip(&start) {
        let dd = length(sub(*a, *b));
        if dd > 0.0 {
            l.lifted += 1;
            l.max_move = l.max_move.max(dd);
        }
    }
    l.inside_after = x.iter().filter(|p| inside(**p)).count();
    l
}

/// Drape settings.
#[derive(Clone, Debug)]
pub struct DrapeOptions {
    /// The cloth ([`knit_jersey`] at 30 fps).
    pub cloth: ClothOptions,
    /// With a body to grow ([`drape`]): it grows from `grow_from` of its
    /// size ([`Body::grown`]: rest, arms) to full over `grow_frames`
    /// frames (with `loose_friction`); with `arms_first` the arms grow in
    /// the first half of those frames and the rest in the second,
    pub grow_from: (f32, f32),
    pub grow_frames: u32,
    pub arms_first: bool,
    /// then frames with `loose_friction` on the full body,
    pub loose_frames: u32,
    pub loose_friction: f32,
    /// Then this many with the cloth's friction,
    pub settle_frames: u32,
    /// then at most this many more, until at rest.
    pub max_frames: u32,
    /// After the drape: [`ClothSim::untangle`] (default options).
    pub untangle: bool,
}

impl Default for DrapeOptions {
    fn default() -> Self {
        let mut cloth = knit_jersey();
        cloth.fps = 30.0;
        // Self-collision with the rest-shape exclusion (round 4: 2.6-7.7x
        // fewer crossings than none, no more pokes, about 1.4x per frame).
        cloth.self_collision = true;
        cloth.self_exclusion = SelfExclusion::Rest;
        DrapeOptions {
            cloth,
            grow_from: (0.5, 0.5),
            grow_frames: 40,
            arms_first: false,
            loose_frames: 45,
            loose_friction: 0.1,
            settle_frames: 60,
            max_frames: 240,
            untangle: false,
        }
    }
}

/// A draped shirt.
#[derive(Clone, Debug)]
pub struct Draped {
    pub positions: Vec<Point3>,
    pub frames: u32,
    pub rest_frame: Option<u32>,
    pub report: ClothReport,
    /// Triangle pairs of the shirt passing through each other.
    pub crossings: usize,
    /// Crossing pairs at the start, half way through the growth, after
    /// the body grew in, after the loose frames and at the end.
    pub crossings_track: [usize; 5],
    /// The self-collision contact radius (m), None when off.
    pub self_collision_radius: Option<f32>,
    /// Centres of the first crossing triangles at the end (where they are).
    pub crossing_at: Vec<Point3>,
    /// The crossing pairs at the end (triangle indices).
    pub pairs: Vec<[u32; 2]>,
    /// The shirt half way through the growth and after it.
    pub stages: [Vec<Point3>; 2],
    /// Crossing pairs at the end by panels: (sleeve with sleeve, sleeve
    /// with front or back, front or back with front or back).
    pub crossing_panels: [usize; 3],
    /// The same for the shirt as placed (before any frame).
    pub start_panels: [usize; 3],
    /// The untangle step's report and time (ms), if run.
    pub untangled: Option<(UntangleReport, f64)>,
    /// Shirt vertices more than 1 mm inside a collider.
    pub poke_through: usize,
    /// Where they are, with how deep (m), deepest first (at most 50).
    pub poke_at: Vec<(Point3, f32)>,
    /// Deepest of all shirt vertices inside a collider (m).
    pub max_inside: f32,
}

/// Shirt regions for the strain and crossing maps, by pattern position:
/// within [`UNDERARM_REACH`] of an underarm corner, else within
/// [`SEAM_REACH`] of the armhole / side seam (body panels) or the cap /
/// under-arm seam (sleeves), else the rest of the panel.
pub const REGIONS: [&str; 7] = ["underarm", "armhole", "side seam", "sleeve cap", "sleeve seam", "body", "sleeve"];
/// See [`REGIONS`] (m).
pub const UNDERARM_REACH: f64 = 0.04;
/// See [`REGIONS`] (m).
pub const SEAM_REACH: f64 = 0.03;

/// The [`REGIONS`] index of each welded vertex of `g` (by its first panel).
pub fn vertex_regions(g: &Garment) -> Vec<usize> {
    let sw = &g.sewn;
    let poly = |p: usize, e: usize| -> Vec<[f64; 2]> { sw.edge_points[p][e].iter().map(|&v| sw.panel_points[p][v as usize]).collect() };
    let near = |q: [f64; 2], pts: &[[f64; 2]]| pts.iter().map(|a| ((a[0] - q[0]).powi(2) + (a[1] - q[1]).powi(2)).sqrt()).fold(f64::INFINITY, f64::min);
    // Per panel: (underarm corners, first seam pair, second seam pair, body?).
    let mut per = Vec::new();
    for p in 0..sw.panel_points.len() {
        let body = p < 2;
        let (s1, s2) = if body { ([2, 6], [1, 7]) } else { ([2, 3], [1, 4]) };
        let a = poly(p, s1[0]);
        let b = poly(p, s1[1]);
        let corners = vec![a[0], *b.last().unwrap()];
        let seam1: Vec<[f64; 2]> = a.iter().chain(&b).copied().collect();
        let seam2: Vec<[f64; 2]> = poly(p, s2[0]).into_iter().chain(poly(p, s2[1])).collect();
        per.push((corners, seam1, seam2, body));
    }
    sw.home
        .iter()
        .map(|&(p, v)| {
            let (corners, seam1, seam2, body) = &per[p as usize];
            let q = sw.panel_points[p as usize][v as usize];
            if near(q, corners) < UNDERARM_REACH {
                0
            } else if near(q, seam1) < SEAM_REACH {
                if *body { 1 } else { 3 }
            } else if near(q, seam2) < SEAM_REACH {
                if *body { 2 } else { 4 }
            } else if *body {
                5
            } else {
                6
            }
        })
        .collect()
}

/// Strain per region: edges, worst |strain| (signed), its edge's midpoint,
/// p95 |strain|, edges over 0.4 and over 0.5.
#[derive(Clone, Debug, Default)]
pub struct RegionStrain {
    pub edges: usize,
    pub worst: f32,
    pub at: Point3,
    pub p95: f32,
    pub over_04: usize,
    pub over_05: usize,
}

/// [`RegionStrain`] per [`REGIONS`] entry from `edges` (every edge's
/// strain; an edge counts in the lower-numbered region of its ends).
pub fn strain_map(g: &Garment, pos: &[Point3], edges: &[meshforge::ops::cloth::EdgeStrain]) -> Vec<RegionStrain> {
    let reg = vertex_regions(g);
    let mut vals: Vec<Vec<f32>> = vec![Vec::new(); REGIONS.len()];
    let mut out = vec![RegionStrain::default(); REGIONS.len()];
    for e in edges {
        let r = reg[e.a as usize].min(reg[e.b as usize]);
        let o = &mut out[r];
        o.edges += 1;
        if e.strain.abs() > o.worst.abs() {
            o.worst = e.strain;
            o.at = scale(add(pos[e.a as usize], pos[e.b as usize]), 0.5);
        }
        o.over_04 += (e.strain.abs() > 0.4) as usize;
        o.over_05 += (e.strain.abs() > 0.5) as usize;
        vals[r].push(e.strain.abs());
    }
    for (o, v) in out.iter_mut().zip(&mut vals) {
        v.sort_unstable_by(f32::total_cmp);
        o.p95 = if v.is_empty() { 0.0 } else { v[((v.len() - 1) as f32 * 0.95).round() as usize] };
    }
    out
}

/// Crossing pairs by the regions of their triangles' first vertices:
/// (region a, region b, pairs), a <= b, most first.
pub fn crossing_map(g: &Garment, pairs: &[[u32; 2]]) -> Vec<(usize, usize, usize)> {
    let reg = vertex_regions(g);
    let mut n = std::collections::BTreeMap::new();
    for pr in pairs {
        let r = pr.map(|t| g.triangles[t as usize].iter().map(|&v| reg[v as usize]).min().unwrap());
        *n.entry((r[0].min(r[1]), r[0].max(r[1]))).or_insert(0usize) += 1;
    }
    let mut v: Vec<(usize, usize, usize)> = n.into_iter().map(|((a, b), c)| (a, b, c)).collect();
    v.sort_by(|x, y| y.2.cmp(&x.2).then((x.0, x.1).cmp(&(y.0, y.1))));
    v
}

/// Crossing pairs by panel kind: [sleeve-sleeve, sleeve-body, body-body].
pub fn panel_split(pairs: &[[u32; 2]], g: &Garment) -> [usize; 3] {
    let mut n = [0; 3];
    for pr in pairs {
        let sl = pr.map(|t| g.sewn.triangle_panel.get(t as usize).is_some_and(|&p| p >= 2));
        n[match sl {
            [true, true] => 0,
            [false, false] => 2,
            _ => 1,
        }] += 1;
    }
    n
}

/// Hangs `g` (starting at `start`, its own order) on `cols` with its flat
/// pattern as the rest and no pins; see the module docs. With `grow`
/// (the body that `cols` is, as one collider), the body first grows in
/// from [`DrapeOptions::grow_from`] of its size as a moving collider.
pub fn drape(g: &Garment, start: &[Point3], cols: &[&ClothCollider], grow: Option<&Body>, d: &DrapeOptions) -> Result<Draped, String> {
    let flat: Vec<u32> = g.triangles.iter().flatten().copied().collect();
    let rest = ClothRest::from_panels(RestPanels::from_sewn(&g.sewn));
    let mesh = Mesh::from_triangles(start, &flat).map_err(|e| e.to_string())?;
    if mesh.vertex_slots() != start.len() {
        return Err("the shirt lost vertices when built".into());
    }
    let mut o = d.cloth.clone();
    o.friction = d.loose_friction;
    let mut sim = ClothSim::with_rest(&mesh, &rest, &[], &o).map_err(|e| e.to_string())?;
    let self_collision_radius = sim.self_collision_radius();
    let mut f0 = 0;
    let start_pairs = crossings_triangles(start, &g.triangles);
    let start_panels = panel_split(&start_pairs, g);
    let c_start = start_pairs.len();
    let mut c_half = c_start;
    let mut half = start.to_vec();
    if let Some(b) = grow {
        let (r0, a0) = d.grow_from;
        let mut mc = vec![ClothCollider::from_triangles_moving(b.grown(r0, a0), b.triangles.clone()).ok_or("body has no triangles")?];
        let ease = |t: f32| {
            let t = t.clamp(0.0, 1.0);
            t * t * (3.0 - 2.0 * t)
        };
        for k in 0..d.grow_frames {
            let t = (k + 1) as f32 / d.grow_frames as f32;
            let (tr, ta) = if d.arms_first { (ease(2.0 * t - 1.0), ease(2.0 * t)) } else { (ease(t), ease(t)) };
            let pose = b.grown(r0 + (1.0 - r0) * tr, a0 + (1.0 - a0) * ta);
            sim.step_frame_moving(&mut mc, &[Some(&pose[..])]).map_err(|e| e.to_string())?;
            f0 += 1;
            if k + 1 == d.grow_frames / 2 {
                c_half = crossings_triangles(sim.positions(), &g.triangles).len();
                half = sim.positions().to_vec();
            }
        }
    }
    let c_grown = crossings_triangles(sim.positions(), &g.triangles).len();
    let grown = sim.positions().to_vec();
    let f1 = f0 + sim.run(d.loose_frames, false, cols).map_err(|e| e.to_string())?;
    let c_loose = crossings_triangles(sim.positions(), &g.triangles).len();
    let mesh = Mesh::from_triangles(sim.positions(), &flat).map_err(|e| e.to_string())?;
    let mut sim = ClothSim::with_rest(&mesh, &rest, &[], &d.cloth).map_err(|e| e.to_string())?;
    // A new sim starts at rest (no velocities): settle first, then look for rest.
    let f2 = sim.run(d.settle_frames, false, cols).map_err(|e| e.to_string())?
        + sim.run_until_rest(d.max_frames, cols).map_err(|e| e.to_string())?;
    let untangled = if d.untangle {
        let t = std::time::Instant::now();
        let r = sim.untangle(&mesh, cols, &UntangleOptions::default()).map_err(|e| e.to_string())?;
        Some((r, t.elapsed().as_secs_f64() * 1e3))
    } else {
        None
    };
    let report = sim.report_worst(cols, usize::MAX);
    let positions = sim.positions().to_vec();
    let pairs = crossings_triangles(&positions, &g.triangles);
    let crossings = pairs.len();
    let crossing_at = pairs
        .iter()
        .take(400)
        .map(|pr| {
            let t = g.triangles[pr[0] as usize].map(|i| positions[i as usize]);
            scale(add(add(t[0], t[1]), t[2]), 1.0 / 3.0)
        })
        .collect();
    let crossing_panels = panel_split(&pairs, g);
    let mut poke = 0;
    let mut poke_at = Vec::new();
    let mut max_inside = 0.0f32;
    for p in &positions {
        let sd = cols
            .iter()
            .filter_map(|c| c.query(*p, 0.05))
            .map(|h| h.signed_distance)
            .fold(f32::INFINITY, f32::min);
        if sd < 0.0 {
            max_inside = max_inside.max(-sd);
        }
        if sd < -0.001 {
            poke += 1;
            poke_at.push((*p, -sd));
        }
    }
    poke_at.sort_by(|a, b| b.1.total_cmp(&a.1));
    poke_at.truncate(50);
    Ok(Draped { positions, frames: f1 + f2, rest_frame: sim.rest_frame(), report, crossings, crossings_track: [c_start, c_half, c_grown, c_loose, crossings], self_collision_radius, crossing_at, pairs, stages: [half, grown], crossing_panels, start_panels, untangled, poke_through: poke, poke_at, max_inside })
}

/// Nearest hit of a ray (unit `d`) with the triangles, within `max_t`.
fn ray_hit(o: Point3, d: Vec3, pos: &[Point3], tris: &[[u32; 3]], max_t: f32) -> Option<f32> {
    let mut best: Option<f32> = None;
    for t in tris {
        let [a, b, c] = t.map(|i| pos[i as usize]);
        let (e1, e2) = (sub(b, a), sub(c, a));
        let pv = cross(d, e2);
        let det = dot(e1, pv);
        if det.abs() < 1e-12 {
            continue;
        }
        let inv = 1.0 / det;
        let tv = sub(o, a);
        let u = dot(tv, pv) * inv;
        if !(0.0..=1.0).contains(&u) {
            continue;
        }
        let qv = cross(tv, e1);
        let v = dot(d, qv) * inv;
        if v < 0.0 || u + v > 1.0 {
            continue;
        }
        let tt = dot(e2, qv) * inv;
        if tt > 1e-5 && tt < max_t && best.is_none_or(|bb| tt < bb) {
            best = Some(tt);
        }
    }
    best
}

/// Ray angles (degrees from the outward horizontal, up positive) every
/// half degree from the neck side round over the shoulder and down to 2
/// degrees above an arm `arm_deg` below horizontal (steeper rays leave the
/// arm through its underside).
pub fn profile_angles(arm_deg: f32) -> Vec<f32> {
    let n = ((170.0 + arm_deg - 2.0) / 0.5).floor() as usize;
    (0..=n).map(|i| 170.0 - 0.5 * i as f32).collect()
}

/// The outline along rays from `centre` in the plane z = centre z, per
/// angle: `(outward, up)` from the centre (m), `None` where the ray finds
/// nothing within 0.25 m.
pub fn ray_outline(pos: &[Point3], tris: &[[u32; 3]], centre: Point3, side: f32, angles: &[f32]) -> Vec<Option<[f32; 2]>> {
    angles
        .iter()
        .map(|&a| {
            let r = a.to_radians();
            let d = [side * libm::cosf(r), libm::sinf(r), 0.0];
            ray_hit(centre, d, pos, tris, 0.25).map(|t| [t * libm::cosf(r), t * libm::sinf(r)])
        })
        .collect()
}

/// The longest run of consecutive hits, as angle indices `lo..hi`.
pub fn longest_run(o: &[Option<[f32; 2]>]) -> std::ops::Range<usize> {
    let (mut best, mut start) = (0..0, None);
    for i in 0..=o.len() {
        match (o.get(i).copied().flatten(), start) {
            (Some(_), None) => start = Some(i),
            (None, Some(s)) => {
                if i - s > best.len() {
                    best = s..i;
                }
                start = None;
            }
            _ => {}
        }
    }
    best
}

/// Shape measures of one outline.
#[derive(Clone, Debug, Default)]
pub struct ProfileStats {
    /// Outline length (m).
    pub length: f32,
    /// Largest turn between consecutive 1 cm steps (degrees, either way).
    pub max_turn_deg: f32,
    /// Largest concave turn (bending away from the body; degrees, 0 if none).
    pub max_concave_deg: f32,
    /// Deepest point below the chord from the neck anchor to the shoulder
    /// anchor (m, 0 if none): with anchors ([`profile_stats`]), the
    /// outline points on the rays through them; without, the outline's
    /// neck end and the point straight above the joint.
    pub dip: f32,
    /// Between the same two points: the largest rise after a fall (m; 0
    /// for a line that only falls).
    pub dip_rise: f32,
    /// The dip from the outline's neck end to the point above the joint
    /// (the round-1 measure, whatever the anchors).
    pub dip_free: f32,
    /// The resampled outline (outward, up), m.
    pub points: Vec<[f32; 2]>,
    /// Turn at each inner point (degrees, convex positive).
    pub turns: Vec<f32>,
}

/// Resamples the outline (in order, neck end first) every `step` metres
/// and measures it; `anchors` (neck side, shoulder top; outward and up
/// from the ray centre) set where the dip's chord starts and ends.
pub fn profile_stats(pts: &[[f32; 2]], step: f32, anchors: Option<[[f32; 2]; 2]>) -> ProfileStats {
    let mut st = ProfileStats::default();
    if pts.len() < 3 {
        return st;
    }
    let dist = |a: [f32; 2], b: [f32; 2]| ((a[0] - b[0]).powi(2) + (a[1] - b[1]).powi(2)).sqrt();
    let mut cum = vec![0.0f32];
    for w in pts.windows(2) {
        cum.push(cum.last().unwrap() + dist(w[0], w[1]));
    }
    let total = *cum.last().unwrap();
    st.length = total;
    let n = (total / step).floor() as usize;
    let mut res = Vec::with_capacity(n + 1);
    let mut k = 0;
    for i in 0..=n {
        let s = i as f32 * step;
        while k + 2 < cum.len() && cum[k + 1] < s {
            k += 1;
        }
        let seg = (cum[k + 1] - cum[k]).max(1e-9);
        let t = ((s - cum[k]) / seg).clamp(0.0, 1.0);
        res.push([pts[k][0] + (pts[k + 1][0] - pts[k][0]) * t, pts[k][1] + (pts[k + 1][1] - pts[k][1]) * t]);
    }
    for w in res.windows(3) {
        let a = [w[1][0] - w[0][0], w[1][1] - w[0][1]];
        let b = [w[2][0] - w[1][0], w[2][1] - w[1][1]];
        // Traversed clockwise about the joint (neck to arm): a convex
        // outline turns clockwise (negative cross product).
        let turn = -libm::atan2f(a[0] * b[1] - a[1] * b[0], a[0] * b[0] + a[1] * b[1]).to_degrees();
        st.turns.push(turn);
        st.max_turn_deg = st.max_turn_deg.max(turn.abs());
        st.max_concave_deg = st.max_concave_deg.max(-turn);
    }
    // The shoulder top: the first point at or past straight above the joint.
    let top = res.iter().position(|p| p[0] >= 0.0).unwrap_or(res.len() - 1);
    let (dip, _) = chord_dip(&res, 0, top);
    st.dip_free = dip;
    let (i0, i1) = match anchors {
        Some([n, sh]) => {
            let ang = |p: [f32; 2]| libm::atan2f(p[1], p[0]);
            let near = |a: f32| {
                (0..res.len())
                    .min_by(|&i, &j| (ang(res[i]) - a).abs().total_cmp(&(ang(res[j]) - a).abs()))
                    .unwrap_or(0)
            };
            (near(ang(n)), near(ang(sh)))
        }
        None => (0, top),
    };
    (st.dip, st.dip_rise) = chord_dip(&res, i0, i1);
    st.points = res;
    st
}

/// Deepest point below the chord from `res[i0]` to `res[i1]` and the
/// largest rise after a fall between them (m; zeros if fewer than one
/// point lies between).
fn chord_dip(res: &[[f32; 2]], i0: usize, i1: usize) -> (f32, f32) {
    if i1 < i0 + 2 || i1 >= res.len() {
        return (0.0, 0.0);
    }
    let (a, b) = (res[i0], res[i1]);
    let ab = [b[0] - a[0], b[1] - a[1]];
    let l = (ab[0] * ab[0] + ab[1] * ab[1]).sqrt().max(1e-9);
    let mut dip = 0.0f32;
    for p in &res[i0 + 1..i1] {
        // Positive towards the joint side of the chord (below it).
        let c = (ab[0] * (p[1] - a[1]) - ab[1] * (p[0] - a[0])) / l;
        dip = dip.max(-c);
    }
    let (mut low, mut rise) = (f32::INFINITY, 0.0f32);
    for p in &res[i0..=i1] {
        low = low.min(p[1]);
        rise = rise.max(p[1] - low);
    }
    (dip, rise)
}

/// One plane's outlines, shirt and body.
#[derive(Clone, Debug)]
pub struct ShoulderProfile {
    /// 0 left, 1 right.
    pub side: usize,
    /// Front-back offset of the plane from the joint (m; + is front).
    pub dz: f32,
    pub shirt: ProfileStats,
    pub body: ProfileStats,
    /// Ray angles the shirt outline spans (degrees, neck end first).
    pub angle_from: f32,
    pub angle_to: f32,
    /// Where the armhole seam crosses the plane over the shoulder
    /// ((outward, up) from the joint; [`seam_corners`]).
    pub seam: Option<[f32; 2]>,
    /// Largest turn of the shirt outline within [`SEAM_WINDOW`] of `seam`
    /// (degrees, either way).
    pub seam_turn_deg: f32,
}

/// How far from the seam [`seam_corners`] looks for its corner (m).
pub const SEAM_WINDOW: f32 = 0.02;

/// The armhole seams of `g`: edges with a body panel on one side and a
/// sleeve on the other.
pub fn armhole_edges(g: &Garment) -> Vec<[u32; 2]> {
    let mut by_edge: std::collections::BTreeMap<[u32; 2], u8> = std::collections::BTreeMap::new();
    for (t, tri) in g.triangles.iter().enumerate() {
        let bit = if g.sewn.triangle_panel[t] >= 2 { 2u8 } else { 1u8 };
        for k in 0..3 {
            let (a, b) = (tri[k], tri[(k + 1) % 3]);
            *by_edge.entry([a.min(b), a.max(b)]).or_insert(0) |= bit;
        }
    }
    by_edge.into_iter().filter(|&(_, m)| m == 3).map(|(e, _)| e).collect()
}

/// Fills each profile's `seam` (the highest crossing of the armhole seam
/// `edges` with its plane, on its side, as `shoulder_profiles` placed it)
/// and `seam_turn_deg`.
pub fn seam_corners(profs: &mut [ShoulderProfile], pos: &[Point3], edges: &[[u32; 2]], shoulders: [Point3; 2]) {
    for p in profs.iter_mut() {
        let j = shoulders[p.side];
        let side = if p.side == 0 { 1.0 } else { -1.0 };
        let z = j[2] + p.dz;
        let mut best: Option<[f32; 2]> = None;
        for e in edges {
            let (a, b) = (pos[e[0] as usize], pos[e[1] as usize]);
            let (da, db) = (a[2] - z, b[2] - z);
            if (da < 0.0) == (db < 0.0) || da == db {
                continue;
            }
            let t = da / (da - db);
            let q = [side * (a[0] + (b[0] - a[0]) * t - j[0]), a[1] + (b[1] - a[1]) * t - j[1]];
            if q[0] > -0.1 && best.is_none_or(|bq| q[1] > bq[1]) {
                best = Some(q);
            }
        }
        p.seam = best;
        p.seam_turn_deg = best.map_or(f32::NAN, |sq| {
            let pts = &p.shirt.points;
            (1..pts.len().saturating_sub(1))
                .filter(|&i| ((pts[i][0] - sq[0]).powi(2) + (pts[i][1] - sq[1]).powi(2)).sqrt() <= SEAM_WINDOW)
                .map(|i| p.shirt.turns[i - 1].abs())
                .fold(0.0f32, f32::max)
        });
    }
}

/// Outlines of the shirt and the body in planes at the joints offset by
/// each of `dzs`, both sides (arms `arm_deg` below horizontal), measured
/// every `step`; `anchors`: [neck side, shoulder top] per side (left,
/// right), world positions ([`body_anchors`]).
pub fn shoulder_profiles(
    shirt: (&[Point3], &[[u32; 3]]),
    body: (&[Point3], &[[u32; 3]]),
    shoulders: [Point3; 2],
    arm_deg: f32,
    dzs: &[f32],
    step: f32,
    anchors: Option<[[Point3; 2]; 2]>,
) -> Vec<ShoulderProfile> {
    let angles = profile_angles(arm_deg);
    let mut out = Vec::new();
    for (k, &j) in shoulders.iter().enumerate() {
        let side = if k == 0 { 1.0 } else { -1.0 };
        for &dz in dzs {
            let c = [j[0], j[1], j[2] + dz];
            let so = ray_outline(shirt.0, shirt.1, c, side, &angles);
            let run = longest_run(&so);
            let bo = ray_outline(body.0, body.1, c, side, &angles[run.clone()]);
            let sp: Vec<[f32; 2]> = so[run.clone()].iter().flatten().copied().collect();
            // The body along the same rays (its own longest run within them).
            let br = longest_run(&bo);
            let bp: Vec<[f32; 2]> = bo[br].iter().flatten().copied().collect();
            // Anchors (neck side, shoulder top; world) in the plane.
            let an = anchors.map(|a| [a[0][k], a[1][k]].map(|p| [side * (p[0] - j[0]), p[1] - j[1]]));
            out.push(ShoulderProfile {
                side: k,
                dz,
                shirt: profile_stats(&sp, step, an),
                body: profile_stats(&bp, step, an),
                angle_from: angles.get(run.start).copied().unwrap_or(f32::NAN),
                angle_to: angles.get(run.end.saturating_sub(1)).copied().unwrap_or(f32::NAN),
                seam: None,
                seam_turn_deg: f32::NAN,
            });
        }
    }
    out
}

/// The measurement anchors of `b`: neck side ([`Measured::neck_side`],
/// mirrored) and shoulder top (`socket_shoulder_l`/`_r`); None without
/// the shoulder sockets.
pub fn body_anchors(b: &Body, m: &Measured) -> Option<[[Point3; 2]; 2]> {
    let sh = [b.socket("socket_shoulder_l")?, b.socket("socket_shoulder_r")?];
    let z = 0.5 * (b.shoulders[0][2] + b.shoulders[1][2]);
    let n = [[m.neck_side[0], m.neck_side[1], z], [-m.neck_side[0], m.neck_side[1], z]];
    Some([n, sh])
}

/// OBJ text of a triangle mesh.
pub fn obj(pos: &[Point3], tris: &[[u32; 3]]) -> String {
    use std::fmt::Write as _;
    let mut s = String::new();
    for p in pos {
        writeln!(s, "v {} {} {}", p[0], p[1], p[2]).unwrap();
    }
    for t in tris {
        writeln!(s, "f {} {} {}", t[0] + 1, t[1] + 1, t[2] + 1).unwrap();
    }
    s
}

/// A number for JSON: `null` if not finite.
pub fn num(x: f32, decimals: usize) -> String {
    if x.is_finite() {
        format!("{x:.decimals$}")
    } else {
        "null".into()
    }
}

/// JSON of the profile measures (and the outlines, m, 4 decimals).
pub fn profiles_json(ps: &[ShoulderProfile]) -> String {
    let st = |s: &ProfileStats| {
        let pts: Vec<String> = s.points.iter().map(|p| format!("[{},{}]", num(p[0], 4), num(p[1], 4))).collect();
        format!(
            "{{\"length_m\":{},\"max_turn_deg\":{},\"max_concave_deg\":{},\"dip_mm\":{},\"dip_free_mm\":{},\"dip_rise_mm\":{},\"points\":[{}],\"turns\":[{}]}}",
            num(s.length, 4),
            num(s.max_turn_deg, 2),
            num(s.max_concave_deg, 2),
            num(s.dip * 1e3, 2),
            num(s.dip_free * 1e3, 2),
            num(s.dip_rise * 1e3, 2),
            pts.join(","),
            s.turns.iter().map(|t| num(*t, 1)).collect::<Vec<_>>().join(",")
        )
    };
    let rows: Vec<String> = ps
        .iter()
        .map(|p| {
            format!(
                "{{\"side\":\"{}\",\"dz_cm\":{},\"angle_from\":{},\"angle_to\":{},\"seam\":{},\"seam_turn_deg\":{},\"shirt\":{},\"body\":{}}}",
                if p.side == 0 { "left" } else { "right" },
                num(p.dz * 100.0, 1),
                num(p.angle_from, 1),
                num(p.angle_to, 1),
                p.seam.map_or("null".into(), |q| format!("[{},{}]", num(q[0], 4), num(q[1], 4))),
                num(p.seam_turn_deg, 1),
                st(&p.shirt),
                st(&p.body)
            )
        })
        .collect();
    format!("[{}]", rows.join(","))
}
