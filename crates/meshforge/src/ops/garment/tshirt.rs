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
    /// Side seams 1.5 cm in at the waist (6 cm off the waist all round).
    Regular,
    /// Side seams 3 cm in at the waist (12 cm all round).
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

impl Garment {
    /// A warning when the shirt starts strained (p95 strain over
    /// [`STRAIN_WARNING`]: its sizes do not suit the form), else `None`.
    pub fn fit_warning(&self) -> Option<String> {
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

/// The right side seam of a body panel, hem to underarm `ua`: straight for
/// [`Fit::Boxy`]; else in by the fit's inset at the waist (about 33 cm below
/// the shoulder line, kept within the side) and out again by 60 % of it
/// at the hem, with vertical tangents at the hem, the waist and the
/// underarm so the curve runs on smoothly.
fn side_seam(p: &TshirtParams, ua: [f64; 2]) -> Vec<Seg> {
    let d = p.fit.waist_inset();
    let w = ua[0];
    if d == 0.0 {
        return vec![Seg::Line([w, 0.0], ua)];
    }
    let hy = p.length as f64;
    let wy = (hy - 0.33).clamp(0.3 * ua[1], 0.7 * ua[1]);
    let hem = [w - 0.4 * d, 0.0];
    let waist = [w - d, wy];
    let (k1, k2) = (0.4 * wy, 0.4 * (ua[1] - wy));
    vec![
        Seg::Cubic(hem, [hem[0], k1], [waist[0], wy - k1], waist),
        Seg::Cubic(waist, [waist[0], wy + k2], [w, ua[1] - k2], ua),
    ]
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
fn body_panel(name: &str, p: &TshirtParams, neck_depth: f64) -> Panel {
    let w = p.chest as f64 / 4.0;
    let (nw, sw, hy) = (
        p.neck_width as f64 / 2.0,
        p.shoulder_width as f64 / 2.0,
        p.length as f64,
    );
    let drop = p.shoulder_drop as f64;
    let ua = [w, hy - p.armhole_depth as f64];
    let side = side_seam(p, ua);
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

/// The T-shirt's pattern; see [`TshirtPattern`].
pub fn tshirt_pattern(p: &TshirtParams) -> Result<TshirtPattern, GarmentError> {
    p.validate()?;
    let front = body_panel("front", p, p.neck_depth as f64);
    let back = body_panel("back", p, p.back_neck_depth as f64);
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
    let pat = tshirt_pattern(p)?;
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
            "is empty, flat, or too small to measure (it needs a torso reaching 6 cm below its shoulders)".into(),
        ))?;
    let mut colliders = vec![ClothCollider::from_triangles(fpos.to_vec(), ftris.to_vec())
        .ok_or_else(|| GarmentError::BadOption("form", "has no triangles".into()))?];
    for a in &shells.arms {
        if let Some(c) = ClothCollider::from_triangles(a.mesh.0.clone(), a.mesh.1.clone()) {
            colliders.push(c);
        }
    }
    let collider = &colliders[..];

    let depth = DepthMap::new(fpos, ftris);
    // Two levels: a coarse shirt is placed and relaxed thoroughly, then
    // the target mesh takes its shape (interpolated in pattern space, so
    // every resolution gets the same shirt) and relaxes briefly.
    let coarse_n = p.target_vertices.min(COARSE_VERTICES);
    let mut level = Level::new(p, &pat, coarse_n)?;
    let placed = place(p, &pat, &level.sewn, &fit, &depth, &shells.arms)?;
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
    if p.target_vertices > coarse_n {
        let fine = Level::new(p, &pat, p.target_vertices)?;
        let mut xf = transfer(&level, &x, &fine)?;
        let pins_f = pick_pins(&fine.sewn, &xf, &fit);
        relax(
            &mut xf,
            &fine.edges,
            &pins_f,
            collider,
            CLEAR,
            FINE_ITERATIONS,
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
    })
}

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
) -> Result<Vec<[f64; 3]>, GarmentError> {
    let w = p.chest as f64 / 4.0;
    let (nw, sw, hy, drop) = (
        p.neck_width as f64 / 2.0,
        p.shoulder_width as f64 / 2.0,
        p.length as f64,
        p.shoulder_drop as f64,
    );
    // The body tube: an ellipse with the form's proportions (plus
    // clearance), as long around as the chest.
    let (fa, fb) = (fit.half_width as f64 + 0.012, fit.half_depth as f64 + 0.01);
    let ratio = fb / fa;
    const N: usize = 720;
    let perim = |a: f64| -> f64 {
        let mut s = 0.0;
        let mut prev = [0.0, a * ratio];
        for k in 1..=N {
            let th = k as f64 / N as f64 * std::f64::consts::TAU;
            let q = [a * libm::sin(th), a * ratio * libm::cos(th)];
            s += ((q[0] - prev[0]).powi(2) + (q[1] - prev[1]).powi(2)).sqrt();
            prev = q;
        }
        s
    };
    let a = p.chest as f64 / perim(1.0);
    let b = a * ratio;
    if a < fa || b < fb {
        return Err(GarmentError::BadOption(
            "chest",
            format!("is too small for this form: at least {:.3} m", perim(fa)),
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
    let side_pts = super::sample(&side_seam(p, [w, hy - p.armhole_depth as f64]), 256);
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
    Ok(x)
}

/// The shoulder seams' vertices that rest on the form.
fn pick_pins(sewn: &Sewn, x: &[[f64; 3]], fit: &FormFit) -> Vec<u32> {
    let mut pins = Vec::new();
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
            let mut sl = 0.04f64;
            for col in cols {
                let pf = [q[0] as f32, q[1] as f32, q[2] as f32];
                if let Some(hit) = col.query(pf, 0.05) {
                    let sd = hit.signed_distance as f64;
                    if sd < clear {
                        for k in 0..3 {
                            q[k] = hit.point[k] as f64 + hit.normal[k] as f64 * clear;
                        }
                        sl = 0.0;
                    } else {
                        sl = sl.min(sd - clear);
                    }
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

/// An arm of the form: its own closed shell, and its axis.
struct Arm {
    /// +1 for the arm on the +X side, -1 for -X.
    side: f64,
    /// A point on the axis (the shell's centroid) and the unit direction
    /// out from the torso.
    point: [f64; 3],
    dir: [f64; 3],
    mesh: (Vec<Point3>, Vec<[u32; 3]>),
}

/// A form split into its closed shells: the torso (the shell with the
/// most vertices) and arms (shells whose centre is off to one side).
struct Shells {
    torso: (Vec<Point3>, Vec<[u32; 3]>),
    arms: Vec<Arm>,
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
        let mut parent: Vec<u32> = (0..n as u32).collect();
        fn find(p: &mut [u32], mut a: u32) -> u32 {
            while p[a as usize] != a {
                p[a as usize] = p[p[a as usize] as usize];
                a = p[a as usize];
            }
            a
        }
        for t in tris {
            let r0 = find(&mut parent, t[0]);
            for &v in &t[1..] {
                let r = find(&mut parent, v);
                if r != r0 {
                    let (lo, hi) = (r.min(r0), r.max(r0));
                    parent[hi as usize] = lo;
                }
            }
        }
        // Group triangles by root, in order of first appearance.
        let mut roots: Vec<u32> = Vec::new();
        let mut group: Vec<Vec<[u32; 3]>> = Vec::new();
        for t in tris {
            let r = find(&mut parent, t[0]);
            let k = match roots.iter().position(|&x| x == r) {
                Some(k) => k,
                None => {
                    roots.push(r);
                    group.push(Vec::new());
                    roots.len() - 1
                }
            };
            group[k].push(*t);
        }
        let compact = |ts: &[[u32; 3]]| -> (Vec<Point3>, Vec<[u32; 3]>) {
            let mut map = vec![u32::MAX; n];
            let mut p = Vec::new();
            let t = ts
                .iter()
                .map(|t| {
                    t.map(|v| {
                        if map[v as usize] == u32::MAX {
                            map[v as usize] = p.len() as u32;
                            p.push(pos[v as usize]);
                        }
                        map[v as usize]
                    })
                })
                .collect();
            (p, t)
        };
        let meshes: Vec<(Vec<Point3>, Vec<[u32; 3]>)> = group.iter().map(|g| compact(g)).collect();
        let Some(ti) = (0..meshes.len()).max_by_key(|&i| (meshes[i].0.len(), usize::MAX - i))
        else {
            return Err(GarmentError::BadOption("form", "has no triangles".into()));
        };
        let mut arms: Vec<Arm> = Vec::new();
        for (i, m) in meshes.iter().enumerate() {
            if i == ti {
                continue;
            }
            let k = m.0.len() as f64;
            let c = [0, 1, 2].map(|j| m.0.iter().map(|q| q[j] as f64).sum::<f64>() / k);
            if c[0].abs() < 0.05 {
                continue;
            }
            // Principal axis (power iteration on the covariance).
            let mut cov = [[0.0f64; 3]; 3];
            for q in &m.0 {
                let d = [0, 1, 2].map(|j| q[j] as f64 - c[j]);
                for a in 0..3 {
                    for b in 0..3 {
                        cov[a][b] += d[a] * d[b];
                    }
                }
            }
            let side = c[0].signum();
            let mut v = [side, 0.0, 0.0];
            for _ in 0..50 {
                let w = [0, 1, 2].map(|a| (0..3).map(|b| cov[a][b] * v[b]).sum::<f64>());
                let l = (w[0] * w[0] + w[1] * w[1] + w[2] * w[2]).sqrt();
                if l <= 0.0 {
                    break;
                }
                v = w.map(|x| x / l);
            }
            if v[0] * side < 0.0 {
                v = v.map(|x| -x);
            }
            if arms.iter().any(|a| a.side == side) {
                continue;
            }
            arms.push(Arm {
                side,
                point: c,
                dir: v,
                mesh: m.clone(),
            });
        }
        Ok(Shells {
            torso: meshes[ti].clone(),
            arms,
        })
    }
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
            "garment sweep: {n} sets, {invalid} invalid, {refused} refused by field {by_field:?}, {sewn} sewn, {} bad",
            bad.len()
        );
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

    const GARMENT_HASH: &str = "a7fd4bc70da0ea34";

    #[test]
    fn sleeves_hang_on_the_arm_stubs_with_ease() {
        let (fp, ft) = crate::ops::garment::dress_form_with_arms(48);
        let shells = Shells::split(&fp, &ft).unwrap();
        assert_eq!(shells.arms.len(), 2);
        for a in &shells.arms {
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
        // No sleeve vertex inside an arm, and the sleeve sits around it:
        // the mean distance of sleeve vertices over the stub is a little
        // ease, not a gap.
        let cols: Vec<ClothCollider> = shells
            .arms
            .iter()
            .map(|a| ClothCollider::from_triangles(a.mesh.0.clone(), a.mesh.1.clone()).unwrap())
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

    #[test]
    fn fit_takes_in_the_waist_and_keeps_the_shirt_sound() {
        // Mean distance from the Y axis of the shirt's vertices around the
        // form's waist (y 1.10..1.14), per fit.
        let mut waist = Vec::new();
        for fit in [Fit::Boxy, Fit::Regular, Fit::Slim] {
            let p = TshirtParams {
                target_vertices: 3000,
                fit,
                ..Default::default()
            };
            let pat = tshirt_pattern(&p).unwrap();
            // The pattern: in at the waist by the inset, a little out at the hem.
            let side = &pat.panels[FRONT].edges[1].segs;
            let pts = super::super::sample(side, 256);
            let w = p.chest as f64 / 4.0;
            let min_x = pts.iter().map(|q| q[0]).fold(f64::MAX, f64::min);
            assert!(
                (w - min_x - fit.waist_inset()).abs() < 1e-3,
                "{fit:?} {min_x}"
            );
            let g = tshirt(&p, None).unwrap();
            assert_eq!(edge_report(&g.triangles).1, 0);
            assert!(g.p95_strain < 0.06, "{fit:?} p95 {}", g.p95_strain);
            let r: Vec<f32> = g
                .positions
                .iter()
                .filter(|q| (1.10..1.14).contains(&q[1]))
                .map(|q| (q[0] * q[0] + q[2] * q[2]).sqrt())
                .collect();
            waist.push(r.iter().sum::<f32>() / r.len() as f32);
        }
        assert!(waist[0] > waist[1] && waist[1] > waist[2], "{waist:?}");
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
}
