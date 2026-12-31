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
//! border but the line. And the same cut of the mesh numbered the other way
//! round, with projected points in reverse, comes out the same ([`again`]).
//! A refused cut leaves the mesh as it was, bit for bit. Not
//! looked at: which way up the parts of bent faces are, which has no meaning
//! for them (the library asserts it triangle by triangle).

use super::meshforge;
use meshforge::attr::{AttrData, AttrDomain, UV0};
use meshforge::math::Point3;
use meshforge::ops::{
    dissolve_faces, knife_project, knife_project_mesh, predict_knife_faces, KnifeError,
    KnifeProjectOptions, KnifeResult,
};
use meshforge::{EdgeId, FaceId, HalfEdgeId, Mesh, VertId};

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

pub fn closed(m: &Mesh) -> bool {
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
    /// Along a line drawn, and a cutter's outline.
    pub kinds: [usize; 2],
    pub refused: usize,
    /// Those by reason: too few points; no outline; too small; any other.
    pub refusals: [usize; 4],
    /// Those for what the line encloses, which was measured.
    pub measured: usize,
    /// Cuts with pieces left out: there should be none.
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
    /// Parts of cut faces asked
    /// which side of it they are on; left out as no point was found in them, and
    /// as all that were are near the line. In all cuts, and in those in `near`.
    pub asked: [[usize; 3]; 2],
    /// Cuts held against the same one of the mesh numbered the other way
    /// round (see [`again`]); not, as one of the two could not tell where the
    /// line goes on; and as the mesh cannot be built from its faces.
    pub again: [usize; 3],
    /// The same of those in `near`.
    pub again_near: [usize; 3],
    /// Of the cuts held against each other those let pass (see [`again`]): with
    /// an end only one of the two has, where two stretches of what was drawn
    /// come together and the other line is there, too; with a stretch only one
    /// has, where it is there and back and the other says that it left one out;
    /// and with an end only one has, at an edge shorter than the snapping
    /// distance that the mesh had, both ends of it as near to the other line.
    pub let_pass: [usize; 3],
    /// Cuts far from the origin for the mesh's size (see [`coarse`]), as the
    /// reply says, and how many of them came out another way numbered
    /// otherwise: that is counted alone.
    pub coarse: [usize; 2],
    /// Faces of the meshes numbered otherwise that may start at another corner,
    /// and that are not flat.
    pub turns: [usize; 2],
    /// Cuts that numbered otherwise leave faces in another number of parts:
    /// where so many are narrower than the margin, where they are not, and how
    /// many parts it is in all.
    /// Last, those that differ only by edges not of the line.
    pub slivers: [usize; 4],
    /// Those where they are not.
    pub other_parts: Vec<String>,
    /// Parts not asked for their side: in which cut, and why (by the place
    /// in `asked`).
    pub unasked: Vec<(usize, FaceId, usize)>,
    /// Cuts whose edges along the line were held against what was drawn.
    pub strayed: usize,
    /// Places on drawn lines found cut.
    pub covered: usize,
    /// Cuts that left out pieces
    /// the line takes there and back, each hanging on the rest by one end.
    pub doubled: usize,
    /// Cuts that left out loose pieces no longer than the snapping distance.
    pub stubs: usize,
    /// For information, cut faces that have a triangle the wrong way round
    /// before the cut, as only an outline that crosses itself may.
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
        for (n, o) in self.kinds.iter_mut().zip(o.kinds) {
            *n += o;
        }
        self.refused += o.refused;
        for (n, m) in self.refusals.iter_mut().zip(o.refusals) {
            *n += m;
        }
        self.measured += o.measured;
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
        for (n, o) in self.again.iter_mut().zip(o.again) {
            *n += o;
        }
        for (n, o) in self.again_near.iter_mut().zip(o.again_near) {
            *n += o;
        }
        for (n, m) in self.coarse.iter_mut().zip(o.coarse) {
            *n += m;
        }
        for (n, m) in self.let_pass.iter_mut().zip(o.let_pass) {
            *n += m;
        }
        for (n, o) in self.turns.iter_mut().zip(o.turns) {
            *n += o;
        }
        for (n, o) in self.slivers.iter_mut().zip(o.slivers) {
            *n += o;
        }
        self.other_parts.extend_from_slice(&o.other_parts);
        self.strayed += o.strayed;
        self.covered += o.covered;
        self.doubled += o.doubled;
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
    run_with(data, &mut |_, _, _| {})
}

/// What was cut: for the faults the tests here make.
#[allow(dead_code)]
pub struct Before<'a> {
    pub mesh: &'a Mesh,
    /// The snapping distance.
    pub thr: f64,
    /// A line drawn, not a cutter's outline.
    pub line: bool,
    /// Of ordinary size, near the origin.
    pub near: bool,
}

/// The shape cut, whether it is a flat grid, and how far from the origin.
fn made(b: &mut Bytes) -> (Mesh, bool, f32) {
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
    (m, flat, far)
}

/// Whether the shape of an input is so far from the origin that its cuts are
/// coarse, but for a large threshold: random ones have too many of them.
#[allow(dead_code)]
pub fn far_off(data: &[u8]) -> bool {
    made(&mut Bytes(data.iter())).2 > 1000.0
}

/// The same with `spoil` at work on the mesh and the result after each cut.
pub fn run_with(data: &[u8], spoil: &mut dyn FnMut(&Before, &mut Mesh, &mut KnifeResult)) -> Seen {
    let mut seen = Seen::default();
    let mut b = Bytes(data.iter());
    let (mut m, flat, far) = made(&mut b);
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
        let line = b.bool();
        // (Bytes for kinds of cut that are not there yet: what an input means
        // stays the same.)
        b.u8();
        let threshold = b.bool().then(|| s * b.step(0.0, 0.01));
        let direction = match flat {
            true => [0.0, 0.0, -1.0],
            false => std::array::from_fn(|_| b.step(-1.0, 1.0)),
        };
        b.bool();
        let o = KnifeProjectOptions {
            direction,
            through: true,
            closed: true,
            threshold,
        };
        // A line drawn, or a cutter's outline.
        let line = b.u8() % 2 == 0 && line;
        let what = format!("cut {step} line {line} {o:?} {pts:?}");
        // Which face each part comes from.
        let ids = (0..m.face_slots() as i32).collect();
        m.set_attr(AttrDomain::Face, "part_of", AttrData::I32(ids))
            .unwrap();
        let before = m.clone();
        let mut cutter = None;
        let (most, r) = match line {
            true => (
                predict_knife_faces(&m, Ok(&pts), &o),
                knife_project(&mut m, &pts, &o),
            ),
            false => {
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
        let r = match r {
            Ok(r) => r,
            Err(e) => {
                assert_eq!(m, before, "{what}: a refused cut changed the mesh");
                let (thr, _) = snap(&before, threshold);
                let drawn = Drawn::new(direction, &pts, cutter.as_ref());
                let why = refusal(&e, &drawn, thr, &mut seen);
                if let Err(why) = why {
                    // (As with any difference: see [`coarse`].)
                    assert!(coarse(&before, threshold), "{what}: {why}");
                    seen.coarse[1] += 1;
                }
                seen.refused += 1;
                continue;
            }
        };
        let mut r = r;
        let (thr, _) = snap(&before, threshold);
        // At ordinary sizes near the origin.
        let near = far <= 100.0 && (0.1..=10.0).contains(&s);
        let was = Before {
            mesh: &before,
            thr,
            line,
            near,
        };
        spoil(&was, &mut m, &mut r);
        seen.cuts += 1;
        seen.kinds[usize::from(!line)] += 1;
        let (f, most) = (m.num_faces() as u64, most.expect("predicted"));
        assert!(f == most, "{what}: {f} faces, {most} predicted");
        named(&before, &m, &r, &what);
        let mut along = vec![false; m.halfedge_slots() / 2];
        for e in &r.cut_edges {
            along[e.index()] = true;
        }
        let mut thin = [false; 6];
        let own = usize::from(threshold.is_none());
        // (For information: none is left out for it.)
        let reversed = reversed(&before);
        let far = near.then_some(s as f64);
        kept(
            &before, &m, from, threshold, &along, &reversed, far, &mut thin, &mut seen, &what,
        );
        let why = {
            // (Each of the two may be off by the margin.)
            let far = 2.0 * [7.72, 6.72][usize::from(line)] * thr;
            let cut = |m: &mut Mesh| {
                let back: Vec<Point3> = pts.iter().rev().copied().collect();
                match &cutter {
                    Some(cutter) => {
                        let other = renumbered(cutter, 0.1 * thr, &mut [0; 2]);
                        knife_project_mesh(m, other.as_ref().unwrap_or(cutter), &o)
                    }
                    None => knife_project(m, &back, &o),
                }
            };
            // Where two stretches of what was drawn come together: at every
            // drawn point, and where they cross or run side by side.
            let drawn = Drawn::new(direction, &pts, cutter.as_ref());
            let meet = |x: P3| {
                let q = drawn.at(x);
                let here = |e: &&[P2; 2]| {
                    let long = (e[1][0] - e[0][0]).hypot(e[1][1] - e[0][1]);
                    long > thr && off(**e, q) <= 0.5 * far
                };
                drawn.line.iter().filter(here).count() > 1
            };
            let why = again(&before, &m, &r, &cut, [far, thr], &meet, &what, &mut seen);
            let coarse = coarse(&before, threshold);
            seen.coarse[0] += usize::from(coarse);
            why.unwrap_or_else(|e| {
                // (Far off for its size: the reply says so.)
                assert!(coarse, "{e}");
                seen.coarse[1] += 1;
                0
            })
        };
        seen.again[why] += 1;
        seen.again_near[why] += usize::from(near);
        let mut drawn = Drawn::new(direction, &pts, cutter.as_ref());
        // (A line drawn is led over its own points beside it, too.)
        drawn.far += f64::from(line);
        strays(&m, &r.cut_edges, &drawn, thr, &what);
        seen.strayed += 1;
        ends_nowhere(&m, &r.cut_edges, &what);
        seen.covered += covered(&before, &m, &along, &drawn, thr, &what);
        sides(&before, &m, &drawn, thr, &r.inside, near, &mut seen, &what);
        bounded(&m, &r.cut_edges, &r.inside, &what);
        seen.doubled += usize::from(r.doubled > 0);
        seen.stubs += usize::from(r.stubs > 0);
        // (What a closed line cuts into has one side each.)
        assert!(r.unsure == 0, "{what}: a part on both sides of the line");
        let gone = r.trimmed + r.stubs;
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
    /// The line, back to its first point, or the silhouette of the cutter.
    line: Vec<[P2; 2]>,
    /// The cutter's triangles that face the viewer.
    cover: Option<Vec<[P2; 3]>>,
    /// How far what the cut makes of the line may be from it, in snapping
    /// distances: see [`Drawn::new`].
    far: f64,
    /// What rounding may be out by, asking on which side of a line a point is.
    hair: f64,
}

impl Drawn {
    fn new(direction: Point3, pts: &[Point3], cutter: Option<&Mesh>) -> Drawn {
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
        // 5.72 in all. (Three points in a row on one edge add 0.5 and so on.)
        // A cutter's outline adds 2, 7.72 in all, before any of this:
        //   0    where its pieces cross is worked out exactly (`border`, on
        //        a grid of 2^-26 of its size, far below the rest);
        //   1    points where they cross become one with another this near
        //        (the second `weld`; the first is counted above);
        //   1    it is led over its own points beside it, so that what it
        //        goes there and back cancels (`lead` in `project.rs`).
        let mut drawn = Drawn {
            u,
            v: cross(w, u),
            o: pts[0].map(|x| x as f64),
            line: Vec::new(),
            cover: None,
            far: 5.72,
            hair: 1e-9 * (pts.iter().flatten()).fold(0.0f64, |m, x| m.max(x.abs() as f64)),
        };
        let Some(m) = cutter else {
            let p: Vec<P2> = pts.iter().map(|&p| drawn.at(p.map(|x| x as f64))).collect();
            drawn.line = (0..p.len()).map(|i| [p[i], p[(i + 1) % p.len()]]).collect();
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
        (drawn.line, drawn.cover, drawn.far) = (line, cover, 7.72);
        drawn
    }

    fn at(&self, p: P3) -> P2 {
        [dot(sub(p, self.o), self.u), dot(sub(p, self.o), self.v)]
    }

    /// How far `q` is from the line.
    fn off(&self, q: P2) -> f64 {
        let off = self.line.iter().map(|&e| off(e, q));
        off.fold(f64::INFINITY, f64::min)
    }

    /// Whether `q` is inside.
    fn holds(&self, q: P2) -> bool {
        match &self.cover {
            None => odd(&self.line, q),
            Some(tris) => (tris.iter()).any(|t| {
                let s = [0, 1, 2].map(|i| side(t[i], t[(i + 1) % 3], q));
                // (Or on a seam, which rounding may leave to neither: it is
                // asked far from the outline alone.)
                (0..3).any(|i| off([t[i], t[(i + 1) % 3]], q) <= self.hair)
                    || s.iter().all(|&s| s >= 0.0)
                    || s.iter().all(|&s| s <= 0.0)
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

/// The area of all places `sides` goes round an odd number of times: strip by
/// strip, from one end or crossing to the next.
pub fn enclosed(sides: &[[P2; 2]]) -> f64 {
    let mut at: Vec<f64> = sides.iter().flatten().map(|p| p[1]).collect();
    for (i, &[a, b]) in sides.iter().enumerate() {
        for &[c, d] in &sides[..i] {
            let (u, v) = ([b[0] - a[0], b[1] - a[1]], [d[0] - c[0], d[1] - c[1]]);
            let by = u[0] * v[1] - u[1] * v[0];
            let t = ((c[0] - a[0]) * v[1] - (c[1] - a[1]) * v[0]) / by;
            if (0.0..=1.0).contains(&t) {
                at.push(a[1] + t * u[1]);
            }
        }
    }
    at.sort_by(f64::total_cmp);
    let strips = at.windows(2).map(|w| {
        let y = 0.5 * (w[0] + w[1]);
        let on = sides.iter().filter(|[a, b]| (a[1] > y) != (b[1] > y));
        let mut x: Vec<f64> = on
            .map(|[a, b]| a[0] + (y - a[1]) / (b[1] - a[1]) * (b[0] - a[0]))
            .collect();
        x.sort_by(f64::total_cmp);
        let wide: f64 = x.chunks_exact(2).map(|x| x[1] - x[0]).sum();
        wide * (w[1] - w[0])
    });
    strips.sum()
}

/// Whether a refusal for what a line encloses is right, by the line as drawn
/// alone. Everything the knife makes of it is within the margin of it, so what
/// it finds inside is less by the margin times the length at the most: a
/// line that encloses more than that can't be too small.
fn refusal(e: &KnifeError, drawn: &Drawn, thr: f64, seen: &mut Seen) -> Result<(), String> {
    let which = match e {
        KnifeError::PointCount(_) => 0,
        KnifeError::NoOutline => 1,
        KnifeError::TooSmall => 2,
        _ => 3,
    };
    seen.refusals[which] += 1;
    if !(1..=2).contains(&which) {
        return Ok(());
    }
    let long = (drawn.line.iter()).map(|[a, b]| (b[0] - a[0]).hypot(b[1] - a[1]));
    let long: f64 = long.sum();
    // (What a cutter's silhouette goes round an odd number of times it
    // covers.)
    let (area, least) = (enclosed(&drawn.line), drawn.far * thr * long);
    if area > least {
        return Err(format!(
            "refused, {e:?}, but it encloses {area:e}, over {least:e}"
        ));
    }
    seen.measured += 1;
    Ok(())
}

/// [`refusal`] of a line seen from above.
#[cfg(test)]
pub fn asked_why(e: &KnifeError, pts: &[Point3], thr: f64) -> Result<(), String> {
    let drawn = Drawn::new([0.0, 0.0, -1.0], pts, None);
    refusal(e, &drawn, thr, &mut Seen::default())
}

/// How far along the segment the point nearest to `p` is, 0 to 1.
fn nearest(p: P3, [a, b]: [P3; 2]) -> f64 {
    let d = sub(b, a);
    (dot(d, sub(p, a)) / dot(d, d).max(1e-300)).clamp(0.0, 1.0)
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
                "{what}: {e:?} strays from the line by {off}, {} snapping distances, from {:?} to {:?}, in faces {:?} of {:?}",
                off / thr,
                after.position(after.from_vertex(h[0])),
                after.position(after.from_vertex(h[1])),
                h.map(|h| after.face(h).map(|f| face(after, f))),
                h.map(|h| after.face(h).map(|f| after.attr(AttrDomain::Face, "part_of").unwrap().as_i32().unwrap()[f.index()]))
            );
        }
    }
}

/// Every place of the line drawn right through the mesh is cut: eight on each
/// piece of it, in every triangle they are well inside. Not looked at: places
/// near another piece (there and back may be left out), and faces seen nearly
/// edge-on. Returns how many were.
fn covered(
    before: &Mesh,
    after: &Mesh,
    along: &[bool],
    drawn: &Drawn,
    thr: f64,
    what: &str,
) -> usize {
    let of = after.attr(AttrDomain::Face, "part_of").unwrap();
    let of = of.as_i32().unwrap();
    let mut cut: Vec<Vec<[P3; 2]>> = vec![Vec::new(); before.face_slots()];
    for e in after.edges().filter(|e| along[e.index()]) {
        let h = [e.halfedge(0), e.halfedge(1)];
        let at = h.map(|h| after.position(after.from_vertex(h)).map(|x| x as f64));
        for f in h.iter().filter_map(|&h| after.face(h)) {
            cut[of[f.index()] as usize].push(at);
        }
    }
    let far = drawn.far * thr;
    let w = cross(drawn.u, drawn.v);
    let mut places = Vec::new();
    for (i, &[a, b]) in drawn.line.iter().enumerate() {
        for k in 0..8 {
            let t = (k as f64 + 0.5) / 8.0;
            let q = [a[0] + t * (b[0] - a[0]), a[1] + t * (b[1] - a[1])];
            let mut rest = (drawn.line.iter().enumerate()).filter(|x| x.0 != i);
            // (Of a cutter's edges those with nothing of it on one side.)
            let rim = drawn.cover.as_ref().is_none_or(|cover| {
                let d = [b[0] - a[0], b[1] - a[1]];
                let long = d[0].hypot(d[1]).max(1e-300);
                let in_it = |by: f64| {
                    let p = [q[0] - by * d[1] / long, q[1] + by * d[0] / long];
                    cover.iter().any(|c| {
                        let turn = side(c[0], c[1], c[2]).signum();
                        (0..3).all(|i| turn * side(c[i], c[(i + 1) % 3], p) >= 0.0)
                    })
                };
                in_it(far) != in_it(-far)
            });
            if rim && rest.all(|x| off(*x.1, q) > 2.0 * far) {
                places.push(q);
            }
        }
    }
    #[allow(clippy::type_complexity)]
    let mut tris: Vec<Vec<([P2; 3], P3, P3)>> = vec![Vec::new(); before.face_slots()];
    for t in before.triangulate() {
        let c = t.map(|h| before.position(before.from_vertex(h)).map(|x| x as f64));
        let n = newell(&c);
        let f = before.face(t[0]).unwrap().index();
        if dot(n, w).abs() < 0.05 * dot(n, n).sqrt() {
            continue;
        }
        let (from, c) = (c[0], c.map(|c| drawn.at(c)));
        // (Turned the same way round.)
        let turn = side(c[0], c[1], c[2]) < 0.0;
        let c = if turn { [c[0], c[2], c[1]] } else { c };
        tris[f].push((c, from, unit(n)));
    }
    let deep = |c: &[P2; 3], q: P2| {
        let d = [0, 1, 2].map(|i| side(c[i], c[(i + 1) % 3], q));
        d[0].min(d[1]).min(d[2])
    };
    let all: Vec<[P2; 2]> = (after.edges().filter(|e| along[e.index()]))
        .map(|e| [0, 1].map(|k| after.position(after.from_vertex(e.halfedge(k)))))
        .map(|two| two.map(|p| drawn.at(p.map(|x| x as f64))))
        .collect();
    let mut n = 0;
    for f in before.faces() {
        let own = &tris[f.index()];
        for &(c, from, m) in own {
            // (A piece may be cut in one triangle of a bent face and not in
            // another before or behind it: it has to be near in space.)
            let slope = dot(m, w);
            for &q in places.iter().filter(|&&q| deep(&c, q) > far) {
                let p: P3 =
                    std::array::from_fn(|k| drawn.o[k] + q[0] * drawn.u[k] + q[1] * drawn.v[k]);
                let t = dot(m, sub(from, p)) / slope;
                let p: P3 = std::array::from_fn(|k| p[k] + t * w[k]);
                let near = cut[f.index()].iter().any(|&[a, b]| {
                    let two = [a, b].map(|x| drawn.at(x));
                    let d = [two[1][0] - two[0][0], two[1][1] - two[0][1]];
                    let e = [q[0] - two[0][0], q[1] - two[0][1]];
                    let t = (d[0] * e[0] + d[1] * e[1]) / (d[0] * d[0] + d[1] * d[1]).max(1e-300);
                    let t = t.clamp(0.0, 1.0);
                    let x: P3 = std::array::from_fn(|k| a[k] + t * (b[k] - a[k]) - p[k]);
                    off(two, q) <= far && dot(x, x).sqrt() <= far / slope.abs() + 2.0 * thr
                });
                // (Near a side the cut may be over there.)
                let near =
                    near || deep(&c, q) <= 2.0 * far && all.iter().any(|&two| off(two, q) <= far);
                assert!(near, "{what}: {f:?} is not cut where the line is, at {p:?}");
                n += 1;
            }
        }
    }
    n
}

/// A closed line right through a mesh stops at an open border and nowhere
/// else.
fn ends_nowhere(after: &Mesh, along: &[EdgeId], what: &str) {
    let mut free = vec![true; after.vertex_slots()];
    for e in after.edges() {
        if [0, 1].iter().any(|&k| after.face(e.halfedge(k)).is_none()) {
            for k in [0, 1] {
                free[after.from_vertex(e.halfedge(k)).index()] = false;
            }
        }
    }
    for (n, v) in ways_at(after, along).into_iter().zip(0..) {
        let p = VertId::new(v);
        assert!(
            n != 1 || !free[p.index()],
            "{what}: the line stops at {:?}",
            after.position(p)
        );
    }
}

/// The piece of the line that leads to its end `x`, if that is one edge, one
/// `before` had, and shorter than `thr`.
fn short_edge(before: &Mesh, m: &Mesh, along: &[EdgeId], x: P3, thr: f64) -> Option<[P3; 2]> {
    let ways = ways_at(m, along);
    let e = along.iter().find(|e| {
        let two = [0, 1].map(|k| m.from_vertex(e.halfedge(k)));
        (0..2).any(|k| {
            let at = m.position(two[k]).map(|x| x as f64);
            at == x && ways[two[k].index()] == 1 && ways[two[1 - k].index()] != 2
        })
    })?;
    let [a, b] = places(m, &[*e])[0];
    if from_edge(a, [b; 2]) >= thr {
        return None;
    }
    let had: Vec<EdgeId> = before.edges().collect();
    let had = places(before, &had).contains(&[a, b]) || places(before, &had).contains(&[b, a]);
    had.then_some([a, b])
}

/// How many edges of the line each vertex has.
fn ways_at(m: &Mesh, along: &[EdgeId]) -> Vec<usize> {
    let mut n = vec![0; m.vertex_slots()];
    for e in along {
        for k in [0, 1] {
            n[m.from_vertex(e.halfedge(k)).index()] += 1;
        }
    }
    n
}

/// How far `q` is from a side.
fn off([a, b]: [P2; 2], q: P2) -> f64 {
    let d = [b[0] - a[0], b[1] - a[1]];
    let e = [q[0] - a[0], q[1] - a[1]];
    let t = (d[0] * e[0] + d[1] * e[1]) / (d[0] * d[0] + d[1] * d[1]).max(1e-300);
    let t = t.clamp(0.0, 1.0);
    (e[0] - t * d[0]).hypot(e[1] - t * d[1])
}

/// How far `p` is from the segment `a`-`b`.
pub fn from_edge(p: P3, [a, b]: [P3; 2]) -> f64 {
    let (d, e, t) = (sub(b, a), sub(p, a), nearest(p, [a, b]));
    let x: P3 = std::array::from_fn(|k| e[k] - t * d[k]);
    dot(x, x).sqrt()
}

/// Where the edges are, end to end.
pub fn places(m: &Mesh, es: &[EdgeId]) -> Vec<[P3; 2]> {
    let at = |h| m.position(m.from_vertex(h)).map(|x| x as f64);
    es.iter()
        .map(|e| [at(e.halfedge(0)), at(e.halfedge(1))])
        .collect()
}

/// How far at most the edges `a` are from the edges `b`, at five places each.
#[allow(dead_code)]
pub fn away_from(a: &[[P3; 2]], b: &[[P3; 2]]) -> f64 {
    let place = |[p, q]: [P3; 2], t: f64| std::array::from_fn(|k| p[k] + t * (q[k] - p[k]));
    let from = |p| (b.iter()).fold(f64::INFINITY, |m: f64, &e| m.min(from_edge(p, e)));
    (a.iter())
        .flat_map(|&e| [0.1, 0.3, 0.5, 0.7, 0.9].map(|t| from(place(e, t))))
        .fold(0.0, f64::max)
}

thread_local! {
    /// Whether the cut being made is the one of [`again`]: the tests' faults
    /// are for the other.
    pub static ALONE: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    /// Whether [`again`] prints its cut.
    #[allow(dead_code)]
    pub static SHOW: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// The triangles with the faces they are of.
fn tris(m: &Mesh) -> Vec<(FaceId, [P3; 3])> {
    let at = |h| m.position(m.from_vertex(h)).map(|x| x as f64);
    (m.triangulate().iter())
        .map(|t| (m.face(t[0]).unwrap(), t.map(at)))
        .collect()
}

/// The least width of a flat outline: across a line through two of its
/// corners, as of all directions the narrowest is along one of those.
fn narrowest(p: &[P3]) -> f64 {
    let n = unit(newell(p));
    let mut least = f64::INFINITY;
    for a in p {
        for b in p {
            let over = cross(n, sub(*b, *a));
            let long = dot(over, over).sqrt();
            if long > 0.0 {
                let at = p.iter().map(|&q| dot(sub(q, *a), over) / long);
                let (lo, hi) = at.fold((0.0f64, 0.0f64), |m, x| (m.0.min(x), m.1.max(x)));
                least = least.min(hi - lo);
            }
        }
    }
    // (One without area has no direction: it is as narrow as can be.)
    if least.is_finite() {
        least
    } else {
        0.0
    }
}

/// The same mesh with its vertices and faces numbered the other way round, and
/// every face starting at any corner, by chance. Those that are not flat, up to
/// `play`, start where they did, as other triangles make another shape of
/// them. Counts the faces in `turns`: those free to start at another corner,
/// and those not flat.
fn renumbered(m: &Mesh, play: f64, turns: &mut [usize; 2]) -> Option<Mesh> {
    let mut vs: Vec<VertId> = m.vertices().collect();
    vs.reverse();
    let mut to = vec![0; m.vertex_slots()];
    for (v, i) in vs.iter().zip(0..) {
        to[v.index()] = i;
    }
    let mut fs: Vec<FaceId> = m.faces().collect();
    fs.reverse();
    let p: Vec<Point3> = vs.iter().map(|&v| m.position(v)).collect();
    let mut faces: Vec<Vec<u32>> = (fs.iter())
        .map(|&f| m.face_vertices(f).map(|v| to[v.index()]).collect())
        .collect();
    let chance =
        (p.iter().flatten()).fold(p.len() as u64, |n, x| n.rotate_left(5) ^ x.to_bits() as u64);
    for (i, f) in fs.iter().enumerate() {
        if bent(&face(m, *f)) > play {
            turns[1] += 1;
            continue;
        }
        turns[0] += 1;
        let any = (chance ^ i as u64).wrapping_mul(0x9e37_79b9_7f4a_7c15);
        let by = (any >> 33) as usize % faces[i].len();
        faces[i].rotate_left(by);
    }
    let mut out = Mesh::from_polygons(&p, &faces).ok()?;
    if out.face_slots() != fs.len() {
        return None;
    }
    let of = fs.iter().map(|f| f.index() as i32).collect();
    out.set_attr(AttrDomain::Face, "part_of", AttrData::I32(of))
        .unwrap();
    Some(out)
}

/// Where what of `line` hangs together with its place nearest to `x` leaves the
/// ball round `x` of twice `far`: two lines leave it at the same places, up to
/// `far`, if one goes no farther than the other.
fn leaves(x: P3, line: &[[P3; 2]], far: f64) -> Vec<P3> {
    let r = 2.0 * far;
    let mut near: Vec<[P3; 2]> = line.iter().copied().collect();
    near.retain(|&e| from_edge(x, e) <= r);
    let first =
        (0..near.len()).min_by(|&a, &b| from_edge(x, near[a]).total_cmp(&from_edge(x, near[b])));
    let mut own: Vec<[P3; 2]> = first.map(|i| near.swap_remove(i)).into_iter().collect();
    let (mut out, mut k) = (Vec::new(), 0);
    while k < own.len() {
        let [p, q] = own[k];
        let in_it = [p, q].map(|p| from_edge(x, [p; 2]) <= r);
        let joined = |e: &[P3; 2]| (0..2).any(|k| in_it[k] && e.contains(&[p, q][k]));
        let (more, rest): (Vec<_>, Vec<_>) = near.into_iter().partition(joined);
        (own, near) = ([own, more].concat(), rest);
        let (d, e) = (sub(q, p), sub(p, x));
        let (a, b) = (dot(d, d).max(1e-300), dot(d, e));
        let root = b * b - a * (dot(e, e) - r * r);
        for s in [-1.0, 1.0] {
            let t = (s * root.max(0.0).sqrt() - b) / a;
            if root > 0.0 && (0.0..=1.0).contains(&t) {
                out.push(std::array::from_fn(|k| p[k] + t * d[k]));
            }
        }
        k += 1;
    }
    out
}

/// The same `cut` of the mesh numbered the other way round comes out the
/// same: the line within `far` all along, its loose ends, and in every face
/// how much of it is inside. So what is lost, moved
/// or taken for the other side in one of them shows, whatever the reason; a
/// fault that both have does not. Parts thinner than the margin may be there in
/// one alone: see [`Seen::slivers`]. Returns the place in [`Seen::again`], or
/// what is not the same.
///
/// What is let pass all the same is counted in [`Seen::let_pass`].
#[allow(clippy::too_many_arguments)]
fn again(
    before: &Mesh,
    after: &Mesh,
    r: &KnifeResult,
    cut: &dyn Fn(&mut Mesh) -> Result<KnifeResult, KnifeError>,
    [far, thr]: [f64; 2],
    meet: &dyn Fn(P3) -> bool,
    what: &str,
    seen: &mut Seen,
) -> Result<usize, String> {
    // (Twice the margin is some ten snapping distances: this is one in ten.)
    let Some(mut m) = renumbered(before, 0.01 * far, &mut seen.turns) else {
        return Ok(2);
    };
    ALONE.set(true);
    let s = cut(&mut m);
    ALONE.set(false);
    let s = s.map_err(|e| format!("{what}: numbered otherwise it is refused: {e:?}"))?;
    if SHOW.get() {
        println!("SHOW otherwise doubled {} trimmed {}", s.doubled, s.trimmed);
        for [a, b] in places(&m, &s.cut_edges) {
            println!("SHOW other {a:?} {b:?}");
        }
    }
    if r.unsure + s.unsure > 0 {
        return Ok(1);
    }
    let lines = [places(after, &r.cut_edges), places(&m, &s.cut_edges)];
    let met = |want: fn(usize) -> bool| {
        [(after, r), (&m, &s)].map(|(m, r)| -> Vec<P3> {
            let all = ways_at(m, &r.cut_edges).into_iter().zip(0..);
            all.filter(|x| want(x.0))
                .map(|x| m.position(VertId::new(x.1)).map(|x| x as f64))
                .collect()
        })
    };
    let (ends, forks) = (met(|n| n == 1), met(|n| n > 2));
    let mut passed = [false; 3];
    // What is let pass of the line: it may stop beside that, too.
    let mut only: Vec<[P3; 2]> = Vec::new();
    let names = ["it", "the same cut numbered otherwise"];
    for (a, b) in [(0, 1), (1, 0)] {
        let who = names[a];
        let spots = |[p, q]: [P3; 2]| {
            [0.1, 0.3, 0.5, 0.7, 0.9]
                .map(|t| -> P3 { std::array::from_fn(|k| p[k] + t * (q[k] - p[k])) })
        };
        let missed = |x: &P3| !lines[b].iter().any(|&e| from_edge(*x, e) <= far);
        // (Another piece of the line has a point abreast, within the margin.)
        let twice = |x: P3, i: usize| {
            (lines[a].iter().enumerate()).any(|(k, &e)| {
                let t = nearest(x, e);
                k != i && t > 0.0 && t < 1.0 && from_edge(x, e) <= 0.5 * far
            })
        };
        let says = [r.doubled, s.doubled][b] > 0;
        for (i, &e) in lines[a].iter().enumerate() {
            let all: Vec<P3> = spots(e).into_iter().filter(missed).collect();
            if all.is_empty() {
                continue;
            }
            if says && all.iter().all(|&x| twice(x, i)) {
                passed[1] = true;
                only.push(e);
            } else {
                return Err(format!("{what}: only {who} cuts at {:?}", all[0]));
            }
        }
    }
    for (a, b) in [(0, 1), (1, 0)] {
        let who = names[a];
        // (Not so as near as that to where others of its pieces meet: it may
        // be on them in one and stop beside them in the other. Nor where two
        // stretches of what was drawn come together, as at every drawn point:
        // they may be one piece for a while in one, with its end there, and
        // two in the other. Then the other line is there, too, and both leave
        // the place the same ways.)
        for &x in &ends[a] {
            let mut near = ends[b].iter().chain(&forks[b]);
            let near = near.any(|&y| from_edge(x, [y; 2]) <= far);
            if near || only.iter().any(|&e| from_edge(x, e) <= far) {
                continue;
            }
            // (Nor at an edge the mesh had, shorter than the snapping distance,
            // that one line takes in and the other, as near, does not.)
            if short_edge(before, [after, &m][a], &[r, &s][a].cut_edges, x, thr).is_some_and(|e| {
                let near = |p: &P3| lines[b].iter().any(|&o| from_edge(*p, o) <= thr);
                e.iter().all(near)
            }) {
                passed[2] = true;
                continue;
            }
            let there = lines[b].iter().any(|&e| from_edge(x, e) <= 0.5 * far);
            let [own, other] = [a, b].map(|k| leaves(x, &lines[k], far));
            let more = |y: &P3| own.iter().all(|&z| from_edge(z, [*y; 2]) > far);
            if !there || !meet(x) || other.iter().any(more) {
                return Err(format!("{what}: only {who} stops at {x:?}"));
            }
            passed[0] = true;
        }
    }
    // What is inside of every face, as an area vector, and how much of the
    // line is in it: that alone may be off, all along, and round its ends.
    let inner = [(after, r), (&m, &s)].map(|(m, r)| {
        let mut all = vec![([0.0; 3], 0.0); before.face_slots()];
        let of = m.attr(AttrDomain::Face, "part_of").unwrap();
        let of = of.as_i32().unwrap();
        for f in m.faces() {
            let p = face(m, f);
            let own = &mut all[of[f.index()] as usize];
            for h in m.face_halfedges(f) {
                if r.cut_edges
                    .binary_search(&EdgeId::new(h.index() as u32 / 2))
                    .is_ok()
                {
                    let [a, b] = places(m, &[EdgeId::new(h.index() as u32 / 2)])[0];
                    // (Two parts of the face have those inside it.)
                    let other = m.face(m.twin(h)).map(|g| of[g.index()]);
                    let one = other != Some(of[f.index()]);
                    own.1 += [0.5, 1.0][usize::from(one)] * from_edge(a, [b; 2]);
                }
            }
            if r.inside.binary_search(&f).is_ok() {
                let n = newell(&p);
                own.0 = std::array::from_fn(|k| own.0[k] + n[k]);
            }
        }
        all
    });
    // How much differs of a face, and how much may. (Newell's vector is twice
    // the area.)
    let apart = |f: &FaceId| {
        let [(a, l), (b, o)] = [&inner[0], &inner[1]].map(|x| x[f.index()]);
        let d = sub(a, b);
        dot(d, d).sqrt() > 2.0 * far * (l.max(o) + 2.0 * far)
    };
    if let Some(f) = before.faces().find(apart) {
        return Err(format!(
            "{what}: numbered otherwise another part of {f:?} is inside"
        ));
    }
    for (n, passed) in seen.let_pass.iter_mut().zip(passed) {
        *n += usize::from(passed);
    }
    // Faces in more parts in one of the two: are so many narrower than the
    // margin there? Parts the line does not part count as one: an edge between
    // them is there so that no face meets a corner twice, or joins a loose end
    // to the outline, and where it runs hangs on the triangles.
    let parts = [(after, r), (&m, &s)].map(|(m, r)| {
        let of = m.attr(AttrDomain::Face, "part_of").unwrap();
        let of = of.as_i32().unwrap();
        let mut one: Vec<usize> = (0..m.face_slots()).collect();
        fn top(one: &[usize], mut x: usize) -> usize {
            while one[x] != x {
                x = one[x];
            }
            x
        }
        for e in m.edges().filter(|e| r.cut_edges.binary_search(e).is_err()) {
            let two = [0, 1].map(|k| m.face(e.halfedge(k)).map(FaceId::index));
            if let [Some(a), Some(b)] = two {
                if of[a] == of[b] {
                    let (a, b) = (top(&one, a), top(&one, b));
                    one[a] = b;
                }
            }
        }
        // Per face the parts, and what each consists of.
        let mut all: Vec<Vec<Vec<FaceId>>> = vec![Vec::new(); before.face_slots()];
        let mut at = vec![None; m.face_slots()];
        for f in m.faces() {
            let own = &mut all[of[f.index()] as usize];
            let k = *at[top(&one, f.index())].get_or_insert_with(|| {
                own.push(Vec::new());
                own.len() - 1
            });
            own[k].push(f);
        }
        all
    });
    if parts[0]
        .iter()
        .zip(&parts[1])
        .all(|(a, b)| a.len() == b.len())
    {
        seen.slivers[3] += usize::from(after.num_faces() != m.num_faces());
    }
    let (mut more, mut wide) = (0, false);
    for (a, b) in parts[0].iter().zip(&parts[1]) {
        let by = a.len().abs_diff(b.len());
        let (m, own) = if a.len() > b.len() {
            (after, a)
        } else {
            (&m, b)
        };
        let slim = |f: &FaceId| narrowest(&face(m, *f)) <= 0.5 * far;
        let thin = |part: &&Vec<FaceId>| part.iter().all(slim);
        more += by;
        wide |= by > 0 && own.iter().filter(thin).count() < by;
    }
    if more > 0 {
        seen.slivers[usize::from(wide)] += 1;
        seen.slivers[2] += more;
    }
    if wide {
        seen.other_parts.push(what.to_string());
    }
    Ok(0)
}

/// Every edge named is there and named once, and a new one has another part
/// of the face on each side.
fn named(before: &Mesh, after: &Mesh, r: &KnifeResult, what: &str) {
    let along = &r.cut_edges;
    for &v in &r.new_vertices {
        assert!(after.is_vertex_alive(v), "{what}: {v:?} is not there");
    }
    for &f in &r.inside {
        assert!(after.is_face_alive(f), "{what}: {f:?} is not there");
    }
    let of = after.attr(AttrDomain::Face, "part_of").unwrap();
    let of = of.as_i32().unwrap();
    for (k, e) in along.iter().enumerate() {
        assert!(k == 0 || along[k - 1] < *e, "{what}: {e:?} is named twice");
        let there =
            e.index() * 2 < after.halfedge_slots() && after.is_halfedge_alive(e.halfedge(0));
        assert!(there, "{what}: {e:?} is named and not there");
        let two = [0, 1].map(|k| after.face(e.halfedge(k)));
        if two[0] == two[1] {
            // (Only an edge the old face had on both sides itself.)
            let f = two[0].expect("a face beside it");
            let vs: Vec<VertId> = before
                .face_vertices(FaceId::new(of[f.index()] as u32))
                .collect();
            let twice = (1..vs.len()).any(|i| vs[..i].contains(&vs[i]));
            assert!(twice, "{what}: {e:?} has {f:?} on both sides");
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

/// Whether the parts of the faces are on the same side of the drawn outline
/// all over, and `inside` says on which: a piece of the line that parts
/// something cannot be missing then, whatever the cut says of it; one it goes
/// there and back has the same on both sides.
///
/// The points asked are ones of the part in its own plane, however the viewer
/// sees that. They are asked if farther from the line than the cut may move
/// it, and twice what the face is bent: so much its border, and so much the
/// point, may be off where they are in its plane.
#[allow(clippy::too_many_arguments)]
fn sides(
    before: &Mesh,
    after: &Mesh,
    drawn: &Drawn,
    thr: f64,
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
        let mut left = 1;
        let mut found = [false; 2];
        for c in tris[f.index()].iter() {
            for s in [
                [1.0, 1.0, 1.0],
                [8.0, 1.0, 1.0],
                [1.0, 8.0, 1.0],
                [1.0, 1.0, 8.0],
                [4.5, 4.5, 1.0],
                [1.0, 4.5, 4.5],
                [4.5, 1.0, 4.5],
                // (Those the cut itself looks at.)
                [8.0, 2.0, 2.0],
                [2.0, 8.0, 2.0],
                [2.0, 2.0, 8.0],
                [6.0, 5.0, 1.0],
                [1.0, 6.0, 5.0],
                [5.0, 1.0, 6.0],
            ] {
                let all: f64 = s.iter().sum();
                let p = std::array::from_fn(|k| (0..3).map(|i| s[i] * c[i][k]).sum::<f64>() / all);
                if !odd(&own, flat(p)) {
                    continue;
                }
                left = 2;
                let q = drawn.at(p);
                if drawn.off(q) <= far {
                    continue;
                }
                found[usize::from(drawn.holds(q))] = true;
                assert!(
                    !(found[0] && found[1]),
                    "{what}: {f:?} is on both sides of the line at {p:?}"
                );
            }
        }
        if found[0] != found[1] {
            let (said, is_in) = (inside.binary_search(&f).is_ok(), found[1]);
            assert!(
                said == is_in,
                "{what}: {f:?} is inside: {is_in}, not {said}"
            );
        }
        if parts[o] > 1 {
            let why = match found {
                [false, false] => left,
                _ => 0,
            };
            seen.asked[0][why] += 1;
            if why > 0 {
                seen.unasked.push((seen.cuts, f, why));
            }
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
    from_edge(p, [foot(p, c); 2])
}

/// The point of the triangle `c` nearest to `p`.
fn foot(p: P3, c: [P3; 3]) -> P3 {
    let n = cross(sub(c[1], c[0]), sub(c[2], c[0]));
    let within = (0..3).all(|i| {
        let (a, b) = (c[i], c[(i + 1) % 3]);
        dot(cross(sub(b, a), sub(p, a)), n) >= 0.0
    });
    if within && dot(n, n) > 0.0 {
        let t = dot(sub(p, c[0]), n) / dot(n, n);
        return std::array::from_fn(|k| p[k] - t * n[k]);
    }
    let all = (0..3).map(|i| -> P3 {
        let (a, b) = (c[i], c[(i + 1) % 3]);
        let t = nearest(p, [a, b]);
        std::array::from_fn(|k| a[k] + t * (b[k] - a[k]))
    });
    let off = |q: &P3| from_edge(p, [*q; 2]);
    let least = all.min_by(|a, b| off(a).total_cmp(&off(b)));
    least.expect("three sides")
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
    reversed: &[bool],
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
                lies(p, got.map(|x| x as f64), c, w, 0.5 * round)
            });
            assert!(fits, "{what}: {f:?} at {p:?} has UV {got:?}: {old:?}");
        }
        seen.reversed += usize::from(reversed[f.index()]);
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
            // (Two ways cross by what each of them may be off.)
            assert!(
                x <= 2.0 * play,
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

/// Whether the mesh is far from the origin for its size, as the knife's
/// commands say with every cut: the step from one number to the next is an
/// eighth of the snapping distance or more, and that is over a thousandth of
/// the size. (A large threshold given alone is not.)
fn coarse(m: &Mesh, threshold: Option<f32>) -> bool {
    let size = m.bounding_box().unwrap().size();
    let size = size.into_iter().fold(0.0f32, f32::max) as f64;
    let (thr, round) = snap(m, threshold);
    let coarse = thr > 1e-3 * size && thr <= 2.0 * round;
    #[cfg(all(test, feature = "command"))]
    {
        let said = crate::ops::knife_is_coarse(m, threshold);
        assert_eq!(coarse, said.is_some_and(|x| x.0));
    }
    coarse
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
    let slack = far / high.max(1e-300) + 1e-6;
    if slack >= 0.05 {
        // A triangle hardly wider than that is a line, its longest side: `p`
        // is on it, with the UV of that place, but for how far the third
        // corner's is from what the side has beside it.
        let (i, l) = (0..3).fold((0, -1.0), |m, i| {
            let e = sub(c[(i + 1) % 3], c[i]);
            let l = dot(e, e).sqrt();
            if l > m.1 {
                (i, l)
            } else {
                m
            }
        });
        let (j, o) = ((i + 1) % 3, (i + 2) % 3);
        let e = [c[i], c[j]];
        let (t, s) = (nearest(p, e), nearest(c[o], e));
        return from_edge(p, e) <= high + 2.0 * far
            && (0..2).all(|k| {
                let d = w[j][k] - w[i][k];
                let off = (w[o][k] - w[i][k] - s * d).abs();
                let top = w.iter().fold(0.0f64, |m, w| m.max(w[k].abs()));
                let play = 4.0 * far / l.max(far) * d.abs() + off + 1e-5 * top;
                (w[i][k] + t * d - uv[k]).abs() <= play
            });
    }
    let (y, z) = (dot(cross(q, b), n) / nn, dot(cross(a, q), n) / nn);
    let s = [1.0 - y - z, y, z];
    dot(q, n).abs() <= far * nn.sqrt()
        && s.iter().all(|&x| x >= -slack)
        && (0..2).all(|k| {
            let x: f64 = (0..3).map(|i| s[i] * w[i][k]).sum();
            let top = w.iter().fold(0.0f64, |m, w| m.max(w[k].abs()));
            // (So much it changes within `far`.)
            let [d, e] = [w[1][k] - w[0][k], w[2][k] - w[0][k]];
            let (f, g) = (cross(b, n), cross(n, a));
            let rise: P3 = std::array::from_fn(|i| (d * f[i] + e * g[i]) / nn);
            // (And as shares below nothing are taken for nothing.)
            let out: f64 = s.iter().map(|x| (-x).max(0.0)).sum();
            let wide = d.abs().max(e.abs()).max((d - e).abs());
            (x - uv[k]).abs() <= 4.0 * far * dot(rise, rise).sqrt() + 2.0 * out * wide + 1e-5 * top
        })
}
