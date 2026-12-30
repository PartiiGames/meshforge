//! The body as a signed distance field: tapered elliptical sweeps and
//! ellipsoids joined by smooth unions, and its extraction as a closed
//! triangle mesh (surface nets with one vertex per surface sheet in a
//! cell, so touching sheets do not fuse into non-manifold edges).
//!
//! Everything here is in body units (withers height = 1). Plain `f32`
//! arithmetic with `sqrt` only: the same bits on every target.

use crate::math::{add, cross, dot, length, normalize, scale, sub, Vec3};

/// Added to `x * x` under the root when a one-sided part is mirrored: keeps
/// the field smooth across the middle.
const MIRROR_EPS: f32 = 0.012;

/// One station of a sweep before smoothing.
#[derive(Clone, Copy, Debug)]
pub(super) struct Station {
    pub c: Vec3,
    /// Half width along the sweep's side axis.
    pub ru: f32,
    /// Half height across it.
    pub rv: f32,
}

#[derive(Clone, Copy, Debug)]
struct Seg {
    a: Vec3,
    t: Vec3,
    n: Vec3,
    side: Vec3,
    len: f32,
    ra: [f32; 2],
    rb: [f32; 2],
}

#[derive(Clone, Debug)]
pub(super) enum Shape {
    /// Sections along a curve; `square` 0 = elliptical, 1 = boxy; `cap` =
    /// how far the ends bulge out, in section radii.
    Sweep {
        segs: Vec<SegBox>,
        square: f32,
        cap: f32,
        /// How far the edges bend across the section, in half widths. A
        /// bent sweep is a sheet of even thickness.
        cup: f32,
    },
    /// Ellipsoid with orthonormal axes.
    Blob { c: Vec3, r: Vec3, ax: [Vec3; 3] },
}

#[derive(Clone, Copy, Debug)]
pub(super) struct SegBox(Seg);

#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum Op {
    Add,
    Cut,
}

#[derive(Clone, Debug)]
pub(super) struct Prim {
    pub shape: Shape,
    /// Blend radius with what came before.
    pub k: f32,
    pub op: Op,
    /// Modelled on the left (+X) side and mirrored.
    pub mirrored: bool,
    lo: Vec3,
    hi: Vec3,
}

/// `BENT`: `cup` is not 0. Known when compiled: few parts are bent, and with
/// the tests in the loop an animal took up to half as long again.
fn seg_eval<const BENT: bool>(s: &Seg, p: Vec3, square: f32, cap: f32, cup: f32, ends: [bool; 2]) -> f32 {
    let d = sub(p, s.a);
    let w = dot(d, s.t);
    let f = if s.len > 0.0 { (w / s.len).clamp(0.0, 1.0) } else { 0.0 };
    let over = w - f * s.len;
    let mut ru = s.ra[0] + (s.rb[0] - s.ra[0]) * f;
    let mut rv = s.ra[1] + (s.rb[1] - s.ra[1]) * f;
    let mut rw = (0.5 * (ru + rv) * cap).max(1e-4);
    if BENT && !ends[(over > 0.0) as usize] {
        // Inside the chain a round cap would stand out where a flat part
        // gets narrower, and make a saw of its edge: it goes on as before.
        rw = rw.min(0.8 * rv);
        let e = (over / s.len).clamp(-1.0, 1.0);
        ru = (ru + (s.rb[0] - s.ra[0]) * e).max(0.5 * ru);
        rv = (rv + (s.rb[1] - s.ra[1]) * e).max(0.5 * rv);
    }
    let (mut u, mut v) = (dot(d, s.side), dot(d, s.n));
    if BENT {
        (u, v) = bent(u, v, ru, cup);
        // A sheet of even thickness with a round edge: the thin edge of an
        // ellipse falls between the points of the grid.
        return quad([(u.abs() - (ru - rv).max(0.0)).max(0.0), v, over], [ru.min(rv), rv, rw], square);
    }
    quad([u, v, over], [ru, rv, rw], square)
}

fn chain_eval<const BENT: bool>(segs: &[SegBox], p: Vec3, square: f32, cap: f32, cup: f32) -> f32 {
    let mut d = f32::MAX;
    for (i, s) in segs.iter().enumerate() {
        d = d.min(seg_eval::<BENT>(&s.0, p, square, cap, cup, [i == 0, i + 1 == segs.len()]));
    }
    d
}

/// A point of a section bent by `cup`, as if it were flat.
fn bent(u: f32, v: f32, ru: f32, cup: f32) -> (f32, f32) {
    if cup == 0.0 {
        return (u, v);
    }
    // Distances grow with the slope: taken back out, so that steps towards
    // the surface do not overshoot.
    let x = (u / ru).clamp(-1.5, 1.5);
    (u, (v - cup * ru * x * x) / (1.0 + 4.0 * cup * cup * x * x).sqrt())
}

/// First-order distance to an ellipsoid (or its boxier cousin).
fn quad(q: Vec3, r: Vec3, square: f32) -> f32 {
    let u = [q[0] / r[0], q[1] / r[1], q[2] / r[2]];
    let k0 = (u[0] * u[0] + u[1] * u[1] + u[2] * u[2]).sqrt();
    let rm = r[0].min(r[1]).min(r[2]);
    if k0 < 1e-3 {
        return -rm;
    }
    let g = [u[0] / r[0], u[1] / r[1], u[2] / r[2]];
    let k1 = (g[0] * g[0] + g[1] * g[1] + g[2] * g[2]).sqrt();
    let mut l = k0;
    if square > 0.0 {
        let u2 = [u[0] * u[0], u[1] * u[1], u[2] * u[2]];
        let k4 = (u2[0] * u2[0] + u2[1] * u2[1] + u2[2] * u2[2]).sqrt().sqrt();
        l = k0 + (k4 - k0) * square;
    }
    // |grad k0| = k1 / k0.
    ((l - 1.0) * k0 / k1).max(-rm)
}

impl Shape {
    fn eval(&self, p: Vec3) -> f32 {
        match self {
            Shape::Sweep { segs, square, cap, cup } => {
                if *cup == 0.0 {
                    chain_eval::<false>(segs, p, *square, *cap, *cup)
                } else {
                    chain_eval::<true>(segs, p, *square, *cap, *cup)
                }
            }
            Shape::Blob { c, r, ax } => {
                let q = sub(p, *c);
                quad([dot(q, ax[0]), dot(q, ax[1]), dot(q, ax[2])], *r, 0.0)
            }
        }
    }
}

/// Catmull-Rom value (centripetal is not needed: stations are even enough).
pub(super) fn cr(a: f32, b: f32, c: f32, d: f32, t: f32) -> f32 {
    let (t2, t3) = (t * t, t * t * t);
    0.5 * (2.0 * b + (c - a) * t + (2.0 * a - 5.0 * b + 4.0 * c - d) * t2 + (3.0 * b - a - 3.0 * c + d) * t3)
}

/// Smooth subdivision of `st` into `n` pieces per span.
pub(super) fn smooth_stations(st: &[Station], n: usize) -> Vec<Station> {
    let m = st.len();
    let at = |i: isize| st[i.clamp(0, m as isize - 1) as usize];
    let mut out = Vec::with_capacity((m - 1) * n + 1);
    for i in 0..m - 1 {
        let i = i as isize;
        let (a, b, c, d) = (at(i - 1), at(i), at(i + 1), at(i + 2));
        for k in 0..n {
            let t = k as f32 / n as f32;
            let lo = |x: f32, y: f32| 0.5 * x.min(y);
            out.push(Station {
                c: std::array::from_fn(|j| cr(a.c[j], b.c[j], c.c[j], d.c[j], t)),
                ru: cr(a.ru, b.ru, c.ru, d.ru, t).max(lo(b.ru, c.ru)),
                rv: cr(a.rv, b.rv, c.rv, d.rv, t).max(lo(b.rv, c.rv)),
            });
        }
    }
    out.push(st[m - 1]);
    out
}

impl Prim {
    fn finish(shape: Shape, k: f32, op: Op, mirrored: bool) -> Prim {
        let (mut lo, mut hi) = ([f32::MAX; 3], [f32::MIN; 3]);
        let mut grow = |c: Vec3, r: f32| {
            for i in 0..3 {
                lo[i] = lo[i].min(c[i] - r);
                hi[i] = hi[i].max(c[i] + r);
            }
        };
        match &shape {
            Shape::Sweep { segs, .. } => {
                for s in segs {
                    let s = &s.0;
                    grow(s.a, s.ra[0].max(s.ra[1]));
                    grow(add(s.a, scale(s.t, s.len)), s.rb[0].max(s.rb[1]));
                }
            }
            Shape::Blob { c, r, ax } => {
                for i in 0..3 {
                    let e = (0..3).map(|a| ax[a][i].abs() * r[a]).sum::<f32>();
                    lo[i] = c[i] - e;
                    hi[i] = c[i] + e;
                }
            }
        }
        Prim { shape, k, op, mirrored, lo, hi }
    }

    /// Sweep through `st` with sections spanned by `side` and the direction
    /// across it.
    pub fn sweep(st: &[Station], side: Vec3, square: f32, cap: f32, k: f32, mirrored: bool) -> Prim {
        let s = smooth_stations(st, 4);
        let mut segs = Vec::with_capacity(s.len() - 1);
        for w in s.windows(2) {
            let d = sub(w[1].c, w[0].c);
            let len = length(d);
            if len < 1e-6 {
                continue;
            }
            let t = scale(d, 1.0 / len);
            let sd = normalize(sub(side, scale(t, dot(side, t))));
            segs.push(SegBox(Seg {
                a: w[0].c,
                t,
                n: cross(t, sd),
                side: sd,
                len,
                ra: [w[0].ru, w[0].rv],
                rb: [w[1].ru, w[1].rv],
            }));
        }
        Prim::finish(Shape::Sweep { segs, square, cap, cup: 0.0 }, k, Op::Add, mirrored)
    }

    /// Ellipsoid turned by `rx` (radians) about X.
    pub fn blob(c: Vec3, r: Vec3, rx: f32, k: f32, mirrored: bool) -> Prim {
        let (s, co) = (libm::sinf(rx), libm::cosf(rx));
        Prim::blob_axes(c, r, [[1.0, 0.0, 0.0], [0.0, co, s], [0.0, -s, co]], k, mirrored)
    }

    pub fn blob_axes(c: Vec3, r: Vec3, ax: [Vec3; 3], k: f32, mirrored: bool) -> Prim {
        Prim::finish(Shape::Blob { c, r, ax }, k, Op::Add, mirrored)
    }

    /// Bends the sections of a sweep (see [`Shape::Sweep`]).
    pub fn cup(mut self, by: f32) -> Prim {
        if let (Shape::Sweep { cup, segs, .. }, true) = (&mut self.shape, by != 0.0) {
            *cup = by;
            let wide = segs.iter().map(|s| s.0.ra[0].max(s.0.rb[0])).fold(0.0, f32::max);
            for i in 0..3 {
                self.lo[i] -= wide * by.abs();
                self.hi[i] += wide * by.abs();
            }
        }
        self
    }

    pub fn cut(mut self) -> Prim {
        self.op = Op::Cut;
        self
    }

    /// Distance of the part alone at `p` (either side for mirrored parts).
    pub fn eval(&self, p: Vec3) -> f32 {
        self.shape.eval(if self.mirrored { mirror(p) } else { p })
    }

    fn box_dist(&self, p: Vec3) -> f32 {
        let mut s = 0.0;
        for i in 0..3 {
            let d = (self.lo[i] - p[i]).max(p[i] - self.hi[i]).max(0.0);
            s += d * d;
        }
        s.sqrt()
    }
}

fn mirror(p: Vec3) -> Vec3 {
    [(p[0] * p[0] + MIRROR_EPS * MIRROR_EPS).sqrt(), p[1], p[2]]
}

fn smin(a: f32, b: f32, k: f32) -> f32 {
    let h = (k - (a - b).abs()).max(0.0) / k.max(1e-6);
    a.min(b) - h * h * k * 0.25
}

/// The whole body.
#[derive(Clone, Debug, Default)]
pub(super) struct Field {
    pub prims: Vec<Prim>,
}

impl Field {
    pub fn eval(&self, p: Vec3) -> f32 {
        let m = mirror(p);
        let mut acc = f32::MAX;
        for s in &self.prims {
            let q = if s.mirrored { m } else { p };
            let far = 0.5 * s.box_dist(q);
            match s.op {
                Op::Add => {
                    if far > acc + s.k {
                        continue;
                    }
                    let d = s.shape.eval(q);
                    acc = if acc == f32::MAX { d } else { smin(acc, d, s.k) };
                }
                Op::Cut => {
                    if -far < acc - s.k {
                        continue;
                    }
                    acc = -smin(-acc, s.shape.eval(q), s.k);
                }
            }
        }
        // The ground.
        -smin(-acc, p[1], 0.008)
    }

    /// Unit gradient, over a step `e`.
    pub fn normal(&self, p: Vec3, e: f32) -> Vec3 {
        // Four samples at the corners of a tetrahedron.
        const T: [Vec3; 4] = [[1.0, -1.0, -1.0], [-1.0, -1.0, 1.0], [-1.0, 1.0, -1.0], [1.0, 1.0, 1.0]];
        let mut g = [0.0; 3];
        for t in T {
            g = add(g, scale(t, self.eval(add(p, scale(t, e)))));
        }
        normalize(g)
    }

    /// Moves `p` onto the surface.
    pub fn project(&self, mut p: Vec3, steps: usize, e: f32) -> Vec3 {
        for _ in 0..steps {
            let d = self.eval(p);
            let n = self.normal(p, e);
            p = sub(p, scale(n, d.clamp(-4.0 * e, 4.0 * e)));
        }
        p
    }

    fn bounds(&self) -> (Vec3, Vec3) {
        let (mut lo, mut hi) = ([f32::MAX; 3], [f32::MIN; 3]);
        for s in self.prims.iter().filter(|s| s.op == Op::Add) {
            for i in 0..3 {
                lo[i] = lo[i].min(s.lo[i] - 0.5 * s.k);
                hi[i] = hi[i].max(s.hi[i] + 0.5 * s.k);
            }
            if s.mirrored {
                lo[0] = lo[0].min(-s.hi[0] - 0.5 * s.k);
            }
        }
        lo[1] = lo[1].max(-0.02);
        (lo, hi)
    }
}

/// Vertices and outward triangles.
pub(super) struct Soup {
    pub pos: Vec<Vec3>,
    pub tris: Vec<[u32; 3]>,
}

/// Cube edges as corner pairs (corner bits: x | y << 1 | z << 2).
const EDGES: [(usize, usize); 12] = [
    (0, 1), (2, 3), (4, 5), (6, 7),
    (0, 2), (1, 3), (4, 6), (5, 7),
    (0, 4), (1, 5), (2, 6), (3, 7),
];
/// Cube faces as corner cycles.
const FACES: [[usize; 4]; 6] = [
    [0, 2, 6, 4], [1, 3, 7, 5],
    [0, 1, 5, 4], [2, 3, 7, 6],
    [0, 1, 3, 2], [4, 5, 7, 6],
];

/// Per inside mask: the sheet of every edge (255: not crossed) and the
/// number of sheets.
fn sheet_table() -> Vec<([u8; 12], u8)> {
    let edge = |a: usize, b: usize| {
        EDGES.iter().position(|&e| e == (a.min(b), a.max(b))).expect("cube edge")
    };
    (0..256usize)
        .map(|m| {
            let mut up: [usize; 12] = std::array::from_fn(|i| i);
            fn root(up: &[usize; 12], mut i: usize) -> usize {
                while up[i] != i {
                    i = up[i];
                }
                i
            }
            let ins = |c: usize| m >> c & 1 == 1;
            for f in FACES {
                let e: [usize; 4] = std::array::from_fn(|i| edge(f[i], f[(i + 1) % 4]));
                let x: Vec<usize> = (0..4).filter(|&i| ins(f[i]) != ins(f[(i + 1) % 4])).collect();
                let mut join = |a: usize, b: usize| {
                    let (a, b) = (root(&up, a), root(&up, b));
                    up[a.max(b)] = a.min(b);
                };
                if x.len() == 2 {
                    join(e[x[0]], e[x[1]]);
                } else if x.len() == 4 {
                    // Diagonal corners: each inside corner keeps its own sheet.
                    for i in 0..4 {
                        if ins(f[i]) {
                            join(e[(i + 3) % 4], e[i]);
                        }
                    }
                }
            }
            let mut id = [255u8; 12];
            let mut n = 0;
            let mut roots: Vec<usize> = Vec::new();
            for (i, &(a, b)) in EDGES.iter().enumerate() {
                if ins(a) == ins(b) {
                    continue;
                }
                let r = root(&up, i);
                id[i] = match roots.iter().position(|&x| x == r) {
                    Some(k) => k as u8,
                    None => {
                        roots.push(r);
                        n += 1;
                        n - 1
                    }
                };
            }
            (id, n)
        })
        .collect()
}

const BLOCK: usize = 8;

/// Extracts the zero surface with cells of size `h`.
pub(super) fn extract(field: &Field, h: f32) -> Soup {
    let (lo, hi) = field.bounds();
    let lo = [0, 1, 2].map(|i| lo[i] - 2.0 * h);
    let dim = [0, 1, 2].map(|i| ((((hi[i] - lo[i]) / h) as usize + 3) / BLOCK + 1) * BLOCK);
    let (nx, ny, nz) = (dim[0], dim[1], dim[2]);
    let at = |x: usize, y: usize, z: usize| -> Vec3 {
        [lo[0] + x as f32 * h, lo[1] + y as f32 * h, lo[2] + z as f32 * h]
    };
    let mut val = vec![0.0f32; nx * ny * nz];
    let slab = nx * ny * BLOCK;
    let reach = 1.75 * 0.5 * BLOCK as f32 * h * 1.733;
    let fill = |bz: usize, out: &mut [f32]| {
        for by in 0..ny / BLOCK {
            for bx in 0..nx / BLOCK {
                let o = [bx * BLOCK, by * BLOCK, bz * BLOCK];
                let mid = add(at(o[0], o[1], o[2]), [0.5 * (BLOCK - 1) as f32 * h; 3]);
                let c = field.eval(mid);
                for z in 0..BLOCK {
                    for y in 0..BLOCK {
                        let row = (z * ny + o[1] + y) * nx + o[0];
                        for x in 0..BLOCK {
                            out[row + x] = if c.abs() > reach {
                                c
                            } else {
                                field.eval(at(o[0] + x, o[1] + y, o[2] + z))
                            };
                        }
                    }
                }
            }
        }
    };
    #[cfg(feature = "rayon")]
    {
        use rayon::prelude::*;
        val.par_chunks_mut(slab).enumerate().for_each(|(i, s)| fill(i, s));
    }
    #[cfg(not(feature = "rayon"))]
    for (i, s) in val.chunks_mut(slab).enumerate() {
        fill(i, s);
    }

    let table = sheet_table();
    let idx = |x: usize, y: usize, z: usize| (z * ny + y) * nx + x;
    // First vertex and inside mask of every cell on the surface.
    let mut first = vec![u32::MAX; nx * ny * nz];
    let mut masks = vec![0u8; nx * ny * nz];
    let mut pos: Vec<Vec3> = Vec::new();
    for z in 0..nz - 1 {
        for y in 0..ny - 1 {
            for x in 0..nx - 1 {
                let v: [f32; 8] =
                    std::array::from_fn(|c| val[idx(x + (c & 1), y + (c >> 1 & 1), z + (c >> 2))]);
                let mask = (0..8).fold(0usize, |m, c| m | usize::from(v[c] < 0.0) << c);
                if mask == 0 || mask == 255 {
                    continue;
                }
                let i = idx(x, y, z);
                masks[i] = mask as u8;
                first[i] = pos.len() as u32;
                let (id, n) = &table[mask];
                for s in 0..*n {
                    let mut sum = [0.0f32; 3];
                    let mut cnt = 0.0;
                    for (e, &(a, b)) in EDGES.iter().enumerate() {
                        if id[e] != s {
                            continue;
                        }
                        let f = v[a] / (v[a] - v[b]);
                        let pc = |c: usize| [(c & 1) as f32, (c >> 1 & 1) as f32, (c >> 2) as f32];
                        let (pa, pb) = (pc(a), pc(b));
                        sum = add(sum, add(pa, scale(sub(pb, pa), f)));
                        cnt += 1.0;
                    }
                    pos.push(add(at(x, y, z), scale(sum, h / cnt)));
                }
            }
        }
    }
    let vert = |x: usize, y: usize, z: usize, e: usize| {
        let i = idx(x, y, z);
        first[i] + table[masks[i] as usize].0[e] as u32
    };
    let mut quads: Vec<[u32; 4]> = Vec::new();
    for z in 1..nz - 1 {
        for y in 1..ny - 1 {
            for x in 1..nx - 1 {
                let a = val[idx(x, y, z)] < 0.0;
                // Around an x edge: cells (y-1, z-1), (y, z-1), (y, z), (y-1, z).
                let mut put = |b: bool, q: [u32; 4]| {
                    if a && !b {
                        quads.push(q);
                    } else if !a && b {
                        quads.push([q[3], q[2], q[1], q[0]]);
                    }
                };
                let b = val[idx(x + 1, y, z)] < 0.0;
                if a != b {
                    put(b, [vert(x, y - 1, z - 1, 3), vert(x, y, z - 1, 2), vert(x, y, z, 0), vert(x, y - 1, z, 1)]);
                }
                let b = val[idx(x, y + 1, z)] < 0.0;
                if a != b {
                    put(b, [vert(x - 1, y, z - 1, 7), vert(x - 1, y, z, 5), vert(x, y, z, 4), vert(x, y, z - 1, 6)]);
                }
                let b = val[idx(x, y, z + 1)] < 0.0;
                if a != b {
                    put(b, [vert(x - 1, y - 1, z, 11), vert(x, y - 1, z, 10), vert(x, y, z, 8), vert(x - 1, y, z, 9)]);
                }
            }
        }
    }
    // Onto the surface, with a little evening out along it.
    relax(field, &mut pos, &quads, h);
    let mut tris = Vec::with_capacity(quads.len() * 2);
    for q in &quads {
        let p = q.map(|i| pos[i as usize]);
        let l = |a: Vec3, b: Vec3| dot(sub(a, b), sub(a, b));
        if l(p[0], p[2]) <= l(p[1], p[3]) {
            tris.push([q[0], q[1], q[2]]);
            tris.push([q[0], q[2], q[3]]);
        } else {
            tris.push([q[0], q[1], q[3]]);
            tris.push([q[1], q[2], q[3]]);
        }
    }
    Soup { pos, tris }
}

/// Runs `f` over `0..n`, in parallel with `rayon`.
pub(super) fn map_n<T: Send>(n: usize, f: impl Fn(usize) -> T + Sync + Send) -> Vec<T> {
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

fn relax(field: &Field, pos: &mut Vec<Vec3>, quads: &[[u32; 4]], h: f32) {
    for _ in 0..2 {
        let mut sum = vec![[0.0f32; 3]; pos.len()];
        let mut cnt = vec![0.0f32; pos.len()];
        for q in quads {
            for i in 0..4 {
                let (a, b) = (q[i] as usize, q[(i + 1) % 4] as usize);
                sum[a] = add(sum[a], pos[b]);
                cnt[a] += 1.0;
            }
        }
        *pos = map_n(pos.len(), |i| {
            let p = pos[i];
            if cnt[i] == 0.0 {
                return p;
            }
            let m = scale(sum[i], 1.0 / cnt[i]);
            field.project(add(p, scale(sub(m, p), 0.5)), 1, 0.4 * h)
        });
    }
}

impl Prim {
    /// Centre of an ellipsoid (origin for a sweep).
    pub fn center(&self) -> Vec3 {
        match &self.shape {
            Shape::Blob { c, .. } => *c,
            Shape::Sweep { .. } => [0.0; 3],
        }
    }
}

impl Prim {
    /// Where `p` lies in a sweep: across it and through it (-1..1 inside),
    /// and the share of the way along it.
    pub fn within(&self, p: Vec3) -> Vec3 {
        let p = if self.mirrored { mirror(p) } else { p };
        let Shape::Sweep { segs, cup, .. } = &self.shape else { return [0.0; 3] };
        let (mut best, mut out) = (f32::MAX, [0.0; 3]);
        for (i, s) in segs.iter().enumerate() {
            let (s, q) = (&s.0, sub(p, s.0.a));
            let f = (dot(q, s.t) / s.len).clamp(0.0, 1.0);
            // The nearest place on the middle line: moves evenly along it.
            let e = sub(q, scale(s.t, f * s.len));
            let d = dot(e, e);
            if d < best {
                best = d;
                let (ru, rv) = (s.ra[0] + (s.rb[0] - s.ra[0]) * f, s.ra[1] + (s.rb[1] - s.ra[1]) * f);
                let (u, v) = bent(dot(q, s.side), dot(q, s.n), ru, *cup);
                out = [u / ru, v / rv, (i as f32 + f) / segs.len() as f32];
            }
        }
        out
    }

    /// Share of the way from the root of a sweep straight to its tip.
    pub fn chord(&self, p: Vec3) -> f32 {
        let p = if self.mirrored { mirror(p) } else { p };
        let Shape::Sweep { segs, .. } = &self.shape else { return 0.0 };
        let (Some(a), Some(b)) = (segs.first(), segs.last()) else { return 0.0 };
        let d = sub(add(b.0.a, scale(b.0.t, b.0.len)), a.0.a);
        (dot(sub(p, a.0.a), d) / dot(d, d)).clamp(0.0, 1.0)
    }

    /// Half sizes of an ellipsoid.
    pub fn radii(&self) -> Vec3 {
        match &self.shape {
            Shape::Blob { r, .. } => *r,
            Shape::Sweep { .. } => [0.0; 3],
        }
    }
}
