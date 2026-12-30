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
//! are as many faces as predicted; a closed line right through a mesh is cut
//! whole; every edge along the line lies on what was drawn, every part
//! of a face is on one side of it, and `inside` names those inside, with no
//! border but the line. A refused cut leaves the mesh as it was, bit for bit. Not
//! looked at: which way up the parts of bent faces are, which has no meaning
//! for them (the library asserts it triangle by triangle).

use super::meshforge;
use meshforge::attr::{AttrData, AttrDomain, UV0};
use meshforge::math::Point3;
use meshforge::ops::{
    dissolve_faces, knife_project, knife_project_mesh, knife_surface, predict_knife_faces,
    predict_knife_surface_faces, KnifeEnds, KnifeOptions, KnifeProjectOptions, KnifeResult,
};
use meshforge::{EdgeId, FaceId, HalfEdgeId, Mesh};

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
    /// Parts of cut faces in cuts along a closed line or a cutter: asked
    /// which side of it they are on; left out as their face had a triangle
    /// the wrong way round, as no point was found in them, and as all that
    /// were are near the line. In all cuts, and in those in `near`.
    pub asked: [[usize; 4]; 2],
    /// Parts inside the line asked whether they are in sight, all over.
    pub sighted: usize,
    /// Closed lines over a closed surface with the inside on one side of
    /// them, looked at all along.
    pub parted: usize,
    /// Cuts whose edges along the line were held against what was drawn.
    pub strayed: usize,
    /// Cuts with nothing asked of sides and line: open lines carried on to
    /// the outline, and lines over the surface.
    pub unasked: usize,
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
        for (n, o) in self
            .asked
            .iter_mut()
            .flatten()
            .zip(o.asked.iter().flatten())
        {
            *n += o;
        }
        self.sighted += o.sighted;
        self.parted += o.parted;
        self.strayed += o.strayed;
        self.unasked += o.unasked;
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
#[allow(dead_code)] // (The tests here spoil some.)
pub fn run(data: &[u8]) -> Seen {
    run_with(data, &mut |_, _, _, _| {})
}

/// The same with `spoil` at work on the mesh and the result after each cut:
/// it gets the mesh before and the snapping distance too, and the kind of the
/// cut.
pub fn run_with(
    data: &[u8],
    spoil: &mut dyn FnMut((&Mesh, f64), usize, &mut Mesh, &mut KnifeResult),
) -> Seen {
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
        let mut cutter = None;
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
                let cutter = cutter.insert(b.closed());
                for p in cutter.positions_mut() {
                    *p = std::array::from_fn(|k| c[k] + s * 0.4 * p[k]);
                }
                (
                    predict_knife_faces(&m, Err(cutter), &o),
                    knife_project_mesh(&mut m, cutter, &o),
                )
            }
        };
        let Ok(r) = r else {
            assert_eq!(m, before, "{what}: a refused cut changed the mesh");
            seen.refused += 1;
            continue;
        };
        let mut r = r;
        let (thr, _) = snap(&before, threshold);
        spoil((&before, thr), kind as usize, &mut m, &mut r);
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
        kept(
            &before, &m, from, threshold, &along, &wrong, far, &mut thin, &mut seen, &what,
        );
        let shut = back || kind == 2;
        if kind > 0 && (shut || ends != KnifeEnds::Extend) {
            let drawn = Drawn::new(direction, &pts, back, cutter.as_ref());
            strays(&m, &r.cut_edges, &drawn, thr, &what);
            seen.strayed += 1;
            if shut {
                sides(
                    &before, &m, &drawn, o.through, thr, &wrong, &r.inside, near, &mut seen, &what,
                );
            }
        } else {
            seen.unasked += 1;
        }
        if shut && (kind == 0 || o.through) {
            bounded(&m, &r.cut_edges, &r.inside, &what);
        }
        if kind == 0 && back && whole && r.doubled == 0 {
            seen.parted += usize::from(parted(&m, &r.cut_edges, &r.inside, &what));
        }
        // A closed line right through a mesh ends nowhere but at an open
        // border, and one over the surface of a closed mesh nowhere at all.
        let ends = shut && if kind == 0 { whole } else { o.through };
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

/// What was cut along, as the viewer sees it.
struct Drawn {
    u: P3,
    v: P3,
    o: P3,
    /// The line, or the silhouette of the cutter.
    line: Vec<[P2; 2]>,
    /// The cutter's triangles that face the viewer.
    cover: Option<Vec<[P2; 3]>>,
    /// How far what the cut makes of the line may be from it, in snapping
    /// distances: see [`Drawn::new`].
    far: f64,
}

impl Drawn {
    fn new(direction: Point3, pts: &[Point3], back: bool, cutter: Option<&Mesh>) -> Drawn {
        let w = unit(direction.map(|x| x as f64));
        let any = if w[0].abs() < 0.6 {
            [1.0, 0.0, 0.0]
        } else {
            [0.0, 1.0, 0.0]
        };
        let u = unit(cross(any, w));
        // Each step starts where the last one ended:
        //   1    points of the line this near to each other become one
        //        (`weld`: never by way of a third);
        //   1    an end, or a place where it meets an edge, this near to a
        //        corner or side is there (`within`, `face_bits`);
        //   1.5  points on one edge or diagonal become one, half way between
        //        two of them (0.5), or its end if that is this near (1;
        //        `join`);
        //   1    a line is led over the ends of others beside it (`lead`);
        //   1    nodes worth no vertex go where the way stays this near to
        //        them (`straighten`: `play` is no more than that);
        //   0.22 a vertex is rounded to f32: half a step along each axis, and
        //        the snapping distance is no less than four steps.
        // 5.72 in all, and 1 more for a cutter, whose outline is welded
        // twice. (Three points in a row on one edge add 0.5 and so on.)
        let mut drawn = Drawn {
            u,
            v: cross(w, u),
            o: pts[0].map(|x| x as f64),
            line: Vec::new(),
            cover: None,
            far: 5.72,
        };
        let Some(m) = cutter else {
            let p: Vec<P2> = pts.iter().map(|&p| drawn.at(p.map(|x| x as f64))).collect();
            let n = if back { p.len() } else { p.len() - 1 };
            drawn.line = (0..n).map(|i| [p[i], p[(i + 1) % p.len()]]).collect();
            return drawn;
        };
        let at = |h| drawn.at(m.position(m.from_vertex(h)).map(|x| x as f64));
        let front = |f| dot(newell(&face(m, f)), w) < 0.0;
        let line: Vec<_> = (m.edges())
            .map(|e| [e.halfedge(0), e.halfedge(1)])
            .filter(|h| front(m.face(h[0]).unwrap()) != front(m.face(h[1]).unwrap()))
            .map(|h| h.map(at))
            .collect();
        let tris = m.triangulate().into_iter();
        let cover = tris.filter(|t| front(m.face(t[0]).unwrap()));
        let cover = Some(cover.map(|t| t.map(at)).collect());
        (drawn.line, drawn.cover, drawn.far) = (line, cover, 6.72);
        drawn
    }

    fn at(&self, p: P3) -> P2 {
        [dot(sub(p, self.o), self.u), dot(sub(p, self.o), self.v)]
    }

    /// How far `q` is from the line.
    fn off(&self, q: P2) -> f64 {
        (self.line.iter())
            .map(|[a, b]| {
                let d = [b[0] - a[0], b[1] - a[1]];
                let e = [q[0] - a[0], q[1] - a[1]];
                let t = (d[0] * e[0] + d[1] * e[1]) / (d[0] * d[0] + d[1] * d[1]).max(1e-300);
                let t = t.clamp(0.0, 1.0);
                (e[0] - t * d[0]).hypot(e[1] - t * d[1])
            })
            .fold(f64::INFINITY, f64::min)
    }

    /// Whether `q` is inside.
    fn holds(&self, q: P2) -> bool {
        match &self.cover {
            None => odd(&self.line, q),
            Some(tris) => (tris.iter()).any(|t| {
                let s = [0, 1, 2].map(|i| side(t[i], t[(i + 1) % 3], q));
                s.iter().all(|&s| s >= 0.0) || s.iter().all(|&s| s <= 0.0)
            }),
        }
    }
}

/// Whether the outline of `sides` goes round `q` an odd number of times.
fn odd(sides: &[[P2; 2]], q: P2) -> bool {
    let cross = sides.iter().filter(|[a, b]| {
        (a[1] > q[1]) != (b[1] > q[1])
            && a[0] + (q[1] - a[1]) / (b[1] - a[1]) * (b[0] - a[0]) > q[0]
    });
    cross.count() % 2 == 1
}

/// Every edge along the line lies on what was drawn, as the viewer sees it.
fn strays(after: &Mesh, along: &[EdgeId], drawn: &Drawn, thr: f64, what: &str) {
    for e in along {
        let h = [e.halfedge(0), e.halfedge(1)];
        let [a, b] = h.map(|h| drawn.at(after.position(after.from_vertex(h)).map(|x| x as f64)));
        let mid = [0.5 * (a[0] + b[0]), 0.5 * (a[1] + b[1])];
        for q in [a, mid, b] {
            let off = drawn.off(q);
            assert!(
                off <= drawn.far * thr,
                "{what}: {e:?} strays from the line by {off}, {} snapping distances",
                off / thr
            );
        }
    }
}

/// Nothing but the line parts what is inside from the rest.
fn bounded(after: &Mesh, along: &[EdgeId], inside: &[FaceId], what: &str) {
    let mut on = vec![false; after.halfedge_slots() / 2];
    for e in along {
        on[e.index()] = true;
    }
    let is_in = |h| after.face(h).map(|f| inside.binary_search(&f).is_ok());
    for e in after.edges().filter(|e| !on[e.index()]) {
        let two = [0, 1].map(|k| is_in(e.halfedge(k)));
        if let [Some(a), Some(b)] = two {
            assert!(a == b, "{what}: inside ends at {e:?}, which is not cut");
        }
    }
}

/// A closed line over a closed surface has the inside on one side all along
/// it: looked at where it goes everywhere once, as many edges coming to every
/// corner as leaving it. On a sphere it has one. Whether it was such a line.
fn parted(after: &Mesh, along: &[EdgeId], inside: &[FaceId], what: &str) -> bool {
    let mut at = vec![0; after.vertex_slots()];
    for e in along {
        for k in [0, 1] {
            at[after.from_vertex(e.halfedge(k)).index()] += 1;
        }
    }
    if along.is_empty() || at.iter().any(|n| n % 2 == 1) {
        return false;
    }
    let ball = after.num_vertices() + after.num_faces() == after.edges().count() + 2;
    assert!(
        !ball || !inside.is_empty(),
        "{what}: the line goes round nothing"
    );
    let is_in = |h| inside.binary_search(&after.face(h).unwrap()).is_ok();
    for e in along.iter().filter(|_| !inside.is_empty()) {
        assert!(
            is_in(e.halfedge(0)) != is_in(e.halfedge(1)),
            "{what}: {e:?} has the same side of the line on both of its own"
        );
    }
    true
}

/// Whether a viewer sees `p`, a point of `m`, along `w`: not known where the
/// line of sight passes near an edge of what may hide it, or near to `p`.
fn hidden(tris: &[[P3; 3]], w: P3, p: P3, near: f64) -> Option<bool> {
    let mut sure = true;
    for c in tris {
        let n = newell(c);
        let long = dot(n, n).sqrt();
        let slope = dot(n, w);
        if slope.abs() < 1e-3 * long {
            // (Seen edge-on: it may only if it is beside the line of sight.)
            let d = c.map(|c| cross(sub(c, p), w)).map(|d| dot(d, d).sqrt());
            let e = [0, 1, 2]
                .map(|i| sub(c[(i + 1) % 3], c[i]))
                .map(|e| dot(e, e).sqrt());
            sure &=
                d.iter().fold(f64::INFINITY, |a, &b| a.min(b)) > e[0].max(e[1]).max(e[2]) + near;
            continue;
        }
        // How far before `p` it is met, and where in it.
        let t = dot(n, sub(p, c[0])) / slope;
        if t < -near {
            continue;
        }
        let q: P3 = std::array::from_fn(|k| p[k] - t * w[k]);
        let least = (0..3)
            .map(|i| {
                let e = sub(c[(i + 1) % 3], c[i]);
                dot(cross(e, sub(q, c[i])), n) / long / dot(e, e).sqrt().max(1e-300)
            })
            .fold(f64::INFINITY, f64::min);
        if least < -near {
            continue;
        }
        if least > near && t > near {
            return Some(true);
        }
        sure &= t.abs() <= 0.25 * near;
    }
    sure.then_some(false)
}

/// Whether the parts of the faces are on the same side of the drawn outline
/// all over, and `inside` says on which: a piece of the line that parts
/// something cannot be missing then, whatever the cut says of it; one it goes
/// there and back has the same on both sides. Of a cut that is not `through`
/// only what is outside, or faces away, is known not to be named.
///
/// The points asked are ones of the part in its own plane, however the viewer
/// sees that. They are asked if farther from the line than the cut may move
/// it, and twice what the face is bent: so much its border, and so much the
/// point, may be off where they are in its plane.
///
/// A part that faces the viewer has to be named if all its points are in
/// plain sight, and must not be if none is.
#[allow(clippy::too_many_arguments)]
fn sides(
    before: &Mesh,
    after: &Mesh,
    drawn: &Drawn,
    through: bool,
    thr: f64,
    wrong: &[bool],
    inside: &[FaceId],
    near: bool,
    seen: &mut Seen,
    what: &str,
) {
    let of = after.attr(AttrDomain::Face, "part_of").unwrap();
    let of = of.as_i32().unwrap();
    let mut parts = vec![0; before.face_slots()];
    for f in after.faces() {
        parts[of[f.index()] as usize] += 1;
    }
    let mut tris: Vec<Vec<[P3; 3]>> = vec![Vec::new(); after.face_slots()];
    for t in after.triangulate() {
        let c = t.map(|h| after.position(after.from_vertex(h)).map(|x| x as f64));
        tris[after.face(t[0]).unwrap().index()].push(c);
    }
    let w = cross(drawn.u, drawn.v);
    let (_, round) = snap(before, None);
    let size = before.bounding_box().unwrap().size().map(|x| x as f64);
    let hair = (2e-4 * dot(size, size).sqrt()).max(16.0 * round);
    let all: Vec<[P3; 3]> = (before.triangulate().iter())
        .map(|t| t.map(|h| before.position(before.from_vertex(h)).map(|x| x as f64)))
        .collect();
    for f in after.faces() {
        let o = of[f.index()] as usize;
        let old = face(before, FaceId::new(o as u32));
        let n = newell(&old);
        let far = drawn.far * thr + 2.0 * bent(&old);
        // The part in the plane of its face.
        let n = unit(n);
        let k = (0..3).fold(0, |m, k| if n[k].abs() < n[m].abs() { k } else { m });
        let mut any = [0.0; 3];
        any[k] = 1.0;
        let u = unit(cross(any, n));
        let v = cross(n, u);
        let flat = |p: P3| -> P2 { [dot(sub(p, old[0]), u), dot(sub(p, old[0]), v)] };
        let own: Vec<P2> = face(after, f).into_iter().map(flat).collect();
        let own: Vec<[P2; 2]> = (0..own.len())
            .map(|i| [own[i], own[(i + 1) % own.len()]])
            .collect();
        // Why none was asked: nowhere in it, or everywhere near the line.
        let mut left = 2;
        let mut found = None;
        let mut looked = Vec::new();
        for c in tris[f.index()].iter().filter(|_| !wrong[o]) {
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
                if !odd(&own, flat(p)) {
                    continue;
                }
                left = 3;
                looked.push(p);
                let q = drawn.at(p);
                if drawn.off(q) <= far {
                    continue;
                }
                let is_in = drawn.holds(q);
                assert!(
                    *found.get_or_insert(is_in) == is_in,
                    "{what}: {f:?} is on both sides of the line at {p:?}"
                );
            }
        }
        if let Some(is_in) = found {
            let said = inside.binary_search(&f).is_ok();
            assert!(
                said == is_in || !through && !said,
                "{what}: {f:?} is inside: {is_in}, not {said}"
            );
            let front = dot(unit(newell(&face(after, f))), w);
            assert!(through || !said || front < 1e-3, "{what}: {f:?} faces away");
            if !through && is_in && front < -1e-3 && parts[o] > 1 && bent(&old) < 0.1 * hair {
                let hid: Vec<_> = (looked.iter()).map(|&p| hidden(&all, w, p, hair)).collect();
                if hid.iter().all(|h| h.is_some() && *h == hid[0]) {
                    seen.sighted += 1;
                    assert!(
                        said != hid[0].unwrap(),
                        "{what}: {f:?} is in sight: {}, but named: {said}",
                        !said
                    );
                }
            }
        }
        if parts[o] > 1 {
            let why = match found {
                Some(_) => 0,
                None if wrong[o] => 1,
                None => left,
            };
            seen.asked[0][why] += 1;
            seen.asked[1][why] += usize::from(near);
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
) {
    if let Err(e) = after.validate() {
        panic!("{what}: {e:?}");
    }
    let finite = |p: &[f32]| p.iter().all(|x| x.is_finite());
    assert!(
        after.positions().iter().all(|p| finite(p)),
        "{what}: not finite"
    );
    let size = {
        let d = before.bounding_box().unwrap().size().map(|x| x as f64);
        dot(d, d).sqrt()
    };
    // Points of the line move by up to `thr`, and so may the outline of a
    // part, whose area then changes by up to that times its length.
    let (thr, round) = snap(before, threshold);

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
                lies(p, got.map(|x| x as f64), c, w, 2.0 * round)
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
}

/// The snapping distance of a cut, and the least one: four steps of the
/// coordinates.
fn snap(m: &Mesh, threshold: Option<f32>) -> (f64, f64) {
    let b = m.bounding_box().unwrap();
    let far = (b.min.iter().chain(&b.max)).fold(0.0f64, |a, x| a.max(x.abs() as f64));
    let d = b.size().map(|x| x as f64);
    let round = 4.0 * far * f32::EPSILON as f64;
    let own = threshold.map_or(dot(d, d).sqrt() * 5e-6, |t| t as f64);
    (own.max(round), round)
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
