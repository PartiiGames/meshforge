//! Hair cases (`hair_generate`, `hair_interpolate`): strands on the case's
//! input surface (`meshforge::strands`). The timed region builds the
//! surface sampler from the mesh and makes the strands, as Blender's timed
//! region evaluates its hair node group on the surface. Output counts are
//! curve counts: `verts` = points, `edges` = segments, `faces` = strands.

use crate::{f, timed, Runner};
use meshforge::strands::{
    generate, interpolate, Curves, DistributeOptions, GenerateOptions, InterpolateOptions, Surface,
};
use meshforge_bench::curvefile::CurveFile;
use serde_json::{json, Value};
use std::path::Path;
use std::sync::Mutex;

pub const OPS: &[&str] = &["hair_generate", "hair_interpolate"];

/// The last result (strands, and for interpolate the guides) for the
/// untimed dump after the last repeat.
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
    }
}

pub fn prepare(op: &str, p: &Value) -> Option<Result<(String, Runner), String>> {
    if !OPS.contains(&op) {
        return None;
    }
    let p = p.clone();
    let seed = f(&p, "seed", 1.0) as u32;
    Some(Ok(match op {
        "hair_generate" => {
            let o = gen_opts(&p, f(&p, "count", 1000.0) as u32, seed);
            (
                "meshforge::strands::generate (Surface::new + stratified roots + strands)".into(),
                Box::new(move |m| {
                    LAST.lock().unwrap_or_else(|e| e.into_inner()).take();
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

fn file(c: &Curves) -> CurveFile {
    CurveFile {
        offsets: c.offsets.clone(),
        positions: c.positions.clone(),
    }
}

/// Writes `<case>.mfhc` (and `<case>.guides.mfhc`) for bench-quality.
pub fn dump(dir: &Path, name: &str) -> Result<(), String> {
    let last = LAST.lock().unwrap_or_else(|e| e.into_inner());
    let Some((c, g)) = last.as_ref() else {
        return Err("hair: no result to dump".into());
    };
    let io = |e: std::io::Error| format!("{}: {e}", dir.display());
    file(c).write(&dir.join(format!("{name}.mfhc"))).map_err(io)?;
    if let Some(g) = g {
        file(g).write(&dir.join(format!("{name}.guides.mfhc"))).map_err(io)?;
    }
    Ok(())
}
