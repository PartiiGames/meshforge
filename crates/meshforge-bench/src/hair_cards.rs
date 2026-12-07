//! Hair-card cases of meshforge-bench: `hair_cards` (strands to clustered cards,
//! three levels of detail) and `hair_cards_bake` (the strands baked onto the
//! finest level's atlas, the cards built untimed; Blender bakes the same
//! strands onto the same cards, read from the input GLB that
//! `--write-inputs` writes with [`input_glb`]). The input strands come from
//! `meshforge::hair_cards::synth::clumped_ball` (`strands_ball`,
//! defined in words in bench-blender/README.md so Blender builds the same
//! strands); they are built before the clock starts.

use crate::{timed, u, Runner};
use meshforge::hair_cards::{bake, cards_from_strands, silhouette, synth, CardOptions, StrandsRef};
use serde_json::{json, Value};

/// Ops this module implements.
pub const OPS: &[&str] = &["hair_cards", "hair_cards_bake", "hair_fur"];

/// The last `hair_cards_bake` alpha map (width, height, coverage 0..1,
/// rows from the top), for `--mesh-out`.
static LAST_ALPHA: std::sync::Mutex<Option<(u32, u32, Vec<f32>)>> = std::sync::Mutex::new(None);

/// Builds the runner for `op`, or `None` when the op is not a hair op.
pub fn prepare(op: &str, p: &Value, input: &Value) -> Option<Result<(String, Runner), String>> {
    if !OPS.contains(&op) {
        return None;
    }
    Some(if op == "hair_cards_bake" {
        prepare_bake(p, input)
    } else if op == "hair_fur" {
        Ok(prepare_fur(p))
    } else {
        prepare_inner(p, input)
    })
}

/// `hair_fur`: shells and fins on the input mesh with their textures' texels
/// (what the `hair_fur` command builds, without its PNG encoding), timed
/// together. Blender's side of the
/// row grows real strands (Generate Hair Curves); quality compares our
/// alpha-tested layers' silhouette with those strands.
fn prepare_fur(p: &Value) -> (String, Runner) {
    use meshforge::hair_cards::fur;
    let o = meshforge_bench::fur::options(p);
    let p = p.clone();
    (
        "meshforge::hair_cards::fur::{shells, fins, shell_texture, fin_texture} (the hair_fur command's work without PNG encoding)".into(),
        Box::new(move |m| {
            let (t, r) = timed(|| -> Result<_, String> {
                let sh = fur::shells(&m, &o).map_err(|e| e.to_string())?;
                let fi = fur::fins(&m, &o).map_err(|e| e.to_string())?;
                let tex = meshforge_bench::fur::textures(&p);
                Ok((sh, fi, tex))
            });
            let (sh, fi, _) = r?;
            let extra = json!({
                "layers": o.layers, "shell_triangles": sh.triangles.len() * sh.positions.len(),
                "fin_triangles": fi.triangles.len(),
            });
            Ok((t, sh.mesh(), extra))
        }),
    )
}

/// The strands of a `strands_ball` input and their root normals.
fn strands_of(input: &Value) -> Result<(meshforge::strands::Curves, Vec<[f32; 3]>), String> {
    let ip = input.get("params").cloned().unwrap_or(json!({}));
    if input.get("generator").and_then(Value::as_str) != Some("strands_ball") {
        return Err("hair cards cases need input.generator strands_ball".into());
    }
    Ok(synth::clumped_ball(
        u(&ip, "strands")? as usize,
        u(&ip, "points")? as usize,
        u(&ip, "clumps")? as usize,
    ))
}

/// The cards of a `hair_cards_bake` case (default options: the same build
/// `hair_cards` times).
fn cards_of(c: &meshforge::strands::Curves, normals: &[[f32; 3]]) -> Result<meshforge::hair_cards::HairCards, String> {
    let s = StrandsRef {
        offsets: &c.offsets,
        positions: &c.positions,
        radius: &c.width,
        root_normals: normals,
    };
    cards_from_strands(s, &CardOptions::default()).map_err(|e| e.to_string())
}

/// `hair_cards_bake`'s input file: the finest level's cards (positions,
/// normals, atlas `uv0`) as GLB, for Blender to bake onto.
pub fn input_glb(case: &Value) -> Result<Vec<u8>, String> {
    let (c, n) = strands_of(&case["input"])?;
    let h = cards_of(&c, &n)?;
    let mesh = h.lods[0].to_mesh();
    meshforge::io::gltf::export_glb(&meshforge::Scene::from_mesh("cards", mesh)).map_err(|e| e.to_string())
}

/// Writes the last bake's coverage as `<case>.f32` (the bake rows' raw
/// format: width, height, channels as u32, then f32 values, then one mask
/// byte per texel, all 0 here).
pub fn dump(dir: &std::path::Path, name: &str) -> Result<(), String> {
    let last = LAST_ALPHA.lock().unwrap_or_else(|e| e.into_inner());
    let Some((w, h, a)) = last.as_ref() else {
        return Err("hair_cards_bake: no result to dump".into());
    };
    let mut b = Vec::with_capacity(12 + a.len() * 5);
    for v in [*w, *h, 1] {
        b.extend_from_slice(&v.to_le_bytes());
    }
    for v in a {
        b.extend_from_slice(&v.to_le_bytes());
    }
    b.resize(b.len() + a.len(), 0);
    std::fs::write(dir.join(format!("{name}.f32")), b).map_err(|e| format!("{}: {e}", dir.display()))
}

fn prepare_bake(p: &Value, input: &Value) -> Result<(String, Runner), String> {
    let (curves, normals) = strands_of(input)?;
    let h = cards_of(&curves, &normals)?;
    let size = match p.get("size").and_then(Value::as_array) {
        Some(a) if a.len() == 2 => [
            a[0].as_u64().ok_or("size")? as u32,
            a[1].as_u64().ok_or("size")? as u32,
        ],
        _ => [1024, 512],
    };
    let colors: Vec<[f32; 3]> = (0..curves.len()).map(|i| curves.color_of(i)).collect();
    let grid = CardOptions::default().atlas_grid;
    Ok((
        "meshforge::hair_cards::bake::bake (finest level; colour, flow, depth, root-tip, id and alpha maps; cards built untimed)".into(),
        Box::new(move |_| {
            let s = StrandsRef {
                offsets: &curves.offsets,
                positions: &curves.positions,
                radius: &curves.width,
                root_normals: &normals,
            };
            let bo = bake::BakeOptions {
                size,
                ..Default::default()
            };
            let (t, tex) = timed(|| bake::bake(s, &colors, &h, grid, &bo));
            let covered = tex.alpha.iter().filter(|&&a| a > 0).count();
            let extra = json!({
                "width": tex.width, "height": tex.height, "cards": h.report.cards[0],
                "covered_texels": covered,
                "mean_alpha": tex.alpha.iter().map(|&a| a as f64).sum::<f64>() / 255.0 / tex.alpha.len().max(1) as f64,
            });
            *LAST_ALPHA.lock().unwrap_or_else(|e| e.into_inner()) = Some((
                tex.width,
                tex.height,
                tex.alpha.iter().map(|&a| a as f32 / 255.0).collect(),
            ));
            Ok((t, h.lods[0].to_mesh(), extra))
        }),
    ))
}

fn prepare_inner(p: &Value, input: &Value) -> Result<(String, Runner), String> {
    let ip = input.get("params").cloned().unwrap_or(json!({}));
    if input.get("generator").and_then(Value::as_str) != Some("strands_ball") {
        return Err("hair_cards needs input.generator strands_ball".into());
    }
    let (n, pts, clumps) = (
        u(&ip, "strands")? as usize,
        u(&ip, "points")? as usize,
        u(&ip, "clumps")? as usize,
    );
    let (curves, normals) = synth::clumped_ball(n, pts, clumps);
    let mut o = CardOptions::default();
    if let Some(c) = p.get("cards").and_then(Value::as_array) {
        o.cards = c
            .iter()
            .filter_map(Value::as_u64)
            .map(|x| x as u32)
            .collect();
    }
    let sil_res = p
        .get("silhouette_res")
        .and_then(Value::as_u64)
        .unwrap_or(512) as u32;
    Ok((
        "meshforge::hair_cards::cards_from_strands".into(),
        Box::new(move |_| {
            let s = StrandsRef {
                offsets: &curves.offsets,
                positions: &curves.positions,
                radius: &curves.width,
                root_normals: &normals,
            };
            let (t, r) = timed(|| cards_from_strands(s, &o));
            let h = r.map_err(|e| e.to_string())?;
            let sil: Vec<Value> = h
                .lods
                .iter()
                .map(|l| {
                    let q = silhouette::compare(&s, l, sil_res);
                    json!({"iou": q.mean_iou, "coverage": q.mean_coverage, "iou_views": q.iou})
                })
                .collect();
            // Untimed here (the op row times the cards): the bake, its own
            // wall time, and the textured silhouette of the finest level.
            let colors: Vec<[f32; 3]> = (0..curves.len()).map(|i| curves.color_of(i)).collect();
            let bo = bake::BakeOptions::default();
            let t0 = std::time::Instant::now();
            let tex = bake::bake(s, &colors, &h, o.atlas_grid, &bo);
            let bake_ms = t0.elapsed().as_secs_f64() * 1000.0;
            let textured: Vec<Value> = [1.0 / 255.0, 0.5]
                .iter()
                .map(|&cut| {
                    let q = silhouette::compare_textured(&s, &h.lods[0], &tex, cut, sil_res);
                    json!({"cutoff": cut, "iou": q.mean_iou, "coverage": q.mean_coverage})
                })
                .collect();
            let extra = json!({
                "bake_ms": bake_ms, "bake_size": [tex.width, tex.height], "textured_lod0": textured,
                "strands": n, "points_per_strand": pts,
                "cards": h.report.cards, "triangles": h.report.triangles,
                "silhouette_res": sil_res, "silhouette": sil,
                "stage_ms": h.report.timings_ms.iter().map(|(k, v)| json!([k, v])).collect::<Vec<_>>(),
            });
            Ok((t, h.lods[0].to_mesh(), extra))
        }),
    ))
}
