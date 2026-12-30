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

/// What [`run`] saw.
#[derive(Default, Debug)]
pub struct Seen {
    pub cuts: usize,
    pub refused: usize,
    /// Cuts with pieces of the line left out.
    pub short: usize,
    /// Cuts of meshes 0.1 to 10 in size within about 100 of the origin, and
    /// those of them with pieces left out: with a threshold given (up to a
    /// hundredth of the size), and with the default one.
    pub near: [usize; 2],
    pub near_short: [usize; 2],
    /// Cuts with pieces left out although the snapping distance is fine:
    /// there should be none.
    pub lost: Vec<String>,
    /// Split faces whose parts were laid flat and looked at one by one, how
    /// many of them are bent, and those folded over, which cannot be.
    pub laid: usize,
    pub laid_bent: usize,
    pub folded: usize,
    /// Cuts that left parts narrower than the snapping distance.
    /// With a threshold given, and with the default one.
    pub narrow: [usize; 2],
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
            self.narrow[k] += o.narrow[k];
        }
        self.lost.extend_from_slice(&o.lost);
        self.laid += o.laid;
        self.laid_bent += o.laid_bent;
        self.folded += o.folded;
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
        if kind == 0 {
            // (Lines over the surface still go the old way: the prototype is
            // for projected ones.)
            continue;
        }
        seen.cuts += 1;
        let (f, most) = (m.num_faces() as u64, most.expect("predicted"));
        assert!(
            f == most || kind == 0 && f < most,
            "{what}: {f} faces, {most} predicted"
        );
        let whole = closed(&before);
        let thr = kept(&before, &m, from, threshold, &mut seen, &what);
        // A closed line right through a closed mesh has no ends anywhere.
        let ends = whole && o.through && (back || kind == 2);
        let gone = r.skipped + if ends && kind > 0 { r.trimmed } else { 0 };
        // Only where faces are no wider than a few snapping distances may a
        // piece find no place.
        if gone > 0 && (kind > 0 || thr <= COARSE * s as f64) {
            seen.lost.push(format!("{what}: {gone} pieces left out"));
        }
        // At ordinary sizes near the origin.
        let near = far <= 100.0 && (0.1..=10.0).contains(&s);
        let own = usize::from(threshold.is_none());
        if near {
            seen.near[own] += 1;
        }
        seen.narrow[own] += usize::from(r.narrow > 0);
        if gone > 0 {
            seen.short += 1;
            seen.near_short[own] += usize::from(near);
        }
    }
    seen
}

/// Compares the mesh before and after a cut. Returns the snapping distance.
fn kept(
    before: &Mesh,
    after: &Mesh,
    from: Point3,
    threshold: Option<f32>,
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

/// A snapping distance this large, as a share of the mesh, may leave pieces
/// out.
const COARSE: f64 = 1e-3;
