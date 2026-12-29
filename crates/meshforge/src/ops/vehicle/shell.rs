//! The vehicle builder's surface: shared vertices, faces with a material, a
//! part tag, a colour and a rule for their UVs, recessed regions, and area
//! weighted corner normals (no `acos`: the same bits on every platform).

use super::layout::Rect;
use std::collections::BTreeMap;

pub(super) type P3 = [f32; 3];
pub(super) type P2 = [f32; 2];

pub(super) fn sub(a: P3, b: P3) -> P3 {
    [a[0] - b[0], a[1] - b[1], a[2] - b[2]]
}
pub(super) fn add(a: P3, b: P3, k: f32) -> P3 {
    [a[0] + b[0] * k, a[1] + b[1] * k, a[2] + b[2] * k]
}
pub(super) fn dot(a: P3, b: P3) -> f32 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}
pub(super) fn cross(a: P3, b: P3) -> P3 {
    [
        a[1] * b[2] - a[2] * b[1],
        a[2] * b[0] - a[0] * b[2],
        a[0] * b[1] - a[1] * b[0],
    ]
}
pub(super) fn norm(d: P3) -> P3 {
    let l = dot(d, d).sqrt().max(1e-20);
    [d[0] / l, d[1] / l, d[2] / l]
}
pub(super) fn lerp(a: f32, b: f32, t: f32) -> f32 {
    a + (b - a) * t
}
pub(super) fn mix(a: P3, b: P3, t: f32) -> P3 {
    [0, 1, 2].map(|k| lerp(a[k], b[k], t))
}
/// 0 below `a`, 1 above `b`, smooth between.
pub(super) fn smooth(a: f32, b: f32, x: f32) -> f32 {
    let t = ((x - a) / (b - a)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}
pub(super) fn sincos(t: f32) -> (f32, f32) {
    (libm::sinf(t), libm::cosf(t))
}

/// Which material a vehicle's face has.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Mat {
    /// The coloured bodywork.
    Paint,
    /// Windows and mirrors: dark, opaque, glossy.
    Glass,
    /// Plastic, rubber and metal, coloured by the vertices.
    Trim,
    /// Front and rear lamps, faintly lit.
    Lights,
}

impl Mat {
    /// Every material, in the order they are made.
    pub const ALL: [Mat; 4] = [Mat::Paint, Mat::Glass, Mat::Trim, Mat::Lights];

    /// Its name.
    pub fn name(self) -> &'static str {
        match self {
            Mat::Paint => "paint",
            Mat::Glass => "glass",
            Mat::Trim => "trim",
            Mat::Lights => "lights",
        }
    }
}

/// Where a face's UVs come from.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum Uv {
    /// The body from the side, `(z, y)`.
    Side,
    /// The body from above, `(x, z)`.
    Top,
    /// The nose, `(x, y)`.
    Front,
    /// The tail, `(x, y)`.
    Rear,
    /// Laid flat inside one patch of the atlas, `scale` pixels per metre.
    Flat(Rect, f32),
    /// Given with the face (atlas pixels).
    Given,
}

/// How the faces added next look.
#[derive(Clone, Copy, Debug)]
pub(super) struct Look {
    pub mat: Mat,
    pub tag: &'static str,
    pub color: P3,
    pub uv: Uv,
}

#[derive(Clone, Debug)]
pub(super) struct Face {
    pub v: Vec<u32>,
    pub look: Look,
    /// Atlas pixels per corner (with [`Uv::Given`]).
    pub px: Vec<P2>,
    /// Two faces of different groups meet in a sharp edge, two of the same
    /// group in a soft one, whatever their angle. 0: the angle decides.
    pub group: u8,
}

/// One object's surface.
#[derive(Clone, Debug, Default)]
pub(super) struct Shell {
    pub pos: Vec<P3>,
    pub faces: Vec<Face>,
}

impl Shell {
    pub fn vert(&mut self, p: P3) -> u32 {
        self.pos.push(p);
        self.pos.len() as u32 - 1
    }

    pub fn verts(&mut self, p: &[P3]) -> Vec<u32> {
        p.iter().map(|&p| self.vert(p)).collect()
    }

    /// A face; repeated corners are dropped, and nothing is added when
    /// fewer than three remain.
    pub fn face(&mut self, v: &[u32], look: Look) {
        let mut u: Vec<u32> = Vec::with_capacity(v.len());
        for &i in v {
            if u.last() != Some(&i) {
                u.push(i);
            }
        }
        while u.len() > 1 && u.first() == u.last() {
            u.pop();
        }
        if u.len() >= 3 {
            self.faces.push(Face {
                v: u,
                look,
                px: Vec::new(),
                group: 0,
            });
        }
    }

    pub fn face_px(&mut self, v: &[u32], px: &[P2], look: Look) {
        self.faces.push(Face {
            v: v.to_vec(),
            look: Look {
                uv: Uv::Given,
                ..look
            },
            px: px.to_vec(),
            group: 0,
        });
    }

    /// Area normal of a face (Newell, twice its area long).
    pub fn area(&self, f: &Face) -> P3 {
        let mut n = [0.0f32; 3];
        let o = self.pos[f.v[0] as usize];
        for i in 1..f.v.len() - 1 {
            let c = cross(
                sub(self.pos[f.v[i] as usize], o),
                sub(self.pos[f.v[i + 1] as usize], o),
            );
            n = add(n, c, 1.0);
        }
        n
    }

    pub fn flip_since(&mut self, f0: usize) {
        for f in &mut self.faces[f0..] {
            f.v.reverse();
            f.px.reverse();
        }
    }

    /// Turns the faces since `f0` (one closed shell) outward.
    pub fn outward(&mut self, f0: usize) {
        let o = self.pos[self.faces[f0].v[0] as usize];
        let mut vol = 0.0f64;
        for f in &self.faces[f0..] {
            for i in 1..f.v.len() - 1 {
                let p = [f.v[0], f.v[i], f.v[i + 1]].map(|v| sub(self.pos[v as usize], o));
                vol += f64::from(dot(p[0], cross(p[1], p[2])));
            }
        }
        if vol < 0.0 {
            self.flip_since(f0);
        }
    }

    /// Adds the mirror image (x -> -x) of everything since the marks;
    /// vertices at x = 0 are shared.
    pub fn mirror_since(&mut self, v0: usize, f0: usize) {
        let mut to: Vec<u32> = Vec::with_capacity(self.pos.len() - v0);
        for i in v0..self.pos.len() {
            let p = self.pos[i];
            to.push(if p[0] == 0.0 {
                i as u32
            } else {
                self.vert([-p[0], p[1], p[2]])
            });
        }
        for i in f0..self.faces.len() {
            let mut f = self.faces[i].clone();
            for v in &mut f.v {
                *v = to[*v as usize - v0];
            }
            f.v.reverse();
            f.px.reverse();
            self.faces.push(f);
        }
    }

    /// Sinks a region of faces by `depth` along the surface normal and
    /// joins it to the rest by a rim. `inner` is the sunk faces' new look;
    /// `narrow` moves its outline inwards as well. A negative depth raises.
    pub fn recess(&mut self, region: &[usize], depth: f32, narrow: f32, inner: Look, rim: Look) {
        // Smooth normal of every vertex of the region, from the region.
        let mut n: BTreeMap<u32, P3> = BTreeMap::new();
        // Directed border edges.
        let mut edges: BTreeMap<(u32, u32), ()> = BTreeMap::new();
        for &f in region {
            let f = &self.faces[f];
            let a = self.area(f);
            for (k, &v) in f.v.iter().enumerate() {
                let e = n.entry(v).or_insert([0.0; 3]);
                *e = add(*e, a, 1.0);
                let w = f.v[(k + 1) % f.v.len()];
                if edges.remove(&(w, v)).is_none() {
                    edges.insert((v, w), ());
                }
            }
        }
        // The middle plane's image closes the region there: no border.
        let mid = |v: u32| self.pos[v as usize][0] == 0.0;
        edges.retain(|e, _| !(mid(e.0) && mid(e.1)));
        for (v, n) in &mut n {
            if mid(*v) {
                n[0] = 0.0;
            }
        }
        // Inward direction along the surface at border vertices.
        let mut side: BTreeMap<u32, P3> = BTreeMap::new();
        for &(a, b) in edges.keys() {
            let d = norm(sub(self.pos[b as usize], self.pos[a as usize]));
            for v in [a, b] {
                let e = side.entry(v).or_insert([0.0; 3]);
                *e = add(*e, norm(cross(n[&v], d)), 1.0);
                if self.pos[v as usize][0] == 0.0 {
                    e[0] = 0.0;
                }
            }
        }
        let mut to: BTreeMap<u32, u32> = BTreeMap::new();
        let keys: Vec<u32> = n.keys().copied().collect();
        for v in keys {
            let mut p = add(self.pos[v as usize], norm(n[&v]), -depth);
            if let Some(s) = side.get(&v) {
                // On the middle plane the mirror image's edge counts too.
                let s = &if self.pos[v as usize][0] == 0.0 {
                    [0.0, 2.0 * s[1], 2.0 * s[2]]
                } else {
                    *s
                };
                // Mitred: the outline moves by `narrow` on every side.
                let l = dot(*s, *s).max(0.5);
                p = add(p, *s, 2.0 * narrow / l);
            }
            to.insert(v, self.vert(p));
        }
        for &f in region {
            let f = &mut self.faces[f];
            for v in &mut f.v {
                *v = to[v];
            }
            f.look = inner;
        }
        for &(a, b) in edges.keys() {
            self.face(&[a, b, to[&b], to[&a]], rim);
        }
    }

    /// Corner normals: at each corner the area-weighted mean of the faces
    /// around its vertex that lie within about 50 degrees of its own.
    pub fn normals(&self) -> Vec<Vec<P3>> {
        let area: Vec<P3> = self.faces.iter().map(|f| self.area(f)).collect();
        let unit: Vec<P3> = area.iter().map(|&a| norm(a)).collect();
        let mut at: Vec<Vec<u32>> = vec![Vec::new(); self.pos.len()];
        for (i, f) in self.faces.iter().enumerate() {
            for &v in &f.v {
                at[v as usize].push(i as u32);
            }
        }
        self.faces
            .iter()
            .enumerate()
            .map(|(i, f)| {
                f.v.iter()
                    .map(|&v| {
                        let mut n = [0.0f32; 3];
                        for &j in &at[v as usize] {
                            let g = self.faces[j as usize].group;
                            let least = match (f.group, g) {
                                (0, _) | (_, 0) => 0.64,
                                (a, b) if a == b => 0.2,
                                _ => continue,
                            };
                            if dot(unit[i], unit[j as usize]) > least {
                                n = add(n, area[j as usize], 1.0);
                            }
                        }
                        norm(n)
                    })
                    .collect()
            })
            .collect()
    }

    // ---- Solids ----

    /// A closed skin over rings of equal length, capped at both ends.
    pub fn loft(&mut self, rings: &[Vec<P3>], look: Look) {
        let f0 = self.faces.len();
        let ids: Vec<Vec<u32>> = rings.iter().map(|r| self.verts(r)).collect();
        let n = rings[0].len();
        for w in ids.windows(2) {
            for i in 0..n {
                let j = (i + 1) % n;
                self.face(&[w[0][i], w[0][j], w[1][j], w[1][i]], look);
            }
        }
        let last = &ids[ids.len() - 1];
        self.face(&ids[0].iter().rev().copied().collect::<Vec<_>>(), look);
        self.face(last, look);
        self.outward(f0);
    }

    /// A box with chamfered edges (0: sharp): centre, unit axes, half
    /// sizes, chamfer.
    pub fn block(&mut self, c: P3, ax: [P3; 3], h: P3, bevel: f32, look: Look) {
        let b = bevel.min(0.45 * h[0].min(h[1]).min(h[2]));
        let at = |q: P3| add(add(add(c, ax[0], q[0]), ax[1], q[1]), ax[2], q[2]);
        if b <= 0.0 {
            let ring = |z: f32| -> Vec<P3> {
                [[1.0f32, 1.0f32], [-1.0, 1.0], [-1.0, -1.0], [1.0, -1.0]]
                    .iter()
                    .map(|q| at([q[0] * h[0], q[1] * h[1], z]))
                    .collect()
            };
            self.loft(&[ring(-h[2]), ring(h[2])], look);
            return;
        }
        // Rings along axis 2; eight points each.
        let ring = |x: f32, y: f32, z: f32, k: f32| -> Vec<P3> {
            [
                [x, y - k],
                [x - k, y],
                [k - x, y],
                [-x, y - k],
                [-x, k - y],
                [k - x, -y],
                [x - k, -y],
                [x, k - y],
            ]
            .iter()
            .map(|q| at([q[0], q[1], z]))
            .collect()
        };
        let (x, y, z) = (h[0], h[1], h[2]);
        self.loft(
            &[
                ring(x - b, y - b, -z, b * 0.6),
                ring(x, y, b - z, b),
                ring(x, y, z - b, b),
                ring(x - b, y - b, z, b * 0.6),
            ],
            look,
        );
    }

    /// An axis-aligned [`Shell::block`].
    pub fn cube(&mut self, c: P3, h: P3, bevel: f32, look: Look) {
        self.block(
            c,
            [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]],
            h,
            bevel,
            look,
        );
    }

    /// A round rod along a path, `n` sides.
    pub fn rod(&mut self, path: &[P3], r: f32, n: usize, up: P3, look: Look) {
        let k = path.len();
        let rings: Vec<Vec<P3>> = (0..k)
            .map(|i| {
                let d = norm(sub(path[(i + 1).min(k - 1)], path[i.saturating_sub(1)]));
                let a = norm(cross(up, d));
                let b = cross(d, a);
                (0..n)
                    .map(|j| {
                        let (s, c) = sincos(std::f32::consts::TAU * (j as f32 + 0.5) / n as f32);
                        add(add(path[i], a, c * r), b, s * r)
                    })
                    .collect()
            })
            .collect();
        self.loft(&rings, look);
    }

    /// Moves the vertices since `v0`.
    pub fn map_since(&mut self, v0: usize, f: impl Fn(P3) -> P3) {
        for p in &mut self.pos[v0..] {
            *p = f(*p);
        }
    }
}

/// A smooth curve through `(x, y)` points in rising `x` (monotone cubic,
/// Fritsch and Carlson 1980: no overshoot), flat outside them.
#[derive(Clone, Debug)]
pub(super) struct Curve(Vec<P2>, Vec<f32>);

impl Curve {
    pub fn new(p: &[P2]) -> Curve {
        let n = p.len();
        let s: Vec<f32> = p
            .windows(2)
            .map(|w| (w[1][1] - w[0][1]) / (w[1][0] - w[0][0]))
            .collect();
        let m = (0..n)
            .map(|i| {
                if i == 0 || i == n - 1 {
                    return 0.0;
                }
                let (a, b) = (s[i - 1], s[i]);
                if a * b <= 0.0 {
                    0.0
                } else {
                    // Harmonic mean, weighted by the spans.
                    let (h0, h1) = (p[i][0] - p[i - 1][0], p[i + 1][0] - p[i][0]);
                    let (w0, w1) = (2.0 * h1 + h0, h1 + 2.0 * h0);
                    (w0 + w1) / (w0 / a + w1 / b)
                }
            })
            .collect();
        Curve(p.to_vec(), m)
    }

    pub fn at(&self, x: f32) -> f32 {
        let (p, m) = (&self.0, &self.1);
        let n = p.len();
        if x <= p[0][0] {
            return p[0][1];
        }
        if x >= p[n - 1][0] {
            return p[n - 1][1];
        }
        let i = p.iter().rposition(|q| q[0] <= x).unwrap_or(0).min(n - 2);
        let h = p[i + 1][0] - p[i][0];
        let t = (x - p[i][0]) / h;
        let (t2, t3) = (t * t, t * t * t);
        p[i][1] * (2.0 * t3 - 3.0 * t2 + 1.0)
            + m[i] * h * (t3 - 2.0 * t2 + t)
            + p[i + 1][1] * (3.0 * t2 - 2.0 * t3)
            + m[i + 1] * h * (t3 - t2)
    }
}

/// Straight-line interpolation through `(x, y)` points in rising `x`.
pub(super) fn poly(p: &[P2], x: f32) -> f32 {
    if x <= p[0][0] {
        return p[0][1];
    }
    for w in p.windows(2) {
        if x <= w[1][0] {
            return lerp(w[0][1], w[1][1], (x - w[0][0]) / (w[1][0] - w[0][0]));
        }
    }
    p[p.len() - 1][1]
}
