//! Deform modifiers that move vertices and keep the topology: simple
//! deform (twist, bend, taper, stretch) and wave. The lattice lives in
//! [`super::lattice`].
//!
//! The behaviour follows Blender's modifiers of the same names as its user
//! manual describes them, with the conventions (frames, limits, the wave's
//! profile) measured on Blender 5.0.1 as a black box (`blender -b`, its
//! Python API) and written down here:
//!
//! **Simple deform.** Vertices are taken into the origin's frame (`origin`
//! and `origin_rotate_deg`, the location and XYZ Euler rotation of
//! Blender's origin object; without one, the mesh's own frame). In that
//! frame, a deform frame `(a, b, c)` is picked by `axis`:
//!
//! | mode | x | y | z |
//! |---|---|---|---|
//! | twist, taper, stretch | `(y, z, x)` | `(z, x, y)` | `(x, y, z)` |
//! | bend | `(z, y, -x)` | `(z, x, y)` | `(x, y, z)` |
//!
//! The *limit coordinate* is `c` (twist, taper, stretch) or `a` (bend).
//! Its range over the mesh is `[lo0, hi0]`; `limits = [l, u]` cut it to
//! `lo = lo0 + l (hi0 - lo0)`, `hi = lo0 + u (hi0 - lo0)`, and the
//! coordinate is clamped to that: `t = clamp(coord, lo, hi)`. With
//! `k = value / (hi - lo)` (`value` the angle in radians or the factor):
//!
//! - twist: `(a, b)` turns by `k t` about `c`;
//! - bend: the `a` axis bends into a circle of radius `1 / k` towards `+b`
//!   (angle `k t`), and the part beyond the limits continues straight
//!   along the tangent;
//! - taper: `a` and `b` scale by `1 + k t`;
//! - stretch: `c` becomes `t (1 + k) + (c - t)`, and `a` and `b` scale by
//!   `1 + k (t² - 1)`.
//!
//! Note that `t` is measured from the origin, not from `lo`: moving the
//! origin changes the result, as in Blender.
//!
//! **Wave.** The distance `d` from `start` is radial in XY (both motions),
//! signed along X or Y (one motion), or 0 (neither). With
//! `p = d - speed (time - time_offset)` the crest sits at `p = 0`; with
//! `cyclic`, every `p < width` is wrapped into `[-width, width)` (the train
//! trails the front), else only `|p| < width` moves. The profile is
//! `height (exp(-(narrowness p)²) - exp(-(narrowness width)²))`, times
//! `1 - |d| / falloff_radius` inside the falloff radius (0 outside; no
//! falloff when the radius is 0), times `1 - sqrt(s / damping_time)` once
//! `s = time - time_offset - lifetime > 0` (when `lifetime > 0`). The
//! displacement is along +Z, or along the angle-weighted vertex normals
//! (masked to `normal_axes`) with `along_normals`.

use super::stack::ModAxis;
use crate::attr::{AttrDomain, NORMAL, TANGENT};
use super::moved::{split, Topo};
use crate::math::{Point3, Vec3};
use crate::Mesh;

/// Which simple deformation to apply.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[cfg_attr(
    feature = "command",
    derive(serde::Serialize, serde::Deserialize),
    serde(rename_all = "snake_case")
)]
pub enum SimpleDeformMode {
    /// Turn about the axis, by an angle proportional to the position along it.
    Twist,
    /// Bend the mesh around the axis.
    Bend,
    /// Scale across the axis, linearly along it.
    Taper,
    /// Stretch along the axis, squashing across it.
    Stretch,
}

impl SimpleDeformMode {
    fn uses_angle(self) -> bool {
        matches!(self, SimpleDeformMode::Twist | SimpleDeformMode::Bend)
    }
    /// `"twist"`, `"bend"`, `"taper"` or `"stretch"`.
    pub fn as_str(self) -> &'static str {
        match self {
            SimpleDeformMode::Twist => "twist",
            SimpleDeformMode::Bend => "bend",
            SimpleDeformMode::Taper => "taper",
            SimpleDeformMode::Stretch => "stretch",
        }
    }
}

/// Blender's default angle and factor (0.785398, i.e. 45 degrees).
pub const SIMPLE_DEFORM_DEFAULT: f32 = std::f32::consts::FRAC_PI_4;

#[cfg(feature = "command")]
fn default_axis_x() -> ModAxis {
    ModAxis::X
}
#[cfg(feature = "command")]
fn default_limits() -> [f32; 2] {
    [0.0, 1.0]
}
#[cfg(feature = "command")]
fn is_default_limits(l: &[f32; 2]) -> bool {
    *l == [0.0, 1.0]
}
#[cfg(feature = "command")]
fn is_zero3(v: &Vec3) -> bool {
    *v == [0.0; 3]
}

/// Parameters of [`super::ModifierKind::SimpleDeform`] (and
/// [`simple_deform`]). See the module docs for the exact formulas.
#[derive(Clone, Debug, PartialEq)]
#[cfg_attr(
    feature = "command",
    derive(serde::Serialize, serde::Deserialize),
    serde(deny_unknown_fields)
)]
pub struct SimpleDeformParams {
    /// `twist`, `bend`, `taper` or `stretch`.
    pub mode: SimpleDeformMode,
    /// Twist and bend: the angle in degrees over the limited range
    /// (default 45, Blender's default).
    #[cfg_attr(
        feature = "command",
        serde(default, skip_serializing_if = "Option::is_none")
    )]
    pub angle_deg: Option<f32>,
    /// Taper and stretch: the factor (default 0.785398, Blender's).
    #[cfg_attr(
        feature = "command",
        serde(default, skip_serializing_if = "Option::is_none")
    )]
    pub factor: Option<f32>,
    /// The deform axis in the origin's frame (default `x`, Blender's).
    #[cfg_attr(feature = "command", serde(default = "default_axis_x"))]
    pub axis: ModAxis,
    /// `[lower, upper]` in `0..=1`, fractions of the mesh's extent along
    /// the limit coordinate (default `[0, 1]`).
    #[cfg_attr(
        feature = "command",
        serde(default = "default_limits", skip_serializing_if = "is_default_limits")
    )]
    pub limits: [f32; 2],
    /// The origin's location (Blender's origin object; default `[0,0,0]`).
    #[cfg_attr(feature = "command", serde(default, skip_serializing_if = "is_zero3"))]
    pub origin: Vec3,
    /// The origin's rotation, Euler degrees applied X, then Y, then Z
    /// (Blender's XYZ Euler; default none).
    #[cfg_attr(feature = "command", serde(default, skip_serializing_if = "is_zero3"))]
    pub origin_rotate_deg: Vec3,
    /// Taper and stretch: origin-frame axes whose coordinate is kept
    /// (Blender's lock X/Y/Z; the deform axis itself cannot be locked and
    /// is ignored).
    #[cfg_attr(
        feature = "command",
        serde(default, skip_serializing_if = "Vec::is_empty")
    )]
    pub lock: Vec<ModAxis>,
}

impl SimpleDeformParams {
    /// A deform of `mode` with Blender's defaults (45 degrees or 0.785398,
    /// axis X, limits `[0, 1]`, no origin, no locks).
    pub fn new(mode: SimpleDeformMode) -> Self {
        SimpleDeformParams {
            mode,
            angle_deg: None,
            factor: None,
            axis: ModAxis::X,
            limits: [0.0, 1.0],
            origin: [0.0; 3],
            origin_rotate_deg: [0.0; 3],
            lock: Vec::new(),
        }
    }

    /// The deformation amount: the angle in radians (twist, bend) or the
    /// factor (taper, stretch).
    pub fn value(&self) -> f64 {
        if self.mode.uses_angle() {
            (self.angle_deg.unwrap_or(45.0) as f64).to_radians()
        } else {
            self.factor.unwrap_or(SIMPLE_DEFORM_DEFAULT) as f64
        }
    }

    /// Checks the parameters, naming the bad field.
    pub fn validate(&self) -> Result<(), (&'static str, String)> {
        let m = self.mode.as_str();
        if self.mode.uses_angle() {
            if self.factor.is_some() {
                return Err((
                    "factor",
                    format!("{m} takes angle_deg, not factor (changing the mode with set_modifier: also pass \"factor\": null)"),
                ));
            }
            if let Some(a) = self.angle_deg {
                if !(a.is_finite() && a.abs() <= 36000.0) {
                    return Err((
                        "angle_deg",
                        "must be a finite number in -36000..=36000".into(),
                    ));
                }
            }
            if !self.lock.is_empty() {
                return Err((
                    "lock",
                    format!("lock applies to taper and stretch, not {m} (changing the mode with set_modifier: also pass \"lock\": [])"),
                ));
            }
        } else {
            if self.angle_deg.is_some() {
                return Err((
                    "angle_deg",
                    format!("{m} takes factor, not angle_deg (changing the mode with set_modifier: also pass \"angle_deg\": null)"),
                ));
            }
            if let Some(f) = self.factor {
                if !(f.is_finite() && f.abs() <= 1e6) {
                    return Err((
                        "factor",
                        "must be a finite number in -1000000..=1000000".into(),
                    ));
                }
            }
        }
        let [l, u] = self.limits;
        if !(l.is_finite() && u.is_finite() && (0.0..=1.0).contains(&l) && (0.0..=1.0).contains(&u))
        {
            return Err(("limits", "both must be in 0..=1".into()));
        }
        if l > u {
            return Err(("limits", format!("lower {l} is above upper {u}")));
        }
        for (f, v) in [
            ("origin", self.origin),
            ("origin_rotate_deg", self.origin_rotate_deg),
        ] {
            if !v.iter().all(|c| c.is_finite()) {
                return Err((f, "must be finite numbers".into()));
            }
        }
        Ok(())
    }
}

/// Parameters of [`super::ModifierKind::Wave`] (and [`wave`]). Defaults
/// are Blender's. See the module docs for the exact formula.
#[derive(Clone, Debug, PartialEq)]
#[cfg_attr(
    feature = "command",
    derive(serde::Serialize, serde::Deserialize),
    serde(deny_unknown_fields, default)
)]
pub struct WaveParams {
    /// Height of the crests (default 0.5).
    pub height: f32,
    /// Distance between crests and the crest's half-width (> 0; default 1.5).
    pub width: f32,
    /// How narrow each crest is (>= 0; default 1.5).
    pub narrowness: f32,
    /// Distance per frame; negative runs towards the start (default 0.25).
    pub speed: f32,
    /// The frame to evaluate (Blender: the scene frame; default 0).
    pub time: f32,
    /// The frame the wave starts at (default 0).
    pub time_offset: f32,
    /// Frames the wave lives (0 = forever; default 0).
    pub lifetime: f32,
    /// Frames it takes to die out after its lifetime (default 10).
    pub damping_time: f32,
    /// Distance from the start beyond which nothing moves (0 = none; default 0).
    pub falloff_radius: f32,
    /// Start position `[x, y]` (default `[0, 0]`).
    pub start: [f32; 2],
    /// Waves travel along X (default true).
    pub motion_x: bool,
    /// Waves travel along Y (default true; with `motion_x`, circular).
    pub motion_y: bool,
    /// Repeat the wave behind its front (default true).
    pub cyclic: bool,
    /// Displace along the vertex normals instead of +Z (default false).
    pub along_normals: bool,
    /// With `along_normals`: the normal components used (default all).
    pub normal_axes: Vec<ModAxis>,
}

impl Default for WaveParams {
    fn default() -> Self {
        WaveParams {
            height: 0.5,
            width: 1.5,
            narrowness: 1.5,
            speed: 0.25,
            time: 0.0,
            time_offset: 0.0,
            lifetime: 0.0,
            damping_time: 10.0,
            falloff_radius: 0.0,
            start: [0.0; 2],
            motion_x: true,
            motion_y: true,
            cyclic: true,
            along_normals: false,
            normal_axes: vec![ModAxis::X, ModAxis::Y, ModAxis::Z],
        }
    }
}

impl WaveParams {
    /// Checks the parameters, naming the bad field.
    pub fn validate(&self) -> Result<(), (&'static str, String)> {
        for (f, v) in [
            ("height", self.height),
            ("speed", self.speed),
            ("time", self.time),
            ("time_offset", self.time_offset),
            ("start", self.start[0]),
            ("start", self.start[1]),
        ] {
            if !v.is_finite() {
                return Err((f, "must be finite".into()));
            }
        }
        if !(self.width.is_finite() && self.width > 0.0) {
            return Err(("width", "must be > 0".into()));
        }
        for (f, v) in [
            ("narrowness", self.narrowness),
            ("lifetime", self.lifetime),
            ("damping_time", self.damping_time),
            ("falloff_radius", self.falloff_radius),
        ] {
            if !(v.is_finite() && v >= 0.0) {
                return Err((f, "must be a finite number >= 0".into()));
            }
        }
        Ok(())
    }
}

/// What a deform reports besides the moved vertices.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct DeformReport {
    /// Non-fatal notes (e.g. "nothing to deform").
    pub warnings: Vec<String>,
    /// True if positions were written.
    pub moved: bool,
}

/// Removes stored normals and tangents (stale once positions move).
pub(crate) fn strip_shading(m: &mut Mesh) {
    for d in [AttrDomain::Corner, AttrDomain::Vertex] {
        m.remove_attr(d, NORMAL);
        m.remove_attr(d, TANGENT);
    }
}

fn axis_index(a: ModAxis) -> usize {
    match a {
        ModAxis::X => 0,
        ModAxis::Y => 1,
        ModAxis::Z => 2,
    }
}

/// `sin(x) / x`, 1 at 0.
fn sinc(x: f64) -> f64 {
    if x == 0.0 {
        1.0
    } else {
        libm::sin(x) / x
    }
}

/// XYZ Euler (degrees) to a rotation matrix `Rz Ry Rx`, rows. libm, so the
/// bits are the same on every target.
pub(crate) fn euler_xyz(r: Vec3) -> [[f64; 3]; 3] {
    let rad = |d: f32| (d as f64).to_radians();
    let (sx, cx) = (libm::sin(rad(r[0])), libm::cos(rad(r[0])));
    let (sy, cy) = (libm::sin(rad(r[1])), libm::cos(rad(r[1])));
    let (sz, cz) = (libm::sin(rad(r[2])), libm::cos(rad(r[2])));
    [
        [cz * cy, cz * sy * sx - sz * cx, cz * sy * cx + sz * sx],
        [sz * cy, sz * sy * sx + cz * cx, sz * sy * cx - cz * sx],
        [-sy, cy * sx, cy * cx],
    ]
}

/// The deform frame: component `i` of the frame is `sign * local[src]`.
fn frame(mode: SimpleDeformMode, axis: ModAxis) -> [(usize, f64); 3] {
    match (mode == SimpleDeformMode::Bend, axis) {
        (_, ModAxis::Z) => [(0, 1.0), (1, 1.0), (2, 1.0)],
        (false, ModAxis::X) => [(1, 1.0), (2, 1.0), (0, 1.0)],
        (false, ModAxis::Y) => [(2, 1.0), (0, 1.0), (1, 1.0)],
        (true, ModAxis::X) => [(2, 1.0), (1, 1.0), (0, -1.0)],
        (true, ModAxis::Y) => [(2, 1.0), (0, 1.0), (1, 1.0)],
    }
}

/// Origin frame plus deform frame, as one map from mesh space.
struct DeformSpace {
    origin: [f64; 3],
    rot: [[f64; 3]; 3],
    rotated: bool,
    fr: [(usize, f64); 3],
}

impl DeformSpace {
    fn local(&self, p: [f32; 3]) -> [f64; 3] {
        let d = [
            p[0] as f64 - self.origin[0],
            p[1] as f64 - self.origin[1],
            p[2] as f64 - self.origin[2],
        ];
        if !self.rotated {
            return d;
        }
        // R^T d.
        let r = &self.rot;
        [
            r[0][0] * d[0] + r[1][0] * d[1] + r[2][0] * d[2],
            r[0][1] * d[0] + r[1][1] * d[1] + r[2][1] * d[2],
            r[0][2] * d[0] + r[1][2] * d[1] + r[2][2] * d[2],
        ]
    }
    fn world(&self, q: [f64; 3]) -> [f32; 3] {
        let w = if self.rotated {
            let r = &self.rot;
            [
                r[0][0] * q[0] + r[0][1] * q[1] + r[0][2] * q[2],
                r[1][0] * q[0] + r[1][1] * q[1] + r[1][2] * q[2],
                r[2][0] * q[0] + r[2][1] * q[1] + r[2][2] * q[2],
            ]
        } else {
            q
        };
        [
            (w[0] + self.origin[0]) as f32,
            (w[1] + self.origin[1]) as f32,
            (w[2] + self.origin[2]) as f32,
        ]
    }
    fn local_to_frame(&self, q: [f64; 3]) -> [f64; 3] {
        std::array::from_fn(|i| self.fr[i].1 * q[self.fr[i].0])
    }
    fn frame_to_local(&self, f: [f64; 3]) -> [f64; 3] {
        let mut q = [0.0; 3];
        for i in 0..3 {
            q[self.fr[i].0] = self.fr[i].1 * f[i];
        }
        q
    }
}

/// Applies a simple deform (see the module docs) in place. Stored normals
/// and tangents are removed when vertices move.
pub fn simple_deform(mesh: &mut Mesh, p: &SimpleDeformParams) -> Result<DeformReport, String> {
    let (t, pos) = split(mesh);
    let rep = simple_deform_pos(t, pos, p)?;
    if rep.moved {
        strip_shading(mesh);
    }
    Ok(rep)
}

/// [`simple_deform`] on positions `pos` over topology `t`; stored normals
/// are the caller's (strip them when `moved`).
pub(crate) fn simple_deform_pos(
    t: Topo<'_>,
    pos: &mut [Point3],
    p: &SimpleDeformParams,
) -> Result<DeformReport, String> {
    p.validate().map_err(|(f, r)| format!("{f}: {r}"))?;
    let mut rep = DeformReport::default();
    if t.live == 0 {
        rep.warnings
            .push("the mesh has no vertices; nothing to deform".into());
        return Ok(rep);
    }
    let value = p.value();
    let sp = DeformSpace {
        origin: p.origin.map(|c| c as f64),
        rot: euler_xyz(p.origin_rotate_deg),
        rotated: p.origin_rotate_deg != [0.0; 3],
        fr: frame(p.mode, p.axis),
    };
    let alive = |v: usize| t.v_he[v] != crate::mesh::DEAD;
    // The limit coordinate's range over the live vertices, in runs (in
    // parallel with rayon). `min` and `max` skip NaNs and are exact, so
    // the runs give the extremes of the whole. Only the sign of a zero
    // extreme could depend on the grouping: then one serial pass over all
    // of them, in order, gives it as before.
    let lc = if p.mode == SimpleDeformMode::Bend {
        0
    } else {
        2
    };
    let extremes = |r: core::ops::Range<usize>| {
        let (mut lo0, mut hi0) = (f64::INFINITY, f64::NEG_INFINITY);
        for i in r {
            if alive(i) {
                let c = sp.local_to_frame(sp.local(pos[i]))[lc];
                lo0 = lo0.min(c);
                hi0 = hi0.max(c);
            }
        }
        (lo0, hi0)
    };
    const RUN: usize = 8192;
    let runs = pos.len().div_ceil(RUN);
    let run = |i: usize| extremes(i * RUN..((i + 1) * RUN).min(pos.len()));
    #[cfg(feature = "rayon")]
    let parts: Vec<(f64, f64)> = {
        use rayon::prelude::*;
        (0..runs).into_par_iter().map(run).collect()
    };
    #[cfg(not(feature = "rayon"))]
    let parts: Vec<(f64, f64)> = (0..runs).map(run).collect();
    let (mut lo0, mut hi0) = parts
        .into_iter()
        .fold((f64::INFINITY, f64::NEG_INFINITY), |(a, b), (c, d)| (a.min(c), b.max(d)));
    if lo0 == 0.0 || hi0 == 0.0 {
        (lo0, hi0) = extremes(0..pos.len());
    }
    let ext = hi0 - lo0;
    let lo = lo0 + p.limits[0] as f64 * ext;
    let hi = lo0 + p.limits[1] as f64 * ext;
    let range = hi - lo;
    if !(range > 0.0 && range.is_finite()) {
        rep.warnings.push(format!(
            "the limited range along the {} limit axis is empty; nothing to deform",
            p.mode.as_str()
        ));
        return Ok(rep);
    }
    let k = value / range;
    if k == 0.0 {
        rep.warnings.push(if p.mode.uses_angle() {
            "angle_deg is 0; nothing to deform".into()
        } else {
            "factor is 0; nothing to deform".into()
        });
        return Ok(rep);
    }
    let mut locked = [false; 3];
    for a in &p.lock {
        locked[axis_index(*a)] = true;
    }
    locked[axis_index(p.axis)] = false;
    let mode = p.mode;
    // Below about 0.001 rad over the range, the radius form loses digits
    // to cancellation (r = 1/k is huge); a cancellation-free form takes
    // over. Larger bends keep the radius form (the pinned bits).
    let small_bend = (k * lo).abs().max((k * hi).abs()) < 1e-3;
    // The trigonometry of an angle `th` (twist and bend): libm calls are
    // most of a vertex's cost, and vertices in rows (a ring of a bar, a
    // row of a grid) share their angle, so each chunk keeps the last
    // angle's values and reuses them while the angle's bits repeat. The
    // values are the ones the calls give, so the bits are the same.
    let trig = |th: f64| -> [f64; 5] {
        let (s, c) = libm::sincos(th);
        if mode == SimpleDeformMode::Bend && small_bend {
            [s, c, libm::sin(0.5 * th), sinc(th), sinc(0.5 * th)]
        } else {
            [s, c, 0.0, 0.0, 0.0]
        }
    };
    let f = |q: [f64; 3], memo: &mut Option<(u64, [f64; 5])>| -> [f64; 3] {
        let mut at = |th: f64| -> [f64; 5] {
            match memo {
                Some((b, v)) if *b == th.to_bits() => *v,
                _ => {
                    let v = trig(th);
                    *memo = Some((th.to_bits(), v));
                    v
                }
            }
        };
        let [x, y, z] = q;
        match mode {
            SimpleDeformMode::Twist => {
                let t = z.clamp(lo, hi);
                let [s, c, ..] = at(k * t);
                [x * c - y * s, x * s + y * c, z]
            }
            SimpleDeformMode::Bend if small_bend => {
                // The same circle without r = 1/k: r * sin(th) is
                // t * sinc(th) and r * (1 - cos(th)) is
                // t * sin(th/2) * sinc(th/2), so nothing cancels when
                // the radius is huge (a tiny angle).
                let t = x.clamp(lo, hi);
                let th = k * t;
                let [s, c, sh, sc, sch] = at(th);
                let e = x - t;
                [t * sc - y * s + e * c, t * sh * sch + y * c + e * s, z]
            }
            SimpleDeformMode::Bend => {
                let t = x.clamp(lo, hi);
                let r = 1.0 / k;
                let th = k * t;
                let [s, c, ..] = at(th);
                let e = x - t;
                [(r - y) * s + e * c, r - (r - y) * c + e * s, z]
            }
            SimpleDeformMode::Taper => {
                let s = 1.0 + k * z.clamp(lo, hi);
                [x * s, y * s, z]
            }
            SimpleDeformMode::Stretch => {
                let t = z.clamp(lo, hi);
                let s = 1.0 + k * (t * t - 1.0);
                [x * s, y * s, t * (1.0 + k) + (z - t)]
            }
        }
    };
    crate::ops::util::fill_chunks(pos, 1024, |ci, chunk| {
        let mut memo = None;
        for (j, pt) in chunk.iter_mut().enumerate() {
            if !alive(ci * 1024 + j) {
                continue;
            }
            let q = sp.local(*pt);
            let mut q2 = sp.frame_to_local(f(sp.local_to_frame(q), &mut memo));
            for a in 0..3 {
                if locked[a] {
                    q2[a] = q[a];
                }
            }
            *pt = sp.world(q2);
        }
    });
    rep.moved = true;
    Ok(rep)
}

/// The wave's displacement factor at distance `d` (signed along one axis,
/// radial with both), before the direction is applied.
fn wave_amount(w: &WaveParams, d: f64) -> f64 {
    let width = w.width as f64;
    let n = w.narrowness as f64;
    let mut p = d - w.speed as f64 * (w.time as f64 - w.time_offset as f64);
    let inside = if w.cyclic {
        if p < width {
            p = libm::fmod(p + width, 2.0 * width);
            if p < 0.0 {
                p += 2.0 * width;
            }
            p -= width;
            true
        } else {
            false
        }
    } else {
        p.abs() < width
    };
    if !inside {
        return 0.0;
    }
    let mut a =
        w.height as f64 * (libm::exp(-(n * p) * (n * p)) - libm::exp(-(n * width) * (n * width)));
    let r = w.falloff_radius as f64;
    if r > 0.0 {
        let ad = d.abs();
        a = if ad < r { a * (1.0 - ad / r) } else { 0.0 };
    }
    a
}

/// The lifetime factor at the wave's `time` (1 while alive).
fn wave_life(w: &WaveParams) -> f64 {
    if w.lifetime <= 0.0 {
        return 1.0;
    }
    let s = w.time as f64 - w.time_offset as f64 - w.lifetime as f64;
    if s <= 0.0 {
        return 1.0;
    }
    let dt = w.damping_time as f64;
    if dt <= 0.0 {
        return 0.0;
    }
    (1.0 - libm::sqrt(s / dt)).max(0.0)
}

/// Applies a wave (see the module docs) in place. Stored normals and
/// tangents are removed when vertices move.
pub fn wave(mesh: &mut Mesh, w: &WaveParams) -> Result<DeformReport, String> {
    // Vertex normals only when the wave moves vertices along them.
    let normals = match wave_check(w, mesh.num_vertices())? {
        None if w.along_normals => Some(crate::ops::vertex_normals(mesh)),
        _ => None,
    };
    let (t, pos) = split(mesh);
    let rep = wave_pos(t, pos, w, normals.as_deref())?;
    if rep.moved {
        strip_shading(mesh);
    }
    Ok(rep)
}

/// [`wave`] on positions `pos` over topology `t`: `normals` gives the
/// vertex normals of the input positions it is handed, called exactly when
/// [`wave`] computes them (the wave moves along normals and will move
/// vertices). Stored normals are the caller's (strip them when `moved`).
pub(crate) fn wave_pos_with(
    t: Topo<'_>,
    pos: &mut [Point3],
    w: &WaveParams,
    normals: impl FnOnce(&[Point3]) -> Vec<Vec3>,
) -> Result<DeformReport, String> {
    let normals = match wave_check(w, t.live)? {
        None if w.along_normals => Some(normals(pos)),
        _ => None,
    };
    wave_pos(t, pos, w, normals.as_deref())
}

/// The wave's checks before it moves anything: an error, `Some(warning)`
/// when nothing moves, `None` when it runs.
fn wave_check(w: &WaveParams, live: usize) -> Result<Option<String>, String> {
    w.validate().map_err(|(f, r)| format!("{f}: {r}"))?;
    if live == 0 {
        return Ok(Some("the mesh has no vertices; nothing to deform".into()));
    }
    if w.along_normals && w.normal_axes.is_empty() {
        return Ok(Some("normal_axes is empty; nothing to deform".into()));
    }
    let life = wave_life(w);
    if life == 0.0 || w.height == 0.0 || w.narrowness == 0.0 {
        return Ok(Some(if life == 0.0 {
            "the wave has died out at this time; nothing moves".into()
        } else if w.height == 0.0 {
            "height is 0; nothing moves".into()
        } else {
            // exp(-(0 p)²) - exp(-(0 width)²) is 0 everywhere.
            "narrowness is 0, which makes the wave flat; nothing moves".into()
        }));
    }
    Ok(None)
}

/// [`wave`] on positions `pos` over topology `t`. `normals` are the input's
/// vertex normals, given exactly when `w.along_normals` (the caller
/// computes them from the same positions); stored normals are the
/// caller's (strip them when `moved`).
pub(crate) fn wave_pos(
    t: Topo<'_>,
    pos: &mut [Point3],
    w: &WaveParams,
    normals: Option<&[Vec3]>,
) -> Result<DeformReport, String> {
    let mut rep = DeformReport::default();
    if let Some(warning) = wave_check(w, t.live)? {
        rep.warnings.push(warning);
        return Ok(rep);
    }
    let life = wave_life(w);
    let alive = t.alive();
    let mut mask = [0.0f64; 3];
    for a in &w.normal_axes {
        mask[axis_index(*a)] = 1.0;
    }
    let (sx, sy) = (w.start[0] as f64, w.start[1] as f64);
    crate::ops::util::fill_chunks(pos, 1024, |ci, chunk| {
        for (j, pt) in chunk.iter_mut().enumerate() {
            let i = ci * 1024 + j;
            if !alive[i] {
                continue;
            }
            let dx = pt[0] as f64 - sx;
            let dy = pt[1] as f64 - sy;
            let d = match (w.motion_x, w.motion_y) {
                (true, true) => libm::sqrt(dx * dx + dy * dy),
                (true, false) => dx,
                (false, true) => dy,
                (false, false) => 0.0,
            };
            let a = wave_amount(w, d) * life;
            if a == 0.0 {
                continue;
            }
            match normals {
                Some(ns) => {
                    let n = ns[i];
                    for c in 0..3 {
                        pt[c] = (pt[c] as f64 + a * n[c] as f64 * mask[c]) as f32;
                    }
                }
                None => pt[2] = (pt[2] as f64 + a) as f32,
            }
        }
    });
    rep.moved = true;
    Ok(rep)
}

#[cfg(test)]
mod tests;
