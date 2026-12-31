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
    dissolve_faces, knife_project, knife_project_mesh, knife_surface, predict_knife_faces,
    predict_knife_surface_faces, KnifeEnds, KnifeError, KnifeOptions, KnifeProjectOptions,
    KnifeResult,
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
    /// Those by reason: too few points; off the surface; no outline; too
    /// small; nothing inside; any other.
    pub refusals: [usize; 6],
    /// Those for what the line encloses, by what the check measures of the
    /// line drawn: under the limit; up to twice it, which the margin allows; on
    /// a surface that is not flat, where it can only be guessed, so as well; and
    /// there more than that, each in `larger`.
    pub measured: [usize; 4],
    pub larger: Vec<String>,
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
    /// which side of it they are on; left out as no point was found in them, and
    /// as all that were are near the line. In all cuts, and in those in `near`.
    pub asked: [[usize; 3]; 2],
    /// Parts inside a line of a cut of what is in sight, asked how much of them
    /// is (see [`shown`]); between two and three fifths, so that they may be
    /// named or not; of those the ones where a fifth or more is not known; and
    /// parts in sight that are not named, as some of them is outside the line,
    /// beyond the margin: a hidden piece of it was left out.
    pub shared: [usize; 4],
    /// Lines over the surface that do not get to where their first or last
    /// point is, as they are drawn to there and straight back: see [`turns_back`].
    pub short_of: usize,
    /// Of such cuts, faces that have the line on them where it was cut, asked
    /// the same of that; parts on both sides of it, asked the same of what
    /// was left out; and not, as it meets itself there.
    pub pieces: [usize; 3],
    /// Such cuts that differ numbered otherwise by no more than what is
    /// between two and three fifths in sight.
    pub halves: usize,
    /// Closed lines over the surface with the inside on one side of them,
    /// looked at all along; not looked at, as they run along an edge more
    /// than once; and as they do so inside a face.
    pub parted: [usize; 3],
    /// Cuts held against the same one of the mesh numbered the other way
    /// round (see [`again`]); not, as one of the two could not tell where the
    /// line goes on; and as the mesh cannot be built from its faces.
    pub again: [usize; 3],
    /// The same of those in `near`.
    pub again_near: [usize; 3],
    /// Of the cuts held against each other those let pass (see [`again`]): with
    /// an end only one of the two has, where two stretches of what was drawn
    /// come together and the other line is there, too; with a stretch only one
    /// has, where it is there and back and the other says that it left one out,
    /// and where it is partly hidden; and which differ as a drawn point has two
    /// places as near, but are the same as the cut from one of them; and with
    /// an end only one has, at an edge shorter than the snapping distance that
    /// the mesh had, both ends of it as near to the other line.
    pub let_pass: [usize; 5],
    /// The fourth of these, each.
    pub toss: Vec<String>,
    /// Cuts far from the origin for the mesh's size (see [`coarse`]), as the
    /// reply says, and how many of them came out another way numbered
    /// otherwise: that is counted alone.
    pub coarse: [usize; 2],
    /// Loose ends of lines where nothing else ends them, let pass: the line
    /// goes on there and back and the cut says that this is left out; it turns
    /// back there; the loose piece is no longer than the margin; the rim of
    /// what is in sight is as near as that.
    pub stops: [usize; 4],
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
    /// Lines over the surface with a step that could go either way round.
    pub either: usize,
    /// For information, of lines over the surface with their points in
    /// reverse: as good as the same; farther off than twice the margin; so,
    /// too, but aimed anew on one of the two ways by more than the snapping
    /// distance; refused; stopped by an assertion.
    pub turned: [usize; 5],
    /// The second and last of those: how far off, in snapping distances, and
    /// which cut.
    pub turned_off: Vec<(f64, String)>,
    /// Parts not asked for their side: in which cut, and why (by the place
    /// in `asked`).
    pub unasked: Vec<(usize, FaceId, usize)>,
    /// Cuts whose edges along the line were held against what was drawn.
    pub strayed: usize,
    /// Places on drawn lines found cut.
    pub covered: usize,
    /// The same in faces all in sight, of cuts of what is in sight alone.
    pub covered_in_sight: usize,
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
        for (n, m) in self.measured.iter_mut().zip(o.measured) {
            *n += m;
        }
        self.larger.extend_from_slice(&o.larger);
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
        for (n, m) in self.shared.iter_mut().zip(o.shared) {
            *n += m;
        }
        for (n, m) in self.pieces.iter_mut().zip(o.pieces) {
            *n += m;
        }
        self.halves += o.halves;
        for (n, o) in self.again.iter_mut().zip(o.again) {
            *n += o;
        }
        for (n, o) in self.again_near.iter_mut().zip(o.again_near) {
            *n += o;
        }
        self.toss.extend(o.toss.iter().cloned());
        for (n, m) in self.coarse.iter_mut().zip(o.coarse) {
            *n += m;
        }
        for (n, m) in self.let_pass.iter_mut().zip(o.let_pass) {
            *n += m;
        }
        for (n, o) in self.stops.iter_mut().zip(o.stops) {
            *n += o;
        }
        for (n, o) in self.turns.iter_mut().zip(o.turns) {
            *n += o;
        }
        for (n, o) in self.slivers.iter_mut().zip(o.slivers) {
            *n += o;
        }
        self.other_parts.extend_from_slice(&o.other_parts);
        self.either += o.either;
        for (n, o) in self.turned.iter_mut().zip(o.turned) {
            *n += o;
        }
        self.turned_off.extend_from_slice(&o.turned_off);
        for (n, o) in self.parted.iter_mut().zip(o.parted) {
            *n += o;
        }
        self.strayed += o.strayed;
        self.covered += o.covered;
        self.covered_in_sight += o.covered_in_sight;
        self.joined += o.joined;
        self.short_of += o.short_of;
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

/// The same with cuts of the kind `only` alone.
pub fn run_only(
    data: &[u8],
    only: Option<Kind>,
    spoil: &mut dyn FnMut(&Before, &mut Mesh, &mut KnifeResult),
) -> Seen {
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
        #[cfg(test)]
        AIMED.set(0);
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
        let r = match r {
            Ok(r) => r,
            Err(e) => {
                assert_eq!(m, before, "{what}: a refused cut changed the mesh");
                let (thr, _) = snap(&before, threshold);
                let mut why = Ok(());
                if e == KnifeError::NothingInside {
                    // Numbered otherwise it is refused, too.
                    let own = AREA.get();
                    let far = 2.0 * 5.72 * thr;
                    if let Some(mut m) = renumbered(&before, 0.01 * far, &mut [0; 2]) {
                        ALONE.set(true);
                        let s = knife_surface(&mut m, &pts, &over);
                        ALONE.set(false);
                        if s != Err(KnifeError::NothingInside) {
                            let s = s.map(|_| "cut");
                            let areas = areas(own, AREA.get());
                            why = Err(format!("only it is refused ({s:?} otherwise); {areas}"));
                        }
                    }
                }
                let shut = back || kind == 2;
                let drawn = Drawn::new(direction, &pts, back, cutter.as_ref());
                let why = why.and(refusal(
                    &before,
                    &e,
                    (kind, shut),
                    &pts,
                    &drawn,
                    thr,
                    &mut seen,
                ));
                if let Err(why) = why {
                    // (As with any difference: see [`coarse`].)
                    assert!(coarse(&before, threshold), "{what}: {why}");
                    seen.coarse[1] += 1;
                }
                if let Some(x) = seen.larger.last_mut().filter(|x| !x.contains("cut ")) {
                    *x = format!("{what}: {x}");
                }
                seen.refused += 1;
                continue;
            }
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
        seen.either += usize::from(r.either > 0);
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
        #[cfg(test)]
        let aimed = AIMED.get();
        let why = {
            // (Each of the two may be off by the margin.)
            let far = 2.0 * [5.72, 6.72, 7.72][kind as usize] * thr;
            let cut = |m: &mut Mesh| {
                let back: Vec<Point3> = pts.iter().rev().copied().collect();
                match (kind, &cutter) {
                    (0, _) => knife_surface(m, &pts, &over),
                    (_, Some(cutter)) => {
                        let other = renumbered(cutter, 0.1 * thr, &mut [0; 2]);
                        knife_project_mesh(m, other.as_ref().unwrap_or(cutter), &o)
                    }
                    _ => knife_project(m, &back, &o),
                }
            };
            // (What is in sight of a face by half is cut by a rule that has to
            // draw the line somewhere.)
            let w = unit(direction.map(|x| x as f64));
            let all = std::cell::OnceCell::new();
            let sight = |p: P3| {
                let all: &Vec<[P3; 3]> =
                    all.get_or_init(|| tris(&before).into_iter().map(|t| t.1).collect());
                hidden(all, w, p, hair(&before))
            };
            // (Of an open line the middle of a piece decides, which may be one way
            // where nine tenths are the other; of a closed one half of it.)
            let much = if shut { MOST } else { 0.9 };
            let sight = (kind > 0 && !o.through).then_some(Sight {
                hides: &sight,
                much,
                w,
            });
            // Where two stretches of what was drawn come together: at every
            // drawn point, and where they cross or run side by side. Over the
            // surface only the points are known without the walk.
            let drawn = Drawn::new(direction, &pts, back, cutter.as_ref());
            let spots = std::cell::OnceCell::new();
            let meet = |x: P3| match kind {
                0 => {
                    let spots: &Vec<P3> = spots
                        .get_or_init(|| pts.iter().flat_map(|&p| nearest_to(&before, p)).collect());
                    spots.iter().any(|&p| from_edge(x, [p; 2]) <= 0.5 * far)
                }
                _ => {
                    let q = drawn.at(x);
                    let here = |e: &&[P2; 2]| {
                        let long = (e[1][0] - e[0][0]).hypot(e[1][1] - e[0][1]);
                        long > thr && off(**e, q) <= 0.5 * far
                    };
                    drawn.line.iter().filter(here).count() > 1
                }
            };
            let two = (!shut).then(|| [pts[0], pts[n - 1]]);
            let exits = std::cell::OnceCell::new();
            let stops = |x: P3| {
                let own = || Exits::new(&before, &drawn, two, kind == 0);
                exits.get_or_init(own).has(x, thr)
            };
            let what = &what[..];
            let why = again(
                &before,
                &m,
                &r,
                &cut,
                kind == 0,
                [far, thr],
                sight,
                [&meet, &stops],
                what,
                &mut seen,
            );
            let coarse = coarse(&before, threshold);
            seen.coarse[0] += usize::from(coarse);
            why.unwrap_or_else(|e| {
                // A point with more than one place as near may be at any: it
                // is the same as the cut from one of them, or a fault.
                let places = pts.iter().map(|&p| {
                    let mut own: Vec<P3> = Vec::new();
                    for x in nearest_to(&before, p) {
                        if own.iter().all(|&y| from_edge(x, [y; 2]) > far) {
                            own.push(x);
                        }
                    }
                    match own.len() {
                        1 => vec![p],
                        _ => own.iter().map(|x| x.map(|x| x as f32)).collect(),
                    }
                });
                let places: Vec<Vec<Point3>> = match kind {
                    0 => places.collect(),
                    _ => Vec::new(),
                };
                let ways = (places.iter()).fold(1usize, |n, x| n.saturating_mul(x.len()));
                let same = (2..=64).contains(&ways)
                    && (0..ways).any(|mut k| {
                        let line = places.iter().map(|x| {
                            let p = x[k % x.len()];
                            k /= x.len();
                            p
                        });
                        let line: Vec<Point3> = line.collect();
                        let cut = |m: &mut Mesh| knife_surface(m, &line, &over);
                        let mut own = Seen::default();
                        let own = &mut own;
                        again(
                            &before,
                            &m,
                            &r,
                            &cut,
                            true,
                            [far, thr],
                            None,
                            [&meet, &stops],
                            what,
                            own,
                        ) == Ok(0)
                    });
                if same {
                    seen.let_pass[3] += 1;
                    seen.toss.push(e);
                } else {
                    // (Far off for its size: the reply says so.)
                    assert!(coarse, "{e}");
                    seen.coarse[1] += 1;
                }
                0
            })
        };
        seen.again[why] += 1;
        seen.again_near[why] += usize::from(near);
        #[cfg(test)]
        if kind == 0 {
            AIMED.set(aimed);
            turned(&before, &m, &r, &pts, &over, thr, &what, &mut seen);
        }
        if kind > 0 {
            let mut drawn = Drawn::new(direction, &pts, back, cutter.as_ref());
            // (A line drawn is led over its own points beside it, too.)
            drawn.far += f64::from(kind == 1);
            // (A loose end carried on leaves the line.)
            if shut && o.through || ends != KnifeEnds::Extend {
                strays(&m, &r.cut_edges, &drawn, thr, &what);
                seen.strayed += 1;
            } else {
                // (But inside a face; no edge the mesh had is one.)
                let of = m.attr(AttrDomain::Face, "part_of").unwrap();
                let of = of.as_i32().unwrap();
                let had = |e: &&EdgeId| {
                    let two = [0, 1].map(|k| m.face(e.halfedge(k)).map(|f| of[f.index()]));
                    two[0] != two[1]
                };
                let had: Vec<EdgeId> = r.cut_edges.iter().filter(had).copied().collect();
                strays(&m, &had, &drawn, thr, &what);
            }
            // Where only what is in sight is cut: the faces all in sight.
            let plain = (!o.through).then(|| plain(&before, &drawn));
            let plain = plain.as_deref();
            if o.through || r.unsure == 0 {
                let ends = [pts[0], pts[n - 1]].map(|p| drawn.at(p.map(|x| x as f64)));
                let ends = if shut { &[][..] } else { &ends[..] };
                let at = ends_at(&before, &drawn, ends, thr);
                let near = (!(shut && o.through)).then_some((&before, &drawn, thr, r.doubled > 0));
                ends_nowhere(&m, &r.cut_edges, plain, &at, near, &mut seen, &what);
                let n = covered(&before, &m, &along, &drawn, ends, thr, plain, &what);
                *(match plain {
                    None => &mut seen.covered,
                    Some(_) => &mut seen.covered_in_sight,
                }) += n;
            }
            if shut {
                sides(
                    &before, &m, &drawn, o.through, thr, &r.inside, near, false, &mut seen, &what,
                );
                // (Carried on it leaves the line drawn.)
                if !o.through && r.unsure == 0 && ends != KnifeEnds::Extend {
                    halves(&before, &m, &r.cut_edges, &drawn, thr, &mut seen, &what);
                }
            }
        } else {
            let folded: Vec<usize> = (0..reversed.len()).filter(|&f| reversed[f]).collect();
            let what = format!("{what} (reversed triangles in {folded:?})");
            joined(&before, &m, &r, (&pts[..], shut), thr, &mut seen, &what);
            seen.joined += 1;
            if flat {
                // Over a flat rectangle the way from point to point is
                // straight, from what of it is nearest to each: known without
                // the walk.
                let box_ = before.bounding_box().unwrap();
                let on = |p: &Point3| std::array::from_fn(|k| p[k].clamp(box_.min[k], box_.max[k]));
                let on: Vec<Point3> = pts.iter().map(on).collect();
                let drawn = Drawn::new([0.0, 0.0, -1.0], &on, back, None);
                if ends != KnifeEnds::Extend || back {
                    strays(&m, &r.cut_edges, &drawn, thr, &what);
                    seen.strayed += 1;
                }
                let ends = [on[0], on[n - 1]].map(|p| drawn.at(p.map(|x| x as f64)));
                let ends = if back { &[][..] } else { &ends[..] };
                seen.covered += covered(&before, &m, &along, &drawn, ends, thr, None, &what);
                if back {
                    sides(
                        &before, &m, &drawn, true, thr, &r.inside, near, true, &mut seen, &what,
                    );
                    // (Either side can be the inside, but the smaller is.)
                    let area = |f: FaceId| dot(newell(&face(&m, f)), newell(&face(&m, f))).sqrt();
                    let own: f64 = r.inside.iter().map(|&f| area(f)).sum();
                    let all: f64 = m.faces().map(area).sum();
                    assert!(own <= 0.501 * all, "{what}: inside is the larger side");
                }
            }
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
        // (What a closed line cuts into has one side each.)
        let parts = kind == 0 || !shut || r.unsure == 0;
        assert!(parts, "{what}: a part on both sides of the line");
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
        //        goes there and back cancels (`lead` in `project.rs`).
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

/// Two areas of the same line, each with the least that is cut, as text.
fn areas(own: [f64; 2], other: [f64; 2]) -> String {
    let by = 100.0 * (own[0] - other[0]).abs() / own[0].max(other[0]).max(1e-300);
    format!(
        "AREAS {:e} (limit {:e}), otherwise {:e} (limit {:e}), {by:.3} % apart",
        own[0], own[1], other[0], other[1]
    )
}

/// Whether a refusal for what a line encloses is right, by the line as drawn
/// alone. Everything the knife makes of it is within the margin of it, so what
/// it finds inside is less by the margin times the length at the most: a
/// line that encloses more than that can't be too small, and one with more than
/// twice that on both sides not be refused over the surface, where once is
/// the limit. There that holds where the line lies in one plane of the mesh.
fn refusal(
    m: &Mesh,
    e: &KnifeError,
    (kind, shut): (u8, bool),
    pts: &[Point3],
    drawn: &Drawn,
    thr: f64,
    seen: &mut Seen,
) -> Result<(), String> {
    let which = match e {
        KnifeError::PointCount(_) => 0,
        KnifeError::OffSurface(_) => 1,
        KnifeError::NoOutline => 2,
        KnifeError::TooSmall => 3,
        KnifeError::NothingInside => 4,
        _ => 5,
    };
    seen.refusals[which] += 1;
    if !(2..=4).contains(&which) || !shut {
        return Ok(());
    }
    let long = |line: &[[P2; 2]]| -> f64 {
        let long = line.iter().map(|[a, b]| (b[0] - a[0]).hypot(b[1] - a[1]));
        long.sum()
    };
    if kind > 0 {
        // (What a cutter's silhouette goes round an odd number of times it
        // covers.)
        let (area, least) = (enclosed(&drawn.line), drawn.far * thr * long(&drawn.line));
        if area > least {
            return Err(format!(
                "refused, {e:?}, but it encloses {area:e}, over {least:e}"
            ));
        }
        seen.measured[0] += 1;
        return Ok(());
    }
    let mut all: Vec<[P3; 3]> = tris(m).into_iter().map(|t| t.1).collect();
    // (One without area says nothing of which way is up.)
    all.retain(|t| newell(t) != [0.0; 3]);
    if all.is_empty() {
        return Ok(());
    }
    let at: Vec<P3> = pts.iter().map(|&p| nearest_to(m, p)[0]).collect();
    let up = |p: P3| {
        let near = |a: &&[P3; 3], b: &&[P3; 3]| away(p, **a).total_cmp(&away(p, **b));
        unit(newell(all.iter().min_by(near).unwrap()))
    };
    let ups: Vec<P3> = at.iter().map(|&p| up(p)).collect();
    let sum = (ups.iter()).fold([0.0; 3], |s, n| std::array::from_fn(|k| s[k] + n[k]));
    let n = unit(sum);
    // The triangles in the plane, and whether every step stays on them.
    let level = |p: P3| dot(sub(p, at[0]), n).abs() <= 0.5 * thr;
    let own: Vec<[P3; 3]> = (all.iter())
        .filter(|t| dot(unit(newell(&t[..])), n) > 0.999 && t.iter().all(|&p| level(p)))
        .copied()
        .collect();
    let steps = || (0..at.len()).map(|i| [at[i], at[(i + 1) % at.len()]]);
    let flat = steps().all(|[a, b]| {
        (0..=32).all(|k| {
            let p = std::array::from_fn(|i| a[i] + (b[i] - a[i]) * k as f64 / 32.0);
            own.iter().any(|&t| away(p, t) <= thr)
        })
    });
    let down = Drawn::new(n.map(|x| -x as f32), pts, true, None);
    let line: Vec<[P2; 2]> = steps().map(|e| e.map(|p| down.at(p))).collect();
    let whole: f64 = (all.iter())
        .map(|t| 0.5 * dot(newell(t), newell(t)).sqrt())
        .sum();
    let area = enclosed(&line);
    let (area, least) = (area.min(whole - area), 5.72 * thr * long(&line));
    match (flat, area > least, area > 2.0 * least) {
        (true, false, _) => seen.measured[0] += 1,
        (true, true, false) => seen.measured[1] += 1,
        (true, ..) => {
            return Err(format!(
                "refused, {e:?}, but it encloses {area:e}, over twice {least:e}"
            ));
        }
        (false, _, false) => seen.measured[2] += 1,
        (false, ..) => {
            seen.measured[3] += 1;
            seen.larger.push(format!("{area:e} of {least:e}"));
        }
    }
    Ok(())
}

/// [`refusal`] of a closed line on a mesh seen from above.
#[cfg(test)]
pub fn asked_why(
    m: &Mesh,
    e: &KnifeError,
    kind: u8,
    pts: &[Point3],
    thr: f64,
) -> Result<(), String> {
    let drawn = Drawn::new([0.0, 0.0, -1.0], pts, true, None);
    refusal(m, e, (kind, true), pts, &drawn, thr, &mut Seen::default())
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
    plain: Option<&[bool]>,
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
        if plain.is_some_and(|x| !x[f.index()]) {
            continue;
        }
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

/// Which faces the viewer sees all of: those that face him and have nothing of
/// another over them and before them.
fn plain(m: &Mesh, drawn: &Drawn) -> Vec<bool> {
    let w = cross(drawn.u, drawn.v);
    let size = m.bounding_box().unwrap().size().map(|x| x as f64);
    let hair = 1e-6 * dot(size, size).sqrt();
    // Per triangle its face, corners, unit normal, and the view of it, all
    // turned the same way round.
    let tris: Vec<(usize, [P3; 3], P3, [P2; 3])> = (m.triangulate().iter())
        .map(|t| {
            let c = t.map(|h| m.position(m.from_vertex(h)).map(|x| x as f64));
            let q = c.map(|c| drawn.at(c));
            let turn = side(q[0], q[1], q[2]) < 0.0;
            let q = if turn { [q[0], q[2], q[1]] } else { q };
            let n = newell(&c);
            let n = n.map(|x| x / dot(n, n).sqrt().max(1e-300));
            (m.face(t[0]).unwrap().index(), c, n, q)
        })
        .collect();
    let mut out = vec![true; m.face_slots()];
    // (Many faces take too long: none is looked at.)
    if tris.len() > 3000 {
        return vec![false; out.len()];
    }
    let apart = |a: &[P2; 3], b: &[P2; 3]| {
        (0..3).any(|i| {
            let (x, y) = (a[i], a[(i + 1) % 3]);
            (y[0] - x[0]).hypot(y[1] - x[1]) > hair
                && b.iter().all(|&q| side(x, y, q) <= 1e-3 * hair)
        })
    };
    for (f, c, n, q) in &tris {
        let area = dot(newell(c), newell(c)).sqrt();
        if !out[*f] || area <= hair * hair {
            continue;
        }
        let over = |x: &(usize, [P3; 3], P3, [P2; 3])| {
            x.0 != *f
                && x.1.iter().any(|&p| dot(*n, sub(p, c[0])) > hair)
                && !apart(q, &x.3)
                && !apart(&x.3, q)
        };
        out[*f] = dot(*n, w) < -0.05 && !tris.iter().any(over);
    }
    out
}

/// The faces an open line may stop in: those with one of its `ends` in them or
/// near, as the viewer sees them, and those where that is not known, as they
/// are seen nearly edge-on.
fn ends_at(m: &Mesh, drawn: &Drawn, ends: &[P2], thr: f64) -> Vec<bool> {
    let mut out = vec![false; m.face_slots()];
    if ends.is_empty() {
        return out;
    }
    let w = cross(drawn.u, drawn.v);
    for t in m.triangulate() {
        let c = t.map(|h| m.position(m.from_vertex(h)).map(|x| x as f64));
        let n = newell(&c);
        let q = c.map(|c| drawn.at(c));
        let turn = side(q[0], q[1], q[2]).signum();
        let near =
            |e: &P2| (0..3).all(|i| turn * side(q[i], q[(i + 1) % 3], *e) > -2.0 * drawn.far * thr);
        out[m.face(t[0]).unwrap().index()] |=
            dot(n, w).abs() < 0.05 * dot(n, n).sqrt() || ends.iter().any(near);
    }
    out
}

/// What [`Exits`] says of a line along x over a unit square, `by` thresholds
/// past where it leaves the square, and past its own first point.
#[cfg(test)]
pub fn may_end(by: f64, thr: f64) -> [bool; 2] {
    let pos = [
        [0.0, 0.0, 0.0],
        [1.0, 0.0, 0.0],
        [1.0, 1.0, 0.0],
        [0.0, 1.0, 0.0],
    ];
    let m = Mesh::from_polygons(&pos, &[vec![0, 1, 2, 3]]).unwrap();
    let pts = [[0.25, 0.5, 1.0], [2.0, 0.5, 1.0]];
    let drawn = Drawn::new([0.0, 0.0, -1.0], &pts, false, None);
    let own = Exits::new(&m, &drawn, Some(pts), false);
    [1.0 - by * thr, 0.25 + by * thr].map(|x| own.has([x, 0.5, 0.0], thr))
}

/// A closed line right through a mesh stops at an open border and nowhere
/// else; one that cuts what is in sight does so not amid faces all in sight
/// either (`plain`), and an open one only in or beside a face where it was
/// drawn to (`at`, by [`ends_at`]).
///
/// With `near` (the mesh before, what was drawn, the threshold, and whether the
/// cut says that it left out what was drawn there and back), for all but the
/// first, a stop is let pass and counted in [`Seen::stops`]: where the line
/// goes on there and back, if the cut says so, and must not be otherwise;
/// where it turns back; where the loose piece is no longer than the margin;
/// and where the rim of what is in sight is as near as that.
fn ends_nowhere(
    after: &Mesh,
    along: &[EdgeId],
    plain: Option<&[bool]>,
    at: &[bool],
    near: Option<(&Mesh, &Drawn, f64, bool)>,
    seen: &mut Seen,
    what: &str,
) {
    let of = after.attr(AttrDomain::Face, "part_of").unwrap();
    let of = of.as_i32().unwrap();
    let mut free = vec![true; after.vertex_slots()];
    for e in after.edges() {
        if [0, 1].iter().any(|&k| after.face(e.halfedge(k)).is_none()) {
            for k in [0, 1] {
                free[after.from_vertex(e.halfedge(k)).index()] = false;
            }
        }
    }
    for v in loose_ends(after, along) {
        let own = || after.vertex_faces(v).map(|f| of[f.index()] as usize);
        if !free[v.index()] || plain.is_some_and(|x| !own().all(|f| x[f])) || own().any(|f| at[f]) {
            continue;
        }
        let p = after.position(v);
        let why = near.and_then(|(before, drawn, thr, says)| {
            let far = drawn.far * thr;
            let q = drawn.at(p.map(|x| x as f64));
            // (An open border, or an edge with a face not all in sight.)
            let rim = || {
                before.edges().any(|e| {
                    let two = [0, 1].map(|k| before.face(e.halfedge(k)));
                    let open = two
                        .iter()
                        .any(|f| f.is_none_or(|f| plain.is_some_and(|x| !x[f.index()])));
                    open && off(places(before, &[e])[0].map(|p| drawn.at(p)), q) <= far
                })
            };
            let (long, kept) = loose_piece(after, along, v);
            // (Not what is cut there all the same, as part of others.)
            let there = places(after, along);
            let there = |z: P2| {
                let mut all = there.iter().map(|e| e.map(|p| drawn.at(p)));
                all.any(|e| off(e, z) <= 2.0 * thr)
            };
            match beyond(drawn, q, drawn.at(kept), &there, thr) {
                Some(true) => {
                    assert!(
                        says,
                        "{what}: the line goes on there and back at {p:?} and is left out unsaid"
                    );
                    Some(0)
                }
                Some(false) => Some(1),
                None if long <= far => Some(2),
                None => rim().then_some(3),
            }
        });
        let Some(why) = why else {
            panic!("{what}: the line stops at {p:?}");
        };
        seen.stops[why] += 1;
    }
}

/// Of a line that stops at `q`, whose piece there comes from towards `kept`:
/// whether it was drawn there and back beyond `q` (two pieces of it, and as
/// near to each other a margin further on, or where the first of them ends),
/// or turns back at `q`, so that nothing is beyond but pieces that are cut
/// `there`. `None` if neither.
fn beyond(drawn: &Drawn, q: P2, kept: P2, there: &dyn Fn(P2) -> bool, thr: f64) -> Option<bool> {
    let by = 2.0 * thr;
    let own: Vec<[P2; 2]> = (drawn.line.iter().copied())
        .filter(|&e| off(e, q) <= by)
        .collect();
    let back = [kept[0] - q[0], kept[1] - q[1]];
    // Per way on from `q` along a piece: if it is not back along what is
    // there, and if another piece is beside it.
    let mut ways = Vec::new();
    for (i, &[a, b]) in own.iter().enumerate() {
        let d = [b[0] - a[0], b[1] - a[1]];
        let long = d[0].hypot(d[1]).max(1e-300);
        let t = ((q[0] - a[0]) * d[0] + (q[1] - a[1]) * d[1]) / long;
        for s in [-1.0, 1.0] {
            let t = (t + s * drawn.far * thr).clamp(0.0, long) / long;
            let z = [a[0] + t * d[0], a[1] + t * d[1]];
            let to = [z[0] - q[0], z[1] - q[1]];
            let len = to[0].hypot(to[1]);
            if len > 2.0 * by {
                let along = to[0] * back[0] + to[1] * back[1];
                let two = (own.iter().enumerate()).any(|(k, &e)| k != i && off(e, z) <= by);
                let on = along <= 0.5 * len * back[0].hypot(back[1]);
                if !on || !there(z) {
                    ways.push((on, two));
                }
            }
        }
    }
    let on = ways.iter().any(|w| w.0);
    if ways.contains(&(true, true)) {
        Some(true)
    } else {
        (!on && ways.contains(&(false, true))).then_some(false)
    }
}

/// How long the line is from its loose end `v` to where it ends or parts, and
/// the other end of its first edge.
fn loose_piece(m: &Mesh, along: &[EdgeId], v: VertId) -> (f64, P3) {
    let ways = ways_at(m, along);
    let two = |e: EdgeId| [0, 1].map(|k| m.from_vertex(e.halfedge(k)));
    let place = |v: VertId| m.position(v).map(|x| x as f64);
    let (mut at, mut last, mut long) = (v, None, 0.0);
    let mut first = None;
    loop {
        let mut next = along.iter().copied();
        let next = next.find(|&e| Some(e) != last && two(e).contains(&at));
        let Some(e) = next else { break };
        let [x, y] = two(e);
        let to = if x == at { y } else { x };
        long += from_edge(place(at), [place(to); 2]);
        first.get_or_insert(place(to));
        (at, last) = (to, Some(e));
        if ways[at.index()] != 2 {
            break;
        }
    }
    (long, first.unwrap_or(place(v)))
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

/// Whether the line drawn over `at` (its points' places on the surface, in
/// order) goes to `p`, one of them, and from there straight back, and nothing
/// else of it does: the stretches that end there lie two by two over each
/// other, from there to the nearer end of the two.
pub fn turns_back(at: &[P3], closed: bool, p: P3, thr: f64) -> bool {
    let is = |x: P3, y: P3| from_edge(x, [y; 2]) <= thr;
    // (Points on top of each other are one.)
    let mut own: Vec<P3> = Vec::new();
    for &x in at {
        if own.last().is_none_or(|&y| !is(x, y)) {
            own.push(x);
        }
    }
    let n = own.len();
    let steps = (0..n).map(|i| [own[i], own[(i + 1) % n]]);
    let steps = steps.take(if closed { n } else { n.saturating_sub(1) });
    let from: Vec<P3> = steps
        .flat_map(|[a, b]| [(a, b), (b, a)])
        .filter(|&(a, b)| is(a, p) && !is(b, p))
        .map(|x| x.1)
        .collect();
    let over = |a: P3, b: P3| from_edge(a, [p, b]) <= thr || from_edge(b, [p, a]) <= thr;
    let all = || from.iter().enumerate();
    !from.is_empty()
        && from.len() % 2 == 0
        && all().all(|(i, &a)| all().all(|(k, &b)| i == k || over(a, b)))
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

/// The vertices with one.
fn loose_ends(m: &Mesh, along: &[EdgeId]) -> Vec<VertId> {
    let all = ways_at(m, along).into_iter().zip(0..);
    all.filter(|x| x.0 == 1).map(|x| VertId::new(x.1)).collect()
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
    /// Whether a way over the surface is walked from one end alone, however
    /// long it is.
    #[allow(dead_code)]
    pub static ONCE: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    /// Whether [`again`] prints its cut.
    #[allow(dead_code)]
    pub static SHOW: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    /// What the last closed line over the surface had on its smaller side, and
    /// the least that is cut.
    #[allow(dead_code)] // (Only the library's own tests set it.)
    pub static AREA: std::cell::Cell<[f64; 2]> = const { std::cell::Cell::new([0.0; 2]) };
    /// How often a way over the surface was aimed at its end anew by more
    /// than the snapping distance there.
    #[allow(dead_code)] // (Only the library's own tests count.)
    pub static AIMED: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// The line over the surface once more with its points in reverse, for
/// information alone: see [`Seen::turned`].
#[cfg(test)]
#[allow(clippy::too_many_arguments)]
fn turned(
    before: &Mesh,
    after: &Mesh,
    r: &KnifeResult,
    pts: &[Point3],
    over: &KnifeOptions,
    thr: f64,
    what: &str,
    seen: &mut Seen,
) {
    let back: Vec<Point3> = pts.iter().rev().copied().collect();
    let mut m = before.clone();
    ALONE.set(true);
    let s = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        knife_surface(&mut m, &back, over)
    }));
    ALONE.set(false);
    let (which, off) = match s {
        Err(_) => (4, f64::INFINITY),
        Ok(Err(_)) => (3, 0.0),
        Ok(Ok(s)) => {
            let [a, b] = [places(after, &r.cut_edges), places(&m, &s.cut_edges)];
            let off = away_from(&a, &b).max(away_from(&b, &a)) / thr;
            match (off > 2.0 * 5.72, AIMED.get() > 0) {
                (false, _) => (0, off),
                (true, false) => (1, off),
                (true, true) => (2, off),
            }
        }
    };
    seen.turned[which] += 1;
    if which == 1 || which == 4 {
        seen.turned_off.push((off, what.to_string()));
    }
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

/// Where an open line may end, by what was drawn and the mesh before the cut
/// alone: where it leaves the mesh over an open border, and at its own first
/// and last point.
pub struct Exits {
    /// In space: where a stretch of the line crosses an open border, or, over
    /// the surface, its ends.
    ends: Vec<P3>,
    /// The ends of one drawn along a direction, as the viewer sees them.
    seen: Option<([P3; 2], Vec<P2>)>,
}

impl Exits {
    fn new(m: &Mesh, drawn: &Drawn, ends: Option<[Point3; 2]>, surface: bool) -> Exits {
        let mut out = Exits {
            ends: Vec::new(),
            seen: None,
        };
        let Some(ends) = ends else { return out };
        if surface {
            out.ends = ends.iter().flat_map(|&p| nearest_to(m, p)).collect();
            return out;
        }
        let at = ends.map(|p| drawn.at(p.map(|x| x as f64)));
        out.seen = Some(([drawn.u, drawn.v], at.to_vec()));
        // (From the same place as the ends.)
        let o = drawn.at([0.0; 3]);
        for p in out.seen.iter_mut().flat_map(|x| &mut x.1) {
            *p = [p[0] - o[0], p[1] - o[1]];
        }
        let open = |e: &EdgeId| [0, 1].iter().any(|&k| m.face(e.halfedge(k)).is_none());
        let rim: Vec<EdgeId> = m.edges().filter(open).collect();
        for e in places(m, &rim) {
            let [a, b] = e.map(|p| drawn.at(p));
            for &[c, d] in &drawn.line {
                let (u, v) = ([b[0] - a[0], b[1] - a[1]], [d[0] - c[0], d[1] - c[1]]);
                let by = u[0] * v[1] - u[1] * v[0];
                let w = [c[0] - a[0], c[1] - a[1]];
                let t = (w[0] * v[1] - w[1] * v[0]) / by;
                let s = (w[0] * u[1] - w[1] * u[0]) / by;
                // (At a corner of the border rounding may put it past the end.)
                if [t, s].iter().all(|x| (-1e-9..=1.0 + 1e-9).contains(x)) {
                    let p = std::array::from_fn(|k| e[0][k] + t * (e[1][k] - e[0][k]));
                    out.ends.push(p);
                }
            }
        }
        out
    }

    /// Whether `x` is at one of those places, up to the snapping distance.
    fn has(&self, x: P3, thr: f64) -> bool {
        let near = |p: P3| from_edge(x, [p; 2]) <= thr;
        self.ends.iter().any(|&p| near(p))
            || self.seen.as_ref().is_some_and(|([u, v], at)| {
                let q = [dot(x, *u), dot(x, *v)];
                at.iter().any(|p| (p[0] - q[0]).hypot(p[1] - q[1]) <= thr)
            })
    }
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

/// The place of `m` nearest to `p`, first, and all others as near but for
/// rounding (one for every triangle).
fn nearest_to(m: &Mesh, p: Point3) -> Vec<P3> {
    let p = p.map(|x| x as f64);
    let all = tris(m).into_iter().map(|t| t.1);
    let mut all: Vec<(f64, P3)> = all.map(|c| (away(p, c), foot(p, c))).collect();
    all.sort_by(|a, b| a.0.total_cmp(&b.0));
    let least = all[0];
    let size = (p.iter().chain(&least.1)).fold(0.0f64, |a, x| a.max(x.abs()));
    let step = 2.0 * f32::EPSILON as f64 * size;
    all.retain(|x| x.0 <= least.0 + step);
    all.into_iter().map(|x| x.1).collect()
}

/// The docs' rule for a cut of what is in sight along a closed line: what is in
/// sight by at least half is cut, or named as inside, and as it is measured at
/// some places, between two fifths and this it may go either way.
const MOST: f64 = 0.6;

/// Of a cut of what is in sight along `w`: whether a place is hidden, and how
/// much of something has to be for it to go one way alone.
#[derive(Clone, Copy)]
struct Sight<'a> {
    hides: &'a dyn Fn(P3) -> Option<bool>,
    much: f64,
    w: P3,
}

/// How much of some places, each with its weight, is surely in sight, and
/// surely hidden, by what is said of each.
fn shares(all: impl Iterator<Item = (Option<bool>, f64)>) -> [f64; 2] {
    let (mut sum, mut sure) = (0.0, [0.0; 2]);
    for (hidden, w) in all {
        sum += w;
        if let Some(hidden) = hidden {
            sure[usize::from(hidden)] += w;
        }
    }
    sure.map(|x| x / f64::max(sum, 1e-300))
}

/// The same of a part of a face, as large as it looks along `w`: some 400
/// places, not those the knife asks.
fn shown(tris: &[[P3; 3]], w: P3, sight: &dyn Fn(P3) -> Option<bool>) -> [f64; 2] {
    shares(spread(tris, w, 400.0).map(|(p, own)| (sight(p), own)))
}

/// Some `many` places spread evenly over triangles as they look along `w`,
/// each with how large what it stands for looks.
fn spread(tris: &[[P3; 3]], w: P3, many: f64) -> impl Iterator<Item = (P3, f64)> + '_ {
    let size = move |c: &[P3; 3]| dot(newell(c), w).abs();
    let all: f64 = tris.iter().map(size).sum();
    tris.iter().flat_map(move |c| {
        let own = size(c);
        let n = (many * own / all.max(1e-300)).sqrt().ceil().max(1.0) as usize;
        // (Its middles, cut into n by n of its own shape.)
        (0..n * n).map(move |k| {
            let (i, j) = (k / n, k % n);
            let (i, j) = match i + j < n {
                true => (i as f64 + 1.0 / 3.0, j as f64 + 1.0 / 3.0),
                // (The ones upside down.)
                false => (
                    (n - 1 - i) as f64 + 2.0 / 3.0,
                    (n - 1 - j) as f64 + 2.0 / 3.0,
                ),
            };
            let (x, y) = (i / n as f64, j / n as f64);
            let p = std::array::from_fn(|k| {
                c[0][k] + x * (c[1][k] - c[0][k]) + y * (c[2][k] - c[0][k])
            });
            (p, own / (n * n) as f64)
        })
    })
}

/// The same `cut` of the mesh numbered the other way round comes out the
/// same: the line within `far` all along, its loose ends, and in every face
/// how much of it is inside. (`either`: or outside.) So what is lost, moved
/// or taken for the other side in one of them shows, whatever the reason; a
/// fault that both have does not. Parts thinner than the margin may be there in
/// one alone: see [`Seen::slivers`]. Returns the place in [`Seen::again`], or
/// what is not the same.
///
/// What is let pass all the same is counted in [`Seen::let_pass`]. `sight`
/// (whether a place is hidden) is of a cut of only what is in sight. Along a
/// closed line what is between two and three fifths in sight may be cut or
/// not, named or not: that is the rule the docs state, and counted in
/// [`Seen::halves`]. Along an open one the middle of a piece decides, and of
/// one hidden or in sight by nine tenths that is taken to be sure.
#[allow(clippy::too_many_arguments)]
fn again(
    before: &Mesh,
    after: &Mesh,
    r: &KnifeResult,
    cut: &dyn Fn(&mut Mesh) -> Result<KnifeResult, KnifeError>,
    either: bool,
    [far, thr]: [f64; 2],
    sight: Option<Sight>,
    [meet, stops]: [&dyn Fn(P3) -> bool; 2],
    what: &str,
    seen: &mut Seen,
) -> Result<usize, String> {
    // (Twice the margin is some ten snapping distances: this is one in ten.)
    let Some(mut m) = renumbered(before, 0.01 * far, &mut seen.turns) else {
        return Ok(2);
    };
    ALONE.set(true);
    let own = AREA.get();
    let s = cut(&mut m);
    ALONE.set(false);
    let s = s.map_err(|e| {
        let areas = match e {
            KnifeError::NothingInside => areas(own, AREA.get()),
            _ => String::new(),
        };
        format!("{what}: numbered otherwise it is refused: {e:?} {areas}")
    })?;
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
    let mut passed = [false; 5];
    // What is let pass of the line: it may stop beside that, too.
    let mut only: Vec<[P3; 2]> = Vec::new();
    // The faces with that in them, where it is of the rule of halves.
    let mut free = vec![false; before.face_slots()];
    let half = sight.filter(|x| x.much == MOST);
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
        let mut lost: Vec<([P3; 2], P3, usize)> = Vec::new();
        for (i, &e) in lines[a].iter().enumerate() {
            let all: Vec<P3> = spots(e).into_iter().filter(missed).collect();
            if all.is_empty() {
                continue;
            }
            if says && all.iter().all(|&x| twice(x, i)) {
                passed[1] = true;
                only.push(e);
            } else {
                lost.push((e, all[0], i));
            }
        }
        // Each run of those that hang together.
        while let Some((e, x, i)) = lost.pop() {
            let mut own = vec![e];
            let mut edges = vec![i];
            while let Some(i) = (lost.iter())
                .position(|(e, ..)| own.iter().any(|o| e.iter().any(|p| o.contains(p))))
            {
                let (e, _, i) = lost.swap_remove(i);
                own.push(e);
                edges.push(i);
            }
            let hides = sight.is_some_and(|see| {
                let sure = shares(own.iter().flat_map(|&e| {
                    let long = from_edge(e[0], [e[1]; 2]);
                    spots(e).map(|p| ((see.hides)(p), long))
                }));
                sure.iter().all(|&x| x < see.much)
            });
            if !hides {
                return Err(format!("{what}: only {who} cuts at {x:?}"));
            }
            if half.is_some() {
                let (m, r) = [(after, r), (&m, &s)][a];
                let of = m.attr(AttrDomain::Face, "part_of").unwrap();
                let of = of.as_i32().unwrap();
                for e in edges.iter().map(|&i| r.cut_edges[i]) {
                    for f in [0, 1].iter().filter_map(|&k| m.face(e.halfedge(k))) {
                        free[of[f.index()] as usize] = true;
                    }
                }
            }
            passed[2] = true;
            only.extend(own);
        }
    }
    for (a, b) in [(0, 1), (1, 0)] {
        let who = names[a];
        // (Not so as near as that to where others of its pieces meet: it may
        // be on them in one and stop beside them in the other. Nor where two
        // stretches of what was drawn come together, as at every drawn point:
        // they may be one piece for a while in one, with its end there, and
        // two in the other. Then the other line is there, too, and both leave
        // the place the same ways. And a line may always end where the drawn
        // one leaves the mesh or ends itself.)
        for &x in &ends[a] {
            let mut near = ends[b].iter().chain(&forks[b]);
            let near = near.any(|&y| from_edge(x, [y; 2]) <= far);
            if near || stops(x) || only.iter().any(|&e| from_edge(x, e) <= far) {
                continue;
            }
            // (Nor at an edge the mesh had, shorter than the snapping distance,
            // that one line takes in and the other, as near, does not.)
            if short_edge(before, [after, &m][a], &[r, &s][a].cut_edges, x, thr).is_some_and(|e| {
                let near = |p: &P3| lines[b].iter().any(|&o| from_edge(*p, o) <= thr);
                e.iter().all(near)
            }) {
                passed[4] = true;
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
    let apart = |f: FaceId, other: bool| {
        let [(a, l), (b, o)] = [&inner[0], &inner[1]].map(|x| x[f.index()]);
        let whole = newell(&face(before, f));
        let b = if other { sub(whole, b) } else { b };
        let d = sub(a, b);
        (dot(d, d).sqrt(), 2.0 * far * (l.max(o) + 2.0 * far))
    };
    let wrong = |other: bool| -> Vec<FaceId> {
        let differs = |f: &FaceId| {
            let (d, most) = apart(*f, other);
            d > most
        };
        before.faces().filter(differs).collect()
    };
    let mut bad = wrong(false);
    if either && !bad.is_empty() && wrong(true).is_empty() {
        bad.clear();
    }
    if let Some(see) = half.filter(|_| !bad.is_empty()) {
        // By the parts that may be named or not, no more, and where the line
        // may part them or not.
        let mut may = vec![0.0; before.face_slots()];
        for m in [after, &m] {
            let of = m.attr(AttrDomain::Face, "part_of").unwrap();
            let of = of.as_i32().unwrap();
            let mut own: Vec<Vec<[P3; 3]>> = vec![Vec::new(); m.face_slots()];
            for (f, t) in tris(m) {
                own[f.index()].push(t);
            }
            for f in m.faces() {
                let o = of[f.index()] as usize;
                if bad.iter().any(|b| b.index() == o)
                    && (shown(&own[f.index()], see.w, see.hides).iter()).all(|&x| x < see.much)
                {
                    let n = newell(&face(m, f));
                    may[o] += dot(n, n).sqrt();
                }
            }
        }
        bad.retain(|&f| {
            let (d, most) = apart(f, false);
            !free[f.index()] && d > most + may[f.index()]
        });
        passed[2] = true;
    }
    if let Some(f) = bad.first() {
        return Err(format!(
            "{what}: numbered otherwise another part of {f:?} is inside"
        ));
    }
    if half.is_some() {
        seen.halves += usize::from(std::mem::take(&mut passed[2]));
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

/// A line over the surface hangs together and gets to the faces its first and
/// last point are on.
///
/// If it is drawn to such a point and straight back that stretch is left out,
/// and the cut says so: see [`turns_back`].
fn joined(
    before: &Mesh,
    after: &Mesh,
    r: &KnifeResult,
    (pts, closed): (&[Point3], bool),
    thr: f64,
    seen: &mut Seen,
    what: &str,
) {
    let along = &r.cut_edges[..];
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
    let tris = tris(before);
    for p in [pts[0], pts[pts.len() - 1]].map(|p| p.map(|x| x as f64)) {
        let far: Vec<f64> = tris.iter().map(|t| away(p, t.1)).collect();
        let least = far.iter().fold(f64::INFINITY, |a, &b| a.min(b));
        let own = |f| (tris.iter().zip(&far)).any(|(t, &d)| t.0 == f && d <= least + 2.0 * thr);
        let own: Vec<FaceId> = before.faces().filter(|&f| own(f)).collect();
        let there = along.iter().flat_map(two).any(|v| {
            let q = after.position(VertId::new(v as u32)).map(|x| x as f64);
            (tris.iter()).any(|t| own.contains(&t.0) && away(q, t.1) <= 5.72 * thr)
        });
        if there {
            continue;
        }
        // (By what is drawn alone; and the cut has to say so, too.)
        let at: Vec<P3> = pts.iter().map(|&p| nearest_to(before, p)[0]).collect();
        let on = nearest_to(before, p.map(|x| x as f32))[0];
        let back = turns_back(&at, closed, on, thr);
        assert!(
            back,
            "{what}: the line does not get to {own:?}, where {p:?} is"
        );
        assert!(
            r.doubled > 0,
            "{what}: what is drawn to {p:?} and back is left out unsaid"
        );
        seen.short_of += 1;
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

/// How near to an edge a line of sight is too near to tell.
fn hair(m: &Mesh) -> f64 {
    let (_, round) = snap(m, None);
    let size = m.bounding_box().unwrap().size().map(|x| x as f64);
    (2e-4 * dot(size, size).sqrt()).max(16.0 * round)
}

/// Whether a viewer sees `p`, a point of `m`, along `w`: not known where the
/// line of sight passes near an edge of what may hide it, or near to `p`.
fn hidden(tris: &[[P3; 3]], w: P3, p: P3, near: f64) -> Option<bool> {
    let mut sure = true;
    for c in tris {
        let n = newell(c);
        let long = dot(n, n).sqrt();
        let slope = dot(n, w);
        // (One without area, as at a corner on a straight side, hides nothing.)
        let flat = (0..3).any(|i| {
            let e = sub(c[(i + 1) % 3], c[i]);
            long <= 1e-9 * dot(e, e)
        });
        if flat {
            continue;
        }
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
/// A part that faces the viewer has to be named if three fifths of it are in
/// sight, and must not be if as much is hidden: see [`MOST`]. (But one with
/// some of it outside, where a hidden piece of the line was left out, is not
/// inside.)
#[allow(clippy::too_many_arguments)]
fn sides(
    before: &Mesh,
    after: &Mesh,
    drawn: &Drawn,
    through: bool,
    thr: f64,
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
    let hair = hair(before);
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
        let mut left = 1;
        let mut found = [false; 2];
        let mut looked = Vec::new();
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
            if !through && is_in && front < -1e-3 && bent(&old) < 0.1 * hair {
                // (Where all of those are, or none is, the others are too.)
                let hid: Vec<_> = looked.iter().map(sight).collect();
                let sure = match hid[0] {
                    Some(own) if hid.iter().all(|h| *h == hid[0]) => {
                        [!own, own].map(|x| f64::from(u8::from(x)))
                    }
                    _ => shown(&tris[f.index()], w, &|p| sight(&p)),
                };
                seen.shared[0] += 1;
                let out = |p: P3| {
                    let q = drawn.at(p);
                    drawn.off(q) > far && drawn.holds(q) != found[1]
                };
                let both = || spread(&tris[f.index()], w, 20_000.0).any(|x| out(x.0));
                if !said && sure[0] >= MOST && both() {
                    seen.shared[3] += 1;
                } else if sure.iter().all(|&x| x < MOST) {
                    seen.shared[1] += 1;
                    seen.shared[2] += usize::from(sure[0] + sure[1] < 0.8);
                } else {
                    assert!(
                        said == (sure[0] >= MOST),
                        "{what}: {f:?} is in sight by {:.2} and hidden by {:.2}, but named: {said}",
                        sure[0],
                        sure[1]
                    );
                }
            }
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

/// The docs' rule for the pieces of a closed line, in a cut of what is in
/// sight: see [`MOST`]. What the pieces are is not asked. If each one cut is in
/// sight by two fifths, so are all those of a face together; and if no more
/// than three fifths of any left out are, no more of all of them are. (But that
/// a piece in sight, joined to a hidden one where the line meets itself, goes
/// with it as a loose end: where it does the second is not asked.)
fn halves(
    before: &Mesh,
    after: &Mesh,
    cut: &[EdgeId],
    drawn: &Drawn,
    thr: f64,
    seen: &mut Seen,
    what: &str,
) {
    let of = after.attr(AttrDomain::Face, "part_of").unwrap();
    let of = of.as_i32().unwrap();
    let w = cross(drawn.u, drawn.v);
    let far = drawn.far * thr;
    let hair = hair(before);
    let all: Vec<[P3; 3]> = tris(before).into_iter().map(|t| t.1).collect();
    // (What was cut may be so far from the line, and before or behind the rim
    // of something by that.)
    let sight = |p: P3| hidden(&all, w, p, hair.max(far));
    let mut old: Vec<Option<Vec<P3>>> = vec![None; before.face_slots()];
    for f in before.faces() {
        let p = face(before, f);
        let faces = dot(unit(newell(&p)), w) < -0.05;
        old[f.index()] = (bent(&p) < 0.1 * hair && faces).then_some(p);
    }
    let along = |a: P3, b: P3| {
        let long = from_edge(a, [b; 2]);
        (0..32).map(move |k| -> (P3, f64) {
            let t = (k as f64 + 0.5) / 32.0;
            (std::array::from_fn(|k| a[k] + t * (b[k] - a[k])), long)
        })
    };
    // What was cut: inside each face together, and by itself along an edge.
    let mut own: Vec<Vec<[P3; 2]>> = vec![Vec::new(); old.len()];
    for (&e, at) in cut.iter().zip(places(after, cut)) {
        let two = [0, 1].map(|k| after.face(e.halfedge(k)).map(|f| of[f.index()] as usize));
        let flat = |f: &Option<usize>| f.is_none_or(|f| old[f].is_some());
        if two[0] == two[1] {
            own[two[0].unwrap()].push(at);
        } else if two.iter().all(flat) {
            let sure = shares(along(at[0], at[1]).map(|(p, w)| (sight(p), w)));
            assert!(
                sure[1] < MOST,
                "{what}: cut along {at:?}, hidden by {:.2}",
                sure[1]
            );
        }
    }
    for (f, own) in own.iter().enumerate() {
        if own.is_empty() || old[f].is_none() {
            continue;
        }
        let all = own.iter().flat_map(|&[a, b]| along(a, b));
        let sure = shares(all.map(|(p, w)| (sight(p), w)));
        seen.pieces[0] += 1;
        assert!(
            sure[1] < MOST,
            "{what}: the line is cut in face {f}, hidden by {:.2}",
            sure[1]
        );
    }
    // What was left out: where the line runs inside a part with its inside on
    // one side of it alone.
    for f in after.faces() {
        let Some(old) = &old[of[f.index()] as usize] else {
            continue;
        };
        let n = unit(newell(old));
        // (The place in the plane of the face seen at `q`.)
        let onto = |q: P2| -> P3 {
            let p: P3 = std::array::from_fn(|k| drawn.o[k] + q[0] * drawn.u[k] + q[1] * drawn.v[k]);
            let up = dot(sub(old[0], p), n) / dot(w, n);
            std::array::from_fn(|k| p[k] + up * w[k])
        };
        let rim: Vec<P2> = face(after, f).into_iter().map(|p| drawn.at(p)).collect();
        let rim: Vec<[P2; 2]> = (0..rim.len())
            .map(|i| [rim[i], rim[(i + 1) % rim.len()]])
            .collect();
        let mut runs: Vec<([P2; 2], Vec<(bool, P2)>)> = Vec::new();
        for &[a, b] in &drawn.line {
            let at = |t: f64| [a[0] + t * (b[0] - a[0]), a[1] + t * (b[1] - a[1])];
            let mut ends = vec![0.0, 1.0];
            ends.extend(rim.iter().filter_map(|&[c, d]| {
                let (x, y) = (side(c, d, a), side(c, d, b));
                ((x > 0.0) != (y > 0.0)).then(|| x / (x - y))
            }));
            ends.sort_by(f64::total_cmp);
            let long = (b[0] - a[0]).hypot(b[1] - a[1]).max(1e-300);
            let over = [far * (a[1] - b[1]) / long, far * (b[0] - a[0]) / long];
            for t in ends.windows(2) {
                if (t[1] - t[0]) * long <= 1e-3 * far || !odd(&rim, at(0.5 * (t[0] + t[1]))) {
                    continue;
                }
                let own = (0..32).map(|k| {
                    let q = at(t[0] + (k as f64 + 0.5) / 32.0 * (t[1] - t[0]));
                    let on = |s: f64| drawn.holds([q[0] + s * over[0], q[1] + s * over[1]]);
                    (on(1.0) != on(-1.0), q)
                });
                let own: Vec<(bool, P2)> = own.collect();
                // (The edges of a cutter inside its outline are not of it.)
                if drawn.cover.is_none() || own.iter().any(|x| x.0) {
                    runs.push(([at(t[0]), at(t[1])], own));
                }
            }
        }
        if !runs.iter().flat_map(|x| &x.1).any(|x| x.0) {
            continue;
        }
        // (Those that follow each other have one end in common.)
        let near = |[a, b]: [P2; 2], [c, d]: [P2; 2]| {
            let ends = [
                off([c, d], a),
                off([c, d], b),
                off([a, b], c),
                off([a, b], d),
            ];
            let cross = (side(a, b, c) > 0.0) != (side(a, b, d) > 0.0)
                && (side(c, d, a) > 0.0) != (side(c, d, b) > 0.0);
            let same = |x: P2, y: P2| (x[0] - y[0]).hypot(x[1] - y[1]) <= drawn.hair;
            let next = same(a, c) || same(a, d) || same(b, c) || same(b, d);
            !next && (cross || ends.iter().any(|&x| x <= 2.0 * far))
        };
        let meets = |(i, x): (usize, &([P2; 2], _))| runs[..i].iter().any(|y| near(x.0, y.0));
        if runs.iter().enumerate().any(meets) {
            seen.pieces[2] += 1;
            continue;
        }
        let (sight, onto, rim) = (&sight, &onto, &rim);
        let sure = shares(runs.iter().flat_map(|([a, b], own)| {
            let long = from_edge(onto(*a), [onto(*b); 2]);
            own.iter().map(move |&(parts, q)| {
                let known = parts && rim.iter().all(|&e| off(e, q) > far);
                (known.then(|| sight(onto(q))).flatten(), long)
            })
        }));
        seen.pieces[1] += 1;
        assert!(
            sure[0] < MOST,
            "{what}: the line is not cut in {f:?}, in sight by {:.2}",
            sure[0]
        );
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
