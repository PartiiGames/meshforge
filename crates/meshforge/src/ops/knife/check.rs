//! A knife cut read from bytes, and everything that must hold after it: one
//! check for the fuzz target (`fuzz/fuzz_targets/knife.rs` includes this
//! file) and for the tests here, which run random bytes and every input the
//! fuzzer ever stopped at.
//!
//! After every cut: the mesh is valid and its numbers are finite; a closed
//! mesh stays closed and keeps its volume, but for how far cut faces are
//! bent; the parts of each face add up to it, area as a vector; every new
//! corner lies on a triangle of its old face and has the UV that place has
//! in it; no part of a flat face is turned over or lies over another; there
//! are as many faces as predicted; a closed line right through a closed mesh
//! is cut whole. A refused cut leaves the mesh as it was, bit for bit. Not
//! looked at: which way up the parts of bent faces are, which has no meaning
//! for them (the library asserts it triangle by triangle).

use super::meshforge;
use meshforge::attr::{AttrData, AttrDomain, UV0};
use meshforge::math::Point3;
use meshforge::ops::{
    dissolve_faces, knife_project, knife_project_mesh, knife_surface, predict_knife_faces,
    predict_knife_surface_faces, KnifeEnds, KnifeOptions, KnifeProjectOptions,
};
use meshforge::{FaceId, HalfEdgeId, Mesh};

type P2 = [f64; 2];
type P3 = [f64; 3];

/// Numbers from bytes, zeros once there are none left. (As in the fuzz
/// targets' `common`, and kept apart from it: past inputs mean the same cuts
/// for good.)
struct Bytes<'a>(std::slice::Iter<'a, u8>);

impl Bytes<'_> {
    fn u8(&mut self) -> u8 {
        self.0.next().copied().unwrap_or(0)
    }
    fn bool(&mut self) -> bool {
        self.u8() & 1 == 1
    }
    fn below(&mut self, m: usize) -> usize {
        u16::from_le_bytes([self.u8(), self.u8()]) as usize % m.max(1)
    }
    /// One of 17 steps from `lo` to `hi`: equal numbers are common.
    fn step(&mut self, lo: f32, hi: f32) -> f32 {
        lo + (hi - lo) * (self.u8() % 17) as f32 / 16.0
    }
    fn closed(&mut self) -> Mesh {
        let seg = 3 + self.below(14) as u32;
        let rings = 2 + self.below(8) as u32;
        match self.u8() % 6 {
            0 => Mesh::cube(self.step(0.25, 2.0)),
            1 => Mesh::uv_sphere(self.step(0.25, 1.5), seg, rings),
            2 => Mesh::cylinder(self.step(0.1, 1.0), self.step(0.25, 2.0), seg, true),
            3 => Mesh::cone(self.step(0.1, 1.0), self.step(0.25, 2.0), seg, true),
            4 => Mesh::torus(self.step(0.5, 1.0), self.step(0.05, 0.4), seg, rings + 1),
            _ => Mesh::capsule(self.step(0.1, 0.6), self.step(0.0, 1.5), seg, rings),
        }
    }
    fn shape(&mut self) -> Mesh {
        match self.u8() % 4 {
            0 => Mesh::grid(
                1 + self.below(8) as u32,
                1 + self.below(8) as u32,
                self.step(0.1, 2.0),
                self.step(0.1, 2.0),
            ),
            1 => Mesh::cylinder(
                self.step(0.1, 1.0),
                self.step(0.25, 2.0),
                3 + self.below(14) as u32,
                false,
            ),
            _ => self.closed(),
        }
    }
    /// Turned, scaled by axis and moved.
    fn placed(&mut self, m: &mut Mesh) {
        let turn: [(f32, f32); 3] =
            std::array::from_fn(|_| ((self.u8() % 24) as f32 * 15f32.to_radians()).sin_cos());
        let s: [f32; 3] = std::array::from_fn(|_| self.step(0.25, 2.0));
        let t: [f32; 3] = std::array::from_fn(|_| self.step(-1.0, 1.0));
        let [x, y, z] = turn;
        for p in m.positions_mut() {
            let mut q = [p[0] * s[0], p[1] * s[1], p[2] * s[2]];
            q = [q[0], x.1 * q[1] - x.0 * q[2], x.0 * q[1] + x.1 * q[2]];
            q = [y.1 * q[0] + y.0 * q[2], q[1], -y.0 * q[0] + y.1 * q[2]];
            q = [z.1 * q[0] - z.0 * q[1], z.0 * q[0] + z.1 * q[1], q[2]];
            *p = [q[0] + t[0], q[1] + t[1], q[2] + t[2]];
        }
    }
    fn some(&mut self, m: &Mesh) -> Vec<FaceId> {
        let density = self.u8() as u32;
        let mut x = 0x9e37_79b9u32 ^ (self.u8() as u32).wrapping_mul(0x85eb_ca6b);
        m.faces()
            .filter(|_| {
                x ^= x << 13;
                x ^= x >> 17;
                x ^= x << 5;
                (x & 255) < density
            })
            .collect()
    }
}

fn sub(a: P3, b: P3) -> P3 {
    [a[0] - b[0], a[1] - b[1], a[2] - b[2]]
}
fn dot(a: P3, b: P3) -> f64 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}
fn cross(a: P3, b: P3) -> P3 {
    [
        a[1] * b[2] - a[2] * b[1],
        a[2] * b[0] - a[0] * b[2],
        a[0] * b[1] - a[1] * b[0],
    ]
}
fn unit(a: P3) -> P3 {
    let l = dot(a, a).sqrt();
    a.map(|x| x / l)
}
fn face(m: &Mesh, f: FaceId) -> Vec<P3> {
    m.face_vertices(f)
        .map(|v| m.position(v).map(|x| x as f64))
        .collect()
}
/// Twice the area, along the normal.
fn newell(p: &[P3]) -> P3 {
    (0..p.len()).fold([0.0; 3], |n, i| {
        let c = cross(sub(p[i], p[0]), sub(p[(i + 1) % p.len()], p[0]));
        [n[0] + c[0], n[1] + c[1], n[2] + c[2]]
    })
}
fn side(a: P2, b: P2, q: P2) -> f64 {
    let d = [b[0] - a[0], b[1] - a[1]];
    (d[0] * (q[1] - a[1]) - d[1] * (q[0] - a[0])) / d[0].hypot(d[1]).max(1e-300)
}
/// Signed area and length of an outline.
fn measure(p: &[P2]) -> (f64, f64) {
    (0..p.len()).fold((0.0, 0.0), |(a, l), i| {
        let (x, y) = (p[i], p[(i + 1) % p.len()]);
        let c = (x[0] - p[0][0]) * (y[1] - p[0][1]) - (x[1] - p[0][1]) * (y[0] - p[0][0]);
        (a + 0.5 * c, l + (y[0] - x[0]).hypot(y[1] - x[1]))
    })
}
/// How deep edges of an outline cross each other.
fn crossed(p: &[P2]) -> f64 {
    let n = p.len();
    let mut worst = 0.0f64;
    for i in 0..n {
        for j in i + 1..n {
            let (a, b, c, d) = (p[i], p[(i + 1) % n], p[j], p[(j + 1) % n]);
            let (x, y, z, w) = (side(a, b, c), side(a, b, d), side(c, d, a), side(c, d, b));
            if x * y < 0.0 && z * w < 0.0 {
                worst = worst.max([y, z, w].iter().fold(x.abs(), |m, v| m.min(v.abs())));
            }
        }
    }
    worst
}

/// UVs that are a linear function of the position, seen from `c`.
fn plan(p: Point3, c: Point3) -> P2 {
    let d: P3 = std::array::from_fn(|k| p[k] as f64 - c[k] as f64);
    [d[0] + 0.3 * d[2], d[1] - 0.2 * d[2]]
}

/// How far the farthest corner of a face is from its plane.
fn bent(p: &[P3]) -> f64 {
    let n = newell(p);
    if dot(n, n) <= 0.0 {
        return f64::INFINITY;
    }
    let n = unit(n);
    p.iter()
        .fold(0.0, |s, &q| s.max(dot(sub(q, p[0]), n).abs()))
}

fn closed(m: &Mesh) -> bool {
    m.edges().all(|e| !m.is_boundary_edge(e))
}

/// Six times the volume below a face, measured from its point `at`. (Bent
/// ones have no one volume: it hangs on that point.)
fn below(m: &Mesh, f: FaceId, at: P3) -> f64 {
    dot(at, newell(&face(m, f)))
}

/// Many numbers, printed as how many, the middle one, the one 95 of 100 are
/// under, and the largest.
#[derive(Default)]
pub struct Shares(Vec<f32>);

impl std::fmt::Debug for Shares {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let mut x = self.0.clone();
        x.sort_by(f32::total_cmp);
        let at = |k: usize| x.get(x.len() * k / 100).or(x.last()).copied();
        write!(f, "{}: {:?} {:?} {:?}", x.len(), at(50), at(95), at(100))
    }
}

/// What [`run`] saw.
#[derive(Default, Debug)]
pub struct Seen {
    pub cuts: usize,
    pub refused: usize,
    /// Cuts of closed lines right through closed meshes, or over their
    /// surface, with pieces left out: there should be none.
    pub short: usize,
    /// Cuts of meshes 0.1 to 10 in size within about 100 of the origin, and
    /// those of them with pieces left out: with a threshold given (up to a
    /// hundredth of the size), and with the default one.
    pub near: [usize; 2],
    pub near_short: [usize; 2],
    /// What is left out in these.
    pub lost: Vec<String>,
    /// Split faces whose parts were laid flat and looked at one by one, how
    /// many of them are bent, and those folded over, which cannot be.
    pub laid: usize,
    pub laid_bent: usize,
    pub folded: usize,
    /// Of the cuts in `near` those that left parts narrower than the snapping
    /// distance: with a part that has an edge the line does not run along;
    /// where the line crosses itself; at a corner of the face; between the
    /// line and one edge; between pieces of the line; and with any of these.
    pub narrow: [[usize; 6]; 2],
    /// Parts of flat faces of closed lines right through, looked at on both
    /// sides of the line.
    pub sided: usize,
    /// Cuts of closed lines right through closed meshes that left out pieces
    /// the line takes there and back, each hanging on the rest by one end.
    pub doubled: usize,
    /// Of the cuts, those over the surface.
    pub surface: usize,
    /// Cuts that left out loose pieces no longer than the snapping distance.
    pub stubs: usize,
    /// Cut faces that have a triangle the wrong way round before the cut: the
    /// parts of these cannot be right.
    pub reversed: usize,
    /// How far at most the triangles of each bent face's parts are from those
    /// of the face, as a share of the mesh's size, in the cuts in `near`: for
    /// faces of four corners and for others.
    pub moved: [Shares; 2],
    /// Of the cuts in `near` those said to move the surface by over a
    /// hundredth of the mesh's size.
    pub moved_much: usize,
}

impl Seen {
    #[allow(dead_code)] // (The fuzz target takes one input at a time.)
    pub fn add(&mut self, o: &Seen) {
        self.cuts += o.cuts;
        self.refused += o.refused;
        self.short += o.short;
        for k in 0..2 {
            self.near[k] += o.near[k];
            self.near_short[k] += o.near_short[k];
            for (n, o) in self.narrow[k].iter_mut().zip(o.narrow[k]) {
                *n += o;
            }
        }
        self.lost.extend_from_slice(&o.lost);
        self.laid += o.laid;
        self.laid_bent += o.laid_bent;
        self.folded += o.folded;
        self.sided += o.sided;
        self.doubled += o.doubled;
        self.surface += o.surface;
        self.stubs += o.stubs;
        self.reversed += o.reversed;
        self.moved_much += o.moved_much;
        for (n, o) in self.moved.iter_mut().zip(&o.moved) {
            n.0.extend_from_slice(&o.0);
        }
    }
}

/// Makes a shape and cuts it up to three times, all as `data` says.
pub fn run(data: &[u8]) -> Seen {
    let mut seen = Seen::default();
    let mut b = Bytes(data.iter());
    // Every other input is a flat grid.
    let flat = b.bool();
    let mut m = if flat {
        Mesh::grid(1 + b.below(6) as u32, 1 + b.below(6) as u32, 2.0, 2.0)
    } else {
        b.shape()
    };
    if b.bool() {
        let some = b.some(&m);
        dissolve_faces(&mut m, &some);
    }
    if !flat && b.bool() {
        b.placed(&mut m);
    }
    let far = [0.0, 0.0, 100.0, 30_000.0][b.u8() as usize % 4];
    for p in m.positions_mut() {
        p[0] += far;
        p[1] -= 0.5 * far;
    }
    let Some(from) = m.bounding_box().map(|b| b.center()) else {
        return seen;
    };
    let uv = |h| match m.is_halfedge_alive(h) {
        true => plan(m.position(m.from_vertex(h)), from).map(|x| x as f32),
        false => [0.0; 2],
    };
    let uv = (0..m.halfedge_slots() as u32)
        .map(|h| uv(HalfEdgeId::new(h)))
        .collect();
    m.set_attr(AttrDomain::Corner, UV0, AttrData::Vec2(uv))
        .unwrap();
    for step in 0..1 + b.below(3) {
        let Some(bb) = m
            .bounding_box()
            .filter(|_| (1..4000).contains(&m.num_faces()))
        else {
            break;
        };
        let (c, s) = (
            bb.center(),
            bb.size().iter().fold(1e-3f32, |a, &x| a.max(x)),
        );
        let n = 2 + b.below(12);
        let pts: Vec<Point3> = (0..n)
            .map(|_| std::array::from_fn(|k| c[k] + s * b.step(-0.6, 0.6)))
            .collect();
        let back = b.bool();
        let ends = [KnifeEnds::Trim, KnifeEnds::Extend, KnifeEnds::Join][b.u8() as usize % 3];
        let threshold = b.bool().then(|| s * b.step(0.0, 0.01));
        let direction = match flat {
            true => [0.0, 0.0, -1.0],
            false => std::array::from_fn(|_| b.step(-1.0, 1.0)),
        };
        let o = KnifeProjectOptions {
            direction,
            through: b.bool(),
            closed: back,
            ends,
            threshold,
        };
        let over = KnifeOptions {
            closed: back,
            ends,
            threshold,
        };
        let kind = b.u8() % 3;
        let what = format!("cut {step} kind {kind} {o:?} {pts:?}");
        // Which face each part comes from.
        let ids = (0..m.face_slots() as i32).collect();
        m.set_attr(AttrDomain::Face, "part_of", AttrData::I32(ids))
            .unwrap();
        let before = m.clone();
        let (most, r) = match kind {
            0 => (
                predict_knife_surface_faces(&m, &pts, &over),
                knife_surface(&mut m, &pts, &over),
            ),
            1 => (
                predict_knife_faces(&m, Ok(&pts), &o),
                knife_project(&mut m, &pts, &o),
            ),
            _ => {
                let mut cutter = b.closed();
                for p in cutter.positions_mut() {
                    *p = std::array::from_fn(|k| c[k] + s * 0.4 * p[k]);
                }
                (
                    predict_knife_faces(&m, Err(&cutter), &o),
                    knife_project_mesh(&mut m, &cutter, &o),
                )
            }
        };
        let Ok(r) = r else {
            assert_eq!(m, before, "{what}: a refused cut changed the mesh");
            seen.refused += 1;
            continue;
        };
        seen.cuts += 1;
        let (f, most) = (m.num_faces() as u64, most.expect("predicted"));
        assert!(f == most, "{what}: {f} faces, {most} predicted");
        seen.surface += usize::from(kind == 0);
        let whole = closed(&before);
        let mut along = vec![false; m.halfedge_slots() / 2];
        for e in &r.cut_edges {
            along[e.index()] = true;
        }
        let mut thin = [false; 6];
        // At ordinary sizes near the origin.
        let near = far <= 100.0 && (0.1..=10.0).contains(&s);
        let own = usize::from(threshold.is_none());
        let wrong = reversed(&before);
        let far = near.then_some(s as f64);
        let thr = kept(
            &before, &m, from, threshold, &along, &wrong, far, &mut thin, &mut seen, &what,
        );
        if kind == 1 && back && o.through {
            sides(
                &before, &m, &pts, direction, thr, &wrong, &r.inside, &mut seen, &what,
            );
        }
        // A closed line right through a closed mesh, or over its surface, has
        // no ends anywhere.
        let ends = whole
            && if kind == 0 {
                back
            } else {
                o.through && (back || kind == 2)
            };
        seen.doubled += usize::from(ends && r.doubled > 0);
        seen.stubs += usize::from(r.stubs > 0);
        let gone = if ends { r.trimmed + r.stubs } else { 0 };
        if gone > 0 {
            seen.lost.push(format!("{what}: {gone} pieces left out"));
        }
        if near {
            seen.near[own] += 1;
            seen.moved_much += usize::from(r.moved as f64 > 0.01 * s as f64);
            for (n, &thin) in seen.narrow[own].iter_mut().zip(&thin) {
                *n += usize::from(thin);
            }
        }
        if gone > 0 {
            seen.short += 1;
            seen.near_short[own] += usize::from(near);
        }
    }
    seen
}

/// Whether the closed line `pts` goes round the same parts it goes round
/// drawn on paper: every part of a flat face is inside or outside as a whole,
/// and `inside` says which. A piece of the line that parts something cannot be
/// missing then, whatever the cut says of it; one it goes there and back has
/// the same on both sides.
#[allow(clippy::too_many_arguments)]
fn sides(
    before: &Mesh,
    after: &Mesh,
    pts: &[Point3],
    direction: Point3,
    thr: f64,
    wrong: &[bool],
    inside: &[FaceId],
    seen: &mut Seen,
    what: &str,
) {
    let w = unit(direction.map(|x| x as f64));
    let any = if w[0].abs() < 0.6 {
        [1.0, 0.0, 0.0]
    } else {
        [0.0, 1.0, 0.0]
    };
    let u = unit(cross(any, w));
    let v = cross(w, u);
    let o = pts[0].map(|x| x as f64);
    let flat = |p: P3| -> P2 { [dot(sub(p, o), u), dot(sub(p, o), v)] };
    let line: Vec<P2> = pts.iter().map(|p| flat(p.map(|x| x as f64))).collect();
    // How far the border of a part may be from the line drawn, in snapping
    // distances. Each step starts where the last one ended:
    //   1    points of the line this near to each other become one (`weld`:
    //        never by way of a third);
    //   1    an end, or a place where it meets an edge, this near to a corner
    //        or side is there (`within`, `face_bits`);
    //   1.5  points on one edge or diagonal become one, half way between two
    //        of them (0.5), or its end if that is this near (1; `join`);
    //   1    a line is led over the ends of others beside it (`lead`);
    //   1    nodes worth no vertex go where the way stays this near to them
    //        (`straighten`: `play` is no more than that);
    //   0.22 a vertex is rounded to f32: half a step along each axis, and the
    //        snapping distance is no less than four steps.
    //   0.5  the face is bent by a quarter at most: so much its border, and so
    //        much the point looked at, may be off where they are in its plane.
    // 6.22 in all. (Three points in a row on one edge add 0.5 and so on; the
    // two parts seen farthest had 4.5 and 4.3.)
    const FAR: f64 = 6.22;
    let parity = |q: P2| -> Option<bool> {
        let mut odd = false;
        for i in 0..line.len() {
            let (a, b) = (line[i], line[(i + 1) % line.len()]);
            let d = [b[0] - a[0], b[1] - a[1]];
            let e = [q[0] - a[0], q[1] - a[1]];
            let t = (d[0] * e[0] + d[1] * e[1]) / (d[0] * d[0] + d[1] * d[1]).max(1e-300);
            let t = t.clamp(0.0, 1.0);
            if (e[0] - t * d[0]).hypot(e[1] - t * d[1]) <= FAR * thr {
                return None;
            }
            if (a[1] > q[1]) != (b[1] > q[1]) {
                odd ^= a[0] + e[1] / d[1] * d[0] > q[0];
            }
        }
        Some(odd)
    };
    let of = after.attr(AttrDomain::Face, "part_of").unwrap();
    let of = of.as_i32().unwrap();
    let mut is_flat = vec![false; before.face_slots()];
    for f in before.faces() {
        is_flat[f.index()] = bent(&face(before, f)) <= 0.25 * thr && !wrong[f.index()];
    }
    // Parts with a triangle the wrong way round have others that lie outside
    // them, so no point of a triangle is sure to be in the part.
    let mut folded = vec![false; after.face_slots()];
    for t in after.triangulate() {
        let f = after.face(t[0]).unwrap();
        let c = t.map(|h| after.position(after.from_vertex(h)).map(|x| x as f64));
        folded[f.index()] |= dot(newell(&c), newell(&face(after, f))) < 0.0;
    }
    let mut found: Vec<Option<bool>> = vec![None; after.face_slots()];
    for t in after.triangulate() {
        let f = after.face(t[0]).unwrap();
        if !is_flat[of[f.index()] as usize] || folded[f.index()] {
            continue;
        }
        let c = t.map(|h| after.position(after.from_vertex(h)).map(|x| x as f64));
        for s in [
            [1.0, 1.0, 1.0],
            [8.0, 1.0, 1.0],
            [1.0, 8.0, 1.0],
            [1.0, 1.0, 8.0],
            [4.5, 4.5, 1.0],
            [1.0, 4.5, 4.5],
            [4.5, 1.0, 4.5],
        ] {
            let all: f64 = s.iter().sum();
            let p = std::array::from_fn(|k| (0..3).map(|i| s[i] * c[i][k]).sum::<f64>() / all);
            let Some(q) = parity(flat(p)) else {
                continue;
            };
            let known = *found[f.index()].get_or_insert(q);
            assert!(
                known == q,
                "{what}: {f:?} is on both sides of the line at {p:?}"
            );
        }
    }
    for (f, q) in found.iter().enumerate() {
        if let Some(q) = q {
            let f = FaceId::new(f as u32);
            let said = inside.binary_search(&f).is_ok();
            assert!(*q == said, "{what}: {f:?} is inside: {q}, not {said}");
            seen.sided += 1;
        }
    }
}

/// The flat faces with a triangle that lies the wrong way round.
fn reversed(m: &Mesh) -> Vec<bool> {
    let mut out = vec![false; m.face_slots()];
    for t in m.triangulate() {
        let f = m.face(t[0]).unwrap();
        let p = face(m, f);
        if p.len() < 4 || out[f.index()] {
            continue;
        }
        let c = t.map(|h| m.position(m.from_vertex(h)).map(|x| x as f64));
        let n = newell(&p);
        let far = p.iter().flatten().fold(0.0f64, |m, x| m.max(x.abs()));
        // (By more than its corners make of it that are off by as much as
        // [`kept`] allows: each side of its smallest height by that.)
        let play = bent(&p) + 4.0 * far * f32::EPSILON as f64;
        let long = (0..3)
            .map(|i| sub(c[(i + 1) % 3], c[i]))
            .map(|d| dot(d, d).sqrt())
            .fold(0.0, f64::max);
        out[f.index()] = dot(newell(&c), unit(n)) < -2.0 * play * long;
    }
    out
}

/// Why a part is as narrow as it is: see [`Seen::narrow`].
fn why(
    before: &Mesh,
    after: &Mesh,
    along: &[bool],
    of: &[i32],
    parts: &[FaceId],
    g: FaceId,
) -> usize {
    let own = of[g.index()];
    let hs: Vec<HalfEdgeId> = after.face_halfedges(g).collect();
    let inner = |h: HalfEdgeId| {
        let other = after.face(HalfEdgeId::new(h.index() as u32 ^ 1));
        other.is_some_and(|o| of[o.index()] == own)
    };
    let on = |h: HalfEdgeId| along[h.index() / 2];
    if hs.iter().any(|&h| inner(h) && !on(h)) {
        return 0;
    }
    let crossing = |v| {
        let all = parts.iter().flat_map(|&g| after.face_halfedges(g));
        let n = all.filter(|&h| after.from_vertex(h) == v && inner(h) && on(h));
        n.count() > 2
    };
    if hs.iter().any(|&h| crossing(after.from_vertex(h))) {
        return 1;
    }
    if hs
        .iter()
        .any(|&h| after.from_vertex(h).index() < before.vertex_slots())
    {
        return 2;
    }
    let rim = |k: usize| !inner(hs[k % hs.len()]);
    match (0..hs.len()).filter(|&k| rim(k) && !rim(k + 1)).count() {
        1 => 3,
        _ => 4,
    }
}

/// How far `p` is from the triangle `c`.
fn away(p: P3, c: [P3; 3]) -> f64 {
    let n = cross(sub(c[1], c[0]), sub(c[2], c[0]));
    let len = |a: P3| dot(a, a).sqrt();
    let within = (0..3).all(|i| {
        let (a, b) = (c[i], c[(i + 1) % 3]);
        dot(cross(sub(b, a), sub(p, a)), n) >= 0.0
    });
    if within && len(n) > 0.0 {
        return dot(sub(p, c[0]), n).abs() / len(n);
    }
    (0..3).fold(f64::INFINITY, |m, i| {
        let (a, d) = (c[i], sub(c[(i + 1) % 3], c[i]));
        let t = (dot(sub(p, a), d) / dot(d, d).max(1e-300)).clamp(0.0, 1.0);
        m.min(len(sub(sub(p, a), d.map(|x| x * t))))
    })
}

/// How far at most the middles of the triangles and their sides are from the
/// other surface.
fn apart(a: &[[P3; 3]], b: &[[P3; 3]]) -> f64 {
    let mut far = 0.0f64;
    for t in a {
        for s in [
            [2.0, 2.0, 2.0],
            [3.0, 3.0, 0.0],
            [0.0, 3.0, 3.0],
            [3.0, 0.0, 3.0],
        ] {
            let p = std::array::from_fn(|k| (0..3).map(|i| s[i] * t[i][k]).sum::<f64>() / 6.0);
            far = far.max(b.iter().fold(f64::INFINITY, |m, &t| m.min(away(p, t))));
        }
    }
    far
}

/// Compares the mesh before and after a cut. Returns the snapping distance.
#[allow(clippy::too_many_arguments)]
fn kept(
    before: &Mesh,
    after: &Mesh,
    from: Point3,
    threshold: Option<f32>,
    along: &[bool],
    wrong: &[bool],
    near: Option<f64>,
    thin: &mut [bool; 6],
    seen: &mut Seen,
    what: &str,
) -> f64 {
    if let Err(e) = after.validate() {
        panic!("{what}: {e:?}");
    }
    let finite = |p: &[f32]| p.iter().all(|x| x.is_finite());
    assert!(
        after.positions().iter().all(|p| finite(p)),
        "{what}: not finite"
    );
    let b = before.bounding_box().unwrap();
    let far = (b.min.iter().chain(&b.max)).fold(0.0f64, |a, x| a.max(x.abs() as f64));
    let size = {
        let d = b.size().map(|x| x as f64);
        dot(d, d).sqrt()
    };
    // The snapping distance of the cut: points of the line move by up to
    // that much, and so may the outline of a part, whose area then changes
    // by up to that times its length.
    let round = 4.0 * far * f32::EPSILON as f64;
    let thr = threshold.map_or(size * 5e-6, |t| t as f64).max(round);

    let of = after
        .attr(AttrDomain::Face, "part_of")
        .unwrap()
        .as_i32()
        .unwrap();
    let mut parts: Vec<Vec<FaceId>> = vec![Vec::new(); before.face_slots()];
    for f in after.faces() {
        parts[of[f.index()] as usize].push(f);
    }
    let uvs = |m: &Mesh| {
        let a = m.attr(AttrDomain::Corner, UV0).unwrap();
        a.as_vec2().unwrap().to_vec()
    };
    let (old_uv, uv) = (uvs(before), uvs(after));
    assert!(uv.iter().all(|x| finite(x)), "{what}: UV not finite");
    let tris = before.triangulate();
    let mut first = vec![0; before.face_slots()];
    for (k, t) in tris.iter().enumerate().rev() {
        first[before.face(t[0]).unwrap().index()] = k;
    }
    let new_tris = after.triangulate();
    let mut new_of: Vec<Vec<[P3; 3]>> = vec![Vec::new(); before.face_slots()];
    for t in &new_tris {
        let c = t.map(|h| after.position(after.from_vertex(h)).map(|x| x as f64));
        new_of[of[after.face(t[0]).unwrap().index()] as usize].push(c);
    }
    let width = |p: &[P3]| {
        let around: f64 = (0..p.len())
            .map(|i| sub(p[(i + 1) % p.len()], p[i]))
            .map(|d| dot(d, d).sqrt())
            .sum();
        let n = newell(p);
        dot(n, n).sqrt() / around.max(1e-300)
    };
    // How much the volume may change: a cut face bent by `off` lies within
    // that of its plane before and after.
    let mut play = 0.0;
    let mut grown = 0.0;
    let c = from.map(|x| x as f64);
    for (f, parts) in before.faces().map(|f| (f, &parts[f.index()])) {
        let old = face(before, f);
        let off = bent(&old).min(size);
        assert!(!parts.is_empty(), "{what}: {f:?} is gone");
        let whole = newell(&old);
        let area: f64 = (1..old.len() - 1)
            .map(|i| cross(sub(old[i], old[0]), sub(old[i + 1], old[0])))
            .map(|c| 0.5 * dot(c, c).sqrt())
            .sum();
        play += 2.0 * round * area;
        // (An uncut face from the same point as before, wherever it starts.)
        let base = sub(old[0], c);
        for &g in parts {
            let own = sub(face(after, g)[0], c);
            grown += below(after, g, if parts.len() < 2 { base } else { own }) / 6.0;
        }
        grown -= below(before, f, base) / 6.0;
        if parts.len() < 2 {
            continue;
        }
        play += 2.0 * off * area;
        let sides: f64 = (0..old.len())
            .map(|i| sub(old[(i + 1) % old.len()], old[i]))
            .map(|d| dot(d, d).sqrt())
            .sum();
        if width(&old) >= thr {
            for &g in parts.iter().filter(|&&g| width(&face(after, g)) < thr) {
                thin[why(before, after, along, of, parts, g)] = true;
                thin[5] = true;
            }
        }
        if let Some(size) = near.filter(|_| off > thr) {
            let own = &tris[first[f.index()]..][..old.len() - 2];
            let at = |h| before.position(before.from_vertex(h)).map(|x| x as f64);
            let own: Vec<[P3; 3]> = own.iter().map(|t| t.map(at)).collect();
            let new = &new_of[f.index()];
            let far = apart(new, &own).max(apart(&own, new));
            seen.moved[usize::from(old.len() != 4)]
                .0
                .push((far / size) as f32);
        }
        // However the face lies, its parts' areas as vectors add up to its
        // own: nothing is lost or doubled along the outline.
        let left = parts
            .iter()
            .fold(whole, |n, &g| sub(n, newell(&face(after, g))));
        assert!(
            dot(left, left).sqrt() <= 2.0 * round * sides + 1e-12 * size * size,
            "{what}: the parts of {f:?} miss {left:?} of {whole:?}"
        );
        // Every corner lies on the face's triangles, with the UV that its
        // place in one of them has.
        let own: Vec<_> = tris[first[f.index()]..][..old.len() - 2].to_vec();
        for h in parts.iter().flat_map(|&g| after.face_halfedges(g)) {
            let v = after.from_vertex(h);
            let p = after.position(v).map(|x| x as f64);
            let got = uv[h.index()];
            let fits = own.iter().any(|t| {
                let c = t.map(|h| before.position(before.from_vertex(h)).map(|x| x as f64));
                let w = t.map(|h| old_uv[h.index()].map(|x| x as f64));
                lies(p, got.map(|x| x as f64), c, w, 2.0 * round + thr)
            });
            assert!(fits, "{what}: {f:?} at {p:?} has UV {got:?}: {old:?}");
        }
        if wrong[f.index()] {
            seen.reversed += 1;
            continue;
        }
        // Laid on the plane that fits a flat face.
        if off > thr {
            seen.laid_bent += 1;
            continue;
        }
        let n = unit(whole);
        let u = unit(cross(
            if n[0].abs() < 0.6 {
                [1.0, 0.0, 0.0]
            } else {
                [0.0, 1.0, 0.0]
            },
            n,
        ));
        let v = cross(n, u);
        let flat = |p: &[P3]| -> Vec<P2> {
            p.iter()
                .map(|&q| sub(q, old[0]))
                .map(|d| [dot(d, u), dot(d, v)])
                .collect()
        };
        if crossed(&flat(&old)) > 0.01 * round {
            seen.folded += 1;
            continue;
        }
        seen.laid += 1;
        // New vertices are where the cut has them but for rounding, and up
        // to `off` from the plane.
        let play = round + off;
        let all = flat(&old);
        let at = |h| before.position(before.from_vertex(h)).map(|x| x as f64);
        let tri: Vec<_> = own.iter().map(|t| flat(&t.map(at))).collect();
        for &g in parts {
            let p = flat(&face(after, g));
            let ((a, l), x) = (measure(&p), crossed(&p));
            assert!(
                a >= -play * l,
                "{what}: {g:?} of {f:?} is turned over: area {a}, length {l}, play {play}: {p:?} of {all:?} {tri:?}"
            );
            assert!(
                x <= play,
                "{what}: {g:?} of {f:?} crosses itself by {x}, play {play}: {p:?} of {all:?} {tri:?}"
            );
        }
    }
    if closed(before) {
        assert!(closed(after), "{what}: opened");
        assert!(grown.abs() <= play, "{what}: volume {grown} more, {play}");
    }
    thr
}

/// Whether `p` is on the triangle `c`, up to `far`, and `uv` what `w` at its
/// corners makes there.
fn lies(p: P3, uv: P2, c: [P3; 3], w: [P2; 3], far: f64) -> bool {
    let (a, b, q) = (sub(c[1], c[0]), sub(c[2], c[0]), sub(p, c[0]));
    let n = cross(a, b);
    let nn = dot(n, n);
    let long = [a, b, sub(b, a)].map(|e| dot(e, e).sqrt());
    let long = long[0].max(long[1]).max(long[2]);
    // Its smallest height; across less than `far` any share is as good.
    let high = nn.sqrt() / long.max(1e-300);
    let spread = (0..2).fold(0.0f64, |m, k| {
        let x = w.map(|w| w[k]);
        m.max(x[0].max(x[1]).max(x[2]) - x[0].min(x[1]).min(x[2]))
    });
    let slack = far / high.max(1e-300) + 1e-6;
    if slack >= 1.0 {
        // (A triangle without width: near its corners' box is all there is.)
        let near = |k: usize| {
            let x = c.map(|c| c[k]);
            p[k] >= x[0].min(x[1]).min(x[2]) - far && p[k] <= x[0].max(x[1]).max(x[2]) + far
        };
        return (0..3).all(near);
    }
    let (y, z) = (dot(cross(q, b), n) / nn, dot(cross(a, q), n) / nn);
    let s = [1.0 - y - z, y, z];
    dot(q, n).abs() <= far * nn.sqrt()
        && s.iter().all(|&x| x >= -slack)
        && (0..2).all(|k| {
            let x: f64 = (0..3).map(|i| s[i] * w[i][k]).sum();
            let top = w.iter().fold(1.0f64, |m, w| m.max(w[k].abs()));
            (x - uv[k]).abs() <= 4.0 * slack * spread + 1e-5 * top
        })
}
