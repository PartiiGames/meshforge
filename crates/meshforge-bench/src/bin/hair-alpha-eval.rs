//! Hair-card alpha accuracy on several grooms at once (bench-blender/README.md
//! "Hair-card bake"): for each input, cards (default options) and the
//! default bake, then silhouette IoU of the finest level textured with the
//! bake at alpha cutoffs 1/255, 0.3 and 0.5, and coverage accuracy
//! (`silhouette::compare_opacity`: MAE and bias against the strands'
//! fractional coverage) beside the opaque-card and flat 50 % controls.
//!
//!   hair-alpha-eval [--res N] [--alpha union|coverage] [--geom]
//!                   [--min-width W] [--length-pct P] [--cards-per N]
//!                   [--fur [--cards C0,C1,..]] INPUT...
//!
//! `--geom`: card geometry instead (opaque cards, every level): IoU,
//! coverage (strand pixels the cards cover) and precision (card pixels
//! that are strand pixels). `--min-width`, `--length-pct`: those
//! `CardOptions`; `--cards-per N`: N strands per finest card (default 25,
//! the automatic count; levels a third and a ninth of it).
//!
//! `--fur`: cards against `hair_fur` on the same strands: every card
//! level opaque and the finest alpha-tested with the default bake (0.3),
//! then shells and shells + fins at the `hair_fur` command's defaults on
//! the groom's meshes (`scene.json` beside `groom.bin`), each with its
//! triangle count. `--cards`: also an explicit card count per level.
//!
//! INPUT: an `MFH1` groom (`meshforge hair-look` writes `<groom>/groom.bin`)
//! or `ball` (the hair_cards_50k strands). Prints one Markdown row and one
//! JSON line per input.

use meshforge::hair_cards::bake::{self, BakeOptions, CardAlpha, CardTextures};
use meshforge::hair_cards::{cards_from_strands, silhouette, synth, CardOptions, StrandsRef};
use meshforge::math::{Point3, Vec3};
use serde_json::json;

struct Input {
    name: String,
    /// The groom file's folder (hair-look writes `scene.json` and the
    /// meshes' OBJs beside `groom.bin`).
    dir: Option<std::path::PathBuf>,
    offsets: Vec<u32>,
    positions: Vec<Point3>,
    radius: Vec<[f32; 2]>,
    normals: Vec<Vec3>,
}

fn u32_at(b: &[u8], o: usize) -> Result<u32, String> {
    b.get(o..o + 4).map(|s| u32::from_le_bytes([s[0], s[1], s[2], s[3]])).ok_or_else(|| "truncated".to_string())
}

fn f32_at(b: &[u8], o: usize) -> Result<f32, String> {
    u32_at(b, o).map(f32::from_bits)
}

/// Reads an `MFH1` groom: strand and point counts, offsets, positions, one
/// radius per point (kept as root and tip radius per strand).
fn read_mfh1(path: &str) -> Result<Input, String> {
    let b = std::fs::read(path).map_err(|e| format!("{path}: {e}"))?;
    if b.get(0..4) != Some(b"MFH1") {
        return Err(format!("{path}: not an MFH1 groom"));
    }
    let (ns, np) = (u32_at(&b, 4)? as usize, u32_at(&b, 8)? as usize);
    let mut o = 12;
    let mut offsets = Vec::with_capacity(ns + 1);
    for _ in 0..=ns {
        offsets.push(u32_at(&b, o)?);
        o += 4;
    }
    let mut positions = Vec::with_capacity(np);
    for _ in 0..np {
        positions.push([f32_at(&b, o)?, f32_at(&b, o + 4)?, f32_at(&b, o + 8)?]);
        o += 12;
    }
    let mut pr = Vec::with_capacity(np);
    for _ in 0..np {
        pr.push(f32_at(&b, o)?);
        o += 4;
    }
    if offsets.last().copied() != Some(np as u32) || offsets.windows(2).any(|w| w[0] > w[1]) {
        return Err(format!("{path}: bad offsets"));
    }
    let radius = offsets
        .windows(2)
        .map(|w| if w[1] > w[0] { [pr[w[0] as usize], pr[w[1] as usize - 1]] } else { [0.0, 0.0] })
        .collect();
    let name = std::path::Path::new(path)
        .parent()
        .and_then(|p| p.file_name())
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_else(|| path.to_string());
    let dir = std::path::Path::new(path).parent().map(|p| p.to_path_buf());
    Ok(Input { name, dir, offsets, positions, radius, normals: Vec::new() })
}

fn main() {
    let mut res = 512u32;
    let mut alpha = CardAlpha::Union;
    let mut geom = false;
    let mut fur_mode = false;
    let mut explicit: Vec<u32> = Vec::new();
    let mut copts = CardOptions::default();
    let mut per: Option<f32> = None;
    let num = |v: Option<String>, what: &str| -> f32 { v.and_then(|x| x.parse().ok()).unwrap_or_else(|| fail(&format!("{what} needs a number"))) };
    let mut inputs = Vec::new();
    let mut it = std::env::args().skip(1);
    while let Some(a) = it.next() {
        match a.as_str() {
            "--res" => res = it.next().and_then(|v| v.parse().ok()).unwrap_or_else(|| fail("--res needs a number")),
            "--alpha" => {
                alpha = match it.next().as_deref() {
                    Some("union") => CardAlpha::Union,
                    Some("coverage") => CardAlpha::Coverage,
                    _ => fail("--alpha needs union or coverage"),
                }
            }
            "--geom" => geom = true,
            "--fur" => fur_mode = true,
            "--cards" => {
                explicit = it.next().map(|v| v.split(',').map(|x| x.parse().unwrap_or_else(|_| fail("--cards needs counts like 6000,2000,666"))).collect()).unwrap_or_else(|| fail("--cards needs counts"))
            }
            "--min-width" => copts.min_width = num(it.next(), "--min-width"),
            "--length-pct" => copts.length_percentile = num(it.next(), "--length-pct"),
            "--cards-per" => per = Some(num(it.next(), "--cards-per")),
            "ball" => {
                let (c, n) = synth::clumped_ball(50_000, 16, 800);
                inputs.push(Input { name: "ball".into(), dir: None, offsets: c.offsets, positions: c.positions, radius: c.width, normals: n });
            }
            p => inputs.push(read_mfh1(p).unwrap_or_else(|e| fail(&e))),
        }
    }
    if inputs.is_empty() {
        fail("usage: hair-alpha-eval [--res N] [--alpha union|coverage] INPUT...");
    }
    if fur_mode {
        fur_table(&inputs, res, &explicit);
        return;
    }
    if geom {
        println!("| input | strands | cards | IoU lod0 / 1 / 2 | coverage lod0 / 1 / 2 | precision lod0 / 1 / 2 |");
        println!("|---|---:|---|---|---|---|");
        let mut sums = [0.0f64; 3];
        for inp in &inputs {
            let s = StrandsRef { offsets: &inp.offsets, positions: &inp.positions, radius: &inp.radius, root_normals: &inp.normals };
            let mut o = copts.clone();
            if let Some(p) = per {
                let c0 = ((s.len() as f32 / p).ceil() as u32).clamp(1, 2000);
                o.cards = vec![c0, (c0 / 3).max(1), (c0 / 9).max(1)];
            }
            let h = cards_from_strands(s, &o).unwrap_or_else(|e| fail(&format!("{}: {e}", inp.name)));
            let q: Vec<silhouette::Silhouette> = h.lods.iter().map(|l| silhouette::compare(&s, l, res)).collect();
            // precision = I / C from IoU = I / U and coverage = I / S.
            let prec = |x: &silhouette::Silhouette| {
                let (i, c) = (x.mean_iou, x.mean_coverage);
                if i > 0.0 { c / (c / i - 1.0 + c) } else { 0.0 }
            };
            let f = |v: Vec<f32>| v.iter().map(|x| format!("{x:.3}")).collect::<Vec<_>>().join(" / ");
            println!(
                "| {} | {} | {} | {} | {} | {} |",
                inp.name, s.len(), h.report.cards.iter().map(|c| c.to_string()).collect::<Vec<_>>().join(" / "),
                f(q.iter().map(|x| x.mean_iou).collect()), f(q.iter().map(|x| x.mean_coverage).collect()), f(q.iter().map(prec).collect())
            );
            // Card shape spread per level (stderr): outliers show up as a
            // max far above the p99.
            for (li, l) in h.lods.iter().enumerate() {
                let mut w: Vec<f32> = l.cards.iter().map(|c| c.max_width).collect();
                w.sort_by(f32::total_cmp);
                let at = |q: f32| w[((w.len() - 1) as f32 * q) as usize];
                let area: f32 = l.cards.iter().map(|c| c.max_width * c.length).sum();
                let mut top: Vec<(f32, u32, f32, f32)> = l.cards.iter().map(|c| (c.max_width * c.length, c.strands, c.max_width, c.length)).collect();
                top.sort_by(|a, b| b.0.total_cmp(&a.0));
                top.truncate(3);
                // The largest card's members: root, tip and length.
                if let Some((ci, _)) = l.cards.iter().enumerate().max_by(|a, b| (a.1.max_width * a.1.length).total_cmp(&(b.1.max_width * b.1.length))) {
                    let mut m: Vec<String> = Vec::new();
                    for (si, &c) in l.strand_card.iter().enumerate() {
                        if c as usize == ci && m.len() < 12 {
                            let (a, b) = (s.offsets[si] as usize, s.offsets[si + 1] as usize);
                            let pts = &s.positions[a..b];
                            let len: f32 = pts.windows(2).map(|w| ((w[1][0] - w[0][0]).powi(2) + (w[1][1] - w[0][1]).powi(2) + (w[1][2] - w[0][2]).powi(2)).sqrt()).sum();
                            m.push(format!("root {:.3?} tip {:.3?} len {len:.3}", pts[0], pts[pts.len() - 1]));
                        }
                    }
                    let c = &l.cards[ci];
                    eprintln!("WORST {} lod{li} card {ci} strands {} len {:.4} width {:.4}: {}", inp.name, c.strands, c.length, c.max_width, m.join(" | "));
                }
                eprintln!(
                    "CARDS {} lod{li} tris {} width p50 {:.5} p90 {:.5} p99 {:.5} max {:.5} area {:.4} top(area,strands,width,len) {:?}",
                    inp.name, l.triangle_count(), at(0.5), at(0.9), at(0.99), at(1.0), area, top
                );
            }
            sums[0] += q[0].mean_iou as f64;
            sums[1] += q[0].mean_coverage as f64;
            sums[2] += prec(&q[0]) as f64;
        }
        let n = inputs.len() as f64;
        println!("| mean of {} lod0 | | | {:.3} | {:.3} | {:.3} |", inputs.len(), sums[0] / n, sums[1] / n, sums[2] / n);
        return;
    }
    let cuts = [1.0 / 255.0, 0.3, 0.5];
    println!("| input | strands | IoU ours 1/255 / 0.3 / 0.5 | IoU opaque | MAE ours (bias) | MAE opaque | MAE flat |");
    println!("|---|---:|---|---:|---|---:|---:|");
    let (mut sum_mae, mut sum_op, mut sum_flat) = (0.0f64, 0.0f64, 0.0f64);
    for inp in &inputs {
        let s = StrandsRef { offsets: &inp.offsets, positions: &inp.positions, radius: &inp.radius, root_normals: &inp.normals };
        let h = cards_from_strands(s, &CardOptions::default()).unwrap_or_else(|e| fail(&format!("{}: {e}", inp.name)));
        let tex = bake::bake(s, &[], &h, CardOptions::default().atlas_grid, &BakeOptions { alpha, ..Default::default() });
        let iou: Vec<f32> = cuts.iter().map(|&c| silhouette::compare_textured(&s, &h.lods[0], &tex, c, res).mean_iou).collect();
        let op = silhouette::compare_opacity(&s, &h.lods[0], Some(&tex), res);
        let ctl = silhouette::compare(&s, &h.lods[0], res);
        let cop = silhouette::compare_opacity(&s, &h.lods[0], None, res);
        let grey = CardTextures { width: 64, height: 32, alpha: vec![128; 64 * 32], ..Default::default() };
        let gop = silhouette::compare_opacity(&s, &h.lods[0], Some(&grey), res);
        sum_mae += op.mean_mae as f64;
        sum_op += cop.mean_mae as f64;
        sum_flat += gop.mean_mae as f64;
        println!(
            "| {} | {} | {:.3} / {:.3} / {:.3} | {:.3} | {:.3} ({:+.3}) | {:.3} | {:.3} |",
            inp.name, s.len(), iou[0], iou[1], iou[2], ctl.mean_iou, op.mean_mae, op.mean_bias, cop.mean_mae, gop.mean_mae
        );
        eprintln!(
            "{}",
            json!({ "input": inp.name, "strands": s.len(), "iou": iou, "iou_opaque": ctl.mean_iou,
                    "mae": op.mean_mae, "bias": op.mean_bias, "mae_opaque": cop.mean_mae, "mae_flat": gop.mean_mae })
        );
    }
    let n = inputs.len() as f64;
    println!(
        "| mean of {} | | | | {:.3} | {:.3} | {:.3} |",
        inputs.len(), sum_mae / n, sum_op / n, sum_flat / n
    );
}

/// Silhouette rows for one input: cards (every level, opaque, and the
/// finest level alpha-tested with the default bake at 0.3), then hair_fur
/// shells and fins at the command's defaults on the groom's own meshes
/// (from `scene.json`), with triangle counts.
fn fur_table(inputs: &[Input], res: u32, explicit: &[u32]) {
    use meshforge::hair_cards::fur::{self, FurOptions};
    println!("| input | geometry | triangles | IoU | coverage | precision |");
    println!("|---|---|---:|---:|---:|---:|");
    let prec = |i: f32, c: f32| if i > 0.0 { c / (c / i - 1.0 + c) } else { 0.0 };
    for inp in inputs {
        let s = StrandsRef { offsets: &inp.offsets, positions: &inp.positions, radius: &inp.radius, root_normals: &inp.normals };
        let row = |what: &str, tris: usize, q: &silhouette::Silhouette| {
            println!("| {} | {what} | {tris} | {:.3} | {:.3} | {:.3} |", inp.name, q.mean_iou, q.mean_coverage, prec(q.mean_iou, q.mean_coverage));
        };
        let mut sets: Vec<(String, CardOptions)> = vec![("cards (default)".into(), CardOptions::default())];
        if !explicit.is_empty() {
            let c = explicit.iter().map(|c| c.to_string()).collect::<Vec<_>>().join("/");
            sets.push((format!("cards {c}"), CardOptions { cards: explicit.to_vec(), ..Default::default() }));
        }
        for (label, o) in &sets {
            let h = cards_from_strands(s, o).unwrap_or_else(|e| fail(&format!("{}: {e}", inp.name)));
            for (li, l) in h.lods.iter().enumerate() {
                row(&format!("{label} lod{li}, opaque"), l.triangle_count(), &silhouette::compare(&s, l, res));
            }
            let tex = bake::bake(s, &[], &h, o.atlas_grid, &BakeOptions::default());
            row(&format!("{label} lod0, baked alpha at 0.3"), h.lods[0].triangle_count(), &silhouette::compare_textured(&s, &h.lods[0], &tex, 0.3, res));
        }
        let Some(dir) = &inp.dir else { continue };
        let Ok(sc) = std::fs::read(dir.join("scene.json")) else { continue };
        let sc: serde_json::Value = serde_json::from_slice(&sc).unwrap_or_else(|e| fail(&format!("{}: scene.json: {e}", inp.name)));
        let o = FurOptions::default();
        // The hair_fur command's default textures (size 256, density 0.5,
        // length_random 0.3, seed 0; fins 256 x 128 with 128 hairs).
        let alpha = |t: Vec<[u8; 4]>| t.iter().map(|p| p[3]).collect::<Vec<u8>>();
        let shell_a = alpha(fur::shell_texture(256, 0.5, 0.3, [0.35, 0.25, 0.15], 0));
        let fin_a = alpha(fur::fin_texture(256, 128, 128, [0.35, 0.25, 0.15], 0));
        let mut parts = Vec::new();
        for m in sc["meshes"].as_array().into_iter().flatten() {
            let f = dir.join(m["obj"].as_str().unwrap_or_else(|| fail("scene.json: mesh without obj")));
            let bytes = std::fs::read(&f).unwrap_or_else(|e| fail(&format!("{}: {e}", f.display())));
            let mesh = meshforge::io::obj::import_obj(&bytes).unwrap_or_else(|e| fail(&format!("{}: {e:?}", f.display())));
            let sh = fur::shells(&mesh, &o).unwrap_or_else(|e| fail(&e.to_string()));
            let fi = fur::fins(&mesh, &o).unwrap_or_else(|e| fail(&e.to_string()));
            parts.push((sh, fi));
        }
        if parts.is_empty() {
            continue;
        }
        let mut layers: Vec<silhouette::AlphaLayer> = Vec::new();
        let mut shell_tris = 0usize;
        for (sh, _) in &parts {
            shell_tris += sh.triangles.len() * sh.positions.len();
            for k in 0..sh.positions.len() {
                layers.push(silhouette::AlphaLayer { positions: &sh.positions[k], triangles: &sh.triangles, uvs: &sh.uvs, alpha: &shell_a, width: 256, height: 256, cutoff: sh.cutoffs[k], repeat: true });
            }
        }
        row(&format!("hair_fur shells ({} layers)", o.layers), shell_tris, &silhouette::compare_layers(&s, &layers, res));
        let mut fin_tris = 0usize;
        for (_, fi) in &parts {
            fin_tris += fi.triangles.len();
            layers.push(silhouette::AlphaLayer { positions: &fi.positions, triangles: &fi.triangles, uvs: &fi.uvs, alpha: &fin_a, width: 256, height: 128, cutoff: 0.3, repeat: true });
        }
        row(&format!("hair_fur shells + fins ({} layers)", o.layers), shell_tris + fin_tris, &silhouette::compare_layers(&s, &layers, res));
    }
}

fn fail(msg: &str) -> ! {
    eprintln!("hair-alpha-eval: {msg}");
    std::process::exit(2)
}
