//! Relaxing existing UVs (Blender's Minimize Stretch, as a solver).
//!
//! Every UV island (faces joined by edges whose corners carry identical UVs
//! on both sides, the same islands [`super::metrics`] counts) is refined
//! with as-rigid-as-possible iterations (Liu et al. 2008) towards its 3D
//! shape at the island's own scale (`sqrt(UV area / 3D area)`), so islands
//! keep their size and place. Pinned corners ([`super::pin_layer`]) stay
//! fixed; with `faces` given, only islands that hold one of those faces
//! move, and only the UVs of those faces' corners. Each step is followed by
//! a line search that stops before any triangle's UV area reaches zero, so
//! every triangle keeps its orientation: relaxing never adds flipped
//! triangles, and an artist's deliberately mirrored triangles stay mirrored
//! (they get a mirrored target, so ARAP does not try to unfold them).
//! Triangles with exactly zero UV area keep their corners. An island with
//! no pin keeps its area-weighted UV centroid.

use super::chart::{ChartMesh, Ctx};
use super::geom::*;
use super::{par_map, pin_layer, pinned, seams_from_layer, segment, UvError};
use crate::attr::{AttrDomain, AttrKind};
use crate::handles::FaceId;
use crate::mesh::Mesh;

/// Options for [`relax`].
#[derive(Clone, Debug, PartialEq)]
pub struct RelaxOptions {
    /// Corner UV layer to relax (`Vec2`, must exist). Default `uv0`.
    pub layer: String,
    /// Most ARAP iterations per island (1 ..= 1000); an island stops early
    /// once a step moves no UV by more than 0.1% of its size. Default 20.
    pub iterations: u32,
    /// Only these faces' UVs move (`None`: every face).
    pub faces: Option<Vec<FaceId>>,
}

impl Default for RelaxOptions {
    fn default() -> Self {
        RelaxOptions {
            layer: crate::attr::UV0.to_string(),
            iterations: 20,
            faces: None,
        }
    }
}

/// What [`relax`] did.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct RelaxReport {
    /// Islands relaxed.
    pub islands: usize,
    /// UV points (wedges) that were free to move.
    pub free_points: usize,
    /// Most iterations any island ran.
    pub iterations: u32,
    /// Islands left as they were (no area in 3D or UV, the solve failed,
    /// or rounding to stored `f32` would have folded a triangle).
    pub skipped: usize,
}

/// Relaxes the UV layer `opts.layer` in place. See the module docs. The
/// mesh is unchanged on error.
pub fn relax(mesh: &mut Mesh, opts: &RelaxOptions) -> Result<RelaxReport, UvError> {
    if !(1..=1000).contains(&opts.iterations) {
        return Err(UvError::InvalidOption(
            "iterations must be in 1 ..= 1000".into(),
        ));
    }
    match mesh.attr(AttrDomain::Corner, &opts.layer).map(|a| a.kind()) {
        None => return Err(UvError::MissingLayer(opts.layer.clone())),
        Some(AttrKind::Vec2) => {}
        Some(_) => return Err(UvError::LayerKind(opts.layer.clone())),
    }
    if let Some(fs) = &opts.faces {
        if let Some(f) = fs.iter().find(|&&f| !mesh.is_face_alive(f)) {
            return Err(UvError::InvalidOption(format!(
                "face {} is not a live face",
                f.raw()
            )));
        }
    }
    let (writes, report) = {
        let m: &Mesh = mesh;
        compute(m, opts)
    };
    let data = mesh
        .attr_mut(AttrDomain::Corner, &opts.layer)
        .and_then(|a| a.as_vec2_mut())
        .expect("checked above");
    for (h, p) in writes {
        data[h as usize] = p;
    }
    Ok(report)
}

/// One island's result: corner writes, free wedges, iterations; `None` if
/// skipped.
type IslandOut = Option<(Vec<(u32, [f32; 2])>, usize, u32)>;

fn compute(mesh: &Mesh, opts: &RelaxOptions) -> (Vec<(u32, [f32; 2])>, RelaxReport) {
    let uv = mesh
        .attr(AttrDomain::Corner, &opts.layer)
        .and_then(|a| a.as_vec2())
        .expect("checked");
    let pins = mesh
        .attr(AttrDomain::Corner, &pin_layer(&opts.layer))
        .and_then(|a| a.as_i32());
    let mut selected: Option<Vec<bool>> = None;
    if let Some(fs) = &opts.faces {
        let mut s = vec![false; mesh.face_slots()];
        for f in fs {
            s[f.index()] = true;
        }
        selected = Some(s);
    }
    let mut ctx = Ctx::new(mesh);
    for e in seams_from_layer(mesh, &opts.layer) {
        ctx.cut[e.index()] = true;
    }
    let mut islands = segment::seam_charts(&mut ctx);
    if let Some(sel) = &selected {
        islands.retain(|fs| fs.iter().any(|f| sel[f.index()]));
    }
    let c: &Ctx = &ctx;
    let results: Vec<IslandOut> = par_map(&islands, |faces| {
        let cm = c.build_scratch(faces.clone());
        relax_island(mesh, &cm, uv, pins, selected.as_deref(), opts.iterations)
    });
    ctx.free_scratch();
    let mut report = RelaxReport::default();
    let mut writes = Vec::new();
    for r in results {
        match r {
            Some((w, free, it)) => {
                report.islands += 1;
                report.free_points += free;
                report.iterations = report.iterations.max(it);
                writes.extend(w);
            }
            None => report.skipped += 1,
        }
    }
    (writes, report)
}

fn relax_island(
    mesh: &Mesh,
    cm: &ChartMesh,
    uv: &[[f32; 2]],
    pins: Option<&[i32]>,
    selected: Option<&[bool]>,
    iterations: u32,
) -> IslandOut {
    let n = cm.pos.len();
    // Stored v points down: work with v up (counter-clockwise = front).
    let mut p: Vec<V2> = vec![[0.0; 2]; n];
    let mut fixed = vec![false; n];
    let mut touches_selected = vec![selected.is_none(); n];
    let mut has_pin = false;
    for &(h, w) in &cm.corners {
        let q = uv[h as usize];
        p[w as usize] = [q[0] as f64, 1.0 - q[1] as f64];
        if pins.is_some_and(|pn| pn[h as usize] != 0) {
            fixed[w as usize] = true;
            has_pin = true;
        }
        if let Some(sel) = selected {
            if let Some(f) = mesh.face(crate::handles::HalfEdgeId::new(h)) {
                if sel[f.index()] {
                    touches_selected[w as usize] = true;
                }
            }
        }
    }
    for w in 0..n {
        if !touches_selected[w] {
            fixed[w] = true;
            has_pin = true;
        }
    }
    let frames = pinned::frames(cm);
    // Scale from the unsigned UV area: an island with mirrored pieces would
    // otherwise cancel itself out and be shrunk.
    let (signed, auv, a3) = pinned::areas(cm, &frames, &p);
    if not_gt(auv, 0.0) || not_gt(a3, 0.0) {
        return None;
    }
    // A mirrored island (mostly clockwise in v-up UVs) is relaxed mirrored
    // back.
    let mirror = signed < 0.0;
    if mirror {
        for q in &mut p {
            q[0] = -q[0];
        }
    }
    let centroid = |p: &[V2]| -> V2 {
        let (mut c, mut a) = ([0.0; 2], 0.0);
        for t in &cm.tris {
            let [x, y, z] = t.map(|i| p[i as usize]);
            let ar = 0.5 * orient2(x, y, z).abs();
            c[0] += ar * (x[0] + y[0] + z[0]) / 3.0;
            c[1] += ar * (x[1] + y[1] + z[1]) / 3.0;
            a += ar;
        }
        if a > 0.0 {
            [c[0] / a, c[1] / a]
        } else {
            [0.0; 2]
        }
    };
    let c0 = centroid(&p);
    // A UV triangle with exactly zero area has no orientation to keep: its
    // corners are held, so it stays degenerate instead of opening up flipped.
    for t in &cm.tris {
        if orient2(p[t[0] as usize], p[t[1] as usize], p[t[2] as usize]) == 0.0 {
            for &w in t {
                fixed[w as usize] = true;
            }
            // Held corners must stay put: no centroid restore, and only
            // free corners are written.
            has_pin = true;
        }
    }
    if !has_pin {
        // Hold the wedge nearest the centroid (removes the translation
        // freedom); the centroid is restored afterwards.
        let w = (0..n)
            .min_by(|&a, &b| {
                let da = sub2(p[a], c0);
                let db = sub2(p[b], c0);
                dot2(da, da).total_cmp(&dot2(db, db)).then(a.cmp(&b))
            })
            .expect("island has wedges");
        fixed[w] = true;
    }
    let free = fixed.iter().filter(|&&f| !f).count();
    if free == 0 {
        return Some((Vec::new(), 0, 0));
    }
    // Every triangle keeps its orientation: the line search stops before
    // any triangle's UV area reaches zero, whatever its sign, and a
    // triangle that starts flipped (an artist's mirrored piece inside an
    // island) gets a mirrored target, so ARAP does not try to unfold it
    // through zero area.
    let sign: Vec<f64> = cm
        .tris
        .iter()
        .map(|t| orient2(p[t[0] as usize], p[t[1] as usize], p[t[2] as usize]))
        .collect();
    let guard: Vec<bool> = sign.iter().map(|&a| a != 0.0).collect();
    let frames: Vec<Option<[V2; 3]>> = frames
        .iter()
        .zip(&sign)
        .map(|(f, &a)| f.map(|x| if a < 0.0 { x.map(|q| [q[0], -q[1]]) } else { x }))
        .collect();
    let scale = (auv / a3).sqrt();
    let it = pinned::arap_pinned(cm, &frames, scale, &fixed, &guard, &mut p, iterations).ok()?;
    if !has_pin {
        let c1 = centroid(&p);
        let d = sub2(c0, c1);
        for q in &mut p {
            q[0] += d[0];
            q[1] += d[1];
        }
    }
    if mirror {
        for q in &mut p {
            q[0] = -q[0];
        }
    }
    // As stored (f32, v down): a triangle that was not flipped must not
    // have become flipped or collapsed by rounding; otherwise the island
    // is left as it was.
    let stored: Vec<V2> = p
        .iter()
        .map(|q| [q[0] as f32 as f64, 1.0 - (1.0 - q[1]) as f32 as f64])
        .collect();
    let m = if mirror { -1.0 } else { 1.0 };
    let folded = cm.tris.iter().zip(&sign).any(|(t, &a)| {
        a != 0.0
            && not_gt(
                m * a.signum()
                    * orient2(
                        stored[t[0] as usize],
                        stored[t[1] as usize],
                        stored[t[2] as usize],
                    ),
                0.0,
            )
    });
    if folded || !stored.iter().all(|q| q[0].is_finite() && q[1].is_finite()) {
        return None;
    }
    let writes = cm
        .corners
        .iter()
        .filter(|&&(_, w)| !fixed[w as usize] || !has_pin)
        .map(|&(h, w)| {
            let q = p[w as usize];
            (h, [q[0] as f32, (1.0 - q[1]) as f32])
        })
        .collect();
    Some((writes, free, it))
}
