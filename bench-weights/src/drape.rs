//! Drape lab (`--drape MODE [skip-coarse] [--out DIR]`, wave 5 S1b/S1c). Modes: `all`
//! (S1b round 1: one change at a time), `wasm` (its timing pair), `r2` /
//! `r2wasm` (round 2: coarse proxies, convergence aids, rest; `skip-coarse`
//! leaves its coarse rows out), `s1c` / `s1cwasm` (the plan together, see
//! `drape/s1c.rs`). The drape rows'
//! poncho and cape, built and calibrated exactly as meshforge-bench builds
//! them (bench-blender/cases.json `cloth_drape_*`, `cloth.rs`
//! `blender_material`), run with one setting changed at a time, from public
//! meshforge only, native and wasm32-wasip1 (the same code, one thread).
//!
//! Per variant: the neck hole's stretch (inner ring perimeter over its rest
//! perimeter) and height (the shoulder slide), edge strain, cloth vertices
//! inside the body, cloth/body crossing pairs (`ops::fit::poke_through`),
//! self-crossing pairs (`crossings_triangles_capped`) with how far each lies
//! from the body, the show-through share (the cloth's area where the CC0
//! base layer under it would show through, or lies closer than the
//! clearance), the rest frame by the max-speed rule (every free vertex
//! under `rest_speed` for three frames) and by the bench's rms rule, and
//! the time. `--out DIR` (native) writes each result as a Y-up GLB (cloth,
//! the body as a grey stand-in, always with its base layer) for
//! `meshforge preview`.
//!
//! The body is an invisible collider. It is drawn only as a grey stand-in
//! wearing the CC0 base layer (`shorts.obj`, `top.obj`).

use meshforge::ops::cloth::{
    crossings_triangles_capped, ClothCollider, ClothOptions, ClothRest, ClothSim, SelfExclusion, UntangleOptions,
    CROSSING_MAX_TESTS,
};
use meshforge::ops::fit::{poke_through, FitTarget, PokeOptions};
use meshforge::{Mesh, Point3};
use std::path::{Path, PathBuf};
use std::time::Instant;

mod s1c;

const T: f32 = 0.005; // the rows' collision distance

fn obj(text: &str) -> (Vec<[f64; 3]>, Vec<u32>, Vec<u32>) {
    let (mut p, mut c, mut o) = (Vec::new(), Vec::new(), vec![0u32]);
    for l in text.lines() {
        let mut it = l.split_whitespace();
        match it.next() {
            Some("v") => {
                let v: Vec<f64> = it.take(3).filter_map(|x| x.parse().ok()).collect();
                p.push([v[0], v[1], v[2]]);
            }
            Some("f") => {
                let n = p.len() as i64;
                for w in it {
                    let i: i64 = w.split('/').next().unwrap().parse().unwrap();
                    c.push((if i < 0 { n + i } else { i - 1 }) as u32);
                }
                o.push(c.len() as u32);
            }
            _ => {}
        }
    }
    (p, c, o)
}

/// A CC0 OBJ turned Z up, (x, y, z) -> (x, -z, y), as `obj_zup`.
fn zup(dir: &Path, name: &str) -> Mesh {
    let (p, c, o) = obj(&std::fs::read_to_string(dir.join(name)).expect("cc0 obj"));
    let pos: Vec<Point3> = p.iter().map(|v| [v[0] as f32, (-v[2]) as f32, v[1] as f32]).collect();
    Mesh::from_flat_polygons(&pos, &c, &o).expect("obj mesh").0
}

fn annulus(rings: u32, s: u32, r0: f64, r1: f64, c: [f64; 3]) -> Mesh {
    annulus_radii(&uniform_radii(rings, r0, r1), s, c)
}

/// `rings + 1` evenly spaced radii from `r0` to `r1`.
fn uniform_radii(rings: u32, r0: f64, r1: f64) -> Vec<f64> {
    (0..=rings).map(|k| r0 + (r1 - r0) * k as f64 / rings as f64).collect()
}

/// An annulus of quads with the given ring radii (inner first) and `s`
/// segments; vertex `k * s + j` is ring `k`, angle `j`.
fn annulus_radii(radii: &[f64], s: u32, c: [f64; 3]) -> Mesh {
    let rings = radii.len() as u32 - 1;
    let mut pos = Vec::new();
    for &r in radii {
        for j in 0..s {
            let ph = 2.0 * std::f64::consts::PI * j as f64 / s as f64;
            pos.push([(c[0] + r * ph.cos()) as f32, (c[1] + r * ph.sin()) as f32, c[2] as f32]);
        }
    }
    let v = |k: u32, j: u32| k * s + (j % s);
    let mut faces = Vec::new();
    for k in 0..rings {
        for j in 0..s {
            faces.push([v(k, j), v(k + 1, j), v(k + 1, j + 1), v(k, j + 1)]);
        }
    }
    Mesh::from_polygons(&pos, &faces).expect("annulus")
}

fn grid(n: u32, size: f64, c: [f64; 3]) -> Mesh {
    let mut pos = Vec::new();
    for j in 0..=n {
        for i in 0..=n {
            pos.push([
                (c[0] - size / 2.0 + size * i as f64 / n as f64) as f32,
                (c[1] - size / 2.0 + size * j as f64 / n as f64) as f32,
                c[2] as f32,
            ]);
        }
    }
    let w = n + 1;
    let mut faces = Vec::new();
    for j in 0..n {
        for i in 0..n {
            let a = j * w + i;
            faces.push([a, a + 1, a + 1 + w, a + w]);
        }
    }
    Mesh::from_polygons(&pos, &faces).expect("grid")
}

fn bx(size: [f64; 3], c: [f64; 3]) -> Mesh {
    let corner = |k: u32| -> Point3 {
        std::array::from_fn(|i| (if k >> i & 1 == 1 { 1.0 } else { -1.0 } * size[i] / 2.0 + c[i]) as f32)
    };
    let pos: Vec<Point3> = (0..8).map(corner).collect();
    let quads = [[0, 4, 6, 2], [1, 3, 7, 5], [0, 1, 5, 4], [2, 6, 7, 3], [0, 2, 3, 1], [4, 5, 7, 6]];
    Mesh::from_polygons(&pos, &quads).expect("box")
}

/// cloth.rs `bend_correction` (meshforge-bench), measured table.
fn bend_correction(h: f64) -> f64 {
    let t = [(0.0027, 10.4), (0.01, 2.73), (0.01143, 2.71)];
    if h <= t[0].0 {
        return t[0].1;
    }
    for w in t.windows(2) {
        let ((h0, f0), (h1, f1)) = (w[0], w[1]);
        if h <= h1 {
            let a = (h / h0).ln() / (h1 / h0).ln();
            return (f0.ln() + a * (f1.ln() - f0.ln())).exp();
        }
    }
    t[2].1
}

/// The drape rows' options (meshforge-bench `options` + `blender_material`
/// at Blender vertex mass 0.3 kg and collision quality `cq`).
fn bench_opts(m: &Mesh, cq: u32) -> ClothOptions {
    let mut o = ClothOptions::default();
    o.gravity = [0.0, 0.0, -9.81];
    o.density = 0.15;
    o.thickness = T;
    o.fps = 24.0;
    o.self_collision = true;
    let (mut sum, mut n) = (0.0f64, 0usize);
    for e in m.edges() {
        let (a, b) = m.edge_vertices(e);
        let (a, b) = (m.position(a), m.position(b));
        sum += (0..3).map(|k| ((b[k] - a[k]) as f64).powi(2)).sum::<f64>().sqrt();
        n += 1;
    }
    let h = sum / n as f64;
    let (rho, g, vm) = (0.15f64, 9.81f64, 0.3f64);
    o.bend = (rho * g * 0.022 * 0.5 * h.powi(3) / vm / bend_correction(h)) as f32;
    o.shear = (rho * 1_610.0 * h / vm * 4.3) as f32;
    o.friction = (if cq >= 5 { 0.0090 } else { 0.0052 } * 5.0) as f32;
    o.damping = (0.239 * 1.0 / vm) as f32;
    o
}

struct Scene {
    cloth: Mesh,
    pins: Vec<u32>,
    cols: Vec<Mesh>,
    body: Option<FitTarget>,
    layer: Option<(Mesh, FitTarget)>,
    /// Poncho: inner ring = vertices 0..ring.
    ring: usize,
}

fn poncho(dir: &Path, rings: u32, segs: u32) -> Scene {
    let body = zup(dir, "body_game.obj");
    let layer = meshforge::ops::join_meshes(&[&zup(dir, "top.obj"), &zup(dir, "shorts.obj")]).expect("join");
    Scene {
        cloth: annulus(rings, segs, 0.12, 0.55, [0.0, -0.055, 0.605]),
        pins: Vec::new(),
        body: FitTarget::new(&body),
        layer: FitTarget::new(&layer).map(|t| (layer, t)),
        cols: vec![body],
        ring: segs as usize,
    }
}

fn cape() -> Scene {
    let cols = vec![
        bx([0.40, 0.24, 0.60], [0.0, 0.0, 1.10]),
        bx([0.20, 0.20, 0.20], [0.0, 0.0, 1.52]),
        bx([0.10, 0.12, 0.55], [-0.28, 0.0, 1.12]),
        bx([0.10, 0.12, 0.55], [0.28, 0.0, 1.12]),
        bx([0.14, 0.16, 0.78], [-0.10, 0.0, 0.39]),
        bx([0.14, 0.16, 0.78], [0.10, 0.0, 0.39]),
    ];
    let all = meshforge::ops::join_meshes(&cols.iter().collect::<Vec<_>>()).expect("join");
    Scene {
        cloth: grid(64, 0.8, [0.0, -0.51, 1.43]),
        pins: (4160..4225).collect(),
        body: FitTarget::new(&all),
        layer: None,
        cols,
        ring: 0,
    }
}

#[derive(Default)]
struct Run {
    pos: Vec<Point3>,
    at96: Vec<Point3>,
    ms: f64,
    frames: usize,
    rest_max: Option<usize>,
    ms_rest_max: Option<f64>,
    rest_rms: Option<usize>,
    last_max: f64,
    /// The frame the solver refused as unstable (the run stops there).
    unstable: Option<usize>,
    /// A derived row (a fine mesh placed from a proxy run, or an untangle
    /// of a run): `frames`, `rest_max`, `ms_rest_max` and `unstable` are the
    /// source run's, `ms` is not frames' time alone, so no `ms_per_frame`
    /// is printed.
    follow: bool,
}

/// Runs up to `frames` frames (stops `stop_extra` frames after the max-speed
/// rest frame when `stop` is set).
fn run(sc: &Scene, o: &ClothOptions, frames: usize, stop: bool) -> Run {
    run_from(sc, o, frames, stop, None)
}

/// [`run`] from a warm start: `warm` positions (by vertex slot), at rest in
/// the flat pattern (`ClothRest::from_positions`), zero velocity.
fn run_from(sc: &Scene, o: &ClothOptions, frames: usize, stop: bool, warm: Option<&[Point3]>) -> Run {
    let t0 = Instant::now();
    let cs: Vec<ClothCollider> = sc.cols.iter().map(|c| ClothCollider::new(c).unwrap()).collect();
    let refs: Vec<&ClothCollider> = cs.iter().collect();
    let mut sim = match warm {
        None => ClothSim::new(&sc.cloth, &sc.pins, o).expect("sim"),
        Some(w) => {
            let rest = ClothRest::from_positions(sc.cloth.positions().to_vec());
            ClothSim::with_rest(&with_pos(&sc.cloth, w), &rest, &sc.pins, o).expect("sim warm")
        }
    };
    let mut pinned = vec![false; sc.cloth.vertex_slots()];
    for &p in &sc.pins {
        pinned[p as usize] = true;
    }
    let mut last = sim.positions().to_vec();
    let mut r = Run::default();
    let (mut run_max, mut run_rms) = (0, 0);
    for f in 1..=frames {
        if let Err(e) = sim.step_frame(&refs) {
            println!("UNSTABLE frame {f}: {e:?}");
            r.unstable = Some(f);
            break;
        }
        let cur = sim.positions();
        let (mut mx, mut s2, mut n) = (0f64, 0f64, 0usize);
        for i in 0..cur.len() {
            if pinned[i] {
                continue;
            }
            let d: f64 = (0..3).map(|k| ((cur[i][k] - last[i][k]) as f64).powi(2)).sum();
            mx = mx.max(d);
            s2 += d;
            n += 1;
        }
        let (vmax, vrms) = (mx.sqrt() * o.fps as f64, (s2 / n.max(1) as f64).sqrt() * o.fps as f64);
        r.last_max = vmax;
        run_max = if vmax < o.rest_speed as f64 { run_max + 1 } else { 0 };
        run_rms = if vrms < o.rest_speed as f64 { run_rms + 1 } else { 0 };
        if run_rms == 3 && r.rest_rms.is_none() {
            r.rest_rms = Some(f - 2);
        }
        if run_max == 3 && r.rest_max.is_none() {
            r.rest_max = Some(f - 2);
            r.ms_rest_max = Some(t0.elapsed().as_secs_f64() * 1000.0);
        }
        last.copy_from_slice(cur);
        if f == 96 {
            r.at96 = cur.to_vec();
        }
        r.frames = f;
        if stop && r.rest_max.is_some() {
            break;
        }
    }
    r.ms = t0.elapsed().as_secs_f64() * 1000.0;
    r.pos = sim.positions().to_vec();
    r
}

/// `m`'s faces over new positions (meshes built here have no dead slots).
fn with_pos(m: &Mesh, pos: &[Point3]) -> Mesh {
    let faces: Vec<Vec<u32>> = m
        .faces()
        .map(|f| m.face_vertices(f).map(|v| v.index() as u32).collect())
        .collect();
    Mesh::from_polygons(pos, &faces).expect("with_pos")
}

fn sub(a: Point3, b: Point3) -> [f64; 3] {
    std::array::from_fn(|k| a[k] as f64 - b[k] as f64)
}
fn len(v: [f64; 3]) -> f64 {
    (v[0] * v[0] + v[1] * v[1] + v[2] * v[2]).sqrt()
}

/// Metrics of `pos` (the cloth's positions) as one JSON object.
fn metrics(sc: &Scene, pos: &[Point3]) -> String {
    let m = &sc.cloth;
    let rest = m.positions();
    // Strain on the input's edges.
    let signed: Vec<f64> = m
        .edges()
        .map(|e| {
            let (a, b) = m.edge_vertices(e);
            let (a, b) = (a.index(), b.index());
            let l0 = len(sub(rest[a], rest[b]));
            len(sub(pos[a], pos[b])) / l0 - 1.0
        })
        .collect();
    let q95 = |mut v: Vec<f64>| -> (f64, f64) {
        v.sort_by(f64::total_cmp);
        (v[(v.len() - 1) * 95 / 100], *v.last().unwrap())
    };
    let (p95, smax) = q95(signed.iter().map(|x| x.abs()).collect());
    // Stretch (longer than rest) and compression (shorter), over all edges.
    let (p95s, maxs) = q95(signed.iter().map(|x| x.max(0.0)).collect());
    let (p95c, maxc) = q95(signed.iter().map(|x| (-x).max(0.0)).collect());
    let mut out = format!(
        "\"p95_strain\":{p95:.4},\"max_strain\":{smax:.4},\"p95_stretch\":{p95s:.4},\"max_stretch\":{maxs:.4},\"p95_compression\":{p95c:.4},\"max_compression\":{maxc:.4}"
    );
    if sc.ring > 0 {
        let r = sc.ring;
        let per = |p: &[Point3]| (0..r).map(|j| len(sub(p[(j + 1) % r], p[j]))).sum::<f64>();
        let z = pos[..r].iter().map(|q| q[2] as f64).sum::<f64>() / r as f64;
        out += &format!(",\"neck_stretch\":{:.4},\"neck_z\":{z:.4}", per(pos) / per(rest) - 1.0);
        // The ring's horizontal radius about its own centre (the neckline's
        // width as seen from above).
        let (cx, cy) = (
            pos[..r].iter().map(|q| q[0] as f64).sum::<f64>() / r as f64,
            pos[..r].iter().map(|q| q[1] as f64).sum::<f64>() / r as f64,
        );
        let rad: Vec<f64> = pos[..r].iter().map(|q| (q[0] as f64 - cx).hypot(q[1] as f64 - cy)).collect();
        out += &format!(
            ",\"neck_radius\":{:.4},\"neck_radius_min\":{:.4},\"neck_radius_max\":{:.4}",
            rad.iter().sum::<f64>() / r as f64,
            rad.iter().cloned().fold(f64::INFINITY, f64::min),
            rad.iter().cloned().fold(0.0, f64::max)
        );
    }
    let cm = with_pos(m, pos);
    if let Some(body) = &sc.body {
        let inside = pos
            .iter()
            .filter(|&&p| body.signed_distance(p).is_some_and(|(s, _)| s < 0.0))
            .count();
        let bx: usize = sc
            .cols
            .iter()
            .filter_map(FitTarget::new)
            .map(|t| poke_through(&cm, &t, &PokeOptions::default()).crossings)
            .sum();
        out += &format!(",\"inside\":{inside},\"body_x\":{bx}");
        // Self-crossings and how far each pair lies from the body.
        let tris = cm.to_triangles();
        let c = crossings_triangles_capped(pos, &tris, CROSSING_MAX_TESTS, 1 << 16);
        let mut near = [0usize; 3];
        for pr in &c.pairs {
            let cen = |t: [u32; 3]| -> Point3 {
                std::array::from_fn(|k| (pos[t[0] as usize][k] + pos[t[1] as usize][k] + pos[t[2] as usize][k]) / 3.0)
            };
            let (a, b) = (cen(tris[pr[0] as usize]), cen(tris[pr[1] as usize]));
            let mid: Point3 = std::array::from_fn(|k| (a[k] + b[k]) / 2.0);
            let d = body.signed_distance(mid).map_or(f32::INFINITY, |(s, _)| s.abs());
            near[if d < 2.0 * T { 0 } else if d < 0.02 { 1 } else { 2 }] += 1;
        }
        out += &format!(
            ",\"self_x\":{},\"self_x_complete\":{},\"self_x_body_dist\":{{\"lt_2t\":{},\"lt_2cm\":{},\"ge_2cm\":{}}}",
            c.count, c.complete, near[0], near[1], near[2]
        );
        // Show-through: the cloth's area whose centroid lies closer to the
        // body than the layer there plus the clearance (where the layer
        // covers the body: its closest point within 1.5 cm of the body point
        // under the cloth), or closer than the clearance where no layer is.
        if let Some((_, lt)) = &sc.layer {
            let (mut a_all, mut a_show) = (0f64, 0f64);
            for t in &tris {
                let (p0, p1, p2) = (pos[t[0] as usize], pos[t[1] as usize], pos[t[2] as usize]);
                let (u, v) = (sub(p1, p0), sub(p2, p0));
                let cr = [u[1] * v[2] - u[2] * v[1], u[2] * v[0] - u[0] * v[2], u[0] * v[1] - u[1] * v[0]];
                let area = 0.5 * len(cr);
                let c: Point3 = std::array::from_fn(|k| (p0[k] + p1[k] + p2[k]) / 3.0);
                let Some((sc_, under)) = body.signed_distance(c) else { continue };
                let mut thr = T;
                if let Some(q) = lt.nearest(under.point) {
                    if len(sub(q.point, under.point)) < 0.015 {
                        if let Some((sq, _)) = body.signed_distance(q.point) {
                            thr = sq.max(0.0) + T;
                        }
                    }
                }
                a_all += area;
                if sc_ < thr {
                    a_show += area;
                }
            }
            out += &format!(",\"show_through\":{:.4}", a_show / a_all);
        }
    }
    out
}

/// Offset of the base layer from the body (its vertices' signed distance).
fn layer_offsets(sc: &Scene) -> String {
    let (Some(b), Some((l, _))) = (&sc.body, &sc.layer) else { return String::new() };
    let mut d: Vec<f32> = l.positions().iter().filter_map(|&p| b.signed_distance(p).map(|x| x.0)).collect();
    d.sort_by(f32::total_cmp);
    // Integer ranks, as s1c's layer_p95 takes its p95 (the same rank).
    let q = |pct: usize| d[(d.len() - 1) * pct / 100] * 1000.0;
    format!(
        "LAYER {{\"verts\":{},\"offset_mm\":{{\"min\":{:.2},\"p05\":{:.2},\"median\":{:.2},\"p95\":{:.2},\"max\":{:.2}}},\"inside_body\":{}}}",
        d.len(),
        q(0),
        q(5),
        q(50),
        q(95),
        q(100),
        d.iter().filter(|&&x| x < 0.0).count()
    )
}

/// `null` or the value (JSON).
fn opt<T: std::fmt::Display>(o: Option<T>) -> String {
    o.map_or_else(|| "null".to_string(), |x| x.to_string())
}

/// Non-finite numbers (an exploded run's metrics) as JSON `null`.
fn finite_json(s: String) -> String {
    s.replace(":-inf", ":null").replace(":inf", ":null").replace(":NaN", ":null")
}

fn print(name: &str, sc: &Scene, r: &Run, extra: &str) {
    let o96 = if r.at96.is_empty() { String::new() } else { format!(",\"at96\":{{{}}}", metrics(sc, &r.at96)) };
    let per_frame = if r.frames == 0 || r.follow { None } else { Some(format!("{:.1}", r.ms / r.frames as f64)) };
    let line = format!(
        "DRAPE {{\"variant\":\"{name}\",\"verts\":{},\"frames\":{},\"ms\":{:.0},\"ms_per_frame\":{},\"rest_max\":{},\"ms_rest_max\":{},\"rest_rms\":{},\"last_max_speed\":{:.4},\"unstable\":{},\"end\":{{{}}}{o96}{extra}}}",
        sc.cloth.vertex_slots(),
        r.frames,
        r.ms,
        opt(per_frame),
        opt(r.rest_max),
        opt(r.ms_rest_max.map(|x| x.round())),
        opt(r.rest_rms),
        r.last_max,
        opt(r.unstable),
        metrics(sc, &r.pos),
    );
    println!("{}", finite_json(line));
}

/// Y-up GLB: cloth (material 1), the body as a grey stand-in (0) with the
/// base layer (2), or the colliders grey (0).
fn write_glb(out: &Path, name: &str, sc: &Scene, pos: &[Point3]) {
    // An unstable run's positions are not a picture (and exceed the importer's range).
    if pos.iter().flatten().any(|x| !x.is_finite() || x.abs() > 1.0e3) {
        println!("SKIP_GLB {name}: positions out of range (unstable run)");
        return;
    }
    use meshforge::attr::{AttrDomain, AttrKind, MATERIAL};
    use meshforge::io::gltf::{export_glb_with, ExportOptions, Material};
    let yup = |m: &Mesh, p: Option<&[Point3]>, k: i32| -> Mesh {
        let src = p.unwrap_or(m.positions());
        let y: Vec<Point3> = src.iter().map(|q| [q[0], q[2], -q[1]]).collect();
        let mut c = with_pos(m, &y);
        if let Some(s) = c.add_attr(AttrDomain::Face, MATERIAL, AttrKind::I32).as_i32_mut() {
            s.fill(k);
        }
        c
    };
    let mut s = meshforge::Scene::from_mesh("cloth", yup(&sc.cloth, Some(pos), 1));
    for (i, c) in sc.cols.iter().enumerate() {
        s.add_object(&format!("stand-in {i}"), yup(c, None, 0), None);
    }
    if let Some((l, _)) = &sc.layer {
        s.add_object("base layer", yup(l, None, 2), None);
    }
    let mat = |n: &str, c: [f32; 3]| Material {
        name: n.into(),
        base_color: [c[0], c[1], c[2], 1.0],
        metallic: 0.0,
        roughness: 0.8,
        ..Default::default()
    };
    let opts = ExportOptions {
        materials: vec![
            mat("stand-in", [0.55, 0.55, 0.57]),
            mat("cloth", [0.62, 0.22, 0.12]),
            mat("base layer", [0.16, 0.22, 0.34]),
        ],
        ..Default::default()
    };
    std::fs::write(out.join(format!("{name}.glb")), export_glb_with(&s, &opts).expect("glb")).expect("write glb");
}

/// Coarse poncho simulated, the fine one placed on it: each fine vertex at
/// its (radius, angle) in the coarse polar grid, bilinear on the deformed
/// coarse quad, then pushed out of the body to the clearance.
fn embed(fine: &Scene, cpos: &[Point3], (cr, cs): (u32, u32)) -> (Vec<Point3>, usize) {
    embed_out(fine, cpos, (cr, cs), &[])
}

/// [`embed`], then also pushed out of each `extra` surface (outward faces)
/// to the clearance.
fn embed_out(fine: &Scene, cpos: &[Point3], (cr, cs): (u32, u32), extra: &[&FitTarget]) -> (Vec<Point3>, usize) {
    let (r0, r1) = (0.12f64, 0.55f64);
    let rest = fine.cloth.positions();
    let mut out = Vec::with_capacity(rest.len());
    let v = |k: u32, j: u32| (k * cs + (j % cs)) as usize;
    for p in rest {
        let (x, y) = (p[0] as f64, p[1] as f64 + 0.055);
        let r = (x * x + y * y).sqrt();
        let mut ph = y.atan2(x);
        if ph < 0.0 {
            ph += 2.0 * std::f64::consts::PI;
        }
        let kf = ((r - r0) / (r1 - r0) * cr as f64).clamp(0.0, cr as f64);
        let jf = ph / (2.0 * std::f64::consts::PI) * cs as f64;
        let (k0, j0) = ((kf.floor() as u32).min(cr - 1), (jf.floor() as u32) % cs);
        let (t, s) = (kf - k0 as f64, jf - jf.floor());
        let q = [cpos[v(k0, j0)], cpos[v(k0 + 1, j0)], cpos[v(k0 + 1, j0 + 1)], cpos[v(k0, j0 + 1)]];
        let w = [(1.0 - t) * (1.0 - s), t * (1.0 - s), t * s, (1.0 - t) * s];
        out.push(std::array::from_fn(|k| (0..4).map(|i| w[i] * q[i][k] as f64).sum::<f64>() as f32));
    }
    let mut pushed = 0;
    for b in fine.body.iter().chain(extra.iter().copied()) {
        for q in out.iter_mut() {
            if let Some((s, sp)) = b.signed_distance(*q) {
                if s < T {
                    *q = std::array::from_fn(|k| q[k] + sp.normal[k] * (T - s));
                    pushed += 1;
                }
            }
        }
    }
    (out, pushed)
}

pub fn run_cli(args: &[String]) {
    let Some(dir) = crate::cc0_root() else {
        println!("SKIP: testdata/cc0 not found");
        return;
    };
    let out: Option<PathBuf> = args.iter().position(|a| a == "--out").and_then(|i| args.get(i + 1)).map(PathBuf::from);
    if let Some(o) = &out {
        std::fs::create_dir_all(o).expect("out dir");
    }
    let only_wasm = args.iter().any(|a| a == "wasm");
    if args.iter().any(|a| a == "s1c" || a == "s1cwasm") {
        let glb = |name: &str, sc: &Scene, p: &[Point3]| {
            if let Some(o) = &out {
                write_glb(o, name, sc, p);
            }
        };
        s1c::run_all(&dir, args.iter().any(|a| a == "s1cwasm"), &glb);
        return;
    }
    if args.iter().any(|a| a == "r2" || a == "r2wasm") {
        let glb = |name: &str, sc: &Scene, p: &[Point3]| {
            if let Some(o) = &out {
                write_glb(o, name, sc, p);
            }
        };
        r2(&dir, args.iter().any(|a| a == "r2wasm"), args.iter().any(|a| a == "skip-coarse"), &glb);
        return;
    }
    let pon = poncho(&dir, 32, 160);
    println!("{}", layer_offsets(&pon));
    let glb = |name: &str, sc: &Scene, p: &[Point3]| {
        if let Some(o) = &out {
            write_glb(o, name, sc, p);
        }
    };
    // The wasm timing pair: the 5.3k poncho as the bench row (cq5, 96
    // frames), and the coarse 1.6k poncho with the fine one embedded.
    let base5 = bench_opts(&pon.cloth, 5);
    let r = run(&pon, &base5, 96, false);
    print("poncho5k_cq5_96f", &pon, &r, "");
    glb("poncho5k_cq5_96f", &pon, &r.pos);
    let coarse = poncho(&dir, 16, 96);
    let co = bench_opts(&coarse.cloth, 5);
    let rc = run(&coarse, &co, 96, false);
    let t = Instant::now();
    let (fine_pos, pushed) = embed(&pon, &rc.pos, (16, 96));
    let ms_embed = t.elapsed().as_secs_f64() * 1000.0;
    print("poncho1k6_cq5_96f", &coarse, &rc, "");
    glb("poncho1k6_cq5_96f", &coarse, &rc.pos);
    let fake = Run { pos: fine_pos.clone(), ms: rc.ms + ms_embed, frames: rc.frames, rest_max: rc.rest_max, ms_rest_max: rc.ms_rest_max, unstable: rc.unstable, follow: true, ..Default::default() };
    print(
        "poncho5k_from_1k6_embed",
        &pon,
        &fake,
        &format!(",\"ms_embed\":{ms_embed:.1},\"pushed_out\":{pushed}"),
    );
    glb("poncho5k_from_1k6_embed", &pon, &fine_pos);
    if only_wasm {
        return;
    }
    // One change at a time from the comparison row (cq5), 240 frames.
    type Tweak = fn(&mut ClothOptions);
    let variants: [(&str, Tweak); 12] = [
        ("p_base_cq5", |_| {}),
        ("p_i_stretch_iter16", |o| o.stretch_iterations = 16),
        ("p_i_stretch_iter32", |o| o.stretch_iterations = 32),
        ("p_i_stretch_x4", |o| o.stretch *= 4.0),
        ("p_ii_friction_0.5", |o| o.friction = 0.5),
        ("p_ii_friction_1.0", |o| o.friction = 1.0),
        ("p_iii_substeps_64", |o| o.substeps = 64),
        ("p_iii_substeps_128", |o| o.substeps = 128),
        ("p_iii_solver_iter_4", |o| o.solver_iterations = 4),
        ("p_clear_thickness_12mm", |o| o.thickness = 0.012),
        ("p_self_rest_exclusion", |o| o.self_exclusion = SelfExclusion::Rest),
        ("p_damping_x4", |o| o.damping *= 4.0),
    ];
    for (name, tw) in variants {
        let mut o = base5.clone();
        tw(&mut o);
        let r = run(&pon, &o, 240, false);
        print(name, &pon, &r, "");
        glb(name, &pon, &r.pos);
        if name == "p_base_cq5" {
            // Untangle the base result: what is left, and how far it moves.
            let cs: Vec<ClothCollider> = pon.cols.iter().map(|c| ClothCollider::new(c).unwrap()).collect();
            let mut x = r.pos.clone();
            let tris = pon.cloth.to_triangles();
            let t = Instant::now();
            let u = meshforge::ops::cloth::untangle(&mut x, &tris, &[], None, &cs, &UntangleOptions::default());
            let ms = t.elapsed().as_secs_f64() * 1000.0;
            match u {
                Ok(u) => {
                    let fake = Run { pos: x.clone(), ms, frames: r.frames, unstable: r.unstable, follow: true, ..Default::default() };
                    print(
                        "p_base_cq5_untangled",
                        &pon,
                        &fake,
                        &format!(
                            ",\"untangle\":{{\"before\":{},\"after\":{},\"moved\":{},\"max_move_mm\":{:.2}}}",
                            u.before,
                            u.after,
                            u.moved,
                            u.max_move * 1000.0
                        ),
                    );
                    glb("p_base_cq5_untangled", &pon, &x);
                }
                Err(e) => println!("UNTANGLE_ERR {e}"),
            }
        }
    }
    // The body plus its base layer as colliders (the layer's faces turned
    // to face away from the body).
    {
        let (l, _) = pon.layer.as_ref().unwrap();
        let b = pon.body.as_ref().unwrap();
        let mut l2 = l.clone();
        // Orientation: the share of layer faces whose normal points away
        // from the body; flip the whole layer when most point inwards.
        let tris = l.to_triangles();
        let p = l.positions();
        let outward = tris
            .iter()
            .filter(|t| {
                let (a, bb, c) = (p[t[0] as usize], p[t[1] as usize], p[t[2] as usize]);
                let (u, v) = (sub(bb, a), sub(c, a));
                let n = [u[1] * v[2] - u[2] * v[1], u[2] * v[0] - u[0] * v[2], u[0] * v[1] - u[1] * v[0]];
                let cen: Point3 = std::array::from_fn(|k| (a[k] + bb[k] + c[k]) / 3.0);
                b.nearest(cen).is_some_and(|s| (0..3).map(|k| n[k] * s.normal[k] as f64).sum::<f64>() > 0.0)
            })
            .count();
        if outward * 2 < tris.len() {
            meshforge::ops::flip_faces(&mut l2, None);
        }
        println!("LAYER_ORIENTATION {{\"outward\":{outward},\"faces\":{},\"flipped\":{}}}", tris.len(), outward * 2 < tris.len());
        let mut sc = poncho(&dir, 32, 160);
        sc.cols.push(l2);
        let r = run(&sc, &base5, 240, false);
        print("p_clear_layer_as_collider", &sc, &r, "");
        glb("p_clear_layer_as_collider", &pon, &r.pos);
    }
    // Rest on the cape (max-speed rule), up to 20 s.
    let cp = cape();
    let cbase = bench_opts(&cp.cloth, 2);
    for (name, d) in [("cape_base_cq2", 1.0f32), ("cape_damping_x2.5", 2.5), ("cape_damping_x5", 5.0)] {
        let mut o = cbase.clone();
        o.damping *= d;
        let r = run(&cp, &o, 480, true);
        print(name, &cp, &r, "");
        glb(name, &cp, &r.pos);
    }
    // Rest on the poncho (max-speed rule), up to 20 s, base and damping x4.
    for (name, d) in [("poncho_rest_base", 1.0f32), ("poncho_rest_damping_x4", 4.0)] {
        let mut o = base5.clone();
        o.damping *= d;
        let r = run(&pon, &o, 480, true);
        print(name, &pon, &r, "");
    }
}

/// The layer (top + shorts) as an outward-facing collider mesh.
fn layer_mesh(sc: &Scene) -> Mesh {
    sc.layer.as_ref().expect("layer").0.clone()
}

/// Wave 5 S1b round 2: the coarse poncho converged (64 and 128 substeps)
/// with the fine one embedded; two convergence aids on the fine poncho
/// (Chebyshev, Wang 2015; a coarse-to-fine warm start, after Müller 2008
/// "Hierarchical Position Based Dynamics"); rest for the converged runs
/// (damping x4, up to 20 s, max-speed rule); and show-through with the base
/// layer as a collider or clearance from its offset. `wasm_only`: the
/// coarse-embed timings only.
fn r2(dir: &Path, wasm_only: bool, skip_coarse: bool, glb: &dyn Fn(&str, &Scene, &[Point3])) {
    let pon = poncho(dir, 32, 160);
    let coarse = poncho(dir, 16, 96);
    let base5 = bench_opts(&pon.cloth, 5);
    let co = bench_opts(&coarse.cloth, 5);
    let lt = pon.layer.as_ref().map(|(_, t)| t).expect("layer");
    // Coarse runs, one change at a time from the coarse base, each with
    // the fine poncho embedded (pushed out of the body; with the layer as
    // collider also out of the layer).
    type Tweak = fn(&mut ClothOptions);
    let coarse_v: Vec<(&str, Tweak, usize, bool, bool)> = vec![
        ("c1k6_sub32_96f", |_| {}, 96, false, false),
        ("c1k6_sub64_96f", |o| o.substeps = 64, 96, false, false),
        ("c1k6_sub128_96f", |o| o.substeps = 128, 96, false, false),
        ("c1k6_iter4_96f", |o| o.solver_iterations = 4, 96, false, false),
        ("c1k6_sub64_damp4_rest", |o| {
            o.substeps = 64;
            o.damping *= 4.0
        }, 480, true, false),
        ("c1k6_sub128_damp4_rest", |o| {
            o.substeps = 128;
            o.damping *= 4.0
        }, 480, true, false),
        ("c1k6_sub64_damp4_layer_rest", |o| {
            o.substeps = 64;
            o.damping *= 4.0
        }, 480, true, true),
        ("c1k6_sub64_damp4_thick12_rest", |o| {
            o.substeps = 64;
            o.damping *= 4.0;
            o.thickness = 0.012
        }, 480, true, false),
    ];
    for (name, tw, frames, stop, layer) in coarse_v {
        if skip_coarse || (wasm_only && stop) {
            continue;
        }
        let mut o = co.clone();
        tw(&mut o);
        let mut sc = poncho(dir, 16, 96);
        let mut fine = poncho(dir, 32, 160);
        if layer {
            sc.cols.push(layer_mesh(&sc));
            fine.cols.push(layer_mesh(&fine));
        }
        let r = run(&sc, &o, frames, stop);
        print(name, &sc, &r, "");
        glb(name, &sc, &r.pos);
        let t = Instant::now();
        let extra: Vec<&FitTarget> = if layer { vec![lt] } else { vec![] };
        let (fp, pushed) = embed_out(&fine, &r.pos, (16, 96), &extra);
        let ms_embed = t.elapsed().as_secs_f64() * 1000.0;
        let fake = Run { pos: fp.clone(), ms: r.ms + ms_embed, frames: r.frames, rest_max: r.rest_max, ms_rest_max: r.ms_rest_max, unstable: r.unstable, follow: true, ..Default::default() };
        let en = format!("{name}_embed5k");
        print(&en, &fine, &fake, &format!(",\"ms_embed\":{ms_embed:.1},\"pushed_out\":{pushed}"));
        glb(&en, &fine, &fp);
    }
    if wasm_only {
        return;
    }
    // Fine poncho, 240 frames: Chebyshev (Wang 2015) at the same iteration
    // counts as plain iterations.
    let fine_v: Vec<(&str, Tweak)> = vec![
        ("p_iter3", |o| o.solver_iterations = 3),
        ("p_iter4_cheb0.5", |o| {
            o.solver_iterations = 4;
            o.chebyshev_rho = 0.5
        }),
        ("p_iter4_cheb0.7", |o| {
            o.solver_iterations = 4;
            o.chebyshev_rho = 0.7
        }),
        ("p_iter3_cheb0.9", |o| {
            o.solver_iterations = 3;
            o.chebyshev_rho = 0.9
        }),
        ("p_iter4_cheb0.9", |o| {
            o.solver_iterations = 4;
            o.chebyshev_rho = 0.9
        }),
        ("p_iter4_cheb0.97", |o| {
            o.solver_iterations = 4;
            o.chebyshev_rho = 0.97
        }),
    ];
    for (name, tw) in fine_v {
        let mut o = base5.clone();
        tw(&mut o);
        let r = run(&pon, &o, 240, false);
        print(name, &pon, &r, "");
        glb(name, &pon, &r.pos);
    }
    // Coarse-to-fine warm start: the coarse poncho at 64 substeps for 96
    // frames, embedded, then the fine poncho from there at its rest (flat)
    // with the base settings for 240 frames (state at 96 reported too).
    {
        let mut o = co.clone();
        o.substeps = 64;
        let rc = run(&coarse, &o, 96, false);
        let (fp, _) = embed(&pon, &rc.pos, (16, 96));
        for (name, sub) in [("p_warm_from_c1k6_sub64_base", 32u32), ("p_warm_from_c1k6_sub64_sub64", 64)] {
            let mut of = base5.clone();
            of.substeps = sub;
            let r = run_from(&pon, &of, 240, false, Some(&fp));
            print(name, &pon, &r, &format!(",\"ms_coarse\":{:.0}", rc.ms));
            glb(name, &pon, &r.pos);
        }
    }
    // Rest for the converged fine runs: damping x4, up to 20 s, stop at
    // rest by the max-speed rule.
    let rest_v: Vec<(&str, Tweak)> = vec![
        ("p_sub128_damp4_rest", |o| {
            o.substeps = 128;
            o.damping *= 4.0
        }),
        ("p_iter4_damp4_rest", |o| {
            o.solver_iterations = 4;
            o.damping *= 4.0
        }),
        ("p_iter4_cheb0.9_damp4_rest", |o| {
            o.solver_iterations = 4;
            o.chebyshev_rho = 0.9;
            o.damping *= 4.0
        }),
        ("p_iter4_damp4_thick12_rest", |o| {
            o.solver_iterations = 4;
            o.damping *= 4.0;
            o.thickness = 0.012
        }),
    ];
    for (name, tw) in rest_v {
        let mut o = base5.clone();
        tw(&mut o);
        let r = run(&pon, &o, 480, true);
        print(name, &pon, &r, "");
        glb(name, &pon, &r.pos);
    }
    // Converged + the layer as a collider.
    {
        let mut sc = poncho(dir, 32, 160);
        sc.cols.push(layer_mesh(&sc));
        let mut o = base5.clone();
        o.solver_iterations = 4;
        o.damping *= 4.0;
        let r = run(&sc, &o, 480, true);
        print("p_iter4_damp4_layer_rest", &sc, &r, "");
        glb("p_iter4_damp4_layer_rest", &pon, &r.pos);
    }
}
