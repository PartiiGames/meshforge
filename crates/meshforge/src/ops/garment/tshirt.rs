//! A crew-neck T-shirt from body sizes: the pattern, its placement around a
//! dress form and a relaxation to pattern lengths.

use super::form::{dress_form_with_arms, DepthMap, FormFit};
use super::mesh2d::{outline_fault, seg_dist, OutlineFault};
use super::{edge_length, sew_panels, Finish, GarmentError, Panel, PanelEdge, Seam, Seg, Sewn};
use crate::math::Point3;
use crate::ops::cloth::ClothCollider;

/// How the body follows the waist: the side seams run straight (`Boxy`),
/// or curve in towards the waist and a little out again at the hem.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum Fit {
    /// Straight side seams: the hem as wide as the chest.
    #[default]
    Boxy,
    /// Side seams up to 1.5 cm in at the form's waist (up to 6 cm all round).
    Regular,
    /// Side seams up to 3 cm in at the form's waist (up to 12 cm all round).
    /// On a short shirt (the waist held 15 cm under the underarm) the seam
    /// meets the armhole at a defined corner, as a fitted tee's does.
    Slim,
}

impl Fit {
    /// How far each side seam comes in at the waist (m), per panel edge.
    pub fn waist_inset(self) -> f64 {
        match self {
            Fit::Boxy => 0.0,
            Fit::Regular => 0.015,
            Fit::Slim => 0.03,
        }
    }
}

/// T-shirt sizes (metres) and mesh resolution. The defaults fit the
/// built-in [`dress_form`](super::dress_form) with a little ease: a
/// straight, short-sleeved crew-neck tee.
#[derive(Clone, Debug, PartialEq)]
#[non_exhaustive]
pub struct TshirtParams {
    /// Chest circumference of the shirt (default 1.04).
    pub chest: f32,
    /// Length from the high point of the shoulder (beside the neck) to the
    /// hem (default 0.54).
    pub length: f32,
    /// Sleeve length, top of the cap to the cuff (default 0.17).
    pub sleeve_length: f32,
    /// Sleeve opening circumference (default 0.32).
    pub cuff: f32,
    /// Width of the neck opening between the two shoulder seams (default 0.17).
    pub neck_width: f32,
    /// Front neckline depth below the shoulder points by the neck (default 0.075).
    pub neck_depth: f32,
    /// Back neckline depth (default 0.02).
    pub back_neck_depth: f32,
    /// Straight distance between the two shoulder points (default 0.38).
    pub shoulder_width: f32,
    /// How far the shoulder seam falls from the neck to the shoulder point
    /// (default 0.045).
    pub shoulder_drop: f32,
    /// From the shoulder line by the neck down to the underarm (default 0.22).
    pub armhole_depth: f32,
    /// Sleeve cap height (default 0.08).
    pub cap_height: f32,
    /// About this many vertices (default 6000; 500..=200000).
    pub target_vertices: u32,
    /// Width of the neck band and the hems the look draws (default 0.018).
    pub band: f32,
    /// Waist shaping (default [`Fit::Boxy`]).
    pub fit: Fit,
}

impl Default for TshirtParams {
    fn default() -> Self {
        TshirtParams {
            chest: 1.04,
            length: 0.54,
            sleeve_length: 0.17,
            cuff: 0.32,
            neck_width: 0.17,
            neck_depth: 0.075,
            back_neck_depth: 0.02,
            shoulder_width: 0.38,
            shoulder_drop: 0.045,
            armhole_depth: 0.22,
            cap_height: 0.08,
            target_vertices: 6000,
            band: 0.018,
            fit: Fit::Boxy,
        }
    }
}

/// Most vertices a T-shirt may ask for.
pub const MAX_TSHIRT_VERTICES: u32 = 200_000;

impl TshirtParams {
    /// Checks the sizes.
    pub fn validate(&self) -> Result<(), GarmentError> {
        let r = |k: &'static str, v: f32, lo: f32, hi: f32| {
            if v.is_finite() && (lo..=hi).contains(&v) {
                Ok(())
            } else {
                Err(GarmentError::BadOption(
                    k,
                    format!("must be in {lo}..={hi} m, got {v}"),
                ))
            }
        };
        r("chest", self.chest, 0.4, 2.5)?;
        r("length", self.length, 0.2, 1.5)?;
        r("sleeve_length", self.sleeve_length, 0.04, 0.9)?;
        r("cuff", self.cuff, 0.12, 1.0)?;
        r("neck_width", self.neck_width, 0.06, 0.4)?;
        r("neck_depth", self.neck_depth, 0.005, 0.3)?;
        r("back_neck_depth", self.back_neck_depth, 0.005, 0.15)?;
        r("shoulder_width", self.shoulder_width, 0.15, 1.0)?;
        r("shoulder_drop", self.shoulder_drop, 0.0, 0.15)?;
        r("armhole_depth", self.armhole_depth, 0.08, 0.6)?;
        r("cap_height", self.cap_height, 0.02, 0.25)?;
        r("band", self.band, 0.0, 0.08)?;
        if !(500..=MAX_TSHIRT_VERTICES).contains(&self.target_vertices) {
            return Err(GarmentError::BadOption(
                "target_vertices",
                format!(
                    "must be in 500..={MAX_TSHIRT_VERTICES}, got {}",
                    self.target_vertices
                ),
            ));
        }
        let w = self.chest / 4.0;
        if self.shoulder_width / 2.0 > w - 0.02 {
            return Err(GarmentError::BadOption(
                "shoulder_width",
                format!(
                    "must be at least 0.04 m less than half the chest ({}), got {}",
                    self.chest / 2.0,
                    self.shoulder_width
                ),
            ));
        }
        if self.neck_width > self.shoulder_width - 0.06 {
            return Err(GarmentError::BadOption(
                "neck_width",
                format!(
                    "must be at least 0.06 m less than shoulder_width ({}), got {}",
                    self.shoulder_width, self.neck_width
                ),
            ));
        }
        if self.armhole_depth < self.shoulder_drop + 0.06 || self.armhole_depth > self.length - 0.06
        {
            return Err(GarmentError::BadOption(
                "armhole_depth",
                format!(
                    "must be between shoulder_drop + 0.06 ({}) and length - 0.06 ({}), got {}",
                    self.shoulder_drop + 0.06,
                    self.length - 0.06,
                    self.armhole_depth
                ),
            ));
        }
        if self.neck_depth > self.armhole_depth {
            return Err(GarmentError::BadOption(
                "neck_depth",
                format!(
                    "must be at most armhole_depth ({}), got {}",
                    self.armhole_depth, self.neck_depth
                ),
            ));
        }
        if self.back_neck_depth > self.neck_depth.max(0.02) * 1.5 {
            return Err(GarmentError::BadOption(
                "back_neck_depth",
                format!(
                    "must be at most 1.5 x the larger of neck_depth and 0.02 ({}), got {}",
                    self.neck_depth.max(0.02) * 1.5,
                    self.back_neck_depth
                ),
            ));
        }
        if self.cap_height > self.sleeve_length - 0.02 {
            return Err(GarmentError::BadOption(
                "cap_height",
                format!(
                    "must be at least 0.02 m less than sleeve_length ({}), got {}",
                    self.sleeve_length, self.cap_height
                ),
            ));
        }
        Ok(())
    }
}

/// A returned shirt whose 95th-percentile strain is over this starts
/// visibly stretched: [`Garment::fit_warning`].
pub const STRAIN_WARNING: f32 = 0.1;

/// Neck stretch (placed neckline over its pattern length) above which a
/// shirt warns: the studio's 1 % size bar.
pub const NECK_STRETCH_WARNING: f32 = 1.01;

impl Garment {
    /// A warning when the shirt starts strained (p95 strain over
    /// [`STRAIN_WARNING`]: its sizes do not suit the form), else `None`.
    pub fn fit_warning(&self) -> Option<String> {
        self.strain_warning()
    }

    /// Every warning: [`Garment::fit_warning`], and a shaped fit that came
    /// in less than asked ([`Garment::waist_inset`] under
    /// [`Fit::waist_inset`] by more than 1 mm).
    pub fn warnings(&self) -> Vec<String> {
        let mut w: Vec<String> = self.strain_warning().into_iter().collect();
        if self.crossings > 0 {
            w.push(format!(
                "the shirt starts with {} triangle pairs passing through each other (sharp folds the relaxation could not open); turn on self_collision in cloth_simulate, or try other sizes",
                self.crossings
            ));
        }
        if self.neck_stretch > NECK_STRETCH_WARNING {
            w.push(format!(
                "neck_width is too small for this form: the neckline has to stretch {:.0} % to go round the form's neck at any height; use a larger neck_width",
                (self.neck_stretch - 1.0) * 100.0
            ));
        }
        let asked = self.fit.waist_inset() as f32;
        if asked > 0.0 && self.waist_inset < asked - 0.001 {
            w.push(format!(
                "fit takes the waist in {:.1} cm, not the {:.1} cm asked: the shirt is short (waist under 8 cm above the hem) or the form leaves no more room; use a larger chest or a longer shirt for more",
                self.waist_inset * 100.0,
                asked * 100.0
            ));
        }
        w
    }

    fn strain_warning(&self) -> Option<String> {
        (self.p95_strain > STRAIN_WARNING).then(|| {
            format!(
                "the shirt starts stretched (p95 strain {:.2}, over {STRAIN_WARNING}): its sizes do not suit the form; try a larger chest or length",
                self.p95_strain
            )
        })
    }
}

/// Narrowest sleeve at the bicep (half width, m).
const MIN_BICEP_HALF: f64 = 0.03;

/// Panel indices of a T-shirt.
pub(crate) const FRONT: usize = 0;
pub(crate) const BACK: usize = 1;
/// The sleeve on the +X side (the wearer's left).
pub(crate) const SLEEVE_R: usize = 2;
pub(crate) const SLEEVE_L: usize = 3;

/// A T-shirt pattern: panels (front, back, sleeve on +X, sleeve on -X),
/// seams, and the numbers the placement uses.
#[derive(Clone, Debug, PartialEq)]
pub struct TshirtPattern {
    /// front, back, sleeve_r (+X), sleeve_l (-X).
    pub panels: Vec<Panel>,
    /// Side, shoulder, armhole and underarm seams.
    pub seams: Vec<Seam>,
    /// Half the sleeve's width at the bicep line (solved so the cap is as
    /// long as the armhole).
    pub bicep_half: f64,
}

fn add2(a: [f64; 2], b: [f64; 2]) -> [f64; 2] {
    [a[0] + b[0], a[1] + b[1]]
}
fn mul2(a: [f64; 2], s: f64) -> [f64; 2] {
    [a[0] * s, a[1] * s]
}
fn mirror(s: Seg) -> Seg {
    let m = |p: [f64; 2]| [-p[0], p[1]];
    match s {
        Seg::Line(a, b) => Seg::Line(m(b), m(a)),
        Seg::Cubic(a, b, c, d) => Seg::Cubic(m(d), m(c), m(b), m(a)),
    }
}
fn edge(name: &str, segs: Vec<Seg>, finish: Finish) -> PanelEdge {
    PanelEdge {
        name: name.into(),
        segs,
        finish,
    }
}

/// Shortest run from the underarm down to the waist a shaped fit curves
/// over (m); a waist nearer the hem than [`WAIST_FULL_FROM_HEM`] takes
/// in proportionally less.
const WAIST_MIN_SPAN: f64 = 0.15;
const WAIST_FULL_FROM_HEM: f64 = 0.08;

/// A shaped fit's side seam on the pattern: the waist's height above the
/// hem and how far in the seam comes there and at the hem.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
struct Waist {
    y: f64,
    inset: f64,
    hem: f64,
}

/// The right side seam of a body panel, hem to underarm `ua`: straight for
/// [`Fit::Boxy`] (no inset); else in by `waist.inset` at the waist (where
/// the form is narrowest: [`form_waist`]) and by `waist.hem` at the hem,
/// with vertical tangents at the hem, the waist and the underarm so the
/// curve runs on smoothly.
fn side_seam(ua: [f64; 2], waist: Waist) -> Vec<Seg> {
    let w = ua[0];
    if waist.inset <= 0.0 {
        return vec![Seg::Line([w, 0.0], ua)];
    }
    let wy = waist.y;
    let hem = [w - waist.hem, 0.0];
    let wp = [w - waist.inset, wy];
    let (k1, k2) = (0.4 * wy, 0.4 * (ua[1] - wy));
    vec![
        Seg::Cubic(hem, [hem[0], k1], [wp[0], wy - k1], wp),
        Seg::Cubic(wp, [wp[0], wy + k2], [w, ua[1] - k2], ua),
    ]
}

/// The body tube's half-width and half-depth on a form: an ellipse with
/// the form's proportions (plus clearance) as long around as the chest;
/// with the smallest half-width the form allows.
fn tube(p: &TshirtParams, fit: &FormFit) -> (f64, f64, f64, f64) {
    let (fa, fb) = (fit.half_width as f64 + 0.012, fit.half_depth as f64 + 0.01);
    let ratio = fb / fa;
    const N: usize = 720;
    let mut s = 0.0;
    let mut prev = [0.0, ratio];
    for k in 1..=N {
        let th = k as f64 / N as f64 * std::f64::consts::TAU;
        let q = [libm::sin(th), ratio * libm::cos(th)];
        s += ((q[0] - prev[0]).powi(2) + (q[1] - prev[1]).powi(2)).sqrt();
        prev = q;
    }
    let a = p.chest as f64 / s;
    (a, a * ratio, fa, s)
}

/// Height of the shirt's high shoulder point (by the neck) on a form: the
/// placement hangs the panels from there, so pattern height `v` (above
/// the hem) sits at about `hps_y - (length - v)` on the form.
fn hps_y(p: &TshirtParams, fit: &FormFit) -> f64 {
    let (nw, sw) = (p.neck_width as f64 / 2.0, p.shoulder_width as f64 / 2.0);
    let slope = p.shoulder_drop as f64 / (sw - nw);
    let x_hps = nw / (1.0 + slope * slope).sqrt();
    fit.height_at(x_hps as f32) as f64 + 0.006
}

/// A shaped fit's waist on a form. The waist is where the form is
/// narrowest (half-width, then half-depth, in 5 mm steps) between 2 cm
/// above the hem and [`WAIST_MIN_SPAN`] below the underarm; the inset is
/// the fit's, less nearer the hem than [`WAIST_FULL_FROM_HEM`], and the hem
/// comes in by 40 % of it. Both shrink together until every row of the
/// seam clears the form (the tube scaled by the row's width against the
/// form's section, with the tube's clearance, and 1 mm to spare). No inset for [`Fit::Boxy`] or a
/// shirt too short for the span.
fn form_waist(p: &TshirtParams, fit: &FormFit, depth: &DepthMap) -> Waist {
    let d = p.fit.waist_inset();
    if d == 0.0 {
        return Waist::default();
    }
    let hy = p.length as f64;
    let top = hy - p.armhole_depth as f64 - WAIST_MIN_SPAN;
    let y0 = hps_y(p, fit) - hy;
    let mut best: Option<(f32, f32, f64)> = None;
    let mut v = 0.02;
    while v <= top + 1e-9 {
        if let Some((hw, hd)) = depth.section((y0 + v) as f32) {
            if best.is_none_or(|(bw, bd, _)| (hw, hd) < (bw, bd)) {
                best = Some((hw, hd, v));
            }
        }
        v += 0.005;
    }
    let Some((_, _, wy)) = best else {
        return Waist::default();
    };
    let w = p.chest as f64 / 4.0;
    let (a, b, _, _) = tube(p, fit);
    // Most a row may come in and still clear the form there.
    let room = |v: f64| match depth.section((y0 + v) as f32) {
        Some((hw, hd)) => {
            let k = ((hw as f64 + 0.012) / a).max((hd as f64 + 0.01) / b);
            (w * (1.0 - k) - 0.001).max(0.0)
        }
        None => f64::INFINITY,
    };
    let ua = [w, hy - p.armhole_depth as f64];
    let mut waist = Waist {
        y: wy,
        inset: d * (wy / WAIST_FULL_FROM_HEM).min(1.0),
        hem: 0.0,
    };
    waist.hem = 0.4 * waist.inset;
    // Every row of the seam (hem to underarm, 5 mm apart) clear of the
    // form; else both insets 10 % less, and again.
    for _ in 0..40 {
        let pts = super::sample(&side_seam(ua, waist), 256);
        let mut v = 0.0;
        let mut ok = true;
        while v < ua[1] {
            if w - side_half(&pts, v) > room(v) {
                ok = false;
                break;
            }
            v += 0.005;
        }
        if ok {
            return waist;
        }
        waist.inset *= 0.9;
        waist.hem *= 0.9;
    }
    Waist::default()
}

/// [`form_waist`] on the built-in torso (what [`tshirt_pattern`] uses).
fn builtin_waist(p: &TshirtParams) -> Waist {
    let (fp, ft) = super::form::dress_form(48);
    match FormFit::measure(&fp) {
        Some(fit) => form_waist(p, &fit, &DepthMap::new(&fp, &ft)),
        None => Waist::default(),
    }
}

/// Half the panel's width at height `v` on the side seam sampled as `pts`
/// (hem to underarm; above it, the underarm's).
fn side_half(pts: &[[f64; 2]], v: f64) -> f64 {
    if v <= pts[0][1] {
        return pts[0][0];
    }
    for q in pts.windows(2) {
        if v <= q[1][1] {
            let t = if q[1][1] > q[0][1] {
                (v - q[0][1]) / (q[1][1] - q[0][1])
            } else {
                0.0
            };
            return q[0][0] + (q[1][0] - q[0][0]) * t;
        }
    }
    pts[pts.len() - 1][0]
}

/// A body panel (front or back): hem, sides, armholes, shoulders, neckline.
fn body_panel(name: &str, p: &TshirtParams, neck_depth: f64, waist: Waist) -> Panel {
    let w = p.chest as f64 / 4.0;
    let (nw, sw, hy) = (
        p.neck_width as f64 / 2.0,
        p.shoulder_width as f64 / 2.0,
        p.length as f64,
    );
    let drop = p.shoulder_drop as f64;
    let ua = [w, hy - p.armhole_depth as f64];
    let side = side_seam(ua, waist);
    let wh = side_half(&super::sample(&side, 256), 0.0);
    let sp = [sw, hy - drop];
    let hps = [nw, hy];
    let cf = [0.0, hy - neck_depth];
    // Perpendicular to the shoulder seam, pointing down and in: the armhole
    // and the neckline leave the seam square, so they run on smoothly
    // across it.
    let l = ((sw - nw).powi(2) + drop * drop).sqrt();
    let perp = [-drop / l, -(sw - nw) / l];
    let arm_h = sp[1] - ua[1];
    // Handles along `perp` move inwards by drop / l per metre: keep them
    // short enough that they never reach the centre line (x = 0), or the
    // curve could cross its mirror image.
    let reach = |x: f64, len: f64| {
        if drop > 0.0 {
            len.min(0.9 * x * l / drop)
        } else {
            len
        }
    };
    let armhole = Seg::Cubic(
        ua,
        add2(ua, [-0.6 * (w - sw).max(0.01), 0.0]),
        add2(sp, mul2(perp, reach(sw, 0.45 * arm_h))),
        sp,
    );
    let neck_r = Seg::Cubic(
        hps,
        add2(hps, mul2(perp, reach(nw, 0.55 * neck_depth))),
        add2(cf, [0.55 * nw, 0.0]),
        cf,
    );
    Panel {
        name: name.into(),
        edges: vec![
            edge("hem", vec![Seg::Line([-wh, 0.0], [wh, 0.0])], Finish::Hem),
            edge("side_r", side.clone(), Finish::Seam),
            edge("armhole_r", vec![armhole], Finish::Seam),
            edge("shoulder_r", vec![Seg::Line(sp, hps)], Finish::Seam),
            edge("neck", vec![neck_r, mirror(neck_r)], Finish::Neck),
            edge("shoulder_l", vec![mirror(Seg::Line(sp, hps))], Finish::Seam),
            edge("armhole_l", vec![mirror(armhole)], Finish::Seam),
            edge(
                "side_l",
                side.iter().rev().map(|&g| mirror(g)).collect(),
                Finish::Seam,
            ),
        ],
    }
}

fn sleeve_panel(name: &str, p: &TshirtParams, bw: f64) -> Panel {
    let hw = p.cuff as f64 / 2.0;
    let cap = p.cap_height as f64;
    let lu = p.sleeve_length as f64 - cap;
    let br = [bw, lu];
    let ct = [0.0, lu + cap];
    let cap_r = Seg::Cubic(
        br,
        add2(br, [-0.3 * bw, 0.45 * cap]),
        add2(ct, [0.45 * bw, 0.0]),
        ct,
    );
    Panel {
        name: name.into(),
        edges: vec![
            edge("cuff", vec![Seg::Line([-hw, 0.0], [hw, 0.0])], Finish::Cuff),
            edge("under_r", vec![Seg::Line([hw, 0.0], br)], Finish::Seam),
            edge("cap_r", vec![cap_r], Finish::Seam),
            edge("cap_l", vec![mirror(cap_r)], Finish::Seam),
            edge(
                "under_l",
                vec![mirror(Seg::Line([hw, 0.0], br))],
                Finish::Seam,
            ),
        ],
    }
}

/// The T-shirt's pattern; see [`TshirtPattern`]. A shaped `fit` takes its
/// waist from the built-in torso ([`dress_form`](super::dress_form));
/// [`tshirt`] takes it from the form it fits, so the two patterns differ on
/// another form (`Garment::pattern` is the one sewn).
pub fn tshirt_pattern(p: &TshirtParams) -> Result<TshirtPattern, GarmentError> {
    p.validate()?;
    let waist = if p.fit == Fit::Boxy {
        Waist::default()
    } else {
        builtin_waist(p)
    };
    pattern_at(p, waist)
}

/// The pattern with a shaped fit's waist.
fn pattern_at(p: &TshirtParams, waist: Waist) -> Result<TshirtPattern, GarmentError> {
    p.validate()?;
    let front = body_panel("front", p, p.neck_depth as f64, waist);
    let back = body_panel("back", p, p.back_neck_depth as f64, waist);
    // Sleeve cap as long as the armhole (front + back).
    let arm = edge_length(&front.edges[2].segs) + edge_length(&back.edges[6].segs);
    let cap_len = |bw: f64| {
        let s = sleeve_panel("s", p, bw);
        edge_length(&s.edges[2].segs) + edge_length(&s.edges[3].segs)
    };
    let (mut lo, mut hi) = (0.02f64, 1.0f64);
    if cap_len(lo) > arm {
        return Err(GarmentError::BadOption(
            "cap_height",
            format!("is too tall for an armhole {arm:.3} m long"),
        ));
    }
    for _ in 0..60 {
        let mid = 0.5 * (lo + hi);
        if cap_len(mid) < arm {
            lo = mid;
        } else {
            hi = mid;
        }
    }
    let bw = 0.5 * (lo + hi);
    // A cap so tall that the sleeve is narrow at the bicep makes a sleeve
    // that is no use (and its under-seam too short to sew).
    if bw < MIN_BICEP_HALF {
        return Err(GarmentError::BadOption(
            "cap_height",
            format!(
                "is too tall for an armhole {arm:.3} m long: the sleeve would be {:.3} m across at the bicep (at least {})",
                2.0 * bw,
                2.0 * MIN_BICEP_HALF
            ),
        ));
    }
    let hw = p.cuff as f64 / 2.0;
    if hw > 2.0 * bw {
        return Err(GarmentError::BadOption(
            "cuff",
            format!(
                "must be at most twice the sleeve's width at the bicep ({:.3} m: the cap and armhole set it), got {}",
                4.0 * bw,
                p.cuff
            ),
        ));
    }
    let panels = vec![
        front,
        back,
        sleeve_panel("sleeve_r", p, bw),
        sleeve_panel("sleeve_l", p, bw),
    ];
    // Every outline simple, checked at a fixed sampling, with the option
    // that shapes the part that fails.
    for (pi, panel) in panels.iter().enumerate() {
        let mut pts: Vec<[f64; 2]> = Vec::new();
        let mut owner: Vec<usize> = Vec::new();
        for (ei, e) in panel.edges.iter().enumerate() {
            let n = 8 + (edge_length(&e.segs) / 0.004).ceil().min(256.0) as usize;
            let s = super::sample(&e.segs, n);
            pts.extend_from_slice(&s[..s.len() - 1]);
            owner.extend(std::iter::repeat_n(ei, s.len() - 1));
        }
        if let Some(f) = outline_fault(&pts) {
            let (i, j) = match f {
                OutlineFault::ZeroLength(i) => (i, i),
                OutlineFault::Crossing(i, j) => (i, j),
            };
            let names = [owner[i], owner[j]].map(|e| panel.edges[e].name.as_str());
            let field = if pi >= SLEEVE_R {
                "cap_height"
            } else if names.contains(&"neck") {
                if pi == BACK {
                    "back_neck_depth"
                } else {
                    "neck_depth"
                }
            } else if names.iter().any(|n| n.starts_with("armhole")) {
                "armhole_depth"
            } else {
                "shoulder_drop"
            };
            return Err(GarmentError::BadOption(
                field,
                format!(
                    "makes the {} panel's outline cross itself ({} and {})",
                    panel.name, names[0], names[1]
                ),
            ));
        }
    }
    let seams = vec![
        // Sides: front right with back left (both on +X), and the mirror.
        Seam {
            a: (FRONT, 1),
            b: (BACK, 7),
        },
        Seam {
            a: (FRONT, 7),
            b: (BACK, 1),
        },
        // Shoulders.
        Seam {
            a: (FRONT, 3),
            b: (BACK, 5),
        },
        Seam {
            a: (FRONT, 5),
            b: (BACK, 3),
        },
        // Sleeve on +X: its cap_r half on the back, cap_l on the front.
        Seam {
            a: (SLEEVE_R, 2),
            b: (BACK, 6),
        },
        Seam {
            a: (SLEEVE_R, 3),
            b: (FRONT, 2),
        },
        Seam {
            a: (SLEEVE_R, 1),
            b: (SLEEVE_R, 4),
        },
        // Sleeve on -X: cap_r on the front, cap_l on the back.
        Seam {
            a: (SLEEVE_L, 2),
            b: (FRONT, 6),
        },
        Seam {
            a: (SLEEVE_L, 3),
            b: (BACK, 2),
        },
        Seam {
            a: (SLEEVE_L, 1),
            b: (SLEEVE_L, 4),
        },
    ];
    Ok(TshirtPattern {
        panels,
        seams,
        bicep_half: bw,
    })
}

/// What the renderer needs per panel vertex (panels are not welded here,
/// so pattern coordinates stay continuous inside each panel and break at
/// seams, as printed fabric does).
#[derive(Clone, Debug, PartialEq, Default)]
pub struct GarmentRender {
    /// The welded (simulated) vertex each render vertex follows.
    pub source: Vec<u32>,
    /// Pattern coordinates (metres), per render vertex.
    pub uv: Vec<[f32; 2]>,
    /// Distance in the pattern to the nearest finished edge (neckline, hem,
    /// cuff) of its panel (metres).
    pub edge_distance: Vec<f32>,
    /// Which finished edge is nearest: [`Finish::code`].
    pub edge_kind: Vec<u8>,
    /// Arc length along that edge to the nearest point (metres; for rib and
    /// stitch patterns).
    pub edge_along: Vec<f32>,
    /// Triangles over the render vertices, the same order as the
    /// garment's triangles.
    pub triangles: Vec<[u32; 3]>,
}

/// A garment ready to simulate.
#[derive(Clone, Debug, PartialEq)]
pub struct Garment {
    /// Welded vertices, placed around the form.
    pub positions: Vec<Point3>,
    /// Triangles, counter-clockwise seen from outside.
    pub triangles: Vec<[u32; 3]>,
    /// Vertices to bind to the form (the shoulder seams where they rest on
    /// it), ascending.
    pub pins: Vec<u32>,
    /// Per-panel render data.
    pub render: GarmentRender,
    /// The sewn panels (pattern coordinates, seams).
    pub sewn: Sewn,
    /// Spacing between vertices in the pattern (m).
    pub spacing: f32,
    /// Largest |length / pattern length - 1| over the edges as placed,
    /// before the relaxation.
    pub placed_strain: f32,
    /// The same after the relaxation (what the simulation starts with).
    pub max_strain: f32,
    /// 95th percentile of the same.
    pub p95_strain: f32,
    /// The pattern.
    pub pattern: TshirtPattern,
    /// How far each side seam comes in at the waist (m): `fit`'s inset
    /// ([`Fit::waist_inset`]), less on a short shirt (waist nearer the hem
    /// than 8 cm) or where the form leaves no room; 0 for boxy.
    pub waist_inset: f32,
    /// The fit asked for.
    pub fit: Fit,
    /// Triangle pairs of the returned shirt that still pass through each
    /// other ([`crate::ops::cloth::crossings_triangles`]) after the creases
    /// are opened; 0 on the forms and options tested (a warning
    /// otherwise).
    pub crossings: usize,
    /// The neckline as placed over its pattern length: 1 when the form has
    /// a height where the neck ring fits (the usual case), more when even
    /// at the form's top it is longer (the form's neck is too thick for
    /// `neck_width`; a warning).
    pub neck_stretch: f32,
}

/// Estimated vertices of the pattern meshed at spacing `h`.
fn estimate(pat: &TshirtPattern, h: f64) -> f64 {
    let mut n = 0.0;
    for p in &pat.panels {
        let mut poly = Vec::new();
        let mut per = 0.0;
        for e in &p.edges {
            let l = edge_length(&e.segs);
            per += l;
            let k = ((l / 0.005).ceil() as usize).max(1);
            let s = super::sample(&e.segs, k);
            poly.extend_from_slice(&s[..s.len() - 1]);
        }
        let a = super::mesh2d::signed_area(&poly);
        n += ((a - 0.65 * h * per) / (h * h * 3f64.sqrt() / 2.0)).max(0.0) + per / h;
    }
    for s in &pat.seams {
        n -= edge_length(&pat.panels[s.a.0].edges[s.a.1].segs) / h;
    }
    n
}

fn smoothstep(e0: f64, e1: f64, x: f64) -> f64 {
    let t = ((x - e0) / (e1 - e0)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

/// A T-shirt sewn and placed around a form (`form`: its positions and
/// triangles; `None`: the built-in [`dress_form`](super::dress_form)), its
/// shoulders on the form's shoulders, then relaxed towards its pattern
/// lengths (edges as springs, the form pushing out) so the simulation
/// starts close to unstrained. See the module docs.
pub fn tshirt(
    p: &TshirtParams,
    form: Option<(&[Point3], &[[u32; 3]])>,
) -> Result<Garment, GarmentError> {
    p.validate()?;
    let builtin;
    let (fpos, ftris) = match form {
        Some(f) => f,
        None => {
            builtin = dress_form_with_arms(48);
            (&builtin.0[..], &builtin.1[..])
        }
    };
    let shells = Shells::split(fpos, ftris)?;
    let (fpos, ftris) = (&shells.torso.0[..], &shells.torso.1[..]);
    let fit = FormFit::measure(fpos)
        .ok_or_else(|| GarmentError::BadOption(
            "form",
            format!(
                "is empty, flat, or too small to measure (it needs a torso reaching 6 cm below its shoulders){}",
                shells.torso_named
            ),
        ))?;
    let torso = ClothCollider::from_triangles(fpos.to_vec(), ftris.to_vec())
        .ok_or_else(|| GarmentError::BadOption("form", "has no triangles".into()))?;
    let arms = find_arms(&shells.others, &torso, &fit, p)?;
    // Every piece of the form collides, arm or not.
    let mut colliders = vec![torso];
    for m in &shells.others {
        if let Some(c) = ClothCollider::from_triangles(m.0.clone(), m.1.clone()) {
            colliders.push(c);
        }
    }
    let collider = &colliders[..];
    let depth = DepthMap::new(fpos, ftris);
    let waist = form_waist(p, &fit, &depth);
    let pat = pattern_at(p, waist)?;
    // Two levels: a coarse shirt is placed and relaxed thoroughly, then
    // the target mesh takes its shape (interpolated in pattern space, so
    // every resolution gets the same shirt) and relaxes briefly.
    let coarse_n = p.target_vertices.min(COARSE_VERTICES);
    let mut level = Level::new(p, &pat, coarse_n)?;
    let (placed, neck_stretch) = place(p, &pat, &level.sewn, &fit, &depth, &arms, &colliders[0])?;
    let placed_strain = level.strain(&placed).into_iter().fold(0.0, f64::max);
    let mut x = placed;
    let pins_c = pick_pins(&level.sewn, &x, &fit);
    relax(
        &mut x,
        &level.edges,
        &pins_c,
        collider,
        CLEAR,
        COARSE_ITERATIONS,
    );
    // The relaxation has no cloth-on-cloth contact: where spare fabric
    // has nothing under it (a sleeve on an armless form, past the end of
    // an arm, under the arm) it can fold so sharply that nearby triangles
    // pass through each other. Open those creases at each level.
    let mut crossings = untangle(
        &mut x,
        &level.sewn.triangles,
        &level.edges,
        &pins_c,
        collider,
        CLEAR,
        0,
    );
    if p.target_vertices > coarse_n {
        let fine = Level::new(p, &pat, p.target_vertices)?;
        let mut xf = transfer(&level, &x, &fine)?;
        let pins_f = pick_pins(&fine.sewn, &xf, &fit);
        // The interpolation itself can fold a sharp coarse crease through.
        untangle(
            &mut xf,
            &fine.sewn.triangles,
            &fine.edges,
            &pins_f,
            collider,
            CLEAR,
            0,
        );
        relax(
            &mut xf,
            &fine.edges,
            &pins_f,
            collider,
            CLEAR,
            FINE_ITERATIONS,
        );
        crossings = untangle(
            &mut xf,
            &fine.sewn.triangles,
            &fine.edges,
            &pins_f,
            collider,
            CLEAR,
            0,
        );
        level = fine;
        x = xf;
    }
    let pins = pick_pins(&level.sewn, &x, &fit);
    let mut s = level.strain(&x);
    let max_strain = s.iter().copied().fold(0.0, f64::max);
    let k = ((s.len() as f64 * 0.95) as usize).min(s.len() - 1);
    let p95 = *s.select_nth_unstable_by(k, f64::total_cmp).1;
    let render = render_data(&pat, &level.sewn);
    Ok(Garment {
        positions: super::to_points(&x),
        triangles: level.sewn.triangles.clone(),
        pins,
        render,
        spacing: level.sewn.spacing as f32,
        placed_strain: placed_strain as f32,
        max_strain: max_strain as f32,
        p95_strain: p95 as f32,
        sewn: level.sewn,
        pattern: pat,
        waist_inset: waist.inset as f32,
        fit: p.fit,
        crossings,
        neck_stretch: neck_stretch as f32,
    })
}

/// Opens the creases where the relaxed shirt passes through itself: while
/// any triangles cross (at most [`UNTANGLE_ROUNDS`] rounds), the vertices
/// of the crossing triangles and their neighbours `ring` edges out are
/// smoothed (each moved halfway to the mean of its neighbours, pins kept,
/// [`UNTANGLE_SMOOTH`] times), then pushed out of the form again. Bounded:
/// one crossing test per round, smoothing only near the crossings.
/// Returns the crossing pairs left.
fn untangle(
    x: &mut [[f64; 3]],
    tris: &[[u32; 3]],
    edges: &[(u32, u32, f64)],
    pins: &[u32],
    cols: &[ClothCollider],
    clear: f64,
    ring: usize,
) -> usize {
    if tris.is_empty() {
        return 0;
    }
    let n = x.len();
    let mut adj: Vec<Vec<u32>> = vec![Vec::new(); n];
    for t in tris {
        for k in 0..3 {
            let (a, b) = (t[k], t[(k + 1) % 3]);
            adj[a as usize].push(b);
            adj[b as usize].push(a);
        }
    }
    for a in &mut adj {
        a.sort_unstable();
        a.dedup();
    }
    let mut fixed = vec![false; n];
    for &p in pins {
        fixed[p as usize] = true;
    }
    // Hems, cuffs and the neckline keep their length: their vertices are
    // not smoothed (smoothing pulls an open edge in).
    let mut boundary = vec![false; n];
    {
        let mut es: Vec<(u32, u32)> = tris
            .iter()
            .flat_map(|t| (0..3).map(move |k| (t[k].min(t[(k + 1) % 3]), t[k].max(t[(k + 1) % 3]))))
            .collect();
        es.sort_unstable();
        let mut i = 0;
        while i < es.len() {
            let mut j = i;
            while j < es.len() && es[j] == es[i] {
                j += 1;
            }
            if j - i == 1 {
                boundary[es[i].0 as usize] = true;
                boundary[es[i].1 as usize] = true;
            }
            i = j;
        }
    }
    let mut left = 0;
    #[cfg(test)]
    if NO_UNTANGLE.with(|c| c.get()) {
        return crate::ops::cloth::crossings_triangles(&super::to_points(x), tris).len();
    }
    for _ in 0..UNTANGLE_ROUNDS {
        let pts = super::to_points(x);
        let c = crate::ops::cloth::crossings_triangles(&pts, tris);
        left = c.len();
        if c.is_empty() {
            break;
        }
        // The region: crossing triangles' corners, grown `ring` times.
        let mut inr = vec![false; n];
        let mut region: Vec<u32> = Vec::new();
        for [i, j] in &c {
            for &v in tris[*i as usize].iter().chain(tris[*j as usize].iter()) {
                if !inr[v as usize] {
                    inr[v as usize] = true;
                    region.push(v);
                }
            }
        }
        for _ in 0..ring {
            let mut add = Vec::new();
            for &v in &region {
                for &w in &adj[v as usize] {
                    if !inr[w as usize] {
                        inr[w as usize] = true;
                        add.push(w);
                    }
                }
            }
            region.extend(add);
        }
        region.sort_unstable();
        for _ in 0..UNTANGLE_SMOOTH {
            for &v in &region {
                let v = v as usize;
                if fixed[v] || boundary[v] || adj[v].is_empty() {
                    continue;
                }
                let mut m = [0.0; 3];
                for &w in &adj[v] {
                    for k in 0..3 {
                        m[k] += x[w as usize][k];
                    }
                }
                let inv = 1.0 / adj[v].len() as f64;
                for k in 0..3 {
                    x[v][k] += 0.5 * (m[k] * inv - x[v][k]);
                }
            }
        }
        // Back towards the pattern lengths inside the region (fewer passes
        // than it took to fold, so the crease stays open; the next round
        // checks).
        for _ in 0..UNTANGLE_RESTORE {
            for &(a, b, l) in edges {
                let (a, b) = (a as usize, b as usize);
                if !(inr[a] && inr[b]) {
                    continue;
                }
                let (wa, wb) = (
                    if fixed[a] { 0.0 } else { 1.0 },
                    if fixed[b] { 0.0 } else { 1.0 },
                );
                if wa + wb == 0.0 {
                    continue;
                }
                let d = [x[b][0] - x[a][0], x[b][1] - x[a][1], x[b][2] - x[a][2]];
                let len = (d[0] * d[0] + d[1] * d[1] + d[2] * d[2]).sqrt();
                if len <= 1e-12 {
                    continue;
                }
                let c = (len - l) / len / (wa + wb);
                for k in 0..3 {
                    x[a][k] += wa * c * d[k];
                    x[b][k] -= wb * c * d[k];
                }
            }
        }
        for &v in &region {
            let v = v as usize;
            if fixed[v] {
                continue;
            }
            let q = &mut x[v];
            for col in cols {
                let pf = [q[0] as f32, q[1] as f32, q[2] as f32];
                if let Some(hit) = col.query(pf, 0.05) {
                    if (hit.signed_distance as f64) < clear {
                        for k in 0..3 {
                            q[k] = hit.point[k] as f64 + hit.normal[k] as f64 * clear;
                        }
                    }
                }
            }
        }
    }
    left
}

const UNTANGLE_ROUNDS: usize = 12;

#[cfg(test)]
thread_local! {
    /// Measurements only: the shirt as before crossings were opened.
    static NO_UNTANGLE: core::cell::Cell<bool> = const { core::cell::Cell::new(false) };
}
const UNTANGLE_SMOOTH: usize = 4;
const UNTANGLE_RESTORE: usize = 4;

/// Vertices of the coarse level the shape is relaxed on.
const COARSE_VERTICES: u32 = 1500;
/// Relaxation sweeps on the coarse level and on the target level.
const COARSE_ITERATIONS: usize = 1500;
const FINE_ITERATIONS: usize = 40;
/// Distance the relaxation keeps from the form (m).
const CLEAR: f64 = 0.008;

/// A pattern sewn at one resolution, with its edges' pattern lengths.
struct Level {
    sewn: Sewn,
    edges: Vec<(u32, u32, f64)>,
}

impl Level {
    /// Sews `pat` at about `target` vertices: spacing by bisection on the
    /// estimate, then one correction from the real count.
    fn new(_p: &TshirtParams, pat: &TshirtPattern, target: u32) -> Result<Level, GarmentError> {
        let target = target as f64;
        let (mut lo, mut hi) = (1e-3f64, 0.2f64);
        for _ in 0..60 {
            let mid = (lo * hi).sqrt();
            if estimate(pat, mid) > target {
                lo = mid;
            } else {
                hi = mid;
            }
        }
        let mut h = (lo * hi).sqrt();
        let mut sewn = sew_panels(&pat.panels, &pat.seams, h)?;
        let got = sewn.vertex_count as f64;
        if (got / target - 1.0).abs() > 0.02 {
            h *= (got / target).sqrt();
            sewn = sew_panels(&pat.panels, &pat.seams, h)?;
        }
        // Each welded edge once, with the first panel's pattern length (a
        // seam edge is in two panels, a few micrometres apart).
        let mut keys: Vec<(u32, u32)> = Vec::new();
        for (pi, tris) in sewn.panel_triangles.iter().enumerate() {
            for t in tris {
                for k in 0..3 {
                    let (a, b) = (
                        sewn.panel_vertex[pi][t[k] as usize],
                        sewn.panel_vertex[pi][t[(k + 1) % 3] as usize],
                    );
                    keys.push((a.min(b), a.max(b)));
                }
            }
        }
        keys.sort_unstable();
        keys.dedup();
        let mut len = vec![f64::NAN; keys.len()];
        for (pi, tris) in sewn.panel_triangles.iter().enumerate() {
            for t in tris {
                for k in 0..3 {
                    let (la, lb) = (t[k], t[(k + 1) % 3]);
                    let (a, b) = (
                        sewn.panel_vertex[pi][la as usize],
                        sewn.panel_vertex[pi][lb as usize],
                    );
                    if let Ok(i) = keys.binary_search(&(a.min(b), a.max(b))) {
                        if len[i].is_nan() {
                            let (pa, pb) = (
                                sewn.panel_points[pi][la as usize],
                                sewn.panel_points[pi][lb as usize],
                            );
                            len[i] = ((pa[0] - pb[0]).powi(2) + (pa[1] - pb[1]).powi(2)).sqrt();
                        }
                    }
                }
            }
        }
        let edges: Vec<(u32, u32, f64)> = keys
            .iter()
            .zip(&len)
            .map(|(&(a, b), &l)| (a, b, l))
            .collect();
        Ok(Level { sewn, edges })
    }

    /// |length / pattern length - 1| per edge.
    fn strain(&self, x: &[[f64; 3]]) -> Vec<f64> {
        self.edges
            .iter()
            .map(|&(a, b, l)| {
                let (pa, pb) = (x[a as usize], x[b as usize]);
                let d =
                    ((pa[0] - pb[0]).powi(2) + (pa[1] - pb[1]).powi(2) + (pa[2] - pb[2]).powi(2))
                        .sqrt();
                (d / l - 1.0).abs()
            })
            .collect()
    }
}

/// Positions for `fine` from the coarse level's positions `xc`: each fine
/// vertex (at its home panel's pattern point) takes the coarse triangle
/// that holds it, or the nearest one, and its barycentric blend of the
/// corners (unclamped, so points just past a coarse chord of a curved
/// edge extrapolate along it).
fn transfer(coarse: &Level, xc: &[[f64; 3]], fine: &Level) -> Result<Vec<[f64; 3]>, GarmentError> {
    let cs = &coarse.sewn;
    let fs = &fine.sewn;
    let mut out = vec![[f64::NAN; 3]; fs.vertex_count];
    for pi in 0..cs.panel_points.len() {
        let cp = &cs.panel_points[pi];
        let ct = &cs.panel_triangles[pi];
        // Bucket grid over the panel.
        let (mut lo, mut hi) = ([f64::INFINITY; 2], [f64::NEG_INFINITY; 2]);
        for q in cp {
            for k in 0..2 {
                lo[k] = lo[k].min(q[k]);
                hi[k] = hi[k].max(q[k]);
            }
        }
        let cell = (cs.spacing * 2.0).max(1e-6);
        let nx = (((hi[0] - lo[0]) / cell).ceil() as usize + 1).max(1);
        let ny = (((hi[1] - lo[1]) / cell).ceil() as usize + 1).max(1);
        let mut grid: Vec<Vec<u32>> = vec![Vec::new(); nx * ny];
        let cell_of = |q: [f64; 2]| -> (usize, usize) {
            (
                (((q[0] - lo[0]) / cell).floor().max(0.0) as usize).min(nx - 1),
                (((q[1] - lo[1]) / cell).floor().max(0.0) as usize).min(ny - 1),
            )
        };
        for (ti, t) in ct.iter().enumerate() {
            let (mut a, mut b) = ((usize::MAX, usize::MAX), (0usize, 0usize));
            for &v in t {
                let c = cell_of(cp[v as usize]);
                a = (a.0.min(c.0), a.1.min(c.1));
                b = (b.0.max(c.0), b.1.max(c.1));
            }
            for j in a.1..=b.1 {
                for i in a.0..=b.0 {
                    grid[j * nx + i].push(ti as u32);
                }
            }
        }
        let bary = |t: &[u32; 3], q: [f64; 2]| -> [f64; 3] {
            let (a, b, c) = (cp[t[0] as usize], cp[t[1] as usize], cp[t[2] as usize]);
            let d = (b[0] - a[0]) * (c[1] - a[1]) - (b[1] - a[1]) * (c[0] - a[0]);
            let w1 = ((q[0] - a[0]) * (c[1] - a[1]) - (q[1] - a[1]) * (c[0] - a[0])) / d;
            let w2 = ((b[0] - a[0]) * (q[1] - a[1]) - (b[1] - a[1]) * (q[0] - a[0])) / d;
            [1.0 - w1 - w2, w1, w2]
        };
        for (li, q) in fs.panel_points[pi].iter().enumerate() {
            let g = fs.panel_vertex[pi][li] as usize;
            if fs.home[g] != (pi as u16, li as u32) {
                continue;
            }
            let (ci, cj) = cell_of(*q);
            let mut best: Option<(f64, usize, [f64; 3])> = None;
            let consider = |best: &mut Option<(f64, usize, [f64; 3])>, ti: usize| {
                let w = bary(&ct[ti], *q);
                let m = w[0].min(w[1]).min(w[2]);
                if best.is_none_or(|b| m > b.0) {
                    *best = Some((m, ti, w));
                }
            };
            for j in cj.saturating_sub(1)..=(cj + 1).min(ny - 1) {
                for i in ci.saturating_sub(1)..=(ci + 1).min(nx - 1) {
                    for &ti in &grid[j * nx + i] {
                        consider(&mut best, ti as usize);
                    }
                }
            }
            if best.is_none_or(|b| b.0 < -0.5) {
                for ti in 0..ct.len() {
                    consider(&mut best, ti);
                }
            }
            let Some((_, ti, w)) = best else {
                return Err(GarmentError::BadPattern("an empty panel".into()));
            };
            let t = ct[ti];
            let mut p = [0.0; 3];
            for k in 0..3 {
                let xv = xc[cs.panel_vertex[pi][t[k] as usize] as usize];
                for c in 0..3 {
                    p[c] += w[k] * xv[c];
                }
            }
            out[g] = p;
        }
    }
    if out.iter().any(|q| q[0].is_nan()) {
        return Err(GarmentError::BadPattern(
            "a vertex has no home panel".into(),
        ));
    }
    Ok(out)
}

/// The 3D seam height at half-width `x`: on the form's shoulder (plus a
/// clearance) or on the pattern's straight shoulder line, whichever is
/// higher, so the seam lies on the shoulder and leaves it where the form
/// rounds off.
struct Shoulder {
    x_hps: f64,
    y_hps: f64,
    slope: f64,
    clear: f64,
}
impl Shoulder {
    fn y(&self, fit: &FormFit, x: f64) -> f64 {
        // Across the neck opening the seam line runs straight (the form's
        // neck is no shoulder).
        let x = x.abs().max(self.x_hps);
        let form = fit.height_at(x as f32) as f64 + self.clear;
        let line = self.y_hps - self.slope * (x - self.x_hps);
        form.max(line)
    }
}

/// Initial 3D positions of every welded vertex.
fn place(
    p: &TshirtParams,
    pat: &TshirtPattern,
    sewn: &Sewn,
    fit: &FormFit,
    depth: &DepthMap,
    arms: &[Arm],
    torso: &ClothCollider,
) -> Result<(Vec<[f64; 3]>, f64), GarmentError> {
    let w = p.chest as f64 / 4.0;
    let (nw, sw, hy, drop) = (
        p.neck_width as f64 / 2.0,
        p.shoulder_width as f64 / 2.0,
        p.length as f64,
        p.shoulder_drop as f64,
    );
    // The body tube: an ellipse with the form's proportions (plus
    // clearance), as long around as the chest.
    let (a, b, fa, per1) = tube(p, fit);
    let ratio = b / a;
    let fb = fa * ratio;
    const N: usize = 720;
    if a < fa || b < fb {
        return Err(GarmentError::BadOption(
            "chest",
            format!("is too small for this form: at least {:.3} m", per1 * fa),
        ));
    }
    // Arc-length table over the front half (theta from -90 to 90 degrees).
    let mut th_tab = Vec::with_capacity(N + 1);
    let mut s_tab = Vec::with_capacity(N + 1);
    let mut acc = 0.0;
    let mut prev = [-a, 0.0];
    for k in 0..=N {
        let th = -std::f64::consts::FRAC_PI_2 + std::f64::consts::PI * k as f64 / N as f64;
        let q = [a * libm::sin(th), b * libm::cos(th)];
        acc += ((q[0] - prev[0]).powi(2) + (q[1] - prev[1]).powi(2)).sqrt();
        prev = q;
        th_tab.push(th);
        s_tab.push(acc);
    }
    let half = acc;
    let theta = |u: f64| -> f64 {
        let s = ((u + w) / (2.0 * w)).clamp(0.0, 1.0) * half;
        let i = s_tab.partition_point(|&v| v < s).clamp(1, N);
        let (s0, s1) = (s_tab[i - 1], s_tab[i]);
        let t = if s1 > s0 { (s - s0) / (s1 - s0) } else { 0.0 };
        th_tab[i - 1] + (th_tab[i] - th_tab[i - 1]) * t
    };
    let slope = drop / (sw - nw);
    let cos_s = 1.0 / (1.0 + slope * slope).sqrt();
    let x_hps = nw * cos_s;
    let sh = Shoulder {
        x_hps,
        y_hps: fit.height_at(x_hps as f32) as f64 + 0.006,
        slope,
        clear: 0.006,
    };
    // Each column of a body panel hangs straight down from the seam (its
    // pattern height, the seam's end blended onto the form's shoulder),
    // and comes out from the seam over the form: as far out as the form's
    // surface seen from the side plus a clearance (never back in over a
    // hollow), and at least a ramp to the tube's depth 18 cm down.
    let clear = 0.01f64;
    // A shaped side seam: each row maps edge to edge onto a tube scaled by
    // the row's width (the waist on a narrower tube).
    let side_pts = super::sample(&pat.panels[FRONT].edges[1].segs, 256);
    // A shaped fit must still clear the form row by row (the waist and
    // the hips under the hem): the scaled tube against the form's section.
    let v_ua = hy - p.armhole_depth as f64;
    let y0 = hps_y(p, fit) - hy;
    let mut v = 0.0;
    while v < v_ua {
        let k = side_half(&side_pts, v) / w;
        if k < 1.0 {
            if let Some((fhw, fhd)) = depth.section((y0 + v) as f32) {
                let (need_a, need_b) = (fhw as f64 + 0.012, fhd as f64 + 0.01);
                if k * a < need_a || k * b < need_b {
                    return Err(GarmentError::BadOption(
                        "fit",
                        format!(
                            "is too tight for this form {:.2} m above the hem: the form is {:.3} m wide there and the shirt {:.3} m (with clearance it needs {:.3} m); use a looser fit or a larger chest",
                            v,
                            2.0 * fhw,
                            2.0 * k * a,
                            2.0 * need_a.max(need_b / b * a),
                        ),
                    ));
                }
            }
        }
        v += 0.01;
    }
    let body = |u: f64, v: f64, back: bool| -> [f64; 3] {
        let k = if v < hy - p.armhole_depth as f64 {
            side_half(&side_pts, v) / w
        } else {
            1.0
        };
        let th = theta(u / k);
        let (xt, zt) = (k * a * libm::sin(th), k * b * libm::cos(th));
        let v_line = hy - drop * ((u.abs() - nw) / (sw - nw)).max(0.0);
        let d = (v_line - v).max(0.0);
        let x_flat = u * cos_s;
        let x_look = xt.abs().max(x_flat.abs()) * u.signum();
        let ys = sh.y(fit, x_look);
        let y = ys - d;
        let xd = if back { -x_look } else { x_look };
        // The column's depth: a ramp out to the tube, and never closer to
        // the form than the clearance on the way down from the seam.
        let mut zmax = f64::NEG_INFINITY;
        let mut yy = ys;
        while yy > y {
            yy = (yy - 0.003).max(y);
            zmax = zmax.max(depth.depth(xd as f32, yy as f32, back) as f64 + clear);
        }
        let z = (zt * smoothstep(0.0, 0.18, d)).max(zmax).min(zt);
        let g = if zt > 1e-9 {
            (z / zt).clamp(0.0, 1.0)
        } else {
            1.0
        };
        let x = x_flat + (xt - x_flat) * g;
        if back {
            [-x, y, -z]
        } else {
            [x, y, z]
        }
    };
    let n = sewn.vertex_count;
    let mut x = vec![[f64::NAN; 3]; n];
    for (pi, back) in [(FRONT, false), (BACK, true)] {
        for (li, q) in sewn.panel_points[pi].iter().enumerate() {
            let g = sewn.panel_vertex[pi][li] as usize;
            if x[g][0].is_nan() {
                x[g] = body(q[0], q[1], back);
            }
        }
    }
    // The neckline goes round the form's neck at its pattern length, the
    // body near it following (before the sleeves, which hang from the
    // armholes).
    let neck_stretch = fit_neck(p, sewn, &mut x, torso, depth, sh.y_hps, fit.height_at(0.0) as f64);
    // Sleeves: each column of the sleeve runs straight from its cap point
    // on the armhole, out and down along the sleeve axis, the ring
    // narrowing from the armhole loop to the pattern's width.
    let bw = pat.bicep_half;
    let hw = p.cuff as f64 / 2.0;
    let cap = p.cap_height as f64;
    let lu = p.sleeve_length as f64 - cap;
    for (pi, side) in [(SLEEVE_R, 1.0f64), (SLEEVE_L, -1.0f64)] {
        let pts = &sewn.panel_points[pi];
        let pv = &sewn.panel_vertex[pi];
        let ep = &sewn.edge_points[pi];
        // The cap from BL to BR: cap_l reversed, then cap_r reversed.
        let mut capv: Vec<u32> = ep[3].iter().rev().copied().collect();
        capv.extend(ep[2].iter().rev().skip(1).copied());
        let cu: Vec<f64> = capv.iter().map(|&l| pts[l as usize][0]).collect();
        let cv: Vec<f64> = capv.iter().map(|&l| pts[l as usize][1]).collect();
        let cp: Vec<[f64; 3]> = capv.iter().map(|&l| x[pv[l as usize] as usize]).collect();
        if cp.iter().any(|q| q[0].is_nan()) {
            return Err(GarmentError::BadPattern(
                "a sleeve cap is not sewn to an armhole".into(),
            ));
        }
        let mut c = [0.0; 3];
        let mut lp = 0.0;
        for (i, q) in cp.iter().enumerate() {
            for k in 0..3 {
                c[k] += q[k] / cp.len() as f64;
            }
            if i > 0 {
                let r = cp[i - 1];
                lp +=
                    ((q[0] - r[0]).powi(2) + (q[1] - r[1]).powi(2) + (q[2] - r[2]).powi(2)).sqrt();
            }
        }
        let close = cp[cp.len() - 1];
        lp += ((close[0] - cp[0][0]).powi(2)
            + (close[1] - cp[0][1]).powi(2)
            + (close[2] - cp[0][2]).powi(2))
        .sqrt();
        // Along the form's arm on this side if it has one, else 40 degrees
        // down; the ring's centre moves onto the arm's axis over the cap.
        let arm = arms.iter().find(|a| a.side == side);
        let dir = match arm {
            Some(a) => a.dir,
            None => {
                let ang = 40f64.to_radians();
                [side * libm::cos(ang), -libm::sin(ang), 0.0]
            }
        };
        let onto_axis = |q: [f64; 3]| -> [f64; 3] {
            match arm {
                Some(a) => {
                    let t: f64 = (0..3).map(|k| (q[k] - a.point[k]) * a.dir[k]).sum();
                    [0, 1, 2].map(|k| a.point[k] + t * a.dir[k] - q[k])
                }
                None => [0.0; 3],
            }
        };
        let at = |uu: f64| -> (f64, [f64; 3]) {
            let i = cu.partition_point(|&v| v < uu).clamp(1, cu.len() - 1);
            let t = if cu[i] > cu[i - 1] {
                ((uu - cu[i - 1]) / (cu[i] - cu[i - 1])).clamp(0.0, 1.0)
            } else {
                0.0
            };
            let y = cv[i - 1] + (cv[i] - cv[i - 1]) * t;
            let q = [0, 1, 2].map(|k| cp[i - 1][k] + (cp[i][k] - cp[i - 1][k]) * t);
            (y, q)
        };
        for (li, q) in pts.iter().enumerate() {
            let g = pv[li] as usize;
            if !x[g][0].is_nan() {
                continue;
            }
            let (u, v) = (q[0], q[1]);
            let (uu, width) = if v >= lu {
                (u, 2.0 * bw)
            } else {
                let half_w = hw + (bw - hw) * v / lu;
                let t = ((u + half_w) / (2.0 * half_w)).clamp(0.0, 1.0);
                (-bw + 2.0 * bw * t, 2.0 * half_w)
            };
            let (capy, pc) = at(uu);
            let along = (capy - v).max(0.0);
            let blend = smoothstep(0.0, cap, along);
            let s = 1.0 + (width / lp - 1.0) * blend;
            let centre = [0, 1, 2].map(|k| c[k] + along * dir[k]);
            let off = onto_axis(centre);
            x[g] = [0, 1, 2].map(|k| centre[k] + blend * off[k] + s * (pc[k] - c[k]));
        }
    }
    if x.iter().any(|q| q.iter().any(|c| !c.is_finite())) {
        return Err(GarmentError::BadPattern("a vertex was not placed".into()));
    }
    Ok((x, neck_stretch))
}

/// Samples of the neck ring (around the 2 pi of the loop).
const NECK_RING_SAMPLES: usize = 360;
/// How far down the body the neckline's move fades out (m; at most 0.9 of
/// the shoulder seam).
const NECK_BLEND: f64 = 0.08;

/// Puts the neckline (front and back neck edges, one loop) on a ring round
/// the form at its pattern length, and moves the body near it with it.
///
/// The ring at side height `y` runs round the form's neck: at each angle
/// it drops below `y` as far as the pattern's neckline drops below the
/// shoulder line at that point of the loop, and sits `CLEAR` outside the
/// form along a horizontal ray from the neck's centre line. It is shorter
/// the higher it goes (the neck narrows); `y` is the lowest height from
/// the shoulder line (`y_lo`) up to just under the form's top (`y_top`)
/// where it is as long as the pattern, so its sides (the high shoulder
/// points, pinned) are where it meets the shoulder line. Returns the ring
/// length over the pattern's (1 unless no height fits; less than 1 when
/// the ring at the shoulder line is already shorter, a loose neckline).
fn fit_neck(
    p: &TshirtParams,
    sewn: &Sewn,
    x: &mut [[f64; 3]],
    torso: &ClothCollider,
    depth: &DepthMap,
    y_lo: f64,
    y_top: f64,
) -> f64 {
    const NECK: usize = 4;
    let hy = p.length as f64;
    let (fe, be) = (&sewn.edge_points[FRONT][NECK], &sewn.edge_points[BACK][NECK]);
    let gid = |pi: usize, l: u32| sewn.panel_vertex[pi][l as usize];
    // The loop: front from its +X end, then back from the front's end.
    let mut back: Vec<u32> = be.clone();
    if gid(BACK, back[0]) != gid(FRONT, fe[fe.len() - 1]) {
        back.reverse();
    }
    if gid(BACK, back[0]) != gid(FRONT, fe[fe.len() - 1])
        || gid(BACK, back[back.len() - 1]) != gid(FRONT, fe[0])
    {
        return 1.0;
    }
    // (global vertex, pattern arc from the loop's start, drop below the
    // shoulder line, angle)
    let mut lp = 0.0;
    let mut loop_v: Vec<(u32, f64, f64, f64)> = Vec::new();
    for (pi, pts, start) in [(FRONT, &fe[..], 0usize), (BACK, &back[..], 1usize)] {
        let pp = &sewn.panel_points[pi];
        let mut part = 0.0;
        let mut acc = vec![0.0];
        for w in pts.windows(2) {
            let (a, b) = (pp[w[0] as usize], pp[w[1] as usize]);
            part += ((a[0] - b[0]).powi(2) + (a[1] - b[1]).powi(2)).sqrt();
            acc.push(part);
        }
        let phi0 = if pi == FRONT { core::f64::consts::FRAC_PI_2 } else { -core::f64::consts::FRAC_PI_2 };
        for (i, &l) in pts.iter().enumerate().skip(start) {
            if pi == BACK && i == pts.len() - 1 {
                break;
            }
            let f = if part > 0.0 { acc[i] / part } else { 0.0 };
            let q = pp[l as usize];
            loop_v.push((gid(pi, l), lp + acc[i], (hy - q[1]).max(0.0), phi0 - core::f64::consts::PI * f));
        }
        lp += part;
    }
    if lp <= 0.0 || loop_v.len() < 4 {
        return 1.0;
    }
    // Drop at any angle (the loop's angles fall from pi/2 to -3pi/2).
    let drop_at = |phi: f64| -> f64 {
        let n = loop_v.len();
        for i in 0..n {
            let (a, b) = (loop_v[i], loop_v[(i + 1) % n]);
            let pb = if i + 1 == n { b.3 - 2.0 * core::f64::consts::PI } else { b.3 };
            if phi <= a.3 && phi >= pb {
                let t = if a.3 > pb { (a.3 - phi) / (a.3 - pb) } else { 0.0 };
                return a.2 + (b.2 - a.2) * t;
            }
        }
        loop_v[0].2
    };
    let ring = |ys: f64, k: f64| -> Vec<[f64; 3]> {
        let df = depth.depth(0.0, ys as f32, false);
        let db = depth.depth(0.0, ys as f32, true);
        let cz = if df.is_finite() && db.is_finite() { (df as f64 - db as f64) / 2.0 } else { 0.0 };
        (0..NECK_RING_SAMPLES)
            .map(|j| {
                let phi = core::f64::consts::FRAC_PI_2
                    - 2.0 * core::f64::consts::PI * j as f64 / NECK_RING_SAMPLES as f64;
                let y = ys - k * drop_at(phi);
                let dir = [libm::sin(phi), 0.0, libm::cos(phi)];
                let at = |t: f64| [dir[0] * t, y, cz + dir[2] * t];
                // March out until CLEAR outside the form.
                let mut t = 0.0;
                while t < 0.5 {
                    let q = at(t);
                    let sd = torso
                        .query([q[0] as f32, q[1] as f32, q[2] as f32], 0.5)
                        .map_or(1.0, |h| h.signed_distance as f64);
                    if sd >= CLEAR {
                        break;
                    }
                    t += ((CLEAR - sd) * 0.5).max(0.001);
                }
                at(t)
            })
            .collect()
    };
    let length = |r: &[[f64; 3]]| -> f64 {
        (0..r.len())
            .map(|i| {
                let (a, b) = (r[i], r[(i + 1) % r.len()]);
                ((a[0] - b[0]).powi(2) + (a[1] - b[1]).powi(2) + (a[2] - b[2]).powi(2)).sqrt()
            })
            .sum()
    };
    // First the neckline's drop below the shoulder line flattens (the
    // front and back ride up the neck, the high shoulder points staying on
    // the shoulder line); if even a level ring there is too long, it rises.
    let y_hi = (y_top - 0.01).max(y_lo);
    let fits = |ys: f64, k: f64| length(&ring(ys, k)) <= lp;
    let bisect = |mut lo: f64, mut hi: f64, too_long_at_lo: &dyn Fn(f64) -> bool| {
        for _ in 0..30 {
            let mid = 0.5 * (lo + hi);
            if too_long_at_lo(mid) {
                lo = mid;
            } else {
                hi = mid;
            }
        }
        hi
    };
    let (ys, k) = if fits(y_lo, 1.0) {
        (y_lo, 1.0)
    } else if fits(y_lo, 0.0) {
        // k from 1 down: the largest k that fits.
        let k = 1.0 - bisect(0.0, 1.0, &|t| !fits(y_lo, 1.0 - t));
        (y_lo, k)
    } else if fits(y_hi, 0.0) {
        (bisect(y_lo, y_hi, &|y| !fits(y, 0.0)), 0.0)
    } else {
        (y_hi, 0.0)
    };
    #[cfg(test)]
    if std::env::var_os("NECK_DEBUG").is_some() {
        println!("NECKFIT ys {ys:.4} (shoulder line {y_lo:.4}, top {y_top:.4}) drop kept {k:.3}");
    }
    let r = ring(ys, k);
    let lr = length(&r);
    // Arc along the ring.
    let mut acc = vec![0.0];
    for i in 1..=r.len() {
        let (a, b) = (r[i - 1], r[i % r.len()]);
        let d = ((a[0] - b[0]).powi(2) + (a[1] - b[1]).powi(2) + (a[2] - b[2]).powi(2)).sqrt();
        acc.push(acc[i - 1] + d);
    }
    let on_ring = |f: f64| -> [f64; 3] {
        let s = f * lr;
        let i = acc.partition_point(|&v| v < s).clamp(1, r.len());
        let t = if acc[i] > acc[i - 1] { (s - acc[i - 1]) / (acc[i] - acc[i - 1]) } else { 0.0 };
        let (a, b) = (r[i - 1], r[i % r.len()]);
        [0, 1, 2].map(|k| a[k] + (b[k] - a[k]) * t)
    };
    // The loop's moves, by welded vertex.
    let mut moved = vec![false; x.len()];
    let mut mv = vec![[0.0f64; 3]; x.len()];
    for &(g, s, _, _) in &loop_v {
        let q = on_ring(s / lp);
        let g = g as usize;
        mv[g] = [0, 1, 2].map(|k| q[k] - x[g][k]);
        moved[g] = true;
    }
    // The body near the neckline follows: per panel, inverse-distance
    // weights over its neck points (in its own pattern coordinates), the
    // move fading out over `blend` from the nearest.
    let seam = ((p.shoulder_width - p.neck_width) as f64 / 2.0).hypot(p.shoulder_drop as f64);
    let blend = NECK_BLEND.min(0.9 * seam);
    let mut out = x.to_vec();
    for &(g, _, _, _) in &loop_v {
        let g = g as usize;
        out[g] = [0, 1, 2].map(|k| x[g][k] + mv[g][k]);
    }
    let mut done = moved.clone();
    for (pi, pts) in [(FRONT, fe), (BACK, be)] {
        let pp = &sewn.panel_points[pi];
        let neck: Vec<([f64; 2], [f64; 3])> = pts
            .iter()
            .map(|&l| (pp[l as usize], mv[gid(pi, l) as usize]))
            .collect();
        for (l, q) in pp.iter().enumerate() {
            let g = sewn.panel_vertex[pi][l] as usize;
            if done[g] {
                continue;
            }
            done[g] = true;
            let mut dmin = f64::INFINITY;
            let (mut ws, mut acc) = (0.0, [0.0; 3]);
            for (c, m) in &neck {
                let d2 = (q[0] - c[0]).powi(2) + (q[1] - c[1]).powi(2);
                dmin = dmin.min(d2.sqrt());
                let w = 1.0 / (d2 + 1e-4);
                ws += w;
                for k in 0..3 {
                    acc[k] += w * m[k];
                }
            }
            let fade = 1.0 - smoothstep(0.0, blend, dmin);
            if fade > 0.0 && ws > 0.0 {
                out[g] = [0, 1, 2].map(|k| x[g][k] + fade * acc[k] / ws);
            }
        }
    }
    x.copy_from_slice(&out);
    (lr / lp).max(0.0)
}

/// The shoulder seams' vertices that rest on the form, and the high
/// shoulder points (the neckline's ends, on the neck ring).
fn pick_pins(sewn: &Sewn, x: &[[f64; 3]], fit: &FormFit) -> Vec<u32> {
    let mut pins = Vec::new();
    let neck = &sewn.edge_points[FRONT][4];
    for l in [neck[0], neck[neck.len() - 1]] {
        pins.push(sewn.panel_vertex[FRONT][l as usize]);
    }
    for e in [3usize, 5] {
        for &l in &sewn.edge_points[FRONT][e] {
            let g = sewn.panel_vertex[FRONT][l as usize];
            let q = x[g as usize];
            let on_form = q[1] - (fit.height_at(q[0] as f32) as f64) < 0.0075;
            if on_form {
                pins.push(g);
            }
        }
    }
    pins.sort_unstable();
    pins.dedup();
    pins
}

/// Gauss-Seidel relaxation of edge lengths towards the pattern, pins held,
/// the form pushing out to `clear`.
fn relax(
    x: &mut [[f64; 3]],
    edges: &[(u32, u32, f64)],
    pins: &[u32],
    cols: &[ClothCollider],
    clear: f64,
    iters: usize,
) {
    let mut fixed = vec![false; x.len()];
    for &p in pins {
        fixed[p as usize] = true;
    }
    // A point's signed distance changes at most as far as it moves, so a
    // point whose last distance was well beyond the clearance needs no new
    // query until it has moved that far: `slack` is that distance left,
    // `last` where it was measured.
    let mut slack = vec![-1.0f64; x.len()];
    let mut last = x.to_vec();
    let mut push = |x: &mut [[f64; 3]], fixed: &[bool]| {
        for (i, q) in x.iter_mut().enumerate() {
            if fixed[i] {
                continue;
            }
            let m = (q[0] - last[i][0]).powi(2)
                + (q[1] - last[i][1]).powi(2)
                + (q[2] - last[i][2]).powi(2);
            if slack[i] > 0.0 && m < slack[i] * slack[i] {
                continue;
            }
            // Within 5 cm: the shirt starts outside and a sweep moves a
            // point far less, so a point deeper inside is never missed.
            // Nothing within 5 cm: safe until it moves 4 cm.
            // Pushed out of one piece of the form, a point can land in
            // another (out of an arm into the torso): ask all of them
            // again until none pushes (at most 4 rounds).
            let mut sl = 0.04f64;
            for _ in 0..4 {
                let mut pushed = false;
                sl = 0.04;
                for col in cols {
                    let pf = [q[0] as f32, q[1] as f32, q[2] as f32];
                    if let Some(hit) = col.query(pf, 0.05) {
                        let sd = hit.signed_distance as f64;
                        if sd < clear {
                            for k in 0..3 {
                                q[k] = hit.point[k] as f64 + hit.normal[k] as f64 * clear;
                            }
                            pushed = true;
                            sl = 0.0;
                        } else {
                            sl = sl.min(sd - clear);
                        }
                    }
                }
                if !pushed {
                    break;
                }
            }
            slack[i] = sl;
            last[i] = *q;
        }
    };
    push(x, &fixed);
    for it in 0..iters {
        let fwd = it % 2 == 0;
        for k in 0..edges.len() {
            let (a, b, l) = edges[if fwd { k } else { edges.len() - 1 - k }];
            let (a, b) = (a as usize, b as usize);
            let (wa, wb) = (
                if fixed[a] { 0.0 } else { 1.0 },
                if fixed[b] { 0.0 } else { 1.0 },
            );
            if wa + wb == 0.0 {
                continue;
            }
            let d = [x[b][0] - x[a][0], x[b][1] - x[a][1], x[b][2] - x[a][2]];
            let len = (d[0] * d[0] + d[1] * d[1] + d[2] * d[2]).sqrt();
            if len <= 1e-12 {
                continue;
            }
            let c = (len - l) / len / (wa + wb);
            for k in 0..3 {
                x[a][k] += wa * c * d[k];
                x[b][k] -= wb * c * d[k];
            }
        }
        if it % 8 == 7 {
            push(x, &fixed);
        }
    }
    push(x, &fixed);
}

/// An arm of the form: one of its shells, and its axis.
struct Arm {
    /// +1 for the arm on the +X side, -1 for -X.
    side: f64,
    /// A point on the axis (the shell's centroid) and the unit direction
    /// out from the torso.
    point: [f64; 3],
    dir: [f64; 3],
}

type Shell = (Vec<Point3>, Vec<[u32; 3]>);

/// Most separate shells a form may have (after welding).
pub const MAX_FORM_SHELLS: usize = 64;

/// A form split into its shells (connected pieces, after vertices at the
/// same position are welded): the torso, the shell with the largest
/// bounding box, and every other shell. All of them collide; some of
/// the others may be arms ([`find_arms`]).
struct Shells {
    torso: Shell,
    others: Vec<Shell>,
    /// Which piece was taken for the torso, for errors: empty for a form
    /// of one piece, else e.g. " (the torso taken is the biggest of its 3
    /// pieces by bounding box, centred at (...))".
    torso_named: String,
}

impl Shells {
    fn split(pos: &[Point3], tris: &[[u32; 3]]) -> Result<Shells, GarmentError> {
        let n = pos.len();
        if tris.iter().flatten().any(|&v| v as usize >= n) {
            return Err(GarmentError::BadOption(
                "form",
                "has an index out of range".into(),
            ));
        }
        // Weld: a mesh split along its UV or normal seams (as glTF files
        // are) is one shell. -0.0 and 0.0 are the same place.
        let key = |q: &Point3| q.map(|c| (c + 0.0).to_bits());
        let mut first: std::collections::HashMap<[u32; 3], u32> = std::collections::HashMap::new();
        let weld: Vec<u32> = pos
            .iter()
            .enumerate()
            .map(|(i, q)| *first.entry(key(q)).or_insert(i as u32))
            .collect();
        let mut parent: Vec<u32> = (0..n as u32).collect();
        fn find(p: &mut [u32], mut a: u32) -> u32 {
            while p[a as usize] != a {
                p[a as usize] = p[p[a as usize] as usize];
                a = p[a as usize];
            }
            a
        }
        for t in tris {
            let r0 = find(&mut parent, weld[t[0] as usize]);
            for &v in &t[1..] {
                let r = find(&mut parent, weld[v as usize]);
                if r != r0 {
                    let (lo, hi) = (r.min(r0), r.max(r0));
                    parent[hi as usize] = lo;
                }
            }
        }
        // Group triangles by root, in order of first appearance.
        let mut slot: std::collections::HashMap<u32, usize> = std::collections::HashMap::new();
        let mut group: Vec<Vec<[u32; 3]>> = Vec::new();
        for t in tris {
            let r = find(&mut parent, weld[t[0] as usize]);
            let k = *slot.entry(r).or_insert_with(|| {
                group.push(Vec::new());
                group.len() - 1
            });
            group[k].push(t.map(|v| weld[v as usize]));
        }
        if group.is_empty() {
            return Err(GarmentError::BadOption("form", "has no triangles".into()));
        }
        if group.len() > MAX_FORM_SHELLS {
            return Err(GarmentError::BadOption(
                "form",
                format!(
                    "has {} separate pieces after welding vertices at the same position (at most {MAX_FORM_SHELLS}): weld it first (merge vertices closer than a fraction of a millimetre), or join its pieces",
                    group.len()
                ),
            ));
        }
        let compact = |ts: &[[u32; 3]]| -> Shell {
            let mut map: std::collections::HashMap<u32, u32> = std::collections::HashMap::new();
            let mut p = Vec::new();
            let t = ts
                .iter()
                .map(|t| {
                    t.map(|v| {
                        *map.entry(v).or_insert_with(|| {
                            p.push(pos[v as usize]);
                            p.len() as u32 - 1
                        })
                    })
                })
                .collect();
            (p, t)
        };
        let mut meshes: Vec<Shell> = group.iter().map(|g| compact(g)).collect();
        let vol = |m: &Shell| {
            let (lo, hi) = bbox(&m.0);
            (0..3).map(|k| (hi[k] - lo[k]) as f64).product::<f64>()
        };
        let mut ti = 0;
        for i in 1..meshes.len() {
            if vol(&meshes[i]) > vol(&meshes[ti]) {
                ti = i;
            }
        }
        let torso_named = if meshes.len() > 1 {
            let (lo, hi) = bbox(&meshes[ti].0);
            format!(
                " (the torso taken is the biggest of its {} pieces by bounding box, centred at ({:.3}, {:.3}, {:.3}))",
                meshes.len(),
                0.5 * (lo[0] + hi[0]),
                0.5 * (lo[1] + hi[1]),
                0.5 * (lo[2] + hi[2])
            )
        } else {
            String::new()
        };
        let torso = meshes.swap_remove(ti);
        Ok(Shells {
            torso,
            others: meshes,
            torso_named,
        })
    }
}

fn bbox(p: &[Point3]) -> ([f32; 3], [f32; 3]) {
    let mut lo = [f32::INFINITY; 3];
    let mut hi = [f32::NEG_INFINITY; 3];
    for q in p {
        for k in 0..3 {
            lo[k] = lo[k].min(q[k]);
            hi[k] = hi[k].max(q[k]);
        }
    }
    (lo, hi)
}

/// Sleeve direction without an arm: 40 degrees below horizontal.
const DEFAULT_SLEEVE_DEG: f64 = 40.0;

/// The arms among a form's other shells. A shell is an arm when:
/// - it has at least 16 vertices and is at least 6 cm across (corner to
///   corner of its bounding box), and its centre is at least 5 cm off the
///   centre line (that side's arm);
/// - its axis, pointing away from the torso, is more sideways than down
///   (at most 45 degrees below horizontal: a leg is not an arm);
/// - its end nearest the torso is inside it or within 6 cm of its surface, at
///   the height of the armhole (from 5 cm above the shoulder point to
///   5 cm below the underarm), and the shell overlaps that height.
///
/// The axis is the principal axis of the shell's surface (area-weighted)
/// when it is clearly longer than it is wide (variance at least 1.5 times
/// the next); else the default
/// sleeve direction. Axes are kept within 20 degrees above and 45 below
/// horizontal and 45 degrees forward or back. Two or more arms on one
/// side are refused, naming them.
fn find_arms(
    others: &[Shell],
    torso: &ClothCollider,
    fit: &FormFit,
    p: &TshirtParams,
) -> Result<Vec<Arm>, GarmentError> {
    let sh_x = p.shoulder_width as f64 / 2.0;
    let y_sh = fit.height_at(sh_x as f32) as f64;
    let y_hps = fit.height_at(p.neck_width / 2.0) as f64;
    let band = (
        y_hps - p.armhole_depth as f64 - 0.05,
        y_sh.max(y_hps) + 0.05,
    );
    let mut arms: Vec<(Arm, usize)> = Vec::new();
    for (si, m) in others.iter().enumerate() {
        let (lo, hi) = bbox(&m.0);
        let diag = (0..3)
            .map(|k| ((hi[k] - lo[k]) as f64).powi(2))
            .sum::<f64>()
            .sqrt();
        if m.0.len() < 16 || diag < 0.06 {
            continue;
        }
        // Centre and covariance of the surface (triangle centres weighted
        // by area), so the axis does not follow how the shell is meshed.
        let tri_c: Vec<([f64; 3], f64)> =
            m.1.iter()
                .map(|t| {
                    let [x, y, z] = t.map(|v| m.0[v as usize].map(|c| c as f64));
                    let (u, w) = (
                        [0, 1, 2].map(|j| y[j] - x[j]),
                        [0, 1, 2].map(|j| z[j] - x[j]),
                    );
                    let n = [
                        u[1] * w[2] - u[2] * w[1],
                        u[2] * w[0] - u[0] * w[2],
                        u[0] * w[1] - u[1] * w[0],
                    ];
                    (
                        [0, 1, 2].map(|j| (x[j] + y[j] + z[j]) / 3.0),
                        0.5 * (n[0] * n[0] + n[1] * n[1] + n[2] * n[2]).sqrt(),
                    )
                })
                .collect();
        let k: f64 = tri_c.iter().map(|t| t.1).sum();
        if k <= 0.0 {
            continue;
        }
        let c = [0, 1, 2].map(|j| tri_c.iter().map(|t| t.0[j] * t.1).sum::<f64>() / k);
        if c[0].abs() < 0.05 {
            continue;
        }
        let side = c[0].signum();
        if (hi[1] as f64) < band.0 || (lo[1] as f64) > band.1 {
            continue;
        }
        // Away from the torso: from its closest point to the centre.
        let cf = c.map(|x| x as f32);
        let out = match torso.query(cf, 10.0) {
            Some(h) => {
                let d = [0, 1, 2].map(|j| c[j] - h.point[j] as f64);
                let l = (d[0] * d[0] + d[1] * d[1] + d[2] * d[2]).sqrt();
                if l > 1e-9 {
                    d.map(|x| x / l)
                } else {
                    [side, 0.0, 0.0]
                }
            }
            None => [side, 0.0, 0.0],
        };
        let mut cov = [[0.0f64; 3]; 3];
        for (g, area) in &tri_c {
            let d = [0, 1, 2].map(|j| g[j] - c[j]);
            for a in 0..3 {
                for b in 0..3 {
                    cov[a][b] += area * d[a] * d[b] / k;
                }
            }
        }
        let power = |cov: &[[f64; 3]; 3], v0: [f64; 3]| -> ([f64; 3], f64) {
            let mut v = v0;
            let mut l = 0.0;
            for _ in 0..100 {
                let w = [0, 1, 2].map(|a| (0..3).map(|b| cov[a][b] * v[b]).sum::<f64>());
                l = (w[0] * w[0] + w[1] * w[1] + w[2] * w[2]).sqrt();
                if l <= 1e-30 {
                    return (v, 0.0);
                }
                v = w.map(|x| x / l);
            }
            (v, l)
        };
        let (v1, l1) = power(&cov, out);
        let mut cov2 = cov;
        for a in 0..3 {
            for b in 0..3 {
                cov2[a][b] -= l1 * v1[a] * v1[b];
            }
        }
        // Start the second off the first axis.
        let seed = if v1[1].abs() < 0.9 {
            [0.0, 1.0, 0.0]
        } else {
            [1.0, 0.0, 0.0]
        };
        let dd: f64 = (0..3).map(|j| seed[j] * v1[j]).sum();
        let (_, l2) = power(&cov2, [0, 1, 2].map(|j| seed[j] - dd * v1[j]));
        let a = DEFAULT_SLEEVE_DEG.to_radians();
        let mut v = if l1 >= 1.5 * l2 && l1 > 0.0 {
            let s: f64 = (0..3).map(|j| v1[j] * out[j]).sum();
            if s < 0.0 {
                v1.map(|x| -x)
            } else {
                v1
            }
        } else {
            [side * libm::cos(a), -libm::sin(a), 0.0]
        };
        // More sideways than down, and pointing to its own side.
        if v[0] * side <= 0.0 || -v[1] > v[0] * side {
            continue;
        }
        // The near end at the armhole, close to the torso.
        let near =
            m.0.iter()
                .min_by(|a, b| {
                    let ta: f64 = (0..3).map(|j| (a[j] as f64 - c[j]) * v[j]).sum();
                    let tb: f64 = (0..3).map(|j| (b[j] as f64 - c[j]) * v[j]).sum();
                    ta.total_cmp(&tb)
                })
                .copied()
                .unwrap_or(cf);
        // Inside the torso (a buried root) counts as close.
        let close = torso
            .query(near, 1.0)
            .is_some_and(|h| h.signed_distance <= 0.06);
        if !(band.0..=band.1).contains(&(near[1] as f64)) || !close {
            continue;
        }
        // Within the supported cone.
        let h = (v[0] * side).hypot(v[2]);
        let elev = libm::atan2(v[1], h).clamp(-45f64.to_radians(), 20f64.to_radians());
        let yaw = libm::atan2(v[2], v[0] * side).clamp(-45f64.to_radians(), 45f64.to_radians());
        v = [
            side * libm::cos(elev) * libm::cos(yaw),
            libm::sin(elev),
            libm::cos(elev) * libm::sin(yaw),
        ];
        arms.push((
            Arm {
                side,
                point: c,
                dir: v,
            },
            si,
        ));
    }
    for side in [1.0, -1.0] {
        let on: Vec<&(Arm, usize)> = arms.iter().filter(|a| a.0.side == side).collect();
        if on.len() > 1 {
            let list: Vec<String> = on
                .iter()
                .map(|(a, i)| {
                    format!(
                        "piece {} centred at ({:.3}, {:.3}, {:.3})",
                        i + 1,
                        a.point[0],
                        a.point[1],
                        a.point[2]
                    )
                })
                .collect();
            return Err(GarmentError::BadOption(
                "form",
                format!(
                    "has {} pieces that could each be the arm on the {} side ({}): join them or remove all but one",
                    on.len(),
                    if side > 0.0 { "+X" } else { "-X" },
                    list.join("; ")
                ),
            ));
        }
    }
    Ok(arms.into_iter().map(|a| a.0).collect())
}

/// Per-panel render data: pattern coordinates and the distance to each
/// panel's finished edges.
fn render_data(pat: &TshirtPattern, sewn: &Sewn) -> GarmentRender {
    let mut r = GarmentRender::default();
    let mut base = 0u32;
    for (pi, panel) in pat.panels.iter().enumerate() {
        let pts = &sewn.panel_points[pi];
        // Finished edges as polylines with arc lengths.
        let mut fin: Vec<(u8, Vec<[f64; 2]>, Vec<f64>)> = Vec::new();
        for (ei, e) in panel.edges.iter().enumerate() {
            if e.finish == Finish::Seam {
                continue;
            }
            let poly: Vec<[f64; 2]> = sewn.edge_points[pi][ei]
                .iter()
                .map(|&l| pts[l as usize])
                .collect();
            let mut acc = vec![0.0];
            for i in 1..poly.len() {
                acc.push(
                    acc[i - 1]
                        + ((poly[i][0] - poly[i - 1][0]).powi(2)
                            + (poly[i][1] - poly[i - 1][1]).powi(2))
                        .sqrt(),
                );
            }
            fin.push((e.finish.code(), poly, acc));
        }
        for (li, q) in pts.iter().enumerate() {
            r.source.push(sewn.panel_vertex[pi][li]);
            r.uv.push([q[0] as f32, q[1] as f32]);
            let mut best = (f64::INFINITY, 0u8, 0.0f64);
            for (code, poly, acc) in &fin {
                for i in 1..poly.len() {
                    let d = seg_dist(*q, poly[i - 1], poly[i]);
                    if d < best.0 {
                        let (a, b) = (poly[i - 1], poly[i]);
                        let (dx, dy) = (b[0] - a[0], b[1] - a[1]);
                        let l2 = dx * dx + dy * dy;
                        let t = if l2 > 0.0 {
                            (((q[0] - a[0]) * dx + (q[1] - a[1]) * dy) / l2).clamp(0.0, 1.0)
                        } else {
                            0.0
                        };
                        best = (d, *code, acc[i - 1] + (acc[i] - acc[i - 1]) * t);
                    }
                }
            }
            r.edge_distance.push(if best.0.is_finite() {
                best.0 as f32
            } else {
                1.0
            });
            r.edge_kind.push(best.1);
            r.edge_along.push(best.2 as f32);
        }
        for t in &sewn.panel_triangles[pi] {
            r.triangles.push(t.map(|v| v + base));
        }
        base += pts.len() as u32;
    }
    r
}

#[cfg(test)]
mod tests {
    use super::*;

    use super::super::{edge_counts, edge_report, Finish};

    fn seg_distance(segs: &[Seg], q: [f64; 2]) -> f64 {
        // Dense sampling of the true curve, then the closest chord.
        let mut best = f64::INFINITY;
        for s in segs {
            let n = 4096;
            let mut prev = s.at(0.0);
            for i in 1..=n {
                let cur = s.at(i as f64 / n as f64);
                best = best.min(crate::ops::garment::mesh2d::seg_dist(q, prev, cur));
                prev = cur;
            }
        }
        best
    }

    #[test]
    fn panel_borders_follow_the_outline() {
        let p = TshirtParams {
            target_vertices: 1500,
            ..Default::default()
        };
        let pat = tshirt_pattern(&p).unwrap();
        let sewn = super::super::sew_panels(&pat.panels, &pat.seams, 0.03).unwrap();
        for (pi, panel) in pat.panels.iter().enumerate() {
            let pts = &sewn.panel_points[pi];
            // Every border vertex is on its edge's curve (to well under a
            // micrometre: the cubics are flattened into 256 chords, then
            // sampled by arc length).
            for (ei, e) in panel.edges.iter().enumerate() {
                let ids = &sewn.edge_points[pi][ei];
                assert_eq!(
                    pts[ids[0] as usize],
                    e.segs[0].start(),
                    "{} {} start",
                    panel.name,
                    e.name
                );
                assert_eq!(
                    pts[*ids.last().unwrap() as usize],
                    e.segs[e.segs.len() - 1].end()
                );
                for &v in ids {
                    let d = seg_distance(&e.segs, pts[v as usize]);
                    assert!(
                        d < 2e-6,
                        "{} {}: vertex {v} is {d} m off the outline",
                        panel.name,
                        e.name
                    );
                }
            }
            // The panel's open edges are exactly its border, in order: no
            // vertex of the border is skipped and none is inside.
            let mut border: Vec<(u32, u32)> = Vec::new();
            for ids in &sewn.edge_points[pi] {
                for w in ids.windows(2) {
                    border.push((w[0].min(w[1]), w[0].max(w[1])));
                }
            }
            border.sort_unstable();
            let open: Vec<(u32, u32)> = edge_counts(&sewn.panel_triangles[pi])
                .into_iter()
                .filter(|e| e.1 == 1)
                .map(|e| e.0)
                .collect();
            assert_eq!(open, border, "{}", panel.name);
        }
    }

    #[test]
    fn seams_weld_and_only_finished_edges_stay_open() {
        for n in [3000, 6000, 12000, 20000] {
            let p = TshirtParams {
                target_vertices: n,
                ..Default::default()
            };
            let g = tshirt(&p, None).unwrap();
            let got = g.positions.len();
            assert!(
                (got as f64 / n as f64 - 1.0).abs() < 0.05,
                "{n}: {got} vertices"
            );
            assert!(g.positions.iter().all(|q| q.iter().all(|c| c.is_finite())));
            let (_, nonman) = edge_report(&g.triangles);
            assert_eq!(nonman, 0, "{n}");
            // Both sides of every seam are the same welded vertices.
            let sewn = &g.sewn;
            for s in &g.pattern.seams {
                let a: Vec<u32> = sewn.edge_points[s.a.0][s.a.1]
                    .iter()
                    .map(|&v| sewn.panel_vertex[s.a.0][v as usize])
                    .collect();
                let mut b: Vec<u32> = sewn.edge_points[s.b.0][s.b.1]
                    .iter()
                    .map(|&v| sewn.panel_vertex[s.b.0][v as usize])
                    .collect();
                b.reverse();
                assert_eq!(a, b, "{n}: seam {:?}", s);
            }
            // Open edges are the neckline, hem and cuffs only.
            let mut finished: Vec<(u32, u32)> = Vec::new();
            for (pi, panel) in g.pattern.panels.iter().enumerate() {
                for (ei, e) in panel.edges.iter().enumerate() {
                    if e.finish == Finish::Seam {
                        continue;
                    }
                    for w in sewn.edge_points[pi][ei].windows(2) {
                        let (a, b) = (
                            sewn.panel_vertex[pi][w[0] as usize],
                            sewn.panel_vertex[pi][w[1] as usize],
                        );
                        finished.push((a.min(b), a.max(b)));
                    }
                }
            }
            finished.sort_unstable();
            let open: Vec<(u32, u32)> = edge_counts(&g.triangles)
                .into_iter()
                .filter(|e| e.1 == 1)
                .map(|e| e.0)
                .collect();
            assert_eq!(open, finished, "{n}");
            // As a half-edge mesh: every triangle kept, one vertex per welded vertex.
            let idx: Vec<u32> = g.triangles.iter().flatten().copied().collect();
            let m = crate::mesh::Mesh::from_triangles(&g.positions, &idx).unwrap();
            assert_eq!(m.num_faces(), g.triangles.len(), "{n}");
            assert!(g.p95_strain < 0.06, "{n}: p95 strain {}", g.p95_strain);
            assert!(!g.pins.is_empty());
        }
    }

    /// Open-edge loops of a welded mesh.
    fn boundary_loops(tris: &[[u32; 3]]) -> usize {
        let open: Vec<(u32, u32)> = edge_counts(tris)
            .into_iter()
            .filter(|e| e.1 == 1)
            .map(|e| e.0)
            .collect();
        let n = open.iter().map(|e| e.1 as usize + 1).max().unwrap_or(0);
        let mut parent: Vec<usize> = (0..n).collect();
        fn root(p: &mut [usize], mut a: usize) -> usize {
            while p[a] != a {
                p[a] = p[p[a]];
                a = p[a];
            }
            a
        }
        for &(a, b) in &open {
            let (ra, rb) = (root(&mut parent, a as usize), root(&mut parent, b as usize));
            parent[ra.max(rb)] = ra.min(rb);
        }
        let mut roots: Vec<usize> = open
            .iter()
            .map(|e| root(&mut parent, e.0 as usize))
            .collect();
        roots.sort_unstable();
        roots.dedup();
        roots.len()
    }

    /// Seeded sweep over the whole option space: every set `validate`
    /// accepts either sews (one manifold piece with exactly four openings:
    /// hem, neck, two cuffs) or is refused as a bad option naming its
    /// field, never as a pattern or meshing failure.
    #[test]
    fn every_valid_option_set_sews_or_names_its_field() {
        let n: usize = std::env::var("GARMENT_SWEEP_N")
            .ok()
            .and_then(|s| s.parse().ok())
            .unwrap_or(160);
        let mut s = 0x2545_f491_4f6c_dd1du64;
        let mut rnd = |lo: f64, hi: f64| {
            s ^= s << 13;
            s ^= s >> 7;
            s ^= s << 17;
            (lo + (hi - lo) * ((s >> 11) as f64 / (1u64 << 53) as f64)) as f32
        };
        let (mut sewn, mut refused, mut invalid) = (0, 0, 0);
        let (mut crossed, mut crossing_pairs) = (0usize, 0usize);
        let mut by_field: Vec<(&str, usize)> = Vec::new();
        let mut bad = Vec::new();
        for i in 0..n {
            let mut p = TshirtParams {
                chest: rnd(0.4, 2.5),
                length: rnd(0.2, 1.5),
                sleeve_length: rnd(0.04, 0.9),
                cuff: rnd(0.12, 1.0),
                neck_width: rnd(0.06, 0.4),
                neck_depth: rnd(0.005, 0.3),
                back_neck_depth: rnd(0.005, 0.15),
                shoulder_width: rnd(0.15, 1.0),
                shoulder_drop: rnd(0.0, 0.15),
                armhole_depth: rnd(0.08, 0.6),
                cap_height: rnd(0.02, 0.25),
                target_vertices: rnd(500.0, 2000.0) as u32,
                ..Default::default()
            };
            // Most random sets fail the cross checks; derive the rest from
            // the chest so the sweep reaches the valid space.
            p.shoulder_width = (p.chest / 2.0 - 0.04) * rnd(0.4, 1.0);
            p.neck_width = (p.shoulder_width - 0.06).max(0.06) * rnd(0.3, 1.0);
            p.armhole_depth = rnd(
                (p.shoulder_drop + 0.06) as f64,
                (p.length - 0.06).max(p.shoulder_drop + 0.07) as f64,
            );
            p.neck_depth = rnd(0.005, p.armhole_depth.min(0.3) as f64);
            p.back_neck_depth = rnd(0.005, (p.neck_depth.max(0.02) * 1.5).min(0.15) as f64);
            p.cap_height = rnd(0.02, (p.sleeve_length - 0.02).clamp(0.02, 0.25) as f64);
            p.fit = [Fit::Boxy, Fit::Regular, Fit::Slim][(rnd(0.0, 2.999) as usize).min(2)];
            if p.validate().is_err() {
                invalid += 1;
                continue;
            }
            match tshirt(&p, None) {
                Err(GarmentError::BadOption(f, _)) => {
                    refused += 1;
                    match by_field.iter_mut().find(|x| x.0 == f) {
                        Some(x) => x.1 += 1,
                        None => by_field.push((f, 1)),
                    }
                }
                Err(e) => bad.push(format!("#{i} {e} {p:?}")),
                Ok(g) => {
                    crossed += usize::from(g.crossings > 0);
                    crossing_pairs += g.crossings;
                    let (_, nonman) = edge_report(&g.triangles);
                    let loops = boundary_loops(&g.triangles);
                    let finite = g.positions.iter().flatten().all(|c| c.is_finite());
                    if nonman != 0 || loops != 4 || !finite || g.pins.is_empty() {
                        bad.push(format!(
                            "#{i} nonmanifold {nonman} loops {loops} finite {finite} pins {} {p:?}",
                            g.pins.len()
                        ));
                    }
                    sewn += 1;
                }
            }
        }
        eprintln!(
            "garment sweep: {n} sets, {invalid} invalid, {refused} refused by field {by_field:?}, {sewn} sewn, {} bad, {crossed} with {crossing_pairs} crossing pairs left",
            bad.len()
        );
        // The bound is measured on the default 160 sets; a longer sweep
        // (GARMENT_SWEEP_N) only reports its count.
        if n == 160 {
            assert!(
                crossed <= SWEEP_CROSSED_MAX,
                "{crossed} shirts cross themselves ({crossing_pairs} pairs)"
            );
        }
        assert!(bad.is_empty(), "{}", bad.join("\n"));
        assert!(
            sewn > (n - invalid) / 3,
            "only {sewn} of {} valid sets sewed",
            n - invalid
        );
    }

    #[test]
    fn neck_and_armhole_handles_stay_off_the_centre_line() {
        // The review's case: a deep, narrow neck with a big drop.
        let p = TshirtParams {
            chest: 0.94901836,
            length: 0.58990854,
            sleeve_length: 0.62765855,
            cuff: 0.122318216,
            neck_width: 0.1084788,
            neck_depth: 0.29666936,
            back_neck_depth: 0.116172224,
            shoulder_width: 0.23919351,
            shoulder_drop: 0.11341803,
            armhole_depth: 0.4279716,
            cap_height: 0.04619125,
            target_vertices: 1880,
            ..Default::default()
        };
        // The pattern as given is sound; on the built-in form its chest is
        // too small (at least 1.01 m), so it sews with only the chest raised.
        tshirt_pattern(&p).unwrap();
        let p = TshirtParams { chest: 1.04, ..p };
        let g = tshirt(&p, None).unwrap();
        assert_eq!(edge_report(&g.triangles).1, 0);
        // A cap too tall for its armhole names cap_height.
        let p = TshirtParams {
            chest: 1.2462804,
            length: 0.39554828,
            sleeve_length: 0.597937,
            cuff: 0.4721338,
            neck_width: 0.25300145,
            neck_depth: 0.11979033,
            back_neck_depth: 0.102486484,
            shoulder_width: 0.5598527,
            shoulder_drop: 0.0783621,
            armhole_depth: 0.31432217,
            cap_height: 0.2485562,
            target_vertices: 1702,
            ..Default::default()
        };
        assert!(matches!(
            tshirt(&p, None),
            Err(GarmentError::BadOption("cap_height", _))
        ));
        let p = TshirtParams {
            neck_depth: 0.01,
            back_neck_depth: 0.1,
            ..Default::default()
        };
        assert!(matches!(
            p.validate(),
            Err(GarmentError::BadOption("back_neck_depth", _))
        ));
    }

    /// The default shirt's positions hash the same natively and in wasm
    /// (web/test/cloth.test.mjs, `GARMENT_HASH`): the placement's
    /// trigonometry is libm's. Re-pin both together, only on purpose.
    #[test]
    fn garment_hash_is_pinned() {
        let g = tshirt(
            &TshirtParams {
                target_vertices: 1500,
                ..Default::default()
            },
            None,
        )
        .unwrap();
        let mut h = 0xcbf2_9ce4_8422_2325u64;
        for q in &g.positions {
            for c in q {
                for b in c.to_bits().to_le_bytes() {
                    h = (h ^ b as u64).wrapping_mul(0x100_0000_01b3);
                }
            }
        }
        if std::env::var_os("MESHFORGE_PRINT_HASHES").is_some() {
            println!("GARMENT_HASH {h:016x}");
        }
        assert_eq!(format!("{h:016x}"), GARMENT_HASH);
    }

    const GARMENT_HASH: &str = "23a83a99c5366092";

    #[test]
    fn sleeves_hang_on_the_arm_stubs_with_ease() {
        let (fp, ft) = crate::ops::garment::dress_form_with_arms(48);
        let shells = Shells::split(&fp, &ft).unwrap();
        assert_eq!(shells.others.len(), 2);
        let torso =
            ClothCollider::from_triangles(shells.torso.0.clone(), shells.torso.1.clone()).unwrap();
        let fit = FormFit::measure(&shells.torso.0).unwrap();
        let arms = find_arms(&shells.others, &torso, &fit, &TshirtParams::default()).unwrap();
        assert_eq!(arms.len(), 2);
        for a in &arms {
            // The axis slopes down about ARM_ANGLE_DEG.
            let down = (-a.dir[1]).asin().to_degrees();
            assert!(
                (down - crate::ops::garment::ARM_ANGLE_DEG).abs() < 2.0,
                "{down}"
            );
        }
        let g = tshirt(
            &TshirtParams {
                target_vertices: 3000,
                ..Default::default()
            },
            None,
        )
        .unwrap();
        assert!(g.p95_strain < 0.06, "p95 {}", g.p95_strain);
        // No vertex inside the torso, and every vertex but the pins at
        // least most of the clearance off it (pushed out of an arm, a
        // point must not end up in the torso).
        let pinned: std::collections::HashSet<u32> = g.pins.iter().copied().collect();
        for (v, q) in g.positions.iter().enumerate() {
            if let Some(h) = torso.query(*q, 0.05) {
                // A pin holds the shirt on the shoulder where it was
                // placed: at most a millimetre in.
                let floor = if pinned.contains(&(v as u32)) {
                    -0.001
                } else {
                    0.0
                };
                assert!(
                    h.signed_distance > floor,
                    "vertex {v} inside the torso by {}",
                    -h.signed_distance
                );
                if !pinned.contains(&(v as u32)) {
                    assert!(
                        h.signed_distance as f64 > 0.75 * CLEAR,
                        "vertex {v} only {} off the torso",
                        h.signed_distance
                    );
                }
            }
        }
        // No sleeve vertex inside an arm, and the sleeve sits around it:
        // the mean distance of sleeve vertices over the stub is a little
        // ease, not a gap.
        let cols: Vec<ClothCollider> = shells
            .others
            .iter()
            .map(|m| ClothCollider::from_triangles(m.0.clone(), m.1.clone()).unwrap())
            .collect();
        let mut near = Vec::new();
        for (pi, pv) in g.sewn.panel_vertex.iter().enumerate() {
            if pi != SLEEVE_R && pi != SLEEVE_L {
                continue;
            }
            for &v in pv {
                let q = g.positions[v as usize];
                for c in &cols {
                    if let Some(h) = c.query(q, 0.05) {
                        assert!(
                            h.signed_distance > 0.0,
                            "sleeve vertex {v} inside an arm by {}",
                            -h.signed_distance
                        );
                        near.push(h.signed_distance);
                    }
                }
            }
        }
        assert!(near.len() > 100, "{}", near.len());
        let mean = near.iter().sum::<f32>() / near.len() as f32;
        assert!(mean > 0.003 && mean < 0.03, "mean clearance {mean}");
    }

    /// A stub of the built-in form's kind (a tapered capsule 20 cm long)
    /// turned to point `deg` degrees above +X (in the XY plane) and moved
    /// so its root sits at `at`.
    fn stub(deg: f64, at: [f64; 3]) -> Shell {
        let (p, t) = crate::ops::garment::dress_form_arm(1.0, 12);
        let root = [0.13, crate::ops::garment::FORM_BASE as f64 + 0.465, 0.0];
        let r = (deg + crate::ops::garment::ARM_ANGLE_DEG).to_radians();
        let (c, s) = (r.cos(), r.sin());
        let p = p
            .iter()
            .map(|q| {
                let d = [
                    q[0] as f64 - root[0],
                    q[1] as f64 - root[1],
                    q[2] as f64 - root[2],
                ];
                [
                    (at[0] + c * d[0] - s * d[1]) as f32,
                    (at[1] + s * d[0] + c * d[1]) as f32,
                    (at[2] + d[2]) as f32,
                ]
            })
            .collect();
        (p, t)
    }

    fn join(parts: &[Shell]) -> Shell {
        let mut out: Shell = (Vec::new(), Vec::new());
        for (p, t) in parts {
            let b = out.0.len() as u32;
            out.0.extend_from_slice(p);
            out.1.extend(t.iter().map(|t| t.map(|v| v + b)));
        }
        out
    }

    #[test]
    fn legs_heads_and_buttons_collide_but_are_not_arms() {
        let base = crate::ops::garment::FORM_BASE as f64;
        let form = crate::ops::garment::dress_form_with_arms(48);
        let (top, _) = (
            FormFit::measure(&crate::ops::garment::dress_form(48).0)
                .unwrap()
                .top as f64,
            0,
        );
        // Legs straight down under the torso, a head on top, a button on
        // the chest (a small piece, 8 vertices).
        let leg_l = stub(-90.0, [0.09, base - 0.01, 0.0]);
        let leg_r = stub(-90.0, [-0.09, base - 0.01, 0.0]);
        // Pointing straight up, its axis turned towards +X is no arm.
        let head = stub(90.0, [0.0, top + 0.03, 0.0]);
        let button: Shell = (
            vec![
                [0.0, 1.2, 0.16],
                [0.01, 1.2, 0.16],
                [0.0, 1.21, 0.16],
                [0.0, 1.2, 0.17],
            ],
            vec![[0, 2, 1], [0, 1, 3], [0, 3, 2], [1, 2, 3]],
        );
        let all = join(&[form.clone(), leg_l, leg_r, head, button]);
        let shells = Shells::split(&all.0, &all.1).unwrap();
        assert_eq!(shells.others.len(), 6);
        assert_eq!(
            shells.torso.0.len(),
            crate::ops::garment::dress_form(48).0.len()
        );
        let torso =
            ClothCollider::from_triangles(shells.torso.0.clone(), shells.torso.1.clone()).unwrap();
        let fit = FormFit::measure(&shells.torso.0).unwrap();
        let arms = find_arms(&shells.others, &torso, &fit, &TshirtParams::default()).unwrap();
        assert_eq!(arms.len(), 2);
        assert!(
            arms.iter().all(|a| a.point[1] > base + 0.3),
            "{:?}",
            arms.iter().map(|a| a.point).collect::<Vec<_>>()
        );
        // The legs alone (no arms): none of them is taken for an arm.
        let legs_only = join(&[
            crate::ops::garment::dress_form(48),
            stub(-90.0, [0.09, base - 0.01, 0.0]),
        ]);
        let shells = Shells::split(&legs_only.0, &legs_only.1).unwrap();
        assert!(
            find_arms(&shells.others, &torso, &fit, &TshirtParams::default())
                .unwrap()
                .is_empty()
        );
        // The shirt sews on the full form and collides with every piece.
        let p = TshirtParams {
            target_vertices: 1500,
            ..Default::default()
        };
        let g = tshirt(&p, Some((&all.0, &all.1))).unwrap();
        assert_eq!(edge_report(&g.triangles).1, 0);
    }

    #[test]
    fn two_arms_on_one_side_are_refused_by_name() {
        let base = crate::ops::garment::FORM_BASE as f64;
        let form = crate::ops::garment::dress_form_with_arms(48);
        let extra = stub(0.0, [0.14, base + 0.43, 0.06]);
        let all = join(&[form, extra]);
        let e = tshirt(
            &TshirtParams {
                target_vertices: 800,
                ..Default::default()
            },
            Some((&all.0, &all.1)),
        )
        .unwrap_err();
        match e {
            GarmentError::BadOption("form", m) => {
                assert!(m.contains("+X side") && m.contains("piece"), "{m}")
            }
            e => panic!("{e}"),
        }
    }

    #[test]
    fn a_form_whose_biggest_piece_is_no_torso_names_it() {
        // A flat board bigger (by bounding box) than the torso, beside it:
        // taken for the torso, it cannot be measured, and the error says
        // which piece it took.
        let form = crate::ops::garment::dress_form_with_arms(48);
        let (lo, hi) = ([2.0f32, 0.0, -1.0], [4.0f32, 0.02, 1.0]);
        let corner = |i: u32| [0, 1, 2].map(|k| if i >> k & 1 == 1 { hi[k] } else { lo[k] });
        // Corners by bits (x, y, z); faces wound outwards.
        let quads = [[0, 4, 6, 2], [1, 3, 7, 5], [0, 1, 5, 4], [2, 6, 7, 3], [0, 2, 3, 1], [4, 5, 7, 6]];
        let board: Shell = (
            (0..8).map(corner).collect(),
            quads.iter().flat_map(|q| [[q[0], q[1], q[2]], [q[0], q[2], q[3]]]).collect(),
        );
        let all = join(&[form, board]);
        let e = tshirt(&TshirtParams { target_vertices: 800, ..Default::default() }, Some((&all.0, &all.1))).unwrap_err();
        match e {
            GarmentError::BadOption("form", m) => {
                assert!(m.contains("biggest of its 4 pieces") && m.contains("centred at (3.000, 0.010, 0.000)"), "{m}")
            }
            e => panic!("{e}"),
        }
    }

    #[test]
    fn a_seam_split_form_welds_to_the_same_shirt() {
        // Every triangle its own three vertices (as a glTF file split at
        // every edge would be): welded back, the same form and the same shirt.
        let (fp, ft) = crate::ops::garment::dress_form_with_arms(48);
        let sp: Vec<Point3> = ft.iter().flat_map(|t| t.map(|v| fp[v as usize])).collect();
        let st: Vec<[u32; 3]> = (0..ft.len() as u32)
            .map(|i| [3 * i, 3 * i + 1, 3 * i + 2])
            .collect();
        let shells = Shells::split(&sp, &st).unwrap();
        assert_eq!(shells.others.len(), 2);
        let p = TshirtParams {
            target_vertices: 1500,
            ..Default::default()
        };
        let a = tshirt(&p, None).unwrap();
        let b = tshirt(&p, Some((&sp, &st))).unwrap();
        assert_eq!(a.positions, b.positions);
        // Too many pieces: weld it first.
        let mut many = (fp.clone(), ft.clone());
        for i in 0..70 {
            let b = many.0.len() as u32;
            let x = 2.0 + i as f32 * 0.1;
            many.0.extend([
                [x, 0.0, 0.0],
                [x + 0.01, 0.0, 0.0],
                [x, 0.01, 0.0],
                [x, 0.0, 0.01],
            ]);
            many.1.extend([
                [b, b + 2, b + 1],
                [b, b + 1, b + 3],
                [b, b + 3, b + 2],
                [b + 1, b + 2, b + 3],
            ]);
        }
        match tshirt(&p, Some((&many.0, &many.1))) {
            Err(GarmentError::BadOption("form", m)) => assert!(m.contains("weld it first"), "{m}"),
            r => panic!("{:?}", r.map(|_| ())),
        }
    }

    #[test]
    fn arm_axes_point_away_from_the_torso() {
        // An arm hanging nearly straight down beside the torso (more down
        // than sideways) is no arm; one level with the shoulder points out.
        let base = crate::ops::garment::FORM_BASE as f64;
        let torso_m = crate::ops::garment::dress_form(48);
        let torso = ClothCollider::from_triangles(torso_m.0.clone(), torso_m.1.clone()).unwrap();
        let fit = FormFit::measure(&torso_m.0).unwrap();
        let p = TshirtParams::default();
        let down = stub(-75.0, [0.17, base + 0.45, 0.0]);
        assert!(find_arms(&[down], &torso, &fit, &p).unwrap().is_empty());
        let level = stub(0.0, [0.15, base + 0.45, 0.0]);
        let a = find_arms(&[level], &torso, &fit, &p).unwrap();
        assert_eq!(a.len(), 1);
        assert!(a[0].dir[0] > 0.95, "{:?}", a[0].dir);
        // A ball by the shoulder has no long axis: the default direction.
        let ball: Shell = {
            let (p, t) = crate::ops::garment::dress_form_arm(1.0, 12);
            let c = [0.2f32, base as f32 + 0.44, 0.0];
            // squash the capsule into a ball around c
            let n = p.len() as f32;
            let m = [0, 1, 2].map(|k| p.iter().map(|q| q[k]).sum::<f32>() / n);
            let p = p
                .iter()
                .map(|q| {
                    let d = [q[0] - m[0], q[1] - m[1], q[2] - m[2]];
                    let l = (d[0] * d[0] + d[1] * d[1] + d[2] * d[2]).sqrt().max(1e-6);
                    [
                        c[0] + 0.045 * d[0] / l,
                        c[1] + 0.045 * d[1] / l,
                        c[2] + 0.045 * d[2] / l,
                    ]
                })
                .collect();
            (p, t)
        };
        let a = find_arms(&[ball], &torso, &fit, &p).unwrap();
        assert_eq!(a.len(), 1);
        let deg = (-a[0].dir[1]).asin().to_degrees();
        assert!((deg - DEFAULT_SLEEVE_DEG).abs() < 1e-6, "{deg}");
    }

    #[test]
    fn fit_takes_in_the_waist_and_keeps_the_shirt_sound() {
        // Mean distance from the Y axis of the shirt's vertices around the
        // form's waist, per fit, and the side profile with no bump.
        let (fp, ft) = crate::ops::garment::dress_form(48);
        let fit_m = FormFit::measure(&fp).unwrap();
        let depth = DepthMap::new(&fp, &ft);
        let mut ring = Vec::new();
        let mut bumps = Vec::new();
        // The default chest leaves the form little room: slim is clamped
        // to what clears it (about regular's inset).
        let tight = form_waist(
            &TshirtParams {
                fit: Fit::Slim,
                ..Default::default()
            },
            &fit_m,
            &depth,
        );
        assert!(
            tight.inset > 0.01 && tight.inset < Fit::Slim.waist_inset(),
            "{tight:?}"
        );
        // The shirt says how far it came in, and warns that it is less
        // than asked.
        let g = tshirt(
            &TshirtParams {
                fit: Fit::Slim,
                target_vertices: 1500,
                ..Default::default()
            },
            None,
        )
        .unwrap();
        assert!((g.waist_inset as f64 - tight.inset).abs() < 1e-6, "{}", g.waist_inset);
        let w = g.warnings();
        assert!(w.len() == 1 && w[0].contains("not the 3.0 cm asked"), "{w:?}");
        // With 8 cm more chest there is room for all of it.
        for fit in [Fit::Boxy, Fit::Regular, Fit::Slim] {
            let p = TshirtParams {
                target_vertices: 3000,
                chest: 1.12,
                fit,
                ..Default::default()
            };
            let wst = form_waist(&p, &fit_m, &depth);
            let hy = p.length as f64;
            let v_ua = hy - p.armhole_depth as f64;
            if fit == Fit::Boxy {
                assert_eq!(wst, Waist::default());
            } else {
                // At the form's narrowest, at least the span under the
                // underarm, and in by at most the fit's inset.
                assert!(
                    wst.y >= 0.02 && wst.y <= v_ua - WAIST_MIN_SPAN + 1e-9,
                    "{wst:?}"
                );
                assert!((wst.inset - fit.waist_inset()).abs() < 1e-12, "{wst:?}");
                let y0 = hps_y(&p, &fit_m) - hy;
                let at = |v: f64| depth.section((y0 + v) as f32).unwrap().0;
                let mut v = 0.02;
                while v <= v_ua - WAIST_MIN_SPAN {
                    assert!(at(wst.y) <= at(v), "{v} narrower than the waist {}", wst.y);
                    v += 0.005;
                }
            }
            // tshirt_pattern uses the built-in form's waist too.
            let pat = tshirt_pattern(&p).unwrap();
            let pts = super::super::sample(&pat.panels[FRONT].edges[1].segs, 256);
            let w = p.chest as f64 / 4.0;
            let min_x = pts.iter().map(|q| q[0]).fold(f64::MAX, f64::min);
            assert!((w - min_x - wst.inset).abs() < 1e-3, "{fit:?} {min_x}");
            let g = tshirt(&p, None).unwrap();
            assert_eq!(edge_report(&g.triangles).1, 0);
            assert!(g.p95_strain < 0.06, "{fit:?} p95 {}", g.p95_strain);
            // The full inset, reported, and no warning.
            assert!((g.waist_inset as f64 - wst.inset).abs() < 1e-6, "{fit:?} {}", g.waist_inset);
            assert!(g.warnings().is_empty(), "{fit:?} {:?}", g.warnings());
            let wy = (hps_y(&p, &fit_m) - hy + wst.y.max(0.2)) as f32;
            let r: Vec<f32> = g
                .positions
                .iter()
                .filter(|q| (q[1] - wy).abs() < 0.02)
                .map(|q| (q[0] * q[0] + q[2] * q[2]).sqrt())
                .collect();
            ring.push(r.iter().sum::<f32>() / r.len() as f32);
            // The side profile (widest |x| per 1 cm row, hem + 2 cm to
            // underarm - 3 cm): down to the waist and up again, no bump
            // (a rise of more than 2 mm followed by a fall).
            let ymin = g.positions.iter().map(|q| q[1]).fold(f32::MAX, f32::min);
            let top = (hps_y(&p, &fit_m) - p.armhole_depth as f64 - 0.03) as f32;
            let mut prof = Vec::new();
            let mut y = ymin + 0.02;
            while y < top {
                let x = g
                    .positions
                    .iter()
                    .filter(|q| (q[1] - y).abs() < 0.005 && q[0] > 0.0)
                    .map(|q| q[0])
                    .fold(0.0f32, f32::max);
                prof.push(x);
                y += 0.01;
            }
            // Smoothed over 3 rows; the bump is the largest rise above a
            // running low that is followed by a fall below it again.
            let sm: Vec<f32> = (1..prof.len() - 1)
                .map(|i| (prof[i - 1] + prof[i] + prof[i + 1]) / 3.0)
                .collect();
            let mut bump = 0.0f32;
            for i in 0..sm.len() {
                for j in i + 1..sm.len() {
                    for k in j + 1..sm.len() {
                        if sm[k] <= sm[i] {
                            bump = bump.max(sm[j] - sm[i]);
                        }
                    }
                }
            }
            bumps.push(bump);
            eprintln!(
                "FIT {fit:?} waist {wst:?} ring {:.4} p95 {:.4} bump {bump:.4} profile {:?}",
                ring[ring.len() - 1],
                g.p95_strain,
                sm
            );
        }
        assert!(ring[0] > ring[1] && ring[1] > ring[2], "{ring:?}");
        // No bump beyond the straight shirt's own drape (+ 2 mm).
        assert!(
            bumps[1] <= bumps[0] + 0.002 && bumps[2] <= bumps[0] + 0.002,
            "{bumps:?}"
        );
    }

    #[test]
    fn same_options_same_bits() {
        let p = TshirtParams {
            target_vertices: 2000,
            chest: 1.1,
            ..Default::default()
        };
        let a = tshirt(&p, None).unwrap();
        let b = tshirt(&p, None).unwrap();
        let bits = |g: &Garment| {
            g.positions
                .iter()
                .flat_map(|q| q.map(f32::to_bits))
                .collect::<Vec<u32>>()
        };
        assert_eq!(bits(&a), bits(&b));
        assert_eq!(a.triangles, b.triangles);
        assert_eq!(a.pins, b.pins);
        assert_eq!(a.render.uv, b.render.uv);
    }

    #[test]
    fn bad_sizes_are_refused() {
        let bad = [
            TshirtParams {
                chest: 0.1,
                ..Default::default()
            },
            TshirtParams {
                shoulder_width: 0.6,
                ..Default::default()
            },
            TshirtParams {
                target_vertices: 10,
                ..Default::default()
            },
            TshirtParams {
                cap_height: f32::NAN,
                ..Default::default()
            },
        ];
        for p in bad {
            assert!(matches!(tshirt(&p, None), Err(GarmentError::BadOption(..))));
        }
    }

    /// Shirts of the option sweep (160 sets on the built-in form) that
    /// still cross themselves after the creases are opened: the measured
    /// count on the default 160 sets (28 of 54 sewn, 42,882 pairs, most
    /// on extreme sizes), held
    /// so it cannot grow. The goal is 0.
    const SWEEP_CROSSED_MAX: usize = 28;

    /// A torso that is not the built-in form: a capsule squashed to an
    /// ellipse (no arms).
    fn capsule_torso() -> Shell {
        let m = crate::Mesh::capsule(0.15, 0.75, 48, 12);
        let mut pos = Vec::new();
        let mut map = vec![u32::MAX; m.vertex_slots()];
        for v in m.vertices() {
            map[v.index()] = pos.len() as u32;
            let q = m.positions()[v.index()];
            pos.push([q[0] * 1.15, q[1] + 1.15, q[2] * 0.8]);
        }
        let tris = m
            .to_triangles()
            .into_iter()
            .map(|t| t.map(|i| map[i as usize]))
            .collect();
        (pos, tris)
    }

    fn forms() -> [(&'static str, Shell); 3] {
        [
            ("armless", crate::ops::garment::dress_form(48)),
            ("arms", crate::ops::garment::dress_form_with_arms(48)),
            ("capsule", capsule_torso()),
        ]
    }

    #[test]
    fn the_default_shirt_does_not_cross_itself_on_any_form() {
        for (name, f) in forms() {
            let g = tshirt(&TshirtParams::default(), Some((&f.0, &f.1))).unwrap();
            let c = crate::ops::cloth::crossings_triangles(&g.positions, &g.triangles);
            assert_eq!((g.crossings, c.len()), (0, 0), "{name}: {c:?}");
            assert!(g.warnings().is_empty(), "{name}: {:?}", g.warnings());
            // Hem and cuffs (by pattern length: two cuffs, the neck, the
            // hem) as long as their pattern within 1 %, and within 0.5 % of
            // the shirt with its creases left as they were (measured: at
            // most 0.32 %, a cuff on the capsule).
            let (loops, _) = sizes(&g);
            NO_UNTANGLE.with(|c| c.set(true));
            let g0 = tshirt(&TshirtParams::default(), Some((&f.0, &f.1))).unwrap();
            NO_UNTANGLE.with(|c| c.set(false));
            let (loops0, _) = sizes(&g0);
            assert_eq!(loops.len(), 4, "{name}: {loops:?}");
            for k in [0, 1, 3] {
                assert!(
                    (loops[k].1 - 1.0).abs() < 0.01,
                    "{name}: loop {k} {:?}",
                    loops[k]
                );
                assert!(
                    (loops[k].1 / loops0[k].1 - 1.0).abs() < 0.005,
                    "{name}: loop {k} {:?} was {:?}",
                    loops[k],
                    loops0[k]
                );
            }
        }
    }

    /// Each boundary loop's length on the shirt over its pattern length
    /// (hem, neck, two cuffs), and the mean signed edge strain.
    fn sizes(g: &Garment) -> (Vec<(f64, f64)>, f64) {
        sizes_at(&g.sewn, &g.triangles, &g.positions)
    }

    /// [`sizes`] for any positions on a sewn shirt.
    fn sizes_at(sw: &Sewn, triangles: &[[u32; 3]], positions: &[Point3]) -> (Vec<(f64, f64)>, f64) {
        struct G<'a> {
            triangles: &'a [[u32; 3]],
            positions: &'a [Point3],
        }
        let g = G { triangles, positions };
        let mut rest: std::collections::BTreeMap<(u32, u32), f64> = Default::default();
        let mut uses: std::collections::BTreeMap<(u32, u32), usize> = Default::default();
        for (pi, tris) in sw.panel_triangles.iter().enumerate() {
            for t in tris {
                for k in 0..3 {
                    let (la, lb) = (t[k], t[(k + 1) % 3]);
                    let (a, b) = (
                        sw.panel_vertex[pi][la as usize],
                        sw.panel_vertex[pi][lb as usize],
                    );
                    let (pa, pb) = (
                        sw.panel_points[pi][la as usize],
                        sw.panel_points[pi][lb as usize],
                    );
                    rest.entry((a.min(b), a.max(b)))
                        .or_insert(((pa[0] - pb[0]).powi(2) + (pa[1] - pb[1]).powi(2)).sqrt());
                }
            }
        }
        for t in g.triangles {
            for k in 0..3 {
                let (a, b) = (t[k], t[(k + 1) % 3]);
                *uses.entry((a.min(b), a.max(b))).or_default() += 1;
            }
        }
        let len = |a: u32, b: u32| {
            let (p, q) = (g.positions[a as usize], g.positions[b as usize]);
            (((p[0] - q[0]) as f64).powi(2)
                + ((p[1] - q[1]) as f64).powi(2)
                + ((p[2] - q[2]) as f64).powi(2))
            .sqrt()
        };
        let mut signed = 0.0;
        for (&(a, b), &l) in &rest {
            signed += len(a, b) / l - 1.0;
        }
        signed /= rest.len() as f64;
        // Boundary loops: walk the edges used once.
        let open: Vec<(u32, u32)> = uses.iter().filter(|e| *e.1 == 1).map(|e| *e.0).collect();
        let mut next: std::collections::BTreeMap<u32, Vec<u32>> = Default::default();
        for &(a, b) in &open {
            next.entry(a).or_default().push(b);
            next.entry(b).or_default().push(a);
        }
        let mut seen: std::collections::BTreeSet<(u32, u32)> = Default::default();
        let mut ratios = Vec::new();
        for &(a0, b0) in &open {
            if seen.contains(&(a0, b0)) {
                continue;
            }
            let (mut l3, mut lp) = (0.0, 0.0);
            let (mut a, mut b) = (a0, b0);
            loop {
                let key = (a.min(b), a.max(b));
                if !seen.insert(key) {
                    break;
                }
                l3 += len(a, b);
                lp += rest[&key];
                let nb = next[&b]
                    .iter()
                    .copied()
                    .find(|&c| c != a && !seen.contains(&(b.min(c), b.max(c))));
                match nb {
                    Some(c) => {
                        a = b;
                        b = c;
                    }
                    None => break,
                }
            }
            ratios.push((lp, l3 / lp));
        }
        ratios.sort_by(|a, b| a.0.total_cmp(&b.0));
        (ratios, signed)
    }

    /// Before and after opening the creases, per form: crossings, time,
    /// strain and sizes. Run with --ignored --nocapture.
    #[test]
    #[ignore = "measurements: crossings, time, strain and sizes before and after"]
    fn crossings_before_and_after() {
        for (name, f) in forms() {
            for off in [true, false] {
                NO_UNTANGLE.with(|c| c.set(off));
                let t0 = std::time::Instant::now();
                let g = tshirt(&TshirtParams::default(), Some((&f.0, &f.1))).unwrap();
                let ms = t0.elapsed().as_secs_f64() * 1e3;
                let (loops, signed) = sizes(&g);
                eprintln!(
                    "MEASURE {name} {}: crossings {}, tshirt {ms:.0} ms, p95 strain {:.4}, max {:.4}, mean signed strain {:+.4}, loops/pattern {:?}",
                    if off { "before" } else { "after" },
                    g.crossings,
                    g.p95_strain,
                    g.max_strain,
                    signed,
                    loops.iter().map(|r| format!("{:.3} m: {:.4}", r.0, r.1)).collect::<Vec<_>>()
                );
            }
        }
        NO_UNTANGLE.with(|c| c.set(false));
    }

    /// Random valid sets on the three forms: how many shirts still cross.
    #[test]
    #[ignore = "measurements: crossings over the option space"]
    fn crossings_over_the_option_space() {
        let n: usize = std::env::var("PROBE_N")
            .ok()
            .and_then(|s| s.parse().ok())
            .unwrap_or(40);
        let mut s = 0x2545_f491_4f6c_dd1du64;
        let mut rnd = |lo: f64, hi: f64| {
            s ^= s << 13;
            s ^= s >> 7;
            s ^= s << 17;
            (lo + (hi - lo) * ((s >> 11) as f64 / (1u64 << 53) as f64)) as f32
        };
        let mut sets = vec![
            TshirtParams::default(),
            TshirtParams {
                chest: 1.12,
                fit: Fit::Slim,
                ..Default::default()
            },
        ];
        while sets.len() < n {
            let mut p = TshirtParams {
                chest: rnd(0.8, 1.4),
                length: rnd(0.4, 0.8),
                sleeve_length: rnd(0.08, 0.6),
                cuff: rnd(0.22, 0.45),
                shoulder_drop: rnd(0.02, 0.07),
                cap_height: rnd(0.04, 0.14),
                target_vertices: rnd(1500.0, 6000.0) as u32,
                ..Default::default()
            };
            p.shoulder_width = (p.chest / 2.0 - 0.04) * rnd(0.6, 0.9);
            p.neck_width = (p.shoulder_width - 0.06).max(0.06) * rnd(0.4, 0.6);
            p.armhole_depth = rnd(0.18, 0.28);
            p.cap_height = p.cap_height.min(p.sleeve_length - 0.02);
            p.fit = [Fit::Boxy, Fit::Regular, Fit::Slim][(rnd(0.0, 2.999) as usize).min(2)];
            if p.validate().is_ok() {
                sets.push(p);
            }
        }
        for (name, f) in forms() {
            NO_UNTANGLE.with(|c| c.set(true));
            // (crossings, p95 strain, loop sizes) per set.
            type Probe = (usize, f32, Vec<(f64, f64)>);
            let before: Vec<Option<Probe>> = sets
                .iter()
                .map(|p| {
                    tshirt(p, Some((&f.0, &f.1)))
                        .ok()
                        .map(|g| (g.crossings, g.p95_strain, sizes(&g).0))
                })
                .collect();
            let (c0, n0): (usize, usize) = before
                .iter()
                .flatten()
                .fold((0, 0), |a, b| (a.0 + b.0, a.1 + usize::from(b.0 > 0)));
            eprintln!(
                "OPTIONS {name} before: {} sewn, {n0} cross ({c0} pairs)",
                before.iter().flatten().count()
            );
            {
                NO_UNTANGLE.with(|c| c.set(false));
                let (mut crossed, mut pairs, mut ms, mut p95, mut dloop, mut dp95) =
                    (0, 0, 0.0, Vec::new(), 0.0f64, 0.0f32);
                for (p, bf) in sets.iter().zip(&before) {
                    let t0 = std::time::Instant::now();
                    let Ok(g) = tshirt(p, Some((&f.0, &f.1))) else {
                        continue;
                    };
                    ms += t0.elapsed().as_secs_f64() * 1e3;
                    crossed += usize::from(g.crossings > 0);
                    pairs += g.crossings;
                    p95.push(g.p95_strain);
                    if let Some((_, bp95, bl)) = bf {
                        let al = sizes(&g).0;
                        for (x, y) in bl.iter().zip(&al) {
                            dloop = dloop.max((y.1 / x.1 - 1.0).abs());
                        }
                        dp95 = dp95.max(g.p95_strain - bp95);
                    }
                }
                p95.sort_by(f32::total_cmp);
                eprintln!(
                    "OPTIONS {name} after: {crossed} cross ({pairs} pairs), {:.0} ms per shirt, median p95 {:.4}, worst p95 rise {dp95:.4}, worst loop change {dloop:.4}",
                    ms / sets.len() as f64,
                    p95.get(p95.len() / 2).copied().unwrap_or(0.0)
                );
            }
        }
        NO_UNTANGLE.with(|c| c.set(false));
    }

    /// Writes form + shirt GLBs before and after opening the creases, for
    /// stills: `STILLS_DIR=<dir> cargo test ... -- --ignored write_crossing_stills`.
    /// Where the neck loop's length comes from: its ratio to the pattern
    /// after placement, after the coarse relax (with and without the form
    /// pushing out), and on the finished shirt, per form and neck width.
    #[test]
    #[ignore = "probe: prints NECK lines"]
    fn neck_loop_stages() {
        for (name, f) in forms() {
            for nw in [0.17f32, 0.19, 0.21] {
                let p = TshirtParams { neck_width: nw, ..Default::default() };
                if p.validate().is_err() {
                    continue;
                }
                let shells = Shells::split(&f.0, &f.1).unwrap();
                let (fpos, ftris) = (&shells.torso.0[..], &shells.torso.1[..]);
                let fit = FormFit::measure(fpos).unwrap();
                let torso = ClothCollider::from_triangles(fpos.to_vec(), ftris.to_vec()).unwrap();
                let arms = find_arms(&shells.others, &torso, &fit, &p).unwrap();
                let mut cols = vec![torso];
                for m in &shells.others {
                    if let Some(c) = ClothCollider::from_triangles(m.0.clone(), m.1.clone()) {
                        cols.push(c);
                    }
                }
                let depth = DepthMap::new(fpos, ftris);
                let waist = form_waist(&p, &fit, &depth);
                let pat = pattern_at(&p, waist).unwrap();
                let level = Level::new(&p, &pat, p.target_vertices.min(COARSE_VERTICES)).unwrap();
                let tris = &level.sewn.triangles;
                let neck = |x: &[[f64; 3]]| sizes_at(&level.sewn, tris, &super::super::to_points(x)).0[2];
                let placed = place(&p, &pat, &level.sewn, &fit, &depth, &arms, &cols[0]).unwrap().0;
                let pins = pick_pins(&level.sewn, &placed, &fit);
                let mut with = placed.clone();
                relax(&mut with, &level.edges, &pins, &cols, CLEAR, COARSE_ITERATIONS);
                let mut without = placed.clone();
                relax(&mut without, &level.edges, &pins, &[], CLEAR, COARSE_ITERATIONS);
                let mut form_free = placed.clone();
                relax(&mut form_free, &level.edges, &[], &cols, CLEAR, COARSE_ITERATIONS);
                let mut long = placed.clone();
                relax(&mut long, &level.edges, &pins, &cols, CLEAR, COARSE_ITERATIONS * 8);
                println!("NECK2 {name} neck_width {nw}: relaxed form no pins {:.4}, relaxed 8x iterations {:.4}, neck_stretch {:.4}", neck(&form_free).1, neck(&long).1, tshirt(&p, Some((&f.0, &f.1))).unwrap().neck_stretch);
                let mut free = placed.clone();
                relax(&mut free, &level.edges, &[], &[], CLEAR, COARSE_ITERATIONS);
                let g = tshirt(&p, Some((&f.0, &f.1))).unwrap();
                let fin = sizes(&g).0[2];
                // Neck vertices: their height above the form's silhouette
                // at their half-width (how the opening sits on the form).
                let hps = hps_y(&p, &fit);
                if nw == 0.17 {
                    // The finished neck loop's vertices (boundary, near the
                    // top, inside the shoulders) and the form's girth (convex
                    // hull of a 1 cm slice, x-z) at heights through them.
                    let mut uses: std::collections::BTreeMap<(u32, u32), usize> = Default::default();
                    for t in &g.triangles {
                        for k in 0..3 {
                            let (a, b) = (t[k], t[(k + 1) % 3]);
                            *uses.entry((a.min(b), a.max(b))).or_default() += 1;
                        }
                    }
                    let mut nv: Vec<Point3> = uses
                        .iter()
                        .filter(|e| *e.1 == 1)
                        .flat_map(|e| [e.0 .0, e.0 .1])
                        .map(|v| g.positions[v as usize])
                        .filter(|q| q[1] as f64 > hps - 0.12 && q[0].abs() < 0.12)
                        .collect();
                    nv.sort_by(|a, b| a[1].total_cmp(&b[1]));
                    nv.dedup();
                    let (y0, y1) = (nv[0][1], nv[nv.len() - 1][1]);
                    let zf = nv.iter().map(|q| q[2]).fold(f32::MIN, f32::max);
                    let zb = nv.iter().map(|q| q[2]).fold(f32::MAX, f32::min);
                    let xw = nv.iter().map(|q| q[0].abs()).fold(0.0f32, f32::max);
                    println!("NECKV {name}: {} verts, y {y0:.3}..{y1:.3}, z front {zf:.3} back {zb:.3}, half-width {xw:.3}", nv.len());
                    let girth = |y: f32| {
                        let mut pts: Vec<[f64; 2]> = f
                            .0
                            .iter()
                            .filter(|q| (q[1] - y).abs() < 0.005 && q[0].abs() < 0.2)
                            .map(|q| [q[0] as f64, q[2] as f64])
                            .collect();
                        pts.sort_by(|a, b| a[0].total_cmp(&b[0]).then(a[1].total_cmp(&b[1])));
                        if pts.len() < 3 {
                            return 0.0;
                        }
                        let cross = |o: [f64; 2], a: [f64; 2], b: [f64; 2]| (a[0] - o[0]) * (b[1] - o[1]) - (a[1] - o[1]) * (b[0] - o[0]);
                        let mut h: Vec<[f64; 2]> = Vec::new();
                        for pass in 0..2 {
                            let start = h.len();
                            let it: Vec<[f64; 2]> = if pass == 0 { pts.clone() } else { pts.iter().rev().copied().collect() };
                            for q in it {
                                while h.len() >= start + 2 && cross(h[h.len() - 2], h[h.len() - 1], q) <= 0.0 {
                                    h.pop();
                                }
                                h.push(q);
                            }
                            h.pop();
                        }
                        (0..h.len()).map(|i| { let (a, b) = (h[i], h[(i + 1) % h.len()]); ((a[0]-b[0]).powi(2) + (a[1]-b[1]).powi(2)).sqrt() }).sum::<f64>()
                    };
                    let mut row = String::new();
                    let mut y = (y0 * 100.0).floor() / 100.0;
                    while y <= y1 + 0.03 {
                        row += &format!(" {y:.2}:{:.3}", girth(y));
                        y += 0.01;
                    }
                    println!("GIRTH {name}:{row}");
                }
                println!(
                    "NECK {name} neck_width {nw}: pattern {:.4} m, placed {:.4}, relaxed {:.4}, relaxed no form {:.4}, relaxed no form no pins {:.4}, shirt {:.4}; pins {}, hps_y {hps:.4}, form top {:.4}",
                    fin.0,
                    neck(&placed).1,
                    neck(&with).1,
                    neck(&without).1,
                    neck(&free).1,
                    fin.1,
                    pins.len(),
                    fit.height_at(0.0),
                );
            }
        }
    }

    /// Neck loop of the finished shirt over the neckline sizes.
    #[test]
    #[ignore = "probe: prints NECKGRID lines"]
    fn neck_loop_grid() {
        for (name, f) in forms() {
            for nw in [0.17f32, 0.19, 0.21, 0.23, 0.25] {
                for nd in [0.03f32, 0.05, 0.075] {
                    for bd in [0.02f32] {
                        let p = TshirtParams { neck_width: nw, neck_depth: nd, back_neck_depth: bd, ..Default::default() };
                        if p.validate().is_err() {
                            continue;
                        }
                        let Ok(g) = tshirt(&p, Some((&f.0, &f.1))) else { continue };
                        let l = sizes(&g).0[2];
                        println!("NECKGRID {name} w {nw} front {nd} back {bd}: pattern {:.4} m shirt {:.4} m ratio {:.4} crossings {}", l.0, l.0 * l.1, l.1, g.crossings);
                    }
                }
            }
        }
    }

    #[cfg(feature = "gltf")]
    #[test]
    #[ignore = "writes GLB files for stills"]
    fn write_crossing_stills() {
        let Ok(dir) = std::env::var("STILLS_DIR") else {
            return;
        };
        let mesh = |p: &[Point3], t: &[[u32; 3]]| {
            let idx: Vec<u32> = t.iter().flatten().copied().collect();
            crate::Mesh::from_triangles(p, &idx).unwrap()
        };
        for (name, f) in forms() {
            for off in [true, false] {
                NO_UNTANGLE.with(|c| c.set(off));
                let g = tshirt(&TshirtParams::default(), Some((&f.0, &f.1))).unwrap();
                let mut scene = crate::Scene::new();
                scene.add_object("form", mesh(&f.0, &f.1), None);
                scene.add_object("shirt", mesh(&g.positions, &g.triangles), None);
                let tag = if off { "before" } else { "after" };
                std::fs::write(
                    format!("{dir}/shirt_{name}_{tag}_{}x.glb", g.crossings),
                    crate::io::gltf::export_glb(&scene).unwrap(),
                )
                .unwrap();
            }
        }
        NO_UNTANGLE.with(|c| c.set(false));
    }
}
