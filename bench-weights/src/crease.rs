//! Crease-crossing benchmark (`--crease [case...]`): cloth drapes that fold
//! onto themselves, from public meshforge only, native and wasm32-wasip1
//! (the same code). Per case and self-collision mode: crossings
//! (`crossings_capped`, with the complete flag), max strain and ms/frame of
//! the drape; then `ClothSim::untangle` (crossings after, ms), 12 more
//! frames (crossings) and a second untangle (final crossings, strain), and
//! an FNV-1a hash of the final positions (compare native, rayon and wasm).
//!
//! Cases: `tshirt-form` (the T-shirt sewn on the dress form with arms,
//! inflated 4 %, hatlab's light jersey, flat pattern rest, shoulders
//! pinned), `tshirt-capsule` (`walker::tshirt_for` on the capsule body,
//! `knit_jersey`, flat pattern rest), `sheet-sphere` (a 1 m sheet dropped
//! on a sphere), `sleeve-floor` (an open sleeve-sized tube lying on a
//! floor, flat rest angles, settling flat) and `tube-slump` (the tube
//! standing on end, bend 1e-7, slumping onto itself under a slightly
//! slanted gravity: a crumple, not a crease).

use meshforge::ops::cloth::{
    crossings_capped, crossings_triangles_capped, fabric_preset, ClothCollider, ClothOptions, ClothRest, ClothSim,
    RestBend, RestPanels, SelfExclusion, UntangleOptions, CROSSING_MAX_TESTS,
};
use meshforge::ops::garment::walker::{knit_jersey, tshirt_for, BodyParams, CapsuleBody, Joints, REST_ARM_DEG};
use meshforge::ops::garment::{dress_form_with_arms, tshirt, TshirtParams};
use meshforge::{Mesh, Point3};
use std::time::Instant;

struct Case {
    mesh: Mesh,
    pins: Vec<u32>,
    rest: Option<ClothRest>,
    opts: ClothOptions,
    cols: Vec<ClothCollider>,
    frames: u32,
}

fn tshirt_form() -> Case {
    let (fp, ft) = dress_form_with_arms(48);
    let mut tp = TshirtParams::default();
    tp.target_vertices = 3000;
    let g = tshirt(&tp, Some((&fp[..], &ft[..]))).unwrap();
    let fidx: Vec<u32> = ft.iter().flatten().copied().collect();
    let form = ClothCollider::new(&Mesh::from_triangles(&fp, &fidx).unwrap()).unwrap();
    let inflate = 0.04f32;
    let pos: Vec<Point3> = g
        .positions
        .iter()
        .map(|q| [q[0] * (1.0 + inflate), q[1] * (1.0 + 0.5 * inflate), q[2] * (1.0 + inflate)])
        .collect();
    let idx: Vec<u32> = g.triangles.iter().flatten().copied().collect();
    let mesh = Mesh::from_triangles(&pos, &idx).unwrap();
    // hatlab's light jersey (examples/cloth_rest.rs tshirt).
    let mut opts: ClothOptions = fabric_preset("cotton").unwrap().options();
    opts.density = 0.146;
    opts.stretch = 20000.0;
    opts.bend = 3e-7;
    opts.shear = 60.0;
    opts.damping = 5.0;
    opts.thickness = 0.002;
    opts.substeps = 64;
    opts.stretch_iterations = 16;
    opts.self_collision = true;
    let rest = ClothRest::from_panels(RestPanels::from_sewn(&g.sewn));
    Case { mesh, pins: g.pins.clone(), rest: Some(rest), opts, cols: vec![form], frames: 36 }
}

fn tshirt_capsule() -> Case {
    let body = CapsuleBody::new(&BodyParams::default()).unwrap();
    let g = tshirt_for(&body, 3000).unwrap();
    let abd = (90.0 - REST_ARM_DEG).to_radians();
    let mut j = Joints::default();
    j.shoulder_abd = [abd, abd];
    let posed = body.posed(&j, 1.0);
    let cols: Vec<ClothCollider> = body
        .parts()
        .iter()
        .zip(posed)
        .filter_map(|(part, x)| ClothCollider::from_triangles(x, part.triangles.clone()))
        .collect();
    let idx: Vec<u32> = g.triangles.iter().flatten().copied().collect();
    let mesh = Mesh::from_triangles(&g.positions, &idx).unwrap();
    let rest = ClothRest::from_panels(RestPanels::from_sewn(&g.sewn));
    Case { mesh, pins: g.pins.clone(), rest: Some(rest), opts: knit_jersey(), cols, frames: 48 }
}

fn sheet_sphere() -> Case {
    let mut mesh = Mesh::grid(48, 48, 1.0, 1.0);
    for p in mesh.positions_mut() {
        *p = [p[0], 0.3, p[1]];
    }
    let sphere = ClothCollider::new(&Mesh::uv_sphere(0.25, 32, 16)).unwrap();
    let mut opts = ClothOptions::default();
    opts.self_collision = true;
    Case { mesh, pins: vec![], rest: None, opts, cols: vec![sphere], frames: 60 }
}

fn tube(standing: bool) -> Case {
    let (nu, nv, r, len) = (32u32, 48u32, 0.07f32, 0.5f32);
    // A regular 32-gon by repeated rotation through cos and sin of
    // 2 pi / 32 (written out: trig-free, the same inputs everywhere).
    let (cs, sn) = (0.980_785_280_403_230_4_f64, 0.195_090_322_016_128_27_f64);
    let mut ring = Vec::with_capacity(nu as usize);
    let (mut c, mut s) = (1.0f64, 0.0f64);
    for _ in 0..nu {
        ring.push((c as f32, s as f32));
        (c, s) = (c * cs - s * sn, s * cs + c * sn);
    }
    let mut pos = Vec::new();
    for j in 0..=nv {
        for &(c, s) in &ring {
            let t = len * j as f32 / nv as f32;
            pos.push(if standing { [r * c, 0.005 + t, r * s] } else { [t - 0.5 * len, 0.08 + r * c, r * s] });
        }
    }
    let mut idx = Vec::new();
    for j in 0..nv {
        for i in 0..nu {
            let a = j * nu + i;
            let b = j * nu + (i + 1) % nu;
            let (c, d) = (b + nu, a + nu);
            idx.extend_from_slice(&[a, b, c, a, c, d]);
        }
    }
    let mesh = Mesh::from_triangles(&pos, &idx).unwrap();
    let floor = ClothCollider::from_triangles(
        vec![[-1.0, 0.0, -1.0], [1.0, 0.0, -1.0], [1.0, 0.0, 1.0], [-1.0, 0.0, 1.0]],
        vec![[0, 3, 2], [0, 2, 1]],
    )
    .unwrap();
    let mut opts = ClothOptions::default();
    opts.self_collision = true;
    opts.thickness = 0.003;
    if standing {
        opts.bend = 1e-7;
        opts.gravity = [0.4, -9.81, 0.0];
    } else {
        opts.bend = 1e-6;
    }
    let rest = ClothRest::default().with_bend(RestBend::Flat);
    Case { mesh, pins: vec![], rest: Some(rest), opts, cols: vec![floor], frames: if standing { 72 } else { 60 } }
}

fn fnv_positions(x: &[Point3]) -> u64 {
    let mut h = 0xcbf2_9ce4_8422_2325u64;
    for p in x {
        for c in p {
            for b in c.to_bits().to_le_bytes() {
                h ^= b as u64;
                h = h.wrapping_mul(0x100_0000_01b3);
            }
        }
    }
    h
}

fn count(sim: &ClothSim, mesh: &mut Mesh) -> (usize, bool) {
    sim.write_back(mesh);
    let c = crossings_capped(mesh, CROSSING_MAX_TESTS, 0);
    (c.count, c.complete)
}

/// Link distance between the closest corners of each crossing triangle
/// pair (breadth first over the mesh edges, at most 8): a histogram of
/// 0 (shared corner), 1, 2, 3, 4, 5..=8, more.
fn link_hist(mesh: &Mesh, x: &[Point3]) -> [usize; 7] {
    let tris = mesh.to_triangles();
    let c = crossings_triangles_capped(x, &tris, CROSSING_MAX_TESTS, 1 << 16);
    let n = x.len();
    let mut adj: Vec<Vec<u32>> = vec![Vec::new(); n];
    for t in &tris {
        for k in 0..3 {
            let (a, b) = (t[k], t[(k + 1) % 3]);
            adj[a as usize].push(b);
            adj[b as usize].push(a);
        }
    }
    let mut dist = vec![u32::MAX; n];
    let mut h = [0usize; 7];
    for [i, j] in c.pairs {
        let (ti, tj) = (tris[i as usize], tris[j as usize]);
        let mut front: Vec<u32> = ti.to_vec();
        let mut seen: Vec<u32> = ti.to_vec();
        for &v in &ti {
            dist[v as usize] = 0;
        }
        let mut d = 0u32;
        let mut found = None;
        while found.is_none() && d <= 8 {
            if front.iter().any(|v| tj.contains(v)) {
                found = Some(d);
                break;
            }
            let mut next = Vec::new();
            for &v in &front {
                for &u in &adj[v as usize] {
                    if dist[u as usize] == u32::MAX {
                        dist[u as usize] = d + 1;
                        seen.push(u);
                        next.push(u);
                    }
                }
            }
            front = next;
            d += 1;
        }
        for v in seen {
            dist[v as usize] = u32::MAX;
        }
        let bin = match found {
            Some(d) if d <= 4 => d as usize,
            Some(_) => 5,
            None => 6,
        };
        h[bin] += 1;
    }
    h
}

fn one(name: &str, mode: &str, case: &Case) {
    let mut opts = case.opts.clone();
    opts.self_exclusion = if mode == "rest" { SelfExclusion::Rest } else { SelfExclusion::Rings };
    let mut mesh = case.mesh.clone();
    let mut sim = match &case.rest {
        Some(r) => ClothSim::with_rest(&mesh, r, &case.pins, &opts).unwrap(),
        None => ClothSim::new(&mesh, &case.pins, &opts).unwrap(),
    };
    let cols: Vec<&ClothCollider> = case.cols.iter().collect();
    let (c0, c0_ok) = count(&sim, &mut mesh);
    let t = Instant::now();
    for _ in 0..case.frames {
        sim.step_frame(&cols).unwrap();
    }
    let ms_frame = t.elapsed().as_secs_f64() * 1e3 / case.frames as f64;
    let (c1, c1_ok) = count(&sim, &mut mesh);
    let hist = link_hist(&mesh, sim.positions());
    let strain1 = sim.report(&cols).max_strain;
    let t = Instant::now();
    let u1 = sim.untangle(&mesh, &cols, &UntangleOptions::default()).unwrap();
    let ms_u1 = t.elapsed().as_secs_f64() * 1e3;
    let (c2, c2_ok) = count(&sim, &mut mesh);
    let strain2 = sim.report(&cols).max_strain;
    let t = Instant::now();
    for _ in 0..12 {
        sim.step_frame(&cols).unwrap();
    }
    let ms_settle = t.elapsed().as_secs_f64() * 1e3 / 12.0;
    let (c3, c3_ok) = count(&sim, &mut mesh);
    let t = Instant::now();
    let u2 = sim.untangle(&mesh, &cols, &UntangleOptions::default()).unwrap();
    let ms_u2 = t.elapsed().as_secs_f64() * 1e3;
    let (c4, c4_ok) = count(&sim, &mut mesh);
    let strain4 = sim.report(&cols).max_strain;
    let h = fnv_positions(sim.positions());
    println!(
        "CREASE {{\"case\":\"{name}\",\"mode\":\"{mode}\",\"verts\":{},\"frames\":{},\"start\":[{c0},{c0_ok}],\"drape\":[{c1},{c1_ok}],\"links\":{hist:?},\"strain_drape\":{strain1:.4},\"ms_frame\":{ms_frame:.1},\"untangle1\":{{\"after\":[{c2},{c2_ok}],\"rounds\":{},\"moved\":{},\"max_move_mm\":{:.2},\"ms\":{ms_u1:.1}}},\"strain_untangled\":{strain2:.4},\"settle12\":[{c3},{c3_ok}],\"ms_frame_settle\":{ms_settle:.1},\"untangle2\":{{\"after\":[{c4},{c4_ok}],\"rounds\":{},\"moved\":{},\"max_move_mm\":{:.2},\"ms\":{ms_u2:.1}}},\"strain_final\":{strain4:.4},\"hash\":\"{h:016x}\"}}",
        mesh.vertex_slots(),
        case.frames,
        u1.rounds,
        u1.moved,
        u1.max_move * 1e3,
        u2.rounds,
        u2.moved,
        u2.max_move * 1e3,
    );
}

pub fn run(which: &[String]) {
    let all = ["tshirt-form", "tshirt-capsule", "sheet-sphere", "sleeve-floor", "tube-slump"];
    let names: Vec<&str> = if which.is_empty() { all.to_vec() } else { which.iter().map(|s| s.as_str()).collect() };
    for name in names {
        let case = match name {
            "tshirt-form" => tshirt_form(),
            "tshirt-capsule" => tshirt_capsule(),
            "sheet-sphere" => sheet_sphere(),
            "sleeve-floor" => tube(false),
            "tube-slump" => tube(true),
            _ => panic!("unknown case {name}"),
        };
        for mode in ["rings", "rest"] {
            one(name, mode, &case);
        }
    }
}
