//! Moving and deforming colliders, and pins bound to them.

use super::*;
use crate::Mesh;

fn hash(p: &[Point3]) -> u64 {
    let mut h = 0xcbf29ce484222325u64;
    for q in p {
        for c in q {
            h ^= c.to_bits() as u64;
            h = h.wrapping_mul(0x100000001b3);
        }
    }
    h
}

/// Vertical `size` x `size` sheet in the XY plane at `z`, top edge at
/// `top`, `n` x `n` quads; row 0 is the top.
fn curtain(n: u32, size: f32, top: f32, z: f32) -> Mesh {
    let w = n + 1;
    let mut p = Vec::new();
    for j in 0..=n {
        for i in 0..=n {
            p.push([
                -0.5 * size + size * i as f32 / n as f32,
                top - size * j as f32 / n as f32,
                z,
            ]);
        }
    }
    let mut f = Vec::new();
    for j in 0..n {
        for i in 0..n {
            let a = j * w + i;
            f.push([a, a + 1, a + w + 1, a + w]);
        }
    }
    Mesh::from_polygons(&p, &f).unwrap()
}

/// Open tube of `radius` around Y from `top` down `len`: `seg` around,
/// `rings` quad rows; ring 0 (vertices `0..seg`) is the top.
pub(super) fn tube(radius: f32, top: f32, len: f32, seg: u32, rings: u32) -> Mesh {
    let mut p = Vec::new();
    for j in 0..=rings {
        let y = top - len * j as f32 / rings as f32;
        for s in 0..seg {
            let t = 2.0 * std::f32::consts::PI * s as f32 / seg as f32;
            p.push([radius * libm::sinf(t), y, radius * libm::cosf(t)]);
        }
    }
    let mut f = Vec::new();
    for j in 0..rings {
        for s in 0..seg {
            let a = j * seg + s;
            let b = j * seg + (s + 1) % seg;
            f.push([a, a + seg, b + seg, b]);
        }
    }
    Mesh::from_polygons(&p, &f).unwrap()
}

fn translated(base: &[Point3], d: Vec3) -> Vec<Point3> {
    base.iter().map(|&p| add(p, d)).collect()
}

/// `base` turned by `a` radians about +Y, then moved by `d`.
fn turned(base: &[Point3], a: f32, d: Vec3) -> Vec<Point3> {
    let (s, c) = (libm::sinf(a), libm::cosf(a));
    base.iter()
        .map(|p| [c * p[0] + s * p[2] + d[0], p[1] + d[1], -s * p[0] + c * p[2] + d[2]])
        .collect()
}

/// Cloth vertices inside the closed collider `c` (any depth).
fn inside(sim: &ClothSim, c: &ClothCollider) -> usize {
    sim.free
        .iter()
        .filter(|&&i| {
            c.query(sim.x[i as usize], f32::INFINITY)
                .is_some_and(|h| h.signed_distance < 0.0)
        })
        .count()
}

#[test]
fn refit_keeps_queries_exact() {
    let ball = Mesh::uv_sphere(0.3, 24, 12);
    let mut c = ClothCollider::new_moving(&ball).unwrap();
    let base = c.positions().unwrap().to_vec();
    let to = turned(&base, 0.7, [0.4, -0.1, 0.2]);
    assert!(c.begin_motion(&to, 0.5));
    c.set_time(1.0);
    assert_eq!(c.positions().unwrap(), &to[..]);
    // The refitted tree answers like one built for the new pose.
    let fresh = ClothCollider::from_triangles(to.clone(), c.triangles().to_vec()).unwrap();
    for k in 0..200 {
        let t = k as f32 * 0.37;
        let p = [0.4 + 0.5 * libm::sinf(t), -0.1 + 0.5 * libm::cosf(1.3 * t), 0.2 + 0.4 * libm::sinf(0.7 * t)];
        let a = c.query(p, f32::INFINITY).unwrap();
        let b = fresh.query(p, f32::INFINITY).unwrap();
        assert!((a.signed_distance - b.signed_distance).abs() < 1e-5, "{a:?} vs {b:?}");
        assert!(dot(a.normal, b.normal) > 0.999);
        // Rigid motion: the surface velocity is the displacement over dt.
        assert!(length(a.velocity) > 0.0);
    }
    // A static collider reports no velocity.
    let s = ClothCollider::new(&ball).unwrap();
    assert_eq!(s.query([0.0, 0.5, 0.0], 1.0).unwrap().velocity, [0.0; 3]);
}

/// The ball's centre z at frame `f`: 0.3 m behind the curtain for 12
/// frames, then 4 m/s (17 cm a frame, more than its 10 cm radius) until it
/// is 5 cm past the curtain's plane, where it stops. (Pushed much further,
/// the pinned curtain, which may stretch only 10 % past its rest distance
/// from the pins, has to let the ball through.)
fn ball_z(f: u32) -> f32 {
    if f < 12 {
        -0.3
    } else {
        (-0.3 + 4.0 * (f - 11) as f32 / 24.0).min(0.05)
    }
}

/// Cloth vertices in the ball's shadow (behind its centre along +z, within
/// its radius of the axis) and off its surface: cloth it passed through.
fn behind(sim: &ClothSim, centre: Point3, r: f32) -> usize {
    sim.free
        .iter()
        .filter(|&&i| {
            let d = sub(sim.x[i as usize], centre);
            d[2] < 0.0 && d[0] * d[0] + d[1] * d[1] < r * r && length(d) > r + 2.0 * sim.opts.thickness
        })
        .count()
}

/// A ball moving at 4 m/s through a hanging curtain pushes it ahead
/// without any cloth vertex ever ending up inside the ball.
#[test]
fn moving_sphere_pushes_hanging_sheet_without_tunnelling() {
    let ball = Mesh::uv_sphere(0.1, 32, 16);
    let mut col = vec![ClothCollider::new_moving(&ball).unwrap()];
    let base = col[0].positions().unwrap().to_vec();
    let n = 30u32;
    let m = curtain(n, 0.8, 1.0, 0.0);
    let pins: Vec<u32> = (0..=n).collect();
    let mut sim = ClothSim::new(&m, &pins, &ClothOptions::default()).unwrap();
    assert!(col[0].begin_motion(&translated(&base, [0.0, 0.6, ball_z(0)]), 1.0));
    col[0].set_time(1.0);
    let (mut worst, mut passed) = (0, 0);
    for f in 1..=30 {
        let pose = translated(&base, [0.0, 0.6, ball_z(f)]);
        sim.step_frame_moving(&mut col, &[Some(&pose)]).unwrap();
        worst = worst.max(inside(&sim, &col[0]));
        passed = passed.max(behind(&sim, [0.0, 0.6, ball_z(f)], 0.1));
    }
    assert_eq!(worst, 0, "cloth vertices inside the moving ball");
    assert_eq!(passed, 0, "cloth vertices the ball passed through");
    // The ball (now at z = 0.05, its front at 0.15) carried the curtain
    // ahead of it: the cloth on its axis is on its front.
    let front = sim
        .positions()
        .iter()
        .min_by(|a, b| {
            let d = |p: &Point3| p[0] * p[0] + (p[1] - 0.6) * (p[1] - 0.6);
            d(a).total_cmp(&d(b))
        })
        .copied()
        .unwrap();
    assert!(front[2] > 0.14, "curtain on the ball's axis is at {front:?}");
    assert_eq!(sim.report(&[&col[0]]).pins_moved, 0);
}

/// The ball scene with a ball of radius `r` and `substeps`: the most cloth
/// vertices inside the ball and behind it (passed through) over the run,
/// and the frames flagged as too fast for contact.
fn ball_probe(r: f32, substeps: u32) -> (usize, usize, u32) {
    let ball = Mesh::uv_sphere(r, 32, 16);
    let mut col = vec![ClothCollider::new_moving(&ball).unwrap()];
    let base = col[0].positions().unwrap().to_vec();
    let n = 30u32;
    let m = curtain(n, 0.8, 1.0, 0.0);
    let pins: Vec<u32> = (0..=n).collect();
    let opts = ClothOptions { substeps, ..ClothOptions::default() };
    let mut sim = ClothSim::new(&m, &pins, &opts).unwrap();
    assert!(col[0].begin_motion(&translated(&base, [0.0, 0.6, ball_z(0)]), 1.0));
    col[0].set_time(1.0);
    let (mut worst, mut passed) = (0, 0);
    for f in 1..=30 {
        let pose = translated(&base, [0.0, 0.6, ball_z(f)]);
        sim.step_frame_moving(&mut col, &[Some(&pose)]).unwrap();
        worst = worst.max(inside(&sim, &col[0]));
        passed = passed.max(behind(&sim, [0.0, 0.6, ball_z(f)], r));
    }
    (worst, passed, sim.fast_collider_frames())
}

/// Fewer substeps (a window covers more of the ball's travel) and small
/// balls: contact holds while the ball moves at most an eighth of its
/// thickness per substep, and frames where it moves more are flagged.
#[test]
fn fast_and_small_balls_do_not_pass_through() {
    for (r, substeps) in [(0.1, 4), (0.1, 8), (0.1, 16), (0.02, 16), (0.02, 32), (0.02, 64), (0.01, 32), (0.01, 128)] {
        let (inside, passed, fast) = ball_probe(r, substeps);
        eprintln!("ball r {r} substeps {substeps}: inside {inside}, passed {passed}, fast frames {fast}");
        // Safe while the ball moves at most an eighth of its thickness (a
        // quarter of its radius) per substep.
        let per = 4.0 / (24.0 * substeps as f32);
        if per <= 0.25 * r {
            assert_eq!((inside, passed, fast), (0, 0, 0), "ball r {r}, {substeps} substeps");
        } else {
            assert!(fast > 0, "ball r {r}, {substeps} substeps: too fast but not flagged");
        }
    }
}

/// A 30 x 30 x 1 cm plate turned `deg` about Y, driven into the curtain at
/// 4 m/s: (most vertices inside it at a sample, vertices that went through
/// it, fast frames). Through: net front-to-back crossings of the plate's
/// mid-plane inside its outline, along each vertex's path sampled 8 times
/// a frame (frames 8 times shorter, `substeps / 8` each: the same substep
/// length). Sampled once a frame, a vertex that wraps round the rim within
/// a frame (from outside the outline to behind the plate) draws a chord
/// through the outline's edge and counts as through when it is not.
fn plate_probe(deg: f32, substeps: u32) -> (usize, usize, u32) {
    let k = 8;
    assert_eq!(substeps % k, 0);
    let z_at = |s: u32| -> f32 {
        let (f, r) = (s / k, (s % k) as f32 / k as f32);
        ball_z(f) + (ball_z(f + 1) - ball_z(f)) * r
    };
    let (sn, cs) = deg.to_radians().sin_cos();
    let mut plate = Mesh::cube(1.0);
    for p in plate.positions_mut() {
        let q = [p[0] * 0.3, p[1] * 0.3, p[2] * 0.01];
        *p = [q[0] * cs + q[2] * sn, q[1], -q[0] * sn + q[2] * cs];
    }
    let (ex, n) = ([cs, 0.0, -sn], [sn, 0.0, cs]);
    let mut col = vec![ClothCollider::new_moving(&plate).unwrap()];
    let base = col[0].positions().unwrap().to_vec();
    let m = curtain(30, 0.8, 1.0, 0.0);
    let pins: Vec<u32> = (0..=30).collect();
    let opts = ClothOptions { substeps: substeps / k, fps: 24.0 * k as f32, ..ClothOptions::default() };
    let mut sim = ClothSim::new(&m, &pins, &opts).unwrap();
    assert!(col[0].begin_motion(&translated(&base, [0.0, 0.6, ball_z(0)]), 1.0));
    col[0].set_time(1.0);
    // Positions in the plate's frame (it only translates).
    let local = |sim: &ClothSim, c: Point3| -> Vec<Point3> {
        sim.x.iter().map(|&p| {
            let d = sub(p, c);
            [dot(d, ex), d[1], dot(d, n)]
        }).collect()
    };
    let mut prev = local(&sim, [0.0, 0.6, ball_z(0)]);
    let mut net = vec![0i32; sim.x.len()];
    let (mut worst, mut through) = (0, 0);
    for f in 1..=30 * k {
        let c = [0.0, 0.6, z_at(f)];
        sim.step_frame_moving(&mut col, &[Some(&translated(&base, c))]).unwrap();
        worst = worst.max(inside(&sim, &col[0]));
        let now = local(&sim, c);
        for (k, (a, b)) in prev.iter().zip(&now).enumerate() {
            if (a[2] > 0.0) != (b[2] > 0.0) {
                let t = a[2] / (a[2] - b[2]);
                let (u, v) = (a[0] + (b[0] - a[0]) * t, a[1] + (b[1] - a[1]) * t);
                if u.abs() < 0.15 && v.abs() < 0.15 {
                    net[k] += if a[2] > 0.0 { 1 } else { -1 };
                }
            }
        }
        prev = now;
        through = through.max(net.iter().filter(|&&x| x > 0).count());
    }
    (worst, through, sim.fast_collider_frames())
}

/// A thin plate turned 45 degrees: its bounding box is 22 cm deep but it is
/// 1 cm thick, and the thickness (not the box) sets the safe speed: at 4
/// m/s an eighth of 1 cm a substep is 133.3 substeps a frame. Just under
/// (128) and further under it is flagged; just over (136) and at 256 it is
/// held at 0, 30, 45 and 60 degrees. Cloth goes through only in flagged
/// cases (at 45 degrees: 8 and 16 substeps); 32 and 128 are flagged and
/// hold, so the eighth leaves margin. 8 substeps must let cloth through,
/// or the probe is broken.
#[test]
fn turned_thin_plate_is_flagged_or_held() {
    let mut cases: Vec<(f32, u32)> = [8, 32, 128, 136, 256].iter().map(|&s| (45.0, s)).collect();
    cases.extend([(0.0, 136), (30.0, 136), (60.0, 136)]);
    for (deg, substeps) in cases {
        let (inside, through, fast) = plate_probe(deg, substeps);
        eprintln!("plate {deg} deg, {substeps} substeps: inside {inside}, through {through}, fast frames {fast}");
        let per = 4.0 / (24.0 * substeps as f32);
        if substeps == 8 {
            assert!(through > 0, "{deg} deg, 8 substeps: no cloth through, the probe sees nothing");
        }
        if per <= 0.01 / 8.0 {
            assert_eq!((inside, through, fast), (0, 0, 0), "{deg} deg, {substeps} substeps");
        } else {
            assert!(fast > 0, "{deg} deg, {substeps} substeps: too fast for a 1 cm plate but not flagged");
        }
    }
}

/// Thickness is the extent across the thinnest principal axis: the same
/// for a turned plate as for an aligned one, and a sphere's diameter.
#[test]
fn thickness_does_not_depend_on_turning() {
    let mut plate = Mesh::cube(1.0);
    for p in plate.positions_mut() {
        *p = [p[0] * 0.3, p[1] * 0.3, p[2] * 0.01];
    }
    let flat = super::collide::thickness(plate.positions());
    let turned: Vec<Point3> = plate
        .positions()
        .iter()
        .map(|p| {
            let (s, c) = 0.7f32.sin_cos();
            let q = [p[0] * c + p[2] * s, p[1], -p[0] * s + p[2] * c];
            let (s, c) = 0.4f32.sin_cos();
            [q[0], q[1] * c - q[2] * s, q[1] * s + q[2] * c]
        })
        .collect();
    let t = super::collide::thickness(&turned);
    assert!((flat - 0.01).abs() < 1e-5 && (t - 0.01).abs() < 1e-4, "{flat} {t}");
    let ball = super::collide::thickness(Mesh::uv_sphere(0.1, 32, 16).positions());
    assert!(ball > 0.19 && ball <= 0.2001, "{ball}");
}

/// A flat floor (thickness 0) counts as twice the cloth's thickness: moving
/// it 1 mm a frame is not flagged.
#[test]
fn slow_flat_floor_is_not_flagged() {
    let floor = Mesh::grid(8, 8, 2.0, 2.0);
    let mut col = vec![ClothCollider::new_moving(&floor).unwrap()];
    let base = col[0].positions().unwrap().to_vec();
    let m = curtain(10, 0.4, 0.5, 0.2);
    let mut sim = ClothSim::new(&m, &[], &ClothOptions::default()).unwrap();
    for f in 1..=10 {
        let pose = translated(&base, [0.0, 0.0, 0.001 * f as f32]);
        sim.step_frame_moving(&mut col, &[Some(&pose)]).unwrap();
    }
    assert_eq!(sim.fast_collider_frames(), 0);
}

/// Bound pins report their largest offset from the surface and those on
/// sliver triangles.
#[test]
fn pin_binding_report_counts_offsets_and_slivers() {
    // Two triangles: a good one and a sliver (its third corner nearly on
    // its long edge).
    let pos = vec![[0.0, 0.0, 0.0], [1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [2.0, 0.0, 0.0], [3.0, 0.0, 0.0], [2.5, 0.001, 0.0]];
    let c = ClothCollider::from_triangles_moving(pos, vec![[0, 1, 2], [3, 4, 5]]).unwrap();
    let m = curtain(2, 0.2, 0.0, 0.0);
    let mut sim = ClothSim::new(&m, &[0, 1, 2], &ClothOptions::default()).unwrap();
    // Put the pins: 0 over the good triangle 0.05 up, 1 over the sliver.
    sim.x[0] = [0.2, 0.2, 0.05];
    sim.x[1] = [2.5, 0.0005, 0.01];
    assert_eq!(sim.bind_pins(&c, 0, &[1, 0, 0]), Ok(2), "duplicates count once");
    let (off, slivers) = sim.pin_binding_report();
    assert!((off - 0.05).abs() < 1e-6, "{off}");
    assert_eq!(slivers, 1);
}

/// The same ball given to the solver as a static collider rebuilt at each
/// frame's pose (the way to fake motion without this feature) leaves cloth
/// inside it: the test above is not easy.
#[test]
fn teleported_static_ball_tunnels() {
    let ball = Mesh::uv_sphere(0.1, 32, 16);
    let base: Vec<Point3> = ball.positions().to_vec();
    let n = 30u32;
    let m = curtain(n, 0.8, 1.0, 0.0);
    let pins: Vec<u32> = (0..=n).collect();
    let mut sim = ClothSim::new(&m, &pins, &ClothOptions::default()).unwrap();
    let (mut worst, mut passed) = (0, 0);
    for f in 1..=30 {
        let mut b = ball.clone();
        b.positions_mut().copy_from_slice(&translated(&base, [0.0, 0.6, ball_z(f)]));
        let c = ClothCollider::new(&b).unwrap();
        sim.step_frame(&[&c]).unwrap();
        worst = worst.max(inside(&sim, &c));
        passed = passed.max(behind(&sim, [0.0, 0.6, ball_z(f)], 0.1));
    }
    eprintln!("teleported ball: at most {worst} vertices inside, {passed} passed through");
    assert!(worst + passed > 0, "a ball jumping 17 cm a frame should catch or pass cloth");
}

struct Skirt {
    sim: ClothSim,
    col: Vec<ClothCollider>,
    base: Vec<Point3>,
    seg: u32,
}

/// A tube skirt pinned at the top of a capped cylinder ("hips"), its top
/// ring bound to the cylinder.
fn skirt() -> Skirt {
    let body = Mesh::cylinder(0.15, 0.8, 32, true);
    let col = vec![ClothCollider::new_moving(&body).unwrap()];
    let base = col[0].positions().unwrap().to_vec();
    let seg = 32;
    let m = tube(0.16, 0.3, 0.4, seg, 16);
    let pins: Vec<u32> = (0..seg).collect();
    let mut sim = ClothSim::new(&m, &pins, &ClothOptions::default()).unwrap();
    assert_eq!(sim.bind_pins(&col[0], 0, &pins).unwrap(), seg as usize);
    Skirt { sim, col, base, seg }
}

/// The cylinder's pose at frame `f`: turning at 180°/s about Y and moving
/// along X at 0.6 m/s, after a 6-frame hold.
fn skirt_pose(base: &[Point3], f: u32) -> Vec<Point3> {
    let t = f.saturating_sub(6) as f32 / 24.0;
    turned(base, std::f32::consts::PI * t, [0.6 * t, 0.0, 0.0])
}

#[test]
fn skirt_stays_on_a_turning_moving_body() {
    let Skirt { mut sim, mut col, base, seg } = skirt();
    let mut worst_inside = 0;
    let mut worst_drift = 0.0f32;
    for f in 1..=54 {
        let pose = skirt_pose(&base, f);
        sim.step_frame_moving(&mut col, &[Some(&pose)]).unwrap();
        worst_inside = worst_inside.max(inside(&sim, &col[0]));
        worst_drift = worst_drift.max(sim.pin_drift(&[&col[0]]));
    }
    // 2 s of turning: the body went 180° x 2 = one full turn and 1.2 m.
    let x = sim.positions();
    let centre = skirt_pose(&base, 54).iter().fold([0.0f32; 3], |a, p| add(a, scale(*p, 1.0 / base.len() as f32)));
    assert_eq!(worst_inside, 0, "skirt vertices inside the body");
    assert!(worst_drift < 1e-5, "bound pins drifted {worst_drift}");
    // The pinned ring sits 0.16 from the axis, as at the start.
    for &v in &x[..seg as usize] {
        let r = ((v[0] - centre[0]).powi(2) + (v[2] - centre[2]).powi(2)).sqrt();
        assert!((r - 0.16).abs() < 1e-3, "waistband at radius {r}");
    }
    // The hem came along: every vertex within 0.35 m of the axis.
    let far = x
        .iter()
        .map(|v| ((v[0] - centre[0]).powi(2) + (v[2] - centre[2]).powi(2)).sqrt())
        .fold(0.0f32, f32::max);
    assert!(far < 0.35, "a skirt vertex is {far} from the body axis");
    let r = sim.report(&[&col[0]]);
    assert!(r.max_strain < 0.25, "max strain {}", r.max_strain);
}

#[test]
fn moving_collider_run_is_deterministic() {
    let run = || {
        let Skirt { mut sim, mut col, base, .. } = skirt();
        for f in 1..=24 {
            let pose = skirt_pose(&base, f);
            sim.step_frame_moving(&mut col, &[Some(&pose)]).unwrap();
        }
        hash(sim.positions())
    };
    let a = run();
    assert_eq!(a, run());
    #[cfg(feature = "rayon")]
    for threads in [1, 4] {
        let pool = rayon::ThreadPoolBuilder::new().num_threads(threads).build().unwrap();
        assert_eq!(pool.install(run), a, "{threads} threads");
    }
    // Pinned value: native and wasm32 give the same bits (f32 + libm).
    eprintln!("moving-collider skirt hash {a:#018x}");
}

#[test]
fn held_moving_collider_matches_a_static_one() {
    // A moving collider that never moves gives the static result exactly.
    let ball = Mesh::uv_sphere(0.3, 24, 12);
    let m = curtain(12, 0.6, 0.5, 0.0);
    let mut flat = m.clone();
    for p in flat.positions_mut() {
        *p = [p[0], 0.4, p[1] - 0.2];
    }
    let s = ClothCollider::new(&ball).unwrap();
    let mut a = ClothSim::new(&flat, &[], &ClothOptions::default()).unwrap();
    a.run(10, false, &[&s]).unwrap();
    let mut mv = vec![ClothCollider::new_moving(&ball).unwrap()];
    let mut b = ClothSim::new(&flat, &[], &ClothOptions::default()).unwrap();
    for _ in 0..10 {
        b.step_frame_moving(&mut mv, &[None]).unwrap();
    }
    assert_eq!(hash(a.positions()), hash(b.positions()));
}

#[test]
fn bad_poses_and_bindings_are_refused() {
    let ball = Mesh::uv_sphere(0.3, 12, 6);
    let mut s = vec![ClothCollider::new(&ball).unwrap()];
    let m = curtain(4, 0.5, 1.0, 0.0);
    let mut sim = ClothSim::new(&m, &[0], &ClothOptions::default()).unwrap();
    // Static colliders cannot take a pose or carry pins.
    let pose = ball.positions().to_vec();
    assert!(matches!(
        sim.step_frame_moving(&mut s, &[Some(&pose)]),
        Err(ClothError::BadOption("colliders", _))
    ));
    assert!(sim.bind_pins(&s[0], 0, &[0]).is_err());
    let mut mv = vec![ClothCollider::new_moving(&ball).unwrap()];
    // Wrong length, non-finite.
    assert!(sim.step_frame_moving(&mut mv, &[Some(&pose[..3])]).is_err());
    let mut nan = pose.clone();
    nan[0][1] = f32::NAN;
    assert!(sim.step_frame_moving(&mut mv, &[Some(&nan)]).is_err());
    // Only pinned vertices bind.
    assert_eq!(sim.bind_pins(&mv[0], 0, &[1]), Err(ClothError::BadPin(1)));
    assert_eq!(sim.bind_pins(&mv[0], 0, &[0]), Ok(1));
    // A pin bound to collider 1 with only one collider given is refused,
    // not a panic.
    let mut sim2 = ClothSim::new(&m, &[0], &ClothOptions::default()).unwrap();
    sim2.bind_pins(&mv[0], 1, &[0]).unwrap();
    assert!(matches!(
        sim2.step_frame_moving(&mut mv, &[None]),
        Err(ClothError::BadOption("colliders", _))
    ));
    // A binding whose triangle the collider does not have gives no point.
    let b = SurfaceBinding { tri: u32::MAX, bary: [1.0, 0.0, 0.0], offset: [0.0; 3] };
    assert_eq!(mv[0].bound_point(&b, 0.5), None);
}

/// A moving collider keeps its pose state beside the static parts: about
/// 40 bytes per triangle on a closed body, so the command's 448-byte
/// estimate per collider triangle (the static build peak) still holds.
#[test]
fn moving_collider_memory_fits_the_estimate() {
    let body = Mesh::uv_sphere(0.3, 128, 64);
    let s = ClothCollider::new(&body).unwrap();
    let m = ClothCollider::new_moving(&body).unwrap();
    let t = m.num_triangles();
    let extra = (m.memory_bytes() - s.memory_bytes()) as f64 / t as f64;
    let kept = m.memory_bytes() as f64 / t as f64;
    eprintln!("{t} tris: moving state {extra:.1} B/tri, collider keeps {kept:.1} B/tri");
    assert!(extra < 48.0, "{extra}");
    assert!(kept < 448.0 - 60.0, "{kept}");
}

/// Cost of moving a collider: refit + normals vs a full rebuild, on a
/// 64k-triangle body. `cargo test --release -p meshforge refit_cost -- --ignored --nocapture`.
#[test]
#[ignore]
fn refit_cost() {
    let body = Mesh::uv_sphere(0.3, 256, 128);
    let mut c = ClothCollider::new_moving(&body).unwrap();
    let base = c.positions().unwrap().to_vec();
    let n = 50;
    let t0 = std::time::Instant::now();
    for k in 0..n {
        let to = turned(&base, 0.01 * k as f32, [0.001 * k as f32, 0.0, 0.0]);
        c.begin_motion(&to, 1.0 / 24.0);
        c.set_time(1.0);
    }
    let refit = t0.elapsed().as_secs_f64() / n as f64;
    let t0 = std::time::Instant::now();
    for k in 0..n {
        let to = turned(&base, 0.01 * k as f32, [0.001 * k as f32, 0.0, 0.0]);
        std::hint::black_box(ClothCollider::from_triangles(to, c.triangles().to_vec()));
    }
    let rebuild = t0.elapsed().as_secs_f64() / n as f64;
    eprintln!(
        "{} tris: refit+normals {:.3} ms, rebuild {:.3} ms ({:.1}x)",
        c.num_triangles(),
        refit * 1e3,
        rebuild * 1e3,
        rebuild / refit
    );
}

/// A V-shaped crease along X (two 0.4 m faces meeting at the origin, each
/// `beta` from the horizontal, normals into the V), as a moving collider's
/// vertex positions.
fn crease_pose(beta: f32) -> Vec<Point3> {
    let (s, c) = beta.sin_cos();
    vec![
        [-0.2, 0.0, 0.0],
        [0.2, 0.0, 0.0],
        [0.2, 0.2 * c, 0.2 * s],
        [-0.2, 0.2 * c, 0.2 * s],
        [0.2, -0.2 * c, 0.2 * s],
        [-0.2, -0.2 * c, 0.2 * s],
    ]
}

/// Signed distances of `p` from the crease's two face planes.
fn crease_sd(p: Point3, beta: f32) -> (f32, f32) {
    let (s, c) = beta.sin_cos();
    (dot(p, [0.0, -s, c]), dot(p, [0.0, s, c]))
}

/// A short strip dropped into a crease that then closes from 60° to 40°
/// (the faces from 60° to 70° off the horizontal) over 12 frames and holds:
/// with one contact plane the strip was pushed off one face into the other
/// (it alternates as the closest); with the crease's second plane it
/// settles between them, out of both, and comes to rest.
#[test]
fn closing_crease_holds_cloth_between_its_faces() {
    let faces = vec![vec![0u32, 1, 2, 3], vec![1, 0, 5, 4]];
    let base = crease_pose(60f32.to_radians());
    let body = Mesh::from_polygons(&base, &faces).unwrap();
    let mut col = vec![ClothCollider::new_moving(&body).unwrap()];
    // A 10 cm strip, 4 quads along X, 1 cm wide, 3 cm above the apex.
    let mut p = Vec::new();
    for j in 0..2 {
        for i in 0..=4 {
            p.push([-0.05 + 0.025 * i as f32, -0.005 + 0.01 * j as f32, 0.03]);
        }
    }
    let f: Vec<[u32; 4]> = (0..4).map(|i| [i, i + 1, i + 6, i + 5]).collect();
    let cloth = Mesh::from_polygons(&p, &f).unwrap();
    let opts = ClothOptions {
        gravity: [0.0, 0.0, -9.81],
        ..ClothOptions::default()
    };
    let th = opts.thickness;
    let mut sim = ClothSim::new(&cloth, &[], &opts).unwrap();
    let mut prev = sim.positions().to_vec();
    let mut speeds = Vec::new();
    for fr in 1..=60u32 {
        let beta = (60.0 + 10.0 * (fr.saturating_sub(12).min(12) as f32 / 12.0)).to_radians();
        let pose = (fr > 12 && fr <= 24).then(|| crease_pose(beta));
        sim.step_frame_moving(&mut col, &[pose.as_deref()]).unwrap();
        let x = sim.positions();
        for q in x {
            let (a, b) = crease_sd(*q, beta);
            // Never into either face (well within the contact distance).
            assert!(a > 0.2 * th && b > 0.2 * th, "frame {fr}: {q:?} is {a} / {b} from the faces");
        }
        let v = x.iter().zip(&prev).map(|(a, b)| length(sub(*a, *b)) * opts.fps).fold(0.0f32, f32::max);
        speeds.push(v);
        prev = x.to_vec();
    }
    // While the crease closes the strip rides up the face it rests on
    // (friction), then slides down into the V once it stops (frames 25 to
    // 27, up to 0.15 m/s) and rests. Settled, not chattering: from frame
    // 31 on (about 1000 substeps) slow and not speeding up.
    let tail = &speeds[30..];
    assert!(tail.iter().all(|&v| v < 1e-3), "speeds after settling {tail:?}");
    assert!(speeds[59] <= speeds[30].max(1e-5), "speed grows: {} at frame 31, {} at 60", speeds[30], speeds[59]);
    // At the bottom of the V, the contact distance from both faces.
    let beta = 70f32.to_radians();
    let low = sim.positions().iter().map(|q| crease_sd(*q, beta)).fold(f32::INFINITY, |m, (a, b)| m.min(a.max(b)));
    assert!(low < 1.2 * th, "nothing reached the bottom: {low}");
}

#[test]
fn crease_push_meets_both_planes_within_its_cap() {
    let mut s = 3u64;
    let mut rnd = || {
        s = s.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
        (s >> 40) as f32 / (1u64 << 24) as f32
    };
    let th = 0.005;
    let (mut joint, mut narrow, mut capped) = (0, 0, 0);
    for _ in 0..100_000 {
        let (d1, d2) = (0.01 * rnd() - 0.004, 0.01 * rnd() - 0.004);
        // The second plane's normal faces away from the first by more than
        // 60° (SECOND_PLANE_COS): c over [-1, 0.5).
        let c = -1.0 + 1.5 * rnd();
        let (a, b) = crease_push(d1, d2, c, th);
        let len = (a * a + b * b + 2.0 * a * b * c).max(0.0).sqrt();
        let cap = d1.max(d2) + th;
        assert!(len <= cap * (1.0 + 1e-5), "push {len} over the cap {cap} (d {d1} {d2}, c {c}: {a} {b})");
        // Shortfalls after the push.
        let (r1, r2) = (d1 - a - c * b, d2 - c * a - b);
        let single = d1.max(d2) <= 0.0 || d2 - c * d1.max(0.0) <= 0.0 || d1 - c * d2.max(0.0) <= 0.0;
        if single {
            // One plane, exactly its own shortfall (or nothing).
            assert!(b == 0.0 && a == d1.max(0.0) || a == 0.0 && b == d2.max(0.0), "d {d1} {d2} c {c}: {a} {b}");
            assert!(r1 <= 1e-7 && r2 <= 1e-7, "single push leaves a shortfall: d {d1} {d2} c {c}");
            continue;
        }
        if len >= cap * (1.0 - 1e-5) {
            capped += 1;
            continue;
        }
        if 1.0 - c * c >= CREASE_DET_MIN {
            joint += 1;
            assert!(a >= 0.0 && b >= 0.0);
            // Both met, and minimal: a plane pushed along is met exactly.
            assert!(r1 <= 1e-6 && r2 <= 1e-6, "d {d1} {d2} c {c}: {a} {b}");
            assert!(a == 0.0 || r1.abs() <= 1e-6, "plane 1 over-pushed: d {d1} {d2} c {c}: {a} {b} ({r1})");
            assert!(b == 0.0 || r2.abs() <= 1e-6, "plane 2 over-pushed: d {d1} {d2} c {c}: {a} {b} ({r2})");
        } else {
            narrow += 1;
            // Equal shortfalls, and the larger never above the old rule's
            // (half of each shortfall along its own normal).
            let (oa, ob) = (0.5 * d1.max(0.0), 0.5 * d2.max(0.0));
            let old = (d1 - oa - c * ob).max(d2 - c * oa - ob);
            assert!((r1 - r2).abs() <= 1e-6, "narrow not centred: d {d1} {d2} c {c}: {r1} {r2}");
            assert!(r1.max(r2) <= old + 1e-6, "narrow worse than the old rule: d {d1} {d2} c {c}: {} vs {old}", r1.max(r2));
        }
    }
    // Every branch is exercised.
    assert!(joint > 1000 && narrow > 1000 && capped > 1000, "joint {joint} narrow {narrow} capped {capped}");
}
