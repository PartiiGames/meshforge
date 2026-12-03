//! `hair-synth`, `hair-cards`, `hair-metrics` and `hair-bench`: hair cards
//! from guide strands, and the metrics that judge any card mesh.

use crate::error::{read_file, write_file, CliError, CliResult, Exit};
use crate::load;
use crate::render::png::encode_rgb;
use crate::Out;
use meshforge::hair::synth::{groom, Style, SynthGroom, SynthOptions};
use meshforge::hair::{
    self, cards_from_guides, clay_render, CardKind, CardOptions, Frame, Guides, HairCards, HairMetrics,
    MetricsInput, MetricsOptions, Scalp, Tier, TriSurface, View,
};
use meshforge::io::gltf;
use meshforge::{Point3, Scene};
use serde_json::{json, Value};
use std::time::Instant;

const SKIN: [f32; 3] = [0.80, 0.66, 0.56];
/// Base-layer clothing colour (shoulders are always drawn clothed).
const BASE: [f32; 3] = [0.36, 0.43, 0.56];
const HAIR: [f32; 3] = [0.58, 0.44, 0.30];
const FILL: [f32; 3] = [0.66, 0.52, 0.36];

fn r2(x: f32) -> Value {
    if x.is_finite() {
        json!((x as f64 * 100.0).round() / 100.0)
    } else {
        Value::Null
    }
}

fn surface_of(scene: &Scene, skip: &[&str]) -> TriSurface {
    let mut s = TriSurface::default();
    for o in &scene.objects {
        if skip.iter().any(|k| o.name.to_ascii_lowercase().contains(k)) {
            continue;
        }
        let t = o.mesh.to_tri_mesh();
        let base = s.positions.len() as u32;
        s.positions.extend_from_slice(&t.positions);
        s.triangles
            .extend(t.indices.chunks_exact(3).map(|c| [c[0] + base, c[1] + base, c[2] + base]));
    }
    s
}

fn load_scene(path: &str) -> CliResult<Scene> {
    let f = load::read_model(path)?;
    Ok(load::load_scene(&f)?.0)
}

/// Head (+ shoulders) GLB: objects named `shoulders`/`body` are kept apart.
fn load_head(path: &str) -> CliResult<(TriSurface, TriSurface)> {
    let s = load_scene(path)?;
    let head = surface_of(&s, &["shoulder", "body", "hair"]);
    let mut sh = Scene::new();
    for o in s.objects.iter().filter(|o| {
        let n = o.name.to_ascii_lowercase();
        n.contains("shoulder") || n.contains("body")
    }) {
        sh.add_object(&o.name, o.mesh.clone(), None);
    }
    Ok((head, surface_of(&sh, &[])))
}

fn load_guides(path: &str) -> CliResult<Guides> {
    hair::json::read_guides(&read_file(path)?).map_err(|e| CliError::new(Exit::Io, "parse", format!("{path}: {e}")))
}

fn load_scalp(path: &str) -> CliResult<Scalp> {
    if path.to_ascii_lowercase().ends_with(".json") {
        return hair::json::read_scalp(&read_file(path)?)
            .map_err(|e| CliError::new(Exit::Io, "parse", format!("{path}: {e}")));
    }
    let t = surface_of(&load_scene(path)?, &[]);
    Ok(Scalp {
        positions: t.positions,
        triangles: t.triangles,
        coverage: Vec::new(),
        parting: None,
        side: None,
        plane: None,
    })
}

/// An owned coloured layer: positions, triangles, colour.
type OwnedLayer = (Vec<Point3>, Vec<[u32; 3]>, [f32; 3]);

/// Front | back | top clay renders side by side (`res` per view).
pub fn render_sheet(
    path: &str,
    res: usize,
    head: &TriSurface,
    shoulders: &TriSurface,
    cards: &[OwnedLayer],
) -> CliResult<()> {
    let views = [View::Front, View::Back, View::Top];
    let mut all: Vec<Point3> = head.positions.clone();
    for c in cards {
        all.extend_from_slice(&c.0);
    }
    let (mut lo, mut hi) = ([f32::INFINITY; 3], [f32::NEG_INFINITY; 3]);
    for p in &all {
        for k in 0..3 {
            lo[k] = lo[k].min(p[k]);
            hi[k] = hi[k].max(p[k]);
        }
    }
    let c = [(lo[0] + hi[0]) * 0.5, (lo[1] + hi[1]) * 0.5, (lo[2] + hi[2]) * 0.5];
    let half = 0.55 * (hi[0] - lo[0]).max(hi[1] - lo[1]).max(hi[2] - lo[2]);
    let w = res * views.len();
    let mut sheet = vec![255u8; w * res * 3];
    for (vi, v) in views.iter().enumerate() {
        let fr = Frame::new(*v, c, half, res);
        let mut layers: Vec<hair::Layer> = vec![
            (&head.positions, &head.triangles, SKIN),
            (&shoulders.positions, &shoulders.triangles, BASE),
        ];
        for c in cards {
            layers.push((&c.0, &c.1, c.2));
        }
        let img = clay_render(&fr, &layers);
        for y in 0..res {
            let row = &img[y * res * 3..(y + 1) * res * 3];
            let off = (y * w + vi * res) * 3;
            sheet[off..off + res * 3].copy_from_slice(row);
        }
    }
    write_file(path, &encode_rgb(w as u32, res as u32, &sheet))
}

fn card_layers(c: &HairCards) -> Vec<OwnedLayer> {
    let tri_of = |kind: CardKind| -> Vec<[u32; 3]> {
        c.cards
            .iter()
            .filter(|k| k.kind == kind)
            .flat_map(|k| {
                c.triangles.iter().copied().filter(move |t| {
                    t[0] >= k.first_vertex && t[0] < k.first_vertex + 2 * k.rows
                })
            })
            .collect()
    };
    vec![
        (c.positions.clone(), tri_of(CardKind::Guide), HAIR),
        (c.positions.clone(), tri_of(CardKind::Fill), FILL),
        (c.positions.clone(), tri_of(CardKind::Band), FILL),
        (c.positions.clone(), tri_of(CardKind::Baby), FILL),
    ]
}

pub fn metrics_json(m: &HairMetrics) -> Value {
    let cov: Vec<Value> = m
        .coverage
        .views
        .iter()
        .map(|v| json!({"view": v.view, "wanted_px": v.wanted_px, "bare_px": v.bare_px, "bare_mm2": r2(v.bare_mm2), "bare_pct": r2(v.bare_pct)}))
        .collect();
    let od: Vec<Value> = m
        .overdraw
        .views
        .iter()
        .map(|v| json!({"view": v.view, "covered_px": v.covered_px, "mean": r2(v.mean), "p95": v.p95, "max": v.max}))
        .collect();
    let p = &m.physics;
    json!({
        "triangles": m.triangles,
        "cards": m.cards,
        "coverage": {"views": cov, "total_bare_px": m.coverage.total_bare_px,
            "parting_bare_px": m.coverage.parting_bare_px, "parting_wanted_px": m.coverage.parting_wanted_px,
            "parting_bare_mm2": r2(m.coverage.parting_bare_mm2)},
        "stray": m.stray.as_ref().map(|s| json!({"cards": s.cards, "stray_cards": s.stray_cards, "max_off_mm": r2(s.max_off_mm), "shell_mm": r2(s.shell_mm)})),
        "intersections": {"card_card_tri_pairs": m.intersections.card_card_tri_pairs, "card_card_pairs": m.intersections.card_card_pairs,
            "cards_crossing": m.intersections.cards_crossing, "card_head_tris": m.intersections.card_head_tris, "card_head_cards": m.intersections.card_head_cards},
        "overdraw": {"res": m.overdraw.res, "mean": r2(m.overdraw.mean), "views": od},
        "physics": {"rigid": p.rigid, "chains": p.chains, "particles": p.particles, "frames": p.frames,
            "max_stretch_pct": r2(p.max_stretch_pct), "mean_stretch_pct": r2(p.mean_stretch_pct), "jitter_mm": r2(p.jitter_mm),
            "end_speed_mm_s": r2(p.end_speed_mm_s), "max_penetration_mm": r2(p.max_penetration_mm), "stable": p.stable, "ms": r2(p.ms)},
        "timings_ms": m.timings_ms.iter().map(|(k, v)| json!({"stage": k, "ms": r2(*v)})).collect::<Vec<_>>(),
    })
}

pub fn report_json(c: &HairCards) -> Value {
    let r = &c.report;
    json!({
        "tier": r.tier, "budget": r.budget, "triangles": r.triangles, "cards": r.cards, "fill_cards": r.fill_cards, "band_cards": r.band_cards, "baby_cards": r.baby_cards, "placed": r.placed,
        "strands": r.strands, "clumps": r.clumps, "units": r.units, "clamped_vertices": r.clamped_vertices,
        "pushed_vertices": r.pushed_vertices, "rerooted": r.rerooted, "chains": r.chains, "bones": c.skeleton.bones.len(),
        "timings_ms": r.timings_ms.iter().map(|(k, v)| json!({"stage": k, "ms": r2(*v)})).collect::<Vec<_>>(),
    })
}

/// `meshforge hair-synth`.
pub fn synth(style: &str, out_dir: &str, strands: u32, per_clump: u32, segs: u32) -> CliResult<Out> {
    let st = Style::parse(style).ok_or_else(|| {
        CliError::usage(format!("unknown style '{style}'")).hint("styles: short, bob, centre-part, long")
    })?;
    let g = groom(st, &SynthOptions { strands, per_clump, head_segments: segs });
    let name = st.name().replace('-', "_");
    let gp = format!("{out_dir}/{name}.guides.json");
    let sp = format!("{out_dir}/{name}.scalp.json");
    let hp = format!("{out_dir}/{name}.head.glb");
    write_file(&gp, &hair::json::write_guides(&g.guides))?;
    write_file(&sp, &hair::json::write_scalp(&g.scalp))?;
    write_file(&hp, &head_glb(&g)?)?;
    Ok(Out {
        json: json!({"style": st.name(), "strands": g.guides.strands.len(), "guides": gp, "scalp": sp, "head": hp}),
        text: format!("wrote {gp}, {sp}, {hp} ({} strands)\n", g.guides.strands.len()),
    })
}

fn head_glb(g: &SynthGroom) -> CliResult<Vec<u8>> {
    let mut s = Scene::new();
    for (name, t) in [("head", &g.head), ("shoulders", &g.shoulders)] {
        let idx: Vec<u32> = t.triangles.iter().flatten().copied().collect();
        let m = meshforge::Mesh::from_triangles(&t.positions, &idx)
            .map_err(|e| CliError::new(Exit::Command, "mesh", e.to_string()))?;
        s.add_object(name, m, None);
    }
    gltf::export_glb(&s).map_err(|e| CliError::new(Exit::Command, "export", e.to_string()))
}

/// Options shared by `hair-cards` and `hair-bench`.
pub struct CardArgs {
    pub tier: String,
    pub atlas: Option<String>,
    pub strips: u32,
    pub no_fill: bool,
}

fn card_options(a: &CardArgs, head: Option<TriSurface>) -> CliResult<CardOptions> {
    let tier = Tier::parse(&a.tier)
        .ok_or_else(|| CliError::usage(format!("unknown tier '{}'", a.tier)).hint("hero, game, phone, or a triangle budget"))?;
    let mut o = CardOptions {
        tier,
        head,
        atlas_strips: a.strips.max(1),
        fill_gaps: !a.no_fill,
        ..Default::default()
    };
    if let Some(s) = &a.atlas {
        let v: Vec<f32> = s.split(',').filter_map(|x| x.trim().parse().ok()).collect();
        if v.len() != 4 {
            return Err(CliError::usage("--atlas takes u0,v0,u1,v1"));
        }
        o.atlas = [v[0], v[1], v[2], v[3]];
    }
    Ok(o)
}

/// `meshforge hair-cards`.
#[allow(clippy::too_many_arguments)]
pub fn cards(
    guides: &str,
    scalp: &str,
    head: Option<&str>,
    args: &CardArgs,
    out: Option<&str>,
    render: Option<&str>,
    skeleton_from: Option<&str>,
    with_metrics: bool,
) -> CliResult<Out> {
    let g = load_guides(guides)?;
    let s = load_scalp(scalp)?;
    let (h, sh) = match head {
        Some(p) => {
            let (h, sh) = load_head(p)?;
            (Some(h), sh)
        }
        None => (None, TriSurface::default()),
    };
    let mut o = card_options(args, h.clone())?;
    if let Some(p) = skeleton_from {
        let sc = load_scene(p)?;
        o.rig.skeleton = sc.skeletons.into_iter().next();
    }
    let t0 = Instant::now();
    let c = cards_from_guides(&g, &s, &o);
    let ms = t0.elapsed().as_secs_f64() * 1e3;
    let mut j = report_json(&c);
    j["ms"] = json!((ms * 100.0).round() / 100.0);
    if let Some(p) = out {
        let glb = gltf::export_glb(&c.to_scene("hair_cards")).map_err(|e| CliError::new(Exit::Command, "export", e.to_string()))?;
        write_file(p, &glb)?;
        j["glb"] = json!(p);
    }
    let head_s = h.unwrap_or_else(|| TriSurface { positions: s.positions.clone(), triangles: s.triangles.clone() });
    if let Some(p) = render {
        render_sheet(p, 512, &head_s, &sh, &card_layers(&c))?;
        j["render"] = json!(p);
    }
    if with_metrics {
        let m = hair::measure(
            &MetricsInput {
                card_positions: &c.positions,
                card_triangles: &c.triangles,
                guides: Some(&g),
                scalp: &s,
                head: Some(&head_s),
                chains: &c.chains,
                colliders: None,
            },
            &MetricsOptions::default(),
        );
        j["metrics"] = metrics_json(&m);
    }
    let text = format!("{}\n", serde_json::to_string_pretty(&j).unwrap_or_default());
    Ok(Out { json: j, text })
}

/// `meshforge hair-metrics`: judges any card GLB (ours or a bake).
pub fn metrics(
    cards: &str,
    guides: Option<&str>,
    scalp: &str,
    head: Option<&str>,
    objects: &[String],
    res: usize,
) -> CliResult<Out> {
    let sc = load_scene(cards)?;
    let mut keep = Scene::new();
    for o in &sc.objects {
        if objects.is_empty() || objects.contains(&o.name) {
            keep.add_object(&o.name, o.mesh.clone(), None);
        }
    }
    let c = surface_of(&keep, &[]);
    if c.triangles.is_empty() {
        return Err(CliError::command("empty", format!("{cards}: no card triangles")).hint("check --object"));
    }
    // Chains from the file's skin: hair_{k}_{i} bones in order, plus a tip.
    let mut chains: Vec<Vec<Point3>> = Vec::new();
    if let Some(sk) = sc.skeletons.first() {
        let mut m: std::collections::BTreeMap<u32, Vec<(u32, Point3)>> = Default::default();
        for b in &sk.bones {
            if let Some(rest) = b.name.rsplit(':').next().and_then(|n| n.strip_prefix("hair_")) {
                if let Some((k, i)) = rest.split_once('_') {
                    if let (Ok(k), Ok(i)) = (k.parse::<u32>(), i.parse::<u32>()) {
                        m.entry(k).or_default().push((i, [b.bind[12], b.bind[13], b.bind[14]]));
                    }
                }
            }
        }
        for (_, mut v) in m {
            v.sort_by_key(|x| x.0);
            let mut l: Vec<Point3> = v.into_iter().map(|x| x.1).collect();
            if l.len() >= 2 {
                let (a, b) = (l[l.len() - 2], l[l.len() - 1]);
                l.push([2.0 * b[0] - a[0], 2.0 * b[1] - a[1], 2.0 * b[2] - a[2]]);
            }
            chains.push(l);
        }
    }
    let g = guides.map(load_guides).transpose()?;
    let s = load_scalp(scalp)?;
    let (h, sh) = match head {
        Some(p) => {
            let (h, sh) = load_head(p)?;
            (Some(h), Some(sh))
        }
        None => (None, None),
    };
    let cols = h.as_ref().map(|hh| {
        let mut c = hair::metrics::default_colliders(&hh.positions);
        if let Some(sh) = &sh {
            if !sh.positions.is_empty() {
                c.body.clear();
                let mut lo = [f32::INFINITY; 3];
                let mut hi = [f32::NEG_INFINITY; 3];
                for p in &sh.positions {
                    for k in 0..3 {
                        lo[k] = lo[k].min(p[k]);
                        hi[k] = hi[k].max(p[k]);
                    }
                }
                let r = 0.5 * (hi[1] - lo[1]);
                let y = 0.5 * (hi[1] + lo[1]);
                let z = 0.5 * (hi[2] + lo[2]);
                c.body.push(hair::physics::Collider::Capsule { a: [lo[0] + r, y, z], b: [hi[0] - r, y, z], radius: r });
            }
        }
        c
    });
    let m = hair::measure(
        &MetricsInput {
            card_positions: &c.positions,
            card_triangles: &c.triangles,
            guides: g.as_ref(),
            scalp: &s,
            head: h.as_ref(),
            chains: &chains,
            colliders: cols.as_ref(),
        },
        &MetricsOptions {
            coverage_res: res,
            overdraw_res: res,
            ..Default::default()
        },
    );
    let j = metrics_json(&m);
    let text = format!("{}\n", serde_json::to_string_pretty(&j).unwrap_or_default());
    Ok(Out { json: j, text })
}

fn median(v: &mut [f64]) -> f64 {
    v.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
    v[v.len() / 2]
}

/// `meshforge hair-bench`: every synthetic style x tier: generation time
/// (median of `repeat`), every metric, clay renders.
pub fn bench(out_dir: &str, repeat: usize, strands: u32, res: usize) -> CliResult<Out> {
    let mut rows = Vec::new();
    let mut text = String::from(
        "| style | tier | tris/budget | cards (fill) | gen ms | bare px f/t/b | parting bare | stray | card-card pairs | card-head | overdraw mean | phys stretch % | jitter mm | stable |\n|---|---|---|---|---|---|---|---|---|---|---|---|---|---|\n",
    );
    for style in Style::ALL {
        let t0 = Instant::now();
        let g = groom(style, &SynthOptions { strands, ..Default::default() });
        let synth_ms = t0.elapsed().as_secs_f64() * 1e3;
        for tier in [Tier::Hero, Tier::Game, Tier::Phone] {
            let o = CardOptions { tier, head: Some(g.head.clone()), ..Default::default() };
            let mut times = Vec::new();
            let mut c = HairCards::default();
            for _ in 0..repeat.max(1) {
                let t = Instant::now();
                c = cards_from_guides(&g.guides, &g.scalp, &o);
                times.push(t.elapsed().as_secs_f64() * 1e3);
            }
            let gen_ms = median(&mut times);
            let t = Instant::now();
            let m = hair::measure(
                &MetricsInput {
                    card_positions: &c.positions,
                    card_triangles: &c.triangles,
                    guides: Some(&g.guides),
                    scalp: &g.scalp,
                    head: Some(&g.head),
                    chains: &c.chains,
                    colliders: Some(&g.colliders),
                },
                &MetricsOptions { coverage_res: res, overdraw_res: res, ..Default::default() },
            );
            let metrics_ms = t.elapsed().as_secs_f64() * 1e3;
            let name = format!("{}_{}", style.name().replace('-', "_"), tier.name());
            let png = format!("{out_dir}/{name}.png");
            render_sheet(&png, 384, &g.head, &g.shoulders, &card_layers(&c))?;
            let r = &c.report;
            let cv = &m.coverage.views;
            let st = m.stray.as_ref().map(|s| s.stray_cards).unwrap_or(0);
            text.push_str(&format!(
                "| {} | {} | {}/{} | {} ({}) | {:.1} | {}/{}/{} | {} | {} | {} | {} | {:.2} | {:.2} | {:.3} | {} |\n",
                style.name(), r.tier, r.triangles, r.budget, r.cards, r.fill_cards, gen_ms,
                cv[0].bare_px, cv[1].bare_px, cv[2].bare_px, m.coverage.parting_bare_px, st,
                m.intersections.card_card_pairs, m.intersections.card_head_cards, m.overdraw.mean,
                m.physics.max_stretch_pct, m.physics.jitter_mm, m.physics.stable,
            ));
            rows.push(json!({
                "style": style.name(), "tier": r.tier, "strands": g.guides.strands.len(), "synth_ms": r2(synth_ms as f32),
                "gen_ms_median": r2(gen_ms as f32), "gen_ms_all": times.iter().map(|&x| r2(x as f32)).collect::<Vec<_>>(),
                "metrics_ms": r2(metrics_ms as f32), "report": report_json(&c), "metrics": metrics_json(&m), "render": png,
            }));
        }
    }
    let j = json!({
        "format": "meshforge-hair-bench/1",
        "repeat": repeat, "strands": strands, "res": res,
        "threads": 1,
        "rows": rows,
    });
    write_file(&format!("{out_dir}/hair_bench.json"), serde_json::to_string_pretty(&j).unwrap_or_default().as_bytes())?;
    write_file(&format!("{out_dir}/hair_bench.md"), text.as_bytes())?;
    Ok(Out { json: j, text })
}
