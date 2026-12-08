//! Hair cases (`hair_generate`, `hair_interpolate`): strands on the case's
//! input surface (`meshforge::strands`). The timed region builds the
//! surface sampler from the mesh and makes the strands, as Blender's timed
//! region evaluates its hair node group on the surface. Output counts are
//! curve counts: `verts` = points, `edges` = segments, `faces` = strands.

use crate::{f, timed, Runner};
use meshforge::strands::{
    generate, interpolate, Channel, Curves, DistributeOptions, GenerateOptions, InterpolateOptions, RootTexture,
    Surface,
};
use meshforge::io::image::Raster;
use std::sync::Arc;
use meshforge_bench::curvefile::CurveFile;
use serde_json::{json, Value};
use std::path::Path;
use std::sync::Mutex;

pub const OPS: &[&str] = &["hair_generate", "hair_interpolate", "hair_groom"];

/// The last result (strands, and the guides of interpolate or the input of
/// a groom) for the untimed dump after the last repeat.
static LAST: Mutex<Option<(Curves, Option<Curves>)>> = Mutex::new(None);

fn curve_counts(c: &Curves) -> Value {
    json!({ "verts": c.num_points(), "edges": c.num_points() - c.len(), "faces": c.len() })
}

fn gen_opts(p: &Value, count: u32, seed: u32) -> GenerateOptions {
    GenerateOptions {
        distribute: DistributeOptions {
            count: Some(count),
            seed,
            ..Default::default()
        },
        length: f(p, "length", 0.1) as f32,
        length_random: f(p, "length_random", 0.0) as f32,
        points: f(p, "points", 8.0) as u32,
        width: meshforge::strands::DEFAULT_WIDTH,
        length_map: Vec::new(),
        length_texture: None,
    }
}

pub fn prepare(op: &str, p: &Value) -> Option<Result<(String, Runner), String>> {
    if !OPS.contains(&op) {
        return None;
    }
    let p = p.clone();
    let seed = f(&p, "seed", 1.0) as u32;
    Some(Ok(match op {
        "hair_groom" => return Some(groom_runner(&p, seed)),
        "hair_generate" => {
            let mut o = gen_opts(&p, f(&p, "count", 1000.0) as u32, seed);
            let tex = p["density_texture"].as_str().map(str::to_string);
            if let Some(k) = &tex {
                if k != "u_wave" {
                    return Some(Err(format!("unknown density_texture {k}")));
                }
            }
            let map = p["density_map"].as_str().map(str::to_string);
            if let Some(k) = &map {
                if k != "half_y" {
                    return Some(Err(format!("unknown density_map {k}")));
                }
                // Painted map: the count is the unmasked target (Blender:
                // Density = count / area, scaled by the mask), so ask for
                // the same density over the weighted area.
                o.distribute.count = None;
            }
            (
                "meshforge::strands::generate (Surface::new + stratified roots + strands)".into(),
                Box::new(move |m: meshforge::Mesh| {
                    LAST.lock().unwrap_or_else(|e| e.into_inner()).take();
                    let mut o = o.clone();
                    if map.is_some() {
                        // Density map weights (untimed, like Blender's vertex group).
                        o.distribute.vertex_weight =
                            Some(m.positions().iter().map(|q| (0.5f32 + 0.5 * q[1]).clamp(0.0, 1.0)).collect());
                        o.distribute.density = (f(&p, "count", 1000.0) / unmasked_area(&m)) as f32;
                    }
                    if tex.is_some() {
                        // A texture density map: uv0 from the position
                        // (untimed, like Blender's UV layer); building the
                        // map's corner table and sampling it are timed.
                        let mut m = m;
                        set_u_wave_uvs(&mut m);
                        let (t, r) = timed(|| {
                            let t = RootTexture::new(&m, "uv0", Arc::new(u_wave()), Channel::Luma, false).map_err(|e| e.to_string())?;
                            let o = GenerateOptions {
                                distribute: DistributeOptions { density_texture: Some(t), ..o.distribute.clone() },
                                ..o.clone()
                            };
                            generate(&Surface::new(&m), &o).map_err(|e| e.to_string())
                        });
                        let c = r?;
                        let extra = json!({ "output_counts": curve_counts(&c) });
                        *LAST.lock().unwrap_or_else(|e| e.into_inner()) = Some((c, None));
                        return Ok((t, m, extra));
                    }
                    let (t, r) = timed(|| generate(&Surface::new(&m), &o));
                    let c = r.map_err(|e| e.to_string())?;
                    let extra = json!({ "output_counts": curve_counts(&c) });
                    *LAST.lock().unwrap_or_else(|e| e.into_inner()) = Some((c, None));
                    Ok((t, m, extra))
                }) as Runner,
            )
        }
        _ => {
            let go = gen_opts(&p, f(&p, "guides_count", 2000.0) as u32, seed);
            let io = InterpolateOptions {
                distribute: DistributeOptions {
                    count: Some(f(&p, "count", 10000.0) as u32),
                    seed: seed.wrapping_add(1),
                    ..Default::default()
                },
                guides: f(&p, "guides", 4.0) as u32,
                points: None,
                follow_normal: p["follow_normal"].as_bool().unwrap_or(true),
                part_by_islands: p["part_by_islands"].as_bool().unwrap_or(true),
            };
            (
                "meshforge::strands::interpolate (Surface::new + roots + k-nearest guide blend)".into(),
                Box::new(move |m| {
                    LAST.lock().unwrap_or_else(|e| e.into_inner()).take();
                    // Guides: untimed input, like Blender's applied guides.
                    let guides = generate(&Surface::new(&m), &go).map_err(|e| e.to_string())?;
                    let (t, r) = timed(|| interpolate(&guides, &Surface::new(&m), &io));
                    let c = r.map_err(|e| e.to_string())?;
                    let extra = json!({
                        "output_counts": curve_counts(&c),
                        "guides": guides.len(),
                    });
                    *LAST.lock().unwrap_or_else(|e| e.into_inner()) = Some((c, Some(guides)));
                    Ok((t, m, extra))
                }) as Runner,
            )
        }
    }))
}

/// The `u_wave` density texture (bench-blender/blender_bench.py builds the
/// same): 8 x 1 grey texels, bilinear, repeating.
fn u_wave() -> Raster {
    Raster { width: 8, height: 1, channels: 1, data: vec![0.0, 0.25, 0.5, 1.0, 1.0, 0.5, 0.25, 0.0] }
}

/// uv0 for the `u_wave` map: every corner gets u = atan2(z, x) / 2 pi + 0.5
/// of its vertex (v = 0.5).
fn set_u_wave_uvs(m: &mut meshforge::Mesh) {
    use meshforge::attr::{AttrDomain, AttrKind, UV0};
    let n = m.halfedge_slots();
    let uv: Vec<[f32; 2]> = (0..n)
        .map(|h| {
            let q = m.position(m.from_vertex(meshforge::HalfEdgeId::new(h as u32)));
            [((q[2] as f64).atan2(q[0] as f64) / std::f64::consts::TAU + 0.5) as f32, 0.5]
        })
        .collect();
    if m.attr(AttrDomain::Corner, UV0).is_none() {
        m.add_attr(AttrDomain::Corner, UV0, AttrKind::Vec2);
    }
    m.attr_mut(AttrDomain::Corner, UV0).and_then(|a| a.as_vec2_mut()).expect("uv0").copy_from_slice(&uv);
}

/// Surface area of `m` (all faces).
fn unmasked_area(m: &meshforge::Mesh) -> f64 {
    let s = Surface::new(m);
    (0..s.tris.len()).map(|t| s.tri_area(t) as f64).sum()
}

fn file(c: &Curves) -> CurveFile {
    CurveFile {
        offsets: c.offsets.clone(),
        positions: c.positions.clone(),
    }
}

/// Writes `<case>.mfhc` (and `<case>.guides.mfhc` / `<case>.input.mfhc`)
/// for bench-quality.
pub fn dump(dir: &Path, name: &str, op: &str) -> Result<(), String> {
    let last = LAST.lock().unwrap_or_else(|e| e.into_inner());
    let Some((c, g)) = last.as_ref() else {
        return Err("hair: no result to dump".into());
    };
    let io = |e: std::io::Error| format!("{}: {e}", dir.display());
    file(c).write(&dir.join(format!("{name}.mfhc"))).map_err(io)?;
    if let Some(g) = g {
        // Interpolate: its guides; groom: its input strands.
        let suffix = if op == "hair_interpolate" { "guides" } else { "input" };
        file(g).write(&dir.join(format!("{name}.{suffix}.mfhc"))).map_err(io)?;
    }
    Ok(())
}

/// `hair_groom`: `op_params.input` makes the strands (untimed: generate,
/// then an optional `frizz` distance), `op_params.steps` are the timed
/// grooming ops in order: `trim {length}`, `smooth {iterations, weight}`,
/// `straighten {amount}`, `clump {guide_distance, factor}`,
/// `frizz {distance}`.
fn groom_runner(p: &Value, seed: u32) -> Result<(String, Runner), String> {
    use meshforge::strands::groom::*;
    let inp = &p["input"];
    let go = gen_opts(inp, f(inp, "count", 1000.0) as u32, seed);
    let pre_frizz = f(inp, "frizz", 0.0) as f32;
    let steps = p["steps"].as_array().ok_or("hair_groom: steps missing")?.clone();
    let mut names = Vec::new();
    for st in &steps {
        let n = st["op"].as_str().ok_or("hair_groom: step without op")?;
        if !["trim", "smooth", "straighten", "clump", "frizz"].contains(&n) {
            return Err(format!("hair_groom: unknown step {n}"));
        }
        names.push(n.to_string());
    }
    let run_steps = move |c: &mut Curves| -> Result<(), String> {
        let e = |x: meshforge::strands::StrandsError| x.to_string();
        for st in &steps {
            match st["op"].as_str().unwrap_or("") {
                "trim" => trim(c, &TrimOptions { length: Some(f(st, "length", 0.05) as f32), ..Default::default() }).map_err(e)?,
                "smooth" => smooth(
                    c,
                    &SmoothOptions {
                        iterations: f(st, "iterations", 10.0) as u32,
                        weight: f(st, "weight", 0.5) as f32,
                        ..Default::default()
                    },
                )
                .map_err(e)?,
                "straighten" => straighten(c, &StraightenOptions { amount: f(st, "amount", 1.0) as f32, ..Default::default() }).map_err(e)?,
                "clump" => {
                    let (centres, map) = clump_centres(c, f(st, "guide_distance", 0.1) as f32, 0).map_err(e)?;
                    let mut cs = Curves::new();
                    for &ci in &centres {
                        cs.positions.extend_from_slice(c.strand(ci as usize));
                        cs.offsets.push(cs.positions.len() as u32);
                    }
                    clump(c, &cs, &map, &ClumpOptions { factor: f(st, "factor", 1.0) as f32, ..Default::default() }).map_err(e)?
                }
                _ => frizz(c, &FrizzOptions { distance: f(st, "distance", 0.01) as f32, seed: 7, ..Default::default() }).map_err(e)?,
            }
        }
        Ok(())
    };
    Ok((
        format!("meshforge::strands::groom ({})", names.join(" + ")),
        Box::new(move |m| {
            LAST.lock().unwrap_or_else(|e| e.into_inner()).take();
            let mut c = generate(&Surface::new(&m), &go).map_err(|e| e.to_string())?;
            if pre_frizz > 0.0 {
                frizz(&mut c, &FrizzOptions { distance: pre_frizz, seed: 3, ..Default::default() }).map_err(|e| e.to_string())?;
            }
            let input = c.clone();
            let (t, r) = timed(|| run_steps(&mut c));
            r?;
            let extra = json!({ "output_counts": curve_counts(&c) });
            *LAST.lock().unwrap_or_else(|e| e.into_inner()) = Some((c, Some(input)));
            Ok((t, m, extra))
        }) as Runner,
    ))
}
