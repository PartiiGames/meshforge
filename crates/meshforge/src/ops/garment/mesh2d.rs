//! Even, isotropic triangle meshes of simple 2D polygons whose boundary is
//! kept exactly: the given boundary points are vertices `0..n` in order and
//! every boundary segment is a mesh edge.
//!
//! Interior points sit on a triangular lattice of spacing `h` (equilateral
//! triangles), kept only where they are at least `0.65·h` from the
//! boundary; the points are triangulated (Delaunay, Bowyer-Watson), any
//! boundary segment the Delaunay mesh lacks is recovered by edge flips
//! (Sloan, "A fast algorithm for generating constrained Delaunay
//! triangulations", 1993), the outside is dropped, and a few rounds of
//! Laplacian smoothing (interior points only, never inverting a triangle)
//! with Delaunay edge flips even out the band along the boundary.
//!
//! Everything runs in `f64` in a fixed order: the same input gives the same
//! mesh bit for bit on every platform.

const NONE: u32 = u32::MAX;

/// A triangulated polygon: points (boundary first, in the given order) and
/// counter-clockwise triangles.
#[derive(Clone, Debug)]
pub(crate) struct Tri2 {
    pub pts: Vec<[f64; 2]>,
    pub tris: Vec<[u32; 3]>,
}

#[inline]
fn orient(a: [f64; 2], b: [f64; 2], c: [f64; 2]) -> f64 {
    (b[0] - a[0]) * (c[1] - a[1]) - (b[1] - a[1]) * (c[0] - a[0])
}

/// > 0 when `d` is inside the circumcircle of the counter-clockwise `a b c`.
#[inline]
fn incircle(a: [f64; 2], b: [f64; 2], c: [f64; 2], d: [f64; 2]) -> f64 {
    let (adx, ady) = (a[0] - d[0], a[1] - d[1]);
    let (bdx, bdy) = (b[0] - d[0], b[1] - d[1]);
    let (cdx, cdy) = (c[0] - d[0], c[1] - d[1]);
    let ad = adx * adx + ady * ady;
    let bd = bdx * bdx + bdy * bdy;
    let cd = cdx * cdx + cdy * cdy;
    adx * (bdy * cd - bd * cdy) - ady * (bdx * cd - bd * cdx) + ad * (bdx * cdy - bdy * cdx)
}

/// Distance from `p` to the segment `a b`.
pub(crate) fn seg_dist(p: [f64; 2], a: [f64; 2], b: [f64; 2]) -> f64 {
    let (dx, dy) = (b[0] - a[0], b[1] - a[1]);
    let l2 = dx * dx + dy * dy;
    let t = if l2 > 0.0 {
        (((p[0] - a[0]) * dx + (p[1] - a[1]) * dy) / l2).clamp(0.0, 1.0)
    } else {
        0.0
    };
    let (qx, qy) = (a[0] + dx * t - p[0], a[1] + dy * t - p[1]);
    (qx * qx + qy * qy).sqrt()
}

/// What is wrong with a closed outline (points in order, the last joined
/// to the first), if anything.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum OutlineFault {
    /// Segment `i` (point `i` to `i + 1`) has no length.
    ZeroLength(usize),
    /// Segments `i` and `j` cross, touch, or (neighbours) fold back on
    /// each other.
    Crossing(usize, usize),
}

/// Checks that a closed outline is simple: no zero-length segment, no two
/// segments crossing or touching except neighbours at their shared point,
/// no neighbours folding back along each other. Segments are bucketed on a
/// grid about one mean segment long, so this is linear for evenly sampled
/// outlines.
pub(crate) fn outline_fault(b: &[[f64; 2]]) -> Option<OutlineFault> {
    let n = b.len();
    if n < 3 {
        return Some(OutlineFault::ZeroLength(0));
    }
    let seg = |i: usize| (b[i], b[(i + 1) % n]);
    let mut total = 0.0;
    for i in 0..n {
        let (p, q) = seg(i);
        let l = ((q[0] - p[0]).powi(2) + (q[1] - p[1]).powi(2)).sqrt();
        if l.is_nan() || l <= 0.0 {
            return Some(OutlineFault::ZeroLength(i));
        }
        total += l;
    }
    // Neighbours folding back (a spike of zero width).
    for i in 0..n {
        let (p, q, r) = (b[i], b[(i + 1) % n], b[(i + 2) % n]);
        let d = (q[0] - p[0]) * (r[0] - q[0]) + (q[1] - p[1]) * (r[1] - q[1]);
        // Collinear within rounding (as in `touch` below) and turning back.
        let l2 = ((q[0] - p[0]).powi(2) + (q[1] - p[1]).powi(2))
            .max((r[0] - q[0]).powi(2) + (r[1] - q[1]).powi(2));
        if orient(p, q, r).abs() <= 1e-9 * l2 && d < 0.0 {
            return Some(OutlineFault::Crossing(i, (i + 1) % n));
        }
    }
    let (mut lo, mut hi) = ([f64::INFINITY; 2], [f64::NEG_INFINITY; 2]);
    for p in b {
        for k in 0..2 {
            lo[k] = lo[k].min(p[k]);
            hi[k] = hi[k].max(p[k]);
        }
    }
    // Cell: the mean segment, but no more than 4096 cells a side.
    let cell = (total / n as f64)
        .max((hi[0] - lo[0]).max(hi[1] - lo[1]) / 4096.0)
        .max(1e-300);
    let cidx = |x: f64, k: usize| ((x - lo[k]) / cell).floor().max(0.0) as u64;
    let mut ent: Vec<(u64, u32)> = Vec::with_capacity(n * 2);
    for i in 0..n {
        let (p, q) = seg(i);
        let (x0, x1) = (cidx(p[0].min(q[0]), 0), cidx(p[0].max(q[0]), 0));
        let (y0, y1) = (cidx(p[1].min(q[1]), 1), cidx(p[1].max(q[1]), 1));
        for x in x0..=x1 {
            for y in y0..=y1 {
                ent.push(((x << 32) | y, i as u32));
            }
        }
    }
    ent.sort_unstable();
    let touch = |i: usize, j: usize| -> bool {
        let ((a, b2), (c, d)) = (seg(i), seg(j));
        let (o1, o2, o3, o4) = (
            orient(a, b2, c),
            orient(a, b2, d),
            orient(c, d, a),
            orient(c, d, b2),
        );
        // Nearly collinear (pieces of one sampled straight line): the signs
        // of the orientations are rounding noise, so compare the pieces'
        // extents along the line instead.
        let l2 = ((b2[0] - a[0]).powi(2) + (b2[1] - a[1]).powi(2))
            .max((d[0] - c[0]).powi(2) + (d[1] - c[1]).powi(2));
        let tol = 1e-9 * l2;
        if o1.abs() <= tol && o2.abs() <= tol {
            // Collinear: overlap of the projections.
            let k = if (b2[0] - a[0]).abs() >= (b2[1] - a[1]).abs() {
                0
            } else {
                1
            };
            let (s0, s1) = (a[k].min(b2[k]), a[k].max(b2[k]));
            let (t0, t1) = (c[k].min(d[k]), c[k].max(d[k]));
            return s0 <= t1 && t0 <= s1;
        }
        o1 * o2 <= 0.0 && o3 * o4 <= 0.0
    };
    let mut best: Option<(usize, usize)> = None;
    let mut g = 0;
    while g < ent.len() {
        let mut e = g;
        while e < ent.len() && ent[e].0 == ent[g].0 {
            e += 1;
        }
        for x in g..e {
            for y in x + 1..e {
                let (i, j) = (ent[x].1 as usize, ent[y].1 as usize);
                let (i, j) = (i.min(j), i.max(j));
                if i == j || j == i + 1 || (i == 0 && j == n - 1) {
                    continue;
                }
                if best.is_none_or(|bb| (i, j) < bb) && touch(i, j) {
                    best = Some((i, j));
                }
            }
        }
        g = e;
    }
    best.map(|(i, j)| OutlineFault::Crossing(i, j))
}

/// Signed area (positive: counter-clockwise).
pub(crate) fn signed_area(poly: &[[f64; 2]]) -> f64 {
    let n = poly.len();
    (0..n)
        .map(|i| {
            let (a, b) = (poly[i], poly[(i + 1) % n]);
            a[0] * b[1] - b[0] * a[1]
        })
        .sum::<f64>()
        * 0.5
}

/// A deterministic hash in [-0.5, 0.5) for jitter.
fn jitter(i: u64) -> f64 {
    let mut z = i.wrapping_add(0x9E37_79B9_7F4A_7C15);
    z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
    z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
    z ^= z >> 31;
    (z >> 11) as f64 / (1u64 << 53) as f64 - 0.5
}

struct Dt {
    p: Vec<[f64; 2]>,
    t: Vec<[u32; 3]>,
    /// Neighbour across the edge opposite corner k.
    n: Vec<[u32; 3]>,
    dead: Vec<bool>,
    free: Vec<u32>,
    last: u32,
}

impl Dt {
    fn circ(&self, t: u32, d: [f64; 2]) -> f64 {
        let v = self.t[t as usize];
        incircle(
            self.p[v[0] as usize],
            self.p[v[1] as usize],
            self.p[v[2] as usize],
            d,
        )
    }

    fn alloc(&mut self, v: [u32; 3]) -> u32 {
        if let Some(i) = self.free.pop() {
            self.t[i as usize] = v;
            self.n[i as usize] = [NONE; 3];
            self.dead[i as usize] = false;
            i
        } else {
            self.t.push(v);
            self.n.push([NONE; 3]);
            self.dead.push(false);
            (self.t.len() - 1) as u32
        }
    }

    /// The triangle containing `q` (walk from the last one; linear scan if
    /// the walk does not settle).
    fn locate(&self, q: [f64; 2]) -> u32 {
        let mut t = self.last;
        if self.dead[t as usize] {
            t = (0..self.t.len() as u32)
                .find(|&i| !self.dead[i as usize])
                .unwrap_or(0);
        }
        let mut steps = 0usize;
        'walk: loop {
            steps += 1;
            if steps > self.t.len() + 8 {
                break;
            }
            let v = self.t[t as usize];
            for k in 0..3 {
                let a = self.p[v[(k + 1) % 3] as usize];
                let b = self.p[v[(k + 2) % 3] as usize];
                if orient(a, b, q) < 0.0 {
                    let nb = self.n[t as usize][k];
                    if nb == NONE {
                        break 'walk;
                    }
                    t = nb;
                    continue 'walk;
                }
            }
            return t;
        }
        // Fallback: any triangle whose circumcircle holds q (always exists
        // for a point inside the super triangle).
        (0..self.t.len() as u32)
            .filter(|&i| !self.dead[i as usize])
            .find(|&i| {
                let v = self.t[i as usize];
                (0..3).all(|k| {
                    orient(
                        self.p[v[(k + 1) % 3] as usize],
                        self.p[v[(k + 2) % 3] as usize],
                        q,
                    ) >= 0.0
                })
            })
            .unwrap_or(t)
    }

    /// Bowyer-Watson insertion of point `pi`.
    fn insert(&mut self, pi: u32) {
        let q = self.p[pi as usize];
        let t0 = self.locate(q);
        // Cavity: triangles whose circumcircle holds q, connected to t0.
        let mut cav = vec![t0];
        // Cavities are a handful of triangles: a list is enough.
        let mut k = 0;
        while k < cav.len() {
            let t = cav[k];
            k += 1;
            for e in 0..3 {
                let nb = self.n[t as usize][e];
                if nb != NONE && !cav.contains(&nb) && self.circ(nb, q) > 0.0 {
                    cav.push(nb);
                }
            }
        }
        // Boundary edges of the cavity, counter-clockwise, with the outer
        // neighbour.
        let mut bnd: Vec<(u32, u32, u32)> = Vec::new();
        for &t in &cav {
            let v = self.t[t as usize];
            for e in 0..3 {
                let nb = self.n[t as usize][e];
                if nb == NONE || !cav.contains(&nb) {
                    bnd.push((v[(e + 1) % 3], v[(e + 2) % 3], nb));
                }
            }
        }
        for &t in &cav {
            self.dead[t as usize] = true;
            self.free.push(t);
        }
        // Free slots are reused highest first (popped from the end of a
        // sorted list), the same on every run.
        self.free.sort_unstable();
        let mut start: Vec<(u32, u32)> = Vec::with_capacity(bnd.len());
        let mut made = Vec::with_capacity(bnd.len());
        for &(a, b, outer) in &bnd {
            let nt = self.alloc([a, b, pi]);
            self.n[nt as usize][2] = outer;
            if outer != NONE {
                let ov = self.t[outer as usize];
                for e in 0..3 {
                    if ov[(e + 1) % 3] == b && ov[(e + 2) % 3] == a {
                        self.n[outer as usize][e] = nt;
                    }
                }
            }
            start.push((a, nt));
            made.push(nt);
        }
        // Opposite a: edge (b, pi), shared with the new triangle starting at
        // b, whose edge (pi, b) is opposite its corner 1.
        for &nt in &made {
            let b = self.t[nt as usize][1];
            let nx = start.iter().find(|s| s.0 == b).map_or(NONE, |s| s.1);
            self.n[nt as usize][0] = nx;
            if nx != NONE {
                self.n[nx as usize][1] = nt;
            }
        }
        self.last = made[made.len() - 1];
    }

    fn edge_index(&self, t: u32, a: u32, b: u32) -> Option<usize> {
        let v = self.t[t as usize];
        (0..3).find(|&e| v[(e + 1) % 3] == a && v[(e + 2) % 3] == b)
    }

    /// Flips the edge opposite corner `k1` of `t1`. The caller checks that
    /// the quad is strictly convex.
    fn flip(&mut self, t1: u32, k1: usize) {
        let t2 = self.n[t1 as usize][k1];
        let v1 = self.t[t1 as usize];
        let (r, u, v) = (v1[k1], v1[(k1 + 1) % 3], v1[(k1 + 2) % 3]);
        let k2 = self
            .edge_index(t2, v, u)
            .expect("flip: neighbour shares the edge");
        let v2 = self.t[t2 as usize];
        let s = v2[k2];
        let a = self.n[t1 as usize][(k1 + 1) % 3]; // across (v, r)
        let b = self.n[t1 as usize][(k1 + 2) % 3]; // across (r, u)
        let c = self.n[t2 as usize][(k2 + 1) % 3]; // across (u, s)
        let d = self.n[t2 as usize][(k2 + 2) % 3]; // across (s, v)
        self.t[t1 as usize] = [r, u, s];
        self.n[t1 as usize] = [c, t2, b];
        self.t[t2 as usize] = [s, v, r];
        self.n[t2 as usize] = [a, t1, d];
        let relink = |dt: &mut Dt, nb: u32, from: u32, to: u32| {
            if nb != NONE {
                for e in 0..3 {
                    if dt.n[nb as usize][e] == from {
                        dt.n[nb as usize][e] = to;
                    }
                }
            }
        };
        relink(self, a, t1, t2);
        relink(self, c, t2, t1);
    }

    /// True if the quad around the edge opposite corner `k` of `t` is
    /// strictly convex (so the edge can flip).
    fn flippable(&self, t: u32, k: usize) -> bool {
        let t2 = self.n[t as usize][k];
        if t2 == NONE {
            return false;
        }
        let v1 = self.t[t as usize];
        let (r, u, v) = (v1[k], v1[(k + 1) % 3], v1[(k + 2) % 3]);
        let Some(k2) = self.edge_index(t2, v, u) else {
            return false;
        };
        let s = self.t[t2 as usize][k2];
        let p = |i: u32| self.p[i as usize];
        orient(p(r), p(u), p(s)) > 0.0 && orient(p(s), p(v), p(r)) > 0.0
    }
}

/// Proper crossing of segments `a b` and `c d` (no shared endpoints).
fn crosses(a: [f64; 2], b: [f64; 2], c: [f64; 2], d: [f64; 2]) -> bool {
    let o1 = orient(a, b, c);
    let o2 = orient(a, b, d);
    let o3 = orient(c, d, a);
    let o4 = orient(c, d, b);
    o1 * o2 < 0.0 && o3 * o4 < 0.0
}

/// The same edge seen from the neighbouring triangle: (neighbour, its
/// corner opposite the edge), or (NONE, 0).
fn side_of(dt: &Dt, t: u32, k: usize) -> (u32, usize) {
    let t2 = dt.n[t as usize][k];
    if t2 == NONE {
        return (NONE, 0);
    }
    let v = dt.t[t as usize];
    match dt.edge_index(t2, v[(k + 2) % 3], v[(k + 1) % 3]) {
        Some(k2) => (t2, k2),
        None => (NONE, 0),
    }
}

/// The triangles around point `a` (its star), from `vt[a]`; empty if the
/// star does not close (it always does inside the super triangle).
fn star(dt: &Dt, vt: &[u32], a: u32) -> Vec<u32> {
    let t0 = vt[a as usize];
    let mut out = Vec::new();
    if t0 == NONE || dt.dead[t0 as usize] {
        return out;
    }
    let mut t = t0;
    loop {
        let v = dt.t[t as usize];
        let Some(i) = (0..3).find(|&i| v[i] == a) else {
            return Vec::new();
        };
        out.push(t);
        // Across the edge (v[i+2], a): opposite corner i+1.
        let nx = dt.n[t as usize][(i + 1) % 3];
        if nx == NONE || out.len() > 64 + dt.t.len() / 4 {
            return Vec::new();
        }
        t = nx;
        if t == t0 {
            return out;
        }
    }
}

/// True if the live mesh has the edge a-b.
fn has_edge(dt: &Dt, vt: &[u32], a: u32, b: u32) -> bool {
    let s = star(dt, vt, a);
    if s.is_empty() {
        // Fall back to a scan.
        return dt.t.iter().enumerate().any(|(t, v)| {
            !dt.dead[t]
                && (0..3)
                    .any(|e| (v[e], v[(e + 1) % 3]) == (a, b) || (v[e], v[(e + 1) % 3]) == (b, a))
        });
    }
    s.iter().any(|&t| dt.t[t as usize].contains(&b))
}

/// The edges properly crossed by the segment a-b, walking from a's star to
/// b, as (triangle, corner opposite the edge). Empty when the walk meets a
/// point on the segment or does not reach b (the caller then scans).
fn crossing_walk(dt: &Dt, vt: &[u32], a: u32, b: u32) -> Vec<(u32, usize)> {
    let (pa, pb) = (dt.p[a as usize], dt.p[b as usize]);
    let mut out = Vec::new();
    let mut cur = None;
    for t in star(dt, vt, a) {
        let v = dt.t[t as usize];
        let i = (0..3).find(|&i| v[i] == a).unwrap_or(0);
        let (u, w) = (v[(i + 1) % 3], v[(i + 2) % 3]);
        if crosses(pa, pb, dt.p[u as usize], dt.p[w as usize]) {
            cur = Some((t, i));
            break;
        }
    }
    let Some((mut t, mut k)) = cur else {
        return out;
    };
    for _ in 0..dt.t.len() {
        out.push((t, k));
        let (t2, k2) = side_of(dt, t, k);
        if t2 == NONE {
            return Vec::new();
        }
        let v = dt.t[t2 as usize];
        let s = v[k2];
        if s == b {
            return out;
        }
        // The next crossed edge of t2: one of the two edges at s.
        let mut next = None;
        for kk in [(k2 + 1) % 3, (k2 + 2) % 3] {
            let (u, w) = (v[(kk + 1) % 3], v[(kk + 2) % 3]);
            if crosses(pa, pb, dt.p[u as usize], dt.p[w as usize]) {
                next = Some(kk);
            }
        }
        match next {
            Some(kk) => {
                t = t2;
                k = kk;
            }
            None => return Vec::new(),
        }
    }
    Vec::new()
}

/// Triangulates the simple, counter-clockwise polygon `boundary` with
/// interior spacing about `h`; see the module docs.
pub(crate) fn mesh_polygon(boundary: &[[f64; 2]], h: f64, seed: u64) -> Result<Tri2, String> {
    let nb = boundary.len();
    if nb < 3 {
        return Err("a panel outline needs 3 or more points".into());
    }
    if !(h.is_finite() && h > 0.0) {
        return Err(format!("spacing must be positive, got {h}"));
    }
    if signed_area(boundary) <= 0.0 {
        return Err("a panel outline must be counter-clockwise".into());
    }
    let (mut lo, mut hi) = ([f64::INFINITY; 2], [f64::NEG_INFINITY; 2]);
    for p in boundary {
        for k in 0..2 {
            lo[k] = lo[k].min(p[k]);
            hi[k] = hi[k].max(p[k]);
        }
    }
    // Interior lattice points.
    let row = h * 3f64.sqrt() / 2.0;
    let keep = 0.65 * h;
    let mut pts: Vec<[f64; 2]> = boundary.to_vec();
    let rows = ((hi[1] - lo[1]) / row).ceil() as i64 + 1;
    let cols = ((hi[0] - lo[0]) / h).ceil() as i64 + 2;
    // Boundary segments bucketed by row band for the distance test.
    let segs: Vec<([f64; 2], [f64; 2])> = (0..nb)
        .map(|i| (boundary[i], boundary[(i + 1) % nb]))
        .collect();
    for j in 0..rows {
        let y = lo[1] + (j as f64 + 0.5) * row;
        let band: Vec<&([f64; 2], [f64; 2])> = segs
            .iter()
            .filter(|(a, b)| a[1].min(b[1]) - keep <= y && a[1].max(b[1]) + keep >= y)
            .collect();
        for i in 0..cols {
            let x = lo[0] + (i as f64 + if j % 2 == 1 { 0.5 } else { 0.0 }) * h;
            let id = (j as u64) << 32 | (i as u64) ^ seed.rotate_left(17);
            let p = [
                x + 1e-4 * h * jitter(id),
                y + 1e-4 * h * jitter(id ^ 0xABCD_EF01),
            ];
            // Even-odd over the band's segments: only segments that span
            // the row can cross p's horizontal ray, and every one of them
            // is in the band (jitter is far below `keep`). Same arithmetic
            // as `inside` (a = the later point), so the same answer.
            let mut c_in = false;
            for (b, a) in band.iter().map(|s| (s.0, s.1)) {
                if (a[1] > p[1]) != (b[1] > p[1])
                    && p[0] < (b[0] - a[0]) * (p[1] - a[1]) / (b[1] - a[1]) + a[0]
                {
                    c_in = !c_in;
                }
            }
            if !c_in {
                continue;
            }
            if band.iter().any(|(a, b)| seg_dist(p, *a, *b) < keep) {
                continue;
            }
            pts.push(p);
        }
    }
    // Normalise to the unit box around the centre for the predicates.
    let c = [(lo[0] + hi[0]) * 0.5, (lo[1] + hi[1]) * 0.5];
    let s = 1.0 / (hi[0] - lo[0]).max(hi[1] - lo[1]).max(1e-12);
    let np = pts.len();
    let mut p: Vec<[f64; 2]> = pts
        .iter()
        .map(|q| [(q[0] - c[0]) * s, (q[1] - c[1]) * s])
        .collect();
    // Super triangle.
    p.push([-20.0, -20.0]);
    p.push([20.0, -20.0]);
    p.push([0.0, 20.0]);
    let sv = [np as u32, np as u32 + 1, np as u32 + 2];
    let mut dt = Dt {
        p,
        t: vec![sv],
        n: vec![[NONE; 3]],
        dead: vec![false],
        free: Vec::new(),
        last: 0,
    };
    for i in 0..np as u32 {
        dt.insert(i);
    }
    // Recover the boundary segments. `vt`: a live triangle at each point,
    // so edges are found by walking a point's star, not the whole mesh.
    let mut vt = vec![NONE; dt.p.len()];
    for (t, v) in dt.t.iter().enumerate() {
        if !dt.dead[t] {
            for &x in v {
                vt[x as usize] = t as u32;
            }
        }
    }
    let cons: Vec<(u32, u32)> = (0..nb as u32).map(|i| (i, (i + 1) % nb as u32)).collect();
    // The boundary segments are the consecutive boundary points.
    let is_cons = move |a: u32, b: u32| {
        let n = nb as u32;
        a < n && b < n && ((a + 1) % n == b || (b + 1) % n == a)
    };
    for &(a, b) in &cons {
        if has_edge(&dt, &vt, a, b) {
            continue;
        }
        let (pa, pb) = (dt.p[a as usize], dt.p[b as usize]);
        // The first flippable edge crossing a-b, in triangle order (the
        // smallest (triangle, corner)); the edges crossing a-b are the ones
        // met walking from a to b, so only those are tested, with the full
        // scan when the walk finds none (degenerate or to confirm).
        let test = |dt: &Dt, t: u32, k: usize| {
            let v = dt.t[t as usize];
            let (u, w) = (v[(k + 1) % 3], v[(k + 2) % 3]);
            !(u == a || u == b || w == a || w == b)
                && crosses(pa, pb, dt.p[u as usize], dt.p[w as usize])
                && dt.flippable(t, k)
        };
        let mut guard = 0usize;
        loop {
            guard += 1;
            if guard > 100_000 {
                return Err(format!("could not recover boundary edge {a}-{b}"));
            }
            let mut found: Option<(u32, usize)> = None;
            for (t, k) in crossing_walk(&dt, &vt, a, b) {
                for (tt, kk) in [(t, k), side_of(&dt, t, k)] {
                    if tt != NONE && found.is_none_or(|f| (tt, kk) < f) && test(&dt, tt, kk) {
                        found = Some((tt, kk));
                    }
                }
            }
            if found.is_none() {
                'scan: for t in 0..dt.t.len() as u32 {
                    if dt.dead[t as usize] {
                        continue;
                    }
                    for k in 0..3 {
                        if test(&dt, t, k) {
                            found = Some((t, k));
                            break 'scan;
                        }
                    }
                }
            }
            match found {
                Some((t, k)) => {
                    let t2 = dt.n[t as usize][k];
                    dt.flip(t, k);
                    for tt in [t, t2] {
                        for &x in &dt.t[tt as usize] {
                            vt[x as usize] = tt;
                        }
                    }
                }
                None => break,
            }
        }
        if !has_edge(&dt, &vt, a, b) {
            return Err(format!("could not recover boundary edge {a}-{b}"));
        }
    }
    // Drop the outside: flood from the super triangle's triangles without
    // crossing a boundary segment.
    let mut out = vec![false; dt.t.len()];
    let mut stack: Vec<u32> = (0..dt.t.len() as u32)
        .filter(|&t| !dt.dead[t as usize] && dt.t[t as usize].iter().any(|&v| v as usize >= np))
        .collect();
    for &t in &stack {
        out[t as usize] = true;
    }
    while let Some(t) = stack.pop() {
        let v = dt.t[t as usize];
        for k in 0..3 {
            let (a, b) = (v[(k + 1) % 3], v[(k + 2) % 3]);
            if is_cons(a, b) {
                continue;
            }
            let nb2 = dt.n[t as usize][k];
            if nb2 != NONE && !out[nb2 as usize] {
                out[nb2 as usize] = true;
                stack.push(nb2);
            }
        }
    }
    for t in 0..dt.t.len() {
        if out[t] && !dt.dead[t] {
            dt.dead[t] = true;
        }
    }
    // Cut the outside's links so flips never cross the boundary.
    for t in 0..dt.t.len() {
        if dt.dead[t] {
            continue;
        }
        for k in 0..3 {
            let nb2 = dt.n[t][k];
            if nb2 != NONE && dt.dead[nb2 as usize] {
                dt.n[t][k] = NONE;
            }
        }
    }
    // Smoothing with Delaunay flips.
    for _round in 0..4 {
        lawson(&mut dt, &is_cons);
        smooth(&mut dt, nb, np);
    }
    lawson(&mut dt, &is_cons);
    let mut tris: Vec<[u32; 3]> = (0..dt.t.len())
        .filter(|&t| !dt.dead[t])
        .map(|t| dt.t[t])
        .collect();
    // A canonical order: rotate each so its smallest vertex is first, sort.
    for t in tris.iter_mut() {
        let m = (0..3).min_by_key(|&k| t[k]).unwrap_or(0);
        *t = [t[m], t[(m + 1) % 3], t[(m + 2) % 3]];
    }
    tris.sort_unstable();
    let pts: Vec<[f64; 2]> = dt.p[..np]
        .iter()
        .map(|q| [q[0] / s + c[0], q[1] / s + c[1]])
        .collect();
    // Boundary points stay exactly as given.
    let mut pts = pts;
    pts[..nb].copy_from_slice(boundary);
    // Every point used?
    let mut used = vec![false; np];
    for t in &tris {
        for &v in t {
            used[v as usize] = true;
        }
    }
    if let Some(i) = used.iter().position(|u| !u) {
        return Err(format!("point {i} is in no triangle"));
    }
    Ok(Tri2 { pts, tris })
}

/// Delaunay flips of every interior edge that is not a boundary segment.
fn lawson(dt: &mut Dt, cons: &dyn Fn(u32, u32) -> bool) {
    for _pass in 0..50 {
        let mut flipped = 0usize;
        for t in 0..dt.t.len() as u32 {
            if dt.dead[t as usize] {
                continue;
            }
            for k in 0..3 {
                let t2 = dt.n[t as usize][k];
                if t2 == NONE {
                    continue;
                }
                let v = dt.t[t as usize];
                let (u, w) = (v[(k + 1) % 3], v[(k + 2) % 3]);
                if cons(u, w) {
                    continue;
                }
                let Some(k2) = dt.edge_index(t2, w, u) else {
                    continue;
                };
                let s = dt.t[t2 as usize][k2];
                if dt.circ(t, dt.p[s as usize]) > 1e-14 && dt.flippable(t, k) {
                    dt.flip(t, k);
                    flipped += 1;
                    break;
                }
            }
        }
        if flipped == 0 {
            break;
        }
    }
}

/// One round of Laplacian smoothing of the interior points (index `nb..np`),
/// each move kept only if no triangle around the point inverts or gets
/// thinner than a tenth of its old area.
fn smooth(dt: &mut Dt, nb: usize, np: usize) {
    let mut around: Vec<Vec<u32>> = vec![Vec::new(); np];
    for t in 0..dt.t.len() {
        if dt.dead[t] {
            continue;
        }
        for &v in &dt.t[t] {
            if (v as usize) < np {
                around[v as usize].push(t as u32);
            }
        }
    }
    for i in nb..np {
        let ts = &around[i];
        if ts.is_empty() {
            continue;
        }
        let mut nbrs: Vec<u32> = Vec::with_capacity(ts.len() * 2);
        for &t in ts {
            for &v in &dt.t[t as usize] {
                if v as usize != i && !nbrs.contains(&v) {
                    nbrs.push(v);
                }
            }
        }
        let mut m = [0.0f64; 2];
        for &v in &nbrs {
            m[0] += dt.p[v as usize][0];
            m[1] += dt.p[v as usize][1];
        }
        let k = nbrs.len() as f64;
        let target = [m[0] / k, m[1] / k];
        let old = dt.p[i];
        let area = |dt: &Dt, t: u32| {
            let v = dt.t[t as usize];
            orient(
                dt.p[v[0] as usize],
                dt.p[v[1] as usize],
                dt.p[v[2] as usize],
            )
        };
        let before: Vec<f64> = ts.iter().map(|&t| area(dt, t)).collect();
        dt.p[i] = target;
        let ok = ts
            .iter()
            .zip(&before)
            .all(|(&t, &a0)| area(dt, t) > 0.1 * a0.max(0.0));
        if !ok {
            dt.p[i] = old;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn outline_faults_are_found() {
        let sq = vec![[0.0, 0.0], [1.0, 0.0], [1.0, 1.0], [0.0, 1.0]];
        assert_eq!(outline_fault(&sq), None);
        assert_eq!(outline_fault(&circle(500, 1.0)), None);
        let bow = vec![[0.0, 0.0], [2.0, 1.0], [2.0, 0.0], [0.0, 1.5]];
        assert_eq!(outline_fault(&bow), Some(OutlineFault::Crossing(0, 2)));
        let dup = vec![[0.0, 0.0], [1.0, 0.0], [1.0, 0.0], [1.0, 1.0]];
        assert_eq!(outline_fault(&dup), Some(OutlineFault::ZeroLength(1)));
        // Two squares touching at a corner (a pinch).
        let pinch = vec![
            [0.0, 0.0],
            [1.0, 0.0],
            [1.0, 1.0],
            [2.0, 1.0],
            [2.0, 2.0],
            [1.0, 2.0],
            [1.0, 1.0],
            [0.0, 1.0],
        ];
        assert!(matches!(
            outline_fault(&pinch),
            Some(OutlineFault::Crossing(..)) | Some(OutlineFault::ZeroLength(..))
        ));
        // A long tilted straight side sampled finely is not a crossing.
        let mut tilt: Vec<[f64; 2]> = (0..=400)
            .map(|k| [0.37 * k as f64 / 400.0, 0.29 * k as f64 / 400.0])
            .collect();
        tilt.push([-0.2, 0.5]);
        assert_eq!(outline_fault(&tilt), None);
        // A spike folding back on itself.
        let spike = vec![[0.0, 0.0], [1.0, 0.0], [0.5, 0.0], [0.5, 1.0]];
        assert!(outline_fault(&spike).is_some());
    }

    fn circle(n: usize, r: f64) -> Vec<[f64; 2]> {
        (0..n)
            .map(|i| {
                let a = i as f64 / n as f64 * std::f64::consts::TAU;
                [r * a.cos(), r * a.sin()]
            })
            .collect()
    }

    #[test]
    fn disc_is_covered_and_keeps_its_boundary() {
        let b = circle(64, 1.0);
        let h = std::f64::consts::TAU / 64.0;
        let m = mesh_polygon(&b, h, 1).unwrap();
        let area: f64 = m
            .tris
            .iter()
            .map(|t| {
                orient(
                    m.pts[t[0] as usize],
                    m.pts[t[1] as usize],
                    m.pts[t[2] as usize],
                ) * 0.5
            })
            .sum();
        assert!((area - signed_area(&b)).abs() < 1e-9, "area {area}");
        assert!(m.tris.iter().all(|t| orient(
            m.pts[t[0] as usize],
            m.pts[t[1] as usize],
            m.pts[t[2] as usize]
        ) > 0.0));
        let mut e = std::collections::HashSet::new();
        for t in &m.tris {
            for k in 0..3 {
                e.insert((t[k], t[(k + 1) % 3]));
            }
        }
        for i in 0..64u32 {
            assert!(e.contains(&(i, (i + 1) % 64)), "boundary edge {i}");
        }
        assert_eq!(&m.pts[..64], &b[..]);
    }

    #[test]
    fn sharp_corner_edges_are_recovered() {
        // A wedge with a 20 degree tip: its boundary edges encroach.
        let t = 20f64.to_radians().tan();
        let mut b: Vec<[f64; 2]> = (0..=10).map(|i| [i as f64 * 0.1, 0.0]).collect();
        for i in 1..=3 {
            b.push([1.0, t * i as f64 / 3.0]);
        }
        for i in (1..10).rev() {
            b.push([i as f64 * 0.1, t * i as f64 * 0.1]);
        }
        let m = mesh_polygon(&b, 0.1, 2).unwrap();
        let n = b.len() as u32;
        let mut e = std::collections::HashSet::new();
        for tr in &m.tris {
            for k in 0..3 {
                e.insert((tr[k], tr[(k + 1) % 3]));
            }
        }
        for i in 0..n {
            assert!(e.contains(&(i, (i + 1) % n)), "edge {i}");
        }
    }
}
