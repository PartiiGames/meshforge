//! A cloth at rest apart from its start shape (`ClothSim::with_rest`),
//! measured on two garments sewn from flat panels:
//!
//! - `crown`: a soft 6-panel crown (`support/crown.rs`), settled on a head
//!   form with its band held, then taken off the head and set on a table:
//!   crown height on and off the head, head gap and contact, strain against
//!   the pattern. Rest from the start shape (as before) against the flat
//!   pattern (`ClothRest::from_panels`).
//! - `tshirt`: the T-shirt pattern sewn, placed on the dress form (as
//!   placed, or inflated by `--inflate` as a rough placement), pinned at the
//!   shoulders and settled: sizes along the cloth (material lines fixed in
//!   the pattern), strain against the pattern and crossings, for today's
//!   path (rest = start), the pattern rest (`pattern`: flat bend, bending
//!   model by the target) and the pattern rest with the bending model by
//!   the start (`pattern_start`, `BendModel::Start`). On the dress form
//!   with arms (the `garment` command's default); `--arms 0`: the armless
//!   form.
//!
//! Prints one JSON object per run. `--out DIR` also writes each run's
//! frames (`<name>.bin`, f32 LE, frames x vertices x 3) and the faces.
//!
//!   cargo run --release --example cloth_rest -- crown [--frames N] [--seam-scale K] [--out DIR]
//!   cargo run --release --example cloth_rest -- tshirt [--inflate 0.04] [--arms 0|1] [--frames N] [--out DIR]

#[path = "support/crown.rs"]
mod crown;

use meshforge::ops::cloth::{crossings_triangles, fabric_preset, BendModel, ClothCollider, ClothOptions, ClothRest, ClothSim, RestPanels};
use meshforge::ops::garment::{dress_form, dress_form_with_arms, tshirt, Sewn, TshirtParams};
use meshforge::{Mesh, Point3};
use std::time::Instant;

fn arg(args: &[String], k: &str) -> Option<String> {
    args.iter().position(|a| a == k).and_then(|i| args.get(i + 1).cloned())
}

fn len3(a: Point3, b: Point3) -> f32 {
    ((a[0] - b[0]).powi(2) + (a[1] - b[1]).powi(2) + (a[2] - b[2]).powi(2)).sqrt()
}

/// |3D length / pattern length - 1| over every edge (each edge's length in
/// its panel; a seam edge at the mean of its two sides): (p95, max).
fn pattern_strain(s: &Sewn, x: &[Point3]) -> (f32, f32) {
    let mut sides: std::collections::HashMap<(u32, u32), (f64, u32)> = Default::default();
    for (p, (pts, tris)) in s.panel_points.iter().zip(&s.panel_triangles).enumerate() {
        let pv = &s.panel_vertex[p];
        let mut seen = std::collections::HashSet::new();
        for t in tris {
            for k in 0..3 {
                let (a, b) = (t[k] as usize, t[(k + 1) % 3] as usize);
                let (va, vb) = (pv[a], pv[b]);
                let key = (va.min(vb), va.max(vb));
                // Once per edge of the panel: a panel sewn to itself has
                // both sides of its seam here (two panel edges, one key).
                if seen.insert((a.min(b), a.max(b))) {
                    let l = ((pts[b][0] - pts[a][0]).powi(2) + (pts[b][1] - pts[a][1]).powi(2)).sqrt();
                    let e = sides.entry(key).or_insert((0.0, 0));
                    e.0 += l;
                    e.1 += 1;
                }
            }
        }
    }
    let mut st: Vec<f32> = sides
        .iter()
        .map(|(&(a, b), &(l, n))| (len3(x[a as usize], x[b as usize]) / (l / n as f64) as f32 - 1.0).abs())
        .collect();
    st.sort_by(f32::total_cmp);
    (st[(st.len() as f32 * 0.95) as usize].max(0.0), st[st.len() - 1])
}

fn report_json(r: &meshforge::ops::cloth::ClothReport) -> String {
    format!(
        "{{\"frames\":{},\"rest_frame\":{},\"p95_strain\":{:.5},\"max_strain\":{:.5},\"penetrations\":{}}}",
        r.frames,
        r.rest_frame.map_or("null".into(), |f| f.to_string()),
        r.p95_strain,
        r.max_strain,
        r.penetrations
    )
}

struct Out {
    dir: Option<String>,
}

impl Out {
    fn frames(&self, name: &str, fr: &[Vec<Point3>]) {
        if let Some(d) = &self.dir {
            let mut b = Vec::with_capacity(fr.len() * fr[0].len() * 12);
            for f in fr {
                for p in f {
                    for c in p {
                        b.extend_from_slice(&c.to_le_bytes());
                    }
                }
            }
            std::fs::write(format!("{d}/{name}.bin"), b).unwrap();
        }
    }
    fn mesh(&self, name: &str, tris: &[[u32; 3]], pos: &[Point3]) {
        if let Some(d) = &self.dir {
            let f: Vec<String> = tris.iter().map(|t| format!("[{},{},{}]", t[0], t[1], t[2])).collect();
            let p: Vec<String> = pos.iter().map(|q| format!("[{},{},{}]", q[0], q[1], q[2])).collect();
            std::fs::write(format!("{d}/{name}.json"), format!("{{\"faces\":[{}],\"positions\":[{}]}}", f.join(","), p.join(","))).unwrap();
        }
    }
}

/// Runs `frames` frames against `cols`, keeping every `keep`-th frame.
fn run(sim: &mut ClothSim, cols: &[&ClothCollider], frames: u32, keep: u32) -> (Vec<Vec<Point3>>, f64) {
    let mut fr = vec![sim.positions().to_vec()];
    let t = Instant::now();
    for f in 1..=frames {
        sim.step_frame(cols).unwrap();
        if f % keep == 0 || f == frames {
            fr.push(sim.positions().to_vec());
        }
    }
    (fr, t.elapsed().as_secs_f64() * 1000.0 / frames as f64)
}

fn crown_cmd(args: &[String], out: &Out) {
    let frames: u32 = arg(args, "--frames").map_or(240, |v| v.parse().unwrap());
    let seam_scale: f32 = arg(args, "--seam-scale").map_or(1.0, |v| v.parse().unwrap());
    let height: f64 = arg(args, "--height").map_or(0.095, |v| v.parse().unwrap());
    let spacing: f64 = arg(args, "--spacing").map_or(0.006, |v| v.parse().unwrap());
    let tilt_deg: f32 = arg(args, "--tilt").map_or(4.0, |v| v.parse().unwrap());
    let c = crown::crown(0.58, height, 6, spacing);
    let n = c.mesh.vertex_slots();
    let head_top = 0.95 * c.radius as f32;
    let head = crown::head(&c, head_top);
    let head_col = ClothCollider::new(&head).unwrap();
    // The table: a slab whose top is the band's height.
    let mut slab = Mesh::cube(1.0);
    for q in slab.positions_mut() {
        *q = [q[0] * 1.0, q[1] * 0.1 - 0.05, q[2] * 1.0];
    }
    let table = ClothCollider::new(&slab).unwrap();
    let mut opts = fabric_preset("twill").unwrap().options();
    opts.substeps = 32;
    opts.stretch_iterations = 8;
    opts.thickness = 0.002;
    if let Some(v) = arg(args, "--stretch") {
        opts.stretch = v.parse().unwrap();
    }
    if let Some(v) = arg(args, "--bend") {
        opts.bend = v.parse().unwrap();
    }
    if let Some(v) = arg(args, "--iters") {
        opts.stretch_iterations = v.parse().unwrap();
    }
    if seam_scale != 1.0 {
        // Seam allowances (two folded layers each side, topstitched):
        // stiffer along the seams.
        opts.bend_scale = vec![1.0; n];
        for &v in &c.seam {
            opts.bend_scale[v as usize] = seam_scale;
        }
    }
    let (p95_0, max_0) = pattern_strain(&c.sewn, c.mesh.positions());
    out.mesh("crown_faces", &c.sewn.triangles, c.mesh.positions());
    out.mesh("crown_head", &head.to_triangles(), head.positions());
    println!(
        "{{\"crown\":{{\"vertices\":{n},\"triangles\":{},\"radius\":{:.4},\"drafted_height\":{height},\"placed_height\":{:.4},\"placed_pattern_strain_p95\":{p95_0:.4},\"placed_pattern_strain_max\":{max_0:.4},\"head_top\":{head_top:.4},\"seam_scale\":{seam_scale},\"stretch\":{},\"bend\":{}}}}}",
        c.sewn.triangles.len(),
        c.radius,
        crown::crown_height(&c, c.mesh.positions()),
        opts.stretch,
        opts.bend
    );
    let gap = |x: &[Point3]| -> (f32, f32, f32) {
        // Distance outside the head ellipsoid (approx.: radial in its
        // scaled frame) of the vertices above the band.
        let rr = c.radius as f32 - 0.003;
        let mut g: Vec<f32> = Vec::new();
        for (v, p) in x.iter().enumerate() {
            if c.band.binary_search(&(v as u32)).is_ok() || p[1] < 0.01 {
                continue;
            }
            let q = [p[0] / rr, p[1] / head_top, p[2] / rr];
            let r = (q[0] * q[0] + q[1] * q[1] + q[2] * q[2]).sqrt();
            let surf = [p[0] / r, p[1] / r, p[2] / r];
            g.push(len3(*p, surf) * if r >= 1.0 { 1.0 } else { -1.0 });
        }
        let mean = g.iter().sum::<f32>() / g.len() as f32;
        let max = g.iter().cloned().fold(f32::MIN, f32::max);
        let contact = g.iter().filter(|&&d| d < 0.006).count() as f32 / g.len() as f32;
        (mean, max, contact)
    };
    for rest_kind in ["start", "pattern"] {
        let rest = (rest_kind == "pattern").then(|| ClothRest::from_panels(RestPanels::from_sewn(&c.sewn)));
        let mk = |m: &Mesh, pins: &[u32]| match &rest {
            Some(r) => ClothSim::with_rest(m, r, pins, &opts).unwrap(),
            None => ClothSim::new(m, pins, &opts).unwrap(),
        };
        // On the head: band held on its ring.
        let mut sim = mk(&c.mesh, &c.band);
        let (fr_on, ms_on) = run(&mut sim, &[&head_col], 120, 4);
        let on = sim.positions().to_vec();
        let rep_on = sim.report(&[&head_col]);
        let h_on = crown::crown_height(&c, &on);
        let (gm, gx, contact) = gap(&on);
        let (sp95, smax) = pattern_strain(&c.sewn, &on);
        out.frames(&format!("crown_{rest_kind}_on"), &fr_on);
        // Off the head: on the table, nothing held.
        // Set down a little tilted (`--tilt` degrees about X, default 4) so
        // it is not balanced on a perfect symmetry, lowest point on the table.
        let tilt = tilt_deg.to_radians();
        let (ct, st) = (tilt.cos(), tilt.sin());
        let mut put: Vec<Point3> = on.iter().map(|p| [p[0], ct * p[1] - st * p[2], st * p[1] + ct * p[2]]).collect();
        let low = put.iter().map(|p| p[1]).fold(f32::MAX, f32::min);
        for p in &mut put {
            p[1] += opts.thickness + 0.001 - low;
        }
        let mut m = c.mesh.clone();
        m.positions_mut().copy_from_slice(&put);
        let mut sim = mk(&m, &[]);
        let (fr_off, ms_off) = run(&mut sim, &[&table], frames, 4);
        let off = sim.positions().to_vec();
        let rep_off = sim.report(&[&table]);
        let h_off = crown::crown_height(&c, &off);
        let top_off = crown::top_height(&c, &off);
        let (op95, omax) = pattern_strain(&c.sewn, &off);
        out.frames(&format!("crown_{rest_kind}_off"), &fr_off);
        println!(
            "{{\"rest\":\"{rest_kind}\",\"on_head\":{{\"crown\":{h_on:.4},\"gap_mean_mm\":{:.2},\"gap_max_mm\":{:.2},\"contact\":{contact:.3},\"pattern_p95\":{sp95:.4},\"pattern_max\":{smax:.4},\"ms_per_frame\":{ms_on:.2},\"report\":{}}},\"off_head\":{{\"crown\":{h_off:.4},\"top\":{top_off:.4},\"loss\":{:.4},\"pattern_p95\":{op95:.4},\"pattern_max\":{omax:.4},\"ms_per_frame\":{ms_off:.2},\"report\":{}}}}}",
            gm * 1000.0,
            gx * 1000.0,
            report_json(&rep_on),
            1.0 - h_off / h_on,
            report_json(&rep_off)
        );
    }
}

/// Points along the pattern segment `a`-`b` of panel `p` that lie in the
/// panel, as (triangle, barycentric) in the panel's own triangles.
fn material_line(s: &Sewn, p: usize, a: [f64; 2], b: [f64; 2], samples: usize) -> Vec<(usize, [f64; 3])> {
    let pts = &s.panel_points[p];
    let mut out = Vec::new();
    for i in 0..=samples {
        let t = i as f64 / samples as f64;
        let q = [a[0] + (b[0] - a[0]) * t, a[1] + (b[1] - a[1]) * t];
        for (k, tri) in s.panel_triangles[p].iter().enumerate() {
            let [p0, p1, p2] = tri.map(|v| pts[v as usize]);
            let d = (p1[1] - p2[1]) * (p0[0] - p2[0]) + (p2[0] - p1[0]) * (p0[1] - p2[1]);
            let l0 = ((p1[1] - p2[1]) * (q[0] - p2[0]) + (p2[0] - p1[0]) * (q[1] - p2[1])) / d;
            let l1 = ((p2[1] - p0[1]) * (q[0] - p2[0]) + (p0[0] - p2[0]) * (q[1] - p2[1])) / d;
            let l2 = 1.0 - l0 - l1;
            if l0 >= -1e-9 && l1 >= -1e-9 && l2 >= -1e-9 {
                out.push((k, [l0, l1, l2]));
                break;
            }
        }
    }
    out
}

/// Pattern and 3D lengths of a material line.
fn line_lengths(s: &Sewn, p: usize, line: &[(usize, [f64; 3])], x: &[Point3]) -> (f64, f64) {
    let pts = &s.panel_points[p];
    let at2 = |(k, l): &(usize, [f64; 3])| {
        let t = s.panel_triangles[p][*k];
        let mut q = [0.0; 2];
        for m in 0..3 {
            for c in 0..2 {
                q[c] += l[m] * pts[t[m] as usize][c];
            }
        }
        q
    };
    let at3 = |(k, l): &(usize, [f64; 3])| {
        let t = s.panel_triangles[p][*k];
        let mut q = [0.0f64; 3];
        for m in 0..3 {
            let v = s.panel_vertex[p][t[m] as usize] as usize;
            for c in 0..3 {
                q[c] += l[m] * x[v][c] as f64;
            }
        }
        q
    };
    let (mut l2, mut l3) = (0.0, 0.0);
    for w in line.windows(2) {
        let (a, b) = (at2(&w[0]), at2(&w[1]));
        l2 += ((b[0] - a[0]).powi(2) + (b[1] - a[1]).powi(2)).sqrt();
        let (a, b) = (at3(&w[0]), at3(&w[1]));
        l3 += ((b[0] - a[0]).powi(2) + (b[1] - a[1]).powi(2) + (b[2] - a[2]).powi(2)).sqrt();
    }
    (l2, l3)
}

fn tshirt_cmd(args: &[String], out: &Out) {
    let frames: u32 = arg(args, "--frames").map_or(36, |v| v.parse().unwrap());
    let inflate: f32 = arg(args, "--inflate").map_or(0.0, |v| v.parse().unwrap());
    let verts: u32 = arg(args, "--vertices").map_or(3000, |v| v.parse().unwrap());
    let mut tp = TshirtParams::default();
    tp.target_vertices = verts;
    // The form with arms (the garment command's default); --arms 0: the
    // armless form.
    let arms = arg(args, "--arms").is_none_or(|v| v != "0");
    let (fp, ft) = if arms { dress_form_with_arms(48) } else { dress_form(48) };
    let g = tshirt(&tp, Some((&fp[..], &ft[..]))).unwrap();
    let s = &g.sewn;
    let fidx: Vec<u32> = ft.iter().flatten().copied().collect();
    let form = ClothCollider::new(&Mesh::from_triangles(&fp, &fidx).unwrap()).unwrap();
    // The placed pose: as `tshirt` relaxed it, or a rough placement (pushed
    // out from the form's axis by `inflate`).
    let mut pos = g.positions.clone();
    if inflate != 0.0 {
        let (cx, cz) = (0.0f32, 0.0f32);
        for q in &mut pos {
            q[0] = cx + (q[0] - cx) * (1.0 + inflate);
            q[2] = cz + (q[2] - cz) * (1.0 + inflate);
            q[1] *= 1.0 + 0.5 * inflate;
        }
    }
    let idx: Vec<u32> = g.triangles.iter().flatten().copied().collect();
    let mesh = Mesh::from_triangles(&pos, &idx).unwrap();
    // hatlab's light jersey (bench-runs/hatlab-jersey, setting R).
    let mut opts: ClothOptions = fabric_preset("cotton").unwrap().options();
    opts.density = 0.146;
    opts.stretch = 20000.0;
    opts.bend = 3e-7;
    opts.shear = 60.0;
    opts.damping = 5.0;
    opts.thickness = 0.002;
    opts.substeps = 64;
    opts.stretch_iterations = 16;
    opts.self_collision = arg(args, "--self").is_none_or(|v| v == "1");
    // Material lines, fixed in the pattern (panels 0 front, 1 back, 2/3 sleeves).
    let bbox = |p: usize| {
        let pts = &s.panel_points[p];
        let (mut lo, mut hi) = ([f64::MAX; 2], [f64::MIN; 2]);
        for q in pts {
            for c in 0..2 {
                lo[c] = lo[c].min(q[c]);
                hi[c] = hi[c].max(q[c]);
            }
        }
        (lo, hi)
    };
    // (name, panel, [(vertex, barycentric weights)]).
    type Line = (String, usize, Vec<(usize, [f64; 3])>);
    let mut lines: Vec<Line> = Vec::new();
    for (p, name) in [(0usize, "front"), (1, "back"), (2, "sleeve_r"), (3, "sleeve_l")] {
        let (lo, hi) = bbox(p);
        let mid = [(lo[0] + hi[0]) / 2.0, (lo[1] + hi[1]) / 2.0];
        let wide = material_line(s, p, [lo[0], mid[1]], [hi[0], mid[1]], 400);
        let tall = material_line(s, p, [mid[0], lo[1]], [mid[0], hi[1]], 400);
        lines.push((format!("{name}_width"), p, wide));
        lines.push((format!("{name}_length"), p, tall));
    }
    let (p95_0, max_0) = pattern_strain(s, &pos);
    println!(
        "{{\"tshirt\":{{\"vertices\":{},\"triangles\":{},\"pins\":{},\"inflate\":{inflate},\"relaxed_p95\":{:.4},\"relaxed_max\":{:.4},\"start_pattern_p95\":{p95_0:.4},\"start_pattern_max\":{max_0:.4}}}}}",
        pos.len(),
        g.triangles.len(),
        g.pins.len(),
        g.p95_strain,
        g.max_strain
    );
    out.mesh("tshirt_faces", &g.triangles, &pos);
    // pattern: flat bend, model by the target (default); pattern_start:
    // model by the start's angle.
    for rest_kind in ["start", "pattern", "pattern_start"] {
        let flat = ClothRest::from_panels(RestPanels::from_sewn(s));
        let mut sim = match rest_kind {
            "pattern" => ClothSim::with_rest(&mesh, &flat, &g.pins, &opts).unwrap(),
            "pattern_start" => ClothSim::with_rest(&mesh, &flat.with_bend_model(BendModel::Start), &g.pins, &opts).unwrap(),
            _ => ClothSim::new(&mesh, &g.pins, &opts).unwrap(),
        };
        let (fr, ms) = run(&mut sim, &[&form], frames, 2);
        let x = sim.positions();
        let (p95, max) = pattern_strain(s, x);
        let rep = sim.report(&[&form]);
        let crossings = crossings_triangles(x, &g.triangles).len();
        let sizes: Vec<String> = lines
            .iter()
            .map(|(name, p, l)| {
                let (l2, l3) = line_lengths(s, *p, l, x);
                format!("\"{name}\":{{\"pattern_mm\":{:.1},\"cloth_mm\":{:.1},\"pct\":{:.2}}}", l2 * 1e3, l3 * 1e3, (l3 / l2 - 1.0) * 100.0)
            })
            .collect();
        let worst = lines
            .iter()
            .map(|(_, p, l)| {
                let (l2, l3) = line_lengths(s, *p, l, x);
                ((l3 / l2 - 1.0) * 100.0).abs()
            })
            .fold(0.0f64, f64::max);
        out.frames(&format!("tshirt_{rest_kind}"), &fr);
        println!(
            "{{\"rest\":\"{rest_kind}\",\"pattern_p95\":{p95:.4},\"pattern_max\":{max:.4},\"worst_size_pct\":{worst:.2},\"ms_per_frame\":{ms:.1},\"crossings\":{crossings},\"sizes\":{{{}}},\"report\":{}}}",
            sizes.join(","),
            report_json(&rep)
        );
    }
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let out = Out { dir: arg(&args, "--out") };
    if let Some(d) = &out.dir {
        std::fs::create_dir_all(d).unwrap();
    }
    match args.first().map(String::as_str) {
        Some("crown") => crown_cmd(&args, &out),
        Some("tshirt") => tshirt_cmd(&args, &out),
        _ => eprintln!("usage: cloth_rest crown|tshirt [options] (see the source)"),
    }
}
