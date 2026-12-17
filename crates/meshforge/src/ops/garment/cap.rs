//! A cap sewn from a flat pattern: the six-panel (or five-panel) baseball
//! cap crown drafted from the head size and crown height, sewn, shaped on a
//! head form (its front blocked first when structured) by the cloth
//! solver, and measured against its pattern and the head.
//!
//! **Drafting** ([`cap_pattern`]). The crown is taken as a surface of
//! revolution: the band is a circle of the head circumference `C` (radius
//! `R = C / 2π`), the profile a quarter ellipse of radius `R` and height
//! `H` (the crown height) from the band to the crown point. Each panel is a
//! gore of that surface, drafted the way globe gores are (J. P. Snyder,
//! "Map Projections: A Working Manual", U.S. Geological Survey Professional
//! Paper 1395, 1987, the sinusoidal projection and its interrupted form,
//! pp. 243-248): at arc length `s` up the profile from the band the panel
//! is `ρ(s)·α` wide, `ρ` the crown's radius at that height and `α` the
//! panel's share of the circle (60° for six panels). Laid flat, a gore
//! cannot keep every length of the dome: the sinusoidal gore keeps its
//! centre line true (its height rises by `ds`) and its curved sides come
//! out about 5 % longer than the dome's meridians, which gathers the seams
//! into ripples when sewn; a gore with true-length sides (height rising by
//! `sqrt(ds² - dw²)`, `dw` the half-width's change) has a short centre and
//! a tip angle past 60°, which bunches at the crown point. These panels
//! rise by the mean of the two. So
//!
//! - the bottom is straight and `C·α / 2π` long (`C / 6`; the band is the
//!   ellipse's equator, a geodesic of the crown),
//! - the sides are the curves that make the dome (each a run of cubic
//!   Béziers through the exact half-width with exact tangents), about
//!   2.7 % longer than the meridians,
//! - the tip angle is 59.0° for six panels (a smooth crown point needs
//!   60°; the sinusoidal gore's is 55.3°, the true-length one's 63.2°).
//!
//! Measured when choosing the blend (structured, 3,000 vertices, on the
//! block, before the head form and the smoothing): crown height 0.1136 m for 0.115 asked, p95 strain 0.022,
//! ripple at most 1.5 mm; with sinusoidal gores 0.1206 m, 0.032 and
//! 3.1 mm; with true-length sides 0.1092 m, 0.022 and 1.4 mm but 0.16
//! strain at the crown point.
//!
//! The sewn mesh is the seam line; the cutting line, `seam_allowance`
//! outside it, is [`CapPattern::cut_lines`] (for printing the pieces).
//! For five panels, one double-width front replaces two gores. Its
//! upper centre edges form a dart. Closing it brings both tips to the
//! crown point while leaving the lower front in one piece. Its two
//! hem halves trace one parabola with a level tangent at centre front.
//! No published pattern file is copied: every size comes from the two
//! inputs and the construction above.
//!
//! **Sewing.** [`sew_panels`](super::sew_panels) as for the T-shirt: each
//! panel's right side to the next panel's left side; the panels' tips weld
//! into one crown point (the seams' union, an n-way point; nothing new was
//! needed). The panel bottoms are the one open edge loop: the band, sewn to
//! the sweatband ring, modelled as pins on a rigid ring of exactly the
//! pattern's band length.
//!
//! **Shaping** ([`cap_from_pattern`], any crown pattern, the built-in or a
//! custom one). A cap's crown takes its shape from two things: the head
//! inside it and, on a structured cap, the stiffened front blocked to
//! stand up off the forehead. So every cap is settled on a head form
//! ([`CapHead`]: an ellipsoid of revolution sized from the band, its top
//! 0.95 of the band's radius above it, 8.8 cm for a 58 cm head):
//!
//! - **Soft** (unstructured): never blocked. Each vertex is put on the head
//!   by its distance from the band along the cloth (Dijkstra over pattern
//!   lengths, scaled so the crown point lands on the head's top) and a
//!   smoothed azimuth, then relaxed to its pattern lengths with the head
//!   pushing out: the head fills the cap, and where the cloth is longer
//!   than the head it stands off. A soft cap is drafted lower
//!   ([`SOFT_CROWN_HEIGHT`], 0.095 m); one drafted 0.115 m high has about
//!   2.7 cm more cloth than the head and puckers (ripple up to 4 mm).
//! - **Structured**: placed the same way on the hat block (a half
//!   spheroid of radius `R` and the height whose surface area equals the
//!   panels', less the cloth's thickness: the block the panels cover with
//!   no slack, about 2.5 % under the crown height asked for the drafted
//!   pattern), relaxed and settled there by the cloth solver with the
//!   front panels stiffened (`twill_structured`'s bending and stretch):
//!   what steaming a cap on a block, or curing its buckram there, does.
//!   Only that front keeps the blocked shape: the other panels are then
//!   put on the head as a soft cap's are and relaxed there, the front and
//!   the band held.
//!
//! The relaxation is length-only (no bending term), so cloth with length
//! to spare folds at the shortest wavelength the mesh has: a sawtooth
//! along the seams (30-70° turns between 4.5 mm segments). The relaxed
//! crown is smoothed across the surface (Taubin λ/μ, normal moves only, 20
//! passes) before the solver takes it; relaxing again afterwards brings the
//! folds back within ten sweeps, so it is done once, at the end.
//! [`CapMeasure::seam_turn_max`], [`CapMeasure::roughness_seam`] and
//! [`CapMeasure::roughness_off_seam`] measure it.
//!
//! Then both settle on the head ([`ClothSim`]: twill, gravity down, the band
//! pinned to its ring, no shape matching but the structured front's, which
//! holds its blocked shape): the crown stays up only by its pattern
//! lengths, the cloth's bending and the head. The settled shape is
//! [`Cap::positions`], meant to be the rest shape (shape matching and
//! bending) of the simulation that wears it ([`Cap::cloth_options`]; there
//! shape matching only damps ripples about a shape the cap reached
//! itself). The solver takes its rest lengths from that shape too, and the
//! smoothing leaves the crown shorter than its pattern: soft caps about
//! 10 % (95th percentile of the edges, [`CapMeasure::p95_compression`]),
//! structured about 14 %. Over
//! [`COMPRESSION_WARNING`] it is in [`Cap::warnings`]; a rest shape apart
//! from the start shape (pattern lengths, flat bend angles) removes it.
//!
//! Measured (3,000 vertices, 58 cm head): structured, crown 0.113 m, front
//! stand-off 26 mm at 74 mm above the band, 68 % of the back panels on the
//! head; soft, 0.091 m, 5 mm, all of the crown on the head. Seams: largest
//! turn 30° structured (one kink on the centre back seam, where the panels
//! put back on the head meet the blocked front's) and 22° soft; roughness
//! 0.31 / 0.17 mm on / off the seams structured, 0.14 / 0.12 soft (before
//! the smoothing: 50° and 70°, 0.63 / 0.20 and 0.93 / 0.65).
//!
//! **Off the head** (`Cap::off_head`): set on a table with no head and no
//! pins and settled under gravity with the wearing options. Measured (3,000
//! vertices, 240 frames): a structured cap keeps its crown within 1.3 %
//! and its front within 1.1 mm, ripple at most 0.3 mm; a soft one loses
//! only about 1.8 % (ripple at most 0.3 mm). A real soft cap settles more:
//! its fabric's bending rest is flat, so its crown dents under its own
//! weight. Here the cloth's bending rest is the shape on the head (the
//! solver takes rest and start from one mesh), and twill barely stretches,
//! so the dome holds itself whatever the shape matching: with the stretch
//! converged (32 sweeps), no shape matching at all loses 1.1 % (1,500
//! vertices) and 2.4 % (3,000); losses seen at fewer sweeps (20 % and more)
//! were the cloth stretching and grew with the resolution. Settling like
//! fabric needs a rest shape apart from the start (flat bend angles inside
//! the panels).
//!
//! Units are metres; Y is up, the front faces +Z, the band is the circle of
//! radius `R` about the Y axis at y = 0. Deterministic: the same input
//! gives the same bits on every platform (f64 drafting, `libm`
//! trigonometry, the solver's fixed order).

use super::cap_band::Band;
pub use super::cap_band::BandShape;
use super::tshirt::{relax, render_data, transfer_sewn, GarmentRender, Level};
use super::{check_pattern, edge_length, mesh2d, sample, Finish, GarmentError, Panel, PanelEdge, Seam, Seg, Sewn};
use crate::math::Point3;
use crate::mesh::Mesh;
use crate::ops::cloth::presets::{TWILL, TWILL_STRUCTURED};
use crate::ops::cloth::shape_metrics::{curvature_sign_changes, smooth_residual, VertexLine, RIPPLE_CURVATURE, RIPPLE_SMOOTHING};
use crate::ops::cloth::{ClothCollider, ClothOptions, ClothRest, ClothSim, RestPanels};
use std::cmp::Ordering;
use std::collections::BinaryHeap;
use std::f64::consts::PI;

/// Panel layouts of [`cap_pattern`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum CapPanels {
    /// Six 60° panels, a seam at the front centre.
    Six,
    /// One 120° front panel and four 60° panels.
    Five,
}

/// Cap sizes (metres) and mesh resolution. The defaults: a structured
/// six-panel cap for a 58 cm head.
#[derive(Clone, Debug, PartialEq)]
#[non_exhaustive]
pub struct CapParams {
    /// Head circumference: the band's length on the seam line (default 0.58).
    pub circumference: f32,
    /// Crown height: from the band straight up to the crown point (default
    /// 0.115, a structured cap's; [`CapParams::soft`] 0.095).
    pub crown_height: f32,
    /// Panel layout (default six).
    pub panels: CapPanels,
    /// Seam allowance outside the seam line, for the cutting lines (default 0.01).
    pub seam_allowance: f32,
    /// Stiffened front panels (`twill_structured`'s bending and stretch) when shaping (default true).
    pub structured: bool,
    /// About this many vertices (default 3000; 500..=50000).
    pub target_vertices: u32,
}

impl Default for CapParams {
    fn default() -> Self {
        CapParams {
            circumference: 0.58,
            crown_height: 0.115,
            panels: CapPanels::Six,
            seam_allowance: 0.01,
            structured: true,
            target_vertices: 3000,
        }
    }
}

/// Crown height of a soft cap's draft (m): unstructured caps are cut
/// lower, to lie on the head (the head form's top is 0.95 of the band's
/// radius, 8.8 cm for a 58 cm head). Drafted 0.115 m high, a soft cap has
/// about 2.7 cm more cloth than the head under it and puckers (see the
/// module docs).
pub const SOFT_CROWN_HEIGHT: f32 = 0.095;

impl CapParams {
    /// A soft (unstructured) six-panel cap for a 58 cm head: crown height
    /// [`SOFT_CROWN_HEIGHT`].
    pub fn soft() -> CapParams {
        CapParams { crown_height: SOFT_CROWN_HEIGHT, structured: false, ..CapParams::default() }
    }
}

/// Most vertices a cap may ask for.
pub const MAX_CAP_VERTICES: u32 = 50_000;

fn check_vertices(n: u32) -> Result<(), GarmentError> {
    if (500..=MAX_CAP_VERTICES).contains(&n) {
        Ok(())
    } else {
        Err(GarmentError::BadOption(
            "target_vertices",
            format!("must be in 500..={MAX_CAP_VERTICES}, got {n}"),
        ))
    }
}

impl CapParams {
    /// Checks the sizes.
    pub fn validate(&self) -> Result<(), GarmentError> {
        let r = |k: &'static str, v: f32, lo: f32, hi: f32| {
            if v.is_finite() && (lo..=hi).contains(&v) {
                Ok(())
            } else {
                Err(GarmentError::BadOption(k, format!("must be in {lo}..={hi} m, got {v}")))
            }
        };
        r("circumference", self.circumference, 0.3, 1.0)?;
        r("crown_height", self.crown_height, 0.03, 0.3)?;
        r("seam_allowance", self.seam_allowance, 0.0, 0.03)?;
        let rad = self.circumference / (2.0 * std::f32::consts::PI);
        if self.crown_height < 0.3 * rad || self.crown_height > 2.5 * rad {
            return Err(GarmentError::BadOption(
                "crown_height",
                format!(
                    "must be between 0.3 and 2.5 x the band's radius ({:.4}..={:.4} m for this circumference), got {}",
                    0.3 * rad,
                    2.5 * rad,
                    self.crown_height
                ),
            ));
        }
        check_vertices(self.target_vertices)
    }
}

/// A cap pattern: panels, seams, which panels are the stiffened front.
/// Any crown pattern works ([`cap_from_pattern`]): closed outlines, seams
/// between their edges, and the unsewn edges forming one loop (the band).
#[derive(Clone, Debug, PartialEq)]
#[non_exhaustive]
pub struct CapPattern {
    /// The panels (seam lines), counter-clockwise seen from outside.
    pub panels: Vec<Panel>,
    /// The seams.
    pub seams: Vec<Seam>,
    /// Per panel: a front panel (stiffened when structured; the front
    /// centre is the middle of the front panels' band).
    pub front: Vec<bool>,
    /// Seam allowance for [`CapPattern::cut_lines`] (m).
    pub seam_allowance: f64,
    /// The band's edges, (panel, edge) (empty, the default: every unsewn
    /// edge). Named, they must form one loop or one chain; the other
    /// unsewn edges are free (not pinned, not on the band, not held by the
    /// shaping): an opening, such as a cap's arched back. A chain's ends
    /// must be joined by free edges (the opening), and the band ring the
    /// cap is shaped on is the chain plus the opening's width (the free
    /// edges' extent along x: panels are drawn with the band along x).
    pub band: Vec<(usize, usize)>,
}

/// The crown's profile: a quarter ellipse, radius `r` and height `h`,
/// tabulated from the band (φ = 0) to the crown point (φ = π/2) with arc
/// lengths.
struct Profile {
    phi: Vec<f64>,
    rho: Vec<f64>,
    y: Vec<f64>,
    s: Vec<f64>,
}

const PROFILE_STEPS: usize = 1024;

impl Profile {
    fn new(r: f64, h: f64) -> Profile {
        Profile::arc(r, h, 0.0, 0.0)
    }
    /// The ellipse of radius `a` and half-height `b` centred `yc` on the
    /// axis, from the angle `t0` (above its equator) to its top.
    fn arc(a: f64, b: f64, yc: f64, t0: f64) -> Profile {
        let n = PROFILE_STEPS;
        let (mut phi, mut rho, mut y, mut s) = (Vec::with_capacity(n + 1), Vec::with_capacity(n + 1), Vec::with_capacity(n + 1), Vec::with_capacity(n + 1));
        for k in 0..=n {
            let f = t0 + (PI / 2.0 - t0) * k as f64 / n as f64;
            phi.push(f);
            // Exact at the top: the crown point at (0, yc + b).
            let (c, sn) = if k == n { (0.0, 1.0) } else { (libm::cos(f), libm::sin(f)) };
            rho.push(a * c);
            y.push(yc + b * sn);
            let d = if k == 0 { 0.0 } else { ((rho[k] - rho[k - 1]).powi(2) + (y[k] - y[k - 1]).powi(2)).sqrt() };
            s.push(if k == 0 { 0.0 } else { s[k - 1] + d });
        }
        Profile { phi, rho, y, s }
    }
    fn length(&self) -> f64 {
        self.s[PROFILE_STEPS]
    }
    /// Surface area of the crown (the profile turned about the axis).
    fn area(&self) -> f64 {
        (1..=PROFILE_STEPS)
            .map(|k| PI * (self.rho[k] + self.rho[k - 1]) * (self.s[k] - self.s[k - 1]))
            .sum()
    }
    /// (ρ, y) at arc length `d` from the band (clamped to the crown point).
    fn at(&self, d: f64) -> (f64, f64) {
        let d = d.clamp(0.0, self.length());
        let k = match self.s.binary_search_by(|v| v.total_cmp(&d)) {
            Ok(k) => return (self.rho[k], self.y[k]),
            Err(k) => k.clamp(1, PROFILE_STEPS),
        };
        let t = (d - self.s[k - 1]) / (self.s[k] - self.s[k - 1]);
        (self.rho[k - 1] + (self.rho[k] - self.rho[k - 1]) * t, self.y[k - 1] + (self.y[k] - self.y[k - 1]) * t)
    }
}

fn mirror(s: Seg) -> Seg {
    let m = |p: [f64; 2]| [-p[0], p[1]];
    match s {
        Seg::Line(a, b) => Seg::Line(m(b), m(a)),
        Seg::Cubic(a, b, c, d) => Seg::Cubic(m(d), m(c), m(b), m(a)),
    }
}

/// Cubic pieces per panel side.
const SIDE_PIECES: usize = 8;

/// Between the sinusoidal gore (0: centre line true length, sides about 5 %
/// long) and the gore whose sides are true length (1: centre short); see
/// the module docs.
const SIDE_BLEND: f64 = 0.5;

// Fraction of the profile sewn as a dart, measured down from the tip.
// At 3,000 vertices, in a 10–30% sweep, the structured rise stayed within
// 3%; the front turns (below 20° on both default crowns) were measured at
// 25% only.
const FRONT_DART_FROM_TOP: f64 = 0.25;

/// Draft a straight-band gore, or use its side curves to construct
/// the double-width front with a curved hem and a dart.
fn gore(name: &str, prof: &Profile, r: f64, h: f64, alpha: f64, dart: bool) -> Panel {
    let beta = SIDE_BLEND;
    // Half-width w = ρ·α/2 at profile step k; the height in the pattern
    // rises by (1 - β)·ds + β·sqrt(ds² - dw²) per arc length ds.
    let mut yy = vec![0.0f64; PROFILE_STEPS + 1];
    for k in 1..=PROFILE_STEPS {
        let ds = prof.s[k] - prof.s[k - 1];
        let dw = (prof.rho[k] - prof.rho[k - 1]) * alpha / 2.0;
        yy[k] = yy[k - 1] + (1.0 - beta) * ds + beta * (ds * ds - dw * dw).max(0.0).sqrt();
    }
    let pt = |k: usize| [prof.rho[k] * alpha / 2.0, yy[k]];
    // Derivatives in φ: ρ = r·cos φ, |d(ρ, y)/dφ| = sqrt(r² sin² φ + h² cos² φ).
    let tangent = |k: usize| {
        let (c, sn) = if k == PROFILE_STEPS { (0.0, 1.0) } else { (libm::cos(prof.phi[k]), libm::sin(prof.phi[k])) };
        let (dw, sp) = (-r * sn * alpha / 2.0, (r * r * sn * sn + h * h * c * c).sqrt());
        [dw, (1.0 - beta) * sp + beta * (sp * sp - dw * dw).max(0.0).sqrt()]
    };
    let side = |start: usize, end: usize, pieces: usize| {
        let step = |j| start + (end - start) * j / pieces;
        let mut right = Vec::with_capacity(pieces);
        for j in 0..pieces {
            let (k0, k1) = (step(j), step(j + 1));
            let d = (prof.phi[k1] - prof.phi[k0]) / 3.0;
            let (p0, p3, t0, t3) = (pt(k0), pt(k1), tangent(k0), tangent(k1));
            right.push(Seg::Cubic(
                p0,
                [p0[0] + d * t0[0], p0[1] + d * t0[1]],
                [p3[0] - d * t3[0], p3[1] - d * t3[1]],
                if k1 == PROFILE_STEPS { [0.0, p3[1]] } else { p3 },
            ));
        }
        right
    };
    let right = side(0, PROFILE_STEPS, SIDE_PIECES);
    if dart {
        let split = prof.s.partition_point(|&s| s < (1.0 - FRONT_DART_FROM_TOP) * prof.length());
        let low = side(0, split, SIDE_PIECES / 2);
        let high = side(split, PROFILE_STEPS, SIDE_PIECES / 2);
        return five_panel_front(&right, &high, edge_length(&low));
    }
    let left: Vec<Seg> = right.iter().rev().map(|&s| mirror(s)).collect();
    let w0 = r * alpha / 2.0;
    Panel {
        name: name.into(),
        edges: vec![
            PanelEdge { name: "band".into(), segs: vec![Seg::Line([-w0, 0.0], [w0, 0.0])], finish: Finish::Hem },
            PanelEdge { name: "right".into(), segs: right, finish: Finish::Seam },
            PanelEdge { name: "left".into(), segs: left, finish: Finish::Seam },
        ],
    }
}

/// A segment moved by `f` (an affine map: a Bézier's control points map
/// with it).
fn map_seg(s: Seg, f: impl Fn([f64; 2]) -> [f64; 2]) -> Seg {
    match s {
        Seg::Line(a, b) => Seg::Line(f(a), f(b)),
        Seg::Cubic(a, b, c, d) => Seg::Cubic(f(a), f(b), f(c), f(d)),
    }
}

/// Keep the upper centre curves and straighten the lower centre seam
/// into an uncut fold of equal length. This preserves the band-to-tip
/// path (up to curve fitting error) and both six-panel tip angles.
fn five_panel_front(right: &[Seg], high: &[Seg], lc: f64) -> Panel {
    let w0 = right[0].start()[0];
    let apex = high[0].start();
    // Rotate about the dart apex, which stays lc above centre front.
    // The hem to the outer corner Q is a parabola (Q.x t, Q.y t²),
    // horizontal at the centre so its reflection continues smoothly.
    let a = [-apex[0], apex[1]];
    let rotate = |g: f64| {
        let (c, sn) = (libm::cos(g), libm::sin(g));
        move |p: [f64; 2]| {
            let (dx, dy) = (p[0] - a[0], p[1] - a[1]);
            [c * dx - sn * dy, sn * dx + c * dy + lc]
        }
    };
    let hem = |g| {
        let q = rotate(g)([w0, 0.0]);
        Seg::Cubic([0.0, 0.0], [q[0] / 3.0, 0.0], [2.0 * q[0] / 3.0, q[1] / 3.0], q)
    };
    // Solve for a sixth of the band using the same arc lengths as sewing.
    // Start at the straight chord solution and refine by the secant method.
    let v = [w0 - a[0], -a[1]];
    let vl = (v[0] * v[0] + v[1] * v[1]).sqrt();
    let k = (4.0 * w0 * w0 - vl * vl - lc * lc) / (2.0 * lc);
    let mut prev = libm::asin((k / vl).clamp(-1.0, 1.0)) - libm::atan2(v[1], v[0]);
    let error = |g| edge_length(&[hem(g)]) - 2.0 * w0;
    let mut last = error(prev);
    let mut g = prev - last / lc;
    for _ in 0..8 {
        let e = error(g);
        // Converged, or a flat secant (no further step to take).
        if e.abs() < 1e-15 || e == last {
            break;
        }
        (prev, last, g) = (g, e, g - e * (g - prev) / (e - last));
    }
    debug_assert!(error(g).abs() < 1e-9, "front hem length off by {} m", error(g));
    let t = rotate(g);
    let band = hem(g);
    let right_t: Vec<Seg> = right.iter().map(|&s| map_seg(s, t)).collect();
    // The right half's notch edge: the centre side above the apex, from
    // the tip down (the mirror of the right side's upper part, reversed).
    let notch_r: Vec<Seg> = high.iter().rev().map(|&s| map_seg(mirror(s), t)).collect();
    let notch_l: Vec<Seg> = notch_r.iter().rev().map(|&s| mirror(s)).collect();
    let left: Vec<Seg> = right_t.iter().rev().map(|&s| mirror(s)).collect();
    Panel {
        name: "front".into(),
        edges: vec![
            // Separate hems force a sample at the centre even when the
            // combined edge would have an odd subdivision count.
            PanelEdge { name: "band_r".into(), segs: vec![band], finish: Finish::Hem },
            PanelEdge { name: "right".into(), segs: right_t, finish: Finish::Seam },
            PanelEdge { name: "notch_r".into(), segs: notch_r, finish: Finish::Seam },
            PanelEdge { name: "notch_l".into(), segs: notch_l, finish: Finish::Seam },
            PanelEdge { name: "left".into(), segs: left, finish: Finish::Seam },
            PanelEdge { name: "band_l".into(), segs: vec![mirror(band)], finish: Finish::Hem },
        ],
    }
}

/// The cap pattern of `p`: six panels `front_l` (centred 30° towards -X),
/// `front_r`, `side_r` (+X), `back_r`, `back_l`, `side_l`; or five, `front`,
/// `side_r`, `back_r`, `back_l`, `side_l`. Each ordinary gore has edges `band`, `right`,
/// `left` (right as seen from outside); panel `i`'s right side is sewn to
/// panel `i + 1`'s left. The five-panel `front` is one piece with a notch
/// at its top centre: edges `band_r`, `right`, `notch_r`, `notch_l`, `left`, `band_l`,
/// its notch edges sewn to each other (the last seam). See the module docs.
pub fn cap_pattern(p: &CapParams) -> Result<CapPattern, GarmentError> {
    p.validate()?;
    let r = p.circumference as f64 / (2.0 * PI);
    let h = p.crown_height as f64;
    let prof = Profile::new(r, h);
    let third = PI / 3.0;
    let names: &[&str] = match p.panels {
        CapPanels::Six => &["front_l", "front_r", "side_r", "back_r", "back_l", "side_l"],
        CapPanels::Five => &["front", "side_r", "back_r", "back_l", "side_l"],
    };
    let panels: Vec<Panel> = names.iter().enumerate()
        .map(|(i, &n)| gore(n, &prof, r, h, third, i == 0 && p.panels == CapPanels::Five))
        .collect();
    let k = panels.len();
    let mut seams: Vec<Seam> = (0..k).map(|i| Seam { a: (i, 1), b: ((i + 1) % k, 2) }).collect();
    let front = match p.panels {
        CapPanels::Six => vec![true, true, false, false, false, false],
        CapPanels::Five => {
            seams[k - 1].b = (0, 4);
            // The notch, sewn closed: its right edge to its left.
            seams.push(Seam { a: (0, 2), b: (0, 3) });
            vec![true, false, false, false, false]
        }
    };
    Ok(CapPattern { panels, seams, front, seam_allowance: p.seam_allowance as f64, band: Vec::new() })
}

/// Seams whose two edges differ in length by more than this share of the
/// longer one are reported ([`CapPattern::check_seams`]): sewing still
/// matches them point for point (ease), but a pattern meant to match
/// should know.
pub const SEAM_MISMATCH_TOLERANCE: f64 = 0.01;

impl CapPattern {
    /// A pattern from its parts (checked by [`cap_from_pattern`]).
    pub fn new(panels: Vec<Panel>, seams: Vec<Seam>, front: Vec<bool>, seam_allowance: f64) -> CapPattern {
        CapPattern { panels, seams, front, seam_allowance, band: Vec::new() }
    }

    /// With the band on these (panel, edge) only; the other unsewn edges
    /// are free ([`CapPattern::band`]).
    pub fn with_band(mut self, band: Vec<(usize, usize)>) -> CapPattern {
        self.band = band;
        self
    }

    /// Each seam whose edges' lengths differ by more than
    /// [`SEAM_MISMATCH_TOLERANCE`] of the longer: `panel.edge+panel.edge:
    /// a vs b m (x % apart)`. A malformed pattern (a seam naming a missing
    /// edge, an empty edge) is refused.
    pub fn seam_mismatches(&self) -> Result<Vec<String>, GarmentError> {
        check_pattern(&self.panels, &self.seams)?;
        Ok(self
            .seams
            .iter()
            .filter_map(|s| {
                let (pa, ea) = s.a;
                let (pb, eb) = s.b;
                let (la, lb) = (edge_length(&self.panels[pa].edges[ea].segs), edge_length(&self.panels[pb].edges[eb].segs));
                let d = (la - lb).abs() / la.max(lb).max(1e-12);
                (d > SEAM_MISMATCH_TOLERANCE).then(|| {
                    format!(
                        "seam {}.{}+{}.{}: {:.4} vs {:.4} m ({:.1} % apart), sewn with the difference eased in",
                        self.panels[pa].name, self.panels[pa].edges[ea].name, self.panels[pb].name, self.panels[pb].edges[eb].name, la, lb, d * 100.0
                    )
                })
            })
            .collect())
    }
    /// [`CapPattern::seam_mismatches`] as warnings, or with `strict` a
    /// refusal naming them (`BadOption("strict_seams", ..)`).
    pub fn check_seams(&self, strict: bool) -> Result<Vec<String>, GarmentError> {
        let m = self.seam_mismatches()?;
        if strict && !m.is_empty() {
            return Err(GarmentError::BadOption("strict_seams", m.join("; ")));
        }
        Ok(m)
    }
    /// Per panel, its cutting line: the seam line offset outward by the seam
    /// allowance (corners mitred; a corner sharper than about 50° is
    /// bevelled at twice the allowance), a closed polyline (metres).
    /// Cut the five-panel dart closed: leave fabric between its tips
    /// for the fold instead of offsetting into the narrow notch.
    pub fn cut_lines(&self) -> Vec<Vec<[f64; 2]>> {
        let a = self.seam_allowance;
        self.panels
            .iter()
            .enumerate()
            .map(|(pi, p)| {
                // Bridge the front dart before offsetting. This also works
                // when the allowance is wider than the entire opening.
                let mut edges: Vec<&[Seg]> = p.edges.iter().map(|e| e.segs.as_slice()).collect();
                let bridge;
                if edges.len() == 6 && p.edges[2].name == "notch_r" && p.edges[3].name == "notch_l"
                    && self.seams.contains(&Seam { a: (pi, 2), b: (pi, 3) })
                {
                    bridge = [Seg::Line(edges[2][0].start(), edges[4][0].start())];
                    edges[2] = &bridge;
                    edges.remove(3);
                }
                // Each edge sampled about every 2 mm, offset along its
                // outward normal (right of the direction of travel, as the
                // outline runs counter-clockwise).
                let offs: Vec<Vec<[f64; 2]>> = edges
                    .iter()
                    .map(|e| {
                        let n = ((edge_length(e) / 0.002).ceil() as usize).max(1);
                        let s = sample(e, n);
                        (0..s.len())
                            .map(|i| {
                                let (i0, i1) = (i.saturating_sub(1), (i + 1).min(s.len() - 1));
                                let (dx, dy) = (s[i1][0] - s[i0][0], s[i1][1] - s[i0][1]);
                                let l = (dx * dx + dy * dy).sqrt().max(1e-15);
                                [s[i][0] + a * dy / l, s[i][1] - a * dx / l]
                            })
                            .collect()
                    })
                    .collect();
                let mut out = Vec::new();
                for (i, e) in offs.iter().enumerate() {
                    out.extend_from_slice(&e[..e.len() - 1]);
                    if a == 0.0 {
                        continue;
                    }
                    // The corner at this edge's end: where the last piece
                    // of this offset edge meets the first of the next.
                    let f = &offs[(i + 1) % offs.len()];
                    let (p0, p1, q0, q1) = (e[e.len() - 2], e[e.len() - 1], f[0], f[1]);
                    let (d1, d2) = ([p1[0] - p0[0], p1[1] - p0[1]], [q1[0] - q0[0], q1[1] - q0[1]]);
                    let den = d1[0] * d2[1] - d1[1] * d2[0];
                    let corner = edges[i].last().map(|s| match *s {
                        Seg::Line(_, b) | Seg::Cubic(_, _, _, b) => b,
                    });
                    let mut joined = false;
                    if den.abs() > 1e-12 {
                        let t = ((q0[0] - p0[0]) * d2[1] - (q0[1] - p0[1]) * d2[0]) / den;
                        let x = [p0[0] + d1[0] * t, p0[1] + d1[1] * t];
                        if let Some(c) = corner {
                            if ((x[0] - c[0]).powi(2) + (x[1] - c[1]).powi(2)).sqrt() <= 2.0 * a.max(1e-12) {
                                out.push(x);
                                joined = true;
                            }
                        }
                    }
                    // The next edge already supplies q0, including at wraparound.
                    if !joined && p1 != q0 {
                        out.push(p1);
                    }
                }
                out
            })
            .collect()
    }
}

/// A seam's lengths: flat (both edges) and sewn (on the shaped cap).
#[derive(Clone, Debug, PartialEq)]
#[non_exhaustive]
pub struct SeamMeasure {
    /// `panel.edge+panel.edge`.
    pub name: String,
    /// Edge a's length in the pattern (m).
    pub flat_a: f32,
    /// Edge b's length in the pattern (m).
    pub flat_b: f32,
    /// The seam's length on the shaped cap (m).
    pub sewn: f32,
}

/// The shaped cap measured against its pattern and the head (metres).
#[derive(Clone, Debug, PartialEq, Default)]
#[non_exhaustive]
pub struct CapMeasure {
    /// The band's length in the pattern (the head circumference).
    pub pattern_circumference: f32,
    /// The band's length on the shaped cap.
    pub circumference: f32,
    /// The block's height: the half spheroid whose area is the panels'.
    pub block_height: f32,
    /// Band (y = 0) to the cap's highest point.
    pub crown_height: f32,
    /// Per seam.
    pub seams: Vec<SeamMeasure>,
    /// Largest |length / pattern length - 1| over the mesh edges.
    pub max_strain: f32,
    /// 95th percentile of the same.
    pub p95_strain: f32,
    /// Ripple against the smooth crown (the block's surface, offset by the
    /// cloth): RMS of the smooth residual (m; `shape_metrics::smooth_residual`).
    pub ripple_rms: f32,
    /// Largest smooth residual (m).
    pub ripple_max: f32,
    /// Curvature sign changes along the seams against the smooth crown
    /// (`shape_metrics::curvature_sign_changes`).
    pub ripple_sign_changes: usize,
    /// Frames the solver ran to settle the cap (on the block, then on the
    /// head).
    pub settle_frames: u32,
    /// The head form's top above the band ([`CapHead`]).
    pub head_top: f32,
    /// The front's stand-off: `[height above the band, gap]` along the
    /// front centre line, the gap measured level from the head form's
    /// surface to the cloth's middle (so at least the 3 mm the cloth keeps
    /// off the head), at heights 0.2, 0.4, 0.6 and 0.8 of the band's radius
    /// that are below the head's top.
    pub stand_off: Vec<[f32; 2]>,
    /// Mean distance from the head form to the crown's vertices off the
    /// band (m).
    pub head_gap_mean: f32,
    /// Largest such distance (m).
    pub head_gap_max: f32,
    /// Share of those vertices within 6 mm of the head (resting on it).
    pub head_contact: f32,
    /// [`CapMeasure::head_contact`] over the panels that are not front
    /// ones (on a structured cap, the ones the head shapes).
    pub back_head_contact: f32,
    /// Their mean distance from the head (m).
    pub back_head_gap_mean: f32,
    /// The largest turn between consecutive segments along a seam line,
    /// its ends left out (degrees): a seam that zig-zags turns far more
    /// than the crown's curve.
    pub seam_turn_max: f32,
    /// 95th percentile of the edges' compression against their pattern
    /// lengths (`1 - length / pattern length`, 0 where stretched): cloth
    /// the shape holds shorter than it was cut. See
    /// [`COMPRESSION_WARNING`].
    pub p95_compression: f32,
    /// Mean |umbrella Laplacian along the normal| over the seam lines'
    /// vertices (m): how far a vertex sits off its neighbours' mean across
    /// the surface.
    pub roughness_seam: f32,
    /// The same over the other vertices off the band (m).
    pub roughness_off_seam: f32,
}

/// A cap sewn, shaped on the head form (its front blocked first when
/// structured) and measured.
#[derive(Clone, Debug, PartialEq)]
#[non_exhaustive]
pub struct Cap {
    /// The shaped cap: welded vertices, Y up, front +Z, band on the circle
    /// of radius `band_radius` at y = 0.
    pub positions: Vec<Point3>,
    /// Triangles, counter-clockwise seen from outside.
    pub triangles: Vec<[u32; 3]>,
    /// The band loop, in order of increasing azimuth (towards +X from the
    /// front), starting at the first band edge's start: panel 0's band, or
    /// with a named band ([`CapPattern::band`]) at `band[0]`'s start; with
    /// an opening the chain, from its start (the band edge no other leads
    /// into) to its end.
    pub band: Vec<u32>,
    /// Per vertex: on a front panel.
    pub front_vertex: Vec<bool>,
    /// Shaped (and to be simulated) with stiffened front panels.
    pub structured: bool,
    /// The band's radius (m): of a round band as long as the pattern's.
    pub band_radius: f32,
    /// The band's shape it was shaped on ([`cap_from_pattern_on`]).
    pub band_shape: BandShape,
    /// The scale the band's shape was given to fit the pattern's band
    /// length (1 when round).
    pub band_scale: f32,
    /// The hat block its front was blocked on (structured): positions and
    /// triangles (closed).
    pub block: Option<(Vec<Point3>, Vec<[u32; 3]>)>,
    /// The head form it was settled on.
    pub head: CapHead,
    /// Per-panel render data (pattern coordinates; finished edge = band).
    pub(crate) render: GarmentRender,
    /// The sewn panels.
    pub sewn: Sewn,
    /// The pattern.
    pub pattern: CapPattern,
    /// Its measures.
    pub measure: CapMeasure,
    /// What to know about it: seams sewn with their edges more than 1 %
    /// apart in length ([`CapPattern::seam_mismatches`]), a crown held more
    /// than [`COMPRESSION_WARNING`] shorter than its pattern, a seam that
    /// turns more than [`SEAM_TURN_WARNING`] at a point, a structured cap
    /// with no front panel.
    pub warnings: Vec<String>,
}

/// The flat pattern as a cloth rest: the panels' lengths, flat inside each
/// panel and across the seams.
fn pattern_rest(sewn: &Sewn) -> ClothRest {
    ClothRest::from_panels(RestPanels::from_sewn(sewn))
}

/// Cloth thickness kept from the block (m).
const CLEAR: f64 = 0.003;
/// Relaxation sweeps before the solver.
const RELAX_ITERATIONS: usize = 600;
/// Relaxation sweeps on the head (the cloth starts compressed there).
const HEAD_RELAX_ITERATIONS: usize = 2000;
/// Heights of the front stand-off, over the band's radius.
const STAND_OFF_HEIGHTS: [f64; 4] = [0.2, 0.4, 0.6, 0.8];
/// Most frames the solver settles for.
const SETTLE_FRAMES: u32 = 48;

impl Cap {
    /// The cloth rest for wearing the cap: its flat pattern (the panels'
    /// lengths, flat inside each panel and across the seams), with shape
    /// matching keeping [`Cap::positions`]. Use it with
    /// [`ClothSim::with_rest`] and [`Cap::cloth_options`]; without it a
    /// wearing simulation rests at the shaped crown's lengths.
    pub fn cloth_rest(&self) -> ClothRest {
        pattern_rest(&self.sewn)
    }

    /// Cloth options for wearing the cap (Y-up gravity; the same setup as
    /// `web/cloth/cap.js`): the `twill` preset, 8 substeps, 2 stretch
    /// sweeps; structured: front panels bend x20, stretch x3, shape
    /// matching 1e5 on them and 3e4 on the rest; soft: shape matching 3e4
    /// everywhere. Simulate from [`Cap::positions`] (the shaped rest shape).
    /// Off the head (`Cap::off_head`) both keep their shape: see the
    /// module docs for why a soft cap does not settle further yet.
    pub fn cloth_options(&self) -> ClothOptions {
        let mut o = TWILL.options();
        o.substeps = 8;
        o.stretch_iterations = 2;
        let (bend, stretch) = (TWILL_STRUCTURED.bend / TWILL.bend, TWILL_STRUCTURED.stretch / TWILL.stretch);
        if self.structured {
            o.bend_scale = self.front_vertex.iter().map(|&f| if f { bend } else { 1.0 }).collect();
            o.stretch_scale = self.front_vertex.iter().map(|&f| if f { stretch } else { 1.0 }).collect();
            o.shape_stiffness = self.front_vertex.iter().map(|&f| if f { 1e5 } else { 3e4 }).collect();
        } else {
            o.shape_stiffness = vec![3e4; self.positions.len()];
        }
        o
    }
}

/// A cap set down off the head: on a table, settled under gravity (see
/// `Cap::off_head`); measured against its shape on the head.
#[derive(Clone, Debug, PartialEq)]
#[non_exhaustive]
#[doc(hidden)]
pub struct CapOffHead {
    /// Settled positions (the table's top at y = -thickness, under the
    /// band), turned about Y and moved in x and z so the band fits the band
    /// on the head (on the table nothing holds it from sliding or turning).
    pub positions: Vec<Point3>,
    /// Frames run.
    pub frames: u32,
    /// The cap's highest point above the table, less the cloth's thickness (m).
    pub crown_height: f32,
    /// Lost from the on-head crown height: `1 - crown_height / on head`.
    pub crown_loss: f32,
    /// The front's stand-off from the head form placed back at the band
    /// (its centre the band's centre): as [`CapMeasure::stand_off`].
    pub stand_off: Vec<[f32; 2]>,
    /// `[height, on the head less off it]` (m; positive: the front fell
    /// back towards where the head would be), at the heights the cap still
    /// reaches off the head.
    pub stand_off_loss: Vec<[f32; 2]>,
    /// Ripple against the shape on the head (its rest): RMS and largest
    /// smooth residual (m; `shape_metrics::smooth_residual`, which ignores
    /// rigid motion and smooth sags).
    pub ripple_rms: f32,
    /// Largest such residual (m).
    pub ripple_max: f32,
    /// Curvature sign changes along the seams against the shape on the head.
    pub ripple_sign_changes: usize,
    /// 95th percentile edge strain against the rest lengths (the solver's
    /// report): high means it sagged by stretching, not bending.
    pub p95_strain: f32,
}

/// Most frames `Cap::off_head` runs by default (4 s).
#[doc(hidden)]
pub const OFF_HEAD_FRAMES: u32 = 240;

impl Cap {
    /// Sets the cap down on a table, off the head: no head, no pins, no
    /// bill, the band's ring resting on the table's top (just below
    /// y = 0), and lets it settle under gravity with `opts` (normally
    /// [`Cap::cloth_options`]; its gravity is set to -Y here) for `frames`
    /// frames (all of them: a slow sag can look like rest). The cloth's rest shape is the
    /// shape on the head, so what it loses here is what gravity takes
    /// against its bending, stretch and shape matching.
    #[doc(hidden)]
    pub fn off_head(&self, opts: &ClothOptions, frames: u32) -> Result<CapOffHead, GarmentError> {
        let mut o = opts.clone();
        o.gravity = [0.0, -9.81, 0.0];
        let idx: Vec<u32> = self.triangles.iter().flatten().copied().collect();
        let mesh = Mesh::from_triangles(&self.positions, &idx).map_err(|e| GarmentError::Shape("cap", e.to_string()))?;
        let top = -o.thickness;
        let (h, t) = (0.5f32, top - 0.05);
        let tv: Vec<Point3> = vec![[-h, t, -h], [h, t, -h], [h, t, h], [-h, t, h], [-h, top, -h], [h, top, -h], [h, top, h], [-h, top, h]];
        let tt: Vec<[u32; 3]> = vec![
            [0, 1, 2], [0, 2, 3], [4, 6, 5], [4, 7, 6], [0, 4, 5], [0, 5, 1],
            [1, 5, 6], [1, 6, 2], [2, 6, 7], [2, 7, 3], [3, 7, 4], [3, 4, 0],
        ];
        let table = ClothCollider::from_triangles(tv, tt).ok_or_else(|| GarmentError::Shape("table", "no triangles".into()))?;
        let mut sim = ClothSim::new(&mesh, &[], &o).map_err(|e| GarmentError::Shape("cap", e.to_string()))?;
        let ran = sim.run(frames, false, &[&table]).map_err(|e| GarmentError::Shape("cap", e.to_string()))?;
        let p95_strain = sim.report(&[&table]).p95_strain;
        // Nothing holds it on the table, so it may slide and turn: put it
        // back (a turn about Y and a move in x, z) where its band best fits
        // the band on the head, the table's top + thickness as y = 0.
        let settled = sim.positions();
        let n = self.band.len().max(1) as f64;
        let centre = |ps: &[Point3]| {
            self.band.iter().fold((0.0, 0.0), |(x, z), &v| {
                let q = ps[v as usize];
                (x + q[0] as f64 / n, z + q[2] as f64 / n)
            })
        };
        let (cx, cz) = centre(settled);
        let (rx, rz) = centre(&self.positions);
        let (mut dot, mut crs) = (0.0, 0.0);
        for &v in &self.band {
            let (p, q) = (self.positions[v as usize], settled[v as usize]);
            let (px, pz) = (p[0] as f64 - rx, p[2] as f64 - rz);
            let (qx, qz) = (q[0] as f64 - cx, q[2] as f64 - cz);
            dot += px * qx + pz * qz;
            crs += pz * qx - px * qz;
        }
        // The turn taking the settled band onto the rest band.
        let ang = libm::atan2(crs, dot);
        let (sn, cs) = (libm::sin(ang), libm::cos(ang));
        let xs: Vec<[f64; 3]> = settled
            .iter()
            .map(|q| {
                let (x, z) = (q[0] as f64 - cx, q[2] as f64 - cz);
                [cs * x - sn * z, q[1] as f64, sn * x + cs * z]
            })
            .collect();
        let positions: Vec<Point3> = xs.iter().map(|q| [(q[0] + rx) as f32, q[1] as f32, (q[2] + rz) as f32]).collect();
        let crown_height = xs.iter().map(|q| q[1]).fold(f64::NEG_INFINITY, f64::max);
        let stand_off = front_stand_off(&xs, &self.triangles, &self.head);
        let stand_off_loss = self
            .measure
            .stand_off
            .iter()
            .filter_map(|on| stand_off.iter().find(|off| off[0] == on[0]).map(|off| [on[0], on[1] - off[1]]))
            .collect();
        let all: Vec<u32> = (0..positions.len() as u32).collect();
        let (ripple_rms, ripple_max) = smooth_residual(&mesh, &self.positions, &positions, &all, RIPPLE_SMOOTHING);
        let lines: Vec<VertexLine> = self
            .pattern
            .seams
            .iter()
            .map(|s| VertexLine {
                verts: self.sewn.edge_points[s.a.0][s.a.1].iter().map(|&l| self.sewn.panel_vertex[s.a.0][l as usize]).collect(),
                closed: false,
            })
            .collect();
        let (ripple_sign_changes, _) = curvature_sign_changes(&mesh, &self.positions, &positions, &lines, RIPPLE_CURVATURE);
        Ok(CapOffHead {
            positions,
            frames: ran,
            crown_height: crown_height as f32,
            crown_loss: (1.0 - crown_height / self.measure.crown_height as f64) as f32,
            stand_off,
            stand_off_loss,
            ripple_rms,
            ripple_max,
            ripple_sign_changes,
            p95_strain,
        })
    }
}

/// The cap of `p`: [`cap_pattern`] sewn and shaped by [`cap_from_pattern`].
pub fn cap(p: &CapParams) -> Result<Cap, GarmentError> {
    let pat = cap_pattern(p)?;
    cap_from_pattern(&pat, p.structured, p.target_vertices)
}

#[derive(PartialEq)]
struct Near(f64, u32);
impl Eq for Near {}
impl PartialOrd for Near {
    fn partial_cmp(&self, o: &Self) -> Option<Ordering> {
        Some(self.cmp(o))
    }
}
impl Ord for Near {
    // Smallest distance first, then the lowest vertex.
    fn cmp(&self, o: &Self) -> Ordering {
        o.0.total_cmp(&self.0).then(o.1.cmp(&self.1))
    }
}

/// The band: its (panel, edge) in order, its welded vertices (each once),
/// whether it is closed, and with an opening (a chain) the opening's width
/// and area in the pattern.
struct BandLoop {
    order: Vec<(usize, usize)>,
    verts: Vec<u32>,
    closed: bool,
    gap: f64,
    opening_area: f64,
}

/// (panel, edge) pairs.
type Edges = Vec<(usize, usize)>;

/// The pattern's band edges ([`CapPattern::band`], else every unsewn edge)
/// and the free ones, checked.
fn band_edges(pat: &CapPattern) -> Result<(Edges, Edges), GarmentError> {
    let seamed: std::collections::BTreeSet<(usize, usize)> = pat.seams.iter().flat_map(|s| [s.a, s.b]).collect();
    let sewn_edge = |e: (usize, usize)| seamed.contains(&e);
    let mut open = Vec::new();
    for (pi, p) in pat.panels.iter().enumerate() {
        for ei in 0..p.edges.len() {
            if !sewn_edge((pi, ei)) {
                open.push((pi, ei));
            }
        }
    }
    if pat.band.is_empty() {
        return Ok((open, Vec::new()));
    }
    let bad = |why: String| GarmentError::BadPattern(format!("the band's edges: {why}"));
    let edge_count: usize = pat.panels.iter().map(|p| p.edges.len()).sum();
    if pat.band.len() > edge_count {
        return Err(bad(format!("{} named for {edge_count} edges in the pattern", pat.band.len())));
    }
    let mut named = std::collections::BTreeSet::new();
    for &(pi, ei) in &pat.band {
        let Some(p) = pat.panels.get(pi) else {
            return Err(bad(format!("panel {pi} does not exist")));
        };
        let Some(e) = p.edges.get(ei) else {
            return Err(bad(format!("panel {} has no edge {ei}", p.name)));
        };
        if sewn_edge((pi, ei)) {
            return Err(bad(format!("edge {} of panel {} is sewn", e.name, p.name)));
        }
        if !named.insert((pi, ei)) {
            return Err(bad(format!("edge {} of panel {} is named twice", e.name, p.name)));
        }
    }
    let free = open.into_iter().filter(|e| !named.contains(e)).collect();
    Ok((pat.band.clone(), free))
}

fn band_loop(pat: &CapPattern, sewn: &Sewn) -> Result<BandLoop, GarmentError> {
    let (open, free) = band_edges(pat)?;
    let chain = |&(pi, ei): &(usize, usize)| -> Vec<u32> {
        sewn.edge_points[pi][ei].iter().map(|&l| sewn.panel_vertex[pi][l as usize]).collect()
    };
    let name = |(pi, ei): (usize, usize)| format!("edge {} of panel {}", pat.panels[pi].edges[ei].name, pat.panels[pi].name);
    let explicit = !pat.band.is_empty();
    let bad = |why: String| {
        GarmentError::BadPattern(if explicit {
            format!("a cap's band edges must form one loop or one chain: {why}")
        } else {
            format!("a cap's unsewn edges must form one loop (the band): {why}")
        })
    };
    if open.is_empty() {
        return Err(bad("every edge is sewn".into()));
    }
    // Each edge's welded vertices once, and the edges by their first
    // vertex (in edge order, so the walk below takes the first unused).
    let by_start = |chains: &[Vec<u32>]| {
        let mut m: std::collections::BTreeMap<u32, Vec<usize>> = std::collections::BTreeMap::new();
        for (k, c) in chains.iter().enumerate() {
            m.entry(c[0]).or_default().push(k);
        }
        m
    };
    let oc: Vec<Vec<u32>> = open.iter().map(chain).collect();
    let open_at = by_start(&oc);
    // A chain starts at the edge no other band edge leads into (named
    // bands only; the unsewn edges must close).
    let ends: std::collections::BTreeSet<u32> = oc.iter().map(|c| c[c.len() - 1]).collect();
    let starts: Vec<usize> = (0..open.len()).filter(|&k| !ends.contains(&oc[k][0])).collect();
    if starts.len() > 1 || (!explicit && !starts.is_empty()) {
        return Err(bad(format!("they form {} pieces ({} starts one)", starts.len().max(2), name(open[starts[0]]))));
    }
    let s0 = starts.first().copied().unwrap_or(0);
    let mut order = vec![open[s0]];
    let mut used = vec![false; open.len()];
    used[s0] = true;
    let first = oc[s0][0];
    let mut verts: Vec<u32> = Vec::new();
    let mut cur = s0;
    let closed = loop {
        let c = &oc[cur];
        verts.extend_from_slice(&c[..c.len() - 1]);
        let end = c[c.len() - 1];
        if end == first {
            break true;
        }
        match open_at.get(&end).and_then(|ks| ks.iter().copied().find(|&k| !used[k])) {
            Some(k) => {
                used[k] = true;
                order.push(open[k]);
                cur = k;
            }
            None if !starts.is_empty() => {
                verts.push(end);
                break false;
            }
            None => return Err(bad(format!("{} ends where no other unsewn edge starts", name(order[order.len() - 1])))),
        }
    };
    if let Some(k) = used.iter().position(|u| !u) {
        return Err(bad(format!("{} is on a second {}", name(open[k]), if closed { "loop" } else { "piece" })));
    }
    // A chain: the free edges from its end back to its start are the
    // opening; its width is their extent along x, its area theirs above
    // the lower of their ends.
    let (mut gap, mut opening_area) = (0.0, 0.0);
    if !closed {
        let fc: Vec<Vec<u32>> = free.iter().map(chain).collect();
        let free_at = by_start(&fc);
        let (mut at, target) = (*verts.last().unwrap(), verts[0]);
        let mut seen = vec![false; free.len()];
        while at != target {
            let Some(k) = free_at.get(&at).and_then(|ks| ks.iter().copied().find(|&k| !seen[k])) else {
                return Err(bad(format!(
                    "the band is a chain, and the free edges from its end ({}) do not lead back to its start: the opening must be closed by free edges",
                    name(order[order.len() - 1])
                )));
            };
            seen[k] = true;
            let (pi, ei) = free[k];
            let pts = sample(&pat.panels[pi].edges[ei].segs, 64);
            let (a, b) = (pts[0], pts[pts.len() - 1]);
            gap += (b[0] - a[0]).abs();
            let y0 = a[1].min(b[1]);
            opening_area += pts.windows(2).map(|w| 0.5 * (w[0][1] + w[1][1] - 2.0 * y0) * (w[1][0] - w[0][0])).sum::<f64>().abs();
            at = fc[k][fc[k].len() - 1];
        }
        if gap < 1e-3 {
            return Err(bad(format!("the opening between the band's ends is {gap} m wide along x (at least 1 mm)")));
        }
    }
    Ok(BandLoop { order, verts, closed, gap, opening_area })
}

/// Height of the built-in head form's top above the band, over the band's
/// radius: 0.95, 8.8 cm for a 58 cm head (the band sits about 2 cm over the
/// brows; anthropometric head height, ear to vertex, is about 13 cm, of
/// which some 4 cm are below the band).
const HEAD_TOP: f64 = 0.95;
/// Depth of the head form's widest ring below the band, over the band's
/// radius.
const HEAD_EQUATOR: f64 = 0.35;

/// The head form a cap is worn on: an ellipsoid of revolution whose ring at
/// the band (y = 0) is the band less the cloth's thickness and whose top is
/// `top` above it; Y up, the band about the Y axis. Built from the band's
/// length alone, so it fits any crown pattern.
#[derive(Clone, Debug, PartialEq)]
pub struct CapHead {
    /// Closed, outward-facing triangle mesh (from about 0.15 m below the
    /// band to its top).
    pub positions: Vec<Point3>,
    /// Its triangles.
    pub triangles: Vec<[u32; 3]>,
    /// The top's height above the band (m).
    pub top: f32,
    /// Its ellipse: radius, half-height, centre height; the band's radius.
    a: f64,
    band_radius: f64,
    b: f64,
    yc: f64,
    /// The band's shape it is mapped onto (round by default).
    band: Band,
}

impl CapHead {
    /// The head form for `band`: the round form of its length, mapped onto
    /// its shape.
    pub(crate) fn on(band: &Band) -> CapHead {
        let r = band.r;
        let r0 = r - CLEAR;
        let (top, d) = (HEAD_TOP * r, HEAD_EQUATOR * r);
        let b = top + d;
        let a = r0 / (1.0 - (d / b).powi(2)).sqrt();
        let (na, nr) = (96usize, 48usize);
        let mut v: Vec<Point3> = vec![[0.0, (-d - b) as f32, 0.0]];
        for k in 1..nr {
            let t = -PI / 2.0 + PI * k as f64 / nr as f64;
            let (rad, y) = (a * libm::cos(t), -d + b * libm::sin(t));
            for j in 0..na {
                let f = 2.0 * PI * j as f64 / na as f64;
                v.push([(rad * libm::sin(f)) as f32, y as f32, (rad * libm::cos(f)) as f32]);
            }
        }
        v.push([0.0, top as f32, 0.0]);
        let topi = (v.len() - 1) as u32;
        let id = |k: usize, j: usize| (1 + k * na + j % na) as u32;
        let mut t = Vec::new();
        for j in 0..na {
            t.push([0, id(0, j + 1), id(0, j)]);
            t.push([id(nr - 2, j), id(nr - 2, j + 1), topi]);
        }
        for k in 0..nr - 2 {
            for j in 0..na {
                t.push([id(k, j), id(k, j + 1), id(k + 1, j + 1)]);
                t.push([id(k, j), id(k + 1, j + 1), id(k + 1, j)]);
            }
        }
        if !band.round() {
            for q in &mut v {
                let m = band.map([q[0] as f64, q[1] as f64, q[2] as f64]);
                *q = [m[0] as f32, m[1] as f32, m[2] as f32];
            }
        }
        CapHead { positions: v, triangles: t, top: top as f32, a, band_radius: r, b, yc: -d, band: band.clone() }
    }
    /// The head's distance from its axis at height `y` straight in front
    /// (+Z; 0 above its top).
    pub fn radius_at(&self, y: f64) -> f64 {
        self.band.k(0.0) * self.a * (1.0 - ((y - self.yc) / self.b).powi(2)).max(0.0).sqrt()
    }
    /// The profile from the band to the top.
    fn profile(&self) -> Profile {
        Profile::arc(self.a, self.b, self.yc, libm::asin(-self.yc / self.b))
    }
    /// Distance from `q` to the head's surface (negative inside), in the
    /// meridian plane through `q` (on a band that is not round, measured
    /// on the round form and scaled back by the band's radius there along
    /// the direction to the surface: within the shape's radius change
    /// over the distance, a fraction of a millimetre near the head).
    pub fn distance(&self, q: [f64; 3]) -> f64 {
        if self.band.round() {
            return self.distance_round(q);
        }
        let u = self.band.unmap(q);
        let d = self.distance_round(u);
        let k = self.band.k(libm::atan2(q[0], q[2]));
        // The direction from the round form's centre: its horizontal part
        // scales by k.
        let (rho, y) = ((u[0] * u[0] + u[2] * u[2]).sqrt() / self.a, (u[1] - self.yc) / self.b);
        let l = (rho * rho + y * y).sqrt();
        let (h, v) = if l > 1e-12 { (rho / l, y / l) } else { (0.0, 1.0) };
        d * ((h * k).powi(2) + v * v).sqrt()
    }
    fn distance_round(&self, q: [f64; 3]) -> f64 {
        let (rho, y) = ((q[0] * q[0] + q[2] * q[2]).sqrt(), q[1] - self.yc);
        let p = |t: f64| (self.a * libm::cos(t), self.b * libm::sin(t));
        let d2 = |t: f64| {
            let (x, z) = p(t);
            (x - rho).powi(2) + (z - y).powi(2)
        };
        let mut best = (f64::INFINITY, 0.0);
        for k in 0..=64 {
            let t = -PI / 2.0 + PI * k as f64 / 64.0;
            let d = d2(t);
            if d < best.0 {
                best = (d, t);
            }
        }
        let (mut lo, mut hi) = (best.1 - PI / 64.0, best.1 + PI / 64.0);
        for _ in 0..40 {
            let (m1, m2) = (lo + (hi - lo) / 3.0, hi - (hi - lo) / 3.0);
            if d2(m1) < d2(m2) {
                hi = m2;
            } else {
                lo = m1;
            }
        }
        let d = d2(0.5 * (lo + hi)).sqrt();
        let inside = (rho / self.a).powi(2) + (y / self.b).powi(2) < 1.0;
        if inside {
            -d
        } else {
            d
        }
    }
}

/// The front's stand-off from `head` along the centre line (the plane
/// x = 0 cutting the cap in front, the largest z) at [`STAND_OFF_HEIGHTS`]
/// below the head's top: `[height, gap]`.
fn front_stand_off(xs: &[[f64; 3]], tris: &[[u32; 3]], head: &CapHead) -> Vec<[f32; 2]> {
    STAND_OFF_HEIGHTS
    .iter()
    .filter(|&&hh| hh * head.band_radius < head.top as f64)
    .filter_map(|&hh| {
        let y = hh * head.band_radius;
        let mut zmax = f64::NEG_INFINITY;
        for t in tris {
            for k in 0..3 {
                let (p, q) = (xs[t[k] as usize], xs[t[(k + 1) % 3] as usize]);
                // The edge's point on x = 0, then on y.
                if (p[0] > 0.0) == (q[0] > 0.0) || p[0] == q[0] {
                    continue;
                }
                let u = p[0] / (p[0] - q[0]);
                let c = [0.0, p[1] + (q[1] - p[1]) * u, p[2] + (q[2] - p[2]) * u];
                // Pair it with the triangle's other crossing.
                for k2 in 0..3 {
                    if k2 == k {
                        continue;
                    }
                    let (p2, q2) = (xs[t[k2] as usize], xs[t[(k2 + 1) % 3] as usize]);
                    if (p2[0] > 0.0) == (q2[0] > 0.0) || p2[0] == q2[0] {
                        continue;
                    }
                    let u2 = p2[0] / (p2[0] - q2[0]);
                    let c2 = [0.0, p2[1] + (q2[1] - p2[1]) * u2, p2[2] + (q2[2] - p2[2]) * u2];
                    if (c[1] - y) * (c2[1] - y) <= 0.0 && c[1] != c2[1] {
                        let w = (y - c[1]) / (c2[1] - c[1]);
                        let z = c[2] + (c2[2] - c[2]) * w;
                        if z > 0.0 {
                            zmax = zmax.max(z);
                        }
                    }
                }
            }
        }
        zmax.is_finite().then(|| [y as f32, (zmax - head.radius_at(y)) as f32])
    })
    .collect()
}

/// The hat block: the half spheroid `(r, h)` on a short cylinder (to 4 cm
/// below the band), closed, outward-facing.
fn block_mesh(r: f64, h: f64) -> (Vec<Point3>, Vec<[u32; 3]>) {
    let (na, nr) = (96usize, 32usize);
    let mut v: Vec<Point3> = Vec::new();
    let ring = |v: &mut Vec<Point3>, rad: f64, y: f64| {
        for j in 0..na {
            let a = 2.0 * PI * j as f64 / na as f64;
            v.push([(rad * libm::sin(a)) as f32, y as f32, (rad * libm::cos(a)) as f32]);
        }
    };
    ring(&mut v, r, -0.04);
    for k in 0..nr {
        let f = PI / 2.0 * k as f64 / nr as f64;
        ring(&mut v, r * libm::cos(f), h * libm::sin(f));
    }
    let (bottom, top) = (v.len() as u32, v.len() as u32 + 1);
    v.push([0.0, -0.04, 0.0]);
    v.push([0.0, h as f32, 0.0]);
    let mut t = Vec::new();
    let id = |k: usize, j: usize| (k * na + j % na) as u32;
    for k in 0..nr {
        for j in 0..na {
            t.push([id(k, j), id(k, j + 1), id(k + 1, j + 1)]);
            t.push([id(k, j), id(k + 1, j + 1), id(k + 1, j)]);
        }
    }
    for j in 0..na {
        t.push([id(nr, j), id(nr, j + 1), top]);
        t.push([id(0, j + 1), id(0, j), bottom]);
    }
    (v, t)
}

/// The panels' area (seam lines, m²).
fn pattern_area(pat: &CapPattern) -> f64 {
    pat.panels
        .iter()
        .map(|p| {
            let mut poly = Vec::new();
            for e in &p.edges {
                let k = ((edge_length(&e.segs) / 0.001).ceil() as usize).max(1);
                let s = sample(&e.segs, k);
                poly.extend_from_slice(&s[..s.len() - 1]);
            }
            mesh2d::signed_area(&poly).abs()
        })
        .sum()
}

/// Each vertex's neighbours over the triangles (sorted, no repeats).
fn neighbours(nv: usize, tris: &[[u32; 3]]) -> Vec<Vec<u32>> {
    let mut nb: Vec<Vec<u32>> = vec![Vec::new(); nv];
    for t in tris {
        for k in 0..3 {
            let (a, b) = (t[k], t[(k + 1) % 3]);
            nb[a as usize].push(b);
            nb[b as usize].push(a);
        }
    }
    for n in &mut nb {
        n.sort_unstable();
        n.dedup();
    }
    nb
}

/// Area-weighted vertex normals (unit; zero where undefined).
fn vertex_normals(x: &[[f64; 3]], tris: &[[u32; 3]]) -> Vec<[f64; 3]> {
    let mut n = vec![[0.0f64; 3]; x.len()];
    for t in tris {
        let (a, b, c) = (x[t[0] as usize], x[t[1] as usize], x[t[2] as usize]);
        let (u, v) = ([b[0] - a[0], b[1] - a[1], b[2] - a[2]], [c[0] - a[0], c[1] - a[1], c[2] - a[2]]);
        let f = [u[1] * v[2] - u[2] * v[1], u[2] * v[0] - u[0] * v[2], u[0] * v[1] - u[1] * v[0]];
        for &i in t {
            for k in 0..3 {
                n[i as usize][k] += f[k];
            }
        }
    }
    for q in &mut n {
        let l = (q[0] * q[0] + q[1] * q[1] + q[2] * q[2]).sqrt();
        if l > 1e-30 {
            *q = [q[0] / l, q[1] / l, q[2] / l];
        }
    }
    n
}

/// The umbrella (uniform Laplacian) at `v` along its normal: how far the
/// vertex sits off its neighbours' mean, across the surface (m).
fn normal_laplacian(x: &[[f64; 3]], nb: &[u32], v: usize, n: [f64; 3]) -> f64 {
    if nb.is_empty() {
        return 0.0;
    }
    let mut m = [0.0f64; 3];
    for &u in nb {
        for k in 0..3 {
            m[k] += x[u as usize][k];
        }
    }
    let w = 1.0 / nb.len() as f64;
    (0..3).map(|k| (m[k] * w - x[v][k]) * n[k]).sum()
}

/// Taubin λ/μ smoothing across the surface only (each step moves a free
/// vertex along its normal by its umbrella's normal part): takes out the
/// short folds the length-only relaxation leaves (it has no bending term,
/// so cloth with length to spare folds at the shortest wavelength, along
/// the seams most) without shrinking the crown.
fn smooth_normal(x: &mut [[f64; 3]], tris: &[[u32; 3]], nb: &[Vec<u32>], fixed: &[bool], passes: usize) {
    const LAMBDA: f64 = 0.5;
    const MU: f64 = -0.53;
    for _ in 0..passes {
        for f in [LAMBDA, MU] {
            let n = vertex_normals(x, tris);
            let d: Vec<f64> = (0..x.len())
                .map(|v| if fixed[v] { 0.0 } else { normal_laplacian(x, &nb[v], v, n[v]) })
                .collect();
            for v in 0..x.len() {
                for k in 0..3 {
                    x[v][k] += f * d[v] * n[v][k];
                }
            }
        }
    }
}

/// A cap whose 95th-percentile edge compression ([`CapMeasure::p95_compression`])
/// is over this is reported in [`Cap::warnings`]: smoothing the relaxed
/// shape takes out its folds but leaves soft crowns 10-14 % short of their
/// pattern (the solver keeps it, its rest being the shape it starts from).
pub const COMPRESSION_WARNING: f64 = 0.05;

/// A seam whose largest turn ([`CapMeasure::seam_turn_max`], per seam)
/// is over this (degrees) is reported in [`Cap::warnings`]: a smooth
/// crown's seams turn about 30° at most.
pub const SEAM_TURN_WARNING: f64 = 60.0;

/// Taubin passes on the relaxed shape, before the solver takes it as its
/// rest: the relaxation is length-only (no bending), so cloth with length
/// to spare folds at the shortest wavelength (a sawtooth along the seams,
/// 30-70° turns between 4.5 mm segments); these take the folds out. Done
/// once at the end: relaxing again after it brings the folds back within
/// ten sweeps (measured).
const SMOOTH_PASSES: usize = 20;

/// Surface roughness: mean |umbrella along the normal| over the seam
/// vertices and over the other free vertices (m).
fn roughness(x: &[[f64; 3]], tris: &[[u32; 3]], nb: &[Vec<u32>], on_seam: &[bool], free: &[bool]) -> (f64, f64) {
    let n = vertex_normals(x, tris);
    let (mut s, mut ns, mut o, mut no) = (0.0, 0usize, 0.0, 0usize);
    for v in 0..x.len() {
        if !free[v] {
            continue;
        }
        let l = normal_laplacian(x, &nb[v], v, n[v]).abs();
        if on_seam[v] {
            s += l;
            ns += 1;
        } else {
            o += l;
            no += 1;
        }
    }
    (s / ns.max(1) as f64, o / no.max(1) as f64)
}

/// The largest turn (degrees) between consecutive segments along the
/// seam lines, their ends left out.
fn seam_turn(x: &[[f64; 3]], chains: &[Vec<u32>]) -> f64 {
    let mut worst = 0.0f64;
    for c in chains {
        for w in c.windows(3) {
            let (a, b, d) = (x[w[0] as usize], x[w[1] as usize], x[w[2] as usize]);
            let (u, v) = ([b[0] - a[0], b[1] - a[1], b[2] - a[2]], [d[0] - b[0], d[1] - b[1], d[2] - b[2]]);
            let (lu, lv) = ((u[0] * u[0] + u[1] * u[1] + u[2] * u[2]).sqrt(), (v[0] * v[0] + v[1] * v[1] + v[2] * v[2]).sqrt());
            if lu < 1e-12 || lv < 1e-12 {
                continue;
            }
            let cs = ((u[0] * v[0] + u[1] * v[1] + u[2] * v[2]) / (lu * lv)).clamp(-1.0, 1.0);
            worst = worst.max(libm::acos(cs).to_degrees());
        }
    }
    worst
}

/// Sews `pat`, shapes it on its block and measures it; see the module docs.
/// `structured` stiffens the front panels; about `target_vertices`
/// vertices (500..=50000).
pub fn cap_from_pattern(pat: &CapPattern, structured: bool, target_vertices: u32) -> Result<Cap, GarmentError> {
    cap_from_pattern_on(pat, structured, target_vertices, &BandShape::Round)
}

/// As [`cap_from_pattern`], on a band of the given shape (an oval, or any
/// closed curve round the Y axis: [`BandShape`]), scaled to the pattern's
/// band length: the head form, the hat block and the placement follow it.
/// `BandShape::Round` is [`cap_from_pattern`], bit for bit.
pub fn cap_from_pattern_on(pat: &CapPattern, structured: bool, target_vertices: u32, band_shape: &BandShape) -> Result<Cap, GarmentError> {
    check_vertices(target_vertices)?;
    // Before any meshing: a bad shape is refused at once.
    band_shape.validate()?;
    // Two levels, as the T-shirt: the shaping (relaxations, smoothing, the
    // block and the head settles) is tuned at SHAPE_VERTICES and its sweep
    // counts do not scale with the mesh (a finer crown relaxed the same
    // number of sweeps caved in at the back), so a finer cap is shaped and
    // settled at that resolution and carried over in pattern space: each
    // fine vertex is placed inside its coarse triangle, kept off the head
    // and not settled again (no finer drape or ripple; its
    // settle_frames is the coarse run's).
    if target_vertices > SHAPE_VERTICES {
        let coarse = shape_cap(pat, structured, SHAPE_VERTICES, band_shape, None)?;
        return shape_cap(pat, structured, target_vertices, band_shape, Some(&coarse));
    }
    shape_cap(pat, structured, target_vertices, band_shape, None)
}

/// Vertices a cap is shaped at (see [`cap_from_pattern_on`]); the default
/// cap's resolution.
const SHAPE_VERTICES: u32 = 3000;

/// The cap of `pat` at `target_vertices`, shaped from scratch, or (with
/// `from`) taking a coarser cap's settled shape, carried over and kept off
/// the head, not settled again.
fn shape_cap(pat: &CapPattern, structured: bool, target_vertices: u32, band_shape: &BandShape, from: Option<&Cap>) -> Result<Cap, GarmentError> {
    check_pattern(&pat.panels, &pat.seams)?;
    if pat.front.len() != pat.panels.len() {
        return Err(GarmentError::BadPattern(format!(
            "front has {} flags for {} panels",
            pat.front.len(),
            pat.panels.len()
        )));
    }
    if !(pat.seam_allowance.is_finite() && (0.0..=0.03).contains(&pat.seam_allowance)) {
        return Err(GarmentError::BadOption("seam_allowance", format!("must be in 0..=0.03 m, got {}", pat.seam_allowance)));
    }
    // Refused before sewing: a band too short, or more cloth than a dome on
    // it can take (the block's test below, on the pattern's own band
    // length). Too little cloth is found after sewing, where a band that
    // is not one loop (and so not the length summed here) is named first.
    let flat_band: f64 = band_edges(pat)?.0.iter().map(|&(pi, ei)| edge_length(&pat.panels[pi].edges[ei].segs)).sum();
    if flat_band.is_nan() || flat_band <= 0.05 {
        return Err(GarmentError::BadPattern(format!(
            "the band ({}) is {flat_band} m long (at least 0.05)",
            if pat.band.is_empty() { "the unsewn edges" } else { "its edges" }
        )));
    }
    let area = pattern_area(pat);
    {
        let r = flat_band / (2.0 * PI);
        let amax = Profile::new(r, 4.0 * r).area();
        if area.is_nan() || area > amax {
            return Err(GarmentError::BadPattern(format!(
                "the panels' area ({area:.5} m²) is more than a crown on this band can take: at most {amax:.5} m² (a dome 4 x the band's radius high)"
            )));
        }
    }
    let level = Level::new(&pat.panels, &pat.seams, target_vertices)?;
    let sewn = &level.sewn;
    let nv = sewn.vertex_count;
    let BandLoop { order, verts: band, closed, gap, opening_area } = band_loop(pat, sewn)?;

    // Band positions along the loop (pattern lengths), and the front centre.
    // A chain (an opening) has its last vertex too, and the ring it is
    // shaped on is the chain plus the opening's width.
    let mut arc = vec![0.0f64; band.len() + 1];
    let mut edge_mid: Vec<(f64, f64, usize)> = Vec::new(); // (mid arc, length, panel)
    {
        let mut k = 0usize;
        let mut acc = 0.0;
        // Keep the established accumulation order for straight-sided bands.
        let straight = order.iter().all(|&(pi, ei)| matches!(pat.panels[pi].edges[ei].segs.as_slice(), [Seg::Line(..)]));
        for &(pi, ei) in &order {
            let pts = &sewn.edge_points[pi][ei];
            let start = acc;
            if straight {
                for w in pts.windows(2) {
                    arc[k] = acc;
                    let (a, b) = (sewn.panel_points[pi][w[0] as usize], sewn.panel_points[pi][w[1] as usize]);
                    acc += ((a[0] - b[0]).powi(2) + (a[1] - b[1]).powi(2)).sqrt();
                    k += 1;
                }
            } else {
                // Sewing samples each edge at equal arc lengths. Summing
                // chords instead would shorten a curved hem at coarse meshes.
                let length = edge_length(&pat.panels[pi].edges[ei].segs);
                let n = pts.len() - 1;
                for i in 0..n {
                    arc[k] = start + length * (i as f64 / n as f64);
                    k += 1;
                }
                acc += length;
            }
            edge_mid.push(((start + acc) / 2.0, acc - start, pi));
        }
        if !closed {
            arc[k] = acc;
            k += 1;
        }
        arc.truncate(k);
        arc.push(acc + gap); // total, used below
    }
    let circ = arc.pop().unwrap_or(0.0);
    if circ.is_nan() || circ <= 0.05 {
        return Err(GarmentError::BadPattern(format!("the band is {circ} m long (at least 0.05)")));
    }
    let to_angle = |a: f64| 2.0 * PI * a / circ;
    let (mut sx, mut sy) = (0.0, 0.0);
    for &(m, l, pi) in &edge_mid {
        if pat.front[pi] {
            sx += l * libm::cos(to_angle(m));
            sy += l * libm::sin(to_angle(m));
        }
    }
    let front_angle = if sx * sx + sy * sy > 0.0 { libm::atan2(sy, sx) } else { 0.0 };
    let r = circ / (2.0 * PI);
    let shape = Band::new(band_shape, circ)?;

    // The block's height: the half spheroid with the panels' area (and
    // an opening's, as if it were cloth).
    let area = area + opening_area;
    let (lo_h, hi_h) = (0.2 * r, 4.0 * r);
    let (amin, amax) = (Profile::new(r, lo_h).area(), Profile::new(r, hi_h).area());
    if !(amin..=amax).contains(&area) {
        return Err(GarmentError::BadPattern(format!(
            "the panels' area ({area:.5} m²) does not make a crown on this band: it must be {amin:.5}..={amax:.5} m² (a dome 0.2..4 x the band's radius high)"
        )));
    }
    let (mut lo, mut hi) = (lo_h, hi_h);
    for _ in 0..60 {
        let mid = 0.5 * (lo + hi);
        if Profile::new(r, mid).area() < area {
            lo = mid;
        } else {
            hi = mid;
        }
    }
    let hgt = 0.5 * (lo + hi);
    let prof = Profile::new(r, hgt);

    // Placement: distance from the band along the cloth, azimuth of the
    // nearest band vertex smoothed over the cloth.
    let mut adj: Vec<Vec<(u32, f64)>> = vec![Vec::new(); nv];
    for &(a, b, l) in &level.edges {
        adj[a as usize].push((b, l));
        adj[b as usize].push((a, l));
    }
    let mut dist = vec![f64::INFINITY; nv];
    let mut dir = vec![[0.0f64; 2]; nv];
    let mut on_band = vec![false; nv];
    let mut heap = BinaryHeap::new();
    for (k, &v) in band.iter().enumerate() {
        // Round: the band's angle; else its azimuth at that share of the
        // band's length along the shape.
        let a = if shape.round() {
            to_angle(arc[k]) - front_angle
        } else {
            shape.azimuth_at(arc[k] / circ - front_angle / (2.0 * PI))
        };
        dist[v as usize] = 0.0;
        dir[v as usize] = [libm::sin(a), libm::cos(a)];
        on_band[v as usize] = true;
        heap.push(Near(0.0, v));
    }
    while let Some(Near(d, v)) = heap.pop() {
        if d > dist[v as usize] {
            continue;
        }
        for &(u, l) in &adj[v as usize] {
            let nd = d + l;
            if nd < dist[u as usize] {
                dist[u as usize] = nd;
                dir[u as usize] = dir[v as usize];
                heap.push(Near(nd, u));
            }
        }
    }
    if dist.iter().any(|d| !d.is_finite()) {
        return Err(GarmentError::BadPattern("a panel is not sewn to the rest of the cap".into()));
    }
    for _ in 0..100 {
        let prev = dir.clone();
        for v in 0..nv {
            if on_band[v] || adj[v].is_empty() {
                continue;
            }
            let mut s = [0.0, 0.0];
            for &(u, _) in &adj[v] {
                s[0] += prev[u as usize][0];
                s[1] += prev[u as usize][1];
            }
            let l = (s[0] * s[0] + s[1] * s[1]).sqrt();
            if l > 1e-12 {
                dir[v] = [s[0] / l, s[1] / l];
            }
        }
    }
    let place = |prof: &Profile, scale: f64, v: usize| -> [f64; 3] {
        let (rho, y) = prof.at(dist[v] * scale);
        let l = (dir[v][0] * dir[v][0] + dir[v][1] * dir[v][1]).sqrt();
        let (sn, c) = if l > 1e-12 { (dir[v][0] / l, dir[v][1] / l) } else { (0.0, 1.0) };
        [rho * sn, y, rho * c]
    };
    // Placed on the band's shape.
    let place_on = |prof: &Profile, scale: f64, v: usize| shape.map(place(prof, scale, v));
    let tris = &sewn.triangles;
    let nb = neighbours(nv, tris);
    let idx: Vec<u32> = tris.iter().flatten().copied().collect();
    let mut front_vertex = vec![false; nv];
    for (pi, pv) in sewn.panel_vertex.iter().enumerate() {
        if pat.front[pi] {
            for &g in pv {
                front_vertex[g as usize] = true;
            }
        }
    }
    let solver = |structured: bool| {
        let mut o = TWILL.options();
        o.gravity = [0.0, -9.81, 0.0];
        o.thickness = CLEAR as f32;
        // The solver's defaults (32 substeps, 8 stretch sweeps): with no
        // shape matching to hold it, 8 substeps and 2 sweeps let the twill
        // stretch (p95 0.4 on the 1,500-vertex cap).
        o.substeps = 32;
        o.stretch_iterations = 8;
        o.damping = 4.0;
        if structured {
            let (bend, stretch) = (TWILL_STRUCTURED.bend / TWILL.bend, TWILL_STRUCTURED.stretch / TWILL.stretch);
            o.bend_scale = front_vertex.iter().map(|&f| if f { bend } else { 1.0 }).collect();
            o.stretch_scale = front_vertex.iter().map(|&f| if f { stretch } else { 1.0 }).collect();
        }
        o
    };
    // The shaped crown as a mesh. Its topology was checked once on the
    // placed (unshaped) crown below, so a failure here is a shaping fault
    // (a non-finite position), not the pattern's.
    let mesh_of = |x: &[[f64; 3]]| -> Result<Mesh, GarmentError> {
        let mesh = Mesh::from_triangles(&super::to_points(x), &idx).map_err(|e| GarmentError::Shape("cap", e.to_string()))?;
        if mesh.vertex_slots() != nv || mesh.num_faces() != tris.len() {
            return Err(GarmentError::BadPattern("the sewn cap is not manifold".into()));
        }
        Ok(mesh)
    };
    let sim_err = |e: crate::ops::cloth::ClothError| GarmentError::Shape("cap", e.to_string());

    // Structured: the whole crown blocked on the hat block, the front
    // panels stiffened; then settled on the head below.
    let head = CapHead::on(&shape);
    let head_col = ClothCollider::from_triangles(head.positions.clone(), head.triangles.clone())
        .ok_or_else(|| GarmentError::Shape("head", "no triangles".into()))?;
    let mut x: Vec<[f64; 3]> = (0..nv).map(|v| place_on(&prof, 1.0, v)).collect();
    // A custom pattern can sew into a mesh that is not a valid surface
    // (check_pattern checks outlines and seams, not how the sewn panels
    // meet): checked once here, before shaping, as the pattern's fault.
    let placed = Mesh::from_triangles(&super::to_points(&x), &idx)
        .map_err(|e| GarmentError::BadPattern(format!("the sewn cap is not a valid mesh: {e}")))?;
    if placed.vertex_slots() != nv || placed.num_faces() != tris.len() {
        return Err(GarmentError::BadPattern("the sewn cap is not manifold".into()));
    }
    drop(placed);
    let (block_frames, block_mesh_out) = if let Some(c) = from {
        // A coarser cap's settled shape, carried over in pattern space (the
        // band stays where it was placed: on the band's shape), then kept
        // off the head form.
        let xc: Vec<[f64; 3]> = c.positions.iter().map(|q| [q[0] as f64, q[1] as f64, q[2] as f64]).collect();
        let xt = transfer_sewn(&c.sewn, &xc, sewn)?;
        for v in 0..nv {
            if !on_band[v] {
                x[v] = xt[v];
            }
        }
        relax(&mut x, &level.edges, &band, std::slice::from_ref(&head_col), CLEAR, 0);
        (c.measure.settle_frames, c.block.clone())
    } else {
        let mut block_frames = 0;
        let mut block_mesh_out = None;
        // On the head form, compressed along the cloth so its crown point is
        // the head's top (the vertices `keep` says, and the band, stay).
        let hprof = head.profile();
        let reach = dist.iter().copied().fold(0.0, f64::max);
        let scale = if reach > 0.0 { hprof.length() / reach } else { 1.0 };
        let seat = |x: &mut [[f64; 3]], keep: &[bool]| {
            for v in 0..nv {
                if !on_band[v] && !keep[v] {
                    let q = place(&hprof, scale, v);
                    let l = (q[0] * q[0] + q[2] * q[2]).sqrt();
                    let k = if l > 1e-12 { (l + CLEAR) / l } else { 1.0 };
                    x[v] = shape.map([q[0] * k, q[1] + if l > 1e-12 { 0.0 } else { CLEAR }, q[2] * k]);
                }
            }
        };
        if structured {
            let (mut bpos, btris) = block_mesh(r - CLEAR, hgt - CLEAR);
            if !shape.round() {
                for q in &mut bpos {
                    let m = shape.map([q[0] as f64, q[1] as f64, q[2] as f64]);
                    *q = [m[0] as f32, m[1] as f32, m[2] as f32];
                }
            }
            let block = ClothCollider::from_triangles(bpos.clone(), btris.clone())
                .ok_or_else(|| GarmentError::Shape("block", "no triangles".into()))?;
            relax(&mut x, &level.edges, &band, std::slice::from_ref(&block), CLEAR, RELAX_ITERATIONS);
            let mut sim = ClothSim::new(&mesh_of(&x)?, &band, &solver(true)).map_err(sim_err)?;
            block_frames = sim.run(SETTLE_FRAMES, true, &[&block]).map_err(sim_err)?;
            for (v, q) in sim.positions().iter().enumerate() {
                x[v] = [q[0] as f64, q[1] as f64, q[2] as f64];
            }
            block_mesh_out = Some((bpos, btris));
            // Only the stiffened front holds the blocked shape: the other
            // panels are put back on the head and relaxed there, the front
            // and the band held, as a soft crown's are.
            seat(&mut x, &front_vertex);
            let mut held: Vec<u32> = band.clone();
            held.extend((0..nv as u32).filter(|&v| front_vertex[v as usize] && !on_band[v as usize]));
            relax(&mut x, &level.edges, &held, std::slice::from_ref(&head_col), CLEAR, HEAD_RELAX_ITERATIONS);
        } else {
            // Soft: never blocked. Put on the head form and relaxed to its
            // pattern lengths with the head pushing out: the head fills the
            // cap, and where the cloth is longer than the head it stands off.
            seat(&mut x, &vec![false; nv]);
            relax(&mut x, &level.edges, &band, std::slice::from_ref(&head_col), CLEAR, HEAD_RELAX_ITERATIONS);
        }
        // Smoothed (see SMOOTH_PASSES), then kept off the head form.
        smooth_normal(&mut x, tris, &nb, &on_band, SMOOTH_PASSES);
        relax(&mut x, &level.edges, &band, std::slice::from_ref(&head_col), CLEAR, 0);
        (block_frames, block_mesh_out)
    };
    let mesh = mesh_of(&x)?;
    let (positions, settle_frames) = if from.is_some() {
        // Settled already, at the coarser level. Not settled again here:
        // plain twill (no shape matching) needs its substeps to grow with
        // the vertex count to hold up at this resolution (a 12k-vertex
        // crown at 32 substeps caved in at the back; at 128 it held, at
        // 15 times the cost), and the carried shape is the same crown.
        (super::to_points(&x), block_frames)
    } else {
        // Settled on the head under gravity, the band pinned, no shape
        // matching but the structured front's: what holds the crown up is
        // its pattern lengths, the cloth's bending and the head.
        let mut o = solver(structured);
        if structured {
            // The blocked front holds its shape while the rest settles.
            o.shape_stiffness = front_vertex.iter().map(|&f| if f { 1e5 } else { 0.0 }).collect();
        }
        // At rest in the flat pattern (cut cloth: the panels' lengths,
        // flat inside each panel), so the settle gives back what the
        // relaxation and smoothing above took from the crown's lengths.
        let mut sim = ClothSim::with_rest(&mesh, &pattern_rest(sewn), &band, &o).map_err(sim_err)?;
        let ran = sim.run(SETTLE_FRAMES, true, &[&head_col]).map_err(sim_err)?;
        (sim.positions().to_vec(), block_frames + ran)
    };
    let xs: Vec<[f64; 3]> = positions.iter().map(|q| [q[0] as f64, q[1] as f64, q[2] as f64]).collect();

    // Measures.
    let len3 = |a: u32, b: u32| {
        let (p, q) = (xs[a as usize], xs[b as usize]);
        ((p[0] - q[0]).powi(2) + (p[1] - q[1]).powi(2) + (p[2] - q[2]).powi(2)).sqrt()
    };
    let circumference: f64 = (0..band.len()).map(|k| len3(band[k], band[(k + 1) % band.len()])).sum();
    let crown_height = xs.iter().map(|q| q[1]).fold(f64::NEG_INFINITY, f64::max);
    let seams_measured: Vec<SeamMeasure> = pat
        .seams
        .iter()
        .map(|s| {
            let (pa, ea) = s.a;
            let (pb, eb) = s.b;
            let chain: Vec<u32> = sewn.edge_points[pa][ea].iter().map(|&l| sewn.panel_vertex[pa][l as usize]).collect();
            SeamMeasure {
                name: format!(
                    "{}.{}+{}.{}",
                    pat.panels[pa].name, pat.panels[pa].edges[ea].name, pat.panels[pb].name, pat.panels[pb].edges[eb].name
                ),
                flat_a: edge_length(&pat.panels[pa].edges[ea].segs) as f32,
                flat_b: edge_length(&pat.panels[pb].edges[eb].segs) as f32,
                sewn: chain.windows(2).map(|w| len3(w[0], w[1])).sum::<f64>() as f32,
            }
        })
        .collect();
    // Compression: what the shape lacks of its pattern lengths (the
    // solver takes the shape it starts from as its rest, so it keeps it).
    let mut comp: Vec<f64> = level
        .edges
        .iter()
        .map(|&(a, b, l)| {
            let (pa, pb) = (xs[a as usize], xs[b as usize]);
            let d = ((pa[0] - pb[0]).powi(2) + (pa[1] - pb[1]).powi(2) + (pa[2] - pb[2]).powi(2)).sqrt();
            (1.0 - d / l).max(0.0)
        })
        .collect();
    let kc = ((comp.len() as f64 * 0.95) as usize).min(comp.len() - 1);
    let p95_compression = *comp.select_nth_unstable_by(kc, f64::total_cmp).1;
    let mut st = level.strain(&xs);
    let max_strain = st.iter().copied().fold(0.0, f64::max);
    let kp = ((st.len() as f64 * 0.95) as usize).min(st.len() - 1);
    let p95 = *st.select_nth_unstable_by(kp, f64::total_cmp).1;
    // The smooth crown each vertex should be on: the block's surface
    // offset by the clearance, reached radially from the band's centre.
    let smooth: Vec<Point3> = xs
        .iter()
        .map(|q| {
            let q = shape.unmap(*q);
            let e = ((q[0] * q[0] + q[2] * q[2]) / (r * r) + q[1].max(0.0).powi(2) / (hgt * hgt)).sqrt();
            let k = if e > 1e-9 { 1.0 / e } else { 1.0 };
            let m = shape.map([q[0] * k, q[1].max(0.0) * k + q[1].min(0.0), q[2] * k]);
            [m[0] as f32, m[1] as f32, m[2] as f32]
        })
        .collect();
    let free: Vec<u32> = (0..nv as u32).filter(|&v| !on_band[v as usize]).collect();
    let (ripple_rms, ripple_max) = smooth_residual(&mesh, &smooth, &positions, &free, RIPPLE_SMOOTHING);
    let lines: Vec<VertexLine> = pat
        .seams
        .iter()
        .map(|s| VertexLine {
            verts: sewn.edge_points[s.a.0][s.a.1].iter().map(|&l| sewn.panel_vertex[s.a.0][l as usize]).collect(),
            closed: false,
        })
        .collect();
    let (ripple_sign_changes, _) = curvature_sign_changes(&mesh, &smooth, &positions, &lines, RIPPLE_CURVATURE);
    let mut on_seam = vec![false; nv];
    for l in &lines {
        for &v in &l.verts {
            on_seam[v as usize] = true;
        }
    }
    let free_v: Vec<bool> = on_band.iter().map(|b| !b).collect();
    let (rough_seam, rough_off) = roughness(&xs, tris, &nb, &on_seam, &free_v);
    let turns: Vec<f64> = lines.iter().map(|l| seam_turn(&xs, std::slice::from_ref(&l.verts))).collect();
    let seam_turn_max = turns.iter().copied().fold(0.0, f64::max);
    // On the head: the front's stand-off along the centre line (where the
    // plane x = 0 cuts the cap in front, the largest z), and every free
    // vertex's distance from the head.
    let stand_off = front_stand_off(&xs, tris, &head);
    let gaps: Vec<f64> = free.iter().map(|&v| head.distance(xs[v as usize])).collect();
    let head_gap_mean = gaps.iter().sum::<f64>() / gaps.len().max(1) as f64;
    let head_gap_max = gaps.iter().copied().fold(0.0, f64::max);
    let head_contact = gaps.iter().filter(|&&g| g < 2.0 * CLEAR).count() as f64 / gaps.len().max(1) as f64;
    let back: Vec<f64> = free.iter().zip(&gaps).filter(|(&v, _)| !front_vertex[v as usize]).map(|(_, &g)| g).collect();
    let back_head_contact = back.iter().filter(|&&g| g < 2.0 * CLEAR).count() as f64 / back.len().max(1) as f64;
    let back_head_gap_mean = back.iter().sum::<f64>() / back.len().max(1) as f64;
    let measure = CapMeasure {
        pattern_circumference: circ as f32,
        circumference: circumference as f32,
        block_height: hgt as f32,
        crown_height: crown_height as f32,
        seams: seams_measured,
        max_strain: max_strain as f32,
        p95_strain: p95 as f32,
        ripple_rms,
        ripple_max,
        ripple_sign_changes,
        settle_frames,
        head_top: head.top,
        stand_off,
        head_gap_mean: head_gap_mean as f32,
        head_gap_max: head_gap_max as f32,
        head_contact: head_contact as f32,
        back_head_contact: back_head_contact as f32,
        back_head_gap_mean: back_head_gap_mean as f32,
        seam_turn_max: seam_turn_max as f32,
        p95_compression: p95_compression as f32,
        roughness_seam: rough_seam as f32,
        roughness_off_seam: rough_off as f32,
    };
    let mut warnings = pat.seam_mismatches()?;
    if p95_compression > COMPRESSION_WARNING {
        warnings.push(format!(
            "the crown is held shorter than its pattern: 95 % of its edges are at most {:.0} % shorter (the solver takes the shaped cap as its rest, and a rest shape apart from the start shape is not there yet)",
            p95_compression * 100.0
        ));
    }
    for (k, &t) in turns.iter().enumerate() {
        if t > SEAM_TURN_WARNING {
            warnings.push(format!(
                "seam {} turns {t:.0}° at a point (more than {SEAM_TURN_WARNING:.0}°): it hooks or kinks there",
                measure.seams[k].name
            ));
        }
    }
    if structured && !pat.front.iter().any(|&f| f) {
        warnings.push("structured, but no panel is marked front: nothing is stiffened".into());
    }
    let render = render_data(&pat.panels, sewn);
    Ok(Cap {
        positions,
        triangles: sewn.triangles.clone(),
        band,
        front_vertex,
        structured,
        band_radius: r as f32,
        band_shape: band_shape.clone(),
        band_scale: shape.scale as f32,
        block: block_mesh_out,
        head,
        render,
        sewn: level.sewn,
        pattern: pat.clone(),
        measure,
        warnings,
    })
}

#[cfg(test)]
#[path = "cap_tests.rs"]
mod tests;
