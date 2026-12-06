//! `hair-ops`: runs meshforge's grooming steps (`meshforge::strands::groom`)
//! on a curve file, for the hair score's geometry comparison: the same input
//! curves go through Blender's bundled hair node groups
//! (`bench-hair-look/blender_hair_ops.py`) and the two results are compared
//! by `bench-hair-look/hair_metrics.py geom`.
//!
//! Input: an `MFH1` groom (`hair-look`) or an `MFHC` curve file (the bench's
//! result curves). Output: `MFHC`. Steps (JSON list, the same file the
//! Blender side reads): `{"op": "trim", "length": 0.2}`,
//! `{"op": "smooth", "iterations": 10, "weight": 0.5}`,
//! `{"op": "straighten", "amount": 0.5}`, `{"op": "frizz", "distance": 0.005}`,
//! `{"op": "curl", "radius": 0.01, "frequency": 10}`,
//! `{"op": "clump", "guide_distance": 0.02, "factor": 1}`.

use crate::error::{read_file, write_file, CliError, CliResult, Exit};
use crate::Out;
use meshforge::strands::{groom, Curves};
use serde_json::{json, Value};
use std::time::Instant;

fn bad(msg: impl Into<String>) -> CliError {
    CliError::new(Exit::Io, "parse", msg.into())
}

fn u32_at(b: &[u8], o: usize) -> CliResult<u32> {
    b.get(o..o + 4).map(|s| u32::from_le_bytes([s[0], s[1], s[2], s[3]])).ok_or_else(|| bad("truncated curve file"))
}

fn f32_at(b: &[u8], o: usize) -> CliResult<f32> {
    u32_at(b, o).map(f32::from_bits)
}

/// Reads an `MFH1` or `MFHC` file.
pub fn read_curves(path: &str) -> CliResult<Curves> {
    let raw = read_file(path)?;
    let b = raw.as_slice();
    let (n, np, mut o) = match b.get(0..4) {
        Some(b"MFH1") => (u32_at(b, 4)? as usize, u32_at(b, 8)? as usize, 12),
        Some(b"MFHC") => (u32_at(b, 8)? as usize, u32_at(b, 12)? as usize, 16),
        _ => return Err(bad(format!("{path}: not an MFH1/MFHC curve file"))),
    };
    if n > 50_000_000 || np > 200_000_000 || b.len() < o + 4 * (n + 1) + 12 * np {
        return Err(bad(format!("{path}: bad sizes")));
    }
    let mut c = Curves::new();
    c.offsets.clear();
    for i in 0..=n {
        c.offsets.push(u32_at(b, o + 4 * i)?);
    }
    o += 4 * (n + 1);
    if c.offsets[0] != 0 || c.offsets.windows(2).any(|w| w[1] < w[0]) || c.offsets[n] as usize != np {
        return Err(bad(format!("{path}: bad offsets")));
    }
    for i in 0..np {
        let p = [f32_at(b, o + 12 * i)?, f32_at(b, o + 12 * i + 4)?, f32_at(b, o + 12 * i + 8)?];
        if !p.iter().all(|v| v.is_finite()) {
            return Err(bad(format!("{path}: non-finite point")));
        }
        c.positions.push(p);
    }
    Ok(c)
}

fn write_mfhc(path: &str, c: &Curves) -> CliResult<()> {
    let n = c.offsets.len().saturating_sub(1);
    let mut v = Vec::with_capacity(16 + c.offsets.len() * 4 + c.positions.len() * 12);
    v.extend_from_slice(b"MFHC");
    for x in [1u32, n as u32, c.positions.len() as u32] {
        v.extend_from_slice(&x.to_le_bytes());
    }
    for o in &c.offsets {
        v.extend_from_slice(&o.to_le_bytes());
    }
    for p in &c.positions {
        for x in p {
            v.extend_from_slice(&x.to_le_bytes());
        }
    }
    write_file(path, &v)
}

fn num(s: &Value, k: &str, d: f64) -> f32 {
    s.get(k).and_then(Value::as_f64).unwrap_or(d) as f32
}

/// Guide maps the steps used (`guide index per strand`), for the Blender
/// side to use the same guides (its Clump / Curl groups take a Guide Index):
/// Blender's own guide selection is deterministic but not documented, so
/// without a shared map the two clump around different guides.
fn guide_map(c: &Curves, d: f32, seed: u32, maps: &mut Vec<Vec<u32>>) -> CliResult<(Vec<u32>, Vec<u32>)> {
    let (g, m) = groom::guide_map(c, d, seed).map_err(|x| CliError::new(Exit::Command, "hair_ops", format!("guide map: {x}")))?;
    maps.push(m.iter().map(|&k| g[k as usize]).collect());
    Ok((g, m))
}

fn step(c: &mut Curves, s: &Value, maps: &mut Vec<Vec<u32>>) -> CliResult<()> {
    let op = s.get("op").and_then(Value::as_str).unwrap_or("");
    let e = |x: meshforge::strands::StrandsError| CliError::new(Exit::Command, "hair_ops", format!("{op}: {x}"));
    let seed = s.get("seed").and_then(Value::as_u64).unwrap_or(7) as u32;
    match op {
        "trim" => groom::trim(c, &groom::TrimOptions { length: Some(num(s, "length", 0.1)), ..Default::default() }).map_err(e),
        "smooth" => groom::smooth(
            c,
            &groom::SmoothOptions {
                amount: num(s, "amount", 1.0),
                iterations: s.get("iterations").and_then(Value::as_u64).unwrap_or(10) as u32,
                weight: num(s, "weight", 0.5),
                preserve_length: true,
                ..Default::default()
            },
        )
        .map_err(e),
        "straighten" => groom::straighten(
            c,
            &groom::StraightenOptions { amount: num(s, "amount", 1.0), preserve_length: true, ..Default::default() },
        )
        .map_err(e),
        "frizz" => groom::frizz(
            c,
            &groom::FrizzOptions { distance: num(s, "distance", 0.01), shape: 0.5, cumulative: true, seed, ..Default::default() },
        )
        .map_err(e),
        "curl" => {
            // Blender's Curl defaults: Guide Distance 0.1, Subdivision 1,
            // Random Offset 0.25.
            let (g, m) = guide_map(c, num(s, "guide_distance", 0.1), seed, maps)?;
            let o = groom::CurlOptions {
                radius: num(s, "radius", 0.01),
                frequency: num(s, "frequency", 10.0),
                start: num(s, "start", 0.1),
                subdivision: s.get("subdivision").and_then(Value::as_u64).unwrap_or(1) as u32,
                random_offset: num(s, "random_offset", 0.25),
                seed,
                ..Default::default()
            };
            *c = groom::curl(c, &m, &g, &o).map_err(e)?;
            Ok(())
        }
        "clump" => {
            let (centres, map) = guide_map(c, num(s, "guide_distance", 0.02), seed, maps)?;
            let mut cs = Curves::new();
            for &ci in &centres {
                cs.positions.extend_from_slice(c.strand(ci as usize));
                cs.offsets.push(cs.positions.len() as u32);
            }
            groom::clump(c, &cs, &map, &groom::ClumpOptions { factor: num(s, "factor", 1.0), shape: 0.5, seed, ..Default::default() })
                .map_err(e)
        }
        other => Err(CliError::usage(format!("unknown hair step '{other}'")).hint("trim, smooth, straighten, frizz, curl, clump")),
    }
}

/// Runs the steps in `steps_path` on `input`, writes `output` (MFHC).
pub fn run(input: &str, steps_path: &str, output: &str) -> CliResult<Out> {
    let mut c = read_curves(input)?;
    let steps: Value = serde_json::from_slice(&read_file(steps_path)?).map_err(|e| bad(format!("{steps_path}: {e}")))?;
    let steps = steps.get("steps").cloned().unwrap_or(steps);
    let list = steps.as_array().ok_or_else(|| bad(format!("{steps_path}: expected a list of steps")))?;
    let t = Instant::now();
    let mut maps = Vec::new();
    for s in list {
        step(&mut c, s, &mut maps)?;
    }
    let ms = t.elapsed().as_secs_f64() * 1e3;
    write_mfhc(output, &c)?;
    if !maps.is_empty() {
        write_file(&format!("{output}.guides.json"), serde_json::to_string(&maps).unwrap_or_default().as_bytes())?;
    }
    let j = json!({"strands": c.len(), "points": c.positions.len(), "ms": (ms * 100.0).round() / 100.0, "steps": list.len()});
    Ok(Out { text: format!("{} strands, {} steps, {:.1} ms\n", c.len(), list.len(), ms), json: j })
}
