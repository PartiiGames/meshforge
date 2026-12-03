//! `meshforge hair-strays`: stray clump cards on hlab's baked hair, measured
//! at rest and over the run, and the post-process that lays them back onto
//! the hair mass ([`meshforge::hair::strays`]). With the sanity gates of
//! the fixed cards against the bake: holes (render coverage), card-card,
//! card-head and card-body crossings, flare, overdraw, run stability and
//! excursion. See `docs/hair-strays.md`.

use crate::error::{write_file, CliError, CliResult};
use crate::hair_cov::{self as cov};
use crate::hair_cov_cli::{self as hc, CardSet, Inputs, RunCtx};
use crate::hair_render::Camera;
use crate::Out;
use meshforge::hair::metrics::{self, card_ids};
use meshforge::hair::motion::{self, RunResult};
use meshforge::hair::strays::{self, FixInput, FixOptions, StrayOptions, StrayViews};
use meshforge::math::Point3;
use serde_json::{json, Value};
use std::time::Instant;

fn cerr(m: impl Into<String>) -> CliError {
    CliError::command("hair-strays", m)
}

/// Arguments of `hair-strays`.
pub struct StraysArgs {
    /// Person folder: hero.glb (+ scalp.json, template_head.glb, optional
    /// forge.log and cast.spec.json, as for `hair-coverage`).
    pub dir: String,
    /// hlab-facing result: moved groom vertices (index in the groom
    /// primitive, position, and joints/weights with `--reweight`).
    pub out: Option<String>,
    /// The fixed cards in `hair-coverage --cards` form.
    pub cards: Option<String>,
    /// Full JSON report.
    pub report: Option<String>,
    /// Before/after pictures (stills and run strip) go here.
    pub sheets: Option<String>,
    /// Measure only (no post-process, no gates).
    pub measure_only: bool,
    /// Post-process options.
    pub fix: FixOptions,
}

fn r2(x: f32) -> Value {
    if x.is_finite() {
        json!((x as f64 * 100.0).round() / 100.0)
    } else {
        Value::Null
    }
}

/// Stray counts of one card set, with each stray card's kind.
fn views_json(v: &StrayViews, card_kind: &[u8]) -> Value {
    let kinds = |cs: &[u32]| {
        let mut k = [0u32; 5];
        for &c in cs {
            k[card_kind.get(c as usize).copied().unwrap_or(0).min(4) as usize] += 1;
        }
        json!({"dense": k[1], "clump": k[2], "fly": k[3], "baby": k[4], "other": k[0]})
    };
    json!({"front": v.front.len(), "side": v.side.len(), "total": v.total(), "cards": v.union().len(), "front_cards": v.front, "side_cards": v.side, "front_kinds": kinds(&v.front), "side_kinds": kinds(&v.side)})
}

/// Strays over the run frames: per frame, and the cards stray on any.
fn run_strays(kept: &[(usize, Vec<Point3>)], set: &CardSet, tri_card: &[u32], nc: u32, so: &StrayOptions) -> (Value, usize, usize) {
    let mut frames = Vec::new();
    let mut any: Vec<u32> = Vec::new();
    let mut sum = 0usize;
    for (f, p) in kept {
        let v = strays::stray_views(p, &set.tris, tri_card, nc, so);
        sum += v.total();
        any.extend(v.union());
        frames.push(json!({"frame": f, "front": v.front.len(), "side": v.side.len()}));
    }
    any.sort_unstable();
    any.dedup();
    (json!({"frames": frames, "sum": sum, "cards_any_frame": any.len()}), sum, any.len())
}

fn run(rc: &RunCtx, set: &CardSet) -> RunResult {
    motion::run_cards(&rc.rig, rc.nbones, &set.pos, &set.tris, &set.w, &rc.cols, &rc.clip, &rc.popts, rc.clip.run_window(), 2, &cov::sheet_frames(rc))
}

/// The sanity gates of one card set.
fn gates(inp: &Inputs, set: &CardSet, r: &RunResult) -> Value {
    let x = metrics::intersections(&set.pos, &set.tris, Some(&inp.head));
    let xb = metrics::intersections(&set.pos, &set.tris, Some(&inp.body));
    let od = metrics::overdraw(&set.pos, &set.tris, 256);
    let p = &r.physics;
    json!({
        "card_card_pairs": x.card_card_pairs,
        "card_card_tri_pairs": x.card_card_tri_pairs,
        "card_head_cards": x.card_head_cards,
        "card_head_tris": x.card_head_tris,
        "card_body_cards": xb.card_head_cards,
        "card_body_tris": xb.card_head_tris,
        "overdraw_mean": r2(od.mean),
        "overdraw_views": od.views.iter().map(|v| json!({"view": v.view, "mean": r2(v.mean), "p95": v.p95, "covered_px": v.covered_px})).collect::<Vec<_>>(),
        "flare_p95_mm": r2(r.flare.p95_mm),
        "flare_max_mm": r2(r.flare.max_mm),
        "flare_mean_mm": r2(r.flare.mean_mm),
        "flared_cards": r.flare.flared_cards,
        "run_stable": p.stable,
        "run_max_stretch_pct": r2(p.max_stretch_pct),
        "run_jitter_mm": r2(p.jitter_mm),
        "run_end_speed_mm_s": r2(p.end_speed_mm_s),
        "excursion_over": r.excursion.over,
        "excursion_max_over_mm": r2(r.excursion.max_over_mm),
        "excursion_unbound": r.excursion.unbound,
    })
}

/// Coverage numbers that the gate reads (holes and bare), from
/// `measure_sets`' output.
fn cov_gate(v: &Value) -> Value {
    let holes: u64 = cov::VIEWS.iter().map(|(n, _)| v["stills"][*n]["holes"].as_u64().unwrap_or(0)).sum();
    let strip_holes: u64 = v["run_strip"].as_array().into_iter().flatten().map(|f| f["holes"].as_u64().unwrap_or(0)).sum();
    json!({
        "stills_holes": holes,
        "stills_sheet_hole_pct": v["stills_sheet_hole_pct"],
        "stills_mean_bare_pct": v["stills_mean_bare_pct"],
        "run_strip_holes": strip_holes,
        "run_strip_hole_pct": v["run_strip_hole_pct"],
        "run_strip_mean_bare_pct": v["run_strip_mean_bare_pct"],
    })
}

/// Pastes equally sized RGB tiles into a grid (row-major).
fn tile(tiles: &[(Camera, Vec<u8>)], cols: usize) -> (usize, usize, Vec<u8>) {
    let (w, h) = tiles.first().map(|t| (t.0.width, t.0.height)).unwrap_or((1, 1));
    let rows = tiles.len().div_ceil(cols.max(1));
    let (sw, sh) = (w * cols, h * rows);
    let mut img = vec![40u8; sw * sh * 3];
    for (i, (cam, px)) in tiles.iter().enumerate() {
        let (ox, oy) = ((i % cols) * w, (i / cols) * h);
        for y in 0..cam.height.min(h) {
            let src = &px[y * cam.width * 3..(y * cam.width + cam.width.min(w)) * 3];
            let d = ((oy + y) * sw + ox) * 3;
            img[d..d + src.len()].copy_from_slice(src);
        }
    }
    (sw, sh, img)
}

/// Writes the before/after sheets: `stills.png` (rows: before, after;
/// columns: front, three-quarter, back) and `run.png` (rows: before, after;
/// the 6 run strip frames).
#[allow(clippy::too_many_arguments)]
fn sheets(dir: &str, inp: &Inputs, rc: &RunCtx, sets: [&CardSet; 2], kept: [&[(usize, Vec<Point3>)]; 2]) -> CliResult<Vec<String>> {
    std::fs::create_dir_all(dir).map_err(|e| cerr(format!("{dir}: {e}")))?;
    let body = hc::body_pieces(inp, None, &rc.rig)?;
    let extra = hc::extras(inp, None)?;
    let plain: Vec<Vec<bool>> = body.iter().map(|p| vec![false; p.pos.len()]).collect();
    let Some(tex) = inp.hero_tex.as_ref() else { return Err(cerr("hero.glb: no hair atlas (a WebP base colour texture)")) };
    let sc = cov::Scene { body: &body, extra: extra.as_ref(), scalp: &plain, tex, tint: inp.hero_tint, debug: None };
    let (hcen, top) = cov::anchors(inp);
    let mut stills = Vec::new();
    for set in sets {
        for (name, d) in cov::VIEWS {
            if name != "top" {
                stills.push(cov::still_picture(&sc, hcen, top, d, set, &set.pos));
            }
        }
    }
    let mut strip = Vec::new();
    for (set, k) in sets.iter().zip(kept) {
        for (f, p) in k {
            strip.push(cov::strip_picture(&sc, rc, hcen, top, *f, set, p));
        }
    }
    let mut out = Vec::new();
    for (name, tiles, cols) in [("stills.png", &stills, 3usize), ("run.png", &strip, kept[0].len().max(1))] {
        let (w, h, img) = tile(tiles, cols);
        let path = format!("{dir}/{name}");
        write_file(&path, &crate::render::png::encode_rgb(w as u32, h as u32, &img))?;
        out.push(path);
    }
    Ok(out)
}

/// `meshforge hair-strays`.
pub fn hair_strays(a: &StraysArgs) -> CliResult<Out> {
    let t0 = Instant::now();
    let inp = hc::load_inputs(&a.dir, false)?;
    let (scalp_c, rc) = hc::cast_setup(&inp);
    let set0 = inp.hero_hair.clone();
    if set0.along.len() != set0.pos.len() {
        return Err(cerr("hero.glb groom has no vertex colours (COLOR_0 B: root to tip along the card)"));
    }
    let (tri_card, nc) = card_ids(set0.pos.len(), &set0.tris);
    let mut card_kind = vec![0u8; nc as usize];
    for (t, &c) in set0.tris.iter().zip(&tri_card) {
        card_kind[c as usize] = set0.kind.get(t[0] as usize).copied().unwrap_or(0);
    }
    let so = a.fix.stray;
    let rest0 = strays::stray_views(&set0.pos, &set0.tris, &tri_card, nc, &so);
    let run0 = run(&rc, &set0);
    let (runj0, runsum0, runany0) = run_strays(&run0.kept, &set0, &tri_card, nc, &so);
    let mut text = format!(
        "{}: {} cards; rest strays front {} side {} ({} cards); run strays {} over {} frames ({} cards)",
        inp.style,
        nc,
        rest0.front.len(),
        rest0.side.len(),
        rest0.union().len(),
        runsum0,
        run0.kept.len(),
        runany0
    );
    let mut j = json!({
        "style": inp.style,
        "measure": format!("stray card: a vertex more than {} mm outside the other cards' silhouette, front (x,y) or side (z,y), {} mm pixels", so.outside * 1e3, so.pixel * 1e3),
        "cards": nc,
        "before": {"rest": views_json(&rest0, &card_kind), "run": runj0},
    });
    if a.measure_only {
        j["seconds"] = r2(t0.elapsed().as_secs_f32());
        if let Some(r) = &a.report {
            write_file(r, serde_json::to_string_pretty(&j).unwrap_or_default().as_bytes())?;
        }
        return Ok(Out { json: j, text });
    }

    let obstacles = [&inp.head, &inp.body];
    let fix = strays::fix_strays(&FixInput { pos: &set0.pos, tris: &set0.tris, along: &set0.along, weights: &set0.w, obstacles: &obstacles }, &a.fix);
    let mut set1 = set0.clone();
    set1.pos = fix.pos.clone();
    set1.w = fix.weights.clone();
    let run1 = run(&rc, &set1);
    let (runj1, runsum1, runany1) = run_strays(&run1.kept, &set1, &tri_card, nc, &so);
    let rest1 = &fix.report.after;
    text.push_str(&format!(
        "\n  after: moved {} cards (max {:.1} mm, mean {:.1} mm, {} skipped); rest strays front {} side {} ({} cards); run strays {} ({} cards)",
        fix.report.moved.len(),
        fix.report.max_move_mm,
        fix.report.mean_move_mm,
        fix.report.skipped.len(),
        rest1.front.len(),
        rest1.side.len(),
        rest1.union().len(),
        runsum1,
        runany1
    ));

    // Gates.
    let layer = cov::ScalpLayer::new(&scalp_c);
    let body = hc::body_pieces(&inp, None, &rc.rig)?;
    let extra = hc::extras(&inp, None)?;
    let flags = layer.flags(&body);
    let Some(tex) = inp.hero_tex.as_ref() else { return Err(cerr("hero.glb: no hair atlas (a WebP base colour texture)")) };
    let sc = cov::Scene { body: &body, extra: extra.as_ref(), scalp: &flags, tex, tint: inp.hero_tint, debug: None };
    let (hcen, top) = cov::anchors(&inp);
    let covs = cov::measure_sets(&sc, &rc, hcen, top, &[&set0, &set1], &[run0.kept.as_slice(), run1.kept.as_slice()]);
    let mut g0 = gates(&inp, &set0, &run0);
    let mut g1 = gates(&inp, &set1, &run1);
    g0["coverage"] = cov_gate(&covs[0]);
    g1["coverage"] = cov_gate(&covs[1]);
    j["before"]["gates"] = g0;
    j["after"] = json!({
        "rest": views_json(rest1, &card_kind),
        "run": runj1,
        "gates": g1,
        "moved_cards": fix.report.moved,
        "moved_kinds": views_json(&StrayViews { front: fix.report.moved.clone(), side: Vec::new() }, &card_kind)["front_kinds"],
        "skipped_cards": fix.report.skipped,
        "max_move_mm": r2(fix.report.max_move_mm),
        "mean_move_mm": r2(fix.report.mean_move_mm),
    });
    j["options"] = json!({"target_mm": a.fix.target * 1e3, "clearance_mm": a.fix.clearance * 1e3, "iterations": a.fix.iterations, "passes": a.fix.passes, "reweight": a.fix.reweight});

    if let Some(dir) = &a.sheets {
        j["sheets"] = json!(sheets(dir, &inp, &rc, [&set0, &set1], [run0.kept.as_slice(), run1.kept.as_slice()])?);
    }
    if let Some(o) = &a.out {
        write_file(o, serde_json::to_string(&hlab_out(&inp, &set0, &set1, &fix.rotations, &fix.report.moved, &tri_card, a.fix.reweight)).unwrap_or_default().as_bytes())?;
    }
    if let Some(c) = &a.cards {
        let mm = |p: &Point3| [p[0] * 1e3, p[1] * 1e3, p[2] * 1e3];
        let cj = json!({
            "positions": set1.pos.iter().map(mm).collect::<Vec<_>>(),
            "triangles": set1.tris,
            "uvs": set1.uvs,
            "weights": set1.w.iter().map(|(jj, ww)| (0..4).filter(|&k| ww[k] > 0.0).map(|k| json!([jj[k], ww[k]])).collect::<Vec<_>>()).collect::<Vec<_>>(),
        });
        write_file(c, serde_json::to_string(&cj).unwrap_or_default().as_bytes())?;
    }
    j["seconds"] = r2(t0.elapsed().as_secs_f32());
    if let Some(r) = &a.report {
        write_file(r, serde_json::to_string_pretty(&j).unwrap_or_default().as_bytes())?;
    }
    Ok(Out { json: j, text })
}

/// The moved groom vertices, as hlab applies them to its bake: indices in
/// the hero.glb groom primitive, positions (metres), the rotation of each
/// vertex's row (for its normal and tangent), and with `reweight`
/// the joints (indices into the GLB skin's `joints`) and weights.
fn hlab_out(inp: &Inputs, set0: &CardSet, set1: &CardSet, rots: &[[f32; 4]], moved: &[u32], tri_card: &[u32], reweight: bool) -> Value {
    let mut is_moved = vec![false; set0.pos.len()];
    let mut mc = vec![false; tri_card.iter().map(|&c| c as usize + 1).max().unwrap_or(0)];
    for &c in moved {
        if let Some(m) = mc.get_mut(c as usize) {
            *m = true;
        }
    }
    for (t, &c) in set0.tris.iter().zip(tri_card) {
        if mc[c as usize] {
            for &v in t {
                is_moved[v as usize] = true;
            }
        }
    }
    // Skeleton bone index -> skin joint index.
    let names = inp.hero.joint_names();
    let mut inv = vec![0u16; inp.sk.bones.len()];
    for (ji, n) in names.iter().enumerate() {
        if let Some(b) = inp.sk.find(n) {
            inv[b as usize] = ji as u16;
        }
    }
    let idx: Vec<usize> = (0..set0.pos.len()).filter(|&v| is_moved[v]).collect();
    let mut o = json!({
        "format": "meshforge hair-strays moved vertices v1",
        "primitive": "groom",
        "vertex_index": "index in the hero.glb groom primitive (all of it, brows included)",
        "moved_cards": moved.len(),
        "indices": idx.iter().map(|&v| set0.src[v]).collect::<Vec<_>>(),
        "positions": idx.iter().map(|&v| set1.pos[v]).collect::<Vec<_>>(),
        "rotations": idx.iter().map(|&v| rots[v]).collect::<Vec<_>>(),
        "rotation_use": "unit quaternion xyzw per moved vertex: rotate its NORMAL and TANGENT.xyz by it",
    });
    if reweight {
        o["joints"] = json!(idx.iter().map(|&v| set1.w[v].0.map(|b| inv.get(b as usize).copied().unwrap_or(0))).collect::<Vec<_>>());
        o["weights"] = json!(idx.iter().map(|&v| set1.w[v].1).collect::<Vec<_>>());
    }
    o
}
