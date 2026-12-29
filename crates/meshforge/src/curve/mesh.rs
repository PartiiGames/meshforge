//! Curves to meshes: bevel, extrude, taper, caps and flat fills.
//!
//! [`curve_to_mesh`] runs a cross-section along every spline's
//! [`CurvePath`]:
//!
//! - `bevel_depth` alone: a round tube of `2 (bevel_resolution + 2)` sides;
//! - `extrude` alone: a ribbon from `-extrude` to `+extrude` along `up`;
//! - both: the ribbon thickened to a rounded slab;
//! - `profiles`: any outline, drawn in (right, up) coordinates as seen
//!   looking along the curve.
//!
//! Offsets are scaled by the point radius and the taper, turned by the tilt,
//! and not mitred, as in Blender (flat curves are mitred, by at most
//! [`MITER_LIMIT`]). An end or a point whose scale is 0 becomes one vertex
//! (a cone tip), so closed sections with caps always give closed meshes (at
//! a point in the middle: two solids that meet there).
//!
//! On a flat curve, closed splines are outlines: filled by the even-odd
//! rule (a loop inside another is a hole), extruded both ways along Z and
//! bevelled outwards, as one closed solid per filled region.
//!
//! UVs: `u` runs around the section and `v` along the arc length, both 0
//! to 1 (outlines: `u` along the outline, `v` across the wall); caps map
//! the section's (fills: the whole drawing's) bounding box, longest side 1.

use super::sample::{add, dot, f3, len, mul, path, sub, V3};
use super::{Curve, CurvePath};
use crate::attr::{AttrData, AttrDomain, UV0};
use crate::math::Point3;
use crate::ops::sweep::{grid_mesh, CapKind, Grid};
use crate::ops::util::fill_chunks;
use crate::text::geom::{self, Work, IP};
use crate::Mesh;

/// Longest mitre on a flat curve, in offsets (a corner of about 29 degrees).
pub const MITER_LIMIT: f64 = 4.0;
/// Highest `bevel_resolution`.
pub const MAX_BEVEL_RESOLUTION: u32 = 64;
/// Outline work [`curve_to_mesh`] may do on filled curves, in inner-loop
/// steps.
const MAX_WORK: u64 = 400_000_000;
/// Scales at or below this collapse a ring to a point.
const TIP: f64 = 1e-9;

/// Which caps a filled flat curve gets.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
#[cfg_attr(
    feature = "command",
    derive(serde::Serialize, serde::Deserialize),
    serde(rename_all = "snake_case")
)]
pub enum Fill {
    /// Front (+Z) and back.
    #[default]
    Both,
    /// The +Z side only.
    Front,
    /// The -Z side only.
    Back,
    /// No fill: closed splines are swept like open ones.
    None,
}

/// How the taper combines with the points' radii.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
#[cfg_attr(
    feature = "command",
    derive(serde::Serialize, serde::Deserialize),
    serde(rename_all = "snake_case")
)]
pub enum TaperMode {
    /// The taper replaces the radii.
    #[default]
    Override,
    /// Taper times radius.
    Multiply,
    /// Taper plus radius.
    Add,
}

/// A cross-section outline.
#[derive(Clone, Debug, PartialEq)]
pub struct Profile {
    /// `[right, up]` points.
    pub points: Vec<[f64; 2]>,
    /// The last point joins the first.
    pub closed: bool,
}

/// Options of [`curve_to_mesh`].
#[derive(Clone, Debug)]
pub struct CurveMeshOptions<'a> {
    /// Radius of the round bevel (0: none). Not used with `profiles`.
    pub bevel_depth: f64,
    /// Roundness of the bevel (0: a diamond).
    pub bevel_resolution: u32,
    /// Half height of the extrusion along `up` (0: none).
    pub extrude: f64,
    /// Filled outlines: move the outline outwards by this much (negative:
    /// inwards).
    pub offset: f64,
    /// Custom cross-sections, each swept on its own.
    pub profiles: &'a [Profile],
    /// Scale along the curve: the height `y` over this curve's first spline
    /// from its first to its last `x`, by arc length. Below 0 counts as 0.
    pub taper: Option<&'a Curve>,
    /// How the taper combines with the point radii.
    pub taper_mode: TaperMode,
    /// Close the ends of open splines (closed sections only).
    pub caps: bool,
    /// Caps of filled flat outlines.
    pub fill: Fill,
}

impl Default for CurveMeshOptions<'_> {
    fn default() -> Self {
        CurveMeshOptions {
            bevel_depth: 0.0,
            bevel_resolution: 4,
            extrude: 0.0,
            offset: 0.0,
            profiles: &[],
            taper: None,
            taper_mode: TaperMode::Override,
            caps: true,
            fill: Fill::Both,
        }
    }
}

/// What a run of faces is.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Part {
    /// Along the curve, or an outline's straight wall.
    Side,
    /// The cap at a spline's start.
    CapStart,
    /// The cap at a spline's end.
    CapEnd,
    /// A fill's +Z side.
    Front,
    /// A fill's -Z side.
    Back,
    /// A filled outline's bevel.
    Bevel,
}

/// Output of [`curve_to_mesh`].
#[derive(Clone, Debug)]
pub struct CurveMesh {
    /// The mesh, with UVs.
    pub mesh: Mesh,
    /// Runs of faces, `(part, [first face, count])`, in face order.
    pub parts: Vec<(Part, [u32; 2])>,
    /// Splines left out: fewer than two distinct points.
    pub skipped: Vec<usize>,
    /// What to know about the result.
    pub warnings: Vec<String>,
}

/// A cross-section in (left, up) coordinates; closed ones counter-clockwise.
struct Section {
    pts: Vec<[f64; 2]>,
    closed: bool,
    /// Length fraction at each point, plus 1 at the end when closed.
    u: Vec<f64>,
}

fn section(mut pts: Vec<[f64; 2]>, closed: bool) -> Section {
    let n = pts.len();
    if closed {
        let a: f64 = (0..n)
            .map(|i| {
                let (p, q) = (pts[i], pts[(i + 1) % n]);
                p[0] * q[1] - p[1] * q[0]
            })
            .sum();
        if a < 0.0 {
            pts.reverse();
        }
    }
    let mut u = vec![0.0];
    let segs = if closed { n } else { n - 1 };
    for i in 0..segs {
        let (p, q) = (pts[i], pts[(i + 1) % n]);
        let (dx, dy) = (q[0] - p[0], q[1] - p[1]);
        u.push(u[i] + (dx * dx + dy * dy).sqrt());
    }
    let t = u[segs].max(1e-300);
    u.iter_mut().for_each(|x| *x /= t);
    Section { pts, closed, u }
}

fn sincos(a: f64) -> (f64, f64) {
    (libm::sin(a), libm::cos(a))
}

fn sections(o: &CurveMeshOptions<'_>) -> Vec<Section> {
    use std::f64::consts::{FRAC_PI_2, TAU};
    if !o.profiles.is_empty() {
        return o
            .profiles
            .iter()
            .map(|p| section(p.points.iter().map(|q| [-q[0], q[1]]).collect(), p.closed))
            .collect();
    }
    let (d, e) = (o.bevel_depth, o.extrude);
    let r = o.bevel_resolution as usize;
    if d > 0.0 && e > 0.0 {
        let half = 2 * (r + 1);
        let step = FRAC_PI_2 / (r + 1) as f64;
        let arc = |side: f64| {
            (0..=half).map(move |k| {
                let (s, c) = sincos(step * k as f64);
                [side * d * c, side * (e + d * s)]
            })
        };
        vec![section(arc(1.0).chain(arc(-1.0)).collect(), true)]
    } else if d > 0.0 {
        let n = 2 * (r + 2);
        let ring = (0..n).map(|k| {
            let (s, c) = sincos(TAU * k as f64 / n as f64);
            [d * c, d * s]
        });
        vec![section(ring.collect(), true)]
    } else if e > 0.0 {
        vec![section(vec![[0.0, -e], [0.0, e]], false)]
    } else {
        Vec::new()
    }
}

/// Points of the cross-section(s) `o` makes (0: nothing to sweep).
pub fn section_points(o: &CurveMeshOptions<'_>) -> usize {
    if !o.profiles.is_empty() {
        return o.profiles.iter().map(|p| p.points.len()).sum();
    }
    let r = o.bevel_resolution as usize;
    match (o.bevel_depth > 0.0, o.extrude > 0.0) {
        (true, true) => 4 * r + 6,
        (true, false) => 2 * r + 4,
        (false, true) => 2,
        (false, false) => 0,
    }
}

/// True if `spline` of `c` becomes a filled outline under `o`.
fn filled(c: &Curve, i: usize, o: &CurveMeshOptions<'_>) -> bool {
    c.flat && o.fill != Fill::None && c.splines[i].cyclic
}

/// An upper bound of the faces [`curve_to_mesh`] makes (merging outlines that
/// cross each other can add more).
pub fn predict_curve_faces(c: &Curve, o: &CurveMeshOptions<'_>) -> u64 {
    let sp = section_points(o) as u64;
    let rings = outline_rings(o).len() as u64;
    let mut n = 0u64;
    for (i, s) in c.splines.iter().enumerate() {
        let m = s.samples() as u64;
        n = n.saturating_add(if filled(c, i, o) {
            // Walls between rings, and one cap (a sheet) or two.
            m.saturating_mul(if rings == 1 { 1 } else { rings + 1 })
                .saturating_add(4)
        } else {
            m.saturating_mul(sp)
                .saturating_add(2 * o.profiles.len().max(1) as u64)
        });
    }
    n
}

/// Takes a face: its part, its corners (indices into the positions) and
/// their UVs.
type Emit<'a> = dyn FnMut(Part, &[u32], &[[f64; 2]]) + 'a;

/// Polygon soup with corner UVs. The faces of a fill come first and without
/// theirs: they are worked out again for the finished mesh, so that they do
/// not lie beside it in memory while it is built.
struct Soup {
    pos: Vec<Point3>,
    corners: Vec<u32>,
    offsets: Vec<u32>,
    uvs: Vec<[f32; 2]>,
    parts: Vec<(Part, [u32; 2])>,
}

impl Soup {
    fn face(&mut self, v: &[u32], uv: &[[f64; 2]]) {
        self.corners.extend_from_slice(v);
        self.uvs
            .extend(uv.iter().map(|q| [q[0] as f32, q[1] as f32]));
        self.offsets.push(self.corners.len() as u32);
    }

    fn faces(&self) -> u32 {
        self.offsets.len() as u32 - 1
    }

    /// Records the faces added since `from` as `part`.
    fn mark(&mut self, part: Part, from: u32) {
        let n = self.faces() - from;
        if n == 0 {
            return;
        }
        match self.parts.last_mut() {
            Some((p, r)) if *p == part && r[0] + r[1] == from => r[1] += n,
            _ => self.parts.push((part, [from, n])),
        }
    }

    fn vert(&mut self, p: V3) -> u32 {
        self.pos.push(f3(p));
        self.pos.len() as u32 - 1
    }

    fn into_mesh(self, fill: Option<Filled>) -> Result<Mesh, String> {
        let nf = self.offsets.len() - 1;
        let (mut m, _) = Mesh::from_flat_polygons_counted(self.pos, &self.corners, &self.offsets)
            .map_err(|e| e.to_string())?;
        drop((self.corners, self.offsets));
        if m.num_faces() != nf {
            return Err("some of its faces could not be built".into());
        }
        // Clean builder output keeps the face order and starts each loop at
        // the face's first corner.
        let mut uv = vec![[0.0f32; 2]; m.halfedge_slots()];
        {
            let mut at = m
                .faces()
                .flat_map(|f| m.face_halfedges(f))
                .map(|h| h.index());
            if let Some(f) = fill {
                f.faces(&mut |_, _, q| {
                    for (q, h) in q.iter().zip(&mut at) {
                        uv[h] = q.map(|x| x as f32);
                    }
                });
            }
            for (q, h) in self.uvs.iter().zip(&mut at) {
                uv[h] = *q;
            }
        }
        m.set_attr(AttrDomain::Corner, UV0, AttrData::Vec2(uv))
            .map_err(|e| format!("{e:?}"))?;
        Ok(m)
    }
}

/// The taper as a polyline: scale at a fraction of its x extent.
struct Taper {
    pts: Vec<[f64; 2]>,
}

impl Taper {
    fn new(c: &Curve) -> Result<Taper, String> {
        let Some(s) = c.splines.first() else {
            return Err("the taper curve has no splines".into());
        };
        let p = path(s, c.twist, c.flat).ok_or("the taper curve has no length")?;
        let pts: Vec<[f64; 2]> = p.points.iter().map(|q| [q[0], q[1]]).collect();
        let (a, b) = (pts[0][0], pts[pts.len() - 1][0]);
        if a == b {
            return Err(
                "the taper curve starts and ends at the same x; draw it from left to right".into(),
            );
        }
        Ok(Taper { pts })
    }

    /// The scale at `f`: on the first segment that reaches it. `from` is
    /// where the search starts, and only moves on: for one path, `f` grows.
    fn at(&self, f: f64, from: &mut usize) -> f64 {
        let p = &self.pts;
        let (a, b) = (p[0][0], p[p.len() - 1][0]);
        // Along +x whichever way it was drawn.
        let g = |q: [f64; 2]| (q[0] - a) / (b - a);
        while let Some(w) = p.get(*from..*from + 2) {
            let (x0, x1) = (g(w[0]), g(w[1]));
            if f <= x1 {
                if x1 <= x0 {
                    return w[1][1];
                }
                let t = ((f - x0) / (x1 - x0)).clamp(0.0, 1.0);
                return w[0][1] + (w[1][1] - w[0][1]) * t;
            }
            *from += 1;
        }
        p[p.len() - 1][1]
    }
}

/// Factor on `left` that keeps a flat path's width through a corner.
fn miters(p: &CurvePath) -> Vec<f64> {
    let n = p.len();
    let seg = |i: usize| {
        let d = sub(p.points[(i + 1) % n], p.points[i]);
        mul(d, 1.0 / len(d))
    };
    (0..n)
        .map(|i| {
            if !p.cyclic && (i == 0 || i == n - 1) {
                1.0
            } else {
                let c = dot(seg(i), p.tangents[i]);
                (1.0 / c.max(1e-9)).min(MITER_LIMIT)
            }
        })
        .collect()
}

/// Ring scales of one path.
fn scales(p: &CurvePath, taper: Option<&Taper>, mode: TaperMode) -> Vec<f64> {
    let total = p.length();
    let mut from = 0;
    (0..p.len())
        .map(|i| {
            let r = p.radius[i];
            let s = match taper {
                None => r,
                Some(t) => {
                    let v = t.at(p.arc[i] / total, &mut from).max(0.0);
                    match mode {
                        TaperMode::Override => v,
                        TaperMode::Multiply => v * r,
                        TaperMode::Add => v + r,
                    }
                }
            };
            if s <= TIP {
                0.0
            } else {
                s
            }
        })
        .collect()
}

/// The ring positions of `s` along `p`: `n` per path point.
fn ring_positions(
    p: &CurvePath,
    s: &Section,
    sc: &[f64],
    miter: Option<&[f64]>,
    out: &mut [Point3],
) {
    let n = s.pts.len();
    fill_chunks(out, n, |i, ring| {
        let k = sc[i];
        let l = mul(p.left[i], k * miter.map_or(1.0, |m| m[i]));
        let u = mul(p.up[i], k);
        for (o, q) in ring.iter_mut().zip(&s.pts) {
            *o = f3(add(p.points[i], add(mul(l, q[0]), mul(u, q[1]))));
        }
    });
}

/// The box a cap's UVs span: least x and y, longest side.
fn uv_box(pts: impl Iterator<Item = [f64; 2]>) -> ([f64; 2], f64) {
    let (mut lo, mut hi) = ([f64::INFINITY; 2], [f64::NEG_INFINITY; 2]);
    for p in pts {
        for k in 0..2 {
            lo[k] = lo[k].min(p[k]);
            hi[k] = hi[k].max(p[k]);
        }
    }
    (lo, (hi[0] - lo[0]).max(hi[1] - lo[1]).max(1e-300))
}

/// A cap point's UV in its box ([`uv_box`]).
fn box_uv((lo, ext): ([f64; 2], f64), q: [f64; 2]) -> [f64; 2] {
    [(q[0] - lo[0]) / ext, 1.0 - (q[1] - lo[1]) / ext]
}

/// Builds the one-spline case (closed section, no tips) without edge
/// pairing: the layout `sweep` builds.
fn tube(p: &CurvePath, s: &Section, sc: &[f64], miter: Option<&[f64]>, caps: bool) -> CurveMesh {
    let (r, n, segs) = (p.len(), s.pts.len(), p.segments());
    let caps = caps && !p.cyclic;
    let mut pos = vec![[0.0f32; 3]; r * n];
    ring_positions(p, s, sc, miter, &mut pos);
    let quads = segs * n;
    let extra = if caps { 2 * n } else { 0 };
    let mut corners = vec![0u32; 4 * quads];
    fill_chunks(&mut corners, 4 * n, |i, row| {
        let (a, b) = ((i * n) as u32, ((i + 1) % r * n) as u32);
        for (k, q) in row.chunks_exact_mut(4).enumerate() {
            let (k0, k1) = (k as u32, ((k + 1) % n) as u32);
            q.copy_from_slice(&[a + k0, a + k1, b + k1, b + k0]);
        }
    });
    let total = p.length();
    let mut uvs = vec![[0.0f32; 2]; 4 * quads];
    fill_chunks(&mut uvs, 4 * n, |i, row| {
        let (v0, v1) = ((p.arc[i] / total) as f32, (p.arc[i + 1] / total) as f32);
        for (k, q) in row.chunks_exact_mut(4).enumerate() {
            let (u0, u1) = (s.u[k] as f32, s.u[k + 1] as f32);
            q.copy_from_slice(&[[u0, v0], [u1, v0], [u1, v1], [u0, v1]]);
        }
    });
    let mut offsets: Vec<u32> = Vec::with_capacity(quads + 3);
    offsets.extend((0..=quads as u32).map(|f| 4 * f));
    let mut parts = vec![(Part::Side, [0, quads as u32])];
    if caps {
        corners.reserve_exact(extra);
        uvs.reserve_exact(extra);
        let uv = uv_box(s.pts.iter().copied());
        let uv = |k: usize| box_uv(uv, s.pts[k]).map(|x| x as f32);
        corners.extend((0..n as u32).rev());
        uvs.extend((0..n).rev().map(uv));
        offsets.push(corners.len() as u32);
        let base = ((r - 1) * n) as u32;
        corners.extend((0..n as u32).map(|k| base + k));
        uvs.extend((0..n).map(uv));
        offsets.push(corners.len() as u32);
        parts.push((Part::CapStart, [quads as u32, 1]));
        parts.push((Part::CapEnd, [quads as u32 + 1, 1]));
    }
    let g = Grid {
        n,
        segs,
        loops: 1,
        closed: p.cyclic,
        caps: if caps { CapKind::Solid } else { CapKind::None },
    };
    CurveMesh {
        mesh: grid_mesh(pos, &corners, &offsets, &uvs, &g),
        parts,
        skipped: Vec::new(),
        warnings: Vec::new(),
    }
}

/// Appends one section along one path.
fn sweep_into(
    out: &mut Soup,
    p: &CurvePath,
    s: &Section,
    sc: &[f64],
    miter: Option<&[f64]>,
    caps: bool,
) {
    let (r, n) = (p.len(), s.pts.len());
    let sides = if s.closed { n } else { n - 1 };
    let mut rings = vec![[0.0f32; 3]; r * n];
    ring_positions(p, s, sc, miter, &mut rings);
    // First vertex of each full ring.
    let first: Vec<Option<u32>> = (0..r)
        .map(|i| {
            (sc[i] > 0.0).then(|| {
                let b = out.pos.len() as u32;
                out.pos.extend_from_slice(&rings[i * n..(i + 1) * n]);
                b
            })
        })
        .collect();
    let total = p.length();
    let from = out.faces();
    for i in 0..p.segments() {
        let j = (i + 1) % r;
        let (v0, v1) = (p.arc[i] / total, p.arc[i + 1] / total);
        match (first[i], first[j]) {
            (Some(a), Some(b)) => {
                for k in 0..sides {
                    let (k0, k1) = (k as u32, ((k + 1) % n) as u32);
                    let (u0, u1) = (s.u[k], s.u[k + 1]);
                    out.face(
                        &[a + k0, a + k1, b + k1, b + k0],
                        &[[u0, v0], [u1, v0], [u1, v1], [u0, v1]],
                    );
                }
            }
            // A tip: its own vertex for each side it closes.
            (Some(a), None) => {
                let t = out.vert(p.points[j]);
                for k in 0..sides {
                    let (u0, u1) = (s.u[k], s.u[k + 1]);
                    out.face(
                        &[a + k as u32, a + ((k + 1) % n) as u32, t],
                        &[[u0, v0], [u1, v0], [(u0 + u1) * 0.5, v1]],
                    );
                }
            }
            (None, Some(b)) => {
                let t = out.vert(p.points[i]);
                for k in 0..sides {
                    let (u0, u1) = (s.u[k], s.u[k + 1]);
                    out.face(
                        &[t, b + ((k + 1) % n) as u32, b + k as u32],
                        &[[(u0 + u1) * 0.5, v0], [u1, v1], [u0, v1]],
                    );
                }
            }
            (None, None) => {}
        }
    }
    out.mark(Part::Side, from);
    if !(caps && s.closed && !p.cyclic) {
        return;
    }
    let uv = uv_box(s.pts.iter().copied());
    let uv = |q: [f64; 2]| box_uv(uv, q);
    if let Some(a) = first[0] {
        let from = out.faces();
        let v: Vec<u32> = (0..n as u32).rev().map(|k| a + k).collect();
        let q: Vec<[f64; 2]> = s.pts.iter().rev().map(|&q| uv(q)).collect();
        out.face(&v, &q);
        out.mark(Part::CapStart, from);
    }
    if let Some(b) = first[r - 1] {
        let from = out.faces();
        let v: Vec<u32> = (0..n as u32).map(|k| b + k).collect();
        let q: Vec<[f64; 2]> = s.pts.iter().map(|&q| uv(q)).collect();
        out.face(&v, &q);
        out.mark(Part::CapEnd, from);
    }
}

/// The rings of a filled outline from back to front: `(outward offset, z)`.
fn outline_rings(o: &CurveMeshOptions<'_>) -> Vec<(f64, f64)> {
    let (d, e) = (o.bevel_depth, o.extrude);
    let mut v = Vec::new();
    if d > 0.0 {
        let m = o.bevel_resolution as usize + 1;
        let step = std::f64::consts::FRAC_PI_2 / m as f64;
        let q = |k: usize| {
            if k == 0 {
                (0.0, d)
            } else if k == m {
                (d, 0.0)
            } else {
                let (s, c) = sincos(step * k as f64);
                (d * s, d * c)
            }
        };
        v.extend((0..=m).map(|k| (q(k).0, -e - q(k).1)));
        let skip = usize::from(e == 0.0);
        v.extend((0..=m).rev().skip(skip).map(|k| (q(k).0, e + q(k).1)));
    } else if e > 0.0 {
        v.extend([(0.0, -e), (0.0, e)]);
    } else {
        v.push((0.0, 0.0));
    }
    v
}

/// Filled regions: outer loop (counter-clockwise) first, then its holes.
type Regions = Vec<Vec<Vec<[f64; 2]>>>;

/// The grid outlines are tested and triangulated on: 2^30 steps across.
struct Snap {
    mid: [f64; 2],
    k: f64,
}

impl Snap {
    fn new(loops: &[Vec<[f64; 2]>], margin: f64) -> Snap {
        let (mut lo, mut hi) = ([f64::INFINITY; 2], [f64::NEG_INFINITY; 2]);
        for p in loops.iter().flatten() {
            for a in 0..2 {
                lo[a] = lo[a].min(p[a]);
                hi[a] = hi[a].max(p[a]);
            }
        }
        let ext = (hi[0] - lo[0]).max(hi[1] - lo[1]) + 2.0 * margin;
        Snap {
            mid: [(lo[0] + hi[0]) * 0.5, (lo[1] + hi[1]) * 0.5],
            k: (1u64 << 30) as f64 / ext.max(1e-300),
        }
    }
    fn grid(&self, p: [f64; 2]) -> IP {
        [
            ((p[0] - self.mid[0]) * self.k).round() as i64,
            ((p[1] - self.mid[1]) * self.k).round() as i64,
        ]
    }
    fn loops(&self, l: &[Vec<[f64; 2]>]) -> Vec<Vec<IP>> {
        l.iter()
            .map(|l| l.iter().map(|&p| self.grid(p)).collect())
            .collect()
    }
    fn back(&self, p: IP) -> [f64; 2] {
        [
            p[0] as f64 / self.k + self.mid[0],
            p[1] as f64 / self.k + self.mid[1],
        ]
    }
}

pub(crate) const TOO_MUCH: &str =
    "the outlines are too complex to fill; lower resolution or split the curve";

/// Outlines that cross or touch, as loops for [`geom::union_positive`]. Each
/// is first made simple on its own (`alone`). `around`: the outlines each one
/// lies in. From the outside in: the holes of one outline are merged, and
/// what lies in the merged hole, in one of them or across several, is filled
/// again.
fn merge_layers(alone: &[Vec<Vec<IP>>], around: &[Vec<usize>], work: &mut Work) -> Vec<Vec<IP>> {
    let join = |set: &[usize], work: &mut Work| {
        let l: Vec<_> = set.iter().flat_map(|&i| alone[i].clone()).collect();
        shape_loops(geom::union_nonzero(&l, work))
    };
    let mut out = Vec::new();
    // Every outline is in one group, looked at when it is popped.
    let mut group = vec![0; alone.len()];
    let mut groups = 0;
    let mut todo = vec![((0..alone.len()).collect::<Vec<_>>(), false)];
    while let Some((set, hole)) = todo.pop() {
        let id = group[set[0]];
        if !work.spend(set.iter().map(|&i| 1 + around[i].len() as u64).sum()) {
            return out;
        }
        let (rest, mut tops): (Vec<_>, Vec<_>) = set
            .iter()
            .copied()
            .partition(|&i| around[i].iter().any(|&j| group[j] == id));
        // What is left lies in one of the tops: the next groups.
        let mut next: std::collections::BTreeMap<usize, Vec<usize>> = Default::default();
        if hole {
            let mut merged = join(&tops, work);
            let across;
            (across, tops) = tops
                .into_iter()
                .partition(|&i| lies_within(&alone[i], &merged, work));
            if !across.is_empty() {
                merged = join(&tops, work);
            }
            for mut l in merged {
                l.reverse();
                out.push(l);
            }
            next.insert(0, rest.into_iter().chain(across).collect());
        } else {
            let top: std::collections::BTreeSet<_> = tops.iter().copied().collect();
            for i in rest {
                match around[i].iter().find(|&j| top.contains(j)) {
                    Some(&j) => next.entry(j).or_default().push(i),
                    None => tops.push(i),
                }
            }
            out.extend(tops.iter().flat_map(|&i| alone[i].clone()));
        }
        for set in next.into_values().filter(|s| !s.is_empty()) {
            groups += 1;
            set.iter().for_each(|&i| group[i] = groups);
            todo.push((set, !hole));
        }
    }
    out
}

/// Do the simple loops `a` lie inside the area of `b`, apart from its edges?
fn lies_within(a: &[Vec<IP>], b: &[Vec<IP>], work: &mut Work) -> bool {
    // Most share a corner with the merged outline they are part of.
    let Some(&p) = a.first().and_then(|l| l.first()) else {
        return false;
    };
    work.spend(b.iter().map(|l| l.len() as u64).sum())
        && !b.iter().flatten().any(|&q| q == p)
        && b.iter().filter(|l| geom::inside(l, p)).count() % 2 == 1
        && {
            let all = [a, b].concat();
            geom::loops_valid(&all, &all, work)
        }
}

fn shape_loops(shapes: Vec<geom::Shape>) -> Vec<Vec<IP>> {
    shapes
        .into_iter()
        .flat_map(|s| std::iter::once(s.outer).chain(s.holes))
        .collect()
}

/// Even-odd regions of `loops`. Crossing outlines are merged first (the
/// bool).
fn regions(
    mut loops: Vec<Vec<[f64; 2]>>,
    snap: &Snap,
    work: &mut Work,
) -> Result<(Regions, bool), String> {
    let g = snap.loops(&loops);
    let clean = geom::loops_valid(&g, &g, work);
    let n = loops.len();
    let area: Vec<i128> = g.iter().map(|l| geom::area2(l)).collect();
    let mut alone: Vec<Vec<Vec<IP>>> = Vec::new();
    if !clean {
        for l in &g {
            alone.push(shape_loops(geom::union_nonzero(
                std::slice::from_ref(l),
                work,
            )));
        }
    }
    // The area each fills (lobes of a figure of eight add up).
    let size: Vec<i128> = alone
        .iter()
        .map(|a| a.iter().map(|l| geom::area2(l)).sum())
        .collect();
    // Loops around each loop: by its first point, or, where outlines cross
    // or touch, by all of them.
    let mut around: Vec<Vec<usize>> = vec![Vec::new(); n];
    if n > 1 {
        let boxes: Vec<[i64; 4]> = g
            .iter()
            .map(|l| {
                l.iter()
                    .fold([i64::MAX, i64::MAX, i64::MIN, i64::MIN], |b, p| {
                        [
                            b[0].min(p[0]),
                            b[1].min(p[1]),
                            b[2].max(p[0]),
                            b[3].max(p[1]),
                        ]
                    })
            })
            .collect();
        for (i, l) in g.iter().enumerate() {
            let q = l[0];
            if !work.spend(n as u64) {
                return Err(TOO_MUCH.into());
            }
            for (j, b) in boxes.iter().enumerate() {
                if i == j || q[0] < b[0] || q[1] < b[1] || q[0] > b[2] || q[1] > b[3] {
                    continue;
                }
                let tests = if clean { 1 } else { l.len() };
                // An outline that crosses itself: the area it fills.
                let area_of = if clean {
                    std::slice::from_ref(&g[j])
                } else {
                    &alone[j][..]
                };
                let len: usize = area_of.iter().map(Vec::len).sum();
                if !work.spend(len as u64 * tests as u64) {
                    return Err(TOO_MUCH.into());
                }
                let within = if clean {
                    geom::inside(&g[j], q)
                } else {
                    let area_has = |q: IP| {
                        // Holes run clockwise.
                        let outer = |l: &&Vec<IP>| geom::area2(l) > 0;
                        area_of
                            .iter()
                            .filter(outer)
                            .any(|l| geom::inside_or_on(l, q))
                            && !area_of.iter().any(|l| !outer(&l) && geom::inside(l, q))
                    };
                    size[j] > size[i] && l.iter().all(|&q| area_has(q))
                };
                if within {
                    around[i].push(j);
                }
            }
        }
    }
    if !clean {
        let polys = merge_layers(&alone, &around, work);
        let shapes = geom::union_positive(&polys, work);
        if work.over() {
            return Err(TOO_MUCH.into());
        }
        let r = shapes
            .iter()
            .map(|s| {
                s.loops()
                    .map(|l| l.iter().map(|&p| snap.back(p)).collect())
                    .collect()
            })
            .collect();
        return Ok((r, true));
    }
    for i in 0..n {
        let hole = around[i].len() % 2 == 1;
        if (area[i] > 0) == hole {
            loops[i].reverse();
        }
    }
    let mut out: Regions = Vec::new();
    let mut slot = vec![usize::MAX; n];
    for i in 0..n {
        if around[i].len() % 2 == 0 {
            slot[i] = out.len();
            out.push(vec![std::mem::take(&mut loops[i])]);
        }
    }
    for i in 0..n {
        if around[i].len() % 2 == 1 {
            // The innermost loop around it has the most loops around itself.
            let parent = around[i]
                .iter()
                .copied()
                .max_by_key(|&j| around[j].len())
                .expect("an odd count");
            out[slot[parent]].push(std::mem::take(&mut loops[i]));
        }
    }
    Ok((out, false))
}

/// The faces of filled outlines, whose positions are in the soup.
struct Filled {
    regions: Regions,
    /// The cap outlines: `regions` moved by the offset.
    cap: Regions,
    /// Cap triangles per region; none for a region without holes, whose cap
    /// is one face.
    tris: Vec<Vec<[u32; 3]>>,
    /// Per region: its first position, and its points per ring.
    bases: Vec<usize>,
    sizes: Vec<usize>,
    rings: Vec<(f64, f64)>,
    front: bool,
    back: bool,
    /// The drawing's box: least x and y, longest side.
    uv: ([f64; 2], f64),
}

impl Filled {
    /// Every face, always in the same order.
    fn faces(&self, f: &mut Emit<'_>) {
        let nr = self.rings.len();
        for (part, want, ring) in [
            (Part::Front, self.front, nr - 1),
            (Part::Back, self.back, 0),
        ] {
            if !want {
                continue;
            }
            for (g, r) in self.cap.iter().enumerate() {
                let b = (self.bases[g] + ring * self.sizes[g]) as u32;
                let mut q: Vec<[f64; 2]> =
                    r.iter().flatten().map(|&p| box_uv(self.uv, p)).collect();
                if self.tris[g].is_empty() {
                    let mut v: Vec<u32> = (0..q.len() as u32).map(|k| b + k).collect();
                    if part == Part::Back {
                        v.reverse();
                        q.reverse();
                    }
                    f(part, &v, &q);
                    continue;
                }
                for t in &self.tris[g] {
                    let t = if part == Part::Back {
                        [t[2], t[1], t[0]]
                    } else {
                        *t
                    };
                    f(part, &t.map(|k| b + k), &t.map(|k| q[k as usize]));
                }
            }
        }
        // Wall length up to each ring, as a fraction.
        let mut across = vec![0.0f64];
        for w in self.rings.windows(2) {
            let (dx, dz) = (w[1].0 - w[0].0, w[1].1 - w[0].1);
            across.push(across[across.len() - 1] + (dx * dx + dz * dz).sqrt());
        }
        let wall = across[nr - 1].max(1e-300);
        let mut acc: Vec<f64> = Vec::new();
        for i in 0..nr - 1 {
            let part = if self.rings[i].0 == self.rings[i + 1].0 {
                Part::Side
            } else {
                Part::Bevel
            };
            let (v0, v1) = (across[i] / wall, across[i + 1] / wall);
            for (g, r) in self.regions.iter().enumerate() {
                let n = self.sizes[g];
                let (a, b) = (
                    (self.bases[g] + i * n) as u32,
                    (self.bases[g] + (i + 1) * n) as u32,
                );
                let mut at = 0u32;
                for l in r {
                    let m = l.len();
                    acc.clear();
                    acc.push(0.0);
                    for k in 0..m {
                        let (p, q) = (l[k], l[(k + 1) % m]);
                        let (dx, dy) = (q[0] - p[0], q[1] - p[1]);
                        acc.push(acc[k] + (dx * dx + dy * dy).sqrt());
                    }
                    let t = acc[m].max(1e-300);
                    for k in 0..m {
                        let (k0, k1) = (at + k as u32, at + ((k + 1) % m) as u32);
                        let (u0, u1) = (acc[k] / t, acc[k + 1] / t);
                        f(
                            part,
                            &[a + k0, a + k1, b + k1, b + k0],
                            &[[u0, v0], [u1, v0], [u1, v1], [u0, v1]],
                        );
                    }
                    at += m as u32;
                }
            }
        }
    }
}

/// Appends the solids of a flat curve's closed splines (first, to an empty
/// soup).
fn fill_into(
    out: &mut Soup,
    loops: Vec<Vec<[f64; 2]>>,
    o: &CurveMeshOptions<'_>,
    warnings: &mut Vec<String>,
) -> Result<Filled, String> {
    let rings = outline_rings(o);
    let mut work = Work::new(MAX_WORK);
    let margin = (o.bevel_depth + o.offset.abs()) * MITER_LIMIT;
    let snap = Snap::new(&loops, margin);
    let uv = uv_box(loops.iter().flatten().copied());
    let (regions, merged) = regions(loops, &snap, &mut work)?;
    if merged {
        warnings.push(
            "the outlines cross or touch each other; overlapping parts were merged before filling"
                .into(),
        );
    }
    if regions.is_empty() {
        return Err("the closed outlines enclose no area".into());
    }
    // Outward directions, and the outline moved outwards by w.
    let dirs: Vec<Vec<Vec<[f64; 2]>>> = regions
        .iter()
        .map(|r| r.iter().map(|l| geom::miters(l, MITER_LIMIT)).collect())
        .collect();
    let moved = |w: f64| -> Regions {
        regions
            .iter()
            .zip(&dirs)
            .map(|(r, d)| {
                r.iter()
                    .zip(d)
                    .map(|(l, m)| {
                        l.iter()
                            .zip(m)
                            .map(|(p, m)| [p[0] - m[0] * w, p[1] - m[1] * w])
                            .collect()
                    })
                    .collect()
            })
            .collect()
    };
    let flat_loops = |r: &Regions| -> Vec<Vec<IP>> {
        let l: Vec<Vec<[f64; 2]>> = r.iter().flatten().cloned().collect();
        snap.loops(&l)
    };
    let widest = o.offset + o.bevel_depth;
    if o.offset != 0.0 || widest != 0.0 {
        let base = flat_loops(&regions);
        let folds = [o.offset, widest]
            .iter()
            .any(|&w| w != 0.0 && !geom::loops_valid(&flat_loops(&moved(w)), &base, &mut work));
        if folds {
            warnings.push(
                "bevel_depth or offset is too large for these outlines: the moved outline folds over itself or closes a hole; lower it"
                    .into(),
            );
        }
    }
    let cap = moved(o.offset);
    let (front, back) = (
        matches!(o.fill, Fill::Both | Fill::Front),
        matches!(o.fill, Fill::Both | Fill::Back),
    );
    let nr = rings.len();
    let sheet = nr == 1;
    let height = rings[nr - 1].1 - rings[0].1;
    debug_assert!(sheet || height > 0.0);
    // Every ring's points, region by region: base[g] + ring * size[g] + k.
    let sizes: Vec<usize> = regions
        .iter()
        .map(|r| r.iter().map(Vec::len).sum())
        .collect();
    let mut bases = Vec::with_capacity(regions.len());
    let mut b = out.pos.len();
    for s in &sizes {
        bases.push(b);
        b += s * nr;
    }
    out.pos.resize(b, [0.0; 3]);
    for (i, &(w, z)) in rings.iter().enumerate() {
        let same = i > 0 && rings[i - 1].0 == w;
        let m = if same {
            None
        } else {
            Some(moved(o.offset + w))
        };
        for (g, &n) in sizes.iter().enumerate() {
            let at = bases[g] + i * n;
            match &m {
                None => {
                    for k in 0..n {
                        let q = out.pos[at - n + k];
                        out.pos[at + k] = [q[0], q[1], z as f32];
                    }
                }
                Some(m) => {
                    for (k, p) in m[g].iter().flatten().enumerate() {
                        out.pos[at + k] = [p[0] as f32, p[1] as f32, z as f32];
                    }
                }
            }
        }
    }
    let mut tris: Vec<Vec<[u32; 3]>> = Vec::with_capacity(cap.len());
    let mut forced = 0;
    for r in &cap {
        if r.len() == 1 {
            tris.push(Vec::new());
            continue;
        }
        let mut id = 0u32;
        let mut tagged: Vec<Vec<(IP, u32)>> = r
            .iter()
            .map(|l| {
                l.iter()
                    .map(|&p| {
                        id += 1;
                        (snap.grid(p), id - 1)
                    })
                    .collect()
            })
            .collect();
        let holes = tagged.split_off(1);
        let (t, f) = geom::triangulate(&tagged[0], &holes, &mut work);
        forced += f;
        tris.push(t);
    }
    if work.over() {
        return Err(TOO_MUCH.into());
    }
    if forced > 0 {
        warnings.push(format!(
            "{forced} fill triangles had to be forced (the outline touches itself); query validate and check the caps"
        ));
    }
    let fill = Filled {
        regions,
        cap,
        tris,
        bases,
        sizes,
        rings,
        front,
        // A sheet has one side only.
        back: back && !(sheet && front),
        uv,
    };
    let (mut nc, mut nf) = (0, 0);
    fill.faces(&mut |_, v, _| {
        nc += v.len();
        nf += 1;
    });
    out.corners.reserve_exact(nc);
    out.offsets.reserve_exact(nf);
    fill.faces(&mut |part, v, _| {
        let from = out.faces();
        out.corners.extend_from_slice(v);
        out.offsets.push(out.corners.len() as u32);
        out.mark(part, from);
    });
    Ok(fill)
}

/// Builds the mesh of `c` (see the module docs). `Err` names the option at
/// fault and what is wrong. The caller checks sizes with
/// [`predict_curve_faces`].
pub fn curve_to_mesh(
    c: &Curve,
    o: &CurveMeshOptions<'_>,
) -> Result<CurveMesh, (&'static str, String)> {
    if let Err((i, f, why)) = c.check() {
        return Err(("object", format!("splines[{i}].{f}: {why}")));
    }
    for (f, x) in [
        ("bevel_depth", o.bevel_depth),
        ("extrude", o.extrude),
        ("offset", o.offset),
    ] {
        if !(x.is_finite() && x.abs() <= 1e9) {
            return Err((f, format!("must be a number up to 1e9, got {x}")));
        }
    }
    if o.bevel_resolution > MAX_BEVEL_RESOLUTION {
        return Err((
            "bevel_resolution",
            format!(
                "must be 0..={MAX_BEVEL_RESOLUTION}, got {}",
                o.bevel_resolution
            ),
        ));
    }
    let taper = match o.taper {
        None => None,
        Some(t) => Some(Taper::new(t).map_err(|e| ("taper", e))?),
    };
    if predict_curve_faces(c, o) >= (crate::mesh::DEAD / 16) as u64 {
        return Err((
            "resolution",
            "the mesh would have more than about 250 million faces; lower resolution or bevel_resolution"
                .into(),
        ));
    }
    let secs = sections(o);
    let mut warnings = Vec::new();
    let mut skipped = Vec::new();
    let mut out = Soup {
        pos: Vec::new(),
        corners: Vec::new(),
        offsets: vec![0],
        uvs: Vec::new(),
        parts: Vec::new(),
    };
    let mut outlines: Vec<Vec<[f64; 2]>> = Vec::new();
    let mut swept: Vec<CurvePath> = Vec::new();
    for (i, s) in c.splines.iter().enumerate() {
        match path(s, c.twist, c.flat) {
            Some(p) if filled(c, i, o) && p.cyclic => {
                outlines.push(p.points.iter().map(|q| [q[0], q[1]]).collect());
            }
            Some(p) => swept.push(p),
            None => skipped.push(i),
        }
    }
    if swept.is_empty() && outlines.is_empty() {
        return Err((
            "object",
            "no spline has two distinct points, so there is nothing to build".into(),
        ));
    }
    if !swept.is_empty() && secs.is_empty() {
        if outlines.is_empty() {
            return Err((
                "bevel_depth",
                "nothing to build: bevel_depth and extrude are 0 and there is no profile".into(),
            ));
        }
        warnings.push(format!(
            "{} open spline(s) made nothing: an open spline needs bevel_depth, extrude or a profile",
            swept.len()
        ));
        swept.clear();
    }
    let flat = c.flat;
    let built: Vec<(Vec<f64>, Option<Vec<f64>>)> = swept
        .iter()
        .map(|p| {
            (
                scales(p, taper.as_ref(), o.taper_mode),
                flat.then(|| miters(p)),
            )
        })
        .collect();
    if outlines.is_empty() && swept.len() == 1 && secs.len() == 1 && secs[0].closed {
        let (sc, m) = &built[0];
        if sc.iter().all(|&x| x > 0.0) {
            let mut r = tube(&swept[0], &secs[0], sc, m.as_deref(), o.caps);
            r.skipped = skipped;
            r.warnings = warnings;
            return Ok(r);
        }
    }
    let mut fill = None;
    if !outlines.is_empty() {
        if !o.profiles.is_empty() {
            return Err((
                "profile",
                "a filled flat curve has no cross-section to replace; pass \"fill\":\"none\" to sweep the profile along the outline".into(),
            ));
        }
        fill = Some(fill_into(&mut out, outlines, o, &mut warnings).map_err(|e| ("fill", e))?);
    }
    for (p, (sc, m)) in swept.iter().zip(&built) {
        for s in &secs {
            sweep_into(&mut out, p, s, sc, m.as_deref(), o.caps);
        }
    }
    if out.faces() == 0 {
        return Err((
            "taper",
            "every point's radius or taper is 0, so nothing is left".into(),
        ));
    }
    let parts = std::mem::take(&mut out.parts);
    let mesh = out
        .into_mesh(fill)
        .map_err(|e| ("object", format!("the surface could not be built: {e}")))?;
    Ok(CurveMesh {
        mesh,
        parts,
        skipped,
        warnings,
    })
}

/// The splines of `c` as cross-section outlines ([`Profile`]): x to
/// the right, y up; z is not read.
pub fn profiles_of(c: &Curve) -> Vec<Profile> {
    c.splines
        .iter()
        .filter_map(|s| path(s, c.twist, c.flat))
        .map(|p| Profile {
            points: p.points.iter().map(|q| [q[0], q[1]]).collect(),
            closed: p.cyclic,
        })
        .collect()
}

/// The unit normal of a face loop (tests).
#[cfg(test)]
pub(super) fn normal(p: &[Point3]) -> V3 {
    let mut n = [0.0; 3];
    for i in 0..p.len() {
        n = add(
            n,
            super::sample::cross(
                super::sample::d3(p[i]),
                super::sample::d3(p[(i + 1) % p.len()]),
            ),
        );
    }
    mul(n, 1.0 / len(n).max(1e-300))
}
