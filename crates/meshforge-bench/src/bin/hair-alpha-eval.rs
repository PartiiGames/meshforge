//! Hair-card alpha accuracy on several grooms at once (bench-blender/README.md
//! "Hair-card bake"): for each input, cards (default options) and the
//! default bake, then silhouette IoU of the finest level textured with the
//! bake at alpha cutoffs 1/255, 0.3 and 0.5, and coverage accuracy
//! (`silhouette::compare_opacity`: MAE and bias against the strands'
//! fractional coverage) beside the opaque-card and flat 50 % controls.
//!
//!   hair-alpha-eval [--res N] [--alpha union|coverage] INPUT...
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
    Ok(Input { name, offsets, positions, radius, normals: Vec::new() })
}

fn main() {
    let mut res = 512u32;
    let mut alpha = CardAlpha::Union;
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
            "ball" => {
                let (c, n) = synth::clumped_ball(50_000, 16, 800);
                inputs.push(Input { name: "ball".into(), offsets: c.offsets, positions: c.positions, radius: c.width, normals: n });
            }
            p => inputs.push(read_mfh1(p).unwrap_or_else(|e| fail(&e))),
        }
    }
    if inputs.is_empty() {
        fail("usage: hair-alpha-eval [--res N] [--alpha union|coverage] INPUT...");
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

fn fail(msg: &str) -> ! {
    eprintln!("hair-alpha-eval: {msg}");
    std::process::exit(2)
}
