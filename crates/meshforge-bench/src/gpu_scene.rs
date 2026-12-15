//! The GPU cloth spike's scene (docs/gpu-cloth.md): a square of cloth
//! (`n` x `n` quads, 0.3 m) with a small patch at its centre bound to a
//! plain head form (an ellipsoid, no features) that turns and nods, and a
//! rigid bill (a thin box) in front of the forehead moving with it: the
//! cloth drapes over the head and the bill like a soft cap. Y up, metres.
//!
//! Shared by `meshforge-bench`'s `gpu-cloth` binary and meshforge's
//! `cloth_gpu` test (included by path), so it uses only the public API.

#![allow(dead_code)]

use meshforge::math::Point3;
use meshforge::ops::cloth::{ClothCollider, ClothOptions, ClothSim};
use meshforge::Mesh;

/// Cloth, pins, and the two colliders' meshes at rest.
pub struct CapScene {
    pub cloth: Mesh,
    pub pins: Vec<u32>,
    pub head: Mesh,
    pub bill: Mesh,
}

/// The head form's half-axes (m).
pub const HEAD: [f32; 3] = [0.08, 0.10, 0.09];

fn map(m: &mut Mesh, f: impl Fn(Point3) -> Point3) {
    for p in m.positions_mut() {
        *p = f(*p);
    }
}

/// The scene with an `n` x `n` cloth ((n+1)² vertices).
pub fn cap_scene(n: u32) -> CapScene {
    let mut cloth = Mesh::grid(n, n, 0.3, 0.3);
    // XY facing +Z -> XZ facing +Y, just above the crown.
    map(&mut cloth, |p| [p[0], HEAD[1] + 0.006, -p[1]]);
    let pins: Vec<u32> = cloth
        .vertices()
        .filter(|v| {
            let p = cloth.positions()[v.index()];
            (p[0] * p[0] + p[2] * p[2]).sqrt() < 0.022
        })
        .map(|v| v.raw())
        .collect();
    let mut head = Mesh::uv_sphere(1.0, 48, 32);
    map(&mut head, |p| [p[0] * HEAD[0], p[1] * HEAD[1], p[2] * HEAD[2]]);
    let mut bill = Mesh::cube(1.0);
    map(&mut bill, |p| [p[0] * 0.085, 0.04 + p[1] * 0.005, 0.095 + p[2] * 0.06]);
    CapScene { cloth, pins, head, bill }
}

/// Solver settings: the defaults with 32 substeps at 30 fps.
pub fn options() -> ClothOptions {
    let mut o = ClothOptions::default();
    o.substeps = 32;
    o.fps = 30.0;
    o
}

/// The head's rigid pose at frame `f`: a turn about Y and a nod about X.
pub fn pose_point(p: Point3, f: u32) -> Point3 {
    let t = f as f32;
    let yaw = 0.5 * (std::f32::consts::TAU * t / 40.0).sin();
    let pitch = 0.15 * (std::f32::consts::TAU * t / 25.0).sin();
    let (sy, cy) = yaw.sin_cos();
    let (sp, cp) = pitch.sin_cos();
    // Nod (about X) then turn (about Y).
    let q = [p[0], p[1] * cp - p[2] * sp, p[1] * sp + p[2] * cp];
    [q[0] * cy + q[2] * sy, q[1], -q[0] * sy + q[2] * cy]
}

/// The colliders (head, bill), both able to move.
pub fn colliders(s: &CapScene) -> Vec<ClothCollider> {
    vec![
        ClothCollider::new_moving(&s.head).expect("head"),
        ClothCollider::new_moving(&s.bill).expect("bill"),
    ]
}

/// The colliders' poses at frame `f` (in their own vertex order).
pub fn poses(s: &CapScene, cols: &[ClothCollider], f: u32) -> Vec<Vec<Point3>> {
    [&s.head, &s.bill]
        .iter()
        .zip(cols)
        .map(|(m, c)| {
            let slots = c.mesh_slots().expect("moving");
            slots.iter().map(|&k| pose_point(m.positions()[k as usize], f)).collect()
        })
        .collect()
}

/// The CPU sim with the centre patch bound to the head.
pub fn sim(s: &CapScene, cols: &[ClothCollider], opts: &ClothOptions) -> ClothSim {
    let mut sim = ClothSim::new(&s.cloth, &s.pins, opts).expect("sim");
    sim.bind_pins(&cols[0], 0, &s.pins).expect("bind");
    sim
}

/// The cloth mesh with the sim's positions.
pub fn cloth_at(s: &CapScene, x: &[Point3]) -> Mesh {
    let mut m = s.cloth.clone();
    m.positions_mut().copy_from_slice(x);
    m
}

/// Symmetric surface distance between two cloths with the same topology at
/// positions `a` and `b`: each one's vertices to the other's surface, the
/// largest (the Hausdorff distance on vertex samples) and the mean (m).
/// Unlike the vertex-to-vertex distance it does not count cloth that slid
/// along its own surface.
pub fn surface_distance(m: &Mesh, a: &[Point3], b: &[Point3]) -> (f32, f32) {
    use meshforge::weights::bvh::Bvh;
    let tris = m.to_triangles();
    let one_way = |from: &[Point3], to: &[Point3]| {
        let bvh = Bvh::new(to, &tris);
        let mut max = 0.0f32;
        let mut sum = 0.0f64;
        let mut n = 0usize;
        for v in m.vertices() {
            let p = from[v.index()];
            if let Some(h) = bvh.closest_point(p, f32::INFINITY) {
                let d = h.dist2.max(0.0).sqrt();
                max = max.max(d);
                sum += d as f64;
                n += 1;
            }
        }
        (max, (sum / n.max(1) as f64) as f32)
    };
    let (m1, s1) = one_way(a, b);
    let (m2, s2) = one_way(b, a);
    (m1.max(m2), 0.5 * (s1 + s2))
}
