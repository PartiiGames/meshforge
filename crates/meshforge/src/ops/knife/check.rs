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
    /// By [`Kind`].
    pub kinds: [usize; 4],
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
    /// Closed lines over the surface with the inside on one side of them,
    /// looked at all along; not looked at, as they run along an edge more
    /// than once; and as they do so inside a face.
    pub parted: [usize; 3],
    /// Edges of closed lines over the surface held against each step of the
    /// line cut by itself, and edges of lines in a plane or along a direction
    /// against the one piece drawn there.
    pub counted: usize,
    pub beside: usize,
    /// Places beside drawn outlines asked for the side of the part they are
    /// in.
    pub probed: usize,
    /// Pieces no longer than the margin that hang on closed lines right
    /// through by one end.
    pub spurs: usize,
    /// Places of single steps of lines over the surface found cut.
    pub whole: usize,
    /// Edges of such lines not held against what was drawn, in faces with a
    /// triangle the wrong way round.
    pub folded_line: usize,
    /// Lines over the surface with an end that was to stay or go on and was
    /// cut back.
    pub cut_back: usize,
    /// Parts not asked for their side: in which cut, and why (by the place
    /// in `asked`).
    pub unasked: Vec<(usize, FaceId, usize)>,
    /// Cuts whose edges along the line were held against what was drawn.
    pub strayed: usize,
    /// Places on drawn lines found cut.
    pub covered: usize,
    /// Cuts over the surface looked at for gaps.
    pub joined: usize,
    /// Cuts of closed lines right through closed meshes that left out pieces
    /// the line takes there and back, each hanging on the rest by one end.
    pub doubled: usize,
    /// Of the cuts, those over the surface.
    pub surface: usize,
    /// Cuts that left out loose pieces no longer than the snapping distance.
    pub stubs: usize,
    /// Cuts where the knife said it could not tell how the line goes on, in
    /// all and in those in `near`.
    pub unsure: [usize; 2],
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
    /// The parts not asked for their side in the cut looked at now.
    fn unasked_now(&self) -> Vec<FaceId> {
        let own = self.unasked.iter().filter(|x| x.0 == self.cuts);
        own.map(|x| x.1).collect()
    }

    #[allow(dead_code)] // (The fuzz target takes one input at a time.)
    pub fn add(&mut self, o: &Seen) {
        self.cuts += o.cuts;
        for (n, o) in self.kinds.iter_mut().zip(o.kinds) {
            *n += o;
        }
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
        self.counted += o.counted;
        self.beside += o.beside;
        self.probed += o.probed;
        self.whole += o.whole;
        self.spurs += o.spurs;
        self.folded_line += o.folded_line;
        self.cut_back += o.cut_back;
        for (n, o) in self.parted.iter_mut().zip(o.parted) {
            *n += o;
        }
        self.strayed += o.strayed;
        self.covered += o.covered;
        self.joined += o.joined;
        self.doubled += o.doubled;
        self.surface += o.surface;
        self.stubs += o.stubs;
        self.unsure[0] += o.unsure[0];
        self.unsure[1] += o.unsure[1];
        self.reversed += o.reversed;
        self.moved_much += o.moved_much;
        for (n, o) in self.moved.iter_mut().zip(&o.moved) {
            n.0.extend_from_slice(&o.0);
        }
    }
}

/// The kinds of cut, each looked at by itself.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Kind {
    /// A closed line or a cutter's outline, right through.
    Through,
    /// A line over the surface.
    Surface,
    /// A closed line or a cutter's outline, what is in sight.
    Sight,
    /// An open line along a direction.
    Open,
}

impl Kind {
    #[allow(dead_code)]
    pub const ALL: [Kind; 4] = [Kind::Through, Kind::Surface, Kind::Sight, Kind::Open];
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
    /// 0 over the surface, 1 projected, 2 by a cutter's outline.
    pub kind: usize,
    pub through: bool,
    pub closed: bool,
    /// Of ordinary size, near the origin.
    pub near: bool,
}

/// The same with `spoil` at work on the mesh and the result after each cut.
pub fn run_with(data: &[u8], spoil: &mut dyn FnMut(&Before, &mut Mesh, &mut KnifeResult)) -> Seen {
    run_only(data, None, spoil)
}

/// The same with cuts of the kind `only` alone.
pub fn run_only(
    data: &[u8],
    only: Option<Kind>,
    spoil: &mut dyn FnMut(&Before, &mut Mesh, &mut KnifeResult),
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
        let back = b.bool() && only != Some(Kind::Open);
        let ends = [KnifeEnds::Trim, KnifeEnds::Extend, KnifeEnds::Join][b.u8() as usize % 3];
        let threshold = b.bool().then(|| s * b.step(0.0, 0.01));
        let direction = match flat {
            true => [0.0, 0.0, -1.0],
            false => std::array::from_fn(|_| b.step(-1.0, 1.0)),
        };
        let o = KnifeProjectOptions {
            direction,
            through: match (b.bool(), only) {
                (_, Some(Kind::Through)) => true,
                (_, Some(Kind::Sight)) => false,
                (x, _) => x,
            },
            closed: back,
            ends,
            threshold,
        };
        let over = KnifeOptions {
            closed: back,
            ends,
            threshold,
        };
        let kind = match (b.u8(), only) {
            (k, None) => k % 3,
            (_, Some(Kind::Surface)) => 0,
            (_, Some(Kind::Open)) => 1,
            // (A line that is not closed is none of these.)
            (k, _) if back => 1 + k % 2,
            _ => 2,
        };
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
        // At ordinary sizes near the origin.
        let near = far <= 100.0 && (0.1..=10.0).contains(&s);
        let shut = back || kind == 2;
        let was = Before {
            mesh: &before,
            thr,
            kind: kind as usize,
            through: kind > 0 && o.through,
            closed: shut,
            near,
        };
        spoil(&was, &mut m, &mut r);
        seen.cuts += 1;
        let which = match (kind, shut, o.through) {
            (0, ..) => Kind::Surface,
            (_, false, _) => Kind::Open,
            (_, _, true) => Kind::Through,
            _ => Kind::Sight,
        };
        seen.kinds[which as usize] += 1;
        let (f, most) = (m.num_faces() as u64, most.expect("predicted"));
        assert!(f == most, "{what}: {f} faces, {most} predicted");
        seen.surface += usize::from(kind == 0);
        named(&before, &m, &r, &what);
        let mut along = vec![false; m.halfedge_slots() / 2];
        for e in &r.cut_edges {
            along[e.index()] = true;
        }
        let mut thin = [false; 6];
        let own = usize::from(threshold.is_none());
        let wrong = reversed(&before);
        let far = near.then_some(s as f64);
        kept(
            &before, &m, from, threshold, &along, &wrong, far, &mut thin, &mut seen, &what,
        );
        if kind > 0 {
            let drawn = Drawn::new(direction, &pts, back, cutter.as_ref());
            // (A loose end carried on leaves the line.)
            if shut && o.through || ends != KnifeEnds::Extend {
                strays(&m, &r.cut_edges, &drawn, thr, &what);
                seen.strayed += 1;
            }
            if kind == 1 && o.through {
                let ends = [pts[0], pts[n - 1]].map(|p| drawn.at(p.map(|x| x as f64)));
                let ends = if back { &[][..] } else { &ends[..] };
                seen.covered += covered(&before, &m, &along, &drawn, ends, thr, &wrong, &what);
            }
            if kind == 2 && o.through {
                seen.covered += covered(&before, &m, &along, &drawn, &[], thr, &wrong, &what);
            }
            if shut && o.through {
                seen.spurs += ends_nowhere(&m, &r.cut_edges, &drawn, thr, &what);
                seen.probed += probed(&before, &m, &drawn, &r.inside, thr, &wrong, &what);
            }
            if shut {
                sides(
                    &before, &m, &drawn, o.through, thr, &wrong, &r.inside, near, false, &mut seen,
                    &what,
                );
            }
        } else {
            let two = [pts[0], pts[n - 1]].map(|p| p.map(|x| x as f64));
            let folded: Vec<usize> = (0..wrong.len()).filter(|&f| wrong[f]).collect();
            let what = format!("{what} (reversed triangles in {folded:?})");
            seen.cut_back += usize::from(ends_kept(&over) && r.trimmed > 0);
            let alone = steps(&before, &pts, back, threshold);
            joined(
                &before,
                &m,
                &r,
                &alone,
                &pts,
                back,
                // (An end cut back is not at its point.)
                ends_kept(&over) && r.trimmed + r.stubs + r.doubled == 0,
                thr,
                &what,
            );
            seen.joined += 1;
            let cut = !back && (!ends_kept(&over) || r.trimmed > 0);
            seen.whole += whole(
                &before,
                &m,
                &r.cut_edges,
                &alone,
                cut.then_some(two),
                r.doubled > 0,
                !back && ends == KnifeEnds::Extend,
                thr,
                &what,
            );
            if back {
                seen.counted += counted(&before, &m, &r, &alone, thr, &what);
            }
            if flat {
                // Over a flat rectangle the way from point to point is
                // straight, from what of it is nearest to each: known without
                // the walk.
                let box_ = before.bounding_box().unwrap();
                let on = |p: &Point3| std::array::from_fn(|k| p[k].clamp(box_.min[k], box_.max[k]));
                let on: Vec<Point3> = pts.iter().map(on).collect();
                let drawn = Drawn::new([0.0, 0.0, -1.0], &on, back, None);
                if ends != KnifeEnds::Extend || back {
                    // (The way over a face with a triangle the wrong way
                    // round folds back there: `triangulate` is at fault.)
                    let of = m.attr(AttrDomain::Face, "part_of").unwrap();
                    let of = of.as_i32().unwrap();
                    let folded = |e: &EdgeId| {
                        let mut own = [0, 1].iter().filter_map(|&k| m.face(e.halfedge(k)));
                        own.all(|f| wrong[of[f.index()] as usize])
                    };
                    let (skip, asked): (Vec<EdgeId>, _) =
                        r.cut_edges.iter().partition(|e| folded(e));
                    seen.folded_line += skip.len();
                    strays(&m, &asked, &drawn, thr, &what);
                    seen.strayed += 1;
                }
                let ends = [on[0], on[n - 1]].map(|p| drawn.at(p.map(|x| x as f64)));
                let ends = if back { &[][..] } else { &ends[..] };
                seen.covered += covered(&before, &m, &along, &drawn, ends, thr, &wrong, &what);
                if back {
                    sides(
                        &before, &m, &drawn, true, thr, &wrong, &r.inside, near, true, &mut seen,
                        &what,
                    );
                    // (Either side can be the inside, but the smaller is.)
                    let area = |f: FaceId| dot(newell(&face(&m, f)), newell(&face(&m, f))).sqrt();
                    seen.beside += beside(
                        &before,
                        &m,
                        &r.cut_edges,
                        &drawn,
                        &r.inside,
                        thr,
                        &wrong,
                        &seen.unasked_now(),
                        &what,
                    );
                    let own: f64 = r.inside.iter().map(|&f| area(f)).sum();
                    let all: f64 = m.faces().map(area).sum();
                    assert!(own <= 0.501 * all, "{what}: inside is the larger side");
                }
            }
        }
        if kind == 1 && shut && o.through {
            let drawn = Drawn::new(direction, &pts, back, cutter.as_ref());
            seen.beside += beside(
                &before,
                &m,
                &r.cut_edges,
                &drawn,
                &r.inside,
                thr,
                &wrong,
                &seen.unasked_now(),
                &what,
            );
        }
        if shut && (kind == 0 || o.through) {
            bounded(&m, &r.cut_edges, &r.inside, &what);
        }
        if kind == 0 && back {
            let why = match r.doubled {
                0 => 1 - usize::from(parted(&m, &r.cut_edges, &r.inside, &what)),
                _ => 2,
            };
            seen.parted[why] += 1;
        }
        // A closed line right through a mesh ends nowhere but at an open
        // border, and one over the surface nowhere at all.
        let ends = shut && (kind == 0 || o.through);
        seen.doubled += usize::from(ends && r.doubled > 0);
        seen.stubs += usize::from(r.stubs > 0);
        seen.unsure[0] += usize::from(r.unsure > 0);
        seen.unsure[1] += usize::from(r.unsure > 0 && near);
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
    /// What rounding may be out by, asking on which side of a line a point is.
    hair: f64,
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
        // 5.72 in all. (Three points in a row on one edge add 0.5 and so on.)
        // A cutter's outline adds 2, 7.72 in all, before any of this:
        //   0    where its pieces cross is worked out exactly (`border`, on
        //        a grid of 2^-26 of its size, far below the rest);
        //   1    points where they cross become one with another this near
        //        (the second `weld`; the first is counted above);
        //   1    it is led over its own points beside it, so that what it
        //        goes there and back cancels (`cancel`).
        // Over the surface the steps are those above, but that the first is
        // where the walk takes a point for a corner or side beside it.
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
/// near another piece (there and back may be left out), faces seen nearly
/// edge-on, and those with an end of the line. Returns how many were.
#[allow(clippy::too_many_arguments)]
fn covered(
    before: &Mesh,
    after: &Mesh,
    along: &[bool],
    drawn: &Drawn,
    ends: &[P2],
    thr: f64,
    wrong: &[bool],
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
        if wrong[f] || dot(n, w).abs() < 0.05 * dot(n, n).sqrt() {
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
    let mut n = 0;
    for f in before.faces() {
        let own = &tris[f.index()];
        if ends
            .iter()
            .any(|&q| own.iter().any(|c| deep(&c.0, q) > -2.0 * far))
        {
            continue;
        }
        for &(c, from, m) in own {
            // (A piece may be cut in one triangle of a bent face and not in
            // another before or behind it: it has to be near in space.)
            let slope = dot(m, w);
            for &q in places.iter().filter(|&&q| deep(&c, q) > 2.0 * far) {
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
                assert!(near, "{what}: {f:?} is not cut where the line is, at {p:?}");
                n += 1;
            }
        }
    }
    n
}

/// Beside every piece of a closed outline right through the mesh, farther from
/// all of it than the cut may be off: the part there is on that side. So every
/// ring of the outline with that much room in it is cut, however small it is
/// against the face, whose parts [`sides`] asks in a few places each. Not
/// looked at: bent faces and those seen nearly edge-on. Returns how many
/// places were asked.
fn probed(
    before: &Mesh,
    after: &Mesh,
    drawn: &Drawn,
    inside: &[FaceId],
    thr: f64,
    wrong: &[bool],
    what: &str,
) -> usize {
    let far = drawn.far * thr;
    let of = after.attr(AttrDomain::Face, "part_of").unwrap();
    let of = of.as_i32().unwrap();
    let mut parts: Vec<Vec<FaceId>> = vec![Vec::new(); before.face_slots()];
    for f in after.faces() {
        parts[of[f.index()] as usize].push(f);
    }
    let w = cross(drawn.u, drawn.v);
    let outline = |m: &Mesh, f: FaceId| -> Vec<[P2; 2]> {
        let p: Vec<P2> = face(m, f).into_iter().map(|p| drawn.at(p)).collect();
        (0..p.len()).map(|i| [p[i], p[(i + 1) % p.len()]]).collect()
    };
    let mut n = 0;
    for f in before.faces().filter(|f| !wrong[f.index()]) {
        let old = face(before, f);
        if dot(unit(newell(&old)), w).abs() < 0.05 || bent(&old) > 0.01 * thr {
            continue;
        }
        let old = outline(before, f);
        let (mut lo, mut hi) = (old[0][0], old[0][0]);
        for p in old.iter().map(|e| e[0]) {
            lo = [lo[0].min(p[0]), lo[1].min(p[1])];
            hi = [hi[0].max(p[0]), hi[1].max(p[1])];
        }
        let mut places = Vec::new();
        for &[a, b] in &drawn.line {
            let d = [b[0] - a[0], b[1] - a[1]];
            let long = d[0].hypot(d[1]);
            let out = |k: usize| a[k].max(b[k]) < lo[k] || a[k].min(b[k]) > hi[k];
            if long <= 0.0 || out(0) || out(1) {
                continue;
            }
            // Of every stretch of it over the face.
            let mut ts = vec![0.0, 1.0];
            for &[c, e] in &old {
                let (s, t) = (side(c, e, a), side(c, e, b));
                if (s > 0.0) != (t > 0.0) {
                    ts.push(s / (s - t));
                }
            }
            ts.retain(|t| (0.0..=1.0).contains(t));
            ts.sort_unstable_by(f64::total_cmp);
            for two in ts.windows(2) {
                for t in [0.1, 0.5, 0.9].map(|t| two[0] + t * (two[1] - two[0])) {
                    for by in [-4.0, -1.1, 1.1, 4.0].map(|x| x * far / long) {
                        let q = [a[0] + t * d[0] - by * d[1], a[1] + t * d[1] + by * d[0]];
                        if odd(&old, q) && drawn.off(q) > 1.05 * far {
                            places.push((q, drawn.holds(q)));
                        }
                    }
                }
            }
        }
        if places.is_empty() {
            continue;
        }
        let own: Vec<_> = (parts[f.index()].iter())
            .map(|&g| (g, outline(after, g)))
            .collect();
        for &(q, is_in) in &places {
            // (On an edge between two parts, or the face's, it is in either.)
            if own.iter().any(|x| x.1.iter().any(|&e| off(e, q) <= thr)) {
                continue;
            }
            for (g, _) in own.iter().filter(|x| odd(&x.1, q)) {
                n += 1;
                let said = inside.binary_search(g).is_ok();
                assert!(
                    said == is_in,
                    "{what}: {g:?} of {f:?} holds {q:?}, which is inside: {is_in}, and says {said}"
                );
            }
        }
    }
    n
}

/// A closed line right through a mesh stops at an open border and nowhere
/// else, but where two pieces of it are near (there and back may be left
/// out). What hangs on it by one end and is no longer than the margin is only
/// counted: returned.
fn ends_nowhere(after: &Mesh, along: &[EdgeId], drawn: &Drawn, thr: f64, what: &str) -> usize {
    let mut n = vec![0; after.vertex_slots()];
    let mut spurs = 0;
    let two = |e: EdgeId| [0, 1].map(|k| after.from_vertex(e.halfedge(k)));
    along
        .iter()
        .flat_map(|&e| two(e))
        .for_each(|v| n[v.index()] += 1);
    let ways = n.clone();
    for e in after.edges() {
        if [0, 1].iter().any(|&k| after.face(e.halfedge(k)).is_none()) {
            two(e).iter().for_each(|v| n[v.index()] = 0);
        }
    }
    for v in (0..n.len()).filter(|&v| n[v] == 1) {
        let p = after.position(VertId::new(v as u32));
        let q = drawn.at(p.map(|x| x as f64));
        let near = drawn.line.iter();
        let near = near.filter(|&&s| off(s, q) <= 2.0 * drawn.far * thr);
        if near.count() != 1 {
            continue;
        }
        // To where the line goes on in more ways than one.
        let (mut at, mut last, mut long) = (v, None, 0.0);
        let to = loop {
            let on = along
                .iter()
                .find(|&&e| Some(e) != last && two(e).iter().any(|x| x.index() == at));
            let Some(&e) = on else { break 1 };
            let [a, b] = two(e);
            let d = sub(
                after.position(a).map(|x| x as f64),
                after.position(b).map(|x| x as f64),
            );
            long += dot(d, d).sqrt();
            at = if a.index() == at { b } else { a }.index();
            last = Some(e);
            if ways[at] != 2 || long > drawn.far * thr {
                break ways[at];
            }
        };
        let spur = to > 2 && long <= drawn.far * thr;
        assert!(
            spur,
            "{what}: the line stops at {p:?}, {} snapping distances from where {to} ways meet",
            long / thr
        );
        spurs += 1;
    }
    spurs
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
    /// Whether the cut being made is one of [`steps`]: the tests' faults are
    /// for the others.
    pub static ALONE: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// An edge, end to end, how far the faces beside it are bent, and the first
/// and last of those.
type Bent = ([P3; 2], f64, [i32; 2]);

/// The edges with how far the faces they came from are bent.
fn with_bent(before: &Mesh, after: &Mesh, es: &[EdgeId]) -> Vec<Bent> {
    let of = after.attr(AttrDomain::Face, "part_of").unwrap();
    let of = of.as_i32().unwrap();
    (es.iter().zip(places(after, es)))
        .map(|(e, p)| {
            let two = [0, 1].map(|k| after.face(e.halfedge(k)));
            let own = two.iter().flatten();
            let own: Vec<i32> = own.map(|f| of[f.index()]).collect();
            let off = own
                .iter()
                .map(|&f| bent(&face(before, FaceId::new(f as u32))));
            (p, off.fold(0.0, f64::max), [own[0], own[own.len() - 1]])
        })
        .collect()
}

/// One step of a line over the surface.
struct Step {
    /// What it cuts by itself, and whether that goes if loose ends are cut
    /// back.
    all: Vec<(Bent, bool)>,
    /// From where to where.
    ends: [P3; 2],
    /// Whether it goes there and back itself somewhere.
    folds: bool,
}

/// Every step of a line over the surface, point to point, cut by itself; none
/// if that is refused. (A loose end no longer than the snapping distance may
/// be missing.)
fn steps(before: &Mesh, pts: &[Point3], back: bool, threshold: Option<f32>) -> Vec<Option<Step>> {
    let n = if back { pts.len() } else { pts.len() - 1 };
    let far = 5.72 * snap(before, threshold).0;
    let cut = |i: usize, ends: KnifeEnds| {
        let o = KnifeOptions {
            closed: false,
            ends,
            threshold,
        };
        let mut m = before.clone();
        ALONE.set(true);
        let r = knife_surface(&mut m, &[pts[i], pts[(i + 1) % pts.len()]], &o);
        ALONE.set(false);
        let r = r.ok()?;
        Some((r.doubled, r.trimmed, with_bent(before, &m, &r.cut_edges)))
    };
    let alone = |i: usize| {
        let (doubled, trimmed, all) = cut(i, KnifeEnds::Join)?;
        assert!(trimmed == 0, "a kept end is cut back");
        let stays = cut(i, KnifeEnds::Trim).map_or(Vec::new(), |x| x.2);
        let goes = |&([a, b], _, _): &Bent| {
            let mid = std::array::from_fn(|k| 0.5 * (a[k] + b[k]));
            !(stays.iter()).any(|&(e, _, _)| from_edge(mid, e) <= far)
        };
        Some(Step {
            all: all.iter().map(|x| (*x, goes(x))).collect(),
            ends: [i, (i + 1) % pts.len()].map(|i| pts[i].map(|x| x as f64)),
            folds: doubled > 0,
        })
    };
    (0..n).map(alone).collect()
}

/// The edges of a step in the order they come in from its end `from`, turned
/// that way, as far as there is one way on.
fn in_order(step: &Step, from: P3) -> Vec<(Bent, bool)> {
    let gap = |p: P3| dot(sub(p, from), sub(p, from));
    let all = || step.all.iter().flat_map(|x| x.0 .0);
    let loose = all().filter(|p| all().filter(|q| p == q).count() == 1);
    let Some(mut at) = loose.min_by(|a, b| gap(*a).total_cmp(&gap(*b))) else {
        return Vec::new();
    };
    let mut left: Vec<_> = step.all.clone();
    let mut out = Vec::new();
    loop {
        let mut on = (0..left.len()).filter(|&i| left[i].0 .0.contains(&at));
        let (Some(i), None) = (on.next(), on.next()) else {
            return out;
        };
        let ((e, off, f), goes) = left.swap_remove(i);
        let e = if e[0] == at { e } else { [e[1], e[0]] };
        at = e[1];
        out.push(((e, off, f), goes));
    }
}

/// How far along `e` the edge `o` crosses it, both going on for more than
/// `far` on both sides of the other.
fn crosses(e: [P3; 2], o: [P3; 2], far: f64) -> Option<f64> {
    let (d, g) = (sub(e[1], e[0]), sub(o[1], o[0]));
    let n = cross(d, g);
    let nn = dot(n, n);
    if nn <= 1e-24 * dot(d, d) * dot(g, g) {
        return None;
    }
    let x = sub(o[0], e[0]);
    let (t, u) = (dot(cross(x, g), n) / nn, dot(cross(x, d), n) / nn);
    // How far each end is from the line of the other.
    let sin = (nn / dot(d, d) / dot(g, g)).sqrt();
    let room = |t: f64, long: P3| t.min(1.0 - t) * dot(long, long).sqrt() * sin;
    let apart = dot(x, n).abs() / nn.sqrt();
    (apart <= far && room(t, d) > far && room(u, g) > far).then_some(t)
}

/// Every step of the line is cut in the whole of it, too: looked at in five
/// places of each edge. Not there may be the way from an end of the line
/// inside a face to its outline, or to where it first crosses the line, if it
/// is `trimmed`; and, if the cut said it left out such, what two steps take.
/// And but for ends `carried` on nothing else is cut. Returns how many places
/// were asked.
#[allow(clippy::too_many_arguments)]
fn whole(
    before: &Mesh,
    after: &Mesh,
    along: &[EdgeId],
    steps: &[Option<Step>],
    trimmed: Option<[P3; 2]>,
    doubled: bool,
    carried: bool,
    thr: f64,
    what: &str,
) -> usize {
    let far = 5.72 * thr;
    let tris: Vec<(FaceId, [P3; 3])> = (before.triangulate().iter())
        .map(|t| {
            let c = t.map(|h| before.position(before.from_vertex(h)).map(|x| x as f64));
            (before.face(t[0]).unwrap(), c)
        })
        .collect();
    // From each end what may be gone.
    let mut loose: Vec<[P3; 2]> = Vec::new();
    for (k, p) in trimmed.iter().flatten().enumerate() {
        // The triangles of all faces it may be on.
        let d: Vec<f64> = tris.iter().map(|t| away(*p, t.1)).collect();
        let least = d.iter().fold(f64::INFINITY, |a, &b| a.min(b));
        let own = |f| (tris.iter().zip(&d)).any(|(t, &d)| t.0 == f && d <= least + 2.0 * thr);
        let own: Vec<FaceId> = before.faces().filter(|&f| own(f)).collect();
        let open: Vec<[P3; 3]> = (tris.iter().filter(|t| own.contains(&t.0)))
            .map(|t| t.1)
            .collect();
        let mut i = if k == 0 { 0 } else { steps.len() - 1 };
        'way: while let Some(step) = steps.get(i) {
            i = if k == 0 { i + 1 } else { i.wrapping_sub(1) };
            // (Two points on one place: no step.)
            let Some(step) = step else { continue };
            let way = in_order(step, step.ends[k]);
            for &((e, _, _), goes) in &way {
                let mid = std::array::from_fn(|k| 0.5 * (e[0][k] + e[1][k]));
                if !goes || !open.iter().any(|&t| away(mid, t) <= far) {
                    break 'way;
                }
                // (What goes there and back may be no crossing.)
                let all = steps.iter().flatten().flat_map(|x| &x.all);
                let met = all
                    .filter(|_| !doubled)
                    .filter_map(|x| crosses(e, x.0 .0, 2.0 * far))
                    .fold(1.0, f64::min);
                let to = std::array::from_fn(|k| e[0][k] + met * (e[1][k] - e[0][k]));
                loose.push([e[0], to]);
                if met < 1.0 {
                    break 'way;
                }
            }
            if way.len() < step.all.len() {
                // (It meets itself: all of it may be.)
                loose.extend(step.all.iter().filter(|x| x.1).map(|x| x.0 .0));
                break;
            }
        }
    }
    let line = places(after, along);
    let five = [0.1, 0.3, 0.5, 0.7, 0.9];
    let at = |[a, b]: [P3; 2], t: f64| -> P3 { std::array::from_fn(|k| a[k] + t * (b[k] - a[k])) };
    let near = |s: &Step, q: P3| s.all.iter().any(|x| from_edge(q, x.0 .0) <= 2.0 * far);
    let mut n = 0;
    for (e, _) in steps.iter().flatten().flat_map(|x| &x.all) {
        for q in five.map(|t| at(e.0, t)) {
            n += 1;
            if (line.iter().chain(&loose)).any(|&e| from_edge(q, e) <= 2.0 * far) {
                continue;
            }
            let twice = (steps.iter())
                .map(|s| {
                    s.as_ref()
                        .map_or(1, |s| usize::from(near(s, q)) * (1 + usize::from(s.folds)))
                })
                .sum::<usize>();
            assert!(
                doubled && twice > 1,
                "{what}: the line is not cut at {q:?}, where {twice} steps go"
            );
        }
    }
    if !carried && steps.iter().all(|x| x.as_ref().is_some_and(|x| !x.folds)) {
        for q in line.iter().flat_map(|&e| five.map(|t| at(e, t))) {
            let on = steps.iter().flatten().any(|s| near(s, q));
            assert!(on, "{what}: it is cut at {q:?}, where no step goes");
        }
    }
    n
}

/// The two sides of an edge of a closed line over the surface: different ones
/// if the line runs there an odd number of times. How often it does is known
/// from the steps of it by themselves. Asked of edges long against the
/// snapping distance, where every step runs all along, exactly, or is well
/// away: of one that leaves it at a narrow angle the cut makes its own edge.
/// Returns how many were.
fn counted(
    before: &Mesh,
    after: &Mesh,
    r: &KnifeResult,
    steps: &[Option<Step>],
    thr: f64,
    what: &str,
) -> usize {
    let sure = |x: &Option<Step>| x.as_ref().is_some_and(|x| !x.folds);
    if r.inside.is_empty() || !steps.iter().all(sure) {
        return 0;
    }
    let far = 5.72 * thr;
    let is_in = |f: FaceId| r.inside.binary_search(&f).is_ok();
    let mut n = 0;
    for (e, &([a, b], own, _)) in (r.cut_edges.iter()).zip(&with_bent(before, after, &r.cut_edges))
    {
        let two = [0, 1].map(|k| after.face(e.halfedge(k)));
        let [Some(f), Some(g)] = two else { continue };
        let long = sub(b, a);
        if own > thr || dot(long, long).sqrt() <= 8.0 * far {
            continue;
        }
        // Of each step: how far it is from three places of the edge.
        let off = steps.iter().flatten().map(|s| {
            [0.2, 0.5, 0.8].map(|t| {
                let q = std::array::from_fn(|k| a[k] + t * long[k]);
                (s.all.iter()).fold(f64::INFINITY, |m: f64, x| m.min(from_edge(q, x.0 .0)))
            })
        });
        let off: Vec<[f64; 3]> = off.collect();
        let on = |d: &[f64; 3]| d.iter().all(|&d| d <= 0.01 * thr);
        if !(off.iter()).all(|d| on(d) || d.iter().all(|&d| d > 3.0 * far)) {
            continue;
        }
        let times = off.iter().filter(|d| on(d)).count();
        if times == 0 {
            continue;
        }
        n += 1;
        assert!(
            (is_in(f) != is_in(g)) == (times % 2 == 1),
            "{what}: {f:?} and {g:?} are on the wrong sides of {e:?}, where the line runs {times} times: {off:?}, {far}"
        );
    }
    n
}

/// Where one piece of the line alone was drawn, the two parts of a face at it
/// are on different sides, but for parts not asked for theirs. Returns at how
/// many edges.
#[allow(clippy::too_many_arguments)]
fn beside(
    before: &Mesh,
    after: &Mesh,
    along: &[EdgeId],
    drawn: &Drawn,
    inside: &[FaceId],
    thr: f64,
    wrong: &[bool],
    unasked: &[FaceId],
    what: &str,
) -> usize {
    let of = after.attr(AttrDomain::Face, "part_of").unwrap();
    let of = of.as_i32().unwrap();
    let w = cross(drawn.u, drawn.v);
    let is_in = |f: FaceId| inside.binary_search(&f).is_ok();
    let mut n = 0;
    for (e, [a, b]) in along.iter().zip(places(after, along)) {
        let two = [0, 1].map(|k| after.face(e.halfedge(k)));
        let [Some(f), Some(g)] = two else { continue };
        let o = of[f.index()] as usize;
        // (A part no wider than the line may be off has no side to ask for.)
        let narrow = unasked.contains(&f) || unasked.contains(&g);
        if f == g || of[g.index()] as usize != o || wrong[o] || narrow {
            continue;
        }
        let old = face(before, FaceId::new(o as u32));
        if dot(unit(newell(&old)), w).abs() < 0.05 || bent(&old) > thr {
            continue;
        }
        let q = drawn.at(std::array::from_fn(|k| 0.5 * (a[k] + b[k])));
        let near = drawn
            .line
            .iter()
            .filter(|&&s| off(s, q) <= 2.0 * drawn.far * thr);
        if near.count() != 1 {
            continue;
        }
        n += 1;
        assert!(
            is_in(f) != is_in(g),
            "{what}: {f:?} and {g:?} are on the same side of the one piece of the line at {e:?}"
        );
    }
    n
}

/// Whether loose ends stay.
fn ends_kept(o: &KnifeOptions) -> bool {
    o.ends != KnifeEnds::Trim
}

/// A line over the surface has no gaps: what is cut hangs together, and
/// starts and ends at (or in) the faces its first and last point are on, and
/// stops nowhere else but at a point where it turns back. If its ends are
/// `kept` it gets to those points themselves.
#[allow(clippy::too_many_arguments)]
fn joined(
    before: &Mesh,
    after: &Mesh,
    r: &KnifeResult,
    steps: &[Option<Step>],
    pts: &[Point3],
    closed: bool,
    kept: bool,
    thr: f64,
    what: &str,
) {
    let along = &r.cut_edges[..];
    let ends = [pts[0], pts[pts.len() - 1]].map(|p| p.map(|x| x as f64));
    let mut up: Vec<usize> = (0..after.vertex_slots()).collect();
    fn top(up: &mut [usize], mut x: usize) -> usize {
        while up[x] != x {
            up[x] = up[up[x]];
            x = up[x];
        }
        x
    }
    let two = |e: &EdgeId| [0, 1].map(|k| after.from_vertex(e.halfedge(k)).index());
    for e in along {
        let [a, b] = two(e).map(|v| top(&mut up, v));
        up[a] = b;
    }
    let Some(first) = along.first().map(|e| top(&mut up, two(e)[0])) else {
        return;
    };
    for e in along {
        let own = top(&mut up, two(e)[0]);
        assert!(own == first, "{what}: a gap in the line before {e:?}");
    }
    let tris: Vec<(FaceId, [P3; 3])> = (before.triangulate().iter())
        .map(|t| {
            let c = t.map(|h| before.position(before.from_vertex(h)).map(|x| x as f64));
            (before.face(t[0]).unwrap(), c)
        })
        .collect();
    let mut goals = Vec::new();
    for p in ends {
        let far: Vec<f64> = tris.iter().map(|t| away(p, t.1)).collect();
        let least = far.iter().fold(f64::INFINITY, |a, &b| a.min(b));
        let own = |f| (tris.iter().zip(&far)).any(|(t, &d)| t.0 == f && d <= least + 2.0 * thr);
        let own: Vec<FaceId> = before.faces().filter(|&f| own(f)).collect();
        let there = along.iter().flat_map(two).any(|v| {
            let q = after.position(VertId::new(v as u32)).map(|x| x as f64);
            (tris.iter()).any(|t| own.contains(&t.0) && away(q, t.1) <= 5.72 * thr)
        });
        assert!(
            there,
            "{what}: the line does not get to {own:?}, where {p:?} is"
        );
        if kept || closed && r.doubled == 0 {
            // (Any place as near to it may be the one.)
            let line = places(after, along);
            let gets = line.iter().any(|&[a, b]| {
                let t = nearest(p, [a, b]);
                let q = std::array::from_fn(|k| a[k] + t * (b[k] - a[k]));
                let d = sub(p, q);
                dot(d, d).sqrt() <= least + 7.72 * thr
            });
            assert!(gets, "{what}: the line does not get to {p:?}");
        }
        goals.extend(own);
    }
    let mut n = vec![0; after.vertex_slots()];
    along.iter().flat_map(two).for_each(|v| n[v] += 1);
    let mut stops: Vec<P3> = Vec::new();
    // Those that are at no point of it.
    let mut out = Vec::new();
    // Where on the surface each point of the line is.
    let on: Vec<(usize, P3)> = (pts.iter().enumerate())
        .flat_map(|(i, p)| {
            let all = feet(p.map(|x| x as f64), &tris, thr);
            all.into_iter().map(move |q| (i, q))
        })
        .collect();
    let gap = |a: P3, b: P3| dot(sub(a, b), sub(a, b)).sqrt();
    for v in (0..n.len()).filter(|&v| n[v] == 1) {
        let q = after.position(VertId::new(v as u32)).map(|x| x as f64);
        let at_one = on.iter().any(|x| gap(x.1, q) <= 5.72 * thr);
        // Where it turns back and what it takes twice is left out.
        let back = r.doubled > 0
            && 1 < (steps.iter())
                .map(|s| match s {
                    Some(s) => {
                        let on = |x: &(Bent, bool)| from_edge(q, x.0 .0) <= 11.44 * thr;
                        usize::from(s.all.iter().any(on)) * (1 + usize::from(s.folds))
                    }
                    None => 1,
                })
                .sum::<usize>();
        let inside = (tris.iter()).any(|t| goals.contains(&t.0) && away(q, t.1) <= 5.72 * thr);
        let ok = !closed && inside || at_one || back;
        assert!(ok, "{what}: the line stops at {q:?}");
        stops.push(q);
        if !at_one && !back {
            out.push(q);
        }
    }
    // (Each end cut back, or carried on, stops at one place at most.)
    assert!(out.len() <= 2, "{what}: the line stops at all of {out:?}");
    // Two of them this near to each other are a gap in it, however short,
    // but for two points of it there, or its two ends.
    let at = |q: P3| -> Vec<usize> {
        let near = on.iter().filter(|x| gap(x.1, q) <= 11.44 * thr);
        near.map(|x| x.0).collect()
    };
    for (i, &q) in stops.iter().enumerate() {
        for &o in &stops[..i] {
            let x = sub(o, q);
            if dot(x, x).sqrt() > 11.44 * thr || r.doubled > 0 {
                continue;
            }
            let (a, b) = (at(q), at(o));
            let ok =
                out.contains(&q) && out.contains(&o) || a.iter().any(|x| b.iter().any(|y| x != y));
            assert!(ok, "{what}: a gap in the line between {o:?} and {q:?}");
        }
    }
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

/// A closed line over the surface has the inside on one side all along it
/// (but on an open border): looked at where it goes everywhere once, as many edges coming to every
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
    let ball =
        closed(after) && after.num_vertices() + after.num_faces() == after.edges().count() + 2;
    assert!(
        !ball || !inside.is_empty(),
        "{what}: the line goes round nothing"
    );
    let is_in = |h| after.face(h).map(|f| inside.binary_search(&f).is_ok());
    for e in along.iter().filter(|_| !inside.is_empty()) {
        let two = is_in(e.halfedge(0)).zip(is_in(e.halfedge(1)));
        assert!(
            two.is_none_or(|(a, b)| a != b),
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
/// If `either`, `inside` may be the outside, but then all of it. A part of a
/// cut that is not `through` is on both sides only where some of it is not in
/// sight.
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
    either: bool,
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
    let mut turned = either.then_some(None);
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
        let mut found = [false; 2];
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
                left = 3;
                looked.push(p);
                let q = drawn.at(p);
                if drawn.off(q) <= far {
                    continue;
                }
                found[usize::from(drawn.holds(q))] = true;
                // (Where the line is hidden it cuts nothing.)
                assert!(
                    !through || !(found[0] && found[1]),
                    "{what}: {f:?} is on both sides of the line at {p:?}"
                );
            }
        }
        let sight = |p: &P3| hidden(&all, w, *p, hair);
        if found[0] && found[1] && dot(n, w) < -0.05 && bent(&old) < 0.1 * hair {
            // (Half of a piece in sight is enough for it to be cut.)
            let clear = looked.iter().all(|p| sight(p) == Some(false));
            assert!(
                !clear,
                "{what}: {f:?} is in sight and on both sides of the line"
            );
        }
        if found[0] != found[1] {
            let said = inside.binary_search(&f).is_ok();
            let is_in = match &mut turned {
                Some(turn) => found[1] != *turn.get_or_insert(said != found[1]),
                None => found[1],
            };
            assert!(
                said == is_in || !through && !said,
                "{what}: {f:?} is inside: {is_in}, not {said}"
            );
            let front = dot(unit(newell(&face(after, f))), w);
            assert!(through || !said || front < 1e-3, "{what}: {f:?} faces away");
            if !through && is_in && front < -1e-3 && parts[o] > 1 && bent(&old) < 0.1 * hair {
                let hid: Vec<_> = looked.iter().map(sight).collect();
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
                [false, false] if wrong[o] => 1,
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

/// The points of the triangles nearest to `p`: one, or more as near as that.
fn feet(p: P3, tris: &[(FaceId, [P3; 3])], thr: f64) -> Vec<P3> {
    let d: Vec<f64> = tris.iter().map(|t| away(p, t.1)).collect();
    let least = d.iter().fold(f64::INFINITY, |m, &d| m.min(d));
    let near = tris.iter().zip(&d).filter(|x| *x.1 <= least + 0.1 * thr);
    near.map(|((_, c), &d)| {
        let on = (0..3).map(|i| -> P3 {
            let e = [c[i], c[(i + 1) % 3]];
            let t = nearest(p, e);
            std::array::from_fn(|k| e[0][k] + t * (e[1][k] - e[0][k]))
        });
        let far = |q: P3| dot(sub(p, q), sub(p, q)).sqrt();
        let rim: P3 = on.min_by(|a, b| far(*a).total_cmp(&far(*b))).unwrap();
        if far(rim) <= d + 1e-9 * (d + thr) {
            return rim;
        }
        let n = unit(newell(c));
        let up = dot(n, sub(p, c[0]));
        std::array::from_fn(|k| p[k] - up * n[k])
    })
    .collect()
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
                lies(p, got.map(|x| x as f64), c, w, 0.5 * round)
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
