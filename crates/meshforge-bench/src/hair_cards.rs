//! Hair-card cases of meshforge-bench: `hair_cards` (strands to clustered cards,
//! three levels of detail). The input strands come from
//! `meshforge::hair_cards::synth::clumped_ball` (`strands_ball`,
//! defined in words in bench-blender/README.md so Blender builds the same
//! strands); they are built before the clock starts.

use crate::{timed, u, Runner};
use meshforge::hair_cards::{bake, cards_from_strands, silhouette, synth, CardOptions, StrandsRef};
use serde_json::{json, Value};

/// Ops this module implements.
pub const OPS: &[&str] = &["hair_cards"];

/// Builds the runner for `op`, or `None` when the op is not a hair op.
pub fn prepare(op: &str, p: &Value, input: &Value) -> Option<Result<(String, Runner), String>> {
    if !OPS.contains(&op) {
        return None;
    }
    Some(prepare_inner(p, input))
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
