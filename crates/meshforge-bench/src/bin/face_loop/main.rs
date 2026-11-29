//! Face/mouth refinement loop: refine the mouth of a head, retarget morphs,
//! measure, render clay before/after sheets.
//!
//! ```sh
//! target/release/face_loop --cc0 testdata/cc0/makehuman --out bench-results/local/face/loop1
//! ```
//!
//! Inputs (loop 1): the CC0 MakeHuman bodies, with synthetic morphs (jaw
//! open, smile left/right) defined analytically, so the retargeted deltas of
//! new vertices can be checked against the exact field. Renders show the head
//! and neck only (triangles below the neck and outside the neck width are
//! dropped before drawing; nothing else is written).

mod font;
mod render;

use meshforge::face::{
    detect_mouth, refine_mouth_gated, round_corners, RoundCorners, rest_quality_bad, retarget_morphs, MorphTransfer, Mouth, MouthHint, MouthOptions,
    RefineOptions, SparseDeltas,
};
use render::*;
use serde_json::{json, Value};
use std::collections::{BTreeMap, HashMap};
use std::time::Instant;

struct Head {
    name: String,
    pos: Vec<V3>,
    tris: Vec<[u32; 3]>,
}

fn load_obj(path: &str) -> Head {
    let text = std::fs::read_to_string(path).unwrap_or_else(|e| panic!("{path}: {e}"));
    let mut pos = Vec::new();
    let mut tris = Vec::new();
    for l in text.lines() {
        let mut it = l.split_whitespace();
        match it.next() {
            Some("v") => {
                let v: Vec<f32> = it.take(3).map(|x| x.parse().unwrap()).collect();
                pos.push([v[0], v[1], v[2]]);
            }
            Some("f") => {
                let ix: Vec<u32> = it
                    .map(|t| t.split('/').next().unwrap().parse::<u32>().unwrap() - 1)
                    .collect();
                for k in 1..ix.len() - 1 {
                    tris.push([ix[0], ix[k], ix[k + 1]]);
                }
            }
            _ => {}
        }
    }
    Head {
        name: path.rsplit('/').next().unwrap().trim_end_matches(".obj").to_string(),
        pos,
        tris,
    }
}

fn skeleton(path: &str) -> HashMap<String, V3> {
    let text = std::fs::read_to_string(path).unwrap_or_default();
    let mut m = HashMap::new();
    for l in text.lines().filter(|l| !l.starts_with('#')) {
        let f: Vec<&str> = l.split_whitespace().collect();
        if f.len() >= 5 {
            m.insert(
                f[0].to_string(),
                [f[2].parse().unwrap(), f[3].parse().unwrap(), f[4].parse().unwrap()],
            );
        }
    }
    m
}

// ---------------------------------------------------------------------------
// Synthetic morphs (analytic, so new vertices have an exact reference)
// ---------------------------------------------------------------------------

fn smoothstep(e0: f32, e1: f32, x: f32) -> f32 {
    let t = ((x - e0) / (e1 - e0)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

#[derive(Clone)]
struct Synth {
    jaw_pivot: V3,
    mouth: Mouth,
}

impl Synth {
    /// Jaw open (weight 1 = 20 degrees about the x axis through the jaw pivot)
    /// of everything below the plane through the lip line and the pivot,
    /// fading out beyond the lip corners, under the chin and at the back.
    fn jaw(&self, p: V3) -> V3 {
        let c = self.mouth.center;
        let j = self.jaw_pivot;
        let d = normalize(sub(j, c));
        let n = normalize(cross([1.0, 0.0, 0.0], d)); // up-ish, front
        let n = if n[1] < 0.0 { scale(n, -1.0) } else { n };
        let s = dot(sub(p, c), n);
        let xc = 0.5 * self.mouth.width;
        // Sharp at the lip line, soft out on the cheeks.
        let band = 0.0004 + 0.012 * smoothstep(xc * 0.8, xc + 0.02, p[0].abs());
        let below = 1.0 - smoothstep(-band, band, s);
        let lat = 1.0 - smoothstep(xc * 0.9, xc + 0.035, p[0].abs());
        let chin = smoothstep(c[1] - 0.095, c[1] - 0.06, p[1]);
        let back = smoothstep(j[2] - 0.03, j[2], p[2]);
        let m = below * lat * chin * back;
        if m == 0.0 {
            return [0.0; 3];
        }
        let th = 20f32.to_radians() * m;
        let q = sub(p, j);
        let (s_, c_) = th.sin_cos();
        let r = [q[0], c_ * q[1] - s_ * q[2], s_ * q[1] + c_ * q[2]];
        sub(add(r, j), p)
    }

    /// Smile on one side: the corner region pulled up, back and out.
    fn smile(&self, p: V3, side: usize) -> V3 {
        let c = self.mouth.corner_pos[side];
        let sg = if c[0] >= self.mouth.center[0] { 1.0 } else { -1.0 };
        let sigma = 0.32 * self.mouth.width;
        let r2 = dot(sub(p, c), sub(p, c));
        let g = (-r2 / (2.0 * sigma * sigma)).exp();
        let amp = 0.0065;
        scale(normalize([0.45 * sg, 0.75, -0.45]), amp * g)
    }

    fn morph(&self, k: usize, p: V3) -> V3 {
        match k {
            0 => self.jaw(p),
            1 => self.smile(p, 0),
            _ => self.smile(p, 1),
        }
    }
}

/// Morph channels: jawOpen, the smile (hlab's preset; CC0: both smile
/// sides), hlab's scream preset (CC0: none).
const MORPHS: [&str; 3] = ["jawOpen", "smile", "scream"];
/// Expressions: name, channel weights.
const EXPRS: [(&str, [f32; 3]); 5] = [
    ("neutral", [0.0, 0.0, 0.0]),
    ("smile", [0.0, 1.0, 0.0]),
    ("jaw 0.5", [0.5, 0.0, 0.0]),
    ("jaw 0.8", [0.8, 0.0, 0.0]),
    ("scream", [0.0, 0.0, 1.0]),
];

struct Variant {
    label: String,
    pos: Vec<V3>,
    tris: Vec<[u32; 3]>,
    source: Vec<u32>,
    num_old: usize,
    /// Dense deltas per morph.
    morphs: Vec<Vec<V3>>,
}

impl Variant {
    fn deformed(&self, w: &[f32; 3]) -> Vec<V3> {
        let mut p = self.pos.clone();
        for (k, m) in self.morphs.iter().enumerate() {
            if w[k] != 0.0 {
                for (q, d) in p.iter_mut().zip(m) {
                    *q = add(*q, scale(*d, w[k]));
                }
            }
        }
        p
    }
}

// ---------------------------------------------------------------------------
// Metrics
// ---------------------------------------------------------------------------

fn tri_angles(p: &[V3], t: &[u32; 3]) -> [f32; 3] {
    let [a, b, c] = t.map(|i| p[i as usize]);
    let ang = |o: V3, x: V3, y: V3| {
        let (u, v) = (normalize(sub(x, o)), normalize(sub(y, o)));
        dot(u, v).clamp(-1.0, 1.0).acos().to_degrees()
    };
    [ang(a, b, c), ang(b, c, a), ang(c, a, b)]
}

fn fnormal(p: &[V3], t: &[u32; 3]) -> V3 {
    let [a, b, c] = t.map(|i| p[i as usize]);
    normalize(cross(sub(b, a), sub(c, a)))
}

/// Welded edge -> faces map.
struct EdgeFaces {
    w: Vec<u32>,
    map: BTreeMap<(u32, u32), Vec<u32>>,
}

impl EdgeFaces {
    fn new(pos: &[V3], tris: &[[u32; 3]]) -> Self {
        let mut key: HashMap<[u32; 3], u32> = HashMap::new();
        let w: Vec<u32> = pos
            .iter()
            .map(|p| {
                let n = key.len() as u32;
                *key.entry(p.map(f32::to_bits)).or_insert(n)
            })
            .collect();
        let mut map: BTreeMap<(u32, u32), Vec<u32>> = BTreeMap::new();
        for (f, t) in tris.iter().enumerate() {
            for j in 0..3 {
                let (a, b) = (w[t[j] as usize], w[t[(j + 1) % 3] as usize]);
                map.entry((a.min(b), a.max(b))).or_default().push(f as u32);
            }
        }
        EdgeFaces { w, map }
    }
    fn faces(&self, a: u32, b: u32) -> &[u32] {
        let (a, b) = (self.w[a as usize], self.w[b as usize]);
        self.map.get(&(a.min(b), a.max(b))).map_or(&[], |v| v.as_slice())
    }
}

fn dihedral(p: &[V3], tris: &[[u32; 3]], f: u32, g: u32) -> f32 {
    let (a, b) = (fnormal(p, &tris[f as usize]), fnormal(p, &tris[g as usize]));
    dot(a, b).clamp(-1.0, 1.0).acos().to_degrees()
}

/// Crease along the loop bounding the faces within `r` of `c`.
fn corner_loop(
    v: &Variant,
    ef: &EdgeFaces,
    def: &[V3],
    c: V3,
    r: f32,
) -> (Vec<f32>, f32) {
    let inside: Vec<bool> = v
        .tris
        .iter()
        .map(|t| t.iter().all(|&i| len(sub(v.pos[i as usize], c)) < r))
        .collect();
    // Directed boundary edges a -> b with (inside face, outside face).
    let mut next: BTreeMap<u32, (u32, u32, u32)> = BTreeMap::new();
    let mut disk_max = 0f32;
    for (f, t) in v.tris.iter().enumerate() {
        if !inside[f] {
            continue;
        }
        for j in 0..3 {
            let (a, b) = (t[j], t[(j + 1) % 3]);
            let fs = ef.faces(a, b);
            if fs.len() != 2 {
                continue;
            }
            let g = if fs[0] == f as u32 { fs[1] } else { fs[0] };
            if inside[g as usize] {
                disk_max = disk_max.max(dihedral(def, &v.tris, f as u32, g));
            } else {
                next.insert(ef.w[a as usize], (ef.w[b as usize], f as u32, g));
            }
        }
    }
    let mut seq = Vec::new();
    if let Some((&start, _)) = next.iter().next() {
        let mut cur = start;
        for _ in 0..next.len() {
            let Some(&(b, f, g)) = next.get(&cur) else { break };
            seq.push(dihedral(def, &v.tris, f, g));
            cur = b;
            if cur == start {
                break;
            }
        }
    }
    (seq, disk_max)
}

fn loop_stats(seq: &[f32]) -> Value {
    if seq.is_empty() {
        return json!(null);
    }
    let n = seq.len();
    let max = seq.iter().copied().fold(0.0, f32::max);
    let min = seq.iter().copied().fold(f32::INFINITY, f32::min);
    let mean = seq.iter().sum::<f32>() / n as f32;
    let diffs: Vec<f32> = (0..n).map(|i| seq[(i + 1) % n] - seq[i]).collect();
    let rms_d = (diffs.iter().map(|d| d * d).sum::<f32>() / n as f32).sqrt();
    let tv: f32 = diffs.iter().map(|d| d.abs()).sum();
    json!({
        "edges": n,
        "max_deg": r2(max),
        "mean_deg": r2(mean),
        "step_rms_deg": r2(rms_d),
        "jaggedness": r2(tv / (2.0 * (max - min)).max(1e-6)),
    })
}

fn r2(x: f32) -> f64 {
    ((x as f64) * 100.0).round() / 100.0
}
fn r4(x: f32) -> f64 {
    ((x as f64) * 10000.0).round() / 10000.0
}

/// Umbrella-Laplacian residual of a delta field, normalised by its max magnitude.
fn delta_roughness(v: &Variant, ef: &EdgeFaces, d: &[V3], verts: &[u32]) -> (f32, f32) {
    let mut nb: Vec<Vec<u32>> = vec![Vec::new(); v.pos.len()];
    let mut rep: HashMap<u32, u32> = HashMap::new();
    for (i, &w) in ef.w.iter().enumerate() {
        rep.entry(w).or_insert(i as u32);
    }
    for &(a, b) in ef.map.keys() {
        nb[rep[&a] as usize].push(rep[&b]);
        nb[rep[&b] as usize].push(rep[&a]);
    }
    let maxd = d.iter().map(|x| len(*x)).fold(0.0, f32::max).max(1e-12);
    let mut sum = 0.0;
    let mut mx = 0f32;
    let mut cnt = 0;
    for &g in verts {
        let r = rep[&ef.w[g as usize]] as usize;
        if nb[r].is_empty() {
            continue;
        }
        let mut avg = [0f32; 3];
        for &u in &nb[r] {
            avg = add(avg, d[u as usize]);
        }
        avg = scale(avg, 1.0 / nb[r].len() as f32);
        let e = len(sub(d[r], avg)) / maxd;
        sum += e * e;
        mx = mx.max(e);
        cnt += 1;
    }
    (((sum / cnt.max(1) as f32).sqrt()), mx)
}

struct Ctx {
    mouth: Mouth,
    synth: Option<Synth>,
    patch_src: Vec<bool>,
    contact_pos: Vec<V3>,
}

fn measure(v: &Variant, ctx: &Ctx) -> Value {
    let ef = EdgeFaces::new(&v.pos, &v.tris);
    let width = ctx.mouth.width;
    let patch: Vec<bool> = v.source.iter().map(|&s| ctx.patch_src[s as usize]).collect();
    let near_contact = |p: V3, r: f32| ctx.contact_pos.iter().any(|&c| len(sub(p, c)) < r);
    let mut exprs = serde_json::Map::new();
    for (name, w) in EXPRS {
        let def = v.deformed(&w);
        let mut min_ang = 180f32;
        let mut below10 = 0;
        let mut area = 0f32;
        let mut area10 = 0f32;
        let mut flips = 0;
        let mut flipped_src = std::collections::BTreeSet::new();
        for (f, t) in v.tris.iter().enumerate() {
            if !patch[f] {
                continue;
            }
            let a = tri_angles(&def, t);
            let m = a[0].min(a[1]).min(a[2]);
            min_ang = min_ang.min(m);
            let [pa, pb, pc] = t.map(|i| v.pos[i as usize]);
            let ar = 0.5 * len(cross(sub(pb, pa), sub(pc, pa)));
            area += ar;
            if m < 10.0 {
                below10 += 1;
                area10 += ar;
            }
            if dot(fnormal(&v.pos, t), fnormal(&def, t)) < 0.0 {
                flips += 1;
                flipped_src.insert(v.source[f]);
            }
        }
        // Corner opening (front plane): mean angle of the lip-line points
        // 0.04-0.15 width from the corner, above plus below the corner's
        // inward axis; a pinched V is small, a rounded U nears 180.
        let mut opening = Vec::new();
        {
            let lat = sub(ctx.mouth.corner_pos[0], ctx.mouth.corner_pos[1]);
            let upv = normalize(cross(ctx.mouth.forward, lat));
            for (ci, &cp) in ctx.mouth.corner_pos.iter().enumerate() {
                let c = (0..v.num_old).min_by(|&a, &b| len(sub(v.pos[a], cp)).total_cmp(&len(sub(v.pos[b], cp)))).unwrap_or(0);
                let mut inw = sub(ctx.mouth.corner_pos[1 - ci], cp);
                inw = normalize(sub(inw, scale(upv, dot(inw, upv))));
                let cd = def[c];
                let (mut su, mut nu, mut sl, mut nl) = (0f32, 0, 0f32, 0);
                for (i, &p) in v.pos.iter().enumerate() {
                    if i >= v.num_old {
                        continue; // old vertices only: comparable before and after
                    }
                    let dr = len(sub(p, v.pos[c]));
                    if dr < 0.04 * width || dr > 0.15 * width || !near_contact(p, 0.08 * width) {
                        continue;
                    }
                    let r = sub(def[i], cd);
                    let (x, y) = (dot(r, inw), dot(r, upv));
                    if x <= 0.02 * width {
                        continue; // only the V's arms, inward of the corner
                    }
                    let phi = y.abs().atan2(x).to_degrees();
                    if y >= 0.0 { su += phi; nu += 1 } else { sl += phi; nl += 1 }
                }
                opening.push(r2(su / nu.max(1) as f32 + sl / nl.max(1) as f32));
            }
        }
        let mut corners = Vec::new();
        for c in ctx.mouth.corner_pos {
            let (seq, disk_max) = corner_loop(v, &ef, &def, c, 0.15 * width);
            let mut s = loop_stats(&seq);
            if let Some(o) = s.as_object_mut() {
                o.insert("disk_max_deg".into(), json!(r2(disk_max)));
            }
            corners.push(s);
        }
        // Roll band: edges within 0.1 width of the lip line.
        let rb = 0.1 * width;
        let mut band_max = 0f32;
        let mut band_sum = 0f32;
        let mut band_n = 0;
        for fs in ef.map.values() {
            if fs.len() != 2 {
                continue;
            }
            let (fa, fb) = (fs[0], fs[1]);
            let t = v.tris[fa as usize];
            let pa = t.iter().map(|&i| v.pos[i as usize]);
            let all = pa.clone().all(|p| near_contact(p, rb));
            if !all {
                continue;
            }
            let d = dihedral(&def, &v.tris, fa, fb);
            band_max = band_max.max(d);
            band_sum += d;
            band_n += 1;
        }
        exprs.insert(
            name.to_string(),
            json!({
                "min_angle_deg": r2(min_ang),
                "tris_below_10deg": below10,
                "rest_area_pct_below_10deg": r2(100.0 * area10 / area.max(1e-12)),
                "flips": flips,
                "flipped_original_triangles": flipped_src.len(),
                "corner_loop": corners,
                "corner_opening_deg": opening,
                "roll_band": {"edges": band_n, "max_dihedral_deg": r2(band_max), "mean_dihedral_deg": r2(band_sum / band_n.max(1) as f32)},
            }),
        );
    }
    // Midline vertices near the lip line (segments across the lips and roll).
    let midline = v
        .pos
        .iter()
        .filter(|p| p[0].abs() < 1e-4 && near_contact(**p, 0.12 * width))
        .count();
    // Morph smoothness and accuracy.
    let new_verts: Vec<u32> = (v.num_old as u32..v.pos.len() as u32).collect();
    let mut patch_old: Vec<u32> = Vec::new();
    {
        let mut seen = vec![false; v.num_old];
        for (f, t) in v.tris.iter().enumerate() {
            if patch[f] {
                for &i in t {
                    if (i as usize) < v.num_old && !seen[i as usize] {
                        seen[i as usize] = true;
                        patch_old.push(i);
                    }
                }
            }
        }
        patch_old.sort_unstable();
    }
    let mut morphs = serde_json::Map::new();
    for (k, name) in MORPHS.iter().enumerate() {
        let d = &v.morphs[k];
        let (rn, mn) = delta_roughness(v, &ef, d, &new_verts);
        let (ro, mo) = delta_roughness(v, &ef, d, &patch_old);
        let mut err_sum = 0f64;
        let mut err_max = 0f32;
        for &g in &new_verts {
            let Some(sy) = &ctx.synth else { break };
            let q = v.pos[g as usize];
            let gt = match k {
                0 => sy.morph(0, q),
                1 => add(sy.morph(1, q), sy.morph(2, q)),
                _ => [0.0; 3],
            };
            let e = len(sub(gt, d[g as usize]));
            err_sum += (e * e) as f64;
            err_max = err_max.max(e);
        }
        let n = new_verts.len().max(1) as f64;
        morphs.insert(
            name.to_string(),
            json!({
                "roughness_new_rms": r4(rn), "roughness_new_max": r4(mn),
                "roughness_old_patch_rms": r4(ro), "roughness_old_patch_max": r4(mo),
                "gt_error_new_rms_mm": r4(((err_sum / n).sqrt() * 1000.0) as f32),
                "gt_error_new_max_mm": r4(err_max * 1000.0),
            }),
        );
    }
    json!({
        "vertices": v.pos.len(),
        "new_vertices": v.pos.len() - v.num_old,
        "triangles": v.tris.len(),
        "midline_vertices_near_lip_line": midline,
        "expressions": exprs,
        "morphs": morphs,
    })
}

// ---------------------------------------------------------------------------

struct Built {
    before: Variant,
    linear: Variant,
    smooth: Variant,
    frames: Variant,
    ctx: Ctx,
    levels: Vec<u8>,
    scale: f32,
    time_ms: f64,
    morph_entries_added: usize,
    refined: meshforge::face::Refined,
    /// Other geometry drawn with the head (hlab hero: eyes, teeth, tongue,
    /// mouth bag), and its teeth/gum/bag/tongue triangles for the gap.
    extra: Option<(Variant, Vec<u32>)>,
}

/// Draws the extra geometry first, then clears its ids so per-pixel ids
/// refer to the head mesh only.
fn draw_extra(t: &mut Tile, cam: &Camera, b: &Built, w: &[f32; 3]) {
    if let Some((x, _)) = &b.extra {
        let keep = head_keep(x, &b.ctx.mouth);
        t.clay(cam, &x.deformed(w), &x.tris, &keep);
        for id in t.id.iter_mut() {
            *id = u32::MAX;
        }
    }
}

fn hint(skel: &HashMap<String, V3>) -> MouthHint {
    let tongue = skel.get("tongue03").copied().unwrap_or([0.0, 0.655, 0.135]);
    MouthHint {
        center: add(tongue, [0.0, 0.0, 0.02]),
        radius: 0.03,
        up: [0.0, 1.0, 0.0],
        forward: [0.0, 0.0, 1.0],
    }
}

/// Corner rounding on the jaw-open channel (`FACE_ROUND` strength,
/// default 0 = off).
fn round_opts() -> RoundCorners {
    let st: f32 = std::env::var("FACE_ROUND").ok().and_then(|v| v.parse().ok()).unwrap_or(0.0);
    let env = |k: &str, d: f32| std::env::var(k).ok().and_then(|v| v.parse().ok()).unwrap_or(d);
    let dflt = RoundCorners::default();
    RoundCorners {
        strength: st,
        out: if st > 0.0 { env("FACE_ROUND_OUT", dflt.out) } else { 0.0 },
        arc: env("FACE_ROUND_ARC", dflt.arc),
        spread: env("FACE_ROUND_SPREAD", dflt.spread),
        ..dflt
    }
}

thread_local! {
    /// jawOpen's weight inside each channel (jaw, smile preset, scream preset).
    static JAW_IN: std::cell::Cell<[f32; 3]> = const { std::cell::Cell::new([1.0, 0.0, 0.0]) };
}

/// The shipped transfer: Frames; then the jaw-open channel's corners
/// rounded, and that correction added to the channels that mix in jaw open.
fn xfer(head: &Head, mouth: &Mouth, r: &meshforge::face::Refined, sparse: &[SparseDeltas]) -> Vec<SparseDeltas> {
    let mut m = retarget_morphs(&head.pos, &head.tris, r, sparse, MorphTransfer::Frames);
    let ro = round_opts();
    if ro.strength > 0.0 && !m.is_empty() {
        let n = r.positions.len();
        let before = m[0].to_dense(n);
        let skin = meshforge::face::same_component(&r.positions, &r.triangles, mouth.corners[0]);
        round_corners(&r.positions, mouth, &mut m[0], &ro, Some(&skin));
        let after = m[0].to_dense(n);
        let jw = JAW_IN.with(|c| c.get());
        for (k, ch) in m.iter_mut().enumerate().skip(1) {
            if jw[k] == 0.0 {
                continue;
            }
            let mut d = ch.to_dense(n);
            for i in 0..n {
                for a in 0..3 {
                    d[i][a] += jw[k] * (after[i][a] - before[i][a]);
                }
            }
            *ch = SparseDeltas::from_dense(&d);
        }
    }
    m
}

/// Acceptance gate: original triangles (not flipped before) with a child
/// that flips under a test expression (Frames retarget).
fn new_flips(head: &Head, mouth: &Mouth, dense: &[Vec<V3>], sparse: &[SparseDeltas], r: &meshforge::face::Refined) -> Vec<u32> {
    let mut bad = Vec::new();
    let _ = mouth;
    // The refinement is gated on its own (Frames); corner rounding is a
    // separate edit, checked separately.
    let fm = retarget_morphs(&head.pos, &head.tris, r, sparse, MorphTransfer::Frames);
    let n_all = r.positions.len();
    let fd: Vec<Vec<V3>> = fm.iter().map(|s| s.to_dense(n_all)).collect();
    let deform = |base: &[V3], m: &[Vec<V3>], w: &[f32; 3]| {
        let mut p = base.to_vec();
        for (k, d) in m.iter().enumerate() {
            if w[k] != 0.0 {
                for (q, e) in p.iter_mut().zip(d) {
                    *q = add(*q, scale(*e, w[k]));
                }
            }
        }
        p
    };
    for (_, w) in EXPRS.iter().skip(1) {
        let db = deform(&head.pos, dense, w);
        let da = deform(&r.positions, &fd, w);
        let flipped_before: Vec<bool> =
            head.tris.iter().map(|t| dot(fnormal(&head.pos, t), fnormal(&db, t)) < 0.0).collect();
        let nt = head.tris.len();
        let dbg = std::env::var("FACE_GATE_DEBUG").is_ok();
        let (mut nflip, mut nang, mut ncount) = (0, 0, 0);
        let mut cmin = vec![f32::INFINITY; nt];
        let mut cbad = vec![0u32; nt];
        for (t, &src) in r.triangles.iter().zip(&r.source) {
            if !flipped_before[src as usize] && dot(fnormal(&r.positions, t), fnormal(&da, t)) < 0.0 {
                bad.push(src);
                nflip += 1;
            }
            let a = tri_angles(&da, t);
            let m = a[0].min(a[1]).min(a[2]);
            let s = src as usize;
            cmin[s] = cmin[s].min(m);
            cbad[s] += (m < 10.0) as u32;
        }
        // Deformed quality: no child sharper than min(parent, 10 deg).
        for s in 0..nt {
            if cmin[s].is_finite() {
                let a = tri_angles(&db, &head.tris[s]);
                let pm = a[0].min(a[1]).min(a[2]);
                if cmin[s] < pm.min(10.0) - 0.05 {
                    bad.push(s as u32);
                    nang += 1;
                } else if pm < 10.0 && cbad[s] > 1 {
                    // Allowed: a sliver's children no sharper than it.
                    ncount += 1;
                }
            }
        }
        if dbg {
            eprintln!("  expr {w:?}: flip {nflip}, sharper {nang}, more-under-10 {ncount}");
        }
    }
    bad
}

/// Corner levels for this run (`FACE_CORNER_LEVELS`, default 2).
fn corner_levels() -> u8 {
    std::env::var("FACE_CORNER_LEVELS").ok().and_then(|v| v.parse().ok()).unwrap_or(2)
}

fn build(
    head: &Head,
    mouth: &Mouth,
    landmarks: &Mouth,
    dense: Vec<Vec<V3>>,
    synth: Option<&Synth>,
    budget: usize,
) -> Result<Built, String> {
    let opts = MouthOptions { corner_levels: corner_levels(), ..MouthOptions::default() };
    let sparse: Vec<SparseDeltas> = dense.iter().map(|d| SparseDeltas::from_dense(d)).collect();
    let ro = RefineOptions::default();
    // Time: budgeted refinement + Frames retarget, best of 5.
    let mut best = f64::INFINITY;
    let mut res = None;
    for _ in 0..5 {
        let t0 = Instant::now();
        let (r, lv, sc) = refine_mouth_gated(&head.pos, &head.tris, mouth, &opts, budget, &ro, |r| {
            let mut bad = rest_quality_bad(&head.pos, &head.tris, r);
            let nrest = bad.len();
            bad.extend(new_flips(head, mouth, &dense, &sparse, r));
            if std::env::var("FACE_GATE_DEBUG").is_ok() {
                eprintln!("gate: +{} tris, rest-bad {}, deformed-bad {}", r.added_triangles(), nrest, bad.len() - nrest);
                for &f in bad.iter().take(3) {
                    let kids: Vec<usize> = (0..r.triangles.len()).filter(|&i| r.source[i] == f).collect();
                    let t = head.tris[f as usize];
                    let a = tri_angles(&head.pos, &t);
                    let ka: Vec<f32> = kids.iter().map(|&i| { let q = tri_angles(&r.positions, &r.triangles[i]); q[0].min(q[1]).min(q[2]) }).collect();
                    eprintln!("   bad {f} verts {t:?} angles {a:?} kids {} kid-min {ka:?}", kids.len());
                }
            }
            bad.sort_unstable();
            bad.dedup();
            bad
        })
        .map_err(|e| e.to_string())?;
        let m = xfer(head, mouth, &r, &sparse);
        best = best.min(t0.elapsed().as_secs_f64() * 1000.0);
        res = Some((r, lv, sc, m));
    }
    let (r, levels, scale, fm) = res.unwrap();
    let lm = retarget_morphs(&head.pos, &head.tris, &r, &sparse, MorphTransfer::Linear);
    let sm = retarget_morphs(&head.pos, &head.tris, &r, &sparse, MorphTransfer::Frames);
    let n_all = r.positions.len();
    let morph_entries_added = fm.iter().zip(&sparse).map(|(a, b)| a.indices.len() - b.indices.len()).sum();
    let patch_src: Vec<bool> = head
        .tris
        .iter()
        .map(|t| t.iter().any(|&i| levels[i as usize] > 0))
        .collect();
    let before = Variant {
        label: "before".into(),
        pos: head.pos.clone(),
        tris: head.tris.clone(),
        source: (0..head.tris.len() as u32).collect(),
        num_old: head.pos.len(),
        morphs: dense,
    };
    let mk = |label: &str, m: &[SparseDeltas]| Variant {
        label: label.into(),
        pos: r.positions.clone(),
        tris: r.triangles.clone(),
        source: r.source.clone(),
        num_old: head.pos.len(),
        morphs: m.iter().map(|s| s.to_dense(n_all)).collect(),
    };
    Ok(Built {
        linear: mk("after linear", &lm),
        smooth: mk("after frames", &sm),
        frames: mk("after", &fm),
        before,
        ctx: Ctx {
            mouth: landmarks.clone(),
            synth: synth.cloned(),
            patch_src,
            contact_pos: mouth.contact_pos.clone(),
        },
        levels,
        scale,
        time_ms: best,
        morph_entries_added,
        refined: r,
        extra: None,
    })
}

/// Option (b): refine at full, then decimate to a tier's triangle count with
/// and without locking the refined patch; how much of the patch survives.
fn decimate_survival(full: &Head, b: &Built, target: usize) -> Value {
    use meshforge::ops::{decimate, DecimateOptions, DecimateTarget};
    use meshforge::{Mesh, VertId};
    let flat: Vec<u32> = b.refined.triangles.iter().flatten().copied().collect();
    let n_old = full.pos.len();
    let mut out = serde_json::Map::new();
    for lock in [false, true] {
        let (mut m, rep) = Mesh::from_triangles_with_report(&b.refined.positions, &flat).unwrap();
        let origin = rep.vertex_origin.clone();
        let mut opts = DecimateOptions::default();
        if lock {
            // Lock every vertex of the refined patch (new vertices and the old
            // vertices of refined triangles).
            let mut inpatch = vec![false; b.refined.positions.len()];
            for (t, &src) in b.refined.triangles.iter().zip(&b.refined.source) {
                if b.ctx.patch_src[src as usize] {
                    for &i in t {
                        inpatch[i as usize] = true;
                    }
                }
            }
            opts.locked_vertices = (0..origin.len())
                .filter(|&v| inpatch[origin[v] as usize])
                .map(|v| VertId::new(v as u32))
                .collect();
        }
        let res = decimate(&mut m, DecimateTarget::Triangles(target), &opts).unwrap();
        let new_total = origin.iter().filter(|&&o| o as usize >= n_old).count();
        let survived = res
            .vertex_map
            .iter()
            .enumerate()
            .filter(|(v, nv)| nv.is_some() && origin.get(*v).is_some_and(|&o| o as usize >= n_old))
            .count();
        out.insert(
            if lock { "locked_patch" } else { "unlocked" }.into(),
            json!({"triangles_after": res.triangles_after, "new_vertices": new_total, "new_vertices_surviving": survived}),
        );
    }
    let patch_tris = b.refined.source.iter().filter(|&&s| b.ctx.patch_src[s as usize]).count();
    out.insert("full_patch_triangles_kept_when_locked".into(), json!(patch_tris));
    Value::Object(out)
}

fn head_keep(v: &Variant, mouth: &Mouth) -> Vec<bool> {
    let cy = mouth.center[1];
    v.tris
        .iter()
        .map(|t| {
            t.iter().all(|&i| {
                let p = v.pos[i as usize];
                p[1] > cy - 0.10 && p[0].abs() < 0.11
            })
        })
        .collect()
}

const BG: [f32; 3] = [0.13, 0.14, 0.16];


/// Blind clay sheet for a judging council: no wireframe, no landmarks, the
/// two meshes as "P" and "Q" in an order fixed by a hash of the tag (the key
/// is returned, written by the caller to a separate file).
/// Rows: neutral, smile, jaw 0.8 (front) and smile (3/4); columns: P head,
/// Q head, P mouth, Q mouth.
fn render_blind(b: &Built, dir: &str, tag: &str) -> (String, bool) {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for c in tag.bytes().chain(*b"face-council-v1") {
        h = (h ^ c as u64).wrapping_mul(0x100_0000_01b3);
    }
    let swap = (h >> 17) & 1 == 1; // true: P = after
    let (p, q) = if swap { (&b.frames, &b.before) } else { (&b.before, &b.frames) };
    let mouth = &b.ctx.mouth;
    let keep0 = head_keep(&b.before, mouth);
    let mut lo = [f32::INFINITY; 3];
    let mut hi = [f32::NEG_INFINITY; 3];
    for (f, t) in b.before.tris.iter().enumerate() {
        if keep0[f] {
            for &i in t {
                let v = b.before.pos[i as usize];
                for d in 0..3 {
                    lo[d] = lo[d].min(v[d]);
                    hi[d] = hi[d].max(v[d]);
                }
            }
        }
    }
    let hc = scale(add(lo, hi), 0.5);
    let (tw, th) = (300usize, 360usize);
    let upp_head = ((hi[1] - lo[1]) / (th as f32 * 0.86)).max((hi[0] - lo[0]).max(hi[2] - lo[2]) / (tw as f32 * 0.86));
    let upp_mouth = 1.6 * mouth.width / tw as f32;
    let rows: [(&str, [f32; 3], f32); 7] = [
        ("NEUTRAL", EXPRS[0].1, 0.0),
        ("SMILE", EXPRS[1].1, 0.0),
        ("JAW 0.5", EXPRS[2].1, 0.0),
        ("JAW 0.8", EXPRS[3].1, 0.0),
        ("SCREAM", EXPRS[4].1, 0.0),
        ("3/4 SMILE", EXPRS[1].1, -38.0),
        ("3/4 JAW 0.8", EXPRS[3].1, -38.0),
    ];
    let mut tiles = Vec::new();
    for (name, w, yaw) in rows {
        for close in [false, true] {
            for (lab, v) in [("P", p), ("Q", q)] {
                let keep = head_keep(v, mouth);
                let def = v.deformed(&w);
                let cam = if close {
                    let mc = if name.contains("JAW") || name == "SCREAM" { add(mouth.center, [0.0, -0.006, 0.0]) } else { mouth.center };
                    Camera { yaw, center: mc, upp: upp_mouth }
                } else {
                    Camera { yaw, center: hc, upp: upp_head }
                };
                let mut t = Tile::new(tw, th, BG);
                draw_extra(&mut t, &cam, b, &w);
                t.clay(&cam, &def, &v.tris, &keep);
                t.text(6, 6, 3, lab, [0.95, 0.9, 0.6]);
                t.text(6, th - 22, 2, name, [0.95, 0.9, 0.6]);
                tiles.push(t);
            }
        }
    }
    let (w, h2, rgb) = sheet(&tiles, 4, 6, BG);
    std::fs::create_dir_all(dir).unwrap();
    let path = format!("{dir}/{tag}.png");
    std::fs::write(&path, png(w, h2, &rgb)).unwrap();
    (path, swap)
}
fn render_sheets(b: &Built, out: &str, tag: &str) -> Value {
    let mouth = &b.ctx.mouth;
    let views = [("front", 0f32), ("3/4", -38f32)];
    let variants = [&b.before, &b.frames];
    // Head framing from the neutral cropped "before" mesh.
    let keep0 = head_keep(&b.before, mouth);
    let mut lo = [f32::INFINITY; 3];
    let mut hi = [f32::NEG_INFINITY; 3];
    for (f, t) in b.before.tris.iter().enumerate() {
        if keep0[f] {
            for &i in t {
                let p = b.before.pos[i as usize];
                for d in 0..3 {
                    lo[d] = lo[d].min(p[d]);
                    hi[d] = hi[d].max(p[d]);
                }
            }
        }
    }
    let hc = scale(add(lo, hi), 0.5);
    let (tw, th) = (300usize, 360usize);
    let upp_head = ((hi[1] - lo[1]) / (th as f32 * 0.86)).max((hi[0] - lo[0]).max(hi[2] - lo[2]) / (tw as f32 * 0.86));
    let (mw, mh) = (360usize, 270usize);
    let upp_mouth = 1.5 * mouth.width / mw as f32;
    let mut head_tiles = Vec::new();
    let mut mouth_tiles = Vec::new();
    let mut roll_px = serde_json::Map::new();
    let roll_faces = |v: &Variant| -> Vec<bool> {
        v.tris
            .iter()
            .map(|t| {
                t.iter().all(|&i| {
                    let p = v.pos[i as usize];
                    b.ctx.contact_pos.iter().any(|&c| len(sub(p, c)) < 0.1 * mouth.width)
                })
            })
            .collect()
    };
    for (vname, yaw) in views {
        for v in variants {
            let keep = head_keep(v, mouth);
            let rf = roll_faces(v);
            for (ename, w) in EXPRS {
                let def = v.deformed(&w);
                let cam = Camera { yaw, center: hc, upp: upp_head };
                let mut t = Tile::new(tw, th, BG);
                draw_extra(&mut t, &cam, b, &w);
                t.clay(&cam, &def, &v.tris, &keep);
                let lab = format!("{} {} {}", v.label.to_uppercase(), vname, ename.to_uppercase());
                t.text(6, 6, 2, &lab, [0.95, 0.9, 0.6]);
                head_tiles.push(t);
                // Mouth close-up with wireframe (new edges blue), landmarks.
                let mc = if ename.starts_with("jaw") || ename == "scream" { add(mouth.center, [0.0, -0.006, 0.0]) } else { mouth.center };
                let cam = Camera { yaw, center: mc, upp: upp_mouth };
                let mut t = Tile::new(mw, mh, BG);
                draw_extra(&mut t, &cam, b, &w);
                t.clay(&cam, &def, &v.tris, &keep);
                let px = t.id.iter().filter(|&&id| id != u32::MAX && rf[id as usize]).count();
                roll_px.insert(format!("{} {} {}", v.label, vname, ename), json!(px));
                let mut drawn = std::collections::HashSet::new();
                for (f, tri) in v.tris.iter().enumerate() {
                    if !keep[f] {
                        continue;
                    }
                    for j in 0..3 {
                        let (a, c) = (tri[j], tri[(j + 1) % 3]);
                        if !drawn.insert((a.min(c), a.max(c))) {
                            continue;
                        }
                        let (pa, pc) = (def[a as usize], def[c as usize]);
                        if len(sub(pa, mc)) > 1.6 * mouth.width {
                            continue;
                        }
                        let isnew = a as usize >= v.num_old || c as usize >= v.num_old;
                        let col = if isnew { [0.15, 0.45, 0.95] } else { [0.08, 0.08, 0.1] };
                        t.line(&cam, pa, pc, col, if isnew { 0.75 } else { 0.55 });
                    }
                }
                for &c in &mouth.corner_pos {
                    let near = (0..v.pos.len())
                        .min_by(|&x, &y| len(sub(v.pos[x], c)).total_cmp(&len(sub(v.pos[y], c))))
                        .unwrap_or(0);
                    t.dot(&cam, def[near], 3, [0.95, 0.2, 0.15]);
                }
                t.text(6, 6, 2, &lab, [0.95, 0.9, 0.6]);
                mouth_tiles.push(t);
            }
        }
    }
    let (w, h, rgb) = sheet(&head_tiles, EXPRS.len(), 6, BG);
    let p1 = format!("{out}/{tag}_clay_head.png");
    std::fs::write(&p1, png(w, h, &rgb)).unwrap();
    let (w, h, rgb) = sheet(&mouth_tiles, EXPRS.len(), 6, BG);
    let p2 = format!("{out}/{tag}_mouth_wire.png");
    std::fs::write(&p2, png(w, h, &rgb)).unwrap();
    json!({"sheets": [p1, p2], "roll_visible_px": roll_px})
}



// ---------------------------------------------------------------------------
// Lip-to-teeth gap at the canine (hlab request): teeth/gum are the mesh's
// connected components (welded by position) other than the skin component,
// lying behind the lip line near the mouth. Inner-lip edge points are the
// lip contact positions (and, after refinement, every vertex whose parents
// are all contact vertices) in the canine band: 0.22..0.48 of the mouth
// width from the centre, each side. Gap = distance from each edge point to
// the nearest teeth triangle, under the expression.
// ---------------------------------------------------------------------------

/// Moller-Trumbore ray/triangle hit distance (both sides).
fn ray_tri(o: V3, d: V3, a: V3, b: V3, c: V3) -> Option<f32> {
    let (e1, e2) = (sub(b, a), sub(c, a));
    let pv = cross(d, e2);
    let det = dot(e1, pv);
    if det.abs() < 1e-12 {
        return None;
    }
    let inv = 1.0 / det;
    let tv = sub(o, a);
    let u = dot(tv, pv) * inv;
    if !(0.0..=1.0).contains(&u) {
        return None;
    }
    let qv = cross(tv, e1);
    let w = dot(d, qv) * inv;
    if w < 0.0 || u + w > 1.0 {
        return None;
    }
    let h = dot(e2, qv) * inv;
    (h > 0.0).then_some(h)
}

fn closest_on_tri(p: V3, a: V3, b: V3, c: V3) -> V3 {
    // Ericson, Real-Time Collision Detection, 5.1.5.
    let (ab, ac, ap) = (sub(b, a), sub(c, a), sub(p, a));
    let (d1, d2) = (dot(ab, ap), dot(ac, ap));
    if d1 <= 0.0 && d2 <= 0.0 {
        return a;
    }
    let bp = sub(p, b);
    let (d3, d4) = (dot(ab, bp), dot(ac, bp));
    if d3 >= 0.0 && d4 <= d3 {
        return b;
    }
    let vc = d1 * d4 - d3 * d2;
    if vc <= 0.0 && d1 >= 0.0 && d3 <= 0.0 {
        return add(a, scale(ab, d1 / (d1 - d3)));
    }
    let cp = sub(p, c);
    let (d5, d6) = (dot(ab, cp), dot(ac, cp));
    if d6 >= 0.0 && d5 <= d6 {
        return c;
    }
    let vb = d5 * d2 - d1 * d6;
    if vb <= 0.0 && d2 >= 0.0 && d6 <= 0.0 {
        return add(a, scale(ac, d2 / (d2 - d6)));
    }
    let va = d3 * d6 - d5 * d4;
    if va <= 0.0 && (d4 - d3) >= 0.0 && (d5 - d6) >= 0.0 {
        return add(b, scale(sub(c, b), (d4 - d3) / ((d4 - d3) + (d5 - d6))));
    }
    let den = 1.0 / (va + vb + vc);
    add(a, add(scale(ab, vb * den), scale(ac, vc * den)))
}

/// Component id per vertex (welded by exact position).
fn components(pos: &[V3], tris: &[[u32; 3]]) -> Vec<u32> {
    let mut key: HashMap<[u32; 3], u32> = HashMap::new();
    let rep: Vec<u32> = pos
        .iter()
        .enumerate()
        .map(|(i, p)| *key.entry(p.map(f32::to_bits)).or_insert(i as u32))
        .collect();
    let mut par: Vec<u32> = (0..pos.len() as u32).collect();
    fn find(par: &mut [u32], mut x: u32) -> u32 {
        while par[x as usize] != x {
            par[x as usize] = par[par[x as usize] as usize];
            x = par[x as usize];
        }
        x
    }
    for t in tris {
        let a = find(&mut par, rep[t[0] as usize]);
        for &v in &t[1..] {
            let b = find(&mut par, rep[v as usize]);
            if a != b {
                let (lo, hi) = (a.min(b), a.max(b));
                par[hi as usize] = lo;
            }
        }
        let _ = a;
    }
    // Second pass: path-compress everything.
    (0..pos.len() as u32).map(|i| { let r = rep[i as usize]; find(&mut par, r) }).collect()
}

struct Teeth {
    /// Separate teeth/gum components found (else `tris` is the interior).
    separate: bool,
    tris: Vec<u32>,
    comps: usize,
    edge_old: Vec<u32>,
    side: Vec<i8>,
}

/// Teeth/gum triangles and the canine-band inner-lip edge vertices of a
/// variant. `None` when no teeth component lies behind the lips.
fn teeth_parts(v: &Variant, mouth: &Mouth, parents: Option<&meshforge::face::ParentMap>) -> Option<Teeth> {
    let comp = components(&v.pos, &v.tris);
    let w = mouth.width;
    let lat = normalize(sub(mouth.corner_pos[0], mouth.corner_pos[1]));
    let fwd = mouth.forward;
    let skin = comp[mouth.corners[0] as usize];
    let mut stats: BTreeMap<u32, (usize, V3, usize)> = BTreeMap::new();
    for (i, p) in v.pos.iter().enumerate() {
        let e = stats.entry(comp[i]).or_insert((0, [0.0; 3], 0));
        e.0 += 1;
        if len(sub(*p, mouth.center)) < 1.5 * w {
            e.1 = add(e.1, *p);
            e.2 += 1;
        }
    }
    let teeth_comps: Vec<u32> = stats
        .iter()
        .filter(|(&c, s)| {
            c != skin && s.2 > 0 && {
                let cen = scale(s.1, 1.0 / s.2 as f32);
                dot(sub(cen, mouth.center), fwd) < 0.0 && (cen[1] - mouth.center[1]).abs() < 0.8 * w
            }
        })
        .map(|(&c, _)| c)
        .collect();
    // Without separate teeth, the "interior": skin triangles at least 4 mm
    // behind the lip line, within 0.7 width of the centre (mouth bag, gums).
    let depth = |p: V3| {
        let c = mouth
            .contact_pos
            .iter()
            .min_by(|a, b| len(sub(**a, p)).total_cmp(&len(sub(**b, p))))
            .copied()
            .unwrap_or(mouth.center);
        dot(sub(c, p), fwd)
    };
    let tris: Vec<u32> = v
        .tris
        .iter()
        .enumerate()
        .filter(|(_, t)| {
            if teeth_comps.is_empty() {
                t.iter().all(|&i| {
                    let p = v.pos[i as usize];
                    comp[i as usize] == skin && depth(p) >= 0.004 && len(sub(p, mouth.center)) < 0.7 * w
                })
            } else {
                teeth_comps.contains(&comp[t[0] as usize])
            }
        })
        .map(|(f, _)| f as u32)
        .collect();
    let mut is_contact = vec![false; v.pos.len()];
    for &c in &mouth.contact {
        if (c as usize) < is_contact.len() {
            is_contact[c as usize] = true;
        }
    }
    if let Some(pm) = parents {
        for (k, pr) in pm.parents.iter().enumerate() {
            let i = pm.num_old + k;
            if is_contact[pr[0] as usize] && is_contact[pr[1] as usize] {
                is_contact[i] = true;
            }
        }
    }
    let mut edge_old = Vec::new();
    let mut side = Vec::new();
    for i in 0..v.pos.len() {
        if !is_contact[i] || comp[i] != skin {
            continue;
        }
        let x = dot(sub(v.pos[i], mouth.center), lat) / w;
        if x.abs() >= 0.22 && x.abs() <= 0.48 {
            edge_old.push(i as u32);
            side.push(if x > 0.0 { 0 } else { 1 });
        }
    }
    Some(Teeth { separate: !teeth_comps.is_empty(), tris, comps: teeth_comps.len(), edge_old, side })
}

fn canine_gap(
    v: &Variant,
    mouth: &Mouth,
    parents: Option<&meshforge::face::ParentMap>,
    ext: Option<&(Variant, Vec<u32>)>,
) -> Value {
    let Some(mut t) = teeth_parts(v, mouth, parents) else {
        return json!({"teeth_found": false});
    };
    if ext.is_some() {
        t.separate = true;
        t.comps = 0;
    }
    let mut ex = serde_json::Map::new();
    for (name, w) in EXPRS {
        let def = v.deformed(&w);
        // Teeth geometry: the other primitive (hero) or this mesh's pieces.
        let (tpos, ttris): (Vec<V3>, Vec<[u32; 3]>) = match ext {
            Some((x, list)) => (x.deformed(&w), list.iter().map(|&f| x.tris[f as usize]).collect()),
            None => (def.clone(), t.tris.iter().map(|&f| v.tris[f as usize]).collect()),
        };
        let own = ext.is_none();
        let mut per = [Vec::new(), Vec::new()];
        for (k, &i) in t.edge_old.iter().enumerate() {
            let p = def[i as usize];
            let d = ttris
                .iter()
                .map(|tri| {
                    let [a, b, c] = tri.map(|j| tpos[j as usize]);
                    len(sub(p, closest_on_tri(p, a, b, c)))
                })
                .fold(f32::INFINITY, f32::min);
            per[t.side[k] as usize].push(d * 1000.0);
        }
        let st = |x: &Vec<f32>| {
            let n = x.len().max(1) as f32;
            json!({"edge_points": x.len(), "mean_mm": r2(x.iter().sum::<f32>() / n), "max_mm": r2(x.iter().fold(0f32, |a, &b| a.max(b)))})
        };
        // Void depth: from each edge point on the side the 3/4 camera sees
        // (character's left), along the camera's view ray, the distance to
        // the first interior/teeth triangle hit (capped at 50 mm = "open").
        let (sy, cy) = (-38f32).to_radians().sin_cos();
        let d = [sy, 0.0, -cy];
        let mut vd = Vec::new();
        for (k, &i) in t.edge_old.iter().enumerate() {
            if t.side[k] != 0 {
                continue;
            }
            let o = add(def[i as usize], scale(d, 0.0005));
            let mut best = 0.05f32;
            for tri in &ttris {
                if own && tri.contains(&i) {
                    continue;
                }
                let [a, b, c] = tri.map(|j| tpos[j as usize]);
                if let Some(h) = ray_tri(o, d, a, b, c) {
                    best = best.min(h);
                }
            }
            vd.push(best * 1000.0);
        }
        ex.insert(name.into(), json!({"left": st(&per[0]), "right": st(&per[1]), "void_depth_3q_left": st(&vd)}));
    }
    let nt = ext.map(|e| e.1.len()).unwrap_or(t.tris.len());
    json!({"teeth_found": t.separate, "teeth_source": if ext.is_some() { "hero mouth primitive (teeth_upper, teeth_lower, teeth_bag, tongue)" } else if t.separate { "separate pieces in this primitive" } else { "none: skin interior 4 mm behind the lips" }, "teeth_components": t.comps, "teeth_triangles": nt, "by_expression": Value::Object(ex)})
}

/// Segment (a, b) against triangle: crossing strictly inside the segment.
fn seg_tri(a: V3, b: V3, t: [V3; 3]) -> bool {
    match ray_tri(a, sub(b, a), t[0], t[1], t[2]) {
        Some(h) => h > 1e-6 && h < 1.0 - 1e-6,
        None => false,
    }
}

fn tris_cross(p: [V3; 3], q: [V3; 3]) -> bool {
    (0..3).any(|j| seg_tri(p[j], p[(j + 1) % 3], q)) || (0..3).any(|j| seg_tri(q[j], q[(j + 1) % 3], p))
}

/// Interpenetration near the mouth under each open expression: lip skin
/// against itself (non-adjacent triangles crossing: upper lip through lower)
/// and lip skin against the teeth, mouth bag and tongue. Counts crossing
/// triangle pairs.
fn lip_checks(v: &Variant, mouth: &Mouth, ext: Option<&(Variant, Vec<u32>)>) -> Value {
    let w = mouth.width;
    let skin = meshforge::face::same_component(&v.pos, &v.tris, mouth.corners[0]);
    let near: Vec<usize> = (0..v.tris.len())
        .filter(|&f| v.tris[f].iter().all(|&i| skin[i as usize] && len(sub(v.pos[i as usize], mouth.center)) < 0.6 * w))
        .collect();
    let key = |p: V3| p.map(f32::to_bits);
    let mut out = serde_json::Map::new();
    for (name, wts) in EXPRS {
        if name == "neutral" || name == "smile" {
            continue;
        }
        let def = v.deformed(&wts);
        let tri = |f: usize| v.tris[f].map(|i| def[i as usize]);
        let mut selfx = 0usize;
        for (a, &fa) in near.iter().enumerate() {
            let ka = v.tris[fa].map(|i| key(v.pos[i as usize]));
            for &fb in &near[a + 1..] {
                let kb = v.tris[fb].map(|i| key(v.pos[i as usize]));
                if ka.iter().any(|x| kb.contains(x)) {
                    continue;
                }
                if tris_cross(tri(fa), tri(fb)) {
                    selfx += 1;
                }
            }
        }
        let mut teethx = 0usize;
        let (tpos, ttris): (Vec<V3>, Vec<[u32; 3]>) = match ext {
            Some((x, list)) => (x.deformed(&wts), list.iter().map(|&f| x.tris[f as usize]).collect()),
            None => match teeth_parts(v, mouth, None) {
                Some(t) if t.separate => (def.clone(), t.tris.iter().map(|&f| v.tris[f as usize]).collect()),
                _ => (Vec::new(), Vec::new()),
            },
        };
        let tnear: Vec<[V3; 3]> = ttris
            .iter()
            .map(|t| t.map(|i| tpos[i as usize]))
            .filter(|t| t.iter().all(|&p| len(sub(p, mouth.center)) < 0.8 * w))
            .collect();
        for &fa in &near {
            let p = tri(fa);
            teethx += tnear.iter().filter(|q| tris_cross(p, **q)).count();
        }
        out.insert(name.into(), json!({"lip_self_crossings": selfx, "lip_teeth_bag_crossings": teethx}));
    }
    Value::Object(out)
}

/// A part range of a hero primitive (hlab_parts) as a Variant driven by the
/// same three channels, with per-vertex flags for the requested parts.
fn hlab_part_variant(path: &str, parts: &[&str]) -> Option<(Variant, Vec<bool>, Option<Vec<f32>>)> {
    let bytes = std::fs::read(path).ok()?;
    let doc = glb_json(&bytes);
    let prims = doc.pointer("/meshes/0/primitives")?.as_array()?.clone();
    let (pi, map) = prims.iter().enumerate().find_map(|(i, p)| {
        let m = p.pointer("/extras/hlab_parts")?.as_object()?;
        parts.iter().any(|k| m.contains_key(*k)).then(|| (i, m.clone()))
    })?;
    let x = load_hlab_prim(path, Some(pi)).ok()?;
    let n = x.head.pos.len();
    let mut flag = vec![false; n];
    for k in parts {
        if let Some(r) = map.get(*k).and_then(Value::as_array) {
            let (a, c) = (r[0].as_u64()? as usize, r[1].as_u64()? as usize);
            for f in flag.iter_mut().skip(a).take(c) {
                *f = true;
            }
        }
    }
    let color = x.raw.attribute("COLOR_0").map(<[f32]>::to_vec);
    let morphs = vec![
        target_dense(&x, "jawOpen"),
        hlab_expression(&x, "smile").unwrap_or_else(|| vec![[0.0; 3]; n]),
        hlab_expression(&x, "scream").unwrap_or_else(|| vec![[0.0; 3]; n]),
    ];
    let v = Variant {
        label: parts.join("+"),
        pos: x.head.pos.clone(),
        tris: x.head.tris.clone(),
        source: (0..x.head.tris.len() as u32).collect(),
        num_old: n,
        morphs,
    };
    Some((v, flag, color))
}

/// Gum vertices seen from the front through the mouth opening, by band of
/// lateral offset over the half width: [0, 1/4), [1/4, 2/4), [2/4, ...).
fn gum_bands(def: &[V3], face_tris: &[[u32; 3]], td: &[V3], color: &[f32], mouth: &Mouth) -> [usize; 3] {
    let w = mouth.width;
    let lat = sub(mouth.corner_pos[0], mouth.corner_pos[1]);
    let latn = { let l = len(lat).max(1e-12); [lat[0] / l, lat[1] / l, lat[2] / l] };
    let nc = color.len() / td.len().max(1);
    let mut bands = [0usize; 3];
    for (i, &o) in td.iter().enumerate() {
        let (r, g) = (color[i * nc], color[i * nc + 1]);
        if r <= 1.25 * g {
            continue;
        }
        let blocked = face_tris.iter().any(|t| {
            ray_tri(o, mouth.forward, def[t[0] as usize], def[t[1] as usize], def[t[2] as usize]).is_some_and(|h| h > 1e-5)
        });
        if blocked {
            continue;
        }
        let x = dot(sub(o, mouth.center), latn).abs() / (0.5 * w);
        bands[if x < 0.25 { 0 } else if x < 0.5 { 1 } else { 2 }] += 1;
    }
    bands
}

/// Gum at hlab's snarl preset (it mixes in jawOpen 0.15, so the rounding
/// reaches it): before, and after = Frames-retargeted snarl plus 0.15 of
/// the jaw-open rounding correction.
fn snarl_gum(h: &HlabHead, b: &Built, mouth: &Mouth, path: &str) -> Option<Value> {
    let snarl = hlab_expression(h, "snarl")?;
    let doc = glb_json(&h.bytes);
    let kj = doc
        .pointer("/meshes/0/extras/hlab_expressions")?
        .as_array()?
        .iter()
        .find(|e| e.get("name").and_then(Value::as_str) == Some("snarl"))?
        .pointer("/weights/jawOpen")
        .and_then(Value::as_f64)
        .unwrap_or(0.0) as f32;
    let (tv, _, color) = hlab_part_variant(path, &["teeth_upper", "teeth_lower"])?;
    let color = color?;
    let x = load_hlab_prim(path, Some(mouth_parts_prim(path)?)).ok()?;
    let ts = hlab_expression(&x, "snarl")?;
    let td: Vec<V3> = tv.pos.iter().zip(&ts).map(|(p, d)| add(*p, *d)).collect();
    let sparse = [SparseDeltas::from_dense(&snarl)];
    let after = retarget_morphs(&h.head.pos, &h.head.tris, &b.refined, &sparse, MorphTransfer::Frames).pop()?;
    let ad = after.to_dense(b.frames.pos.len());
    let run = |v: &Variant, d: &[V3]| -> [usize; 3] {
        let skin = meshforge::face::same_component(&v.pos, &v.tris, mouth.corners[0]);
        let ft: Vec<[u32; 3]> = v
            .tris
            .iter()
            .copied()
            .filter(|t| t.iter().all(|&i| skin[i as usize] && len(sub(v.pos[i as usize], mouth.center)) < 0.9 * mouth.width))
            .collect();
        let def: Vec<V3> = v.pos.iter().zip(d).map(|(p, q)| add(*p, *q)).collect();
        gum_bands(&def, &ft, &td, &color, mouth)
    };
    let before = run(&b.before, &snarl);
    let mut da = ad.clone();
    for (i, d) in da.iter_mut().enumerate() {
        for (a, x) in d.iter_mut().enumerate().take(3) {
            *x += kj * (b.frames.morphs[0][i][a] - b.smooth.morphs[0][i][a]);
        }
    }
    let frames_only = run(&b.frames, &ad);
    let rounded = run(&b.frames, &da);
    Some(json!({"jaw_weight": kj, "before": before, "frames_only": frames_only, "after": rounded}))
}

fn mouth_parts_prim(path: &str) -> Option<usize> {
    let bytes = std::fs::read(path).ok()?;
    let doc = glb_json(&bytes);
    doc.pointer("/meshes/0/primitives")?.as_array()?.iter().position(|p| {
        p.pointer("/extras/hlab_parts").and_then(Value::as_object).is_some_and(|m| m.contains_key("teeth_upper"))
    })
}

fn vnormals(p: &[V3], tris: &[[u32; 3]]) -> Vec<V3> {
    let mut nn = vec![[0f32; 3]; p.len()];
    for t in tris {
        let f = cross(sub(p[t[1] as usize], p[t[0] as usize]), sub(p[t[2] as usize], p[t[0] as usize]));
        for &i in t {
            for a in 0..3 {
                nn[i as usize][a] += f[a];
            }
        }
    }
    for q in &mut nn {
        let l = len(*q).max(1e-20);
        *q = [q[0] / l, q[1] / l, q[2] / l];
    }
    nn
}

/// What follows jawOpen next to the corner, under jaw 0.5, jaw 0.8 and
/// scream (hero tier, where hlab_parts name the pieces):
/// - beard: beard vertices within 0.35 w of a corner that sit behind the
///   skin (signed distance to the nearest skin vertex along its normal
///   below -0.5 mm), and the mean beard-to-skin gap;
/// - lower teeth: closest lower-lip skin vertex to teeth_lower (mm);
/// - gum: gum vertices (teeth parts whose colour is pink, r > 1.25 g) seen
///   from the front through the mouth opening, by band of lateral offset
///   from the mouth centre over the half width: [0, 1/4), [1/4, 2/4),
///   [2/4, ...).
fn follow_checks(v: &Variant, mouth: &Mouth, path: &str) -> Value {
    let w = mouth.width;
    let skin = meshforge::face::same_component(&v.pos, &v.tris, mouth.corners[0]);
    let lat = sub(mouth.corner_pos[0], mouth.corner_pos[1]);
    let latn = { let l = len(lat).max(1e-12); [lat[0] / l, lat[1] / l, lat[2] / l] };
    let up = { let u = cross(mouth.forward, lat); let l = len(u).max(1e-12); [u[0] / l, u[1] / l, u[2] / l] };
    let beard = hlab_part_variant(path, &["groom_beard"]);
    let teeth = hlab_part_variant(path, &["teeth_upper", "teeth_lower"]);
    let lower = hlab_part_variant(path, &["teeth_lower"]).map(|t| t.1);
    let mut out = serde_json::Map::new();
    let skin_near: Vec<usize> = (0..v.pos.len()).filter(|&i| skin[i] && len(sub(v.pos[i], mouth.center)) < 0.9 * w).collect();
    let face_tris: Vec<[u32; 3]> = v
        .tris
        .iter()
        .copied()
        .filter(|t| t.iter().all(|&i| skin[i as usize] && len(sub(v.pos[i as usize], mouth.center)) < 0.9 * w))
        .collect();
    for (name, wts) in EXPRS {
        if name == "neutral" || name == "smile" {
            continue;
        }
        let def = v.deformed(&wts);
        let nrm = vnormals(&def, &v.tris);
        let mut e = serde_json::Map::new();
        if let Some((bv, flag, _)) = &beard {
            let bd = bv.deformed(&wts);
            let (mut inside, mut gap, mut cnt) = (0usize, 0f64, 0usize);
            for i in 0..bv.pos.len() {
                if !flag[i] || !mouth.corner_pos.iter().any(|&c| len(sub(bv.pos[i], c)) < 0.35 * w) {
                    continue;
                }
                let mut best = (f32::INFINITY, 0usize);
                for &k in &skin_near {
                    let d = len(sub(bd[i], def[k]));
                    if d < best.0 {
                        best = (d, k);
                    }
                }
                let sd = dot(sub(bd[i], def[best.1]), nrm[best.1]);
                if sd < -0.0005 {
                    inside += 1;
                }
                gap += sd as f64;
                cnt += 1;
            }
            e.insert("beard_near_corner".into(), json!(cnt));
            e.insert("beard_behind_skin".into(), json!(inside));
            e.insert("beard_mean_gap_mm".into(), json!(r2((1000.0 * gap / cnt.max(1) as f64) as f32)));
        }
        if let (Some((tv, _, color)), Some(lo)) = (&teeth, &lower) {
            let td = tv.deformed(&wts);
            // Lower lip: skin within 0.6 w of the centre moved down by the pose.
            let mut best = f32::INFINITY;
            for &k in &skin_near {
                let dv = sub(def[k], v.pos[k]);
                if dot(dv, up) >= 0.0 || len(sub(v.pos[k], mouth.center)) > 0.6 * w {
                    continue;
                }
                for i in 0..tv.pos.len() {
                    if lo[i] {
                        best = best.min(len(sub(def[k], td[i])));
                    }
                }
            }
            e.insert("lower_lip_to_lower_teeth_mm".into(), json!(r2(1000.0 * best)));
            if let Some(col) = color {
                let nc = col.len() / tv.pos.len();
                let mut bands = [0usize; 3];
                let mut total = 0usize;
                for i in 0..tv.pos.len() {
                    let (r, g) = (col[i * nc], col[i * nc + 1]);
                    if r <= 1.25 * g {
                        continue;
                    }
                    total += 1;
                    let o = td[i];
                    let blocked = face_tris.iter().any(|t| {
                        ray_tri(o, mouth.forward, def[t[0] as usize], def[t[1] as usize], def[t[2] as usize]).is_some_and(|h| h > 1e-5)
                    });
                    if blocked {
                        continue;
                    }
                    let x = dot(sub(o, mouth.center), latn).abs() / (0.5 * w);
                    bands[if x < 0.25 { 0 } else if x < 0.5 { 1 } else { 2 }] += 1;
                }
                e.insert("gum_verts".into(), json!(total));
                e.insert("gum_visible_by_band".into(), json!(bands));
            }
        }
        out.insert(name.into(), Value::Object(e));
    }
    Value::Object(out)
}

/// Close-up of the canine at 3/4 smile, before and after (teeth tinted).
fn render_canine(b: &Built, mouth: &Mouth, out: &str, tag: &str) -> Option<String> {
    let mut tiles = Vec::new();
    for (v, pm) in [(&b.before, None), (&b.frames, Some(&b.refined.parent_map))] {
        let t = teeth_parts(v, mouth, pm)?;
        let w = EXPRS[1].1;
        let def = v.deformed(&w);
        let keep = head_keep(v, mouth);
        // The canine on the side facing the 3/4 camera (yaw -38: character's left).
        let lat = normalize(sub(mouth.corner_pos[0], mouth.corner_pos[1]));
        let side = 0i8;
        let pts: Vec<V3> = t.edge_old.iter().zip(&t.side).filter(|(_, &s)| s == side).map(|(&i, _)| def[i as usize]).collect();
        let c = if pts.is_empty() {
            add(mouth.center, scale(lat, -0.35 * mouth.width))
        } else {
            scale(pts.iter().fold([0.0; 3], |a, &p| add(a, p)), 1.0 / pts.len() as f32)
        };
        for (yaw, lab) in [(-38f32, "3/4"), (-60f32, "side-3/4")] {
            let cam = Camera { yaw, center: add(c, scale(lat, -0.15 * mouth.width)), upp: 1.25 * mouth.width / 300.0 };
            let mut tile = Tile::new(300, 240, BG);
            // Teeth tinted warm: the extra primitive's mouth parts, or this
            // mesh's separate pieces.
            let tint = |tile: &mut Tile, set: &std::collections::HashSet<u32>| {
                for px in 0..tile.id.len() {
                    let id = tile.id[px];
                    if id != u32::MAX && set.contains(&id) {
                        let q = tile.rgb[px];
                        tile.rgb[px] = [q[0] * 0.75 + 0.2, q[1] * 0.85 + 0.1, q[2] * 0.6];
                    }
                }
            };
            if let Some((x, list)) = &b.extra {
                let xk = head_keep(x, mouth);
                tile.clay(&cam, &x.deformed(&w), &x.tris, &xk);
                tint(&mut tile, &list.iter().copied().collect());
                for id in tile.id.iter_mut() {
                    *id = u32::MAX;
                }
            }
            tile.clay(&cam, &def, &v.tris, &keep);
            if b.extra.is_none() {
                tint(&mut tile, &t.tris.iter().copied().collect());
            }
            for &p in &pts {
                tile.dot(&cam, p, 2, [0.95, 0.2, 0.15]);
            }
            tile.text(6, 6, 2, &format!("{} {} SMILE CANINE", v.label.to_uppercase(), lab), [0.95, 0.9, 0.6]);
            tiles.push(tile);
        }
    }
    let (w, h, rgb) = sheet(&tiles, 2, 6, BG);
    let p = format!("{out}/{tag}_canine_smile.png");
    std::fs::write(&p, png(w, h, &rgb)).ok()?;
    Some(p)
}

// ---------------------------------------------------------------------------
// hlab heads (all rights reserved: read from the given paths, outputs only
// under the git-ignored bench-results/local; never committed or sent away)
// ---------------------------------------------------------------------------

fn glb_json(bytes: &[u8]) -> Value {
    let n = u32::from_le_bytes([bytes[12], bytes[13], bytes[14], bytes[15]]) as usize;
    serde_json::from_slice(&bytes[20..20 + n]).unwrap()
}

struct HlabHead {
    prim: usize,
    head: Head,
    raw: meshforge::io::gltf::RawPrimitive,
    names: Vec<String>,
    bytes: Vec<u8>,
}

fn load_hlab(path: &str) -> Result<HlabHead, String> {
    load_hlab_prim(path, None)
}

/// The head primitive of an hlab file: at hero the skin primitive that
/// starts above 1.3 m (the head), else primitive 0 (the skin atlas).
fn head_prim(doc: &Value) -> usize {
    let prims = doc.pointer("/meshes/0/primitives").and_then(Value::as_array).cloned().unwrap_or_default();
    for (i, p) in prims.iter().enumerate() {
        let mat = p.get("material").and_then(Value::as_u64).and_then(|m| doc.pointer(&format!("/materials/{m}/name"))).and_then(Value::as_str);
        let acc = p.pointer("/attributes/POSITION").and_then(Value::as_u64).unwrap_or(0);
        let miny = doc.pointer(&format!("/accessors/{acc}/min/1")).and_then(Value::as_f64).unwrap_or(0.0);
        if mat == Some("skin") && miny > 1.3 {
            return i;
        }
    }
    0
}

/// The hero mouth primitive (extras `hlab_parts` naming teeth_upper) and the
/// triangles of its teeth, gums, mouth bag and tongue.
fn load_mouth_parts(path: &str) -> Option<(HlabHead, Vec<u32>)> {
    let bytes = std::fs::read(path).ok()?;
    let doc = glb_json(&bytes);
    let prims = doc.pointer("/meshes/0/primitives")?.as_array()?.clone();
    let (pi, parts) = prims.iter().enumerate().find_map(|(i, p)| {
        let parts = p.pointer("/extras/hlab_parts")?.as_object()?;
        parts.contains_key("teeth_upper").then(|| (i, parts.clone()))
    })?;
    let h = load_hlab_prim(path, Some(pi)).ok()?;
    let mut inpart = vec![false; h.head.pos.len()];
    for k in ["teeth_upper", "teeth_lower", "teeth_bag", "tongue"] {
        if let Some(r) = parts.get(k).and_then(Value::as_array) {
            let (a, n) = (r[0].as_u64()? as usize, r[1].as_u64()? as usize);
            for v in inpart.iter_mut().skip(a).take(n) {
                *v = true;
            }
        }
    }
    let list = h
        .head
        .tris
        .iter()
        .enumerate()
        .filter(|(_, t)| t.iter().all(|&i| inpart[i as usize]))
        .map(|(f, _)| f as u32)
        .collect();
    Some((h, list))
}

fn load_hlab_prim(path: &str, prim: Option<usize>) -> Result<HlabHead, String> {
    let bytes = std::fs::read(path).map_err(|e| format!("{path}: {e}"))?;
    let doc = glb_json(&bytes);
    let names: Vec<String> = doc
        .pointer("/meshes/0/extras/targetNames")
        .and_then(Value::as_array)
        .map(|a| a.iter().map(|x| x.as_str().unwrap_or("").to_string()).collect())
        .unwrap_or_default();
    let prim = prim.unwrap_or_else(|| head_prim(&doc));
    let raw = meshforge::io::gltf::read_primitive(&bytes, 0, prim).map_err(|e| e.to_string())?;
    let p = raw.attribute("POSITION").unwrap();
    let pos: Vec<V3> = p.chunks_exact(3).map(|c| [c[0], c[1], c[2]]).collect();
    let tris: Vec<[u32; 3]> = raw.indices.chunks_exact(3).map(|c| [c[0], c[1], c[2]]).collect();
    Ok(HlabHead {
        prim,
        head: Head { name: path.to_string(), pos, tris },
        raw,
        names,
        bytes,
    })
}

fn target_dense(h: &HlabHead, name: &str) -> Vec<V3> {
    let n = h.head.pos.len();
    let Some(k) = h.names.iter().position(|x| x == name) else {
        return vec![[0.0; 3]; n];
    };
    h.raw.targets[k]
        .iter()
        .find(|c| c.name == "POSITION")
        .map(|c| c.deltas.to_dense(n))
        .unwrap_or_else(|| vec![[0.0; 3]; n])
}

/// Mouth hint from the smile shapes: the strongest-moving vertices of
/// mouthSmileLeft + Right sit around the lip corners; their mean is near
/// the middle of the mouth.
/// An hlab expression preset (mesh extras `hlab_expressions`) as one dense
/// delta: the weighted sum of its targets.
fn hlab_expression(h: &HlabHead, name: &str) -> Option<Vec<V3>> {
    let doc = glb_json(&h.bytes);
    let ex = doc.pointer("/meshes/0/extras/hlab_expressions")?.as_array()?;
    let e = ex.iter().find(|e| e.get("name").and_then(Value::as_str) == Some(name))?;
    let w = e.get("weights")?.as_object()?;
    let n = h.head.pos.len();
    let mut out = vec![[0f32; 3]; n];
    for (t, wv) in w {
        let k = wv.as_f64()? as f32;
        for (o, d) in out.iter_mut().zip(target_dense(h, t)) {
            *o = add(*o, scale(d, k));
        }
    }
    Some(out)
}

fn hlab_hint(h: &HlabHead) -> MouthHint {
    let l = target_dense(h, "mouthSmileLeft");
    let r = target_dense(h, "mouthSmileRight");
    let mut mags: Vec<(f32, usize)> = (0..h.head.pos.len()).map(|i| (len(l[i]).max(len(r[i])), i)).collect();
    mags.sort_by(|a, b| b.0.total_cmp(&a.0).then(a.1.cmp(&b.1)));
    let top = &mags[..(mags.len() / 100).clamp(8, 200)];
    let mut c = [0f32; 3];
    for &(_, i) in top {
        c = add(c, scale(h.head.pos[i], 1.0 / top.len() as f32));
    }
    MouthHint { center: c, radius: 0.03, up: [0.0, 1.0, 0.0], forward: [0.0, 0.0, 1.0] }
}

/// The refined primitive: new vertices appended with every attribute and all
/// morph targets carried.
fn refined_primitive(h: &HlabHead, r: &meshforge::face::Refined, mouth: &Mouth) -> meshforge::io::gltf::RawPrimitive {
    let pm = &r.parent_map;
    let n = h.head.pos.len();
    let mut attributes = Vec::new();
    for (name, nc, vals) in &h.raw.attributes {
        let mut v = vals.clone();
        match (name.as_str(), nc) {
            ("POSITION", 3) => {
                for p in &r.positions[n..] {
                    v.extend_from_slice(p);
                }
            }
            ("NORMAL", 3) => {
                let old: Vec<[f32; 3]> = vals.chunks_exact(3).map(|c| [c[0], c[1], c[2]]).collect();
                for x in pm.apply_normals(&old) {
                    v.extend_from_slice(&x);
                }
            }
            (j, 4) if j.starts_with("JOINTS_") => {
                let wname = j.replace("JOINTS_", "WEIGHTS_");
                let w = h.raw.attribute(&wname).unwrap_or(&[]);
                let jj: Vec<[u16; 4]> = vals.chunks_exact(4).map(|c| [c[0] as u16, c[1] as u16, c[2] as u16, c[3] as u16]).collect();
                let ww: Vec<[f32; 4]> = w.chunks_exact(4).map(|c| [c[0], c[1], c[2], c[3]]).collect();
                let (nj, _) = pm.apply_skin(&jj, &ww);
                for x in nj {
                    v.extend(x.map(|b| b as f32));
                }
            }
            (wn, 4) if wn.starts_with("WEIGHTS_") => {
                let jname = wn.replace("WEIGHTS_", "JOINTS_");
                let j = h.raw.attribute(&jname).unwrap_or(&[]);
                let jj: Vec<[u16; 4]> = j.chunks_exact(4).map(|c| [c[0] as u16, c[1] as u16, c[2] as u16, c[3] as u16]).collect();
                let ww: Vec<[f32; 4]> = vals.chunks_exact(4).map(|c| [c[0], c[1], c[2], c[3]]).collect();
                let (_, nw) = pm.apply_skin(&jj, &ww);
                for x in nw {
                    v.extend_from_slice(&x);
                }
            }
            ("TANGENT", 4) => {
                let old: Vec<[f32; 4]> = vals.chunks_exact(4).map(|c| [c[0], c[1], c[2], c[3]]).collect();
                for x in pm.apply_linear(&old) {
                    let t = normalize([x[0], x[1], x[2]]);
                    v.extend_from_slice(&[t[0], t[1], t[2], if x[3] < 0.0 { -1.0 } else { 1.0 }]);
                }
            }
            (_, 1) => lin_extend::<1>(&mut v, vals, pm),
            (_, 2) => lin_extend::<2>(&mut v, vals, pm),
            (_, 3) => lin_extend::<3>(&mut v, vals, pm),
            _ => lin_extend::<4>(&mut v, vals, pm),
        }
        attributes.push((name.clone(), *nc, v));
    }
    let old_pos = &h.head.pos;
    let old_tris = &h.head.tris;
    let mut targets = Vec::new();
    for (ti, t) in h.raw.targets.iter().enumerate() {
        let mut chans = Vec::new();
        for ch in t {
            let mode = if ch.name == "POSITION" { MorphTransfer::Frames } else { MorphTransfer::Linear };
            let mut d = retarget_morphs(old_pos, old_tris, r, std::slice::from_ref(&ch.deltas), mode);
            if ch.name == "POSITION" && h.names.get(ti).map(String::as_str) == Some("jawOpen") && round_opts().strength > 0.0 {
                let skin = meshforge::face::same_component(&r.positions, &r.triangles, mouth.corners[0]);
                round_corners(&r.positions, mouth, &mut d[0], &round_opts(), Some(&skin));
            }
            let d = d.pop().unwrap();
            chans.push(meshforge::io::gltf::RawTargetChannel { name: ch.name.clone(), deltas: d });
        }
        targets.push(chans);
    }
    meshforge::io::gltf::RawPrimitive {
        attributes,
        indices: r.triangles.iter().flatten().copied().collect(),
        targets,
    }
}

fn lin_extend<const N: usize>(v: &mut Vec<f32>, vals: &[f32], pm: &meshforge::face::ParentMap) {
    let old: Vec<[f32; N]> = vals
        .chunks_exact(N)
        .map(|c| std::array::from_fn(|k| c[k]))
        .collect();
    for x in pm.apply_linear(&old) {
        v.extend_from_slice(&x);
    }
}

fn run_hlab(dir: &str, out: &str, report: &mut serde_json::Map<String, Value>) {
    let heroes = ["hero-man", "hero-woman"];
    let mut blind_key = serde_json::Map::new();
    for hero in heroes {
        let rc = std::path::Path::new(&format!("{dir}/samples-hero/{hero}/hero.glb")).exists();
        let tier_path = |tier: &str| -> String {
            match (rc, tier) {
                (true, "full") => format!("{dir}/samples-hero/{hero}/hero.glb"),
                (true, t) => format!("{dir}/samples/{hero}/{t}.glb"),
                (false, "full") => format!("{dir}/{hero}/body_full.glb"),
                (false, t) => format!("{dir}/{hero}/{t}/body.glb"),
            }
        };
        let full_path = tier_path("full");
        let full = match load_hlab(&full_path) {
            Ok(h) => h,
            Err(e) => {
                eprintln!("{hero}: skipped ({e})");
                continue;
            }
        };
        let t0 = Instant::now();
        let landmarks = match detect_mouth(&full.head.pos, &full.head.tris, &hlab_hint(&full), &MouthOptions::default()) {
            Ok(m) => m,
            Err(e) => {
                report.insert(hero.into(), json!({"error": e.to_string()}));
                continue;
            }
        };
        let detect_ms = t0.elapsed().as_secs_f64() * 1000.0;
        for (tier, file, budget) in [("full", "body_full.glb", 600usize), ("game", "game/body.glb", 150), ("phone", "phone/body.glb", 60)] {
            let _ = file;
            let path = tier_path(tier);
            let Ok(h) = load_hlab(&path) else { continue };
            let mouth = if tier == "full" { landmarks.clone() } else { landmarks.snap_to(&h.head.pos) };
            // hlab's own "smile" expression (a mix of their targets) as the
            // smile channel; jawOpen as the jaw channel.
            let n = h.head.pos.len();
            let dense: Vec<Vec<V3>> = vec![
                target_dense(&h, "jawOpen"),
                hlab_expression(&h, "smile").unwrap_or_else(|| vec![[0.0; 3]; n]),
                hlab_expression(&h, "scream").unwrap_or_else(|| vec![[0.0; 3]; n]),
            ];
            let jw = |name: &str| -> f32 {
                let doc = glb_json(&h.bytes);
                doc.pointer("/meshes/0/extras/hlab_expressions")
                    .and_then(Value::as_array)
                    .and_then(|a| a.iter().find(|e| e.get("name").and_then(Value::as_str) == Some(name)))
                    .and_then(|e| e.pointer("/weights/jawOpen"))
                    .and_then(Value::as_f64)
                    .unwrap_or(0.0) as f32
            };
            JAW_IN.with(|c| c.set([1.0, jw("smile"), jw("scream")]));
            let b = match build(&h.head, &mouth, &landmarks, dense, None, budget) {
                Ok(mut b) => {
                    if let Some((x, list)) = load_mouth_parts(&path) {
                        let n = x.head.pos.len();
                        let morphs = vec![
                            target_dense(&x, "jawOpen"),
                            hlab_expression(&x, "smile").unwrap_or_else(|| vec![[0.0; 3]; n]),
                            hlab_expression(&x, "scream").unwrap_or_else(|| vec![[0.0; 3]; n]),
                        ];
                        let v = Variant {
                            label: "mouth parts".into(),
                            pos: x.head.pos.clone(),
                            tris: x.head.tris.clone(),
                            source: (0..x.head.tris.len() as u32).collect(),
                            num_old: n,
                            morphs,
                        };
                        b.extra = Some((v, list));
                    }
                    b
                }
                Err(e) => {
                    report.insert(format!("{hero}/{tier}"), json!({"error": e}));
                    continue;
                }
            };
            let t1 = Instant::now();
            let prim = refined_primitive(&h, &b.refined, &mouth);
            let all_ms = t1.elapsed().as_secs_f64() * 1000.0;
            let glb = meshforge::io::gltf::write_primitive(&h.bytes, 0, h.prim, &prim).unwrap();
            let gpath = format!("{out}/hlab/{hero}_{tier}_refined.glb");
            std::fs::create_dir_all(format!("{out}/hlab")).unwrap();
            std::fs::write(&gpath, &glb).unwrap();
            // Old vertices unchanged after a write/read round trip.
            let back = meshforge::io::gltf::read_primitive(&glb, 0, h.prim).unwrap();
            let n = h.head.pos.len();
            let mut old_ok = true;
            for (name, nc, vals) in &h.raw.attributes {
                let nb = back.attribute(name).unwrap();
                if nb[..n * nc] != vals[..] {
                    old_ok = false;
                }
            }
            // Targets whose old-vertex deltas changed (expected: only
            // jawOpen, at the corners, when rounding is on).
            let mut changed_targets = std::collections::BTreeSet::new();
            let mut changed_old_verts = 0usize;
            for (ti, t) in h.raw.targets.iter().enumerate() {
                for (ci, ch) in t.iter().enumerate() {
                    let a = ch.deltas.to_dense(n);
                    let bb = back.targets[ti][ci].deltas.to_dense(back.vertex_count());
                    if a[..] != bb[..n] {
                        changed_targets.insert(h.names.get(ti).cloned().unwrap_or_default());
                        changed_old_verts += (0..n).filter(|&i| a[i] != bb[i]).count();
                    }
                }
            }
            let morph_entries: usize = prim.targets.iter().flatten().map(|c| c.deltas.indices.len()).sum::<usize>()
                - h.raw.targets.iter().flatten().map(|c| c.deltas.indices.len()).sum::<usize>();
            let level_counts: Vec<usize> = (0u8..=2).map(|l| b.levels.iter().filter(|&&x| x == l).count()).collect();
            let mut entry = json!({
                "file": path.rsplit("rc7.1/").next().unwrap_or(&path),
                "primitive": h.prim,
                "targets": h.names.len(),
                "budget_added_tris": budget,
                "region_scale": r4(b.scale),
                "mouth": {"contact_vertices": mouth.contact.len(), "width_mm": r2(mouth.width * 1000.0), "level_counts": level_counts},
                "detect_ms_full": r2(detect_ms as f32),
                "triangles_before": b.before.tris.len(),
                "triangles_added": b.frames.tris.len() - b.before.tris.len(),
                "vertices_added": b.frames.pos.len() - b.before.pos.len(),
                "morph_entries_added_all_targets_all_channels": morph_entries,
                "refine_retarget_3_morphs_ms": r2(b.time_ms as f32),
                "all_attributes_and_targets_ms": r2(all_ms as f32),
                "old_vertices_identical_after_roundtrip": old_ok,
                "old_attributes_identical": old_ok,
                "targets_changed_on_old_vertices": changed_targets,
                "old_vertex_deltas_changed": changed_old_verts,
                "glb_bytes_before_after": [h.bytes.len(), glb.len()],
                "before": measure(&b.before, &b.ctx),
                "after_linear": measure(&b.linear, &b.ctx),
                "after_frames_only": measure(&b.smooth, &b.ctx),
                "after_round": measure(&b.frames, &b.ctx),
            });
            {
                // Corner position change (mm) at each expression, after vs
                // before (old corner vertex): the smile must stay at ~0.
                let mut cd = serde_json::Map::new();
                for (name, wts) in EXPRS {
                    let (db, da) = (b.before.deformed(&wts), b.frames.deformed(&wts));
                    let v: Vec<f64> = mouth.corners.iter().map(|&c| r2(1000.0 * len(sub(da[c as usize], db[c as usize])))).collect();
                    cd.insert(name.into(), json!(v));
                }
                let o = entry.as_object_mut().unwrap();
                o.insert("corner_moved_mm".into(), Value::Object(cd));
                o.insert("round_strength".into(), json!(round_opts().strength));
                o.insert("lip_checks_before".into(), lip_checks(&b.before, &mouth, b.extra.as_ref()));
                if tier == "full" {
                    o.insert("follow_before".into(), follow_checks(&b.before, &mouth, &path));
                    o.insert("follow_after".into(), follow_checks(&b.frames, &mouth, &path));
                    o.insert("follow_frames_only".into(), follow_checks(&b.smooth, &mouth, &path));
                    o.insert("snarl_gum".into(), snarl_gum(&h, &b, &mouth, &path).unwrap_or(Value::Null));
                }
                o.insert("lip_checks_frames_only".into(), lip_checks(&b.smooth, &mouth, b.extra.as_ref()));
                o.insert("lip_checks_after".into(), lip_checks(&b.frames, &mouth, b.extra.as_ref()));
                o.insert("canine_gap_before".into(), canine_gap(&b.before, &mouth, None, b.extra.as_ref()));
                o.insert("canine_gap_after".into(), canine_gap(&b.frames, &mouth, Some(&b.refined.parent_map), b.extra.as_ref()));
            }
            if tier != "phone" {
                if let Some(p) = render_canine(&b, &mouth, out, &format!("{hero}_{tier}")) {
                    entry.as_object_mut().unwrap().insert("canine_sheet".into(), json!(p));
                }
                let r = render_sheets(&b, out, &format!("{hero}_{tier}"));
                entry.as_object_mut().unwrap().insert("render".into(), r);
                let tag = format!("{hero}_{tier}");
                let (path, swap) = render_blind(&b, &format!("{out}/blind"), &tag);
                blind_key.insert(tag, json!({"sheet": path, "P": if swap { "after" } else { "before" }, "Q": if swap { "before" } else { "after" }}));
            }
            eprintln!("{hero}/{tier}: +{} tris", b.frames.tris.len() - b.before.tris.len());
            report.insert(format!("{hero}/{tier}"), entry);
        }
    }
    std::fs::write(
        format!("{out}/blind_key.json"),
        serde_json::to_string_pretty(&Value::Object(blind_key)).unwrap(),
    )
    .unwrap();
}

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let get = |k: &str| args.iter().position(|a| a == k).map(|i| args[i + 1].clone());
    let cc0 = get("--cc0").unwrap_or("testdata/cc0/makehuman".into());
    let out = get("--out").unwrap_or("bench-results/local/face/loop2".into());
    std::fs::create_dir_all(&out).unwrap();
    if let Some(dir) = get("--hlab") {
        let t = Instant::now();
        let mut report = serde_json::Map::new();
        run_hlab(&dir, &out, &mut report);
        report.insert("total_ms".into(), json!(r2(t.elapsed().as_secs_f64() as f32 * 1000.0)));
        let s = serde_json::to_string_pretty(&Value::Object(report)).unwrap();
        std::fs::write(format!("{out}/metrics_hlab.json"), &s).unwrap();
        println!("{s}");
        return;
    }
    let skel = skeleton(&format!("{cc0}/skeleton.txt"));
    let t_all = Instant::now();
    let mut report = serde_json::Map::new();
    let full = load_obj(&format!("{cc0}/body_full.obj"));
    let t0 = Instant::now();
    let mouth_full = detect_mouth(&full.pos, &full.tris, &hint(&skel), &MouthOptions::default())
        .expect("mouth on the full mesh");
    let detect_ms = t0.elapsed().as_secs_f64() * 1000.0;
    let synth = Synth {
        jaw_pivot: skel.get("Jaw").copied().unwrap_or([0.0, 0.688, 0.064]),
        mouth: mouth_full.clone(),
    };
    report.insert("detect_ms_full".into(), json!(r2(detect_ms as f32)));
    // Tier budgets (added triangles): (name, mesh, budget, render)
    let tiers = [
        ("full", "body_full.obj", 600usize, true),
        ("game", "body_game.obj", 150, true),
        ("phone", "body_phone.obj", 60, true),
    ];
    let mut render_ms = 0.0;
    let mut full_built: Option<Built> = None;
    for (tier, file, budget, draw) in tiers {
        let head = if tier == "full" { Head { name: full.name.clone(), pos: full.pos.clone(), tris: full.tris.clone() } } else { load_obj(&format!("{cc0}/{file}")) };
        let mouth = if tier == "full" { mouth_full.clone() } else { mouth_full.snap_to(&head.pos) };
        let dense: Vec<Vec<V3>> = vec![
            head.pos.iter().map(|&p| synth.morph(0, p)).collect(),
            head.pos.iter().map(|&p| add(synth.morph(1, p), synth.morph(2, p))).collect(),
            vec![[0.0; 3]; head.pos.len()],
        ];
        let b = match build(&head, &mouth, &mouth_full, dense, Some(&synth), budget) {
            Ok(b) => b,
            Err(e) => {
                eprintln!("{tier}: {e}");
                report.insert(tier.into(), json!({"mesh": head.name, "error": e}));
                continue;
            }
        };
        let level_counts: Vec<usize> = (0u8..=2)
            .map(|l| b.levels.iter().filter(|&&x| x == l).count())
            .collect();
        let mut entry = json!({
            "mesh": head.name,
            "budget_added_tris": budget,
            "region_scale": r4(b.scale),
            "mouth": {
                "contact_vertices": mouth.contact.len(),
                "corners": mouth.corners,
                "width_mm": r2(mouth.width * 1000.0),
                "level_counts": level_counts,
            },
            "triangles_before": b.before.tris.len(),
            "triangles_added": b.frames.tris.len() - b.before.tris.len(),
            "vertices_added": b.frames.pos.len() - b.before.pos.len(),
            "morph_entries_added_per_3_morphs": b.morph_entries_added,
            "refine_retarget_ms": r2(b.time_ms as f32),
            "before": measure(&b.before, &b.ctx),
            "after_linear": measure(&b.linear, &b.ctx),
            "after_frames_only": measure(&b.smooth, &b.ctx),
            "after_round": measure(&b.frames, &b.ctx),
        });
        if draw {
            let t0 = Instant::now();
            let r = render_sheets(&b, &out, tier);
            render_ms += t0.elapsed().as_secs_f64() * 1000.0;
            entry.as_object_mut().unwrap().insert("render".into(), r);
        }
        if tier != "full" {
            if let Some(fb) = &full_built {
                entry.as_object_mut().unwrap().insert(
                    "option_b_refine_full_then_decimate".into(),
                    decimate_survival(&full, fb, head.tris.len()),
                );
            }
        }
        eprintln!(
            "{tier}: +{} tris, +{} verts, scale {:.3}, {:.2} ms",
            b.frames.tris.len() - b.before.tris.len(),
            b.frames.pos.len() - b.before.pos.len(),
            b.scale,
            b.time_ms
        );
        report.insert(tier.into(), entry);
        if tier == "full" {
            full_built = Some(b);
        }
    }
    report.insert("crowd".into(), json!({"budget_added_tris": 0, "triangles_added": 0}));
    report.insert("render_ms".into(), json!(r2(render_ms as f32)));
    report.insert("total_ms".into(), json!(r2(t_all.elapsed().as_secs_f64() as f32 * 1000.0)));
    let s = serde_json::to_string_pretty(&Value::Object(report)).unwrap();
    std::fs::write(format!("{out}/metrics.json"), &s).unwrap();
    println!("{s}");
}
