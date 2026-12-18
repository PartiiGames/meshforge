//! Garments from sewing patterns: flat 2D panels with smooth outlines,
//! meshed with even, isotropic triangles whose boundary follows the outline
//! exactly, sewn along their seams (welded vertices, matching counts) and
//! placed around a dress form, ready for [`ClothSim`](super::cloth::ClothSim).
//!
//! - [`sew_panels`]: any pattern. Each [`Panel`] is a closed outline of
//!   [`PanelEdge`]s (lines and cubic Béziers, metres); a [`Seam`] joins
//!   two edges (the first's start to the second's end). Every edge is
//!   sampled at even arc length, both edges of a seam with the same count,
//!   so the seam welds vertex to vertex; the panels are meshed by
//!   constrained Delaunay triangulation of a triangular lattice
//!   (`mesh2d`), so a curved neckline is a curve, not a grid staircase.
//! - [`tshirt`]: a crew-neck T-shirt from body sizes ([`TshirtParams`]):
//!   front and back panels, two set-in sleeves whose cap length matches the
//!   armhole, placed around a form ([`FormFit`]; the built-in
//!   [`dress_form`] by default) and relaxed to its pattern lengths so the
//!   simulation starts unstrained.
//! - [`cap`]: a six- or five-panel baseball cap drafted from the head
//!   circumference and crown height ([`CapParams`], [`cap_pattern`]), or
//!   any crown pattern ([`cap_from_pattern`]), sewn, shaped on a hat block
//!   by the cloth solver and measured against its pattern ([`CapMeasure`]).
//! - [`walker`]: a capsule body (an abstract mannequin) that sways or walks
//!   in place, and a loop runner that simulates a garment on it and keeps
//!   one seamless cycle.
//!
//! Units are metres; Y is up, the form faces +Z. The output is
//! deterministic: the same input gives the same bits on every platform
//! (the meshing runs in `f64` in a fixed order, and the placement's
//! trigonometry goes through `libm`, not the platform's maths library).

mod cap;
mod cap_band;
mod form;
mod mesh2d;
mod tshirt;
pub mod walker;

pub use cap::{
    cap, cap_from_pattern, cap_from_pattern_on, cap_pattern, BandShape, Cap, CapHead, CapMeasure, CapOffHead, CapPanels, CapParams, CapPattern,
    SeamMeasure, COMPRESSION_WARNING, MAX_CAP_VERTICES, OFF_HEAD_FRAMES, SEAM_MISMATCH_TOLERANCE, SEAM_TURN_WARNING,
    SOFT_CROWN_HEIGHT,
};
pub use form::{
    dress_form, dress_form_arm, dress_form_with_arms, FormFit, ARM_ANGLE_DEG, FORM_BASE,
};
#[cfg(test)]
pub(crate) use tshirt::NoUntangle;
pub use tshirt::{
    tshirt, tshirt_pattern, Fit, Garment, TshirtParams, TshirtPattern, MAX_ARM_DOWN_DEG, STRAIN_WARNING,
};

use crate::math::Point3;

/// One piece of a panel outline, in pattern coordinates (metres).
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Seg {
    /// A straight line from the first point to the second.
    Line([f64; 2], [f64; 2]),
    /// A cubic Bézier: start, two control points, end.
    Cubic([f64; 2], [f64; 2], [f64; 2], [f64; 2]),
}

impl Seg {
    fn start(&self) -> [f64; 2] {
        match *self {
            Seg::Line(a, _) | Seg::Cubic(a, _, _, _) => a,
        }
    }
    fn end(&self) -> [f64; 2] {
        match *self {
            Seg::Line(_, b) | Seg::Cubic(_, _, _, b) => b,
        }
    }
    fn at(&self, t: f64) -> [f64; 2] {
        match *self {
            Seg::Line(a, b) => [a[0] + (b[0] - a[0]) * t, a[1] + (b[1] - a[1]) * t],
            Seg::Cubic(a, b, c, d) => {
                let u = 1.0 - t;
                let (w0, w1, w2, w3) = (u * u * u, 3.0 * u * u * t, 3.0 * u * t * t, t * t * t);
                [
                    a[0] * w0 + b[0] * w1 + c[0] * w2 + d[0] * w3,
                    a[1] * w0 + b[1] * w1 + c[1] * w2 + d[1] * w3,
                ]
            }
        }
    }
}

/// What an edge of a panel is: sewn to another, or a finished edge of the
/// garment (which the look draws as a folded hem or a band).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Finish {
    /// Sewn (or left raw).
    Seam,
    /// A neckline (a rib band on a T-shirt).
    Neck,
    /// The bottom hem.
    Hem,
    /// A sleeve end.
    Cuff,
}

impl Finish {
    /// 0 seam, 1 neck, 2 hem, 3 cuff (the render attribute's code).
    pub fn code(self) -> u8 {
        match self {
            Finish::Seam => 0,
            Finish::Neck => 1,
            Finish::Hem => 2,
            Finish::Cuff => 3,
        }
    }
}

/// One edge of a panel outline: connected segments.
#[derive(Clone, Debug, PartialEq)]
pub struct PanelEdge {
    /// A name for reports ("side_r", "neck", ...).
    pub name: String,
    /// The curve, each segment starting where the last one ended.
    pub segs: Vec<Seg>,
    /// Sewn or finished.
    pub finish: Finish,
}

/// A flat pattern piece: a closed, counter-clockwise outline (seen from
/// the garment's outside), each edge starting where the last one ended.
#[derive(Clone, Debug, PartialEq)]
pub struct Panel {
    /// A name for reports ("front", "sleeve_l", ...).
    pub name: String,
    /// The outline.
    pub edges: Vec<PanelEdge>,
}

/// Two edges sewn together: edge `a.1` of panel `a.0` and edge `b.1` of
/// panel `b.0`, the start of `a` to the end of `b` (outlines run
/// counter-clockwise, so two panels side by side meet with their edges
/// running opposite ways).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Seam {
    /// (panel, edge).
    pub a: (usize, usize),
    /// (panel, edge).
    pub b: (usize, usize),
}

/// Why a garment could not be made.
#[derive(Clone, Debug, PartialEq)]
#[non_exhaustive]
pub enum GarmentError {
    /// An option or size is out of range: (field, why).
    BadOption(&'static str, String),
    /// The pattern is malformed: why.
    BadPattern(String),
    /// Meshing a panel failed (a bug): panel, why.
    Mesh(String, String),
    /// Shaping the sewn garment failed after sewing (a bug: the solver or
    /// a form could not be built): stage (`cap`, `head`, `block`, `table`), why.
    Shape(&'static str, String),
}

impl std::fmt::Display for GarmentError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            GarmentError::BadOption(k, why) => write!(f, "garment {k} {why}"),
            GarmentError::BadPattern(why) => write!(f, "garment pattern: {why}"),
            GarmentError::Mesh(p, why) => write!(f, "garment panel {p} could not be meshed: {why}"),
            GarmentError::Shape(stage, why) => write!(f, "garment shaping failed ({stage}): {why}"),
        }
    }
}

impl std::error::Error for GarmentError {}

/// Panels meshed and sewn: one welded triangle mesh plus, per panel, its
/// own (unwelded) vertices in pattern coordinates.
#[derive(Clone, Debug, PartialEq)]
pub struct Sewn {
    /// Welded vertices.
    pub vertex_count: usize,
    /// Triangles over the welded vertices, counter-clockwise seen from the
    /// outside, panel by panel.
    pub triangles: Vec<[u32; 3]>,
    /// Panel of each triangle.
    pub triangle_panel: Vec<u16>,
    /// Per panel: the pattern position of each of its vertices.
    pub panel_points: Vec<Vec<[f64; 2]>>,
    /// Per panel: the welded vertex of each of its vertices.
    pub panel_vertex: Vec<Vec<u32>>,
    /// Per panel: its triangles over its own vertices (the same order as
    /// `triangles`).
    pub panel_triangles: Vec<Vec<[u32; 3]>>,
    /// Per panel and edge: the panel vertices along the edge, start to end.
    pub edge_points: Vec<Vec<Vec<u32>>>,
    /// The welded vertex's first (panel, panel vertex).
    pub home: Vec<(u16, u32)>,
    /// Spacing used (m).
    pub spacing: f64,
}

/// Flattens an edge to a fine polyline with cumulative arc lengths.
fn flatten(segs: &[Seg]) -> (Vec<[f64; 2]>, Vec<f64>) {
    let mut pts = vec![segs[0].start()];
    for s in segs {
        let k = match s {
            Seg::Line(..) => 1,
            Seg::Cubic(..) => 256,
        };
        for i in 1..=k {
            pts.push(s.at(i as f64 / k as f64));
        }
    }
    let mut acc = vec![0.0];
    for i in 1..pts.len() {
        let d = ((pts[i][0] - pts[i - 1][0]).powi(2) + (pts[i][1] - pts[i - 1][1]).powi(2)).sqrt();
        acc.push(acc[i - 1] + d);
    }
    (pts, acc)
}

/// Arc length of an edge.
pub fn edge_length(segs: &[Seg]) -> f64 {
    let (_, acc) = flatten(segs);
    acc[acc.len() - 1]
}

/// `n + 1` points at even arc length along the edge (ends exact).
pub(crate) fn sample(segs: &[Seg], n: usize) -> Vec<[f64; 2]> {
    let (pts, acc) = flatten(segs);
    let total = acc[acc.len() - 1];
    let mut out = Vec::with_capacity(n + 1);
    let mut j = 0usize;
    for i in 0..=n {
        if i == 0 {
            out.push(segs[0].start());
            continue;
        }
        if i == n {
            out.push(segs[segs.len() - 1].end());
            continue;
        }
        let s = total * i as f64 / n as f64;
        while j + 1 < acc.len() - 1 && acc[j + 1] < s {
            j += 1;
        }
        let d = acc[j + 1] - acc[j];
        let t = if d > 0.0 { (s - acc[j]) / d } else { 0.0 };
        out.push([
            pts[j][0] + (pts[j + 1][0] - pts[j][0]) * t,
            pts[j][1] + (pts[j + 1][1] - pts[j][1]) * t,
        ]);
    }
    out
}

fn find(parent: &mut [u32], mut i: u32) -> u32 {
    while parent[i as usize] != i {
        parent[i as usize] = parent[parent[i as usize] as usize];
        i = parent[i as usize];
    }
    i
}

/// Checks a pattern's shape: closed outlines, seams between existing
/// edges, no edge in two seams.
pub(super) fn check_pattern(panels: &[Panel], seams: &[Seam]) -> Result<(), GarmentError> {
    if panels.is_empty() {
        return Err(GarmentError::BadPattern("no panels".into()));
    }
    if panels.len() > u16::MAX as usize {
        return Err(GarmentError::BadPattern("too many panels".into()));
    }
    for p in panels {
        if p.edges.is_empty() || p.edges.iter().any(|e| e.segs.is_empty()) {
            return Err(GarmentError::BadPattern(format!(
                "panel {} has an empty edge",
                p.name
            )));
        }
        for (i, e) in p.edges.iter().enumerate() {
            for s in &e.segs {
                let ok = match *s {
                    Seg::Line(a, b) => [a, b].iter().all(|q| q[0].is_finite() && q[1].is_finite()),
                    Seg::Cubic(a, b, c, d) => [a, b, c, d]
                        .iter()
                        .all(|q| q[0].is_finite() && q[1].is_finite()),
                };
                if !ok {
                    return Err(GarmentError::BadPattern(format!(
                        "panel {} edge {} has a non-finite point",
                        p.name, e.name
                    )));
                }
            }
            for w in e.segs.windows(2) {
                let (a, b) = (w[0].end(), w[1].start());
                if (a[0] - b[0]).abs() + (a[1] - b[1]).abs() > 1e-9 {
                    return Err(GarmentError::BadPattern(format!(
                        "panel {} edge {}: segments do not join",
                        p.name, e.name
                    )));
                }
            }
            let next = &p.edges[(i + 1) % p.edges.len()];
            let (a, b) = (e.segs[e.segs.len() - 1].end(), next.segs[0].start());
            if (a[0] - b[0]).abs() + (a[1] - b[1]).abs() > 1e-9 {
                return Err(GarmentError::BadPattern(format!(
                    "panel {}: edge {} does not end where {} starts",
                    p.name, e.name, next.name
                )));
            }
        }
    }
    let mut used: Vec<(usize, usize)> = Vec::new();
    for s in seams {
        for &(p, e) in &[s.a, s.b] {
            if p >= panels.len() || e >= panels[p].edges.len() {
                return Err(GarmentError::BadPattern(format!(
                    "seam names a missing edge ({p}, {e})"
                )));
            }
            if used.contains(&(p, e)) {
                return Err(GarmentError::BadPattern(format!(
                    "edge {} of panel {} is in two seams",
                    panels[p].edges[e].name, panels[p].name
                )));
            }
            used.push((p, e));
        }
    }
    Ok(())
}

/// Meshes every panel at about `spacing` metres between vertices and sews
/// the seams; see the module docs.
pub fn sew_panels(panels: &[Panel], seams: &[Seam], spacing: f64) -> Result<Sewn, GarmentError> {
    check_pattern(panels, seams)?;
    if !(spacing.is_finite() && spacing >= 1e-4) {
        return Err(GarmentError::BadOption(
            "spacing",
            format!("must be at least 0.0001 m, got {spacing}"),
        ));
    }
    // Sample counts: a seam's two edges share the count of the longer one.
    let lens: Vec<Vec<f64>> = panels
        .iter()
        .map(|p| p.edges.iter().map(|e| edge_length(&e.segs)).collect())
        .collect();
    let mut count: Vec<Vec<usize>> = lens
        .iter()
        .map(|l| {
            l.iter()
                .map(|&x| ((x / spacing).round() as usize).max(1))
                .collect()
        })
        .collect();
    for s in seams {
        let n = ((lens[s.a.0][s.a.1].max(lens[s.b.0][s.b.1]) / spacing).round() as usize).max(1);
        count[s.a.0][s.a.1] = n;
        count[s.b.0][s.b.1] = n;
    }
    // An open (finished) edge gets at least three pieces: one whose ends
    // the seams weld together (a cuff) would otherwise close up into two
    // edges lying on each other.
    for (pi, p) in panels.iter().enumerate() {
        for ei in 0..p.edges.len() {
            if !seams.iter().any(|s| s.a == (pi, ei) || s.b == (pi, ei)) {
                count[pi][ei] = count[pi][ei].max(3);
            }
        }
    }
    let total_samples: usize = count.iter().flatten().sum();
    if total_samples > 4_000_000 {
        return Err(GarmentError::BadOption(
            "spacing",
            format!("{spacing} m makes too many vertices"),
        ));
    }
    // Outlines, sampled; each must be simple, and the whole pattern small
    // enough to mesh (the interior lattice is about area / (h^2 sqrt(3)/2)
    // points).
    let mut outlines = Vec::with_capacity(panels.len());
    let mut edge_points = Vec::with_capacity(panels.len());
    let mut lattice = 0.0f64;
    for (pi, p) in panels.iter().enumerate() {
        let mut boundary: Vec<[f64; 2]> = Vec::new();
        let mut starts = Vec::with_capacity(p.edges.len());
        for (ei, e) in p.edges.iter().enumerate() {
            let s = sample(&e.segs, count[pi][ei]);
            starts.push(boundary.len());
            boundary.extend_from_slice(&s[..s.len() - 1]);
        }
        let nb = boundary.len();
        let edge_of = |k: usize| {
            let e = starts.iter().rposition(|&st| st <= k).unwrap_or(0);
            p.edges[e].name.as_str()
        };
        match mesh2d::outline_fault(&boundary) {
            None => {}
            Some(mesh2d::OutlineFault::ZeroLength(k)) => {
                return Err(GarmentError::BadPattern(format!(
                    "panel {} edge {} has a zero-length piece at {:?}",
                    p.name,
                    edge_of(k),
                    boundary[k]
                )))
            }
            Some(mesh2d::OutlineFault::Crossing(i, j)) => {
                return Err(GarmentError::BadPattern(format!(
                    "panel {} outline crosses or touches itself: edge {} near {:?} and edge {} near {:?}",
                    p.name,
                    edge_of(i),
                    boundary[i],
                    edge_of(j),
                    boundary[j]
                )))
            }
        }
        lattice += mesh2d::signed_area(&boundary).abs() / (spacing * spacing * 3f64.sqrt() / 2.0);
        let ep: Vec<Vec<u32>> = (0..p.edges.len())
            .map(|ei| {
                (0..=count[pi][ei])
                    .map(|k| ((starts[ei] + k) % nb) as u32)
                    .collect()
            })
            .collect();
        outlines.push(boundary);
        edge_points.push(ep);
    }
    if lattice + total_samples as f64 > 4.0e6 {
        return Err(GarmentError::BadOption(
            "spacing",
            format!(
                "{spacing} m makes about {:.0} vertices (at most 4,000,000)",
                lattice + total_samples as f64
            ),
        ));
    }
    let mut panel_points = Vec::with_capacity(panels.len());
    let mut panel_tris = Vec::with_capacity(panels.len());
    for (pi, p) in panels.iter().enumerate() {
        let m = mesh2d::mesh_polygon(&outlines[pi], spacing, pi as u64)
            .map_err(|e| GarmentError::Mesh(p.name.clone(), e))?;
        panel_points.push(m.pts);
        panel_tris.push(m.tris);
    }
    // Weld.
    let offs: Vec<u32> = panel_points
        .iter()
        .scan(0u32, |acc, p| {
            let o = *acc;
            *acc += p.len() as u32;
            Some(o)
        })
        .collect();
    let total: usize = panel_points.iter().map(|p| p.len()).sum();
    let mut parent: Vec<u32> = (0..total as u32).collect();
    for s in seams {
        let ea = &edge_points[s.a.0][s.a.1];
        let eb = &edge_points[s.b.0][s.b.1];
        let n = ea.len() - 1;
        for k in 0..=n {
            let ga = offs[s.a.0] + ea[k];
            let gb = offs[s.b.0] + eb[n - k];
            let (ra, rb) = (find(&mut parent, ga), find(&mut parent, gb));
            if ra != rb {
                let (lo, hi) = (ra.min(rb), ra.max(rb));
                parent[hi as usize] = lo;
            }
        }
    }
    let mut id = vec![u32::MAX; total];
    let mut home = Vec::new();
    let mut panel_vertex = Vec::with_capacity(panels.len());
    for (pi, pts) in panel_points.iter().enumerate() {
        let mut pv = Vec::with_capacity(pts.len());
        for li in 0..pts.len() as u32 {
            let r = find(&mut parent, offs[pi] + li) as usize;
            if id[r] == u32::MAX {
                id[r] = home.len() as u32;
                home.push((pi as u16, li));
            }
            pv.push(id[r]);
        }
        panel_vertex.push(pv);
    }
    let mut triangles = Vec::new();
    let mut triangle_panel = Vec::new();
    for (pi, tris) in panel_tris.iter().enumerate() {
        for t in tris {
            let g = t.map(|v| panel_vertex[pi][v as usize]);
            if g[0] == g[1] || g[1] == g[2] || g[0] == g[2] {
                return Err(GarmentError::BadPattern(format!(
                    "a seam welds two corners of one triangle in panel {}",
                    panels[pi].name
                )));
            }
            triangles.push(g);
            triangle_panel.push(pi as u16);
        }
    }
    // Welded, every edge must be in one or two triangles.
    let (_, nonman) = edge_report(&triangles);
    if nonman > 0 {
        return Err(GarmentError::BadPattern(format!(
            "the seams weld {nonman} edges into three or more triangles (an edge too short for its seam?)"
        )));
    }
    Ok(Sewn {
        vertex_count: home.len(),
        triangles,
        triangle_panel,
        panel_points,
        panel_vertex,
        panel_triangles: panel_tris,
        edge_points,
        home,
        spacing,
    })
}

/// Every edge of `tris` once, as (lower id, higher id), with how many
/// triangles use it; sorted.
pub(crate) fn edge_counts(tris: &[[u32; 3]]) -> Vec<((u32, u32), u32)> {
    let mut e: Vec<(u32, u32)> = Vec::with_capacity(tris.len() * 3);
    for t in tris {
        for k in 0..3 {
            let (a, b) = (t[k], t[(k + 1) % 3]);
            e.push((a.min(b), a.max(b)));
        }
    }
    e.sort_unstable();
    let mut out: Vec<((u32, u32), u32)> = Vec::new();
    for x in e {
        match out.last_mut() {
            Some((y, c)) if *y == x => *c += 1,
            _ => out.push((x, 1)),
        }
    }
    out
}

/// Edge counts of a welded mesh, for tests and reports: (edges used by one
/// triangle, the open borders; edges used by more than two, non-manifold).
pub fn edge_report(tris: &[[u32; 3]]) -> (usize, usize) {
    let e = edge_counts(tris);
    let boundary = e.iter().filter(|x| x.1 == 1).count();
    let nonman = e.iter().filter(|x| x.1 > 2).count();
    (boundary, nonman)
}

/// Positions as `f32` points.
pub(crate) fn to_points(p: &[[f64; 3]]) -> Vec<Point3> {
    p.iter()
        .map(|q| [q[0] as f32, q[1] as f32, q[2] as f32])
        .collect()
}
