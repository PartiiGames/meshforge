//! Helices and screw threads, Y-up.
//!
//! - [`helix_points`]: a helix as a polyline (a path for sweeps, cables,
//!   springs): `turns` turns of `pitch` rise each, starting at `(radius, 0, 0)`
//!   and rising along +Y, the radius scaled linearly to `radius * taper` at
//!   the end. A right-handed helix turns counter-clockwise seen from above
//!   (+Y towards -Y): from +X towards -Z.
//! - [`helix_tube`]: a circle swept along that path (a spring, a coil),
//!   closed with flat caps. The circle is carried with rotation-minimising
//!   frames (double reflection, Wang, Jüttler, Zheng and Liu, "Computation of
//!   rotation minimizing frames", ACM TOG 2008), so the tube does not twist.
//!   This is a minimal stand-alone sweep; it is meant to be unified with the
//!   general sweep op later.
//! - [`screw_thread`]: a bolt-style threaded rod: a closed shell whose
//!   radius at height `y` and angle `θ` follows a trapezoid thread profile in
//!   the phase `y / pitch - θ / 2π`. Every vertex row is a full circle, so the
//!   shell is a clean closed 2-manifold whatever the parameters.
//!
//! All outputs carry a corner `uv0` layer like the primitives.

use crate::math::{add, cross, dot, length, normalize, scale, sub, Point3, Vec3};
use crate::mesh::Mesh;
use std::f32::consts::TAU;

/// Most polyline points / rings a helix may have.
pub const MAX_HELIX_POINTS: usize = 1 << 20;

/// Helix path parameters.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct HelixOptions {
    /// Start radius (> 0).
    pub radius: f32,
    /// Rise per turn (> 0).
    pub pitch: f32,
    /// Number of turns (> 0; fractions allowed).
    pub turns: f32,
    /// End radius as a fraction of `radius` (>= 0; 1 = cylinder, < 1 cone).
    pub taper: f32,
    /// Left-handed (clockwise seen from above) instead of right-handed.
    pub left_handed: bool,
    /// Polyline segments per turn (>= 3).
    pub segments_per_turn: u32,
}

impl Default for HelixOptions {
    fn default() -> Self {
        HelixOptions {
            radius: 0.5,
            pitch: 0.25,
            turns: 3.0,
            taper: 1.0,
            left_handed: false,
            segments_per_turn: 32,
        }
    }
}

/// Why a helix or thread could not be built. The message says how to fix it.
#[derive(Clone, Debug, PartialEq)]
pub struct HelixError {
    /// The offending parameter.
    pub field: &'static str,
    /// What is wrong and what to change.
    pub reason: String,
}

impl std::fmt::Display for HelixError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}: {}", self.field, self.reason)
    }
}
impl std::error::Error for HelixError {}

fn bad(field: &'static str, reason: impl Into<String>) -> HelixError {
    HelixError {
        field,
        reason: reason.into(),
    }
}

fn positive(field: &'static str, v: f32) -> Result<(), HelixError> {
    if v.is_finite() && v > 0.0 {
        Ok(())
    } else {
        Err(bad(field, format!("must be a finite number > 0, got {v}")))
    }
}

/// `ceil(x)`, but values within a relative 1e-5 of an integer round to it
/// (so `0.6 / 0.05 * 12` is 144, not 145 from f32 noise); at least 1,
/// saturating.
fn count_ceil(x: f64) -> u64 {
    if !x.is_finite() {
        return if x > 0.0 { u64::MAX } else { 1 };
    }
    let r = x.round();
    let c = if (x - r).abs() <= 1e-5 * x.abs().max(1.0) {
        r
    } else {
        x.ceil()
    };
    c.max(1.0) as u64
}

/// Number of polyline segments of a helix (validated options).
pub fn helix_segments(o: &HelixOptions) -> usize {
    count_ceil(o.turns as f64 * o.segments_per_turn as f64).min(usize::MAX as u64) as usize
}

fn check_helix(o: &HelixOptions) -> Result<usize, HelixError> {
    positive("radius", o.radius)?;
    positive("pitch", o.pitch)?;
    positive("turns", o.turns)?;
    if !(o.taper.is_finite() && o.taper >= 0.0) {
        return Err(bad(
            "taper",
            format!(
                "must be >= 0 (1 = straight coil, 0.5 = ends at half the radius), got {}",
                o.taper
            ),
        ));
    }
    if !(3..=4096).contains(&o.segments_per_turn) {
        return Err(bad(
            "segments_per_turn",
            format!("must be in 3..=4096, got {}", o.segments_per_turn),
        ));
    }
    let n = helix_segments(o);
    if n >= MAX_HELIX_POINTS {
        return Err(bad(
            "turns",
            format!(
                "turns * segments_per_turn = {n} is over {MAX_HELIX_POINTS} points; lower turns or segments_per_turn"
            ),
        ));
    }
    Ok(n)
}

fn helix_at(o: &HelixOptions, s: f32) -> Point3 {
    // s in [0, 1] along the whole helix.
    let theta = TAU * o.turns * s;
    let r = o.radius * (1.0 + (o.taper - 1.0) * s);
    let z = if o.left_handed { 1.0 } else { -1.0 };
    [r * theta.cos(), o.pitch * o.turns * s, z * r * theta.sin()]
}

/// The helix as `helix_segments + 1` points, start to end.
pub fn helix_points(o: &HelixOptions) -> Result<Vec<Point3>, HelixError> {
    let n = check_helix(o)?;
    Ok((0..=n).map(|i| helix_at(o, i as f32 / n as f32)).collect())
}

/// Faces of [`helix_tube`] (side quads plus two caps when `capped`).
pub fn predict_helix_tube_faces(o: &HelixOptions, tube_segments: u32, capped: bool) -> u64 {
    count_ceil(o.turns.max(0.0) as f64 * o.segments_per_turn as f64)
        .saturating_mul(tube_segments as u64)
        .saturating_add(2 * capped as u64)
}

/// Rotation-minimising normals along a polyline with unit tangents
/// (double reflection), starting from `n0` (made orthogonal to the first
/// tangent).
pub fn rotation_minimizing_normals(pts: &[Point3], tangents: &[Vec3], n0: Vec3) -> Vec<Vec3> {
    let mut out = Vec::with_capacity(pts.len());
    if pts.is_empty() {
        return out;
    }
    let t0 = tangents[0];
    let mut r = normalize(sub(n0, scale(t0, dot(n0, t0))));
    out.push(r);
    for i in 0..pts.len() - 1 {
        let v1 = sub(pts[i + 1], pts[i]);
        let c1 = dot(v1, v1);
        if c1 <= 1e-30 {
            out.push(r);
            continue;
        }
        let rl = sub(r, scale(v1, 2.0 / c1 * dot(v1, r)));
        let tl = sub(tangents[i], scale(v1, 2.0 / c1 * dot(v1, tangents[i])));
        let v2 = sub(tangents[i + 1], tl);
        let c2 = dot(v2, v2);
        r = if c2 <= 1e-30 {
            rl
        } else {
            sub(rl, scale(v2, 2.0 / c2 * dot(v2, rl)))
        };
        // Re-orthogonalise against drift.
        let t = tangents[i + 1];
        r = normalize(sub(r, scale(t, dot(r, t))));
        out.push(r);
    }
    out
}

/// Six times the signed volume of the soup's shell (fan triangles), summed
/// in f64 about the soup's first vertex rather than the origin, so a shell
/// far from the origin or with large coordinates keeps its sign.
fn soup_volume(p: &[Point3], soup: &Soup) -> f64 {
    let Some(&first) = soup.corners.first() else {
        return 0.0;
    };
    let o = p[first as usize];
    let rel = |v: u32| {
        let q = p[v as usize];
        [
            q[0] as f64 - o[0] as f64,
            q[1] as f64 - o[1] as f64,
            q[2] as f64 - o[2] as f64,
        ]
    };
    let mut vol = 0.0f64;
    for f in soup.offsets.windows(2) {
        let f = &soup.corners[f[0] as usize..f[1] as usize];
        let a = rel(f[0]);
        for k in 1..f.len() - 1 {
            let (b, c) = (rel(f[k]), rel(f[k + 1]));
            vol += a[0] * (b[1] * c[2] - b[2] * c[1])
                + a[1] * (b[2] * c[0] - b[0] * c[2])
                + a[2] * (b[0] * c[1] - b[1] * c[0]);
        }
    }
    vol
}

/// Builds a mesh from polygons, turning every face over if the shell's
/// signed volume is negative (so closed shells face outwards).
fn build_outward(p: &[Point3], mut soup: Soup) -> Mesh {
    if soup_volume(p, &soup) < 0.0 {
        soup.reverse_faces();
    }
    soup.into_mesh(p, "valid generated shell")
}

/// The capped helix tube's shell, outward: the same mesh as
/// [`build_outward`] (same vertex, half-edge, edge and face order, same UV
/// layer), but built straight from the tube's known edge pairing instead of
/// the general polygon-soup builder. `soup` is `n - 1` rows of `ts` quads
/// `[(i,k), (i+1,k), (i+1,k+1), (i,k+1)]` then the two caps of
/// `helix_tube_with_length`.
fn build_outward_tube(p: Vec<Point3>, mut soup: Soup, n: usize, ts: usize) -> Mesh {
    if force_builder() {
        return build_outward(&p, soup);
    }
    let reversed = soup_volume(&p, &soup) < 0.0;
    if reversed {
        soup.reverse_faces();
    }
    #[cfg(test)]
    DIRECT_REVERSED.with(|r| r.set(r.get() + reversed as usize));
    let partner = tube_partners(n, ts, reversed);
    closed_mesh(p, &soup, &partner)
}

#[cfg(test)]
thread_local! {
    static FORCE_BUILDER: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    /// Direct tube builds that turned the soup over (test coverage).
    static DIRECT_REVERSED: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}
#[cfg(test)]
fn force_builder() -> bool {
    FORCE_BUILDER.with(|f| f.get())
}
#[cfg(not(test))]
#[inline(always)]
fn force_builder() -> bool {
    false
}

/// For each corner of the capped tube soup (see [`build_outward_tube`]),
/// the corner whose edge runs the other way along the same undirected edge.
/// With `reversed`, every face of the soup has been turned over.
fn tube_partners(n: usize, t: usize, reversed: bool) -> Vec<u32> {
    let c0 = 4 * (n - 1) * t; // first corner of the start cap
    let c1 = c0 + t; // first corner of the end cap
    let quad = |i: usize, k: usize| (4 * (i * t + k)) as u32;
    // Unreversed layout (corner -> partner corner).
    let mut old: Vec<u32> = Vec::with_capacity(c1 + t);
    for i in 0..n - 1 {
        for k in 0..t {
            // (i,k) -> (i+1,k) against (i+1,k) -> (i,k) of quad k-1.
            old.push(quad(i, if k == 0 { t - 1 } else { k - 1 }) + 2);
            // (i+1,k) -> (i+1,k+1) against the next row's corner 3, or the end cap.
            old.push(if i + 2 < n {
                quad(i + 1, k) + 3
            } else {
                (c1 + (2 * t - 2 - k) % t) as u32
            });
            // (i+1,k+1) -> (i,k+1) against quad k+1's corner 0.
            old.push(quad(i, if k + 1 == t { 0 } else { k + 1 }));
            // (i,k+1) -> (i,k) against the previous row's corner 1, or the start cap.
            old.push(if i > 0 {
                quad(i - 1, k) + 1
            } else {
                (c0 + k) as u32
            });
        }
    }
    // Start cap corner m: (0,m) -> (0,m+1).
    old.extend((0..t).map(|m| quad(0, m) + 3));
    // End cap corner m: (n-1,k+1) -> (n-1,k), k = (t-2-m) mod t.
    old.extend((0..t).map(|m| quad(n - 2, (2 * t - 2 - m) % t) + 1));
    if !reversed {
        return old;
    }
    // Turning a face of `l` corners starting at `s` over moves the edge of
    // corner `s + x` (reversed) to corner `s + (l-2-x) mod l`; an involution.
    let flip = |c: usize| -> usize {
        if c < c0 {
            (c & !3) | ((6 - (c & 3)) & 3)
        } else {
            let s = if c < c1 { c0 } else { c1 };
            s + (2 * t - 2 - (c - s)) % t
        }
    };
    (0..c1 + t)
        .map(|c| flip(old[flip(c)] as usize) as u32)
        .collect()
}

/// A closed 2-manifold from a clean soup (no repeated or unused vertices,
/// every corner paired) and its corner pairing: the same arrays as the
/// general builder gives for it, plus the soup's UVs.
fn closed_mesh(p: Vec<Point3>, soup: &Soup, partner: &[u32]) -> Mesh {
    use crate::mesh::{HalfEdge, NONE};
    let (fv, off) = (&soup.corners, &soup.offsets);
    let nc = fv.len();
    // Edges in corner order: a corner met first takes half-edge 2e, its
    // partner 2e+1.
    let mut c2h: Vec<u32> = vec![NONE; nc];
    let mut ne: u32 = 0;
    for c in 0..nc {
        if c2h[c] == NONE {
            c2h[c] = 2 * ne;
            c2h[partner[c] as usize] = 2 * ne + 1;
            ne += 1;
        }
    }
    debug_assert_eq!(2 * ne as usize, nc);
    let blank = HalfEdge {
        from: NONE,
        next: NONE,
        prev: NONE,
        face: NONE,
    };
    let mut he: Vec<HalfEdge> = vec![blank; nc];
    let mut v_he: Vec<u32> = vec![NONE; p.len()];
    let mut f_he: Vec<u32> = Vec::with_capacity(off.len() - 1);
    for (f, w) in off.windows(2).enumerate() {
        let (s, e) = (w[0] as usize, w[1] as usize);
        f_he.push(c2h[s]);
        for c in s..e {
            let cn = if c + 1 == e { s } else { c + 1 };
            let cp = if c == s { e - 1 } else { c - 1 };
            he[c2h[c] as usize] = HalfEdge {
                from: fv[c],
                next: c2h[cn],
                prev: c2h[cp],
                face: f as u32,
            };
            // Each vertex's first corner names its outgoing half-edge.
            let v = &mut v_he[fv[c] as usize];
            if *v == NONE {
                *v = c2h[c];
            }
        }
    }
    let mut m = Mesh {
        v_he,
        pos: p,
        he,
        f_he,
        ..Mesh::default()
    };
    let layer = m
        .add_attr(
            crate::attr::AttrDomain::Corner,
            crate::attr::UV0,
            crate::attr::AttrKind::Vec2,
        )
        .as_vec2_mut()
        .expect("vec2");
    for (c, &h) in c2h.iter().enumerate() {
        layer[h as usize] = soup.uvs[c];
    }
    debug_assert!(m.validate().is_ok(), "{:?}", m.validate());
    m
}

/// Faces as flat corner lists with one UV per corner.
struct Soup {
    corners: Vec<u32>,
    offsets: Vec<u32>,
    uvs: Vec<[f32; 2]>,
}

impl Soup {
    fn with_capacity(faces: usize, corners: usize) -> Soup {
        let mut offsets = Vec::with_capacity(faces + 1);
        offsets.push(0);
        Soup {
            corners: Vec::with_capacity(corners),
            offsets,
            uvs: Vec::with_capacity(corners),
        }
    }
    fn push(&mut self, v: impl IntoIterator<Item = u32>, uv: impl IntoIterator<Item = [f32; 2]>) {
        self.corners.extend(v);
        self.uvs.extend(uv);
        debug_assert_eq!(self.corners.len(), self.uvs.len());
        self.offsets.push(self.corners.len() as u32);
    }
    /// Flips every face (corners and their UVs together).
    fn reverse_faces(&mut self) {
        for f in self.offsets.windows(2) {
            let r = f[0] as usize..f[1] as usize;
            self.corners[r.clone()].reverse();
            self.uvs[r].reverse();
        }
    }
    fn into_mesh(self, p: &[Point3], what: &str) -> Mesh {
        let mut m =
            Mesh::from_flat_polygons_no_report(p, &self.corners, &self.offsets).expect(what);
        crate::primitives::assign_uvs(&mut m, &self.uvs);
        m
    }
}

/// A tube of `tube_radius` swept along the helix: `tube_segments` (>= 3)
/// around, one ring per helix point, flat n-gon caps when `capped`.
/// Refuses parameters that would make the tube cut into itself.
pub fn helix_tube(
    o: &HelixOptions,
    tube_radius: f32,
    tube_segments: u32,
    capped: bool,
) -> Result<Mesh, HelixError> {
    helix_tube_with_length(o, tube_radius, tube_segments, capped).map(|(m, _)| m)
}

/// Like [`helix_tube`], also returning the path length.
pub fn helix_tube_with_length(
    o: &HelixOptions,
    tube_radius: f32,
    tube_segments: u32,
    capped: bool,
) -> Result<(Mesh, f32), HelixError> {
    let pts = helix_points(o)?;
    let len = polyline_length(&pts);
    positive("tube_radius", tube_radius)?;
    if !(3..=1024).contains(&tube_segments) {
        return Err(bad(
            "tube_segments",
            format!("must be in 3..=1024, got {tube_segments}"),
        ));
    }
    let r_min = o.radius * o.taper.min(1.0);
    if tube_radius >= r_min {
        return Err(bad(
            "tube_radius",
            format!(
                "{tube_radius} must be below the smallest helix radius {r_min} (radius x min(taper, 1)), or the tube crosses the axis; lower tube_radius or raise radius/taper"
            ),
        ));
    }
    // From about three quarters of a turn the tube can meet itself one turn
    // up (at exactly one turn the end cap sits `pitch` above the start).
    if o.turns >= 0.75 && 2.0 * tube_radius >= o.pitch {
        return Err(bad(
            "tube_radius",
            format!(
                "2 x tube_radius ({}) must be below pitch ({}) or neighbouring turns overlap; lower tube_radius or raise pitch",
                2.0 * tube_radius,
                o.pitch
            ),
        ));
    }
    let n = pts.len();
    let verts = (n as u64).saturating_mul(tube_segments as u64);
    if verts >= MAX_HELIX_POINTS as u64 * 4 {
        return Err(bad(
            "turns",
            format!(
                "turns x segments_per_turn x tube_segments = {verts} vertices is over {}; lower turns, segments_per_turn or tube_segments",
                MAX_HELIX_POINTS * 4
            ),
        ));
    }
    let tangents: Vec<Vec3> = (0..n)
        .map(|i| {
            let a = pts[i.saturating_sub(1)];
            let b = pts[(i + 1).min(n - 1)];
            normalize(sub(b, a))
        })
        .collect();
    // Start with the normal pointing away from the axis.
    let n0 = [pts[0][0], 0.0, pts[0][2]];
    let normals = rotation_minimizing_normals(&pts, &tangents, n0);
    let ts = tube_segments as usize;
    // cos/sin around the ring, once.
    let ring: Vec<(f32, f32)> = (0..ts)
        .map(|k| {
            let a = TAU * k as f32 / ts as f32;
            (a.cos(), a.sin())
        })
        .collect();
    let mut p: Vec<Point3> = Vec::with_capacity(n * ts);
    for i in 0..n {
        let nn = normals[i];
        let bb = cross(tangents[i], nn);
        for &(c, sn) in &ring {
            let d = add(scale(nn, c), scale(bb, sn));
            p.push(add(pts[i], scale(d, tube_radius)));
        }
    }
    if !p.iter().all(|q| q.iter().all(|c| c.is_finite())) {
        return Err(bad(
            "radius",
            "the tube's vertices overflow f32 (radius, pitch x turns or tube_radius too large); scale the helix down and scale the object afterwards",
        ));
    }
    let soup = tube_soup(n, &ring, capped);
    if !capped {
        return Ok((build_open_tube(&p, soup, &pts), len));
    }
    Ok((build_outward_tube(p, soup, n, ts), len))
}

/// The tube's faces: `n - 1` rows of quads
/// `[(i,k), (i+1,k), (i+1,k+1), (i,k+1)]` around rings of `ring.len()`
/// vertices, then (when `capped`) the start and end caps.
fn tube_soup(n: usize, ring: &[(f32, f32)], capped: bool) -> Soup {
    let ts = ring.len();
    let id = |i: usize, k: usize| (i * ts + k % ts) as u32;
    let mut soup = Soup::with_capacity((n - 1) * ts + 2, 4 * (n - 1) * ts + 2 * ts);
    for i in 0..n - 1 {
        let (u0, u1) = (i as f32 / (n - 1) as f32, (i + 1) as f32 / (n - 1) as f32);
        for k in 0..ts {
            let (v0, v1) = (k as f32 / ts as f32, (k + 1) as f32 / ts as f32);
            soup.push(
                [id(i, k), id(i + 1, k), id(i + 1, k + 1), id(i, k + 1)],
                [[u0, v0], [u1, v0], [u1, v1], [u0, v1]],
            );
        }
    }
    if capped {
        let cap_uv = |k: usize| [0.5 + 0.5 * ring[k].0, 0.5 + 0.5 * ring[k].1];
        // Ring 0's quads use its edges k+1 -> k, ring n-1's k -> k+1: the
        // caps take the opposite directions.
        soup.push((0..ts).map(|k| id(0, k)), (0..ts).map(cap_uv));
        soup.push(
            (0..ts).rev().map(|k| id(n - 1, k)),
            (0..ts).rev().map(cap_uv),
        );
    }
    soup
}

/// Open tube: orient by the first quad (outward = away from the path).
fn build_open_tube(p: &[Point3], mut soup: Soup, path: &[Point3]) -> Mesh {
    let f = &soup.corners[..soup.offsets[1] as usize];
    let (a, b, c) = (p[f[0] as usize], p[f[1] as usize], p[f[2] as usize]);
    let fnrm = cross(sub(b, a), sub(c, a));
    let out = sub(a, path[0]);
    if dot(fnrm, out) < 0.0 {
        soup.reverse_faces();
    }
    soup.into_mesh(p, "valid generated tube")
}

/// Screw thread parameters (a threaded rod along Y, centred at the origin).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ThreadOptions {
    /// Major (outer, crest) radius (> 0).
    pub radius: f32,
    /// Rod length along Y (> 0).
    pub length: f32,
    /// Distance between neighbouring crests (> 0).
    pub pitch: f32,
    /// Crest to root, radially (0 < depth < radius).
    pub depth: f32,
    /// Vertices around (>= 8).
    pub segments: u32,
    /// Vertex rows per pitch (>= 4); more = sharper crests.
    pub rows_per_pitch: u32,
    /// Left-handed thread.
    pub left_handed: bool,
    /// Fade the thread out over one pitch at both ends (true), so the
    /// end caps are plain circles of the root radius.
    pub runout: bool,
}

impl Default for ThreadOptions {
    fn default() -> Self {
        ThreadOptions {
            radius: 0.25,
            length: 1.0,
            pitch: 0.1,
            depth: 0.06,
            segments: 32,
            rows_per_pitch: 12,
            left_handed: false,
            runout: true,
        }
    }
}

/// Rows of vertices along the rod (validated options).
fn thread_rows(o: &ThreadOptions) -> u64 {
    count_ceil(o.length as f64 / o.pitch as f64 * o.rows_per_pitch as f64)
}

/// Faces of [`screw_thread`]: side quads plus two caps.
pub fn predict_thread_faces(o: &ThreadOptions) -> u64 {
    if !(o.length.is_finite() && o.pitch.is_finite() && o.pitch > 0.0 && o.length > 0.0) {
        return 0;
    }
    thread_rows(o)
        .saturating_mul(o.segments as u64)
        .saturating_add(2)
}

/// The trapezoid profile in [0, 1] at phase `u` (1 = crest): flat crest and
/// root of 1/4 pitch each, straight flanks between.
fn profile(u: f32) -> f32 {
    let d = (u - u.round()).abs(); // 0 at a crest, 0.5 at a root
    ((0.375 - d) / 0.25).clamp(0.0, 1.0)
}

/// A threaded rod along Y from `-length/2` to `length/2`: a closed,
/// outward-facing 2-manifold (side quads and two n-gon caps).
pub fn screw_thread(o: &ThreadOptions) -> Result<Mesh, HelixError> {
    positive("radius", o.radius)?;
    positive("length", o.length)?;
    positive("pitch", o.pitch)?;
    positive("depth", o.depth)?;
    if o.depth >= o.radius {
        return Err(bad(
            "depth",
            format!(
                "{} must be below radius {} (the root radius is radius - depth); lower depth",
                o.depth, o.radius
            ),
        ));
    }
    if !(8..=1024).contains(&o.segments) {
        return Err(bad(
            "segments",
            format!("must be in 8..=1024, got {}", o.segments),
        ));
    }
    if !(4..=256).contains(&o.rows_per_pitch) {
        return Err(bad(
            "rows_per_pitch",
            format!("must be in 4..=256, got {}", o.rows_per_pitch),
        ));
    }
    let rows = thread_rows(o);
    if rows.saturating_mul(o.segments as u64) >= MAX_HELIX_POINTS as u64 * 4 {
        return Err(bad(
            "length",
            format!(
                "length / pitch x rows_per_pitch x segments is over {} vertices; raise pitch or lower length, rows_per_pitch or segments",
                MAX_HELIX_POINTS * 4
            ),
        ));
    }
    let rows = rows as usize;
    let s = o.segments as usize;
    let minor = o.radius - o.depth;
    let (y0, y1) = (-0.5 * o.length, 0.5 * o.length);
    let hand = if o.left_handed { -1.0 } else { 1.0 };
    let mut p: Vec<Point3> = Vec::with_capacity((rows + 1) * s);
    for j in 0..=rows {
        let y = y0 + o.length * j as f32 / rows as f32;
        let fade = if o.runout {
            ((y - y0).min(y1 - y) / o.pitch).clamp(0.0, 1.0)
        } else {
            1.0
        };
        for i in 0..s {
            let th = TAU * i as f32 / s as f32;
            let u = (y - y0) / o.pitch - hand * th / TAU;
            let r = minor + o.depth * profile(u) * fade;
            p.push([r * th.cos(), y, -r * th.sin()]);
        }
    }
    let id = |j: usize, i: usize| (j * s + i % s) as u32;
    let mut soup = Soup::with_capacity(rows * s + 2, 4 * rows * s + 2 * s);
    for j in 0..rows {
        let (v0, v1) = (
            1.0 - j as f32 / rows as f32,
            1.0 - (j + 1) as f32 / rows as f32,
        );
        for i in 0..s {
            let (u0, u1) = (i as f32 / s as f32, (i + 1) as f32 / s as f32);
            soup.push(
                [id(j, i), id(j, i + 1), id(j + 1, i + 1), id(j + 1, i)],
                [[u0, v0], [u1, v0], [u1, v1], [u0, v1]],
            );
        }
    }
    let cap_uv = |i: usize| {
        let a = TAU * i as f32 / s as f32;
        [0.5 + 0.5 * a.cos(), 0.5 - 0.5 * a.sin()]
    };
    soup.push((0..s).map(|i| id(rows, i)), (0..s).map(cap_uv));
    soup.push((0..s).rev().map(|i| id(0, i)), (0..s).rev().map(cap_uv));
    Ok(build_outward(&p, soup))
}

/// Length of a polyline.
pub fn polyline_length(pts: &[Point3]) -> f32 {
    pts.windows(2).map(|w| length(sub(w[1], w[0]))).sum()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn signed_volume(m: &Mesh) -> f64 {
        m.to_triangles()
            .iter()
            .map(|t| {
                let [a, b, c] = t.map(|v| m.positions()[v as usize]);
                dot(a, cross(b, c)) as f64 / 6.0
            })
            .sum()
    }

    #[test]
    fn helix_path_shape_and_handedness() {
        let o = HelixOptions {
            radius: 1.0,
            pitch: 0.5,
            turns: 2.0,
            segments_per_turn: 16,
            ..Default::default()
        };
        let p = helix_points(&o).unwrap();
        assert_eq!(p.len(), 33);
        assert!((p[0][0] - 1.0).abs() < 1e-6 && p[0][1] == 0.0);
        assert!((p[32][1] - 1.0).abs() < 1e-5);
        // Right-handed: a quarter turn goes from +X to -Z.
        assert!((p[4][2] + 1.0).abs() < 1e-5, "{:?}", p[4]);
        let l = helix_points(&HelixOptions {
            left_handed: true,
            ..o
        })
        .unwrap();
        assert!((l[4][2] - 1.0).abs() < 1e-5);
        // Length ~ turns * sqrt((2 pi r)^2 + pitch^2).
        let want = 2.0 * ((TAU).powi(2) + 0.25f32).sqrt();
        assert!((polyline_length(&p) - want).abs() / want < 0.01);
        // Taper: the end radius is radius * taper.
        let t = helix_points(&HelixOptions { taper: 0.5, ..o }).unwrap();
        let e = t[32];
        assert!(((e[0] * e[0] + e[2] * e[2]).sqrt() - 0.5).abs() < 1e-5);
        assert_eq!(
            helix_points(&HelixOptions { pitch: 0.0, ..o })
                .unwrap_err()
                .field,
            "pitch"
        );
        assert_eq!(
            helix_points(&HelixOptions { turns: 1e9, ..o })
                .unwrap_err()
                .field,
            "turns"
        );
    }

    #[test]
    fn helix_tube_is_closed_and_outward() {
        let o = HelixOptions::default();
        let m = helix_tube(&o, 0.05, 8, true).unwrap();
        m.validate().unwrap();
        assert!(m.boundary_loops().is_empty());
        assert_eq!(m.num_faces() as u64, predict_helix_tube_faces(&o, 8, true));
        let v = signed_volume(&m);
        // ~ octagon area x length.
        let oct = 0.5 * 8.0 * (std::f64::consts::TAU / 8.0).sin() * 0.05f64.powi(2);
        let want = oct * polyline_length(&helix_points(&o).unwrap()) as f64;
        assert!(v > 0.0 && (v - want).abs() / want < 0.05, "{v} vs {want}");
        // Every ring is a circle of tube_radius around its path point (no twist
        // collapse): check ring 40.
        let pts = helix_points(&o).unwrap();
        for k in 0..8 {
            let d = length(sub(m.positions()[40 * 8 + k], pts[40]));
            assert!((d - 0.05).abs() < 1e-4, "{d}");
        }
        let open = helix_tube(&o, 0.05, 8, false).unwrap();
        open.validate().unwrap();
        assert_eq!(open.boundary_loops().len(), 2);
        // Overlapping turns and axis crossing are refused with a fix.
        // One turn with 2 x tube_radius >= pitch meets itself too.
        let one = HelixOptions { turns: 1.0, ..o };
        assert_eq!(
            helix_tube(&one, 0.13, 8, true).unwrap_err().field,
            "tube_radius"
        );
        // Vertex cap for library / wasm callers.
        let big = HelixOptions {
            turns: 4000.0,
            segments_per_turn: 256,
            pitch: 10.0,
            ..o
        };
        assert_eq!(helix_tube(&big, 0.05, 8, true).unwrap_err().field, "turns");
        let e = helix_tube(&o, 0.2, 8, true).unwrap_err();
        assert_eq!(e.field, "tube_radius");
        assert!(e.reason.contains("pitch"), "{e}");
        let e = helix_tube(&HelixOptions { taper: 0.05, ..o }, 0.05, 8, true).unwrap_err();
        assert!(e.reason.contains("axis"), "{e}");
    }

    /// The direct tube build gives exactly the general builder's mesh.
    #[test]
    fn helix_tube_direct_build_matches_builder() {
        let mut cases = 0;
        for &(turns, spt) in &[
            (1.0f32, 3u32),
            (0.3, 3),
            (0.5, 7),
            (2.0, 16),
            (6.0, 64),
            (1.37, 12),
        ] {
            for &ts in &[3u32, 4, 5, 8, 48] {
                for &left in &[false, true] {
                    for &taper in &[1.0f32, 0.6, 1.4] {
                        let o = HelixOptions {
                            radius: 1.0,
                            pitch: 0.3,
                            turns,
                            taper,
                            left_handed: left,
                            segments_per_turn: spt,
                        };
                        let direct = helix_tube(&o, 0.08, ts, true).unwrap();
                        FORCE_BUILDER.with(|f| f.set(true));
                        let built = helix_tube(&o, 0.08, ts, true).unwrap();
                        FORCE_BUILDER.with(|f| f.set(false));
                        assert_eq!(format!("{direct:?}"), format!("{built:?}"), "{o:?} ts {ts}");
                        direct.validate().unwrap();
                        cases += 1;
                    }
                }
            }
        }
        assert_eq!(cases, 180);
        // Edges of the accepted range.
        let base = HelixOptions {
            radius: 1.0,
            pitch: 0.3,
            turns: 2.0,
            taper: 1.0,
            left_handed: false,
            segments_per_turn: 16,
        };
        let edge_cases: [(&str, HelixOptions, f32, u32); 6] = [
            // taper just above tube_radius / radius.
            (
                "taper_min",
                HelixOptions {
                    taper: 0.0801,
                    ..base
                },
                0.08,
                12,
            ),
            // Under 3/4 turn the pitch check does not apply.
            ("short_fat", HelixOptions { turns: 0.5, ..base }, 0.2, 9),
            (
                "radius_1e4",
                HelixOptions {
                    radius: 1e4,
                    ..base
                },
                0.08,
                8,
            ),
            (
                "radius_1e4_fat",
                HelixOptions {
                    radius: 1e4,
                    pitch: 300.0,
                    ..base
                },
                100.0,
                8,
            ),
            ("thin_1e-7", base, 1e-7, 6),
            (
                "ring_1024",
                HelixOptions {
                    turns: 1.0,
                    segments_per_turn: 8,
                    ..base
                },
                0.08,
                1024,
            ),
        ];
        for (name, o, r, ts) in edge_cases {
            let direct = helix_tube(&o, r, ts, true).unwrap();
            FORCE_BUILDER.with(|f| f.set(true));
            let built = helix_tube(&o, r, ts, true).unwrap();
            FORCE_BUILDER.with(|f| f.set(false));
            assert_eq!(format!("{direct:?}"), format!("{built:?}"), "{name}");
            direct.validate().unwrap();
            assert!(direct.boundary_loops().is_empty(), "{name}");
        }
    }

    /// Huge but finite parameters whose vertices overflow f32 are refused
    /// with an error, never a panic (here pitch x turns passes f32::MAX).
    #[test]
    fn helix_tube_refuses_overflowing_vertices() {
        let o = HelixOptions {
            radius: 1.0,
            pitch: 3.0e38,
            turns: 2.0,
            taper: 1.0,
            left_handed: false,
            segments_per_turn: 8,
        };
        for capped in [true, false] {
            let e = helix_tube(&o, 0.1, 6, capped).unwrap_err();
            assert_eq!(e.field, "radius", "{e}");
            assert!(e.reason.contains("scale"), "{e}");
        }
        // Large but representable still builds.
        let m = helix_tube(
            &HelixOptions {
                radius: 1e15,
                pitch: 1e15,
                ..o
            },
            1e14,
            6,
            true,
        )
        .unwrap();
        m.validate().unwrap();
    }

    /// The turned-over soup (a mirrored tube, which `helix_tube` itself
    /// never makes) pairs its edges like the general builder too.
    #[test]
    fn tube_direct_build_matches_builder_when_turned_over() {
        for &(n, ts) in &[(2usize, 3usize), (3, 3), (5, 4), (9, 7), (40, 48)] {
            let ring: Vec<(f32, f32)> = (0..ts)
                .map(|k| {
                    let a = TAU * k as f32 / ts as f32;
                    (a.cos(), a.sin())
                })
                .collect();
            // A straight tube along +Y, then mirrored in X.
            let mut p = Vec::new();
            for i in 0..n {
                for &(c, s) in &ring {
                    p.push([0.1 * c, i as f32, 0.1 * s]);
                }
            }
            let mut turned_total = 0;
            for mirror in [false, true] {
                let q: Vec<Point3> = p
                    .iter()
                    .map(|v| if mirror { [-v[0], v[1], v[2]] } else { *v })
                    .collect();
                let before = DIRECT_REVERSED.with(|r| r.get());
                let direct = build_outward_tube(q.clone(), tube_soup(n, &ring, true), n, ts);
                let turned = DIRECT_REVERSED.with(|r| r.get()) - before;
                let built = build_outward(&q, tube_soup(n, &ring, true));
                assert_eq!(
                    format!("{direct:?}"),
                    format!("{built:?}"),
                    "n {n} ts {ts} mirror {mirror}"
                );
                direct.validate().unwrap();
                assert!(direct.boundary_loops().is_empty());
                turned_total += turned;
            }
            // Exactly one of the two mirror images is turned over.
            assert_eq!(turned_total, 1, "n {n} ts {ts}");
        }
    }

    #[test]
    fn screw_thread_is_closed_manifold() {
        let o = ThreadOptions::default();
        let m = screw_thread(&o).unwrap();
        m.validate().unwrap();
        assert!(m.boundary_loops().is_empty());
        assert_eq!(m.num_faces() as u64, predict_thread_faces(&o));
        let bb = m.bounding_box().unwrap();
        assert!((bb.max[1] - 0.5).abs() < 1e-6 && (bb.min[1] + 0.5).abs() < 1e-6);
        assert!(bb.max[0] <= 0.25 + 1e-6 && bb.max[0] > 0.24, "{bb:?}");
        // Volume between the root and crest cylinders.
        let v = signed_volume(&m);
        let pi = std::f64::consts::PI;
        let (lo, hi) = (pi * 0.19f64.powi(2), pi * 0.25f64.powi(2));
        assert!(v > lo && v < hi, "{v} not in ({lo}, {hi})");
        // Without runout the caps reach the crest somewhere.
        let full = screw_thread(&ThreadOptions { runout: false, ..o }).unwrap();
        full.validate().unwrap();
        assert!(signed_volume(&full) > v);
        // Handedness flips the phase: mirror images, same volume.
        let l = screw_thread(&ThreadOptions {
            left_handed: true,
            ..o
        })
        .unwrap();
        assert!((signed_volume(&l) - v).abs() / v < 1e-3);
        assert_ne!(l.positions(), m.positions());
        let e = screw_thread(&ThreadOptions { depth: 0.3, ..o }).unwrap_err();
        assert_eq!(e.field, "depth");
        let e = screw_thread(&ThreadOptions { length: 1e6, ..o }).unwrap_err();
        assert_eq!(e.field, "length");
    }
}
