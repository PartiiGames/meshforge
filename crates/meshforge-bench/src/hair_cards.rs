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
/// normals, atlas `uv0`) as GLB, for Blender to bake onto. With
/// `op_params.blender_cards_per_cell` k, only the cards our bake uses per
/// atlas cell, the first k of them (most strands first, the same choice as
/// [`bake::bake`] with `cards_per_cell` k): what a careful user would make
/// the active object, instead of every card that shares the cell.
pub fn input_glb(case: &Value) -> Result<Vec<u8>, String> {
    let (c, n) = strands_of(&case["input"])?;
    let h = cards_of(&c, &n)?;
    let mesh = match kept_cards(case, &c, &n, &h)? {
        None => h.lods[0].to_mesh(),
        Some(keep) => card_subset(&h.lods[0], &keep).to_mesh(),
    };
    meshforge::io::gltf::export_glb(&meshforge::Scene::from_mesh("cards", mesh)).map_err(|e| e.to_string())
}

/// With `op_params.blender_strands` "members" (and `blender_cards_per_cell`):
/// the strands those cards stand for, ascending, as little-endian u32
/// (`<case>.strands`): the only strands our bake draws, so Blender's
/// selected tubes are the same strands. `None` otherwise.
pub fn input_strands(case: &Value) -> Result<Option<Vec<u8>>, String> {
    if case["op_params"]["blender_strands"].as_str() != Some("members") {
        return Ok(None);
    }
    let (c, n) = strands_of(&case["input"])?;
    let h = cards_of(&c, &n)?;
    let keep = kept_cards(case, &c, &n, &h)?.ok_or("blender_strands \"members\" needs blender_cards_per_cell")?;
    let mut is_kept = vec![false; h.lods[0].cards.len()];
    for k in keep {
        is_kept[k] = true;
    }
    let mut b = Vec::new();
    for (si, &k) in h.lods[0].strand_card.iter().enumerate() {
        if is_kept.get(k as usize) == Some(&true) {
            b.extend_from_slice(&(si as u32).to_le_bytes());
        }
    }
    Ok(Some(b))
}

/// The finest-level cards our bake uses (ascending), with
/// `blender_cards_per_cell` k; `None` without it.
fn kept_cards(
    case: &Value,
    c: &meshforge::strands::Curves,
    n: &[[f32; 3]],
    h: &meshforge::hair_cards::HairCards,
) -> Result<Option<Vec<usize>>, String> {
    let p = &case["op_params"];
    let Some(v) = p.get("blender_cards_per_cell") else {
        return Ok(None);
    };
    let k = v
        .as_u64()
        .filter(|k| (1..=64).contains(k))
        .ok_or_else(|| format!("blender_cards_per_cell must be 1..=64, got {v}"))?;
    let s = StrandsRef {
        offsets: &c.offsets,
        positions: &c.positions,
        radius: &c.width,
        root_normals: n,
    };
    let bo = bake::BakeOptions {
        size: bake_size(p)?,
        cards_per_cell: k as u32,
        ..Default::default()
    };
    let tex = bake::bake(s, &[], h, CardOptions::default().atlas_grid, &bo);
    let mut keep: Vec<usize> = tex.cell_cards.iter().flatten().map(|&c| c as usize).collect();
    keep.sort_unstable();
    Ok(Some(keep))
}

/// The cards `keep` (ascending card indices) of `lod`, as their own level:
/// vertices, triangles and card records copied, `strand_card` empty.
pub fn card_subset(lod: &meshforge::hair_cards::CardLod, keep: &[usize]) -> meshforge::hair_cards::CardLod {
    let mut out = meshforge::hair_cards::CardLod::default();
    // Old first vertex -> new first vertex, per kept card.
    let mut remap = std::collections::HashMap::new();
    for &k in keep {
        let ci = &lod.cards[k];
        let (f, nv) = (ci.first_vertex as usize, 2 * ci.rows as usize);
        let nf = out.positions.len() as u32;
        remap.insert(ci.first_vertex, (nf, ci.first_vertex + nv as u32));
        out.positions.extend_from_slice(&lod.positions[f..f + nv]);
        out.normals.extend_from_slice(&lod.normals[f..f + nv]);
        out.tangents.extend_from_slice(&lod.tangents[f..f + nv]);
        out.uvs.extend_from_slice(&lod.uvs[f..f + nv]);
        let mut c = ci.clone();
        c.first_vertex = nf;
        out.cards.push(c);
    }
    // Each triangle belongs to the card owning its first vertex.
    let starts: Vec<u32> = lod.cards.iter().map(|c| c.first_vertex).collect();
    for t in &lod.triangles {
        let card = starts.partition_point(|&s| s <= t[0]) - 1;
        if let Some(&(nf, end)) = remap.get(&lod.cards[card].first_vertex) {
            let base = lod.cards[card].first_vertex;
            debug_assert!(t.iter().all(|&v| v >= base && v < end));
            out.triangles.push(t.map(|v| v - base + nf));
        }
    }
    out
}

fn bake_size(p: &Value) -> Result<[u32; 2], String> {
    Ok(match p.get("size").and_then(Value::as_array) {
        Some(a) if a.len() == 2 => [
            a[0].as_u64().ok_or("size")? as u32,
            a[1].as_u64().ok_or("size")? as u32,
        ],
        _ => [1024, 512],
    })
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
    let size = bake_size(p)?;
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
                // The op's output is a coverage map: both sides count its
                // texels (faces), not the card mesh (Blender may bake onto
                // a subset of the cards).
                "output_counts": { "verts": 0, "edges": 0, "faces": tex.width as u64 * tex.height as u64 },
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn kept_cards_are_the_bakes_cell_cards() {
        let case = json!({
            "input": { "generator": "strands_ball", "params": { "strands": 2000, "points": 8, "clumps": 40 } },
            "op_params": { "size": [256, 128], "blender_cards_per_cell": 1 },
        });
        let (c, n) = strands_of(&case["input"]).unwrap();
        let h = cards_of(&c, &n).unwrap();
        let keep = kept_cards(&case, &c, &n, &h).unwrap().unwrap();
        let s = StrandsRef {
            offsets: &c.offsets,
            positions: &c.positions,
            radius: &c.width,
            root_normals: &n,
        };
        let bo = bake::BakeOptions {
            size: [256, 128],
            cards_per_cell: 1,
            ..Default::default()
        };
        let tex = bake::bake(s, &[], &h, CardOptions::default().atlas_grid, &bo);
        let mut want: Vec<usize> = tex.cell_cards.iter().flatten().map(|&c| c as usize).collect();
        assert!(tex.cell_cards.iter().all(|c| c.len() <= 1));
        want.sort_unstable();
        assert!(!want.is_empty());
        assert_eq!(keep, want);
        // Each kept card is the cell's card with the most strands.
        for &k in &keep {
            let cell = h.lods[0].cards[k].cell;
            let most = h.lods[0].cards.iter().filter(|c| c.cell == cell).map(|c| c.strands).max().unwrap();
            assert_eq!(h.lods[0].cards[k].strands, most);
        }
        let bad = json!({ "input": case["input"].clone(), "op_params": { "blender_cards_per_cell": 0 } });
        assert!(kept_cards(&bad, &c, &n, &h).is_err());
        let members = json!({ "input": case["input"].clone(), "op_params": { "size": [256, 128], "blender_cards_per_cell": 1, "blender_strands": "members" } });
        let b = input_strands(&members).unwrap().unwrap();
        let ids: Vec<u32> = b.chunks(4).map(|w| u32::from_le_bytes([w[0], w[1], w[2], w[3]])).collect();
        let want_ids: Vec<u32> = (0..h.lods[0].strand_card.len() as u32)
            .filter(|&si| keep.contains(&(h.lods[0].strand_card[si as usize] as usize)))
            .collect();
        assert_eq!(ids, want_ids);
    }

    #[test]
    fn card_subset_keeps_whole_cards() {
        let (c, n) = synth::clumped_ball(400, 8, 20);
        let h = cards_of(&c, &n).unwrap();
        let lod = &h.lods[0];
        let all: Vec<usize> = (0..lod.cards.len()).collect();
        let same = card_subset(lod, &all);
        assert_eq!(same.positions, lod.positions);
        assert_eq!(same.uvs, lod.uvs);
        assert_eq!(same.triangles, lod.triangles);
        let keep: Vec<usize> = (0..lod.cards.len()).step_by(3).collect();
        let sub = card_subset(lod, &keep);
        assert_eq!(sub.cards.len(), keep.len());
        let tris: usize = keep.iter().map(|&k| 2 * (lod.cards[k].rows as usize - 1)).sum();
        assert_eq!(sub.triangles.len(), tris);
        let verts: usize = keep.iter().map(|&k| 2 * lod.cards[k].rows as usize).sum();
        assert_eq!(sub.positions.len(), verts);
        assert!(sub.triangles.iter().flatten().all(|&v| (v as usize) < verts));
        // The first kept card after the first: same UVs, rebased.
        let (k, nc) = (keep[1], &sub.cards[1]);
        let f = lod.cards[k].first_vertex as usize;
        assert_eq!(&sub.uvs[nc.first_vertex as usize..][..2 * nc.rows as usize], &lod.uvs[f..f + 2 * nc.rows as usize]);
    }
}

#[cfg(test)]
mod density_probe {
    use super::*;

    /// Local probe: IoU and opacity error of our bake on strands_ball 50k
    /// for alpha densities in MF_DENS (comma list). `cargo test --release
    /// -p meshforge-bench --bin meshforge-bench density_probe -- --ignored --nocapture`.
    #[test]
    #[ignore]
    fn density_probe() {
        let (c, n) = synth::clumped_ball(50000, 16, 800);
        let h = cards_of(&c, &n).unwrap();
        let s = StrandsRef {
            offsets: &c.offsets,
            positions: &c.positions,
            radius: &c.width,
            root_normals: &n,
        };
        let list = std::env::var("MF_DENS").unwrap_or_else(|_| "union,mean".into());
        for d in list.split(',') {
            let (alpha, k) = d.trim().split_once(':').unwrap_or((d.trim(), "6"));
            let bo = bake::BakeOptions {
                size: [1024, 512],
                card_alpha: if alpha == "union" { bake::CardAlpha::Union } else { bake::CardAlpha::Mean(alpha.trim_start_matches("mean").parse().unwrap_or(1.0)) },
                cards_per_cell: k.parse().unwrap(),
                ..Default::default()
            };
            let t0 = std::time::Instant::now();
            let tex = bake::bake(s, &[], &h, CardOptions::default().atlas_grid, &bo);
            let ms = t0.elapsed().as_secs_f64() * 1e3;
            let i1 = silhouette::compare_textured(&s, &h.lods[0], &tex, 1.0 / 255.0, 512).mean_iou;
            let i2 = silhouette::compare_textured(&s, &h.lods[0], &tex, 0.5, 512).mean_iou;
            let op = silhouette::compare_opacity(&s, &h.lods[0], Some(&tex), 512);
            let mean = tex.alpha.iter().map(|&a| a as f64).sum::<f64>() / 255.0 / tex.alpha.len() as f64;
            println!("DENS {d:10}  bake {ms:6.1} ms  IoU {i1:.4} / {i2:.4}  MAE {:.4} bias {:+.4}  mean_alpha {mean:.3}", op.mean_mae, op.mean_bias);
        }
    }
}
