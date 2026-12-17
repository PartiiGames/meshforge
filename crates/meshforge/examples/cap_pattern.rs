//! A cap sewn from its flat pattern (`meshforge::ops::garment::cap`), worn.
//!
//! The six- (or five-) panel crown is drafted from the head circumference
//! and crown height, sewn, and settled on the library's head form (the
//! front blocked first when structured); here that cap is worn on the same
//! head form with `cloth_cap`'s rigid bill bound to the front of the band
//! (±65°), settles and rides that example's head turn and nod. Prints the
//! pattern against the shaped cap and the cap worn (JSON): band
//! circumference, crown height, front stand-off, distance from the head,
//! every seam's flat and sewn length, strain, ripple and penetrations.
//!
//! ```sh
//! cargo run --release --example cap_pattern -- [--five] [--soft | --plain]
//!     [--circumference C] [--crown H] [--verts N] [--frames N] [--still] [--out DIR]
//!     [--pattern FILE] [--sidecar FILE] [--target FILE.obj|FILE.glb]
//!     [--pull STRENGTH] [--pull-dist M]
//! ```
//!
//! A second JSON line, `{"fit": ...}`, measures the cap shaped and worn
//! (settled, before the turn) the way a pattern maker does: the band as a
//! tape, the crown height straight up from the band plane to the crown
//! point (where the panels' tips meet), each seam's two flat lengths and
//! the strain along it (min, mean, max), and the outside surface against a
//! target (`--target`, an OBJ or GLB in the cap's frame: Y up, front +Z, band at
//! y 0; else the hat block of a structured cap): distance from each cap
//! vertex to the target surface, mean, p95 and max (mm), all and per
//! front / other panels. `--pattern` sews a crown from a `garment`
//! command `pattern` JSON (panels, seams, front) instead of the drafted
//! one; `--sidecar` adds the expected `band`, `crown_height` and `seams`
//! (name to length) beside ours. `--pull` settles the worn cap with the
//! cloth's target pull (`ClothOptions::target`, strength in 1/s, within
//! `--pull-dist` m, default 0.05) onto that target, the head still, and
//! prints a `pull` line with the solver's `target_distance`.
//!
//! `--soft`: no stiffened front, drafted 0.095 m high unless `--crown`
//! (shape matching 3e4 everywhere when worn); `--plain`: soft with no shape
//! matching at all when worn. `--out` writes `scene.json`, `frames.bin`,
//! `head.bin` and `bill.bin` in `cloth_cap`'s format (Z up), plus the
//! seams' vertex lines and the pattern (seam and cutting lines).

use meshforge::math::Point3;
use meshforge::ops::cloth::shape_metrics::{smooth_residual, RIPPLE_SMOOTHING};
use meshforge::ops::cloth::{ClothCollider, ClothSim, ClothTarget};
use meshforge::ops::garment::{cap_from_pattern_on, cap_pattern, BandShape, CapPattern, Finish, Panel, PanelEdge, Seam};
use meshforge::ops::garment::{CapPanels, CapParams, Seg, SOFT_CROWN_HEIGHT};
use meshforge::Mesh;
use std::fmt::Write as _;

#[path = "support/cap_scene.rs"]
mod cap_scene;
use cap_scene::*;

fn dist(a: Point3, b: Point3) -> f32 {
    ((a[0] - b[0]).powi(2) + (a[1] - b[1]).powi(2) + (a[2] - b[2]).powi(2)).sqrt()
}

fn main() {
    let a: Vec<String> = std::env::args().collect();
    let mut p = CapParams::default();
    let (mut frames, mut still, mut plain, mut off_head) = (240usize, false, false, false);
    let mut shape: Option<f32> = None;
    let (mut substeps, mut iters): (Option<u32>, Option<u32>) = (None, None);
    let mut shape_radius: Option<f32> = None;
    let mut out: Option<String> = None;
    let mut crown: Option<f32> = None;
    let (mut pull, mut pull_dist): (Option<f32>, f32) = (None, 0.05);
    let (mut oval, mut no_bill): (Option<(f64, f64)>, bool) = (None, false);
    let (mut pattern_file, mut sidecar_file, mut target_file): (Option<String>, Option<String>, Option<String>) = (None, None, None);
    let mut k = 1;
    while k < a.len() {
        let val = || a[k + 1].parse::<f32>().unwrap();
        match a[k].as_str() {
            "--five" => p.panels = CapPanels::Five,
            "--soft" => p.structured = false,
            "--plain" => {
                p.structured = false;
                plain = true;
            }
            "--still" => still = true,
            "--off-head" => off_head = true,
            "--no-bill" => no_bill = true,
            "--oval" => {
                oval = Some((a[k + 1].parse().unwrap(), a[k + 2].parse().unwrap()));
                k += 2;
            }
            x => {
                match x {
                    "--circumference" => p.circumference = val(),
                    "--crown" => crown = Some(val()),
                    "--verts" => p.target_vertices = val() as u32,
                    "--frames" => frames = val() as usize,
                    "--shape" => shape = Some(val()),
                    "--substeps" => substeps = Some(val() as u32),
                    "--iters" => iters = Some(val() as u32),
                    "--shape-radius" => shape_radius = Some(val()),
                    "--out" => out = Some(a[k + 1].clone()),
                    "--pattern" => pattern_file = Some(a[k + 1].clone()),
                    "--sidecar" => sidecar_file = Some(a[k + 1].clone()),
                    "--target" => target_file = Some(a[k + 1].clone()),
                    "--pull" => pull = Some(val()),
                    "--pull-dist" => pull_dist = val(),
                    _ => panic!("unknown option {x}"),
                }
                k += 1;
            }
        }
        k += 1;
    }
    // A soft cap is drafted lower unless --crown says otherwise.
    p.crown_height = crown.unwrap_or(if p.structured { p.crown_height } else { SOFT_CROWN_HEIGHT });
    let band_shape = match oval {
        Some((hx, hz)) => BandShape::Oval { half_x: hx, half_z: hz },
        None => BandShape::Round,
    };
    // The bill is drawn for a round band: none on another shape.
    let bill_on = !no_bill && oval.is_none();
    let t0 = std::time::Instant::now();
    let c = match &pattern_file {
        Some(f) => cap_from_pattern_on(&read_pattern(f, p.seam_allowance as f64), p.structured, p.target_vertices, &band_shape).unwrap_or_else(|e| panic!("cap: {e}")),
        None => cap_from_pattern_on(&cap_pattern(&p).unwrap_or_else(|e| panic!("cap: {e}")), p.structured, p.target_vertices, &band_shape).unwrap_or_else(|e| panic!("cap: {e}")),
    };
    let make_ms = t0.elapsed().as_secs_f64() * 1e3;
    let mut o = c.cloth_options();
    if let Some(sv) = shape {
        // The crown's (not a structured front's) shape stiffness.
        for (k, f) in c.front_vertex.iter().enumerate() {
            if !(c.structured && *f) {
                o.shape_stiffness[k] = sv;
            }
        }
    }
    if let Some(n) = substeps {
        o.substeps = n;
    }
    if let Some(r) = shape_radius {
        o.shape_radius = r;
    }
    if let Some(n) = iters {
        o.stretch_iterations = n;
    }
    if off_head {
        return off_head_run(&c, &o, frames as u32, out.as_deref());
    }
    if plain {
        // No shape matching: the solver's default substeps and sweeps (at
        // 8 and 2 plain twill stretches).
        o.shape_stiffness.clear();
        o.substeps = 32;
        o.stretch_iterations = 8;
    }
    o.gravity = [0.0, 0.0, -9.81];
    // The target surface (the --target file, else a structured cap's hat
    // block), in the garment's frame.
    let target = target_file.as_deref().map(read_target).or_else(|| c.block.clone());
    if pull.is_some() {
        // The target is fixed in the head's frame: the head stays still.
        still = true;
    }
    // The garment's frame (Y up, front +Z) to the head scene's (Z up,
    // front +X), the band resting on the head form.
    let r = c.band_radius;
    // The band's height in the scene (where `cloth_cap`'s band sits).
    let zb = 0.045f32;
    let to_scene = |q: Point3| -> Point3 { [q[2], q[0], q[1] + zb] };
    let rest: Vec<Point3> = c.positions.iter().map(|&q| to_scene(q)).collect();
    let idx: Vec<u32> = c.triangles.iter().flatten().copied().collect();
    let cloth = Mesh::from_triangles(&rest, &idx).expect("cap mesh");
    assert_eq!(cloth.vertex_slots(), rest.len());
    let band_front: Vec<u32> = {
        let mut v: Vec<u32> = c
            .band
            .iter()
            .copied()
            .filter(|&v| {
                let q = rest[v as usize];
                q[1].atan2(q[0]).abs() <= PIN_HALF_DEG.to_radians() + 1e-4
            })
            .collect();
        v.sort_unstable();
        v
    };
    let h0 = {
        let hp: Vec<Point3> = c.head.positions.iter().map(|&q| to_scene(q)).collect();
        let hi: Vec<u32> = c.head.triangles.iter().flatten().copied().collect();
        Mesh::from_triangles(&hp, &hi).expect("head form")
    };
    // Without a bill it is parked out of reach (the pins then hold still).
    let park = |m: Mesh| -> Mesh {
        if bill_on {
            return m;
        }
        let mut m = m;
        for q in m.positions_mut() {
            q[2] -= 100.0;
        }
        m
    };
    let (b0, b_look) = (park(bill_r(zb, BILL_GAP, r)), park(bill_r(zb, 0.0, r)));
    let mut cols = vec![ClothCollider::new_moving(&h0).unwrap(), ClothCollider::new_moving(&b0).unwrap()];
    if let Some(st) = pull {
        let (tp, tt) = target.clone().expect("--pull needs --target (or a structured cap's block)");
        o.target = Some(ClothTarget::new(tp.iter().map(|&q| to_scene(q)).collect(), tt, st, pull_dist));
    }
    let mut sim = ClothSim::with_rest(&cloth, &c.cloth_rest(), &band_front, &o).expect("cloth");
    if bill_on {
        sim.bind_pins(&cols[1], 1, &band_front).expect("bind");
    }
    let mut all = vec![rest.clone()];
    let mut poses = vec![(0.0f32, 0.0f32)];
    let mut ms = Vec::new();
    let mut failed = None;
    for f in 1..=frames {
        let ps = if still { (0.0, 0.0) } else { pose(f) };
        let hp: Vec<Point3> = h0.positions().iter().map(|&q| posed(q, ps)).collect();
        let bp: Vec<Point3> = b0.positions().iter().map(|&q| posed(q, ps)).collect();
        let t = std::time::Instant::now();
        if let Err(e) = sim.step_frame_moving(&mut cols, &[Some(&hp[..]), Some(&bp[..])]) {
            failed = Some(format!("frame {f}: {e}"));
            break;
        }
        ms.push(t.elapsed().as_secs_f64() * 1e3);
        all.push(sim.positions().to_vec());
        poses.push(ps);
    }
    let refs: Vec<&ClothCollider> = cols.iter().collect();
    let rep = sim.report(&refs);
    let pen_head = sim.report(&refs[..1]).penetrations;
    // On the head, in the head's frame: the last frame and the settled one
    // (frame 36, before the turn).
    let head_frame = |f: usize| -> Vec<Point3> { all[f].iter().map(|&q| unposed(q, poses[f])).collect() };
    let worn = |f: usize| {
        let x = head_frame(f);
        let band_len: f32 = (0..c.band.len()).map(|k| dist(x[c.band[k] as usize], x[c.band[(k + 1) % c.band.len()] as usize])).sum();
        let band_z = c.band.iter().map(|&v| x[v as usize][2]).sum::<f32>() / c.band.len() as f32;
        let top = x.iter().map(|q| q[2]).fold(f32::MIN, f32::max) - band_z;
        let free: Vec<u32> = (0..x.len() as u32).filter(|v| !c.band.contains(v)).collect();
        let (rrms, rmax) = smooth_residual(&cloth, &rest, &x, &free, RIPPLE_SMOOTHING);
        let seams: Vec<f32> = c
            .pattern
            .seams
            .iter()
            .map(|s| {
                let ch: Vec<u32> = c.sewn.edge_points[s.a.0][s.a.1].iter().map(|&l| c.sewn.panel_vertex[s.a.0][l as usize]).collect();
                ch.windows(2).map(|w| dist(x[w[0] as usize], x[w[1] as usize])).sum()
            })
            .collect();
        // From the head form, in the garment's frame.
        let gaps: Vec<f64> = free.iter().map(|&v| {
            let q = x[v as usize];
            c.head.distance([q[1] as f64, (q[2] - zb) as f64, q[0] as f64])
        }).collect();
        let gap_mean = gaps.iter().sum::<f64>() / gaps.len().max(1) as f64;
        (band_len, top, rrms, rmax, seams, gap_mean)
    };
    let nf = all.len() - 1;
    let settled = worn(nf.min(36));
    let last = worn(nf);
    let m = &c.measure;
    let mut s = String::new();
    write!(
        s,
        "{{\"panels\":\"{}\",\"structured\":{},\"plain\":{},\"verts\":{},\"tris\":{},\"make_ms\":{:.1},\"frames\":{},\"ms_mean\":{:.3},\"failed\":{:?},\
\"pattern_circumference\":{:.5},\"block_circumference\":{:.5},\"block_height\":{:.5},\"crown_height_asked\":{:.5},\"shaped_crown_height\":{:.5},\
\"shaped_max_strain\":{:.5},\"shaped_p95_strain\":{:.5},\"shaped_ripple_rms_mm\":{:.3},\"shaped_ripple_max_mm\":{:.3},\"shaped_ripple_sign_changes\":{},\"settle_frames\":{},\
\"worn_band_circumference_settled\":{:.5},\"worn_crown_height_settled\":{:.5},\"worn_band_circumference_last\":{:.5},\"worn_crown_height_last\":{:.5},\
\"worn_head_gap_mean_mm_last\":{:.2},\"stand_off_mm\":{:?},\"head_gap_mean_mm\":{:.2},\"head_gap_max_mm\":{:.2},\"head_contact\":{:.3},\"back_head_contact\":{:.3},\"seam_turn_max_deg\":{:.1},\"roughness_seam_mm\":{:.3},\"roughness_off_seam_mm\":{:.3},\"p95_compression\":{:.4},\"worn_ripple_rms_mm_last\":{:.3},\"worn_ripple_max_mm_last\":{:.3},\"worn_max_strain\":{:.5},\"worn_p95_strain\":{:.5},\"pen_head\":{},\"seams\":[",
        if p.panels == CapPanels::Five { "five" } else { "six" },
        p.structured,
        plain,
        c.positions.len(),
        c.triangles.len(),
        make_ms,
        nf,
        ms.iter().sum::<f64>() / ms.len().max(1) as f64,
        failed.clone().unwrap_or_default(),
        m.pattern_circumference,
        m.circumference,
        m.block_height,
        p.crown_height,
        m.crown_height,
        m.max_strain,
        m.p95_strain,
        m.ripple_rms * 1e3,
        m.ripple_max * 1e3,
        m.ripple_sign_changes,
        m.settle_frames,
        settled.0,
        settled.1,
        last.0,
        last.1,
        last.5 * 1e3,
        m.stand_off.iter().map(|q| [(q[0] * 1e3).round() as i32, (q[1] * 1e4).round() as i32 / 10]).collect::<Vec<_>>(),
        m.head_gap_mean * 1e3,
        m.head_gap_max * 1e3,
        m.head_contact,
        m.back_head_contact,
        m.seam_turn_max,
        m.roughness_seam * 1e3,
        m.roughness_off_seam * 1e3,
        m.p95_compression,
        last.2 * 1e3,
        last.3 * 1e3,
        rep.max_strain,
        rep.p95_strain,
        pen_head,
    )
    .unwrap();
    for (i, sm) in m.seams.iter().enumerate() {
        write!(
            s,
            "{}{{\"name\":{:?},\"flat\":{:.5},\"shaped\":{:.5},\"worn_settled\":{:.5},\"worn_last\":{:.5}}}",
            if i > 0 { "," } else { "" },
            sm.name,
            sm.flat_a,
            sm.sewn,
            settled.4[i],
            last.4[i]
        )
        .unwrap();
    }
    s.push_str("]}");
    println!("{s}");
    if let (Some(st), Some(d)) = (pull, rep.target_distance) {
        println!(
            "{{\"pull\":{{\"strength\":{st},\"max_dist\":{pull_dist},\"target_distance_mm\":{{\"mean\":{:.3},\"p95\":{:.3},\"max\":{:.3}}},\"rest_frame\":{},\"rms_speed\":{:.5}}}}}",
            d.mean * 1e3,
            d.p95 * 1e3,
            d.max * 1e3,
            rep.rest_frame.map_or("null".to_string(), |f| f.to_string()),
            rep.rms_speed
        );
    }
    let fit = fit_json(&c, &rest, &head_frame(nf.min(36)), target.as_ref().map(|(p, t)| (p.iter().map(|&q| to_scene(q)).collect::<Vec<_>>(), t.clone())), sidecar_file.as_deref(), target_file.is_some(), p.crown_height);
    println!("{fit}");
    println!("{{\"strain\":{{\"shaped\":{},\"worn\":{}}}}}", strain_json(&c, &rest), strain_json(&c, &head_frame(nf.min(36))));
    if let Some(dir) = out.as_deref() {
        // Per triangle (sewn order), worn at the settled frame: the
        // principal strain of larger size, signed.
        std::fs::create_dir_all(dir).unwrap();
        let x = head_frame(nf.min(36));
        let sw = &c.sewn;
        let local: Vec<std::collections::HashMap<u32, usize>> =
            sw.panel_vertex.iter().map(|pv| pv.iter().enumerate().map(|(l, &g)| (g, l)).collect()).collect();
        let mut b = Vec::new();
        for (ti, t) in sw.triangles.iter().enumerate() {
            let pi = sw.triangle_panel[ti] as usize;
            let f = |g: u32| sw.panel_points[pi][local[pi][&g]];
            let (a, bb, cc) = (f(t[0]), f(t[1]), f(t[2]));
            let g3 = |g: u32| {
                let q = x[g as usize];
                [q[0] as f64, q[1] as f64, q[2] as f64]
            };
            let (pa, pb, pc) = (g3(t[0]), g3(t[1]), g3(t[2]));
            let d = [[bb[0] - a[0], cc[0] - a[0]], [bb[1] - a[1], cc[1] - a[1]]];
            let det = d[0][0] * d[1][1] - d[0][1] * d[1][0];
            let v = if det.abs() < 1e-14 {
                0.0
            } else {
                let di = [[d[1][1] / det, -d[0][1] / det], [-d[1][0] / det, d[0][0] / det]];
                let e1 = [pb[0] - pa[0], pb[1] - pa[1], pb[2] - pa[2]];
                let e2 = [pc[0] - pa[0], pc[1] - pa[1], pc[2] - pa[2]];
                let ff: Vec<[f64; 2]> = (0..3).map(|k| [e1[k] * di[0][0] + e2[k] * di[1][0], e1[k] * di[0][1] + e2[k] * di[1][1]]).collect();
                let cm = |i: usize, j: usize| (0..3).map(|k| ff[k][i] * ff[k][j]).sum::<f64>();
                let (c00, c01, c11) = (cm(0, 0), cm(0, 1), cm(1, 1));
                let (m, q) = (0.5 * (c00 + c11), (0.25 * (c00 - c11).powi(2) + c01 * c01).sqrt());
                let (s1, s2) = ((m + q).sqrt() - 1.0, (m - q).max(0.0).sqrt() - 1.0);
                if s1.abs() >= s2.abs() { s1 } else { s2 }
            };
            b.extend_from_slice(&(v as f32).to_le_bytes());
        }
        std::fs::write(format!("{dir}/tri_strain.bin"), b).unwrap();
    }
    if let Some(dir) = out {
        std::fs::create_dir_all(&dir).unwrap();
        let faces = |m: &Mesh| -> Vec<Vec<u32>> { m.faces().map(|fc| m.face_vertices(fc).map(|v| v.index() as u32).collect()).collect() };
        // Face look: 0 crown panel, 1 front panel.
        let look: Vec<u8> = c.sewn.triangle_panel.iter().map(|&pi| c.pattern.front[pi as usize] as u8).collect();
        let seam_lines: Vec<Vec<u32>> = c
            .pattern
            .seams
            .iter()
            .map(|s| c.sewn.edge_points[s.a.0][s.a.1].iter().map(|&l| c.sewn.panel_vertex[s.a.0][l as usize]).collect())
            .collect();
        // Each panel's seam line as a polyline (16 points per cubic).
        let seam_pts = |pi: usize| -> Vec<[f32; 2]> {
            let mut out = Vec::new();
            for e in &c.pattern.panels[pi].edges {
                for sg in &e.segs {
                    match *sg {
                        Seg::Line(a, _) => out.push([a[0] as f32, a[1] as f32]),
                        Seg::Cubic(a0, a1, a2, a3) => {
                            for i in 0..16 {
                                let t = i as f64 / 16.0;
                                let u = 1.0 - t;
                                let w = [u * u * u, 3.0 * u * u * t, 3.0 * u * t * t, t * t * t];
                                out.push([
                                    (a0[0] * w[0] + a1[0] * w[1] + a2[0] * w[2] + a3[0] * w[3]) as f32,
                                    (a0[1] * w[0] + a1[1] * w[1] + a2[1] * w[2] + a3[1] * w[3]) as f32,
                                ]);
                            }
                        }
                    }
                }
            }
            out
        };
        let cut: Vec<Vec<[f32; 2]>> = c.pattern.cut_lines().iter().map(|l| l.iter().map(|q| [q[0] as f32, q[1] as f32]).collect()).collect();
        let seam_outlines: Vec<Vec<[f32; 2]>> = (0..c.pattern.panels.len()).map(seam_pts).collect();
        let tri_faces: Vec<[u32; 3]> = c.triangles.clone();
        let mut j = String::new();
        write!(
            j,
            "{{\"fps\":{},\"frames\":{},\"nv\":{},\"cloth\":{{\"verts\":{:?},\"faces\":{:?},\"look\":{:?}}},\"band_front\":{:?},\"seam_lines\":{:?},\"head\":{{\"nverts\":{},\"faces\":{:?}}},\"bill\":{{\"nverts\":{},\"faces\":{:?}}},\"poses\":{:?},\"head_top\":{},\"pattern\":{{\"names\":{:?},\"seam_lines\":{:?},\"cut_lines\":{:?}}},\"result\":{}}}",
            o.fps,
            nf,
            rest.len(),
            rest,
            tri_faces,
            look,
            band_front,
            seam_lines,
            h0.num_vertices(),
            faces(&h0),
            b_look.num_vertices(),
            faces(&b_look),
            poses.iter().map(|&(y, n)| [y, n]).collect::<Vec<_>>(),
            c.head.top,
            c.pattern.panels.iter().map(|p| p.name.clone()).collect::<Vec<_>>(),
            seam_outlines,
            cut,
            s
        )
        .unwrap();
        std::fs::write(format!("{dir}/scene.json"), j).unwrap();
        let mut bins: [Vec<u8>; 3] = Default::default();
        let push = |b: &mut Vec<u8>, ps: &[Point3]| {
            for q in ps {
                for x in q {
                    b.extend_from_slice(&x.to_le_bytes());
                }
            }
        };
        for (f, fr) in all.iter().enumerate() {
            push(&mut bins[0], fr);
            let ps = poses[f];
            let hp: Vec<Point3> = h0.positions().iter().map(|&q| posed(q, ps)).collect();
            let lp: Vec<Point3> = b_look.positions().iter().map(|&q| posed(q, ps)).collect();
            push(&mut bins[1], &hp);
            push(&mut bins[2], &lp);
        }
        for (name, b) in ["frames.bin", "head.bin", "bill.bin"].iter().zip(&bins) {
            std::fs::write(format!("{dir}/{name}"), b).unwrap();
        }
    }
    if failed.is_some() {
        std::process::exit(1);
    }
}

/// `--off-head`: the cap set down on a table (`Cap::off_head`), measured
/// against its shape on the head; `--out` writes a two-frame scene (on the
/// head, off it) in the same format, the head and bill parked out of view.
fn off_head_run(c: &meshforge::ops::garment::Cap, o: &meshforge::ops::cloth::ClothOptions, frames: u32, out: Option<&str>) {
    let t = std::time::Instant::now();
    let off = c.off_head(o, frames).unwrap_or_else(|e| panic!("off head: {e}"));
    let ms = t.elapsed().as_secs_f64() * 1e3;
    let m = &c.measure;
    let mm = |v: &[[f32; 2]]| v.iter().map(|q| [(q[0] * 1e3).round(), (q[1] * 1e4).round() / 10.0]).collect::<Vec<_>>();
    let s = format!(
        "{{\"structured\":{},\"panels\":{},\"shape_stiffness_crown\":{},\"on_head_crown\":{:.5},\"off_head_crown\":{:.5},\"crown_loss_pct\":{:.1},\"on_head_stand_off_mm\":{:?},\"off_head_stand_off_mm\":{:?},\"stand_off_loss_mm\":{:?},\"ripple_rms_mm\":{:.3},\"ripple_max_mm\":{:.3},\"ripple_sign_changes\":{},\"p95_strain\":{:.4},\"frames\":{},\"ms\":{:.0}}}",
        c.structured,
        c.pattern.panels.len(),
        o.shape_stiffness.iter().zip(&c.front_vertex).find(|(_, f)| !(c.structured && **f)).map_or(0.0, |x| *x.0),
        m.crown_height,
        off.crown_height,
        off.crown_loss * 100.0,
        mm(&m.stand_off),
        mm(&off.stand_off),
        mm(&off.stand_off_loss),
        off.ripple_rms * 1e3,
        off.ripple_max * 1e3,
        off.ripple_sign_changes,
        off.p95_strain,
        off.frames,
        ms,
    );
    println!("{s}");
    if let Some(dir) = out {
        std::fs::create_dir_all(dir).unwrap();
        let zb = 0.045f32;
        let to_scene = |q: Point3| -> Point3 { [q[2], q[0], q[1] + zb] };
        let frames: Vec<Vec<Point3>> = [&c.positions, &off.positions].iter().map(|f| f.iter().map(|&q| to_scene(q)).collect()).collect();
        let look: Vec<u8> = c.sewn.triangle_panel.iter().map(|&pi| c.pattern.front[pi as usize] as u8).collect();
        let seam_lines: Vec<Vec<u32>> = c
            .pattern
            .seams
            .iter()
            .map(|s| c.sewn.edge_points[s.a.0][s.a.1].iter().map(|&l| c.sewn.panel_vertex[s.a.0][l as usize]).collect())
            .collect();
        let hp: Vec<Point3> = c.head.positions.iter().map(|&q| to_scene(q)).collect();
        let bill = bill_r(zb, 0.0, c.band_radius);
        let faces = |m: &Mesh| -> Vec<Vec<u32>> { m.faces().map(|fc| m.face_vertices(fc).map(|v| v.index() as u32).collect()).collect() };
        let j = format!(
            "{{\"fps\":60,\"frames\":1,\"nv\":{},\"cloth\":{{\"verts\":{:?},\"faces\":{:?},\"look\":{:?}}},\"seam_lines\":{:?},\"head\":{{\"nverts\":{},\"faces\":{:?}}},\"bill\":{{\"nverts\":{},\"faces\":{:?}}},\"poses\":[[0,0],[0,0]],\"table_z\":{},\"result\":{}}}",
            frames[0].len(),
            frames[0],
            c.triangles,
            look,
            seam_lines,
            hp.len(),
            c.head.triangles,
            bill.num_vertices(),
            faces(&bill),
            zb - o.thickness,
            s
        );
        std::fs::write(format!("{dir}/scene.json"), j).unwrap();
        let mut bins: [Vec<u8>; 3] = Default::default();
        let push = |b: &mut Vec<u8>, ps: &[Point3]| {
            for q in ps {
                for x in q {
                    b.extend_from_slice(&x.to_le_bytes());
                }
            }
        };
        for f in &frames {
            push(&mut bins[0], f);
            push(&mut bins[1], &hp);
            push(&mut bins[2], bill.positions());
        }
        for (name, b) in ["frames.bin", "head.bin", "bill.bin"].iter().zip(&bins) {
            std::fs::write(format!("{dir}/{name}"), b).unwrap();
        }
    }
}

/// A `garment` command `pattern` JSON as a crown pattern (polyline edges).
fn read_pattern(path: &str, allowance: f64) -> CapPattern {
    let v: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(path).expect("pattern file")).expect("pattern JSON");
    let v = v.get("pattern").unwrap_or(&v);
    let names: Vec<String> = v["panels"].as_array().expect("panels").iter().map(|p| p["name"].as_str().unwrap().to_string()).collect();
    let panels: Vec<Panel> = v["panels"]
        .as_array()
        .unwrap()
        .iter()
        .map(|p| Panel {
            name: p["name"].as_str().unwrap().into(),
            edges: p["edges"]
                .as_array()
                .unwrap()
                .iter()
                .map(|e| {
                    let pts: Vec<[f64; 2]> = e["points"].as_array().unwrap().iter().map(|q| [q[0].as_f64().unwrap(), q[1].as_f64().unwrap()]).collect();
                    PanelEdge { name: e["name"].as_str().unwrap().into(), segs: pts.windows(2).map(|w| Seg::Line(w[0], w[1])).collect(), finish: Finish::Seam }
                })
                .collect(),
        })
        .collect();
    let at = |q: &serde_json::Value| -> (usize, usize) {
        let pi = names.iter().position(|n| n == q[0].as_str().unwrap()).expect("seam panel");
        let ei = panels[pi].edges.iter().position(|e| e.name == q[1].as_str().unwrap()).expect("seam edge");
        (pi, ei)
    };
    let seams: Vec<Seam> = v["seams"].as_array().unwrap().iter().map(|s| Seam { a: at(&s["a"]), b: at(&s["b"]) }).collect();
    let front: Vec<bool> = names
        .iter()
        .map(|n| v.get("front").and_then(|f| f.as_array()).is_some_and(|f| f.iter().any(|x| x.as_str() == Some(n))))
        .collect();
    CapPattern::new(panels, seams, front, allowance)
}

/// An OBJ's vertices and faces (fans), as written: no transform.
/// A target surface: a GLB (every mesh, node transforms baked, faces
/// fanned) or an OBJ (anything else).
fn read_target(path: &str) -> (Vec<Point3>, Vec<[u32; 3]>) {
    if !path.to_ascii_lowercase().ends_with(".glb") {
        return read_obj(path);
    }
    let scene = meshforge::io::gltf::import(&std::fs::read(path).expect("target GLB")).expect("target GLB");
    let (mut v, mut t) = (Vec::new(), Vec::new());
    for o in &scene.objects {
        let m = &o.mesh;
        let mut map = vec![u32::MAX; m.vertex_slots()];
        for vi in m.vertices() {
            map[vi.index()] = v.len() as u32;
            v.push(m.positions()[vi.index()]);
        }
        for f in m.faces() {
            let ix: Vec<u32> = m.face_vertices(f).map(|vi| map[vi.index()]).collect();
            for k in 1..ix.len().saturating_sub(1) {
                t.push([ix[0], ix[k], ix[k + 1]]);
            }
        }
    }
    (v, t)
}

fn read_obj(path: &str) -> (Vec<Point3>, Vec<[u32; 3]>) {
    let (mut v, mut t) = (Vec::new(), Vec::new());
    for l in std::fs::read_to_string(path).expect("target OBJ").lines() {
        let w: Vec<&str> = l.split_whitespace().collect();
        match w.first() {
            Some(&"v") => v.push([w[1].parse().unwrap(), w[2].parse().unwrap(), w[3].parse().unwrap()]),
            Some(&"f") => {
                let ix: Vec<u32> = w[1..].iter().map(|s| s.split('/').next().unwrap().parse::<u32>().unwrap() - 1).collect();
                for k in 1..ix.len() - 1 {
                    t.push([ix[0], ix[k], ix[k + 1]]);
                }
            }
            _ => {}
        }
    }
    (v, t)
}

/// Principal strain of each panel's triangles from flat to `x` (area
/// weighted, as the pattern maker reports theirs): median, p95 and max of
/// the larger principal strain's size, the most stretched and most
/// squeezed and where (share of the panel's width from its left, share of
/// its height from the band), and each seam's waviness: the largest
/// distance of a seam vertex from the midpoint of the vertices two either
/// side, across the line (mm).
fn strain_json(c: &meshforge::ops::garment::Cap, x: &[Point3]) -> String {
    let sw = &c.sewn;
    let mut out = String::from("{\"panels\":{");
    for (pi, tris) in sw.panel_triangles.iter().enumerate() {
        let pp = &sw.panel_points[pi];
        let (mut x0, mut x1, mut y0, mut y1) = (f64::MAX, f64::MIN, f64::MAX, f64::MIN);
        for q in pp {
            x0 = x0.min(q[0]);
            x1 = x1.max(q[0]);
            y0 = y0.min(q[1]);
            y1 = y1.max(q[1]);
        }
        // (size of the larger principal strain, area, signed max, signed min, centre)
        let mut rows: Vec<(f64, f64, f64, f64, [f64; 2])> = Vec::new();
        for t in tris {
            let (a, b, cc) = (pp[t[0] as usize], pp[t[1] as usize], pp[t[2] as usize]);
            let g = |l: u32| {
                let q = x[sw.panel_vertex[pi][l as usize] as usize];
                [q[0] as f64, q[1] as f64, q[2] as f64]
            };
            let (pa, pb, pc) = (g(t[0]), g(t[1]), g(t[2]));
            // Flat edge matrix D (2x2) and worn edges E (3x2): F = E D^-1.
            let d = [[b[0] - a[0], cc[0] - a[0]], [b[1] - a[1], cc[1] - a[1]]];
            let det = d[0][0] * d[1][1] - d[0][1] * d[1][0];
            if det.abs() < 1e-14 {
                continue;
            }
            let di = [[d[1][1] / det, -d[0][1] / det], [-d[1][0] / det, d[0][0] / det]];
            let e1 = [pb[0] - pa[0], pb[1] - pa[1], pb[2] - pa[2]];
            let e2 = [pc[0] - pa[0], pc[1] - pa[1], pc[2] - pa[2]];
            let f: Vec<[f64; 2]> = (0..3).map(|k| [e1[k] * di[0][0] + e2[k] * di[1][0], e1[k] * di[0][1] + e2[k] * di[1][1]]).collect();
            let cm = |i: usize, j: usize| (0..3).map(|k| f[k][i] * f[k][j]).sum::<f64>();
            let (c00, c01, c11) = (cm(0, 0), cm(0, 1), cm(1, 1));
            let (m, q) = (0.5 * (c00 + c11), (0.25 * (c00 - c11).powi(2) + c01 * c01).sqrt());
            let (s1, s2) = ((m + q).sqrt() - 1.0, (m - q).max(0.0).sqrt() - 1.0);
            let area = 0.5 * det.abs();
            let cen = [((a[0] + b[0] + cc[0]) / 3.0 - x0) / (x1 - x0), ((a[1] + b[1] + cc[1]) / 3.0 - y0) / (y1 - y0)];
            rows.push((s1.abs().max(s2.abs()), area, s1, s2, cen));
        }
        let total: f64 = rows.iter().map(|r| r.1).sum();
        let mut by: Vec<(f64, f64)> = rows.iter().map(|r| (r.0, r.1)).collect();
        by.sort_by(|a, b| a.0.total_cmp(&b.0));
        let quant = |f: f64| {
            let mut acc = 0.0;
            for &(v, w) in &by {
                acc += w;
                if acc >= f * total {
                    return v;
                }
            }
            by.last().map_or(0.0, |r| r.0)
        };
        let hi = rows.iter().max_by(|a, b| a.2.total_cmp(&b.2)).unwrap();
        let lo = rows.iter().min_by(|a, b| a.3.total_cmp(&b.3)).unwrap();
        write!(
            out,
            "{}{:?}:{{\"median_pct\":{:.2},\"p95_pct\":{:.2},\"max_pct\":{:.2},\"most_stretched_pct\":{:.2},\"most_stretched_at\":[{:.2},{:.2}],\"most_squeezed_pct\":{:.2},\"most_squeezed_at\":[{:.2},{:.2}]}}",
            if pi > 0 { "," } else { "" },
            c.pattern.panels[pi].name,
            quant(0.5) * 100.0,
            quant(0.95) * 100.0,
            by.last().map_or(0.0, |r| r.0) * 100.0,
            hi.2 * 100.0,
            hi.4[0],
            hi.4[1],
            lo.3 * 100.0,
            lo.4[0],
            lo.4[1]
        )
        .unwrap();
    }
    out.push_str("},\"seam_waviness_mm\":{");
    for (k, sm) in c.pattern.seams.iter().enumerate() {
        let ch: Vec<Point3> = sw.edge_points[sm.a.0][sm.a.1].iter().map(|&l| x[sw.panel_vertex[sm.a.0][l as usize] as usize]).collect();
        let mut w = 0.0f32;
        for i in 2..ch.len().saturating_sub(2) {
            let (p, a, b) = (ch[i], ch[i - 2], ch[i + 2]);
            let mid = [(a[0] + b[0]) * 0.5, (a[1] + b[1]) * 0.5, (a[2] + b[2]) * 0.5];
            let t = [b[0] - a[0], b[1] - a[1], b[2] - a[2]];
            let tl = (t[0] * t[0] + t[1] * t[1] + t[2] * t[2]).sqrt().max(1e-12);
            let dv = [p[0] - mid[0], p[1] - mid[1], p[2] - mid[2]];
            let along = (dv[0] * t[0] + dv[1] * t[1] + dv[2] * t[2]) / tl;
            let across = ((dv[0] * dv[0] + dv[1] * dv[1] + dv[2] * dv[2]) - along * along).max(0.0).sqrt();
            w = w.max(across);
        }
        let name = format!("{}.{}+{}.{}", c.pattern.panels[sm.a.0].name, c.pattern.panels[sm.a.0].edges[sm.a.1].name, c.pattern.panels[sm.b.0].name, c.pattern.panels[sm.b.0].edges[sm.b.1].name);
        write!(out, "{}{:?}:{:.3}", if k > 0 { "," } else { "" }, name, w * 1e3).unwrap();
    }
    out.push_str("}}");
    out
}

/// The pattern maker's measures (see the module docs), shaped and worn
/// (scene frame, Z up).
fn fit_json(c: &meshforge::ops::garment::Cap, shaped: &[Point3], worn: &[Point3], target: Option<(Vec<Point3>, Vec<[u32; 3]>)>, sidecar: Option<&str>, given: bool, asked: f32) -> String {
    // The crown point: the vertex in the most panels.
    let mut count = vec![0usize; shaped.len()];
    for pv in &c.sewn.panel_vertex {
        let mut seen: Vec<u32> = pv.clone();
        seen.sort_unstable();
        seen.dedup();
        for v in seen {
            count[v as usize] += 1;
        }
    }
    let crown_v = (0..count.len()).max_by_key(|&v| (count[v], std::cmp::Reverse(v))).unwrap();
    let band_z = |x: &[Point3]| c.band.iter().map(|&v| x[v as usize][2]).sum::<f32>() / c.band.len() as f32;
    let band_len = |x: &[Point3]| -> f32 { (0..c.band.len()).map(|k| dist(x[c.band[k] as usize], x[c.band[(k + 1) % c.band.len()] as usize])).sum() };
    let crown_h = |x: &[Point3]| x[crown_v][2] - band_z(x);
    let m = &c.measure;
    // Per seam: strain along it (worn length over pattern length, segment by segment).
    let mut seams = String::new();
    for (i, (s, sm)) in c.pattern.seams.iter().zip(&m.seams).enumerate() {
        let (pa, ea) = s.a;
        let lp = &c.sewn.edge_points[pa][ea];
        let pts = &c.sewn.panel_points[pa];
        let mut st: Vec<f64> = Vec::new();
        let mut worn_len = 0.0f64;
        let mut pat_len = 0.0f64;
        for w in lp.windows(2) {
            let (a, b) = (w[0] as usize, w[1] as usize);
            let rest = ((pts[a][0] - pts[b][0]).powi(2) + (pts[a][1] - pts[b][1]).powi(2)).sqrt();
            let (va, vb) = (c.sewn.panel_vertex[pa][a] as usize, c.sewn.panel_vertex[pa][b] as usize);
            let l = dist(worn[va], worn[vb]) as f64;
            worn_len += l;
            pat_len += rest;
            if rest > 1e-9 {
                st.push(l / rest - 1.0);
            }
        }
        let mean = st.iter().sum::<f64>() / st.len().max(1) as f64;
        let (lo, hi) = st.iter().fold((f64::MAX, f64::MIN), |(lo, hi), &e| (lo.min(e), hi.max(e)));
        let sd = (st.iter().map(|e| (e - mean).powi(2)).sum::<f64>() / st.len().max(1) as f64).sqrt();
        let _ = write!(
            seams,
            "{}{{\"name\":{:?},\"flat_a\":{:.5},\"flat_b\":{:.5},\"side_diff_pct\":{:.3},\"worn\":{:.5},\"worn_vs_flat_pct\":{:.2},\"strain_min_pct\":{:.2},\"strain_mean_pct\":{:.2},\"strain_max_pct\":{:.2},\"strain_sd_pct\":{:.2}}}",
            if i > 0 { "," } else { "" },
            sm.name,
            sm.flat_a,
            sm.flat_b,
            100.0 * (sm.flat_a - sm.flat_b) as f64 / sm.flat_a.max(sm.flat_b) as f64,
            worn_len,
            100.0 * (worn_len / pat_len - 1.0),
            100.0 * lo,
            100.0 * mean,
            100.0 * hi,
            100.0 * sd
        );
    }
    // Outside surface against the target.
    let profile = match target {
        Some((tp, tt)) => {
            let col = ClothCollider::from_triangles(tp, tt).expect("target mesh");
            let stats = |x: &[Point3], pick: &dyn Fn(usize) -> bool| -> String {
                let mut d: Vec<f32> = (0..x.len()).filter(|&v| pick(v) && !c.band.contains(&(v as u32))).map(|v| col.query(x[v], 0.2).map_or(0.2, |h| h.signed_distance.abs())).collect();
                d.sort_by(|a, b| a.partial_cmp(b).unwrap());
                if d.is_empty() {
                    return "null".into();
                }
                let mean = d.iter().sum::<f32>() / d.len() as f32;
                format!("{{\"mean_mm\":{:.2},\"p95_mm\":{:.2},\"max_mm\":{:.2}}}", mean * 1e3, d[(d.len() * 95 / 100).min(d.len() - 1)] * 1e3, d[d.len() - 1] * 1e3)
            };
            let fr = |v: usize| c.front_vertex[v];
            let bk = |v: usize| !c.front_vertex[v];
            let all = |_: usize| true;
            format!(
                "{{\"target\":{:?},\"shaped\":{{\"all\":{},\"front\":{},\"other\":{}}},\"worn\":{{\"all\":{},\"front\":{},\"other\":{}}}}}",
                if given { "file" } else { "block" },
                stats(shaped, &all), stats(shaped, &fr), stats(shaped, &bk),
                stats(worn, &all), stats(worn, &fr), stats(worn, &bk)
            )
        }
        None => "null".into(),
    };
    let side = sidecar.map(|f| std::fs::read_to_string(f).expect("sidecar")).unwrap_or_else(|| "null".into());
    format!(
        "{{\"fit\":{{\"pattern_band\":{:.5},\"band_shaped\":{:.5},\"band_worn\":{:.5},\"band_worn_pct\":{:.2},\"crown_point_height_shaped\":{:.5},\"crown_point_height_worn\":{:.5},\"crown_height_asked\":{:.5},\"crown_height_measure\":{:.5},\"seams\":[{}],\"profile\":{},\"expected\":{}}}}}",
        m.pattern_circumference,
        band_len(shaped),
        band_len(worn),
        100.0 * (band_len(worn) / m.pattern_circumference - 1.0),
        crown_h(shaped),
        crown_h(worn),
        asked,
        m.crown_height,
        seams,
        profile,
        side.trim()
    )
}
