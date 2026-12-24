//! Wave 5 S1c (`--drape s1c|s1cwasm`): the drape plan together on the
//! poncho and the cape: a coarse proxy simulated and the display mesh
//! following it (bilinear in the proxy's pattern cells), self-collision
//! with [`SelfExclusion::Rest`], damping x4 for rest, and the clearance
//! from the base layer's p95 offset from the body (else from the body's
//! size). Also: where the followed mesh's self-crossings lie (in the same
//! or a neighbouring proxy cell, or elsewhere), two neckline tries (a proxy
//! finer near the neck ring; the ring held to its rest length like a hem),
//! and preview costs for S3. `s1cwasm`: the rows timed in wasm only.

use super::*;

/// The plan's options on top of a row's calibration.
fn plan(base: &ClothOptions, clearance: f32) -> ClothOptions {
    let mut o = base.clone();
    o.substeps = 64;
    o.damping *= 4.0;
    o.self_exclusion = SelfExclusion::Rest;
    o.thickness = clearance;
    o
}

/// The base layer's p95 offset from the body (m).
fn layer_p95(sc: &Scene) -> Option<f32> {
    let (b, (l, _)) = (sc.body.as_ref()?, sc.layer.as_ref()?);
    let mut d: Vec<f32> = l.positions().iter().filter_map(|&p| b.signed_distance(p).map(|x| x.0)).collect();
    d.sort_by(f32::total_cmp);
    Some(d[(d.len() - 1) * 95 / 100])
}

/// Clearance from the body's size where no layer is: 0.3 % of its height,
/// at least the rows' 5 mm.
fn body_clearance(sc: &Scene) -> f32 {
    let (mut lo, mut hi) = (f32::INFINITY, f32::NEG_INFINITY);
    for c in &sc.cols {
        for p in c.positions() {
            lo = lo.min(p[2]);
            hi = hi.max(p[2]);
        }
    }
    (0.003 * (hi - lo)).max(T)
}

fn poncho_radii(dir: &Path, radii: &[f64], segs: u32) -> Scene {
    let mut sc = poncho(dir, 1, segs);
    sc.cloth = annulus_radii(radii, segs, [0.0, -0.055, 0.605]);
    sc
}

/// A rest point's polar cell in an annulus pattern: ring interval `k`,
/// segment `j` and the fractions within.
fn polar_cell(p: Point3, radii: &[f64], cs: u32) -> (u32, u32, f64, f64) {
    let (x, y) = (p[0] as f64, p[1] as f64 + 0.055);
    let r = x.hypot(y);
    let mut ph = y.atan2(x);
    if ph < 0.0 {
        ph += 2.0 * std::f64::consts::PI;
    }
    let n = radii.len() - 1;
    let k = (0..n).find(|&k| r <= radii[k + 1]).unwrap_or(n - 1);
    let t = ((r - radii[k]) / (radii[k + 1] - radii[k])).clamp(0.0, 1.0);
    let jf = ph / (2.0 * std::f64::consts::PI) * cs as f64;
    ((k as u32), (jf.floor() as u32) % cs, t, jf - jf.floor())
}

/// Pushes points out of the body to the clearance; returns how many moved.
fn push_out(body: Option<&FitTarget>, pts: &mut [Point3], clear: f32) -> usize {
    let mut pushed = 0;
    if let Some(b) = body {
        for q in pts.iter_mut() {
            if let Some((s, sp)) = b.signed_distance(*q) {
                if s < clear {
                    *q = std::array::from_fn(|k| q[k] + sp.normal[k] * (clear - s));
                    pushed += 1;
                }
            }
        }
    }
    pushed
}

/// The fine annulus placed on the deformed coarse one (bilinear in the
/// coarse quad holding each fine rest point), then out of the body.
fn follow_annulus(fine: &Scene, cpos: &[Point3], radii: &[f64], cs: u32, clear: f32) -> (Vec<Point3>, usize) {
    let v = |k: u32, j: u32| (k * cs + (j % cs)) as usize;
    let mut out: Vec<Point3> = fine
        .cloth
        .positions()
        .iter()
        .map(|&p| {
            let (k, j, t, s) = polar_cell(p, radii, cs);
            let q = [cpos[v(k, j)], cpos[v(k + 1, j)], cpos[v(k + 1, j + 1)], cpos[v(k, j + 1)]];
            let w = [(1.0 - t) * (1.0 - s), t * (1.0 - s), t * s, (1.0 - t) * s];
            std::array::from_fn(|c| (0..4).map(|i| w[i] * q[i][c] as f64).sum::<f64>() as f32)
        })
        .collect();
    let pushed = push_out(fine.body.as_ref(), &mut out, clear);
    (out, pushed)
}

/// Grid cell of a rest point in an `n` x `n` grid of `size` around `c`.
fn grid_cell(p: Point3, n: u32, size: f64, c: [f64; 3]) -> (u32, u32, f64, f64) {
    let u = ((p[0] as f64 - (c[0] - size / 2.0)) / size * n as f64).clamp(0.0, n as f64);
    let v = ((p[1] as f64 - (c[1] - size / 2.0)) / size * n as f64).clamp(0.0, n as f64);
    let (i, j) = ((u.floor() as u32).min(n - 1), (v.floor() as u32).min(n - 1));
    (i, j, u - i as f64, v - j as f64)
}

fn follow_grid(fine: &Scene, cpos: &[Point3], n: u32, size: f64, c: [f64; 3], clear: f32) -> (Vec<Point3>, usize) {
    let w = n + 1;
    let at = |i: u32, j: u32| cpos[(j * w + i) as usize];
    let mut out: Vec<Point3> = fine
        .cloth
        .positions()
        .iter()
        .map(|&p| {
            let (i, j, s, t) = grid_cell(p, n, size, c);
            let q = [at(i, j), at(i + 1, j), at(i + 1, j + 1), at(i, j + 1)];
            let wt = [(1.0 - s) * (1.0 - t), s * (1.0 - t), s * t, (1.0 - s) * t];
            std::array::from_fn(|k| (0..4).map(|m| wt[m] * q[m][k] as f64).sum::<f64>() as f32)
        })
        .collect();
    let pushed = push_out(fine.body.as_ref(), &mut out, clear);
    (out, pushed)
}

/// Where the self-crossing pairs of `pos` lie in the proxy's cells (each
/// triangle by its rest centroid's cell): the same cell, a neighbouring one
/// (8-neighbourhood; `cyclic`: the second index wraps), or farther apart.
fn cell_split(m: &Mesh, pos: &[Point3], cell: &dyn Fn(Point3) -> (u32, u32), cyclic: Option<u32>) -> String {
    let tris = m.to_triangles();
    let rest = m.positions();
    let c = crossings_triangles_capped(pos, &tris, CROSSING_MAX_TESTS, 1 << 16);
    let cen = |t: [u32; 3]| -> Point3 {
        std::array::from_fn(|k| (rest[t[0] as usize][k] + rest[t[1] as usize][k] + rest[t[2] as usize][k]) / 3.0)
    };
    let (mut same, mut near, mut far) = (0, 0, 0);
    for pr in &c.pairs {
        let (a, b) = (cell(cen(tris[pr[0] as usize])), cell(cen(tris[pr[1] as usize])));
        let dk = a.0.abs_diff(b.0);
        let mut dj = a.1.abs_diff(b.1);
        if let Some(n) = cyclic {
            dj = dj.min(n - dj);
        }
        if dk == 0 && dj == 0 {
            same += 1;
        } else if dk <= 1 && dj <= 1 {
            near += 1;
        } else {
            far += 1;
        }
    }
    format!(",\"cross_cells\":{{\"pairs\":{},\"same_cell\":{same},\"neighbour_cell\":{near},\"farther\":{far}}}", c.count)
}

/// The cape's cloth with `n` x `n` cells, front row pinned.
fn cape_n(n: u32) -> Scene {
    let mut sc = cape();
    sc.cloth = grid(n, 0.8, [0.0, -0.51, 1.43]);
    sc.pins = (n * (n + 1)..(n + 1) * (n + 1)).collect();
    sc
}

pub(super) fn run_all(dir: &Path, wasm_only: bool, glb: &dyn Fn(&str, &Scene, &[Point3])) {
    let fine = poncho(dir, 32, 160);
    let clear = layer_p95(&fine).expect("layer");
    println!("CLEARANCE {{\"poncho_layer_p95_mm\":{:.2}}}", clear * 1000.0);
    let fopts = plan(&bench_opts(&fine.cloth, 5), clear);
    let ur = uniform_radii(16, 0.12, 0.55);

    // Poncho: coarse 1.6k proxy with the plan, to rest (max 20 s), and the
    // 5.3k following it.
    let follow = |tag: &str, coarse: &Scene, radii: &[f64], cs: u32, o: &ClothOptions| {
        let r = run(coarse, o, 480, true);
        print(tag, coarse, &r, "");
        glb(tag, coarse, &r.pos);
        let t = Instant::now();
        let (fp, pushed) = follow_annulus(&fine, &r.pos, radii, cs, clear);
        let ms = t.elapsed().as_secs_f64() * 1000.0;
        let split = cell_split(&fine.cloth, &fp, &|p| {
            let (k, j, _, _) = polar_cell(p, radii, cs);
            (k, j)
        }, Some(cs));
        let coarse_split = cell_split(&coarse.cloth, &r.pos, &|p| {
            let (k, j, _, _) = polar_cell(p, radii, cs);
            (k, j)
        }, Some(cs));
        let name = format!("{tag}_follow5k");
        let fake = Run { pos: fp.clone(), ms: r.ms + ms, frames: r.frames, rest_max: r.rest_max, ms_rest_max: r.ms_rest_max, unstable: r.unstable, follow: true, ..Default::default() };
        print(
            &name,
            &fine,
            &fake,
            &format!(",\"ms_follow\":{ms:.1},\"pushed_out\":{pushed}{split},\"proxy\":{{{}}}", coarse_split.trim_start_matches(',')),
        );
        glb(&name, &fine, &fp);
        fp
    };
    let coarse = poncho(dir, 16, 96);
    let co = plan(&bench_opts(&coarse.cloth, 5), clear);
    let fp = follow("s1c_poncho_proxy1k6", &coarse, &ur, 96, &co);

    // Cape: coarse 32 x 32 (1.1k) proxy, clearance from the body's size.
    let cfine = cape();
    let cclear = body_clearance(&cfine);
    println!("CLEARANCE {{\"cape_body_mm\":{:.2}}}", cclear * 1000.0);
    let cc = cape_n(32);
    let cco = plan(&bench_opts(&cc.cloth, 2), cclear);
    let rc = run(&cc, &cco, 480, true);
    print("s1c_cape_proxy1k1", &cc, &rc, "");
    glb("s1c_cape_proxy1k1", &cc, &rc.pos);
    {
        let t = Instant::now();
        let (cp, pushed) = follow_grid(&cfine, &rc.pos, 32, 0.8, [0.0, -0.51, 1.43], cclear);
        let ms = t.elapsed().as_secs_f64() * 1000.0;
        let split = cell_split(&cfine.cloth, &cp, &|p| {
            let (i, j, _, _) = grid_cell(p, 32, 0.8, [0.0, -0.51, 1.43]);
            (i, j)
        }, None);
        let fake = Run { pos: cp.clone(), ms: rc.ms + ms, frames: rc.frames, rest_max: rc.rest_max, ms_rest_max: rc.ms_rest_max, unstable: rc.unstable, follow: true, ..Default::default() };
        print("s1c_cape_proxy1k1_follow4k", &cfine, &fake, &format!(",\"ms_follow\":{ms:.1},\"pushed_out\":{pushed}{split}"));
        glb("s1c_cape_proxy1k1_follow4k", &cfine, &cp);
    }

    // S3 preview costs: smaller proxies and fewer substeps, to rest.
    for (tag, rings, segs, sub) in [
        ("s1c_pre_poncho0k8_sub64", 12u32, 64u32, 64u32),
        ("s1c_pre_poncho0k8_sub32", 12, 64, 32),
        ("s1c_pre_poncho1k6_sub32", 16, 96, 32),
    ] {
        let c = poncho(dir, rings, segs);
        let mut o = plan(&bench_opts(&c.cloth, 5), clear);
        o.substeps = sub;
        let r = run(&c, &o, 480, true);
        print(tag, &c, &r, "");
        glb(tag, &c, &r.pos);
    }
    if wasm_only {
        return;
    }

    // The key question: do the followed mesh's self-crossings come from
    // following folded proxy cells? (1) the same plan on the 5.3k itself;
    // (2) the followed 5.3k relaxed 12 frames with its own self-collision.
    let r = run(&fine, &fopts, 480, true);
    let split = cell_split(&fine.cloth, &r.pos, &|p| {
        let (k, j, _, _) = polar_cell(p, &ur, 96);
        (k, j)
    }, Some(96));
    print("s1c_poncho_fine5k_plan", &fine, &r, &split);
    glb("s1c_poncho_fine5k_plan", &fine, &r.pos);
    let rr = run_from(&fine, &fopts, 12, false, Some(&fp));
    let split = cell_split(&fine.cloth, &rr.pos, &|p| {
        let (k, j, _, _) = polar_cell(p, &ur, 96);
        (k, j)
    }, Some(96));
    print("s1c_poncho_follow5k_relax12", &fine, &rr, &split);
    glb("s1c_poncho_follow5k_relax12", &fine, &rr.pos);
    let rcf = run(&cfine, &plan(&bench_opts(&cfine.cloth, 2), cclear), 480, true);
    print("s1c_cape_fine4k_plan", &cfine, &rcf, "");
    glb("s1c_cape_fine4k_plan", &cfine, &rcf.pos);

    // Neckline (a): a proxy finer near the neck ring: 12 ring intervals
    // growing by 1.25x from about 8 mm, 128 segments (1.7k vertices).
    let q = 1.25f64;
    let h0 = 0.43 * (q - 1.0) / (q.powi(12) - 1.0);
    let mut gr = vec![0.12f64];
    for k in 0..12 {
        gr.push(gr[k] + h0 * q.powi(k as i32));
    }
    let ga = poncho_radii(dir, &gr, 128);
    let gao = plan(&bench_opts(&ga.cloth, 5), clear);
    follow("s1c_neck_a_graded1k7", &ga, &gr, 128, &gao);

    // Neckline (b): the neck ring held near its rest length, like a hem
    // (ring vertices' stretch scale 100, so the ring edges are 100x and the
    // first radial edges 50x stiffer), on the plan's 1.6k proxy.
    let mut hb = co.clone();
    hb.stretch_scale = vec![1.0; coarse.cloth.vertex_slots()];
    for v in 0..96 {
        hb.stretch_scale[v] = 100.0;
    }
    follow("s1c_neck_b_hem1k6", &coarse, &ur, 96, &hb);
}
