//! UV parity cases: unwrap at hand-marked (artist) seams, re-unwrap with
//! pinned UVs, and relax (Minimize Stretch), on the parameterization
//! benchmark subset (`param_set` input, `bench-blender/param_subset.json`).
//!
//! The input builder mirrors `load_param_set` in
//! `bench-blender/blender_bench.py` (the reference definition; README "UV
//! parity inputs"): every listed OBJ in manifest order as one mesh, the
//! artist UVs per corner, the artist seams (interior edges whose faces use
//! different `vt` entries at either end) and, with `pins:
//! "seam_vertices"`, the vertices on a seam or open boundary.

use crate::{f, timed, Input, Runner};
use meshforge::attr::{AttrData, AttrDomain, UV0};
use meshforge::uv::{
    measure, relax, set_pins, unwrap, ChartMode, Flatten, RelaxOptions, UnwrapOptions,
};
use meshforge::{HalfEdgeId, Mesh, VertId};
use serde_json::{json, Value};
use std::collections::{BTreeSet, HashMap};

/// Ops this module implements.
pub const OPS: &[&str] = &[
    "uv_seams_unwrap",
    "uv_pin_reunwrap",
    "uv_relax",
    "uv_lightmap_pack",
    "uv_align_rotation",
    "uv_texel_equalise",
    "uv_udim_pack",
];

/// Artist UVs, seams and pins of a `param_set` input.
pub struct UvExtras {
    /// Per input corner, stored v down (`1 - v` in f32, as Blender's
    /// result files store it).
    pub uv: Vec<[f32; 2]>,
    /// Seam edges as sorted vertex pairs.
    pub seams: Vec<[u32; 2]>,
    /// Vertices whose corners are pinned (empty without a pins rule).
    pub pin_vertices: Vec<u32>,
}

/// Where `bench-blender/fetch_param_subset.py` put the subset.
pub(crate) fn param_dir(root: &std::path::Path) -> std::path::PathBuf {
    match std::env::var_os("MESHFORGE_PARAM_DIR") {
        Some(d) if !d.is_empty() => d.into(),
        _ => root.join(".cache").join("param-subset"),
    }
}

/// The `param_set` input (see the module docs).
pub fn param_set(p: &Value, root: &std::path::Path) -> Result<Input, String> {
    let manifest = p["manifest"]
        .as_str()
        .ok_or("param_set: manifest missing")?;
    let man: Value = serde_json::from_str(
        &std::fs::read_to_string(root.join(manifest)).map_err(|e| format!("{manifest}: {e}"))?,
    )
    .map_err(|e| format!("{manifest}: {e}"))?;
    let dir = param_dir(root);
    let mut g = Input::new();
    let mut uv: Vec<[f32; 2]> = Vec::new();
    let mut tid: Vec<u32> = Vec::new();
    for file in man["files"].as_array().ok_or("manifest files missing")? {
        let member = file["member"].as_str().ok_or("member missing")?;
        let name = member.rsplit('/').next().unwrap_or(member);
        let path = dir.join(name);
        let data = std::fs::read(&path).map_err(|e| {
            format!(
                "{}: {e} (run bench-blender/fetch_param_subset.py)",
                path.display()
            )
        })?;
        let sha = meshforge_bench_sha256(&data);
        if Some(sha.as_str()) != file["sha256"].as_str() {
            return Err(format!("{}: sha256 mismatch", path.display()));
        }
        let text = String::from_utf8(data).map_err(|e| format!("{name}: {e}"))?;
        let vbase = g.pos.len() as u32;
        let (cbase, fbase) = (g.corners.len(), g.offsets.len() - 1);
        let mut vts: Vec<[f64; 2]> = Vec::new();
        let mut ftex: Vec<[f64; 2]> = Vec::new();
        for line in text.lines() {
            let mut it = line.split_whitespace();
            match it.next() {
                Some("v") => {
                    let c: Vec<f64> = it.take(3).filter_map(|x| x.parse().ok()).collect();
                    if c.len() != 3 {
                        return Err(format!("{name}: short v line"));
                    }
                    g.p(c[0], c[1], c[2]);
                }
                Some("vt") => {
                    let c: Vec<f64> = it.take(2).filter_map(|x| x.parse().ok()).collect();
                    if c.len() != 2 {
                        return Err(format!("{name}: short vt line"));
                    }
                    vts.push([c[0], c[1]]);
                }
                Some("f") => {
                    let mut face = Vec::new();
                    for w in it {
                        let mut parts = w.split('/');
                        let vi: u32 = parts
                            .next()
                            .and_then(|x| x.parse().ok())
                            .ok_or_else(|| format!("{name}: bad f line"))?;
                        let ti: usize = parts
                            .next()
                            .and_then(|x| x.parse().ok())
                            .ok_or_else(|| format!("{name}: f line without vt"))?;
                        let t = vts.get(ti - 1).ok_or_else(|| format!("{name}: vt {ti}"))?;
                        face.push(vbase + vi - 1);
                        ftex.push(*t);
                        tid.push(ti as u32);
                    }
                    g.face(&face);
                }
                _ => {}
            }
        }
        // Per-part UV scale: the power of two nearest to sqrt(3D area / UV
        // area) over fan triangles (exact in f32; README "param_set").
        let (mut a3, mut auv) = (0.0f64, 0.0f64);
        for w in g.offsets[fbase..].windows(2) {
            let (s, e) = (w[0] as usize, w[1] as usize);
            for k in 1..(e - s).saturating_sub(1) {
                let p = |i: usize| {
                    let q = g.pos[g.corners[i] as usize];
                    [q[0] as f64, q[1] as f64, q[2] as f64]
                };
                let (p0, p1, p2) = (p(s), p(s + k), p(s + k + 1));
                let e1 = [p1[0] - p0[0], p1[1] - p0[1], p1[2] - p0[2]];
                let e2 = [p2[0] - p0[0], p2[1] - p0[1], p2[2] - p0[2]];
                let cr = [
                    e1[1] * e2[2] - e1[2] * e2[1],
                    e1[2] * e2[0] - e1[0] * e2[2],
                    e1[0] * e2[1] - e1[1] * e2[0],
                ];
                a3 += 0.5 * (cr[0] * cr[0] + cr[1] * cr[1] + cr[2] * cr[2]).sqrt();
                let t = |i: usize| ftex[i - cbase];
                let (t0, t1, t2) = (t(s), t(s + k), t(s + k + 1));
                auv += 0.5
                    * ((t1[0] - t0[0]) * (t2[1] - t0[1]) - (t2[0] - t0[0]) * (t1[1] - t0[1])).abs();
            }
        }
        let e = if a3 > 0.0 && auv > 0.0 {
            (0.5 * (a3 / auv).log2()).round() as i32
        } else {
            0
        };
        let scale = 2f32.powi(e);
        for t in ftex {
            // f32(u), f32(v) times a power of two (v up, Blender's float
            // UVs); stored v down (1 - v in f32) at the end.
            uv.push([t[0] as f32 * scale, t[1] as f32 * scale]);
        }
    }
    // Directed edge -> its two corners.
    let mut directed: HashMap<(u32, u32), (usize, usize)> = HashMap::new();
    for w in g.offsets.windows(2) {
        let (s, e) = (w[0] as usize, w[1] as usize);
        let n = e - s;
        for k in 0..n {
            let (ca, cb) = (s + k, s + (k + 1) % n);
            directed.insert((g.corners[ca], g.corners[cb]), (ca, cb));
        }
    }
    let mut seams: BTreeSet<[u32; 2]> = BTreeSet::new();
    let mut boundary: BTreeSet<[u32; 2]> = BTreeSet::new();
    for (&(a, b), &(ca, cb)) in &directed {
        match directed.get(&(b, a)) {
            None => {
                boundary.insert([a.min(b), a.max(b)]);
            }
            Some(&(rb, ra)) => {
                if a < b && (tid[ca] != tid[ra] || tid[cb] != tid[rb]) {
                    seams.insert([a, b]);
                }
            }
        }
    }
    let pin_vertices: Vec<u32> = match p.get("pins").and_then(Value::as_str) {
        None => Vec::new(),
        Some("seam_vertices") => {
            let s: BTreeSet<u32> = seams.iter().chain(&boundary).flatten().copied().collect();
            s.into_iter().collect()
        }
        Some(r) => return Err(format!("param_set: unknown pins rule {r:?}")),
    };
    if let Some(tiles) = p.get("udim_tiles").and_then(Value::as_u64) {
        udim_spread(&g, &directed, &seams, &mut uv, tiles as u32);
    }
    for t in &mut uv {
        t[1] = 1.0f32 - t[1];
    }
    g.uv_extras = Some(UvExtras {
        uv,
        seams: seams.into_iter().collect(),
        pin_vertices,
    });
    Ok(g)
}

/// Islands (faces joined across interior non-seam edges), numbered by their
/// first face; island k is shrunk by a power of two until its bounding box
/// is at most 0.9 tiles wide and tall, and moved so the box's centre is the
/// centre of tile `k % tiles` (v up; one f64 expression per corner rounded
/// to f32, exactly as `load_param_set`). The artist islands span up to
/// hundreds of tiles, so without the shrink "the tile an island is in"
/// depends on which centre is taken.
fn udim_spread(
    g: &Input,
    directed: &HashMap<(u32, u32), (usize, usize)>,
    seams: &BTreeSet<[u32; 2]>,
    uv: &mut [[f32; 2]],
    tiles: u32,
) {
    let nf = g.offsets.len() - 1;
    let mut face_of = vec![0usize; g.corners.len()];
    for f in 0..nf {
        face_of[g.offsets[f] as usize..g.offsets[f + 1] as usize].fill(f);
    }
    let mut parent: Vec<usize> = (0..nf).collect();
    fn find(p: &mut [usize], mut x: usize) -> usize {
        while p[x] != x {
            p[x] = p[p[x]];
            x = p[x];
        }
        x
    }
    for (&(a, b), &(ca, _)) in directed {
        let Some(&(rb, _)) = directed.get(&(b, a)) else {
            continue;
        };
        if a > b || seams.contains(&[a, b]) {
            continue;
        }
        let (x, y) = (
            find(&mut parent, face_of[ca]),
            find(&mut parent, face_of[rb]),
        );
        if x != y {
            parent[x.max(y)] = x.min(y);
        }
    }
    let roots: Vec<usize> = (0..nf).map(|f| find(&mut parent, f)).collect();
    let mut ids: Vec<usize> = roots.clone();
    ids.sort_unstable();
    ids.dedup();
    // Bounding box per island (min / max: exact, the same in Python).
    let mut bb: HashMap<usize, ([f64; 2], [f64; 2])> = HashMap::new();
    for (c, p) in uv.iter().enumerate() {
        let e = bb
            .entry(roots[face_of[c]])
            .or_insert(([f64::INFINITY; 2], [f64::NEG_INFINITY; 2]));
        for (k, &x) in p.iter().enumerate() {
            e.0[k] = e.0[k].min(x as f64);
            e.1[k] = e.1[k].max(x as f64);
        }
    }
    // Per island: (box centre, power-of-two scale, tile centre).
    let mut place: HashMap<usize, ([f64; 2], f64, [f64; 2])> = HashMap::new();
    for (k, r) in ids.iter().enumerate() {
        let (lo, hi) = bb[r];
        let c = [0.5 * (lo[0] + hi[0]), 0.5 * (lo[1] + hi[1])];
        let ext = (hi[0] - lo[0]).max(hi[1] - lo[1]);
        let mut s = 1.0f64;
        while ext * s > UDIM_FIT {
            s *= 0.5;
        }
        place.insert(*r, (c, s, [(k as u32 % tiles) as f64 + 0.5, 0.5]));
    }
    for (c, p) in uv.iter_mut().enumerate() {
        let (ctr, s, t) = place[&roots[face_of[c]]];
        *p = [
            ((p[0] as f64 - ctr[0]) * s + t[0]) as f32,
            ((p[1] as f64 - ctr[1]) * s + t[1]) as f32,
        ];
    }
}

/// Largest island extent (in tiles) after the UDIM spread's power-of-two
/// shrink: every island lies well inside its tile.
const UDIM_FIT: f64 = 0.9;

fn meshforge_bench_sha256(b: &[u8]) -> String {
    meshforge_bench::sha256::hex(b)
}

/// Puts the artist UVs (`uv0`), marked seams and pins on the built mesh.
/// `corner_origin` is the builder's map from half-edge to input corner; the
/// input must have built cleanly (vertex ids are the input's).
pub fn apply(m: &mut Mesh, corner_origin: &[u32], x: &UvExtras) -> Result<(), String> {
    let nh = m.halfedge_slots();
    let layer: Vec<[f32; 2]> = (0..nh)
        .map(|h| {
            let c = corner_origin[h];
            if c == u32::MAX {
                [0.0; 2]
            } else {
                x.uv[c as usize]
            }
        })
        .collect();
    m.set_attr(AttrDomain::Corner, UV0, AttrData::Vec2(layer))
        .map_err(|_| "uv layer length")?;
    for &[a, b] in &x.seams {
        let h = m
            .find_halfedge(VertId::new(a), VertId::new(b))
            .ok_or_else(|| format!("seam {a}-{b} is not an edge"))?;
        m.set_seam(h.edge(), true);
    }
    if !x.pin_vertices.is_empty() {
        let corners: Vec<HalfEdgeId> = x
            .pin_vertices
            .iter()
            .flat_map(|&v| m.vertex_outgoing(VertId::new(v)).collect::<Vec<_>>())
            .filter(|&h| m.face(h).is_some())
            .collect();
        set_pins(m, UV0, &corners, true);
    }
    Ok(())
}

fn metrics_extra(m: &Mesh, charts: usize) -> Result<Value, String> {
    let q = measure(m, UV0).ok_or("no uv layer")?;
    Ok(json!({
        "charts": charts, "flipped": q.flipped, "l2_stretch": q.l2_stretch,
        "max_stretch": q.max_stretch, "pack_efficiency": q.pack_efficiency,
    }))
}

/// The runner of a UV parity op, `None` for other ops.
pub fn prepare(op: &str, p: &Value) -> Option<Result<(String, Runner), String>> {
    if !OPS.contains(&op) {
        return None;
    }
    Some(prepare_inner(op, p))
}

fn prepare_inner(op: &str, p: &Value) -> Result<(String, Runner), String> {
    match op {
        "uv_seams_unwrap" | "uv_pin_reunwrap" => {
            let flatten = match p["method"].as_str().unwrap_or("conformal") {
                "conformal" => Flatten::Conformal,
                "minimum_stretch" => Flatten::Isometric,
                m => return Err(format!("{op}: unknown method {m:?}")),
            };
            let quality = match p["quality"].as_str().unwrap_or("standard") {
                "standard" => meshforge::uv::UvQuality::Standard,
                "high" => meshforge::uv::UvQuality::High,
                q => return Err(format!("{op}: unknown quality {q:?}")),
            };
            let opts = UnwrapOptions {
                charts: ChartMode::Seams,
                flatten,
                quality,
                margin: f(p, "margin", 0.001) as f32,
                arap_iterations: f(p, "arap_iterations", 12.0) as u32,
                ..Default::default()
            };
            let name = format!(
                "meshforge::uv::unwrap (charts at the marked seams, {}{}; skyline raster packing)",
                if flatten == Flatten::Conformal {
                    "LSCM"
                } else {
                    "LSCM + ARAP where LSCM stretches"
                },
                if op == "uv_pin_reunwrap" {
                    ", pinned UVs held (pinned charts not packed)"
                } else {
                    ""
                }
            );
            Ok((
                name,
                Box::new(move |mut m| {
                    let (t, r) = timed(|| unwrap(&mut m, &opts));
                    let r = r.map_err(|e| e.to_string())?;
                    let mut extra = metrics_extra(&m, r.charts)?;
                    extra["pinned_charts"] = json!(r.pinned_charts);
                    extra["topology_cuts"] = json!(r.topology_cuts);
                    extra["splits"] = json!(r.splits);
                    Ok((t, m, extra))
                }),
            ))
        }
        "uv_relax" => {
            let opts = RelaxOptions {
                layer: UV0.into(),
                iterations: f(p, "iterations", 20.0) as u32,
                faces: None,
            };
            Ok((
                format!(
                    "meshforge::uv::relax (ARAP per island, inversion-free line search, at most {} iterations)",
                    opts.iterations
                ),
                Box::new(move |mut m| {
                    let before = measure(&m, UV0).ok_or("no uv layer")?;
                    let (t, r) = timed(|| relax(&mut m, &opts));
                    let r = r.map_err(|e| e.to_string())?;
                    let mut extra = metrics_extra(&m, r.islands)?;
                    extra["l2_stretch_before"] = json!(before.l2_stretch);
                    extra["iterations_run"] = json!(r.iterations);
                    Ok((t, m, extra))
                }),
            ))
        }
        "uv_lightmap_pack" => {
            let islands = match p["islands"].as_str().unwrap_or("auto") {
                "auto" => meshforge::uv::LightmapIslands::Auto,
                "faces" => meshforge::uv::LightmapIslands::Faces,
                "seams" => meshforge::uv::LightmapIslands::Seams,
                i => return Err(format!("{op}: unknown islands {i:?}")),
            };
            let opts = meshforge::uv::LightmapOptions {
                layer: "uv1".into(),
                resolution: f(p, "resolution", 1024.0) as u32,
                padding_px: f(p, "padding", 2.0) as f32,
                islands,
                ..Default::default()
            };
            Ok((
                format!(
                    "meshforge::uv::lightmap_pack (islands {}, padding {} texels at {}², into uv1)",
                    p["islands"].as_str().unwrap_or("auto"),
                    opts.padding_px,
                    opts.resolution
                ),
                Box::new(move |mut m| {
                    let (t, r) = timed(|| meshforge::uv::lightmap_pack(&mut m, &opts));
                    let r = r.map_err(|e| e.to_string())?;
                    let q = measure(&m, "uv1").ok_or("no uv1 layer")?;
                    let extra = json!({
                        "charts": r.unwrap.charts, "flipped": q.flipped, "l2_stretch": q.l2_stretch,
                        "max_stretch": q.max_stretch, "pack_efficiency": q.pack_efficiency,
                        "padding_px": r.padding_px,
                    });
                    Ok((t, m, extra))
                }),
            ))
        }
        "uv_align_rotation" => Ok((
            "meshforge::uv::align (rotate every island to the axes)".into(),
            Box::new(move |mut m| {
                let (t, r) = timed(|| {
                    meshforge::uv::align(
                        &mut m,
                        UV0,
                        meshforge::uv::AlignMode::Rotate,
                        meshforge::uv::AlignAxis::Auto,
                        None,
                    )
                });
                let r = r.map_err(|e| e.to_string())?;
                let mut extra = metrics_extra(&m, r.islands)?;
                extra["max_rotation_deg"] = json!(r.max_rotation_deg);
                Ok((t, m, extra))
            }),
        )),
        "uv_texel_equalise" => Ok((
            "meshforge::uv::set_texel_density (every island to the mean density)".into(),
            Box::new(move |mut m| {
                let (t, r) = timed(|| meshforge::uv::set_texel_density(&mut [&mut m], UV0, None));
                let r = r.map_err(|e| e.to_string())?;
                let mut extra = metrics_extra(&m, r.islands.len())?;
                extra["texel_cv"] = json!(r.cv);
                Ok((t, m, extra))
            }),
        )),
        "uv_udim_pack" => {
            let opts = meshforge::uv::UdimOptions {
                assign: meshforge::uv::UdimAssign::Keep,
                margin: f(p, "margin", 0.005) as f32,
                ..Default::default()
            };
            Ok((
                "meshforge::uv::pack_udim (keep each island's tile; pack every tile)".into(),
                Box::new(move |mut m| {
                    let (t, r) = timed(|| meshforge::uv::pack_udim(&mut m, &opts));
                    let r = r.map_err(|e| e.to_string())?;
                    let mut extra = metrics_extra(&m, r.islands)?;
                    extra["tiles"] = json!(r.tiles);
                    Ok((t, m, extra))
                }),
            ))
        }
        _ => unreachable!("listed in OPS"),
    }
}
