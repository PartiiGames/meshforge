//! Render-based scalp coverage (v3): bare scalp as a viewer sees it on the
//! council sheets. Same renderer, alpha test (0.33), body, brows, cameras
//! and resolution as the sheets; the head skin under hlab's scalp (wanted
//! coverage >= 0.5, carried onto the cast head) is drawn in two colours,
//! and a pixel's bare share is how much that colour still shows through
//! the hair. Any card set can be measured (hlab's bake or another): nothing
//! here depends on how the cards were made.
//!
//! Per view: `bare_pct` (mean bare share over scalp pixels, %), `bare_px`
//! (pixels at least half bare), `spots` (4-connected bare blobs of 3+ px),
//! `largest` (the biggest blob, px), `holes` (spots whose border is at
//! least 75 % hair: scalp seen between cards) and `hole_pct` (hole pixels,
//! % of the scalp pixels).

use crate::hair_cov_cli::{apply_pose, bbox, bone_xf, CardSet, Extra, Inputs, Piece, RunCtx};
use crate::hair_render::{self as hr, Camera, Item, Shade, Texture};
use meshforge::hair::motion::{self, BoneXf, Excursion};
use meshforge::hair::Scalp;
use meshforge::math::{add, length, normalize, scale, sub, Point3};

fn dist(a: Point3, b: Point3) -> f32 {
    length(sub(a, b))
}
use serde_json::{json, Value};

/// The scalp region: hlab's scalp in the cast frame, the triangles that
/// want hair (coverage >= 0.5), sampled every 2 mm. Head-skin vertices
/// within 3 mm of a sample are scalp; they are recoloured (red, then
/// green) to find the scalp pixels and what of them shows through the hair.
/// Nothing is drawn over the head, so hair lying on the scalp stays in front.
pub(crate) struct ScalpLayer {
    cell: f32,
    grid: std::collections::HashMap<(i32, i32, i32), Vec<Point3>>,
}

impl ScalpLayer {
    pub(crate) fn new(s: &Scalp) -> ScalpLayer {
        let want = |v: u32| s.coverage.get(v as usize).copied().unwrap_or(1.0);
        let cell = 0.003f32;
        let mut grid: std::collections::HashMap<(i32, i32, i32), Vec<Point3>> = std::collections::HashMap::new();
        for t in s.triangles.iter().filter(|t| (want(t[0]) + want(t[1]) + want(t[2])) / 3.0 >= 0.5) {
            let [a, b, c] = t.map(|v| s.positions[v as usize]);
            let e = dist(a, b).max(dist(b, c)).max(dist(c, a));
            let n = ((e / 0.002).ceil() as usize).clamp(1, 64);
            for i in 0..=n {
                for j in 0..=n - i {
                    let (u, v) = (i as f32 / n as f32, j as f32 / n as f32);
                    let p = add(add(scale(a, 1.0 - u - v), scale(b, u)), scale(c, v));
                    grid.entry(key(p, cell)).or_default().push(p);
                }
            }
        }
        ScalpLayer { cell, grid }
    }

    fn near(&self, p: Point3) -> bool {
        let (x, y, z) = key(p, self.cell);
        for dx in -1..=1 {
            for dy in -1..=1 {
                for dz in -1..=1 {
                    if let Some(v) = self.grid.get(&(x + dx, y + dy, z + dz)) {
                        if v.iter().any(|q| dist(*q, p) <= self.cell) {
                            return true;
                        }
                    }
                }
            }
        }
        false
    }

    /// Per body piece, per vertex: on the scalp region.
    pub(crate) fn flags(&self, body: &[Piece]) -> Vec<Vec<bool>> {
        body.iter().map(|pc| pc.pos.iter().map(|&p| self.near(p)).collect()).collect()
    }
}

fn key(p: Point3, cell: f32) -> (i32, i32, i32) {
    ((p[0] / cell).floor() as i32, (p[1] / cell).floor() as i32, (p[2] / cell).floor() as i32)
}

/// What is drawn besides the hair being measured.
pub(crate) struct Scene<'a> {
    pub body: &'a [Piece],
    pub extra: Option<&'a Extra>,
    /// Scalp vertices per body piece (`ScalpLayer::flags`).
    pub scalp: &'a [Vec<bool>],
    pub tex: &'a Texture,
    pub tint: [f32; 3],
    /// Debug renders of the stills (`--debug-dir`).
    pub debug: Option<&'a DebugOut>,
}

/// Where the debug renders go: per still view and card set, `cov_NNN.png`
/// (the render with the scalp in red under the hair) and `holes_NNN.png`
/// (the same with hole pixels in magenta), numbered in measuring order.
pub(crate) struct DebugOut {
    pub dir: String,
    next: std::cell::Cell<usize>,
}

impl DebugOut {
    pub(crate) fn new(dir: &str) -> std::io::Result<DebugOut> {
        std::fs::create_dir_all(dir)?;
        Ok(DebugOut { dir: dir.to_string(), next: std::cell::Cell::new(0) })
    }

    fn take(&self) -> usize {
        let n = self.next.get();
        self.next.set(n + 1);
        n
    }

    fn write(&self, name: &str, cam: &Camera, rgb: &[u8]) {
        let path = format!("{}/{name}", self.dir);
        if let Err(e) = std::fs::write(&path, crate::render::png::encode_rgb(cam.width as u32, cam.height as u32, rgb)) {
            eprintln!("hair-coverage: {path}: {e}");
        }
    }
}

/// One view's numbers.
#[derive(Clone, Debug, Default)]
pub(crate) struct ViewCov {
    pub scalp_px: u32,
    pub bare_pct: f32,
    pub bare_px: u32,
    pub spots: u32,
    pub largest: u32,
    /// Holes: bare blobs (3+ px) ringed by hair (at least 75 % of their
    /// border is hair): scalp seen between cards, as opposed to bare scalp
    /// at the edge of the hair (a parting, a fade, a soft hairline).
    pub holes: u32,
    /// Pixels in holes, % of the scalp pixels.
    pub hole_pct: f32,
}

impl ViewCov {
    fn json(&self) -> Value {
        json!({"scalp_px": self.scalp_px, "bare_pct": r2(self.bare_pct), "bare_px": self.bare_px, "spots": self.spots, "largest": self.largest, "holes": self.holes, "hole_pct": r2(self.hole_pct)})
    }
}

/// Rounded to 0.01 (as f64, so the JSON shows two decimals).
fn r2(x: f32) -> f64 {
    (x as f64 * 100.0).round() / 100.0
}

const RED: [f32; 3] = [0.9, 0.0, 0.0];
const GREEN: [f32; 3] = [0.0, 0.9, 0.0];

fn draw(cam: &Camera, sc: &Scene, xf: Option<(&BoneXf, &BoneXf)>, scalp_col: [f32; 3], hair: Option<(&CardSet, &[Point3])>) -> Vec<u8> {
    let posed: Vec<Vec<Point3>> = sc
        .body
        .iter()
        .map(|pc| match xf {
            Some((hx, bx)) => pc.pos.iter().zip(&pc.head_w).map(|(&p, &w)| add(scale(apply_pose(p, hx), w), scale(apply_pose(p, bx), 1.0 - w))).collect(),
            None => pc.pos.clone(),
        })
        .collect();
    let carry = |v: &[Point3]| -> Vec<Point3> {
        match xf {
            Some((hx, _)) => v.iter().map(|&p| apply_pose(p, hx)).collect(),
            None => v.to_vec(),
        }
    };
    let cols: Vec<Vec<[f32; 3]>> = sc.body.iter().zip(sc.scalp).map(|(pc, fl)| pc.col.iter().zip(fl).map(|(&c, &f)| if f { scalp_col } else { c }).collect()).collect();
    let extra_pos = sc.extra.map(|e| carry(&e.set.pos));
    let mut items: Vec<Item> = sc
        .body
        .iter()
        .zip(&posed)
        .zip(&cols)
        .map(|((pc, pp), c)| Item { pos: pp, tris: &pc.tris, uvs: None, colors: Some(c), color: [0.5; 3], shade: Shade::Diffuse })
        .collect();
    if let (Some(e), Some(ep)) = (sc.extra, extra_pos.as_ref()) {
        if let Some(t) = &e.tex {
            items.push(Item { pos: ep, tris: &e.set.tris, uvs: Some(&e.set.uvs), colors: None, color: [0.1; 3], shade: Shade::Hair { tex: t, tint: e.tint, cutoff: 0.33 } });
        }
    }
    if let Some((h, hp)) = hair {
        items.push(Item { pos: hp, tris: &h.tris, uvs: Some(&h.uvs), colors: None, color: [0.1; 3], shade: Shade::Hair { tex: sc.tex, tint: sc.tint, cutoff: 0.33 } });
    }
    hr::render(cam, &items, [0.86, 0.87, 0.89], [0.62, 0.64, 0.68])
}

fn diff(a: &[u8], b: &[u8], i: usize) -> f32 {
    (0..3).map(|k| (a[3 * i + k] as f32 - b[3 * i + k] as f32).abs()).fold(0.0, f32::max)
}

/// Measures each hair set (positions given per set) from one camera.
pub(crate) fn view(cam: &Camera, sc: &Scene, xf: Option<(&BoneXf, &BoneXf)>, sets: &[(&CardSet, &[Point3])]) -> Vec<ViewCov> {
    let r0 = draw(cam, sc, xf, RED, None);
    let r1 = draw(cam, sc, xf, GREEN, None);
    let n = cam.width * cam.height;
    let base: Vec<f32> = (0..n).map(|i| diff(&r0, &r1, i)).collect();
    sets.iter()
        .map(|&(h, hp)| {
            let r2 = draw(cam, sc, xf, RED, Some((h, hp)));
            // Debug (stills only): the render with the scalp in red.
            let dbg = sc.debug.filter(|_| xf.is_none()).map(|d| (d, d.take()));
            if let Some((d, k)) = dbg {
                d.write(&format!("cov_{k:03}.png"), cam, &r2);
            }
            let r3 = draw(cam, sc, xf, GREEN, Some((h, hp)));
            let mut v = ViewCov::default();
            let mut bare = vec![false; n];
            let mut sum = 0.0f64;
            for i in 0..n {
                // A scalp pixel: the scalp colour fills at least half of it.
                if base[i] < 60.0 {
                    continue;
                }
                v.scalp_px += 1;
                let f = (diff(&r2, &r3, i) / base[i]).clamp(0.0, 1.0);
                sum += f as f64;
                if f >= 0.5 {
                    bare[i] = true;
                    v.bare_px += 1;
                }
            }
            v.bare_pct = if v.scalp_px > 0 { (100.0 * sum / v.scalp_px as f64) as f32 } else { 0.0 };
            // Hair: pixels the hair changed (against the hairless render).
            let hair: Vec<bool> = (0..n).map(|i| diff(&r2, &r0, i) > 12.0).collect();
            let mut hm = vec![false; if dbg.is_some() { n } else { 0 }];
            let (spots, largest, holes, hole_px) = blobs(&bare, &hair, cam.width, cam.height, 3, dbg.map(|_| &mut hm));
            if let Some((d, k)) = dbg {
                // Debug: hole pixels in magenta over the render.
                let mut img = r2.clone();
                for (i, &hp) in hm.iter().enumerate() {
                    if hp {
                        img[3 * i..3 * i + 3].copy_from_slice(&[255, 0, 255]);
                    }
                }
                d.write(&format!("holes_{k:03}.png"), cam, &img);
            }
            v.spots = spots;
            v.largest = largest;
            v.holes = holes;
            v.hole_pct = if v.scalp_px > 0 { 100.0 * hole_px as f32 / v.scalp_px as f32 } else { 0.0 };
            v
        })
        .collect()
}

/// 4-connected components of `m` with at least `min` pixels: (count,
/// largest, holes, hole pixels). A hole's border is at least 75 % `ring`.
fn blobs(m: &[bool], ring: &[bool], w: usize, h: usize, min: u32, mut mask: Option<&mut Vec<bool>>) -> (u32, u32, u32, u32) {
    let mut seen = vec![false; m.len()];
    let (mut count, mut largest, mut holes, mut hole_px) = (0u32, 0u32, 0u32, 0u32);
    let mut stack = Vec::new();
    for s in 0..m.len() {
        if !m[s] || seen[s] {
            continue;
        }
        seen[s] = true;
        stack.push(s);
        let (mut size, mut border, mut ringed) = (0u32, 0u32, 0u32);
        let mut comp = Vec::new();
        while let Some(i) = stack.pop() {
            size += 1;
            if mask.is_some() {
                comp.push(i);
            }
            let (x, y) = (i % w, i / w);
            let nb = [
                (x > 0).then(|| i - 1),
                (x + 1 < w).then(|| i + 1),
                (y > 0).then(|| i - w),
                (y + 1 < h).then(|| i + w),
            ];
            for j in nb {
                match j {
                    Some(j) if m[j] => {
                        if !seen[j] {
                            seen[j] = true;
                            stack.push(j);
                        }
                    }
                    Some(j) => {
                        border += 1;
                        if ring[j] {
                            ringed += 1;
                        }
                    }
                    None => border += 1,
                }
            }
        }
        if size >= min {
            count += 1;
            largest = largest.max(size);
            if border > 0 && ringed * 4 >= border * 3 {
                holes += 1;
                hole_px += size;
                if let Some(mk) = mask.as_deref_mut() {
                    for &i in &comp {
                        mk[i] = true;
                    }
                }
            }
        }
    }
    (count, largest, holes, hole_px)
}

/// The sheet stills views plus the top: (name, direction from the target).
pub(crate) const VIEWS: [(&str, Point3); 4] = [("front", [0.0, 0.02, 1.0]), ("three-quarter", [-0.75, 0.05, 0.66]), ("back", [0.0, 0.08, -1.0]), ("top", [0.0, 1.0, 0.12])];

/// Head centre and top of the cast head (the sheet cameras' anchors).
pub(crate) fn anchors(inp: &Inputs) -> (Point3, f32) {
    let (lo, hi) = bbox(&inp.head.positions);
    (scale(add(lo, hi), 0.5), hi[1])
}

fn still_cam(hc: Point3, top: f32, d: Point3) -> Camera {
    let target = [hc[0], top - 0.13, hc[2]];
    let dn = normalize(d);
    let up = if dn[1] > 0.9 { [0.0, 0.0, -1.0] } else { [0.0, 1.0, 0.0] };
    Camera { eye: add(target, scale(dn, 1.25)), target, up, fov_deg: 16.0, width: 560, height: 640 }
}

/// The run strip camera of frame `f` (behind at 3/4, following the body).
fn strip_cam(rc: &RunCtx, hc: Point3, top: f32, f: usize) -> (Camera, BoneXf, BoneXf) {
    let pose = &rc.clip.frames[f];
    let bodyp = rc.clip.body.get(f).copied().unwrap_or(*pose);
    let hx = bone_xf(pose);
    let bx = bone_xf(&bodyp);
    let tgt = bx.apply([hc[0], top - 0.33, hc[2]]);
    let eye = add(tgt, scale(normalize([0.7, 0.15, -0.7]), 2.2));
    (Camera { eye, target: tgt, up: [0.0, 1.0, 0.0], fov_deg: 20.0, width: 380, height: 560 }, hx, bx)
}

/// A head-relative still view in run frame `f` (the camera rides with the
/// head, so motion that opens the hair shows as bare scalp).
fn run_view_cam(rc: &RunCtx, hc: Point3, top: f32, d: Point3, f: usize) -> (Camera, BoneXf, BoneXf) {
    let pose = &rc.clip.frames[f];
    let bodyp = rc.clip.body.get(f).copied().unwrap_or(*pose);
    let hx = bone_xf(pose);
    let bx = bone_xf(&bodyp);
    let c = still_cam(hc, top, d);
    let up = sub(hx.apply(add(c.eye, c.up)), hx.apply(c.eye));
    (Camera { eye: hx.apply(c.eye), target: hx.apply(c.target), up, ..c }, hx, bx)
}

/// Every number for the given sets: stills (4 views), the run strip (per
/// frame) and the 4 views riding with the head over the run frames. `kept`
/// holds each set's skinned positions per run frame (same frames for all).
pub(crate) fn measure_sets(
    sc: &Scene,
    rc: &RunCtx,
    hc: Point3,
    top: f32,
    sets: &[&CardSet],
    kept: &[&[(usize, Vec<Point3>)]],
) -> Vec<Value> {
    let mut out: Vec<serde_json::Map<String, Value>> = vec![serde_json::Map::new(); sets.len()];
    // Stills.
    let mut stills: Vec<serde_json::Map<String, Value>> = vec![serde_json::Map::new(); sets.len()];
    let mut still_mean = vec![0.0f32; sets.len()];
    let mut still_spots = vec![0u32; sets.len()];
    let mut still_holes = vec![0.0f32; sets.len()];
    for (name, d) in VIEWS {
        let cam = still_cam(hc, top, d);
        let pv: Vec<(&CardSet, &[Point3])> = sets.iter().map(|s| (*s, s.pos.as_slice())).collect();
        for (k, v) in view(&cam, sc, None, &pv).into_iter().enumerate() {
            still_mean[k] += v.bare_pct / VIEWS.len() as f32;
            still_spots[k] += v.spots;
            if name != "top" {
                still_holes[k] += v.hole_pct / 3.0;
            }
            stills[k].insert(name.to_string(), v.json());
        }
    }
    // Run frames.
    let n = kept.iter().map(|k| k.len()).min().unwrap_or(0);
    let mut strip: Vec<Vec<Value>> = vec![Vec::new(); sets.len()];
    let mut strip_mean = vec![0.0f32; sets.len()];
    let mut strip_spots = vec![0u32; sets.len()];
    let mut strip_holes = vec![0.0f32; sets.len()];
    let mut rv: Vec<Vec<(f32, u32, f32)>> = vec![vec![(0.0, 0, 0.0); VIEWS.len()]; sets.len()];
    for i in 0..n {
        let f = kept[0][i].0;
        let pv: Vec<(&CardSet, &[Point3])> = sets.iter().zip(kept).map(|(s, k)| (*s, k[i].1.as_slice())).collect();
        let (cam, hx, bx) = strip_cam(rc, hc, top, f);
        for (k, v) in view(&cam, sc, Some((&hx, &bx)), &pv).into_iter().enumerate() {
            strip_mean[k] += v.bare_pct / n as f32;
            strip_spots[k] += v.spots;
            strip_holes[k] += v.hole_pct / n as f32;
            let mut j = v.json();
            j["frame"] = json!(f);
            strip[k].push(j);
        }
        for (vi, (_, d)) in VIEWS.iter().enumerate() {
            let (cam, hx, bx) = run_view_cam(rc, hc, top, *d, f);
            for (k, v) in view(&cam, sc, Some((&hx, &bx)), &pv).into_iter().enumerate() {
                let e = &mut rv[k][vi];
                e.0 += v.bare_pct / n as f32;
                e.1 += v.spots;
                e.2 = e.2.max(v.bare_pct);
            }
        }
    }
    for k in 0..sets.len() {
        out[k].insert("stills".into(), Value::Object(stills[k].clone()));
        out[k].insert("stills_mean_bare_pct".into(), json!(r2(still_mean[k])));
        out[k].insert("stills_spots".into(), json!(still_spots[k]));
        out[k].insert("stills_sheet_hole_pct".into(), json!(r2(still_holes[k])));
        if n > 0 {
            out[k].insert("run_strip".into(), Value::Array(strip[k].clone()));
            out[k].insert("run_strip_mean_bare_pct".into(), json!(r2(strip_mean[k])));
            out[k].insert("run_strip_spots".into(), json!(strip_spots[k]));
            out[k].insert("run_strip_hole_pct".into(), json!(r2(strip_holes[k])));
            let mut m = serde_json::Map::new();
            for (vi, (name, _)) in VIEWS.iter().enumerate() {
                let e = rv[k][vi];
                m.insert(name.to_string(), json!({"mean_bare_pct": r2(e.0), "max_bare_pct": r2(e.2), "spots": e.1}));
            }
            out[k].insert("run_views".into(), Value::Object(m));
        }
    }
    out.into_iter().map(Value::Object).collect()
}

/// The frames the run strip shows (6 over the run window).
pub(crate) fn sheet_frames(rc: &RunCtx) -> Vec<usize> {
    let w = rc.clip.run_window();
    (0..6).map(|i| w.start + i * (w.end - w.start) / 6).collect()
}

/// Runs a card set (weights on `rc`'s skeleton) through the run clip and
/// returns its run strip frames (skinned positions), with the excursion
/// check over the run (vertices thrown past their card's reach: a broken
/// transform, not hair motion).
pub(crate) fn run_frames(rc: &RunCtx, set: &CardSet) -> (Vec<(usize, Vec<Point3>)>, Excursion) {
    let keep = sheet_frames(rc);
    let r = motion::run_cards(&rc.rig, rc.nbones, &set.pos, &set.tris, &set.w, &rc.cols, &rc.clip, &rc.popts, rc.clip.run_window(), 2, &keep);
    (r.kept, r.excursion)
}

/// A plain picture of a hair set (no scalp recolouring when `sc.scalp`
/// flags nothing) from a sheet still view (`d`: direction from the target).
pub(crate) fn still_picture(sc: &Scene, hc: Point3, top: f32, d: Point3, set: &CardSet, pos: &[Point3]) -> (Camera, Vec<u8>) {
    let cam = still_cam(hc, top, d);
    let img = draw(&cam, sc, None, RED, Some((set, pos)));
    (cam, img)
}

/// A plain picture of a hair set in run frame `f` (`pos`: its skinned
/// positions there), from the run strip camera.
pub(crate) fn strip_picture(sc: &Scene, rc: &RunCtx, hc: Point3, top: f32, f: usize, set: &CardSet, pos: &[Point3]) -> (Camera, Vec<u8>) {
    let (cam, hx, bx) = strip_cam(rc, hc, top, f);
    let img = draw(&cam, sc, Some((&hx, &bx)), RED, Some((set, pos)));
    (cam, img)
}
