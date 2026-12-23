//! Quality of the `cloth` cases (bench-quality): each tool's final cloth
//! judged on its own, then the two side by side.
//!
//! Per side (results that are not finite are judged before anything is
//! measured: ours "worse", Blender's alone "invalid"): pins exact (pinned vertices
//! where they started), penetrations (cloth vertices behind a collider's
//! surface by signed distance: count and deepest), self-intersecting
//! triangle pairs (`ops::self_intersections`), edge strain against the
//! input's rest lengths (max, p95, mean of |l/l0 - 1|), and for the Cusick
//! case the drape coefficient and node count. With `quality.converged`
//! each tool also dumped a run at 4x its own steps (`<case>.reference.mfbq`
//! in its folder): its result against that (Hausdorff and mean distance,
//! drape coefficient) says how converged it is. Each side's last frames
//! (`<case>.tail.f32`, when written) give the mean crossing pairs over
//! them, reported next to the end frame's count (not judged).
//!
//! Verdict: "no worse" when ours has its pins exact, has no more
//! penetrations or self-intersections than Blender's, and its p95 strain is
//! no worse than Blender's (or under 1 %); otherwise "worse", with the
//! reasons. The shapes of the two drapes are reported (Hausdorff / mean in %
//! of Blender's bounding-box diagonal) but not judged: two solvers with
//! different stiffness models settle into different folds.

use meshforge::ops::decimate::quality::{compare, QualityOptions};
use meshforge::ops::fit::{poke_through, FitTarget, PokeOptions};
use meshforge::ops::self_intersections;
use meshforge::{Mesh, Point3};
use meshforge_bench::meshfile::MeshFile;
use serde_json::{json, Value};
use std::path::Path;

fn mesh_of(f: &MeshFile) -> Result<Mesh, String> {
    f.to_mesh(&f.pos)
}

/// Drape coefficient and node count of a Cusick test (ISO 9073-9): the
/// cloth's shadow on the xy plane, rasterised at 0.5 mm.
pub fn cusick(pos: &[Point3], f: &MeshFile, sample_r: f64, pedestal_r: f64) -> (f64, usize, f64, f64) {
    let px = 0.0005f64;
    let half = (sample_r * 1.1 / px).ceil() as i64;
    let n = (2 * half + 1) as usize;
    let mut cov = vec![false; n * n];
    let to = |x: f64| x / px + half as f64;
    for face in f.faces() {
        for k in 1..face.len() - 1 {
            let t = [face[0], face[k], face[k + 1]].map(|i| {
                let p = pos[i as usize];
                (to(p[0] as f64), to(p[1] as f64))
            });
            let (x0, x1) = (
                t.iter()
                    .map(|p| p.0)
                    .fold(f64::INFINITY, f64::min)
                    .floor()
                    .max(0.0) as usize,
                t.iter()
                    .map(|p| p.0)
                    .fold(f64::NEG_INFINITY, f64::max)
                    .ceil()
                    .min((n - 1) as f64) as usize,
            );
            let (y0, y1) = (
                t.iter()
                    .map(|p| p.1)
                    .fold(f64::INFINITY, f64::min)
                    .floor()
                    .max(0.0) as usize,
                t.iter()
                    .map(|p| p.1)
                    .fold(f64::NEG_INFINITY, f64::max)
                    .ceil()
                    .min((n - 1) as f64) as usize,
            );
            let e = |a: (f64, f64), b: (f64, f64), x: f64, y: f64| {
                (b.0 - a.0) * (y - a.1) - (b.1 - a.1) * (x - a.0)
            };
            let area = e(t[0], t[1], t[2].0, t[2].1);
            if area == 0.0 {
                continue;
            }
            for y in y0..=y1 {
                for x in x0..=x1 {
                    let (cx, cy) = (x as f64 + 0.5, y as f64 + 0.5);
                    let w = [
                        e(t[1], t[2], cx, cy),
                        e(t[2], t[0], cx, cy),
                        e(t[0], t[1], cx, cy),
                    ];
                    if w.iter().all(|&v| v * area >= 0.0) {
                        cov[y * n + x] = true;
                    }
                }
            }
        }
    }
    let shadow = cov.iter().filter(|&&c| c).count() as f64 * px * px;
    let pi = std::f64::consts::PI;
    let (a_s, a_p) = (pi * sample_r * sample_r, pi * pedestal_r * pedestal_r);
    let dc = (shadow - a_p) / (a_s - a_p);
    // Outline radius every degree; nodes = local maxima of the smoothed
    // outline that stand at least 3 mm above the lowest point within 20°.
    let rays: Vec<f64> = (0..360)
        .map(|d| {
            let a = (d as f64).to_radians();
            let mut last = 0.0;
            let mut r = 0.0;
            while r < sample_r * 1.1 {
                let x = to(r * a.cos()) as i64;
                let y = to(r * a.sin()) as i64;
                if x >= 0
                    && y >= 0
                    && (x as usize) < n
                    && (y as usize) < n
                    && cov[y as usize * n + x as usize]
                {
                    last = r;
                }
                r += px * 0.5;
            }
            last
        })
        .collect();
    let sm: Vec<f64> = (0..360)
        .map(|i| (0..5).map(|k| rays[(i + 358 + k) % 360]).sum::<f64>() / 5.0)
        .collect();
    let mut nodes = 0;
    for i in 0..360 {
        let win = |w: usize| (1..=w).flat_map(move |k| [(i + k) % 360, (i + 360 - k) % 360]);
        let is_max = win(10).all(|j| sm[i] > sm[j] || (sm[i] == sm[j] && i < j));
        let low = win(20).map(|j| sm[j]).fold(f64::INFINITY, f64::min);
        if is_max && sm[i] - low >= 0.003 {
            nodes += 1;
        }
    }
    // Fold depth: the outline's deepest fold, each degree's smoothed
    // radius against the lowest within 20° (a smooth rim: ~0).
    let depth = (0..360)
        .map(|i| {
            let lo = (1..=20)
                .flat_map(|k| [sm[(i + k) % 360], sm[(i + 360 - k) % 360]])
                .fold(sm[i], f64::min);
            sm[i] - lo
        })
        .fold(0.0, f64::max);
    (dc, nodes, shadow, depth)
}

struct Side {
    json: Value,
    pins_moved: usize,
    penetrations: usize,
    self_x: usize,
    p95: f64,
    /// p95 of compression (`max(0, 1 - l/l0)` over the edges).
    comp95: f64,
    dc: Option<f64>,
    /// Cusick nodes and fold depth (m).
    nodes: Option<usize>,
    fold: Option<f64>,
    /// Hausdorff distance to its own converged run (fraction of the
    /// bounding diagonal), when there is one.
    vs_ref: Option<f64>,
    /// With `quality.body_crossings`: cloth/collider triangle pairs that
    /// pass through each other (`ops::fit::poke_through`, summed over the
    /// colliders), and whether every pair was tested.
    body_x: Option<(usize, bool)>,
    /// With `quality.layers`: the show-through share ([`show_through`]).
    show: Option<f64>,
}

#[allow(clippy::too_many_arguments)]
fn side(
    f: &MeshFile,
    input: &MeshFile,
    colliders: &[FitTarget],
    layer: Option<&FitTarget>,
    pins: &[u32],
    case: &Value,
    reference: Option<&MeshFile>,
    samples: usize,
) -> Result<Side, String> {
    // `cloth_case` measures finite results only (its early return).
    same_topology(f, input)?;
    let pins_moved = pins
        .iter()
        .filter(|&&p| f.pos.get(p as usize) != input.pos.get(p as usize))
        .count();
    let mut pen = 0usize;
    let mut depth = 0f64;
    {
        for p in &f.pos {
            let mut d = 0f64;
            for c in colliders {
                if let Some((s, _)) = c.signed_distance(*p) {
                    if s < 0.0 {
                        d = d.max(-s as f64);
                    }
                }
            }
            if d > 0.0 {
                pen += 1;
                depth = depth.max(d);
            }
        }
    }
    let m = mesh_of(f)?;
    let si = self_intersections(&m, usize::MAX);
    let body_x = (case["quality"]["body_crossings"].as_bool() == Some(true)).then(|| {
        let mut n = 0usize;
        let mut complete = true;
        for c in colliders {
            let r = poke_through(&m, c, &PokeOptions::default());
            n += r.crossings;
            complete &= r.complete;
        }
        (n, complete)
    });
    let clearance = case["op_params"]["thickness"].as_f64().unwrap_or(0.005) as f32;
    let show = match (layer, colliders.first()) {
        (Some(l), Some(body)) => Some(show_through(&f.pos, &m.to_triangles(), body, l, clearance)),
        _ => None,
    };
    // Strain on the input's polygon edges.
    let mut edges: Vec<(u32, u32)> = f
        .faces()
        .flat_map(|fc| {
            (0..fc.len()).map(move |k| {
                let (a, b) = (fc[k], fc[(k + 1) % fc.len()]);
                (a.min(b), a.max(b))
            })
        })
        .collect();
    edges.sort_unstable();
    edges.dedup();
    let len = |p: &[Point3], a: u32, b: u32| {
        let (x, y) = (p[a as usize], p[b as usize]);
        (0..3)
            .map(|k| ((x[k] - y[k]) as f64).powi(2))
            .sum::<f64>()
            .sqrt()
    };
    let mut strain: Vec<f64> = edges
        .iter()
        .filter_map(|&(a, b)| {
            let l0 = len(&input.pos, a, b);
            (l0 > 0.0).then(|| (len(&f.pos, a, b) / l0 - 1.0).abs())
        })
        .collect();
    strain.sort_unstable_by(f64::total_cmp);
    let pct = |q: f64| {
        strain
            .get(((strain.len().max(1) - 1) as f64 * q).round() as usize)
            .copied()
            .unwrap_or(0.0)
    };
    let p95 = pct(0.95);
    let mean = strain.iter().sum::<f64>() / strain.len().max(1) as f64;
    let mut comp: Vec<f64> = edges
        .iter()
        .filter_map(|&(a, b)| {
            let l0 = len(&input.pos, a, b);
            (l0 > 0.0).then(|| (1.0 - len(&f.pos, a, b) / l0).max(0.0))
        })
        .collect();
    comp.sort_unstable_by(f64::total_cmp);
    let comp95 = comp
        .get(((comp.len().max(1) - 1) as f64 * 0.95).round() as usize)
        .copied()
        .unwrap_or(0.0);
    let mut json = json!({
        "stable": true,
        "pins_moved": pins_moved,
        "penetrations": pen,
        "max_penetration": depth,
        "self_intersections": si.count,
        "body_crossings": body_x.map(|(n, c)| json!({ "pairs": n, "complete": c })),
        "show_through": show,
        "strain": { "max": strain.last().copied().unwrap_or(0.0), "p95": p95, "mean": mean, "compression_p95": comp95 },
    });
    let mut dc = None;
    let (mut nodes_o, mut fold_o) = (None, None);
    if let Some(c) = case["quality"].get("cusick") {
        let (sr, pr) = (
            c["sample_radius"].as_f64().unwrap_or(0.15),
            c["pedestal_radius"].as_f64().unwrap_or(0.09),
        );
        let (d, nodes, shadow, fold) = cusick(&f.pos, f, sr, pr);
        dc = Some(d);
        nodes_o = Some(nodes);
        fold_o = Some(fold);
        json["cusick"] = json!({ "drape_coefficient": d, "nodes": nodes, "shadow_m2": shadow, "fold_depth_m": fold });
        if let Some(r) = reference.filter(|r| r.pos.iter().flatten().all(|c| c.is_finite())) {
            let (dr, nr, _, fr) = cusick(&r.pos, r, sr, pr);
            json["cusick"]["reference"] = json!({ "drape_coefficient": dr, "nodes": nr, "fold_depth_m": fr });
        }
    }
    let mut vs_ref = None;
    if let Some(r) = reference {
        if r.pos.iter().flatten().all(|c| c.is_finite()) {
            let q = compare(
                &mesh_of(r)?,
                &m,
                &QualityOptions {
                    samples,
                    ..Default::default()
                },
            );
            vs_ref = Some(q.hausdorff as f64);
            json["vs_own_converged"] = json!({
                "hausdorff_pct": q.hausdorff as f64 * 100.0,
                "mean_pct": q.mean as f64 * 100.0,
            });
        } else {
            // The converged run blew up: judged in `converged_checks`
            // (ours: worse; Blender's: invalid).
            vs_ref = Some(f64::NAN);
            json["vs_own_converged"] = json!({ "hausdorff_pct": null, "finite": false });
        }
    }
    Ok(Side {
        json,
        pins_moved,
        penetrations: pen,
        self_x: si.count,
        p95,
        comp95,
        dc,
        nodes: nodes_o,
        fold: fold_o,
        vs_ref,
        body_x,
        show,
    })
}

/// A result dump against the case's input: same vertex count, faces and
/// corners, or the dump is broken (an error, never a verdict).
fn same_topology(f: &MeshFile, input: &MeshFile) -> Result<(), String> {
    if f.pos.len() != input.pos.len() || f.sizes != input.sizes || f.corners != input.corners {
        return Err("result topology differs from the input".into());
    }
    Ok(())
}

/// The converged-run checks: (our failures, reasons the row is invalid).
/// Our converged run blowing up (its distance not finite) is our failure
/// ("worse"). A side more than the shape itself (Hausdorff over 100 % of
/// the diagonal) from its own converged run did not drape (fell through or
/// slid off), and Blender's converged run blowing up leaves nothing to
/// judge ours by: both make the row "invalid".
fn converged_checks(sm: &Side, sb: &Side) -> (Vec<String>, Vec<String>) {
    let (mut ours, mut invalid) = (Vec::new(), Vec::new());
    for (who, s, mine) in [("ours", sm, true), ("Blender's", sb, false)] {
        match s.vs_ref {
            Some(h) if !h.is_finite() => {
                let m = format!("{who} converged run is not finite (it blew up)");
                if mine {
                    ours.push(m);
                } else {
                    invalid.push(m);
                }
            }
            Some(h) if h > 1.0 => invalid.push(format!(
                "{who} run is {:.0}% (Hausdorff) from its own converged run: it did not drape",
                h * 100.0
            )),
            _ => {}
        }
    }
    (ours, invalid)
}

/// The cloth case: (metrics, summary, verdict, notes).
pub fn cloth_case(
    case: &Value,
    dir: &Path,
    input: &MeshFile,
    b: &MeshFile,
    m: &MeshFile,
    samples: usize,
) -> Result<(Value, String, String, Vec<String>), String> {
    let name = case["name"].as_str().unwrap_or("?");
    // A broken dump is an error, whatever its values.
    same_topology(m, input).map_err(|e| format!("ours: {e}"))?;
    same_topology(b, input).map_err(|e| format!("Blender's: {e}"))?;
    // A result that is not finite cannot be measured (no mesh, no strain).
    // Ours is our failure ("worse", Blender's finite or not); Blender's alone
    // leaves nothing to compare against ("invalid").
    let finite = |f: &MeshFile| f.pos.iter().flatten().all(|c| c.is_finite());
    let (fm, fb) = (finite(m), finite(b));
    if !fm || !fb {
        let mut notes = Vec::new();
        if !fb {
            notes.push("Blender's result is not finite: nothing to compare against".to_string());
        }
        if !fm {
            notes.push("our result is not finite".to_string());
        }
        let verdict = if !fm { "worse" } else { "invalid" };
        let metrics = json!({ "meshforge": { "stable": fm }, "blender": { "stable": fb } });
        let summary = format!("stable {fm} / {fb} (ours / Blender)");
        return Ok((metrics, summary, verdict.to_string(), notes));
    }
    let mdir = dir.join("meshes/meshforge");
    let bdir = dir.join("meshes/blender");
    let mut colliders = Vec::new();
    for k in 0.. {
        let p = mdir.join(format!("{name}.collider{k}.mfbq"));
        if !p.exists() {
            break;
        }
        let f = MeshFile::read(&p).map_err(|e| format!("{}: {e}", p.display()))?;
        colliders.push(FitTarget::new(&mesh_of(&f)?).ok_or("collider has no faces")?);
    }
    let want = case["op_params"]["colliders"]
        .as_array()
        .map_or(0, |a| a.len());
    if colliders.len() != want {
        return Err(format!(
            "{want} colliders in the case, {} dumped",
            colliders.len()
        ));
    }
    let pins: Vec<u32> = match &case["op_params"]["pins"] {
        Value::Array(a) => a.iter().filter_map(|v| v.as_u64().map(|x| x as u32)).collect(),
        Value::Object(o) => {
            let r = o.get("radius_xy").and_then(Value::as_f64).unwrap_or(0.0);
            let r2 = r * r * (1.0 + 1e-6);
            (0..input.pos.len() as u32)
                .filter(|&i| {
                    let q = input.pos[i as usize];
                    (q[0] as f64).powi(2) + (q[1] as f64).powi(2) <= r2
                })
                .collect()
        }
        _ => Vec::new(),
    };
    let read_ref = |d: &Path| -> Result<Option<MeshFile>, String> {
        let p = d.join(format!("{name}.reference.mfbq"));
        if p.exists() {
            MeshFile::read(&p)
                .map(Some)
                .map_err(|e| format!("{}: {e}", p.display()))
        } else if case["quality"]["converged"].as_bool() == Some(true) {
            // The case asks for a converged run: without it the "did not
            // drape" check would be skipped silently.
            Err(format!("{}: missing (quality.converged is set)", p.display()))
        } else {
            Ok(None)
        }
    };
    let (rb, rm) = (read_ref(&bdir)?, read_ref(&mdir)?);
    let layer = layer_target(case)?;
    let sb = side(b, input, &colliders, layer.as_ref(), &pins, case, rb.as_ref(), samples)?;
    let sm = side(m, input, &colliders, layer.as_ref(), &pins, case, rm.as_ref(), samples)?;
    // Crossing pairs over each side's last frames (`<case>.tail.f32`):
    // the end frame's count alone jumps by 2x while folds slide.
    let (tb, tm) = (tail_crossings(&bdir, name, b)?, tail_crossings(&mdir, name, m)?);
    // Sag of a run of vertices between two pins (the hang's top edge):
    // the largest distance from the line through its ends, over the span.
    let sag_q = &case["quality"]["sag"];
    let sag = |f: &MeshFile| -> Option<f64> {
        let (a, z) = (sag_q["from"].as_u64()? as usize, sag_q["to"].as_u64()? as usize);
        let row = f.pos.get(a..=z)?;
        Some(row_sag(row))
    };
    let (sag_m, sag_b) = (sag(m), sag(b));
    let shape = compare(
        &mesh_of(b)?,
        &mesh_of(m)?,
        &QualityOptions {
            samples,
            ..Default::default()
        },
    );
    let mut notes = Vec::new();
    let mut worse = Vec::new();
    if sm.pins_moved > 0 {
        worse.push(format!("{} of our pins moved", sm.pins_moved));
    }
    if sm.penetrations > sb.penetrations {
        worse.push(format!(
            "penetrations {} vs Blender's {}",
            sm.penetrations, sb.penetrations
        ));
    }
    if sm.self_x > sb.self_x {
        worse.push(format!(
            "self-intersecting pairs {} vs Blender's {}",
            sm.self_x, sb.self_x
        ));
    }
    if let (Some((a, ca)), Some((b, cb))) = (sm.body_x, sb.body_x) {
        if a > b {
            worse.push(format!("cloth/collider crossing pairs {a} vs Blender's {b}"));
        }
        if !ca || !cb {
            notes.push("cloth/collider crossing count hit its test cap: a lower bound".into());
        }
    }
    if sm.comp95 > sb.comp95.max(0.01) {
        worse.push(format!(
            "p95 compression {:.2}% vs Blender's {:.2}% (a rim that compresses instead of folding)",
            sm.comp95 * 100.0,
            sb.comp95 * 100.0
        ));
    }
    if let Some(c) = case["quality"].get("cusick") {
        if let (Some(max), Some(a), Some(b)) = (c["max_node_diff"].as_u64(), sm.nodes, sb.nodes) {
            if (a as i64 - b as i64).unsigned_abs() > max {
                worse.push(format!("{a} nodes vs Blender's {b} (more than {max} apart)"));
            }
        }
        if let (Some(min), Some(a), Some(b)) = (c["min_fold_depth_ratio"].as_f64(), sm.fold, sb.fold) {
            if a < min * b {
                worse.push(format!(
                    "fold depth {:.1} mm vs Blender's {:.1} mm (under {min} of it)",
                    a * 1000.0,
                    b * 1000.0
                ));
            }
        }
    }
    if sm.p95 > sb.p95.max(0.01) {
        worse.push(format!(
            "p95 strain {:.2}% vs Blender's {:.2}%",
            sm.p95 * 100.0,
            sb.p95 * 100.0
        ));
    }
    // Speed at the last frame (each side's own record): a cloth still
    // moving clearly faster than Blender's at the end is worse, whatever
    // its shape (the rest speed is the floor: both below it are at rest).
    // The case's own record, looked up by name (a run holds several).
    let last_speed = |who: &str| -> Option<f64> {
        let j: Value = serde_json::from_str(&std::fs::read_to_string(dir.join(format!("{who}.json"))).ok()?).ok()?;
        let c = j["cases"].as_array()?.iter().find(|c| c["name"].as_str() == Some(name))?;
        c["extra"]["rms_speed"].as_array()?.last()?.as_f64()
    };
    let rest = case["op_params"]["rest_speed"].as_f64().unwrap_or(0.01);
    let (vm, vb) = (last_speed("meshforge"), last_speed("blender"));
    match (vm, vb) {
        (Some(vm), Some(vb)) => {
            if vm > (2.0 * vb).max(rest) {
                worse.push(format!(
                    "still moving at the last frame: rms {vm:.4} m/s vs Blender's {vb:.4}"
                ));
            }
        }
        // Never skipped: a side without its speed record cannot be judged.
        (vm, vb) => worse.push(format!(
            "no last-frame speed record for {} (end speed not judged)",
            match (vm, vb) {
                (None, None) => "either side",
                (None, _) => "ours",
                _ => "Blender",
            }
        )),
    }
    // At rest within the run (`quality.at_rest`): each side's own rest
    // frame (rms speed of the free vertices under `rest_speed` for
    // REST_FRAMES frames, the same rule on both sides). Ours not at rest is
    // worse, whatever Blender's.
    let rest_of = |who: &str| -> Option<Option<u64>> {
        let j: Value = serde_json::from_str(&std::fs::read_to_string(dir.join(format!("{who}.json"))).ok()?).ok()?;
        let c = j["cases"].as_array()?.iter().find(|c| c["name"].as_str() == Some(name))?;
        Some(c["extra"]["rest_frame"].as_u64())
    };
    let (rm_f, rb_f) = (rest_of("meshforge"), rest_of("blender"));
    if case["quality"]["at_rest"].as_bool() == Some(true) {
        match rm_f {
            Some(Some(_)) => {}
            Some(None) => worse.push(format!(
                "not at rest within the run (Blender's: {})",
                match rb_f {
                    Some(Some(f)) => format!("at rest from frame {f}"),
                    _ => "not at rest either".into(),
                }
            )),
            None => worse.push("no rest-frame record for ours (at rest not judged)".into()),
        }
    }
    // Shape checks a case opts into: Hausdorff to Blender's result, and
    // the Cusick drape coefficient's difference.
    if let Some(max) = case["quality"]["max_shape_vs_blender_pct"].as_f64() {
        if shape.hausdorff as f64 * 100.0 > max {
            worse.push(format!(
                "shape vs Blender: Hausdorff {:.1}% > {max}% of the diagonal",
                shape.hausdorff * 100.0
            ));
        }
    }
    if let (Some(max), Some(a), Some(b)) = (
        case["quality"]["cusick"]["max_dc_diff"].as_f64(),
        sm.dc,
        sb.dc,
    ) {
        if (a - b).abs() > max {
            worse.push(format!("drape coefficient {a:.3} vs Blender's {b:.3} (more than {max} apart)"));
        }
    }
    if !sag_q.is_null() {
        match (sag_m, sag_b, sag_q["max_diff"].as_f64()) {
            (Some(a), Some(b), Some(max)) => {
                if (a - b).abs() > max {
                    worse.push(format!(
                        "sag {:.1}% vs Blender's {:.1}% of the span (more than {:.1} points apart)",
                        a * 100.0,
                        b * 100.0,
                        max * 100.0
                    ));
                }
            }
            _ => return Err("quality.sag: needs from, to (vertex ids in range) and max_diff".into()),
        }
    }
    if sb.pins_moved > 0 {
        notes.push(format!("{} of Blender's pins moved", sb.pins_moved));
    }
    notes.push(
        "different solvers: each judged on its own (penetrations, self-intersections, strain, pins, speed at the last frame); the shapes are judged only where the case sets a limit"
            .into(),
    );
    // A run that ends far from its own converged run (more than the
    // shape itself: Hausdorff over 100 % of the diagonal) did not settle
    // into the case's drape (fell through or slid off): the row is invalid
    // until its setup is fixed, whichever side it is.
    let (ours_failed, invalid) = converged_checks(&sm, &sb);
    worse.splice(0..0, ours_failed.iter().cloned());
    let verdict = if !ours_failed.is_empty() {
        "worse"
    } else if !invalid.is_empty() {
        "invalid"
    } else if worse.is_empty() {
        "no worse"
    } else {
        "worse"
    };
    notes.extend(invalid);
    notes.extend(worse);
    let dc = match (sm.dc, sb.dc) {
        (Some(a), Some(b)) => format!(
            " · DC {a:.3} / {b:.3} · nodes {} / {} · fold {:.1} / {:.1} mm",
            sm.nodes.unwrap_or(0),
            sb.nodes.unwrap_or(0),
            sm.fold.unwrap_or(0.0) * 1000.0,
            sb.fold.unwrap_or(0.0) * 1000.0
        ),
        _ => String::new(),
    };
    let speed = match (vm, vb) {
        (Some(a), Some(b)) => format!(" · end speed {a:.3} / {b:.3} m/s"),
        _ => String::new(),
    };
    let sag_s = match (sag_m, sag_b) {
        (Some(a), Some(b)) => format!(" · sag {:.1}% / {:.1}%", a * 100.0, b * 100.0),
        _ => String::new(),
    };
    let tail_s = match (&tm, &tb) {
        (Some(a), Some(b)) => format!(" (last {}: mean {:.1} / {:.1})", a.frames, a.mean, b.mean),
        _ => String::new(),
    };
    let body_s = match (sm.body_x, sb.body_x) {
        (Some((a, _)), Some((b, _))) => format!(" · body-x {a} / {b}"),
        _ => String::new(),
    };
    let show_s = match (sm.show, sb.show) {
        (Some(a), Some(b)) => format!(" · show-through {:.1}% / {:.1}%", a * 100.0, b * 100.0),
        _ => String::new(),
    };
    let rest_s = match (&rm_f, &rb_f) {
        (Some(a), Some(b)) if case["quality"]["at_rest"].as_bool() == Some(true) => {
            let f = |x: &Option<u64>| x.map_or("none".to_string(), |v| v.to_string());
            format!(" · rest frame {} / {}", f(a), f(b))
        }
        _ => String::new(),
    };
    let summary = format!(
        "pen {} / {}{body_s}{show_s} · self-x {} / {}{tail_s}{rest_s} · p95 strain {:.2}% / {:.2}% · compression {:.2}% / {:.2}%{dc}{speed}{sag_s} · shape vs Blender H {:.2}% mean {:.2}% (ours / Blender)",
        sm.penetrations,
        sb.penetrations,
        sm.self_x,
        sb.self_x,
        sm.p95 * 100.0,
        sb.p95 * 100.0,
        sm.comp95 * 100.0,
        sb.comp95 * 100.0,
        shape.hausdorff * 100.0,
        shape.mean * 100.0,
    );
    let metrics = json!({
        "meshforge": sm.json,
        "blender": sb.json,
        "last_frame_rms_speed": { "meshforge": vm, "blender": vb },
        "rest_frame": { "meshforge": rm_f.flatten(), "blender": rb_f.flatten() },
        "self_intersections_tail": { "meshforge": tm.as_ref().map(Tail::json), "blender": tb.as_ref().map(Tail::json) },
        "sag_of_span": { "meshforge": sag_m, "blender": sag_b },
        "shape_vs_blender": {
            "hausdorff_pct": shape.hausdorff as f64 * 100.0,
            "mean_pct": shape.mean as f64 * 100.0,
        },
    });
    Ok((metrics, summary, verdict.to_string(), notes))
}

/// `quality.layers`: OBJs in the repository (Y up, turned Z up as the
/// `obj_zup` generator does, `{path, offset}`), joined: the layer under the
/// garment (the CC0 base layer), for [`show_through`]. Read from the
/// working directory or the repository root above the running binary
/// (`<repo>/target/release/bench-quality`).
fn layer_target(case: &Value) -> Result<Option<FitTarget>, String> {
    let Some(list) = case["quality"]["layers"].as_array() else { return Ok(None) };
    let exe_root = std::env::current_exe()
        .ok()
        .and_then(|e| e.parent()?.parent()?.parent().map(Path::to_path_buf));
    let (mut pos, mut corners, mut offsets) = (Vec::new(), Vec::new(), vec![0u32]);
    for l in list {
        let path = l["path"].as_str().ok_or("quality.layers: path missing")?;
        let o: [f64; 3] = std::array::from_fn(|i| l["offset"][i].as_f64().unwrap_or(0.0));
        let full = [Some(std::path::PathBuf::from(path)), exe_root.as_ref().map(|r| r.join(path))]
            .into_iter()
            .flatten()
            .find(|p| p.exists())
            .ok_or(format!("quality.layers: {path} not found"))?;
        let text = std::fs::read_to_string(&full).map_err(|e| format!("{}: {e}", full.display()))?;
        let base = pos.len() as u32;
        for line in text.lines() {
            let mut it = line.split_whitespace();
            match it.next() {
                Some("v") => {
                    let v: Vec<f64> = it.take(3).filter_map(|x| x.parse().ok()).collect();
                    if v.len() != 3 {
                        return Err(format!("{path}: short vertex line"));
                    }
                    pos.push([(v[0] + o[0]) as f32, (-v[2] + o[1]) as f32, (v[1] + o[2]) as f32]);
                }
                Some("f") => {
                    let n = (pos.len() as u32 - base) as i64;
                    for w in it {
                        let i: i64 = w.split('/').next().unwrap_or("").parse().map_err(|_| format!("{path}: bad face"))?;
                        corners.push(base + (if i < 0 { n + i } else { i - 1 }) as u32);
                    }
                    offsets.push(corners.len() as u32);
                }
                _ => {}
            }
        }
    }
    let (m, _) = Mesh::from_flat_polygons(&pos, &corners, &offsets).map_err(|e| e.to_string())?;
    Ok(FitTarget::new(&m))
}

/// The share of the garment's area where the layer under it would show
/// through or lies closer than `clearance`: per garment triangle (area
/// weighted), its centroid's signed distance to the body against the
/// layer's there (the layer's closest point to the body point under the
/// centroid, when that is within 1.5 cm: the layer covers the body there)
/// plus the clearance, or against the clearance alone where no layer
/// covers the body. Bench-blender/README.md "Drape rows".
pub fn show_through(pos: &[Point3], tris: &[[u32; 3]], body: &FitTarget, layer: &FitTarget, clearance: f32) -> f64 {
    let sub = |a: Point3, b: Point3| -> [f64; 3] { std::array::from_fn(|k| a[k] as f64 - b[k] as f64) };
    let len = |v: [f64; 3]| (v[0] * v[0] + v[1] * v[1] + v[2] * v[2]).sqrt();
    let (mut all, mut show) = (0f64, 0f64);
    for t in tris {
        let (p0, p1, p2) = (pos[t[0] as usize], pos[t[1] as usize], pos[t[2] as usize]);
        let (u, v) = (sub(p1, p0), sub(p2, p0));
        let area = 0.5 * len([u[1] * v[2] - u[2] * v[1], u[2] * v[0] - u[0] * v[2], u[0] * v[1] - u[1] * v[0]]);
        let c: Point3 = std::array::from_fn(|k| (p0[k] + p1[k] + p2[k]) / 3.0);
        let Some((sc, under)) = body.signed_distance(c) else { continue };
        let mut thr = clearance;
        if let Some(q) = layer.nearest(under.point) {
            if len(sub(q.point, under.point)) < 0.015 {
                if let Some((sq, _)) = body.signed_distance(q.point) {
                    thr = sq.max(0.0) + clearance;
                }
            }
        }
        all += area;
        if sc < thr {
            show += area;
        }
    }
    if all > 0.0 {
        show / all
    } else {
        0.0
    }
}

/// Crossing face pairs over the last frames of a run.
struct Tail {
    frames: usize,
    mean: f64,
    min: usize,
    max: usize,
}

impl Tail {
    fn json(&self) -> Value {
        json!({"frames": self.frames, "mean": self.mean, "min": self.min, "max": self.max})
    }
}

/// The crossing pairs (`ops::self_intersections`) of each frame in
/// `<name>.tail.f32` in `d`, on `f`'s faces; `None` without the file.
fn tail_crossings(d: &Path, name: &str, f: &MeshFile) -> Result<Option<Tail>, String> {
    let p = d.join(format!("{name}.tail.f32"));
    if !p.exists() {
        return Ok(None);
    }
    let frames = meshforge_bench::tailfile::read(&p)?;
    if frames.is_empty() {
        return Err(format!("{}: no frames", p.display()));
    }
    let mut counts = Vec::with_capacity(frames.len());
    for fr in &frames {
        if fr.len() != f.pos.len() {
            return Err(format!("{}: {} vertices, the result has {}", p.display(), fr.len(), f.pos.len()));
        }
        counts.push(self_intersections(&f.to_mesh(fr)?, usize::MAX).count);
    }
    Ok(Some(Tail {
        frames: counts.len(),
        mean: counts.iter().sum::<usize>() as f64 / counts.len() as f64,
        min: *counts.iter().min().unwrap(),
        max: *counts.iter().max().unwrap(),
    }))
}

/// Largest distance of `row`'s points from the line through its first and
/// last point, over that distance (0 for a straight row).
pub fn row_sag(row: &[[f32; 3]]) -> f64 {
    let p = |q: &[f32; 3]| q.map(f64::from);
    let (a, b) = (p(&row[0]), p(&row[row.len() - 1]));
    let u: Vec<f64> = (0..3).map(|k| b[k] - a[k]).collect();
    let l2: f64 = u.iter().map(|x| x * x).sum();
    if l2 <= 0.0 {
        return 0.0;
    }
    let d = row
        .iter()
        .map(|q| {
            let q = p(q);
            let r: Vec<f64> = (0..3).map(|k| q[k] - a[k]).collect();
            let t = (0..3).map(|k| r[k] * u[k]).sum::<f64>() / l2;
            (0..3).map(|k| (r[k] - t * u[k]).powi(2)).sum::<f64>().sqrt()
        })
        .fold(0.0, f64::max);
    d / l2.sqrt()
}

#[cfg(test)]
mod sag_tests {
    #[test]
    fn row_sag_of_a_v() {
        let row = [[0.0, 0.0, 0.0], [1.0, 0.0, -0.25], [2.0, 0.0, 0.0]];
        assert!((super::row_sag(&row) - 0.125).abs() < 1e-12);
        assert_eq!(super::row_sag(&[[0.0; 3], [1.0, 0.0, 0.0]]), 0.0);
    }
}

#[cfg(test)]
mod verdict_tests {
    use super::*;

    /// A 2 x 2-quad sheet at height `z`, 1 m wide.
    fn sheet(z: f32) -> MeshFile {
        let pos: Vec<Point3> = (0..9).map(|i| [(i % 3) as f32 * 0.5, (i / 3) as f32 * 0.5, z]).collect();
        let mut corners = Vec::new();
        for j in 0..2u32 {
            for i in 0..2u32 {
                let a = j * 3 + i;
                corners.extend([a, a + 1, a + 4, a + 3]);
            }
        }
        MeshFile {
            pos,
            sizes: vec![4; 4],
            corners,
            normals: None,
            uvs: None,
            no_positions: false,
            corner_normals: None,
        }
    }

    fn side_with(vs_ref: Option<f64>) -> Side {
        Side {
            json: Value::Null,
            pins_moved: 0,
            penetrations: 0,
            self_x: 0,
            p95: 0.0,
            comp95: 0.0,
            dc: None,
            nodes: None,
            fold: None,
            vs_ref,
            body_x: None,
            show: None,
        }
    }

    fn judge(b: &MeshFile, m: &MeshFile) -> Result<(String, Vec<String>), String> {
        let dir = std::env::temp_dir().join(format!("mf-cloth-q-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let case = json!({ "name": "nan_sheet", "op": "cloth", "op_params": {} });
        let r = cloth_case(&case, &dir, &sheet(1.0), b, m, 1000).map(|(_, _, v, n)| (v, n));
        let _ = std::fs::remove_dir_all(&dir);
        r
    }

    fn nan_sheet() -> MeshFile {
        let mut f = sheet(0.9);
        f.pos[4] = [f32::NAN, 0.5, 0.9];
        f
    }

    #[test]
    fn non_finite_results_are_judged() {
        // Blender's not finite, ours finite: nothing to compare against.
        let (v, notes) = judge(&nan_sheet(), &sheet(0.9)).unwrap();
        assert_eq!(v, "invalid", "{notes:?}");
        assert!(notes.iter().any(|n| n.contains("Blender's result is not finite")), "{notes:?}");
        // Ours not finite: our failure, whatever Blender's is.
        let (v, notes) = judge(&sheet(0.9), &nan_sheet()).unwrap();
        assert_eq!(v, "worse", "{notes:?}");
        let (v, notes) = judge(&nan_sheet(), &nan_sheet()).unwrap();
        assert_eq!(v, "worse", "{notes:?}");
        // A broken dump is an error even when it is not finite.
        let mut short = nan_sheet();
        short.pos.pop();
        assert!(judge(&sheet(0.9), &short).unwrap_err().contains("topology"));
        let mut torn = nan_sheet();
        torn.corners.swap(0, 1);
        assert!(judge(&torn, &sheet(0.9)).unwrap_err().contains("topology"));
    }

    #[test]
    fn converged_run_failures_are_judged() {
        let ok = side_with(Some(0.05));
        assert_eq!(converged_checks(&ok, &ok), (vec![], vec![]));
        for h in [f64::NAN, f64::INFINITY] {
            // Ours blew up: our failure ("worse"), not "invalid".
            let (ours, invalid) = converged_checks(&side_with(Some(h)), &ok);
            assert_eq!((ours.len(), invalid.len()), (1, 0), "{ours:?} {invalid:?}");
            assert!(ours[0].contains("not finite"));
            // Blender's blew up: nothing to judge ours by.
            let (ours, invalid) = converged_checks(&ok, &side_with(Some(h)));
            assert_eq!((ours.len(), invalid.len()), (0, 1));
            assert!(invalid[0].starts_with("Blender's converged run"));
        }
        // Did not drape: invalid, either side.
        let (_, invalid) = converged_checks(&side_with(Some(1.5)), &ok);
        assert!(invalid[0].contains("150%"));
        let (_, invalid) = converged_checks(&ok, &side_with(Some(1.5)));
        assert!(invalid[0].starts_with("Blender's run"));
    }
}
