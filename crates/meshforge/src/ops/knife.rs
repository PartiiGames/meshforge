//! Knife project: cut a mesh along a polyline seen along a direction (what
//! Blender's Knife Project does with a cutter drawn in the view, written
//! from its manual; Blender needs a 3D view for it, so it has no headless
//! equivalent apart from the straight-line case, which is a bisect).
//!
//! Everything happens in the 2D view plane perpendicular to `direction`:
//!
//! 1. Every edge whose projection crosses the polyline is split there (a
//!    crossing within a millionth of an edge's end uses that vertex). New
//!    vertices interpolate vertex layers, skin weights and corner layers
//!    along the edge, like a loop cut.
//! 2. In every face, consecutive crossings along the polyline whose stretch
//!    of polyline runs inside the face are joined by a new edge; polyline
//!    corners inside the face become new vertices on that edge, placed on
//!    the face's plane, with layers blended from the face's corners (mean
//!    value coordinates).
//! 3. Polyline stretches that start or end inside a face (the ends of an
//!    open polyline) are not cut: a mesh face cannot hold a dangling edge.
//!    They are counted in [`KnifeResult::dangling`].
//!
//! `through: true` (the default) cuts every face under the line, like
//! Blender's Cut Through; `false` cuts only faces turned towards the viewer
//! (normal against `direction`). Hidden front faces are cut too: there is
//! no occlusion test.

use super::fill_loops::plane_basis;
use super::loop_cut::{split_edge, split_face};
use super::util::{blend_weights, lerp_value};
use crate::handles::{EdgeId, FaceId, VertId};
use crate::math::{dot, length, normalize, Point3, Scalar, Vec3};
use crate::mesh::{Mesh, DEAD, NONE};
use std::collections::HashMap;
use std::fmt;

/// Most polyline points [`knife_project`] accepts.
pub const MAX_KNIFE_POINTS: usize = 4096;

/// Options of [`knife_project`].
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct KnifeOptions {
    /// View direction (the cut is projected along it). Non-zero.
    pub direction: Vec3,
    /// Join the last point back to the first.
    pub closed: bool,
    /// Cut faces facing away from the viewer too (default true).
    pub through: bool,
    /// A vertex closer than this to the line (seen along `direction`) is
    /// used as the cut point instead of splitting its edge next to it
    /// (default [`DEFAULT_KNIFE_THRESHOLD`]; >= 0).
    pub threshold: Scalar,
}

/// Default [`KnifeOptions::threshold`].
pub const DEFAULT_KNIFE_THRESHOLD: Scalar = 1e-5;

impl Default for KnifeOptions {
    fn default() -> Self {
        KnifeOptions {
            direction: [0.0, 0.0, -1.0],
            closed: false,
            through: true,
            threshold: DEFAULT_KNIFE_THRESHOLD,
        }
    }
}

/// What [`knife_project`] changed.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct KnifeResult {
    /// New vertices: edge crossings, then polyline corners inside faces.
    pub new_vertices: Vec<VertId>,
    /// New edges along the cut.
    pub cut_edges: Vec<EdgeId>,
    /// Faces split.
    pub split_faces: usize,
    /// Polyline stretches inside a face that end inside it (open ends) or
    /// could not be cut (they leave and re-enter at one vertex).
    pub dangling: usize,
}

/// Why [`knife_project`] refused (the mesh is unchanged).
#[derive(Clone, Debug, PartialEq)]
pub enum KnifeError {
    /// Fewer than 2 points (3 for a closed polyline), or more than
    /// [`MAX_KNIFE_POINTS`].
    PointCount(usize),
    /// A point, the direction or the threshold is not finite.
    NotFinite,
    /// The direction has zero length.
    ZeroDirection,
}

impl fmt::Display for KnifeError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            KnifeError::PointCount(n) => write!(
                f,
                "the polyline needs 2 to {MAX_KNIFE_POINTS} points (3 if closed), got {n}"
            ),
            KnifeError::NotFinite => write!(f, "points, direction and threshold must be finite"),
            KnifeError::ZeroDirection => write!(f, "the direction must be non-zero"),
        }
    }
}

impl std::error::Error for KnifeError {}

type P2 = [f64; 2];

#[inline]
fn cross2(a: P2, b: P2) -> f64 {
    a[0] * b[1] - a[1] * b[0]
}
#[inline]
fn sub2(a: P2, b: P2) -> P2 {
    [a[0] - b[0], a[1] - b[1]]
}

struct View {
    u: Vec3,
    v: Vec3,
}

impl View {
    fn p(&self, x: Point3) -> P2 {
        [dot(x, self.u) as f64, dot(x, self.v) as f64]
    }
}

/// The polyline in the view plane, with its segments binned in a uniform
/// grid over their bounding box (so long polylines cost little per edge).
struct Line {
    q: Vec<P2>,
    segs: usize,
    closed: bool,
    lo: Vec<P2>,
    hi: Vec<P2>,
    /// Grid origin, cell size, cells per side and segment ids per cell.
    g0: P2,
    cell: f64,
    g: usize,
    cells: Vec<Vec<u32>>,
    /// Snap distance (see [`KnifeOptions::threshold`]).
    thr: f64,
}

impl Line {
    fn new(q: Vec<P2>, closed: bool, thr: f64) -> Line {
        let segs = if closed { q.len() } else { q.len() - 1 };
        let (mut lo, mut hi) = (Vec::with_capacity(segs), Vec::with_capacity(segs));
        let (mut b0, mut b1) = ([f64::INFINITY; 2], [f64::NEG_INFINITY; 2]);
        for k in 0..segs {
            let (a, b) = (q[k], q[(k + 1) % q.len()]);
            let l = [a[0].min(b[0]), a[1].min(b[1])];
            let h = [a[0].max(b[0]), a[1].max(b[1])];
            for c in 0..2 {
                b0[c] = b0[c].min(l[c]);
                b1[c] = b1[c].max(h[c]);
            }
            lo.push(l);
            hi.push(h);
        }
        let g = ((segs as f64).sqrt().ceil() as usize).clamp(1, 64);
        let ext = (b1[0] - b0[0]).max(b1[1] - b0[1]);
        let cell = if ext > 0.0 && ext.is_finite() {
            ext / g as f64
        } else {
            1.0
        };
        let mut line = Line {
            q,
            segs,
            closed,
            lo,
            hi,
            g0: b0,
            cell,
            g,
            cells: vec![Vec::new(); g * g],
            thr,
        };
        for k in 0..segs {
            let (x0, y0, x1, y1) = line.cell_range(line.lo[k], line.hi[k]).expect("inside");
            for y in y0..=y1 {
                for x in x0..=x1 {
                    line.cells[y * g + x].push(k as u32);
                }
            }
        }
        line
    }
    /// Cells overlapped by the box `lo..hi`, `None` if it misses the grid.
    fn cell_range(&self, lo: P2, hi: P2) -> Option<(usize, usize, usize, usize)> {
        let gmax = self.g as f64;
        let c = |x: f64, k: usize| (x - self.g0[k]) / self.cell;
        let (x0, y0, x1, y1) = (c(lo[0], 0), c(lo[1], 1), c(hi[0], 0), c(hi[1], 1));
        if x1 < 0.0 || y1 < 0.0 || x0 > gmax || y0 > gmax || x0.is_nan() || y0.is_nan() {
            return None;
        }
        let cl = |x: f64| (x.max(0.0) as usize).min(self.g - 1);
        Some((cl(x0), cl(y0), cl(x1), cl(y1)))
    }
    fn seg(&self, k: usize) -> (P2, P2) {
        (self.q[k], self.q[(k + 1) % self.q.len()])
    }
    /// Point at polyline parameter `s` (segment index + fraction).
    fn at(&self, s: f64) -> P2 {
        let k = (s.floor() as usize).min(self.segs - 1);
        let f = s - k as f64;
        let (a, b) = self.seg(k);
        [a[0] + (b[0] - a[0]) * f, a[1] + (b[1] - a[1]) * f]
    }
    /// Crossings of segment a-b with the polyline: `(t along a-b, s)`.
    /// `cand` is scratch.
    fn crossings(&self, a: P2, b: P2, out: &mut Vec<(f64, f64)>, cand: &mut Vec<u32>) {
        let elo = [a[0].min(b[0]), a[1].min(b[1])];
        let ehi = [a[0].max(b[0]), a[1].max(b[1])];
        let Some((x0, y0, x1, y1)) = self.cell_range(elo, ehi) else {
            return;
        };
        cand.clear();
        for y in y0..=y1 {
            for x in x0..=x1 {
                cand.extend_from_slice(&self.cells[y * self.g + x]);
            }
        }
        if (x1 - x0 + 1) * (y1 - y0 + 1) > 1 {
            cand.sort_unstable();
            cand.dedup();
        }
        let r = sub2(b, a);
        for &k in cand.iter() {
            let k = k as usize;
            if self.hi[k][0] < elo[0]
                || self.lo[k][0] > ehi[0]
                || self.hi[k][1] < elo[1]
                || self.lo[k][1] > ehi[1]
            {
                continue;
            }
            let (q0, q1) = self.seg(k);
            let sd = sub2(q1, q0);
            let den = cross2(r, sd);
            let scale = (r[0].abs() + r[1].abs()) * (sd[0].abs() + sd[1].abs());
            if den.abs() <= 1e-12 * scale || scale == 0.0 {
                continue; // parallel (or degenerate): no single crossing
            }
            let w = sub2(q0, a);
            let t = cross2(w, sd) / den;
            let sp = cross2(w, r) / den;
            let last = !self.closed && k + 1 == self.segs;
            if !(0.0..=1.0).contains(&t) || !(0.0..=1.0).contains(&sp) || (sp == 1.0 && !last) {
                continue;
            }
            // Ends within the threshold of the line are the cut point.
            let ls = (sd[0] * sd[0] + sd[1] * sd[1]).sqrt();
            let da = cross2(sd, w).abs() / ls;
            let db = cross2(sd, sub2(q1, b)).abs() / ls;
            // A snapped end takes its own projection on the line as its
            // parameter, so every edge through it agrees on one value.
            let proj = |x: P2| {
                let d = sub2(x, q0);
                ((d[0] * sd[0] + d[1] * sd[1]) / (ls * ls)).clamp(0.0, 1.0)
            };
            let (t, sp) = if da <= self.thr && da <= db {
                (0.0, proj(a))
            } else if db <= self.thr {
                (1.0, proj(b))
            } else {
                (t, sp)
            };
            out.push((t, k as f64 + sp));
        }
    }
}

fn point_in_polygon(poly: &[P2], q: P2) -> bool {
    let mut c = false;
    let n = poly.len();
    for i in 0..n {
        let (a, b) = (poly[i], poly[(i + 1) % n]);
        if (a[1] > q[1]) != (b[1] > q[1]) {
            let x = a[0] + (q[1] - a[1]) / (b[1] - a[1]) * (b[0] - a[0]);
            if q[0] < x {
                c = !c;
            }
        }
    }
    c
}

/// Mean value coordinates of `q` in polygon `p` (clamped >= 0, summing
/// to 1; a vertex or edge hit gets that vertex / edge's weights).
fn mean_value(p: &[P2], q: P2) -> Vec<f64> {
    let n = p.len();
    let d: Vec<P2> = p.iter().map(|&x| sub2(x, q)).collect();
    let r: Vec<f64> = d
        .iter()
        .map(|x| (x[0] * x[0] + x[1] * x[1]).sqrt())
        .collect();
    let mut w = vec![0.0; n];
    for i in 0..n {
        if r[i] < 1e-12 {
            w[i] = 1.0;
            return w;
        }
    }
    let mut tan = vec![0.0; n];
    for i in 0..n {
        let j = (i + 1) % n;
        let c = cross2(d[i], d[j]);
        let dt = d[i][0] * d[j][0] + d[i][1] * d[j][1];
        if c.abs() < 1e-14 * r[i] * r[j] && dt < 0.0 {
            // On edge i-j.
            let t = r[i] / (r[i] + r[j]);
            w[i] = 1.0 - t;
            w[j] = t;
            return w;
        }
        // tan(angle / 2) of the angle at q between d[i] and d[j].
        tan[i] = c / (r[i] * r[j] + dt);
    }
    for i in 0..n {
        let im = (i + n - 1) % n;
        w[i] = (tan[im] + tan[i]) / r[i];
    }
    // Clockwise polygons give all-negative weights.
    let sign = if w.iter().sum::<f64>() < 0.0 {
        -1.0
    } else {
        1.0
    };
    w.iter_mut().for_each(|x| *x = (*x * sign).max(0.0));
    let s: f64 = w.iter().sum();
    if s > 0.0 && s.is_finite() {
        w.iter_mut().for_each(|x| *x /= s);
    } else {
        w.iter_mut().for_each(|x| *x = 1.0 / n as f64);
    }
    w
}

/// `(0..n).map(f).collect()`, one rayon task per item (each is a chunk of
/// edges) with the `rayon` feature; results in item order either way.
fn par_chunks<T: Send, F: Fn(usize) -> T + Sync + Send>(n: usize, f: F) -> Vec<T> {
    #[cfg(feature = "rayon")]
    {
        use rayon::prelude::*;
        (0..n).into_par_iter().map(f).collect()
    }
    #[cfg(not(feature = "rayon"))]
    {
        (0..n).map(f).collect()
    }
}

/// Cuts `mesh` along `points` projected along `opts.direction` (see the
/// module docs).
pub fn knife_project(
    mesh: &mut Mesh,
    points: &[Point3],
    opts: &KnifeOptions,
) -> Result<KnifeResult, KnifeError> {
    let need = if opts.closed { 3 } else { 2 };
    if points.len() < need || points.len() > MAX_KNIFE_POINTS {
        return Err(KnifeError::PointCount(points.len()));
    }
    if !points
        .iter()
        .flatten()
        .chain(opts.direction.iter())
        .chain([&opts.threshold])
        .all(|x| x.is_finite())
    {
        return Err(KnifeError::NotFinite);
    }
    if length(opts.direction) <= 1e-20 {
        return Err(KnifeError::ZeroDirection);
    }
    let w = normalize(opts.direction);
    let (u, v) = plane_basis(w);
    let view = View { u, v };
    let q: Vec<P2> = points.iter().map(|&p| view.p(p)).collect();
    let line = Line::new(q, opts.closed, opts.threshold.max(0.0) as f64);
    let mut res = KnifeResult::default();

    // Eligible faces.
    let nf0 = mesh.f_he.len();
    let face_ok: Vec<bool> = (0..nf0)
        .map(|f| {
            mesh.f_he[f] != DEAD
                && (opts.through || dot(mesh.face_newell(FaceId(f as u32)), w) < 0.0)
        })
        .collect();
    let ok_face = |f: u32| f != NONE && (f as usize) < nf0 && face_ok[f as usize];

    // 1. Edge crossings (in parallel chunks, merged in edge order).
    let ne = mesh.he.len() / 2;
    const CHUNK: usize = 4096;
    let chunks = par_chunks(ne.div_ceil(CHUNK), |c| {
        let mut out: Vec<(u32, f64, f64)> = Vec::new();
        let mut tmp = Vec::new();
        let mut cand = Vec::new();
        for e in c * CHUNK..((c + 1) * CHUNK).min(ne) {
            let h = 2 * e;
            let x = mesh.he[h];
            if x.from == DEAD || !(ok_face(x.face) || ok_face(mesh.he[h ^ 1].face)) {
                continue;
            }
            let a = view.p(mesh.pos[x.from as usize]);
            let b = view.p(mesh.pos[mesh.he[h ^ 1].from as usize]);
            tmp.clear();
            line.crossings(a, b, &mut tmp, &mut cand);
            out.extend(tmp.iter().map(|&(t, s)| (e as u32, t, s)));
        }
        out
    });
    // Polyline parameters of every cut vertex.
    let mut at: HashMap<u32, Vec<f64>> = HashMap::new();
    let add_event = |at: &mut HashMap<u32, Vec<f64>>, vtx: u32, s: f64| {
        let l = at.entry(vtx).or_default();
        if !l.iter().any(|&x| (x - s).abs() < 1e-9) {
            l.push(s);
        }
    };
    const SNAP: f64 = 1e-6;
    let mut i = 0;
    let all: Vec<(u32, f64, f64)> = chunks.into_iter().flatten().collect();
    while i < all.len() {
        let e = all[i].0;
        let mut j = i;
        while j < all.len() && all[j].0 == e {
            j += 1;
        }
        let h = 2 * e;
        let (a, b) = (mesh.he[h as usize].from, mesh.he[h as usize ^ 1].from);
        // Interior crossings sorted by t, merged when they coincide.
        let mut inner: Vec<(f64, Vec<f64>)> = Vec::new();
        let mut list: Vec<(f64, f64)> = all[i..j].iter().map(|&(_, t, s)| (t, s)).collect();
        list.sort_by(|x, y| x.0.total_cmp(&y.0).then(x.1.total_cmp(&y.1)));
        for (t, s) in list {
            if t <= SNAP {
                add_event(&mut at, a, s);
            } else if t >= 1.0 - SNAP {
                add_event(&mut at, b, s);
            } else if let Some(last) = inner.last_mut().filter(|l| t - l.0 < 1e-9) {
                last.1.push(s);
            } else {
                inner.push((t, vec![s]));
            }
        }
        // Split from the far end so `h` stays the first segment.
        let mut done = 1.0f64;
        for (t, ss) in inner.into_iter().rev() {
            let m = split_edge(mesh, h, (t / done) as Scalar);
            done = t;
            res.new_vertices.push(VertId(m));
            for s in ss {
                add_event(&mut at, m, s);
            }
        }
        i = j;
    }

    // 2. Chords per face.
    let mut cands: Vec<u32> = Vec::new();
    {
        let mut keys: Vec<u32> = at.keys().copied().collect();
        keys.sort_unstable();
        for vtx in keys {
            for f in mesh.vertex_faces(VertId(vtx)) {
                if ok_face(f.0) {
                    cands.push(f.0);
                }
            }
        }
        cands.sort_unstable();
        cands.dedup();
    }
    let period = line.segs as f64;
    for f in cands {
        if mesh.f_he[f as usize] == DEAD {
            continue;
        }
        let hs: Vec<u32> = mesh.face_halfedges(FaceId(f)).map(|h| h.0).collect();
        let poly: Vec<P2> = hs
            .iter()
            .map(|&h| view.p(mesh.pos[mesh.he[h as usize].from as usize]))
            .collect();
        let mut ev: Vec<(f64, u32)> = Vec::new();
        for &h in &hs {
            let vx = mesh.he[h as usize].from;
            if let Some(l) = at.get(&vx) {
                ev.extend(l.iter().map(|&s| (s, vx)));
            }
        }
        if ev.is_empty() {
            continue;
        }
        ev.sort_by(|a, b| a.0.total_cmp(&b.0).then(a.1.cmp(&b.1)));
        let fnrm = mesh.face_newell(FaceId(f));
        let fc = mesh.face_centroid(FaceId(f));
        let wd = dot(w, fnrm);
        let mut chords: Vec<(u32, u32, Vec<Point3>, Vec<P2>)> = Vec::new();
        let npairs = if line.closed { ev.len() } else { ev.len() - 1 };
        // Open ends inside this face.
        if !line.closed {
            for (k, end) in [(0usize, 0.0f64), (line.q.len() - 1, period)] {
                if point_in_polygon(&poly, line.q[k])
                    && (k == 0 && ev[0].0 > end || k != 0 && ev[ev.len() - 1].0 < end)
                {
                    res.dangling += 1;
                }
            }
        }
        for p in 0..npairs {
            let (s1, v1) = ev[p];
            let (mut s2, v2) = ev[(p + 1) % ev.len()];
            if p + 1 == ev.len() {
                s2 += period;
            }
            if s2 - s1 <= 1e-12 {
                continue;
            }
            // Corners strictly between s1 and s2.
            let mut ks: Vec<usize> = Vec::new();
            let mut k = s1.floor() as i64 + 1;
            while (k as f64) < s2 - 1e-12 {
                if (k as f64) > s1 + 1e-12 {
                    ks.push((k as usize) % line.q.len());
                }
                k += 1;
            }
            let test = match ks.first() {
                Some(&k) => line.q[k],
                None => {
                    let (a, b) = (line.at(s1 % period), line.at(s2 % period));
                    // Closing wrap with s2 = period maps to 0: use the end point.
                    let b = if s2 >= period && (s2 - period) < 1e-12 {
                        line.q[0]
                    } else {
                        b
                    };
                    [(a[0] + b[0]) * 0.5, (a[1] + b[1]) * 0.5]
                }
            };
            if !point_in_polygon(&poly, test) {
                continue;
            }
            if v1 == v2 || wd.abs() <= 1e-12 * length(fnrm).max(1e-30) && !ks.is_empty() {
                res.dangling += 1;
                continue;
            }
            let corners3: Vec<Point3> = ks
                .iter()
                .map(|&k| {
                    let p = points[k];
                    let t = dot(crate::math::sub(fc, p), fnrm) / wd;
                    crate::math::add(p, crate::math::scale(w, t))
                })
                .collect();
            let corners2: Vec<P2> = ks.iter().map(|&k| line.q[k]).collect();
            chords.push((v1, v2, corners3, corners2));
        }
        if chords.is_empty() {
            continue;
        }
        // Original corners for blending layers at polyline corners.
        let orig_hs = hs.clone();
        let orig_poly = poly.clone();
        let mut pieces: Vec<u32> = vec![f];
        for (v1, v2, c3, c2) in chords {
            let test = c2.first().copied();
            let mut found = None;
            for &g in &pieces {
                let mut h1 = NONE;
                let mut h2 = NONE;
                let mut gp: Vec<P2> = Vec::new();
                for h in mesh.face_halfedges(FaceId(g)) {
                    let x = mesh.he[h.index()].from;
                    if x == v1 {
                        h1 = h.0;
                    }
                    if x == v2 {
                        h2 = h.0;
                    }
                    gp.push(view.p(mesh.pos[x as usize]));
                }
                if h1 == NONE || h2 == NONE {
                    continue;
                }
                let mid = test.unwrap_or_else(|| {
                    let (a, b) = (view.p(mesh.pos[v1 as usize]), view.p(mesh.pos[v2 as usize]));
                    [(a[0] + b[0]) * 0.5, (a[1] + b[1]) * 0.5]
                });
                if point_in_polygon(&gp, mid) {
                    found = Some((h1, h2));
                    break;
                }
            }
            let Some((h1, h2)) = found else {
                res.dangling += 1;
                continue;
            };
            let adjacent = mesh.he[h1 as usize].next == h2 || mesh.he[h2 as usize].next == h1;
            if adjacent && !c3.is_empty() {
                // The stretch leaves and re-enters through one edge: the
                // corners cut a piece off beside that edge.
                match cut_beside_edge(mesh, h1, h2, &c3, &c2, &orig_hs, &orig_poly) {
                    Some((fa, fb, cv)) => {
                        pieces.retain(|&g| mesh.f_he[g as usize] != DEAD);
                        pieces.extend([fa, fb]);
                        res.split_faces += 1;
                        let mut prev = v1;
                        for &c in cv.iter().chain(std::iter::once(&v2)) {
                            if let Some(h) = mesh.find_halfedge(VertId(prev), VertId(c)) {
                                res.cut_edges.push(h.edge());
                            }
                            prev = c;
                        }
                        res.new_vertices.extend(cv.into_iter().map(VertId));
                    }
                    None => res.dangling += 1,
                }
                continue;
            }
            if adjacent || mesh.find_halfedge(VertId(v1), VertId(v2)).is_some() {
                if !c3.is_empty() || !adjacent {
                    res.dangling += 1;
                }
                continue;
            }
            let (n0, nf) = split_face(mesh, h1, h2);
            pieces.push(nf);
            res.split_faces += 1;
            let mut cur = n0 ^ 1; // v1 -> v2
            res.cut_edges.push(EdgeId(cur >> 1));
            let k = c3.len();
            for (idx, (p3, p2)) in c3.into_iter().zip(c2).enumerate() {
                // Split the remaining v1..v2 piece so the parts are even.
                let t = 1.0 / (k - idx + 1) as Scalar;
                let m = split_edge(mesh, cur, t);
                mesh.pos[m as usize] = p3;
                blend_corner(mesh, m, cur, &orig_hs, &orig_poly, p2);
                res.new_vertices.push(VertId(m));
                cur = mesh.he[cur as usize].next;
                res.cut_edges.push(EdgeId(cur >> 1));
            }
        }
    }
    res.cut_edges.sort_unstable();
    res.cut_edges.dedup();
    Ok(res)
}

/// Sets vertex layers, skin weights and the two corners of new vertex `m`
/// (made by splitting `h`, which now ends at `m`) from the original face's
/// corners `hs` (2D positions `poly`) by mean value coordinates at `q`.
fn blend_corner(mesh: &mut Mesh, m: u32, h: u32, hs: &[u32], poly: &[P2], q: P2) {
    let wts = mean_value(poly, q);
    blend_vertex(mesh, m, hs, &wts);
    // Corners at m: next(h) leaves m in h's face, twin(h) leaves m in the other.
    let c1 = mesh.he[h as usize].next as usize;
    let c2 = (h ^ 1) as usize;
    for (_, d) in &mut mesh.cattrs.layers {
        blend_into(d, hs, &wts, c1);
        d.copy_value(c1, c2);
    }
}

/// `d[dst] = sum w_i d[src_i]` (weights >= 0, summing to 1).
fn blend_into(d: &mut crate::attr::AttrData, src: &[u32], wts: &[f64], dst: usize) {
    let mut acc = 0.0f64;
    for (i, &s) in src.iter().enumerate() {
        let wi = wts[i];
        if wi <= 0.0 {
            continue;
        }
        acc += wi;
        if acc == wi {
            d.copy_value(s as usize, dst);
        } else {
            lerp_value(d, dst, s as usize, (wi / acc) as f32, dst);
        }
    }
}

/// Vertex layers and skin weights of `m` blended from the vertices of the
/// corners `hs` with weights `wts`.
fn blend_vertex(mesh: &mut Mesh, m: u32, hs: &[u32], wts: &[f64]) {
    let verts: Vec<u32> = hs.iter().map(|&x| mesh.he[x as usize].from).collect();
    for (_, d) in &mut mesh.vattrs.layers {
        blend_into(d, &verts, wts, m as usize);
    }
    if let Some(sw) = &mut mesh.weights {
        let srcs: Vec<(u32, f32)> = verts
            .iter()
            .zip(wts)
            .map(|(&vx, &wi)| (vx, wi as f32))
            .collect();
        let (buf, n) = blend_weights(sw, &srcs);
        sw.set(m as usize, &buf[..n as usize]).expect("valid blend");
    }
}

/// Cuts a piece off face F beside its edge between `v1` (corner `h1`) and
/// `v2` (corner `h2`), which are adjacent in F: the piece is bounded by
/// that edge and the polyline corners `c3` (in order from v1 to v2). F is
/// replaced by two new faces copying its face layers. Returns them and the
/// corner vertices (in order from v1 to v2), or `None` (mesh unchanged) if
/// the faces cannot be built.
#[allow(clippy::too_many_arguments)]
fn cut_beside_edge(
    mesh: &mut Mesh,
    h1: u32,
    h2: u32,
    c3: &[Point3],
    c2: &[P2],
    orig_hs: &[u32],
    orig_poly: &[P2],
) -> Option<(u32, u32, Vec<u32>)> {
    // a -> b is F's half-edge between the two.
    let (ha, fwd) = if mesh.he[h1 as usize].next == h2 {
        (h1, true)
    } else {
        (h2, false)
    };
    let g = mesh.he[ha as usize].face;
    let loop_hs: Vec<u32> = mesh
        .loop_halfedges(crate::handles::HalfEdgeId(ha))
        .map(|h| h.0)
        .collect();
    let seq: Vec<u32> = loop_hs.iter().map(|&h| mesh.he[h as usize].from).collect();
    let cv: Vec<u32> = c3.iter().map(|&p| mesh.add_vertex(p).0).collect();
    // Corner vertices ordered from a to b.
    let order: Vec<usize> = if fwd {
        (0..cv.len()).collect()
    } else {
        (0..cv.len()).rev().collect()
    };
    let ab: Vec<u32> = order.iter().map(|&i| cv[i]).collect();
    let (a, b) = (seq[0], seq[1]);
    let mut big: Vec<VertId> = vec![VertId(a)];
    big.extend(ab.iter().map(|&x| VertId(x)));
    big.extend(seq[1..].iter().map(|&x| VertId(x)));
    let mut small: Vec<VertId> = vec![VertId(a), VertId(b)];
    small.extend(ab.iter().rev().map(|&x| VertId(x)));
    mesh.delete_face(FaceId(g), false).ok()?;
    let fa = mesh.add_face(&big);
    let fb = fa.as_ref().ok().map(|_| mesh.add_face(&small));
    let (fa, fb) = match (fa, fb) {
        (Ok(fa), Some(Ok(fb))) => (fa, fb),
        (fa, _) => {
            if let Ok(fa) = fa {
                let _ = mesh.delete_face(fa, false);
            }
            for &x in &cv {
                let _ = mesh.delete_isolated_vertex(VertId(x));
            }
            let back: Vec<VertId> = seq.iter().map(|&x| VertId(x)).collect();
            let f = mesh
                .add_face(&back)
                .expect("re-adding the face it replaced");
            for (_, d) in &mut mesh.fattrs.layers {
                d.copy_value(g as usize, f.index());
            }
            for h in mesh.face_halfedges(f).map(|h| h.0).collect::<Vec<_>>() {
                let k = seq
                    .iter()
                    .position(|&x| x == mesh.he[h as usize].from)
                    .expect("in loop");
                for (_, d) in &mut mesh.cattrs.layers {
                    d.copy_value(loop_hs[k] as usize, h as usize);
                }
            }
            return None;
        }
    };
    for f in [fa, fb] {
        for (_, d) in &mut mesh.fattrs.layers {
            d.copy_value(g as usize, f.index());
        }
    }
    let wts: Vec<Vec<f64>> = c2.iter().map(|&q| mean_value(orig_poly, q)).collect();
    for (i, &x) in cv.iter().enumerate() {
        blend_vertex(mesh, x, orig_hs, &wts[i]);
    }
    for f in [fa, fb] {
        let hs: Vec<u32> = mesh.face_halfedges(f).map(|h| h.0).collect();
        for h in hs {
            let x = mesh.he[h as usize].from;
            if let Some(k) = seq.iter().position(|&y| y == x) {
                if loop_hs[k] != h {
                    for (_, d) in &mut mesh.cattrs.layers {
                        d.copy_value(loop_hs[k] as usize, h as usize);
                    }
                }
            } else if let Some(i) = cv.iter().position(|&y| y == x) {
                for (_, d) in &mut mesh.cattrs.layers {
                    blend_into(d, orig_hs, &wts[i], h as usize);
                }
            }
        }
    }
    Some((fa.0, fb.0, cv))
}

/// Upper bound of the faces [`knife_project`] leaves (for the face budget):
/// every edge crossing can add at most one face. Counts crossings without
/// cutting (`None` on invalid arguments).
pub fn predict_knife_faces(mesh: &Mesh, points: &[Point3], opts: &KnifeOptions) -> Option<u64> {
    let need = if opts.closed { 3 } else { 2 };
    if points.len() < need
        || points.len() > MAX_KNIFE_POINTS
        || !points
            .iter()
            .flatten()
            .chain(opts.direction.iter())
            .chain([&opts.threshold])
            .all(|x| x.is_finite())
        || length(opts.direction) <= 1e-20
    {
        return None;
    }
    let w = normalize(opts.direction);
    let (u, v) = plane_basis(w);
    let view = View { u, v };
    let q: Vec<P2> = points.iter().map(|&p| view.p(p)).collect();
    let line = Line::new(q, opts.closed, opts.threshold.max(0.0) as f64);
    let segs = line.segs;
    let mut n = 0u64;
    let mut tmp = Vec::new();
    let mut cand = Vec::new();
    for e in mesh.edges() {
        let (a, b) = mesh.edge_vertices(e);
        tmp.clear();
        line.crossings(
            view.p(mesh.position(a)),
            view.p(mesh.position(b)),
            &mut tmp,
            &mut cand,
        );
        n += tmp.len() as u64;
    }
    Some(
        (mesh.num_faces() as u64)
            .saturating_add(n)
            .saturating_add(segs as u64),
    )
}

#[cfg(test)]
mod tests;
