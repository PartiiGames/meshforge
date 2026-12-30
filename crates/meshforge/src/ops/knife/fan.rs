//! A face as its triangles, and points on them in whole numbers.
//!
//! In a triangle A, B, C a point is `x` steps along AB and `y` along AC, of
//! [`N`] each: `A + x/N AB + y/N AC`. The corners, and points a whole number
//! of steps along a side, have whole coordinates, so a straight line between
//! two of them stays in the triangle whatever its shape in space.

use crate::handles::{FaceId, HalfEdgeId};
use crate::mesh::{Mesh, NONE};

pub(super) type V = [f64; 3];

pub(super) fn vsub(a: V, b: V) -> V {
    [a[0] - b[0], a[1] - b[1], a[2] - b[2]]
}
pub(super) fn vdot(a: V, b: V) -> f64 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}
pub(super) fn vcross(a: V, b: V) -> V {
    [
        a[1] * b[2] - a[2] * b[1],
        a[2] * b[0] - a[0] * b[2],
        a[0] * b[1] - a[1] * b[0],
    ]
}
pub(super) fn vlen(a: V) -> f64 {
    vdot(a, a).sqrt()
}
pub(super) fn unit(a: V) -> V {
    let l = vlen(a);
    if l > 1e-300 {
        a.map(|x| x / l)
    } else {
        [0.0; 3]
    }
}
/// `a + t (b - a)`.
pub(super) fn vlerp(a: V, b: V, t: f64) -> V {
    std::array::from_fn(|k| a[k] + (b[k] - a[k]) * t)
}
/// Where on the segment `a-b` is nearest to `q` (0 to 1), and how far.
pub(super) fn vnear(a: V, b: V, q: V) -> (f64, f64) {
    let d = vsub(b, a);
    let t = (vdot(vsub(q, a), d) / vdot(d, d).max(1e-300)).clamp(0.0, 1.0);
    (t, vlen(vsub(vlerp(a, b, t), q)))
}

pub(super) fn pos64(mesh: &Mesh, v: u32) -> V {
    mesh.pos[v as usize].map(|x| x as f64)
}

/// Steps along a side of a triangle.
pub(super) const N: i64 = 1 << 26;

/// Where an end of a line lies in one triangle of a face.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum At {
    /// A corner of the face.
    Corner(u32),
    /// `t` of [`N`] steps along a wire.
    Wire { w: u32, t: i64 },
    /// Inside; the same `key` in one triangle is one point.
    In { key: u32, x: i64, y: i64 },
}

/// A straight piece of the line in one triangle.
#[derive(Clone, Copy, Debug)]
pub(super) struct Bit {
    pub(super) tri: u32,
    pub(super) a: At,
    pub(super) b: At,
    pub(super) run: Run,
}

/// How the line runs along an edge of the net. A closed line meets every
/// node an even number of times, counting its edges as often as it takes
/// them; what it takes twice, there and back, may go without a loss.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct Run {
    /// Whether it does at all.
    pub(super) ran: bool,
    /// Whether an odd number of times.
    pub(super) odd: bool,
    /// Whether this joins two names of one end (see `project::within`): then
    /// it may count once more where that is needed to close the line.
    pub(super) link: bool,
}

impl Run {
    pub(super) const ODD: Run = Run {
        ran: true,
        odd: true,
        link: false,
    };
    /// (Also right beside it.)
    pub(super) const EVEN: Run = Run {
        odd: false,
        ..Run::ODD
    };
    pub(super) const LINK: Run = Run {
        ran: false,
        odd: false,
        link: true,
    };

    /// Both together.
    pub(super) fn and(self, o: Run) -> Run {
        Run {
            ran: self.ran | o.ran,
            odd: self.odd ^ o.odd,
            link: self.link | o.link,
        }
    }
}

/// A face's corners and triangles. A side of a triangle is a *wire*: an edge
/// of the face, or a diagonal two triangles share. A point on a wire is
/// counted from the wire's own first end, so all who share it mean the same.
pub(super) struct Fan {
    pub(super) f: u32,
    /// Half-edges of the corners, and their vertices.
    pub(super) hs: Vec<u32>,
    pub(super) vs: Vec<u32>,
    /// Corners, the way the face runs round.
    pub(super) tris: Vec<[u32; 3]>,
    /// The wire from each corner of a triangle to the next.
    pub(super) sides: Vec<[u32; 3]>,
    /// The corners at the ends of each wire: first the edges, from corner i
    /// to i + 1 or, where the face runs against the mesh edge, back.
    pub(super) wires: Vec<[u32; 2]>,
    /// The triangles at each wire.
    pub(super) at: Vec<[u32; 2]>,
}

impl Fan {
    pub(super) fn new(mesh: &Mesh, f: u32) -> Fan {
        let hs: Vec<u32> = mesh.face_halfedges(FaceId(f)).map(|h| h.0).collect();
        let n = hs.len();
        let vs = hs.iter().map(|&h| mesh.he[h as usize].from).collect();
        let mut raw: Vec<[HalfEdgeId; 3]> = Vec::with_capacity(n - 2);
        mesh.triangulate_face_into(FaceId(f), &mut raw, &mut Vec::new());
        let mut order: Vec<(u32, u32)> = Vec::new();
        if n > 8 {
            order.extend(hs.iter().zip(0..).map(|(&h, i)| (h, i)));
            order.sort_unstable();
        }
        let corner = |h: HalfEdgeId| match order.binary_search_by_key(&h.0, |x| x.0) {
            Ok(k) => order[k].1,
            Err(_) => hs.iter().position(|&x| x == h.0).expect("a corner") as u32,
        };
        let tris: Vec<[u32; 3]> = raw.iter().map(|t| t.map(corner)).collect();
        let mut wires: Vec<[u32; 2]> = (0..n as u32)
            .map(|i| (i, (i + 1) % n as u32))
            .map(|(i, j)| match hs[i as usize] & 1 {
                0 => [i, j],
                _ => [j, i],
            })
            .collect();
        let mut at = vec![[NONE; 2]; n];
        let mut sides = vec![[NONE; 3]; tris.len()];
        let mut inner: Vec<([u32; 2], u32, usize)> = Vec::new();
        for (k, t) in tris.iter().enumerate() {
            for s in 0..3 {
                let (p, q) = (t[s], t[(s + 1) % 3]);
                if q == (p + 1) % n as u32 {
                    sides[k][s] = p;
                    at[p as usize][0] = k as u32;
                } else {
                    inner.push(([p.min(q), p.max(q)], k as u32, s));
                }
            }
        }
        inner.sort_unstable();
        for two in inner.chunk_by(|a, b| a.0 == b.0) {
            debug_assert!(two.len() == 2, "a diagonal between two triangles");
            let w = wires.len() as u32;
            wires.push(two[0].0);
            at.push([two[0].1, two[two.len() - 1].1]);
            for x in two {
                sides[x.1 as usize][x.2] = w;
            }
        }
        Fan {
            f,
            hs,
            vs,
            tris,
            sides,
            wires,
            at,
        }
    }

    /// Whether the wire is an edge of the face.
    pub(super) fn is_edge(&self, w: u32) -> bool {
        (w as usize) < self.hs.len()
    }

    pub(super) fn corner(&self, mesh: &Mesh, c: u32) -> V {
        pos64(mesh, self.vs[c as usize])
    }

    /// The point `t` steps along wire `w`: a corner at its ends.
    pub(super) fn on(&self, w: u32, t: i64) -> At {
        match t {
            t if t <= 0 => At::Corner(self.wires[w as usize][0]),
            t if t >= N => At::Corner(self.wires[w as usize][1]),
            t => At::Wire { w, t },
        }
    }

    /// Coordinates in triangle `k` of the point `t` steps along its side `s`.
    pub(super) fn on_side(&self, k: usize, s: usize, t: i64) -> [i64; 2] {
        let first = self.wires[self.sides[k][s] as usize][0] == self.tris[k][s];
        let u = if first { t } else { N - t };
        [[u, 0], [N - u, u], [0, N - u]][s]
    }

    /// Coordinates of a point in triangle `k`.
    pub(super) fn coords(&self, k: usize, x: At) -> [i64; 2] {
        let side = |w: u32| self.sides[k].iter().position(|&s| s == w);
        match x {
            At::Corner(c) => {
                let i = self.tris[k].iter().position(|&x| x == c);
                [[0, 0], [N, 0], [0, N]][i.expect("a corner of the triangle")]
            }
            At::Wire { w, t } => self.on_side(k, side(w).expect("its side"), t),
            At::In { x, y, .. } => [x, y],
        }
    }

    /// Whether two points of triangle `k` lie on one side of it.
    pub(super) fn same_side(&self, k: usize, a: At, b: At) -> bool {
        let on = |w: u32, x: At| match x {
            At::Corner(c) => self.wires[w as usize].contains(&c),
            At::Wire { w: v, .. } => v == w,
            At::In { .. } => false,
        };
        self.sides[k].iter().any(|&w| on(w, a) && on(w, b))
    }

    /// How much of each corner of a triangle is in a point.
    pub(super) fn shares(p: [f64; 2]) -> [f64; 3] {
        let [x, y] = p.map(|x| x / N as f64);
        [1.0 - x - y, x, y]
    }

    /// The corners of the triangle nearest to `p`, and how much of each is in
    /// the point there.
    pub(super) fn shares_at(&self, mesh: &Mesh, p: V) -> ([u32; 3], [f64; 3]) {
        let mut best = (f64::INFINITY, ([0; 3], [1.0, 0.0, 0.0]));
        for t in &self.tris {
            let c = t.map(|c| self.corner(mesh, c));
            let (a, b, q) = (vsub(c[1], c[0]), vsub(c[2], c[0]), vsub(p, c[0]));
            let n = vcross(a, b);
            let nn = vdot(n, n).max(1e-300);
            let [y, z] = [vcross(q, b), vcross(a, q)].map(|x| vdot(x, n) / nn);
            let w = [1.0 - y - z, y, z].map(|x| x.max(0.0));
            let all: f64 = w.iter().sum();
            let w = w.map(|x| x / all);
            let at = std::array::from_fn(|k| (0..3).map(|i| w[i] * c[i][k]).sum());
            let d = vlen(vsub(p, at));
            if d < best.0 {
                best = (d, (*t, w));
            }
        }
        best.1
    }

    /// Where a point of triangle `k` is.
    pub(super) fn place(&self, mesh: &Mesh, k: usize, p: [f64; 2]) -> V {
        let w = Self::shares(p);
        let c = self.tris[k].map(|c| self.corner(mesh, c));
        std::array::from_fn(|i| w[0] * c[0][i] + w[1] * c[1][i] + w[2] * c[2][i])
    }

    pub(super) fn point(&self, mesh: &Mesh, k: usize, x: At) -> V {
        self.place(mesh, k, self.coords(k, x).map(|x| x as f64))
    }

    /// Whether triangle `k` is no wider than `thr`: which way it faces means
    /// nothing then.
    pub(super) fn narrow(&self, mesh: &Mesh, k: usize, thr: f64) -> bool {
        let c = self.tris[k].map(|c| self.corner(mesh, c));
        let long = (0..3).fold(0.0f64, |m, k| m.max(vlen(vsub(c[(k + 1) % 3], c[k]))));
        vlen(vcross(vsub(c[1], c[0]), vsub(c[2], c[0]))) <= thr * long
    }

    /// The point nearest to `p` on the sides of triangle `k` that `x` is not
    /// on, but `x`.
    pub(super) fn beside(&self, mesh: &Mesh, k: usize, x: At, p: V) -> Option<At> {
        let on = |w: u32| matches!(x, At::Wire { w: v, .. } if v == w);
        let to = (self.sides[k].iter().filter(|&&w| !on(w))).map(|&w| {
            let [a, b] = self.wires[w as usize].map(|c| self.corner(mesh, c));
            let (r, d) = vnear(a, b, p);
            (d, self.on(w, (r * N as f64).round() as i64))
        });
        let to = to.filter(|y| y.1 != x);
        to.min_by(|a, b| a.0.total_cmp(&b.0)).map(|y| y.1)
    }

    /// From `x` straight on along `dir` through triangle `k` to where it is
    /// left. `None` if that way does not lead into it.
    pub(super) fn onward(&self, mesh: &Mesh, k: usize, x: At, dir: V, thr: f64) -> Option<At> {
        let t = self.tris[k];
        let from = self.point(mesh, k, x);
        let c = t.map(|c| vsub(self.corner(mesh, c), from));
        let normal = unit(vcross(vsub(c[1], c[0]), vsub(c[2], c[0])));
        let e = unit(vsub(dir, normal.map(|x| x * vdot(dir, normal))));
        let across = vcross(normal, e);
        let on = |w: u32| matches!(x, At::Wire { w: v, .. } if v == w);
        if vlen(across) <= 0.5 {
            // No area: over to the nearest point of another side.
            return self.beside(mesh, k, x, from);
        }
        let s = c.map(|c| vdot(c, across));
        let s = s.map(|s| if s.abs() <= thr { 0.0 } else { s });
        let u = c.map(|c| vdot(c, e));
        let mut best: Option<(f64, At)> = None;
        for i in 0..3 {
            let (j, w) = ((i + 1) % 3, self.sides[k][i]);
            let (far, to) = if s[i] == 0.0 {
                (u[i], At::Corner(t[i]))
            } else if s[i] * s[j] < 0.0 && !on(w) {
                // (Counted from the wire's first end.)
                let (a, b) = if self.wires[w as usize][0] == t[i] {
                    (i, j)
                } else {
                    (j, i)
                };
                let r = s[a] / (s[a] - s[b]);
                let at = ((r * N as f64).round() as i64).clamp(1, N - 1);
                (u[a] + r * (u[b] - u[a]), At::Wire { w, t: at })
            } else {
                continue;
            };
            if to != x && far > 0.0 && best.is_none_or(|b| far > b.0) {
                best = Some((far, to));
            }
        }
        best.map(|b| b.1)
    }
}
