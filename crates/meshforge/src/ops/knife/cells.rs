//! Splitting faces along the bits of a line: what the line is in each
//! triangle of a face is worked out exactly, in whole numbers, and gives a
//! net of small cells that fills the face. Joining cells wherever the line
//! does not run gives the parts. Nothing can leave a triangle and cells are
//! only ever joined, so whatever the line does the parts fill the face, and
//! a count taken from the same net is the number of faces the cut leaves.
//!
//! Distances play a part only before that: points on an edge or a diagonal
//! within the threshold of each other become one, once for the whole edge,
//! and a line is led over ends of lines beside it, once, from where they all
//! were at first.

use super::super::exact::{lerp_point, HPoint, Proj};
use super::super::loop_cut::split_edge;
use super::super::poly2::{blend_into, blend_vertex};
use super::super::util::dup_face;
use super::fan::{pos64, unit, vcross, vdot, vlen, vlerp, vnear, vsub, At, Bit, Fan, Run, N, V};
use super::index::Segments;
use super::{KnifeEnds, KnifeError, KnifeResult, Work};
use crate::handles::{EdgeId, FaceId, VertId};
use crate::hash::FxHashMap;
use crate::math::Point3;
use crate::mesh::{Mesh, NONE};

/// A face and the bits of the line in it.
pub(super) struct Cut {
    pub(super) fan: Fan,
    pub(super) bits: Vec<Bit>,
}

/// Splits `mesh` along `cuts` (`inside` of the result is left empty). A
/// refused cut leaves the mesh as it was.
pub(super) fn apply(
    mesh: &mut Mesh,
    cuts: Vec<Cut>,
    thr: f64,
    ends: KnifeEnds,
    work: &mut Work,
) -> Result<KnifeResult, KnifeError> {
    Ok(Plan::new(mesh, cuts, thr, ends, work)?.cut(mesh))
}

/// How many faces cutting along `cuts` leaves.
pub(super) fn count_faces(
    mesh: &Mesh,
    cuts: Vec<Cut>,
    thr: f64,
    ends: KnifeEnds,
) -> Result<u64, KnifeError> {
    let plan = Plan::new(mesh, cuts, thr, ends, &mut Work::new())?;
    let more = plan.faces.iter().map(|x| x.1.cells.len() as u64 - 1);
    Ok(mesh.num_faces() as u64 + more.sum::<u64>())
}

/// Points of the line on one edge or diagonal that become one.
struct Split {
    /// Mesh edge, or wire of a face.
    e: u32,
    /// The last of them.
    to: i64,
    /// Where the point goes; [`N`] steps are the whole edge.
    t: i64,
    /// Its id: a new one or an end of the edge.
    vert: u32,
}

/// Joins the points `at` on edges, each within the threshold of the last.
/// `ends`: ids and places of an edge's ends; new ids count up from `id`,
/// from the far end of each edge.
fn join(
    mut at: Vec<(u32, i64)>,
    thr: f64,
    mut id: u32,
    ends: impl Fn(u32) -> [(u32, V); 2],
) -> Vec<Split> {
    at.sort_unstable();
    let mut out: Vec<Split> = Vec::new();
    for c in at.chunk_by(|a, b| a.0 == b.0) {
        let e = c[0].0;
        let [a, b] = ends(e);
        let tol = (thr / vlen(vsub(b.1, a.1)).max(1e-300) * N as f64).min(N as f64);
        let tol = (tol as i64).max(1);
        let first = out.len();
        for c in c.chunk_by(|a, b| b.1 - a.1 <= tol) {
            let (from, to) = (c[0].1, c[c.len() - 1].1);
            let t = (from + to) / 2;
            let vert = match t {
                t if t <= tol.min(N / 4) => a.0,
                t if t >= N - tol.min(N / 4) => b.0,
                _ => NONE,
            };
            out.push(Split { e, to, t, vert });
        }
        for s in out[first..].iter_mut().rev().filter(|s| s.vert == NONE) {
            s.vert = id;
            id += 1;
        }
    }
    out
}

fn find(splits: &[Split], e: u32, t: i64) -> u32 {
    splits[splits.partition_point(|s| (s.e, s.to) < (e, t))].vert
}

/// All a cut will do, worked out before the mesh is touched.
struct Plan {
    /// By edge and place on it.
    splits: Vec<Split>,
    faces: Vec<(Fan, Parts)>,
}

impl Plan {
    fn new(
        mesh: &Mesh,
        mut cuts: Vec<Cut>,
        thr: f64,
        ends: KnifeEnds,
        work: &mut Work,
    ) -> Result<Plan, KnifeError> {
        if ends == KnifeEnds::Extend {
            for c in &mut cuts {
                extend(mesh, c, thr, work)?;
            }
        }
        let mut at = Vec::new();
        for c in &cuts {
            for x in c.bits.iter().flat_map(|b| [b.a, b.b]) {
                if let At::Wire { w, t } = x {
                    if c.fan.is_edge(w) {
                        at.push((c.fan.hs[w as usize] >> 1, t));
                    }
                }
            }
        }
        let splits = join(at, thr, mesh.v_he.len() as u32, |e| {
            [0, 1].map(|k| {
                let v = mesh.he[2 * e as usize + k].from;
                (v, pos64(mesh, v))
            })
        });
        let mut faces = Vec::with_capacity(cuts.len());
        for c in cuts {
            let parts = Net::new(mesh, &c, &splits, thr, work)?.parts(mesh, ends, work)?;
            faces.push((c.fan, parts));
        }
        Ok(Plan { splits, faces })
    }

    fn cut(self, mesh: &mut Mesh) -> KnifeResult {
        let mut res = KnifeResult::default();
        // In the order of the new ids.
        let old = mesh.v_he.len() as u32;
        for c in self.splits.chunk_by(|a, b| a.e == b.e) {
            let mut done = 1.0;
            let at: Vec<Point3> = c.iter().map(|s| place(mesh, s)).collect();
            // From the far end, so half-edge 2e stays the first part.
            for (s, &at) in c.iter().zip(&at).rev().filter(|x| x.0.vert >= old) {
                let t = s.t as f64 / N as f64;
                let m = split_edge(mesh, 2 * s.e, (t / done) as f32);
                debug_assert_eq!(m, s.vert);
                mesh.pos[m as usize] = at;
                done = t;
                res.new_vertices.push(VertId(m));
            }
        }
        for (fan, parts) in &self.faces {
            parts.cut(mesh, fan, &mut res);
        }
        res.cut_edges.sort_unstable();
        res.cut_edges.dedup();
        res
    }
}

/// Where a new vertex on an edge is, rounded as the mesh will have it.
fn place(mesh: &Mesh, s: &Split) -> Point3 {
    let [a, b] = [0, 1].map(|k| pos64(mesh, mesh.he[2 * s.e as usize + k].from));
    vlerp(a, b, s.t as f64 / N as f64).map(|x| x as f32)
}

/// Carries every loose end inside the face straight on to its outline. An
/// end on another piece (a line back at its first point) is not loose.
fn extend(mesh: &Mesh, c: &mut Cut, thr: f64, work: &mut Work) -> Result<(), KnifeError> {
    let fan = &c.fan;
    let key = |k: u32, x: At| match x {
        At::In { key, .. } => Some((k, key)),
        _ => None,
    };
    let mut uses: Vec<(u32, u32)> = (c.bits.iter())
        .flat_map(|b| [key(b.tri, b.a), key(b.tri, b.b)])
        .flatten()
        .collect();
    uses.sort_unstable();
    let mut add = Vec::new();
    for (i, b) in c.bits.iter().enumerate() {
        for (x, y) in [(b.a, b.b), (b.b, b.a)] {
            let Some(id) = key(b.tri, x) else { continue };
            let first = uses.partition_point(|u| *u < id);
            if uses.get(first + 1) == Some(&id) {
                continue;
            }
            let k = b.tri as usize;
            let (p, from) = (fan.point(mesh, k, x), fan.point(mesh, k, y));
            work.step(8 * c.bits.len())?;
            if c.bits.iter().enumerate().any(|(j, o)| {
                let ends = [o.a, o.b];
                let near = || {
                    let [a, b] = ends.map(|x| fan.point(mesh, k, x));
                    vnear(a, b, p).1 <= thr
                };
                j != i && o.tri == b.tri && near()
            }) {
                continue;
            }
            let normal = |k: usize| {
                let [a, b, c] = fan.tris[k].map(|c| fan.corner(mesh, c));
                unit(vcross(vsub(b, a), vsub(c, a)))
            };
            let mut dir = vsub(p, from);
            let plane = vcross(dir, normal(k));
            let (mut k, mut at) = (k, x);
            for _ in 0..fan.tris.len() + 4 {
                let back = dir.map(|x| -x);
                let Some(to) = (fan.onward(mesh, k, at, dir, thr))
                    .or_else(|| fan.onward(mesh, k, at, back, thr).filter(|_| at != x))
                else {
                    break;
                };
                add.push(Bit {
                    tri: k as u32,
                    a: at,
                    b: to,
                    run: Run::Odd,
                });
                let At::Wire { w, .. } = to else { break };
                if fan.is_edge(w) {
                    break;
                }
                let two = fan.at[w as usize];
                k = two[usize::from(two[0] == k as u32)] as usize;
                let d = vcross(normal(k), plane);
                dir = if vlen(d) > 0.0 { d } else { dir };
                at = to;
            }
        }
    }
    c.bits.extend(add);
    Ok(())
}

/// What a node of the net is.
#[derive(Clone, Copy, PartialEq)]
enum Kind {
    /// On the face's outline.
    Outline,
    /// An end of a line inside.
    End,
    /// Where lines cross each other or a diagonal: not worth a vertex if only
    /// one line goes on.
    Pass,
}

struct Node {
    kind: Kind,
    p: V,
    /// The corners it lies between, and how much of each is in it.
    of: ([u32; 3], [f64; 3]),
}

/// A face's cells: a net of nodes and edges. Every edge has two sides
/// ("darts"), each running round the cell on its left.
#[derive(Default)]
struct Net {
    nodes: Vec<Node>,
    /// Corners and new vertices on the edges, once round.
    ring: Vec<u32>,
    /// Vertices of the nodes on the outline.
    verts: Vec<u32>,
    from: Vec<u32>,
    next: Vec<u32>,
    prev: Vec<u32>,
    /// The other side, or [`NONE`] on the outline.
    twin: Vec<u32>,
    /// Whether the line runs here, and how.
    line: Vec<bool>,
    run: Vec<Run>,
    dead: Vec<bool>,
    /// The cell of each dart, through [`Net::cell`].
    cell: Vec<u32>,
    /// Of each cell the one it was joined to, how many darts it has, and one
    /// of them.
    up: Vec<u32>,
    size: Vec<u32>,
    dart: Vec<u32>,
    /// Darts by the node they start at.
    first: Vec<u32>,
    out: Vec<u32>,
    thr: f64,
    /// How far off a straight line a node may be and go.
    play: f64,
    /// Four rounding steps.
    round: f64,
    /// The area of every cell as a vector, and its length round. (Only for
    /// assertions.)
    pieces: Vec<(V, f64)>,
}

/// `a / b` against `c / d` (positive denominators).
fn less(a: (i64, i64), b: (i64, i64)) -> std::cmp::Ordering {
    (a.0 as i128 * b.1 as i128).cmp(&(b.0 as i128 * a.1 as i128))
}

type P = [i64; 2];

fn orient(a: P, b: P, c: P) -> i64 {
    (b[0] - a[0]) * (c[1] - a[1]) - (b[1] - a[1]) * (c[0] - a[0])
}

/// How far along `a-b` the point `c` of that line lies, if between them.
fn along(a: P, b: P, c: P) -> Option<(i64, i64)> {
    let k = usize::from((b[0] - a[0]).abs() < (b[1] - a[1]).abs());
    let (d, r) = (b[k] - a[k], c[k] - a[k]);
    let (d, r) = if d < 0 { (-d, -r) } else { (d, r) };
    (r > 0 && r < d).then_some((r, d))
}

/// Every edge named once.
fn once(line: &mut Vec<([u32; 2], Run)>) {
    line.sort_unstable_by_key(|x| x.0);
    line.dedup_by(|x, kept| {
        let same = x.0 == kept.0;
        if same {
            kept.1 = kept.1.and(x.1);
        }
        same
    });
}

impl Net {
    fn new(
        mesh: &Mesh,
        c: &Cut,
        splits: &[Split],
        thr: f64,
        work: &mut Work,
    ) -> Result<Net, KnifeError> {
        let fan = &c.fan;
        let n = fan.hs.len() as u32;
        let mut net = Net {
            thr,
            ..Default::default()
        };
        for i in 0..n {
            net.node(Kind::Outline, fan.corner(mesh, i), [i; 3], [1.0, 0.0, 0.0]);
        }
        net.verts.extend_from_slice(&fan.vs);
        let normal = unit(mesh.face_newell(FaceId(fan.f)).map(|x| x as f64));
        let (mut off, mut far) = (0.0f64, 0.0f64);
        for x in &net.nodes {
            off = off.max(vdot(vsub(x.p, net.nodes[0].p), normal).abs());
            far = x.p.iter().fold(far, |m, x| m.max(x.abs()));
        }
        net.round = 4.0 * far * f32::EPSILON as f64;
        // On a flat face what is straight is so up to rounding.
        net.play = match off + 3.0 * far * f32::EPSILON as f64 {
            x if off <= thr => x,
            _ => thr,
        };
        // The points on each wire, from its first end.
        let mut on: Vec<Vec<(i64, u32)>> = vec![Vec::new(); fan.wires.len()];
        let old = mesh.v_he.len() as u32;
        for w in 0..n {
            net.ring.push(w);
            let e = fan.hs[w as usize] >> 1;
            let first = splits.partition_point(|s| s.e < e);
            for s in splits[first..].iter().take_while(|s| s.e == e) {
                if s.vert >= old {
                    let p = place(mesh, s).map(|x| x as f64);
                    let ([a, b], t) = (fan.wires[w as usize], s.t as f64 / N as f64);
                    let id = net.node(Kind::Outline, p, [a, b, b], [1.0 - t, t, 0.0]);
                    net.verts.push(s.vert);
                    on[w as usize].push((s.t, id));
                }
            }
            let ids = on[w as usize].iter().map(|x| x.1);
            if fan.wires[w as usize][0] == w {
                net.ring.extend(ids);
            } else {
                net.ring.extend(ids.rev());
            }
        }
        let at = (c.bits.iter().flat_map(|b| [b.a, b.b])).filter_map(|x| match x {
            At::Wire { w, t } if !fan.is_edge(w) => Some((w, t)),
            _ => None,
        });
        let inner = join(at.collect(), thr, net.nodes.len() as u32, |w| {
            fan.wires[w as usize].map(|c| (c, fan.corner(mesh, c)))
        });
        // (In the order of their ids.)
        let mut new: Vec<&Split> = (inner.iter())
            .filter(|s| s.vert >= net.nodes.len() as u32)
            .collect();
        new.sort_unstable_by_key(|s| s.vert);
        for s in new {
            let [a, b] = fan.wires[s.e as usize];
            let t = s.t as f64 / N as f64;
            let p = vlerp(fan.corner(mesh, a), fan.corner(mesh, b), t);
            net.node(Kind::Pass, p, [a, b, b], [1.0 - t, t, 0.0]);
        }
        for s in inner.iter().filter(|s| s.vert >= n) {
            on[s.e as usize].push((s.t, s.vert));
        }
        // Where a point of the line has its node.
        let mut split: Vec<(u32, u32)> = net.verts.iter().zip(0..).map(|(&v, i)| (v, i)).collect();
        split.drain(..n as usize);
        split.sort_unstable();
        let node = |x: At| match x {
            At::Corner(c) => c,
            At::Wire { w, t } if fan.is_edge(w) => {
                let v = find(splits, fan.hs[w as usize] >> 1, t);
                if v >= old {
                    let k = split.binary_search_by_key(&v, |x| x.0);
                    split[k.expect("on this face")].1
                } else {
                    // (By corner: the face may meet a vertex twice.)
                    let two = fan.wires[w as usize];
                    two[usize::from(net.verts[two[0] as usize] != v)]
                }
            }
            At::Wire { w, t } => find(&inner, w, t),
            At::In { .. } => NONE,
        };
        let mut bits: Vec<(u32, [(u32, At); 2], Run)> = (c.bits.iter())
            .map(|b| (b.tri, [b.a, b.b].map(|x| (node(x), x)), b.run))
            .collect();
        bits.sort_by_key(|b| b.0);

        let mut cells: Vec<Vec<u32>> = Vec::new();
        let mut line: Vec<([u32; 2], Run)> = Vec::new();
        let mut rest = &bits[..];
        for k in 0..fan.tris.len() {
            let own = rest.partition_point(|b| b.0 == k as u32);
            let (own, after) = rest.split_at(own);
            rest = after;
            let first = cells.len();
            let t = Triangle::new(fan, k, &on);
            t.cells(mesh, fan, own, &mut net, &mut cells, &mut line, work)?;
            debug_assert!(net.fills(fan.tris[k], &cells[first..]), "{:?}", fan.f);
            debug_assert!(net.keeps_volume(fan.tris[k], &cells[first..]), "volume");
        }
        if cfg!(debug_assertions) {
            net.pieces = cells.iter().map(|c| net.newell(c)).collect();
        }
        once(&mut line);
        net.connect(&cells, &line);
        Ok(net)
    }

    fn node(&mut self, kind: Kind, p: V, c: [u32; 3], w: [f64; 3]) -> u32 {
        self.nodes.push(Node {
            kind,
            p,
            of: (c, w),
        });
        self.nodes.len() as u32 - 1
    }

    /// Whether the cells, laid out in the triangle's own coordinates, are all
    /// the right way up and together as large as it. (Only asserted.)
    fn fills(&self, t: [u32; 3], cells: &[Vec<u32>]) -> bool {
        let at = |x: u32| {
            let (c, w) = &self.nodes[x as usize].of;
            let share = |i: usize| -> f64 {
                let own = c.iter().zip(w).filter(|x| *x.0 == t[i]);
                own.map(|x| x.1).sum()
            };
            [share(1), share(2)]
        };
        let mut sum = 0.0;
        let up = cells.iter().all(|c| {
            let p: Vec<[f64; 2]> = c.iter().map(|&x| at(x)).collect();
            let a: f64 = (1..p.len() - 1)
                .map(|i| {
                    let [u, v] = [p[i], p[i + 1]].map(|q| [q[0] - p[0][0], q[1] - p[0][1]]);
                    u[0] * v[1] - u[1] * v[0]
                })
                .sum();
            sum += a;
            a > -1e-14
        });
        up && (sum - 1.0).abs() < 1e-9
    }

    /// Twice the area of an outline as a vector, and its length.
    fn newell(&self, c: &[u32]) -> (V, f64) {
        let p = |i: usize| {
            self.nodes[c[i % c.len()] as usize]
                .p
                .map(|x| x as f32 as f64)
        };
        let (mut n, mut len) = ([0.0; 3], 0.0);
        for i in 0..c.len() {
            let x = vcross(vsub(p(i), p(0)), vsub(p(i + 1), p(0)));
            n = std::array::from_fn(|k| n[k] + x[k]);
            len += vlen(vsub(p(i + 1), p(i)));
        }
        (n, len)
    }

    /// Whether the cells of a triangle, with their nodes where the mesh will
    /// have them, enclose the volume with a point that it does: none but for
    /// rounding, seen from one of its corners. (Only asserted.)
    fn keeps_volume(&self, t: [u32; 3], cells: &[Vec<u32>]) -> bool {
        let at = |x: u32| self.nodes[x as usize].p.map(|x| x as f32 as f64);
        let (whole, around) = self.newell(&t);
        let six: f64 = (cells.iter())
            .map(|c| vdot(vsub(at(c[0]), at(t[0])), self.newell(c).0))
            .sum();
        six.abs() <= 3.0 * self.round * (vlen(whole) + self.round * around) + 1e-300
    }

    /// Whether the parts are what their cells are together: the area of each
    /// as a vector is the sum of theirs. (Only asserted.)
    fn adds_up(&mut self, parts: &[u32]) -> bool {
        let mut sums = vec![([0.0; 3], 0.0); self.up.len()];
        for k in 0..self.pieces.len() {
            let mut c = k;
            while self.up[c] as usize != c {
                c = self.up[c] as usize;
            }
            let (n, len) = self.pieces[k];
            let s: &mut (V, f64) = &mut sums[c];
            s.0 = std::array::from_fn(|k| s.0[k] + n[k]);
            s.1 += len;
        }
        parts.iter().all(|&d| {
            let (mut c, mut at) = (Vec::new(), d);
            loop {
                c.push(self.from[at as usize]);
                at = self.next[at as usize];
                if at == d {
                    break;
                }
            }
            let own = self.newell(&c).0;
            let (n, len) = sums[self.cell(d) as usize];
            vlen(vsub(own, n)) <= 4.0 * (self.round + self.play) * len
        })
    }

    /// Builds the darts of `cells` (nodes once round, counter-clockwise).
    fn connect(&mut self, cells: &[Vec<u32>], line: &[([u32; 2], Run)]) {
        let mut sides: Vec<([u32; 2], u32)> = Vec::new();
        for (k, c) in cells.iter().enumerate() {
            let first = self.from.len() as u32;
            let m = c.len() as u32;
            for (i, &x) in (0..m).zip(c) {
                let y = c[((i + 1) % m) as usize];
                sides.push(([x.min(y), x.max(y)], first + i));
                self.from.push(x);
                self.next.push(first + (i + 1) % m);
                self.prev.push(first + (i + m - 1) % m);
                self.cell.push(k as u32);
            }
            self.up.push(k as u32);
            self.size.push(m);
            self.dart.push(first);
        }
        let n = self.from.len();
        self.twin = vec![NONE; n];
        self.line = vec![false; n];
        self.run = vec![Run::Even; n];
        self.dead = vec![false; n];
        sides.sort_unstable();
        for two in sides.chunk_by(|a, b| a.0 == b.0) {
            debug_assert!(two.len() <= 2, "an edge has two sides");
            if let Ok(k) = line.binary_search_by_key(&two[0].0, |x| x.0) {
                for x in two {
                    self.line[x.1 as usize] = true;
                    self.run[x.1 as usize] = line[k].1;
                }
            }
            if let [a, b] = two {
                self.twin[a.1 as usize] = b.1;
                self.twin[b.1 as usize] = a.1;
            }
        }
        self.first = vec![0; self.nodes.len() + 1];
        for &x in &self.from {
            self.first[x as usize + 1] += 1;
        }
        for i in 1..self.first.len() {
            self.first[i] += self.first[i - 1];
        }
        let mut at = self.first.clone();
        self.out = vec![0; n];
        for (d, &x) in (0..).zip(&self.from) {
            self.out[at[x as usize] as usize] = d;
            at[x as usize] += 1;
        }
    }

    /// Edges at `x`, as the darts that start there.
    fn darts(&self, x: u32) -> impl Iterator<Item = u32> + '_ {
        let r = self.first[x as usize] as usize..self.first[x as usize + 1] as usize;
        (self.out[r].iter().copied()).filter(|&d| !self.dead[d as usize])
    }
    fn to(&self, d: u32) -> u32 {
        self.from[self.next[d as usize] as usize]
    }
    fn is_outline(&self, x: u32) -> bool {
        self.nodes[x as usize].kind == Kind::Outline
    }
    fn long(&self, d: u32) -> f64 {
        let [a, b] = [self.from[d as usize], self.to(d)].map(|x| self.nodes[x as usize].p);
        vlen(vsub(a, b))
    }
    fn cell(&mut self, d: u32) -> u32 {
        let mut c = self.cell[d as usize];
        while self.up[c as usize] != c {
            let up = self.up[c as usize];
            self.up[c as usize] = self.up[up as usize];
            c = up;
        }
        self.cell[d as usize] = c;
        c
    }

    /// Takes away loose ends of the line (with [`KnifeEnds::Join`] only
    /// stubs); returns how many.
    fn trim(&mut self, ends: KnifeEnds) -> ([usize; 2], [[usize; 2]; 3]) {
        let mut trimmed = [0; 2];
        let mut stubs = [[0; 2]; 3];
        let lines =
            |s: &Net, x: u32| -> Vec<u32> { s.darts(x).filter(|&d| s.line[d as usize]).collect() };
        for i in self.verts.len() as u32..self.nodes.len() as u32 {
            let mut at = i;
            while !self.is_outline(at) {
                let &[d] = &lines(self, at)[..] else { break };
                if self.run[d as usize] != Run::Link {
                    break;
                }
                self.line[d as usize] = false;
                self.line[self.twin[d as usize] as usize] = false;
                at = self.to(d);
            }
        }
        for i in self.verts.len() as u32..self.nodes.len() as u32 {
            if lines(self, i).len() != 1 {
                continue;
            }
            // The loose part up to a branch or the outline.
            let (mut run, mut len, mut d) = (Vec::new(), 0.0, lines(self, i)[0]);
            loop {
                run.push(d);
                len += self.long(d);
                let at = self.to(d);
                let on = lines(self, at);
                if self.is_outline(at) || on.len() != 2 {
                    break;
                }
                d = on[usize::from(on[0] == self.twin[d as usize])];
            }
            // A corner a hair past an edge leaves a stub: not an end of the
            // line, and never worth keeping.
            let stub = len <= 8.0 * self.thr;
            if ends == KnifeEnds::Join && !stub {
                continue;
            }
            let has = |x: Run| run.iter().any(|&d| self.run[d as usize] == x);
            match (has(Run::Odd), has(Run::Even)) {
                (false, false) => {}
                _ if stub => {
                    let k = usize::from(self.nodes[i as usize].kind != Kind::End);
                    let long = len / self.thr;
                    stubs[0][k] += 1;
                    stubs[1][k] += usize::from(long > 1.0);
                    stubs[2][k] = stubs[2][k].max((long * 1000.0) as usize);
                }
                (true, _) => trimmed[0] += 1,
                _ => trimmed[1] += 1,
            }
            for d in run {
                self.line[d as usize] = false;
                self.line[self.twin[d as usize] as usize] = false;
            }
        }
        (trimmed, stubs)
    }

    /// Joins the cells on both sides of dart `d` unless a node would then be
    /// met twice on the way round.
    fn merge(&mut self, d: u32, work: &mut Work) -> Result<(), KnifeError> {
        if self.dead[d as usize] {
            return Ok(());
        }
        let [l, r] = [d, self.twin[d as usize]].map(|d| self.cell(d));
        if l == r {
            return Ok(());
        }
        // On both ways over nodes with nothing else: they go too.
        let alone = |s: &Net, x: u32| !s.is_outline(x) && s.darts(x).count() == 2;
        let (mut first, mut last, mut shared) = (d, d, 2);
        while alone(self, self.from[first as usize]) {
            first = self.prev[first as usize];
            shared += 1;
            if self.line[first as usize] || first == d {
                return Ok(());
            }
        }
        while alone(self, self.to(last)) {
            last = self.next[last as usize];
            shared += 1;
            if self.line[last as usize] {
                return Ok(());
            }
        }
        let (small, other) = if self.size[l as usize] <= self.size[r as usize] {
            (l, r)
        } else {
            (r, l)
        };
        work.step(4 * self.size[small as usize] as usize)?;
        let start = self.dart[small as usize];
        let (mut at, mut both) = (start, 0);
        loop {
            let x = self.from[at as usize];
            let near: Vec<u32> = self.darts(x).collect();
            if near.into_iter().any(|d| self.cell(d) == other) {
                both += 1;
                if both > shared {
                    return Ok(());
                }
            }
            at = self.next[at as usize];
            if at == start {
                break;
            }
        }
        let (tf, tl) = (self.twin[first as usize], self.twin[last as usize]);
        let (a0, a1) = (self.prev[first as usize], self.next[tf as usize]);
        let (b0, b1) = (self.prev[tl as usize], self.next[last as usize]);
        let mut x = first;
        loop {
            self.dead[x as usize] = true;
            self.dead[self.twin[x as usize] as usize] = true;
            if x == last {
                break;
            }
            x = self.next[x as usize];
        }
        self.link(a0, a1);
        self.link(b0, b1);
        self.up[small as usize] = other;
        self.size[other as usize] += self.size[small as usize];
        self.size[other as usize] -= 2 * (shared as u32 - 1);
        self.dart[other as usize] = a0;
        Ok(())
    }

    fn link(&mut self, a: u32, b: u32) {
        self.next[a as usize] = b;
        self.prev[b as usize] = a;
    }

    /// Takes node `x` out of the line going through it.
    fn straighten(&mut self, mesh: &Mesh, x: u32) {
        let two: Vec<u32> = self.darts(x).collect();
        let &[y, z] = &two[..] else { return };
        if self.nodes[x as usize].kind != Kind::Pass
            || self.line[y as usize] != self.line[z as usize]
        {
            return;
        }
        let (a, b) = (self.to(y), self.to(z));
        let [p, q, r] = [a, b, x].map(|x| self.nodes[x as usize].p);
        if vnear(p, q, r).1 > self.play {
            return;
        }
        // The two would be joined twice.
        let far = |d: u32| self.to(d) == b || self.from[self.prev[d as usize] as usize] == b;
        if self.darts(a).any(far) || self.joined(mesh, a, b) {
            return;
        }
        let (ty, tz) = (self.twin[y as usize], self.twin[z as usize]);
        for (t, on) in [(ty, z), (tz, y)] {
            let after = self.next[on as usize];
            self.link(t, after);
            self.dead[on as usize] = true;
            let c = self.cell(on) as usize;
            self.size[c] -= 1;
            self.dart[c] = t;
        }
        self.twin[ty as usize] = tz;
        self.twin[tz as usize] = ty;
    }

    /// Whether an edge of the mesh joins two nodes already.
    fn joined(&self, mesh: &Mesh, a: u32, b: u32) -> bool {
        let old = |x: u32| {
            let v = self.verts.get(x as usize).copied();
            v.filter(|&v| (v as usize) < mesh.v_he.len())
        };
        match (old(a), old(b)) {
            (Some(a), Some(b)) => mesh.find_halfedge(VertId(a), VertId(b)).is_some(),
            _ => false,
        }
    }

    /// Joins the cells the line does not part.
    fn parts(mut self, mesh: &Mesh, ends: KnifeEnds, work: &mut Work) -> Result<Parts, KnifeError> {
        let (trimmed, stubs) = self.trim(ends);
        // First those to nodes that go with them, then the longest: what must
        // stay, so that no part has a hole, is short.
        let pass = |d: u32| {
            let ends = [self.from[d as usize], self.to(d)];
            ends.iter()
                .any(|&x| self.nodes[x as usize].kind == Kind::Pass)
        };
        let mut inner: Vec<(bool, f64, u32)> = (0..self.from.len() as u32)
            .filter(|&d| self.twin[d as usize] != NONE && d < self.twin[d as usize])
            .filter(|&d| !self.line[d as usize])
            .map(|d| (pass(d), self.long(d), d))
            .collect();
        inner.sort_unstable_by(|a, b| {
            let long = b.1.total_cmp(&a.1);
            b.0.cmp(&a.0).then(long).then(a.2.cmp(&b.2))
        });
        for (_, _, d) in inner {
            self.merge(d, work)?;
        }
        for x in self.verts.len() as u32..self.nodes.len() as u32 {
            self.straighten(mesh, x);
        }
        // The cell at the face's first corner stays the face.
        let ring: Vec<u32> = (0..self.from.len() as u32)
            .filter(|&d| self.twin[d as usize] == NONE)
            .collect();
        let zero = ring.iter().find(|&&d| self.from[d as usize] == 0);
        let mut cells = vec![*zero.expect("corner 0")];
        let zero = self.cell(cells[0]);
        for c in 0..self.up.len() as u32 {
            if self.up[c as usize] == c && c != zero {
                cells.push(self.dart[c as usize]);
            }
        }
        debug_assert!(self.adds_up(&cells), "a part is not its cells");
        let mut narrow = 0;
        let whole = self.ring.iter().map(|&x| self.nodes[x as usize].p);
        if cells.len() > 1 && width(whole) >= self.thr {
            for &d in &cells {
                let mut at = d;
                let part = std::iter::from_fn(|| {
                    let x = (at != NONE).then(|| self.nodes[self.from[at as usize] as usize].p);
                    if at != NONE {
                        at = self.next[at as usize];
                    }
                    if at == d {
                        at = NONE;
                    }
                    x
                });
                narrow += usize::from(width(part) < self.thr);
            }
        }
        Ok(Parts {
            net: self,
            cells,
            trimmed,
            stubs,
            narrow,
        })
    }
}

/// About how wide an outline is: a long strip's width.
fn width(mut p: impl Iterator<Item = V>) -> f64 {
    let Some(first) = p.next() else { return 0.0 };
    let (mut area, mut around, mut at) = ([0.0; 3], 0.0, first);
    for q in p.chain([first]) {
        let c = vcross(vsub(at, first), vsub(q, first));
        area = std::array::from_fn(|k| area[k] + c[k]);
        around += vlen(vsub(q, at));
        at = q;
    }
    vlen(area) / around.max(1e-300)
}

/// A triangle with the points on its sides.
struct Triangle {
    k: usize,
    /// Nodes along each side, both corners included.
    sides: [Vec<(u32, P)>; 3],
}

impl Triangle {
    fn new(fan: &Fan, k: usize, on: &[Vec<(i64, u32)>]) -> Triangle {
        let sides = std::array::from_fn(|s| {
            let w = fan.sides[k][s] as usize;
            let (p, q) = (fan.tris[k][s], fan.tris[k][(s + 1) % 3]);
            let at = |&(t, id): &(i64, u32)| (id, fan.on_side(k, s, t));
            let mut out = vec![(p, fan.coords(k, At::Corner(p)))];
            if fan.wires[w][0] == p {
                out.extend(on[w].iter().map(at));
            } else {
                out.extend(on[w].iter().rev().map(at));
            }
            out.push((q, fan.coords(k, At::Corner(q))));
            out
        });
        Triangle { k, sides }
    }

    /// Cuts the triangle up along `bits`: its cells, and the edges among
    /// them that the line runs along.
    #[allow(clippy::too_many_arguments)]
    fn cells(
        &self,
        mesh: &Mesh,
        fan: &Fan,
        bits: &[(u32, [(u32, At); 2], Run)],
        net: &mut Net,
        cells: &mut Vec<Vec<u32>>,
        line: &mut Vec<([u32; 2], Run)>,
        work: &mut Work,
    ) -> Result<(), KnifeError> {
        let around: Vec<u32> = (self.sides.iter())
            .flat_map(|s| s[..s.len() - 1].iter().map(|x| x.0))
            .collect();
        let pair = |a: u32, b: u32| [a.min(b), a.max(b)];
        // All nodes in or on the triangle and where they are.
        let mut pts: Vec<(u32, P)> = (self.sides.iter())
            .flat_map(|s| s[..s.len() - 1].iter().copied())
            .collect();
        let rim = pts.len();
        // (Where each side starts among them.)
        let mut c = [0u32; 4];
        for s in 0..3 {
            c[s + 1] = c[s] + self.sides[s].len() as u32 - 1;
        }
        let mut places: FxHashMap<u32, u32> = FxHashMap::default();
        if rim > 16 && !bits.is_empty() {
            places.extend(around.iter().zip(0..).map(|(&x, i)| (x, i)));
        }
        let mut keys: FxHashMap<u32, u32> = FxHashMap::default();
        let mut same: FxHashMap<P, u32> = FxHashMap::default();
        let mut chords: Vec<([u32; 2], Run)> = Vec::new();
        work.step(8 * bits.len() + around.len())?;
        for b in bits {
            // (Places in `pts` from here on, not nodes.)
            let [i, j] = b.1.map(|(id, x)| match x {
                At::In { key, x, y } => *keys.entry(key).or_insert_with(|| {
                    *same.entry([x, y]).or_insert_with(|| {
                        let xy = [x as f64, y as f64];
                        let p = fan.place(mesh, self.k, xy).map(|x| x as f32 as f64);
                        let s = Fan::shares(xy);
                        pts.push((net.node(Kind::End, p, fan.tris[self.k], s), [x, y]));
                        pts.len() as u32 - 1
                    })
                }),
                _ if rim > 16 => places[&id],
                _ => around.iter().position(|&x| x == id).expect("on it") as u32,
            });
            if i == j {
                continue;
            }
            // Both on one side: along it.
            let (i, j) = (i.min(j), i.max(j));
            let side = (0..3).find_map(|s| match (i, j) {
                // (From `rim` on they are inside.)
                _ if j >= c[3] => None,
                (i, j) if c[s] <= i && j <= c[s + 1] => Some((i, j)),
                // (The last side ends at the first corner.)
                (0, j) if s == 2 && c[2] <= j && j < c[3] => Some((j, c[3])),
                _ => None,
            });
            match side {
                Some((i, j)) => line.extend((i..j).map(|k| {
                    let x = around[k as usize];
                    (pair(x, around[(k as usize + 1) % rim]), b.2)
                })),
                None => chords.push(([i, j], b.2)),
            }
        }
        once(&mut chords);
        if chords.is_empty() {
            cells.push(around);
            return Ok(());
        }
        // Lead chords over the ends of others beside them.
        if pts.len() > rim && chords.len() > 1 {
            chords = self.lead(mesh, fan, &chords, &pts, rim, net.thr, work)?;
        }
        let (edges, cross) = self.crossings(mesh, fan, &chords, &pts, net, work)?;
        line.extend_from_slice(&edges);
        // Chords from side to side that do not meet part a convex shape.
        if pts.len() == rim && cross.is_empty() && edges.len() == chords.len() && edges.len() <= 16
        {
            let mut own = vec![around];
            for (e, _) in &edges {
                let at = |c: &[u32], x: u32| c.iter().position(|&y| y == x);
                let hit = (own.iter().enumerate())
                    .find_map(|(k, c)| Some((k, at(c, e[0])?, at(c, e[1])?)));
                let (k, i, j) = hit.expect("chords that do not cross");
                let (i, j) = (i.min(j), i.max(j));
                let c = &mut own[k];
                let part = c[i..=j].to_vec();
                c.drain(i + 1..j);
                own.push(part);
            }
            cells.append(&mut own);
            return Ok(());
        }
        let mut h: Vec<HPoint> = (pts.iter())
            .map(|p| HPoint::explicit(&[p.1[0], p.1[1], 0]))
            .collect();
        let mut ids: Vec<u32> = pts.iter().map(|p| p.0).collect();
        for (id, p) in cross {
            ids.push(id);
            h.push(p);
        }
        work.step(64 * h.len())?;
        let c = [c[0], c[1], c[2]];
        let mut t = super::super::cdt::Cdt::new(&h, Proj { i: 0, j: 1, k: 2 }, c);
        // (Every point is one of its own: the net joined equal ones.)
        let wrong = |_| KnifeError::TooComplex;
        let mut local = vec![NONE; h.len()];
        for (k, &c) in (0..).zip(&c) {
            local[c as usize] = k;
        }
        for i in 0..h.len() {
            if local[i] == NONE {
                local[i] = t.insert_point(i as u32).map_err(wrong)?;
            }
        }
        let mut by: Vec<(u32, u32)> = ids.iter().zip(0..).map(|(&x, i)| (x, i)).collect();
        by.sort_unstable();
        let of = |x: u32| {
            let k = by.binary_search_by_key(&x, |b| b.0).expect("a node of it");
            local[by[k].1 as usize]
        };
        for (e, _) in &edges {
            t.insert_constraint(of(e[0]), of(e[1])).map_err(wrong)?;
        }
        for x in t.finish(true).tris {
            cells.push(x.map(|i| ids[i as usize]).to_vec());
        }
        Ok(())
    }

    /// Leads every chord over the ends inside within the threshold of it, as
    /// they lie before any of that.
    #[allow(clippy::too_many_arguments)]
    fn lead(
        &self,
        mesh: &Mesh,
        fan: &Fan,
        chords: &[([u32; 2], Run)],
        pts: &[(u32, P)],
        rim: usize,
        thr: f64,
        work: &mut Work,
    ) -> Result<Vec<([u32; 2], Run)>, KnifeError> {
        let flat = |i: u32| pts[i as usize].1.map(|x| x as f64);
        let place = |i: u32| fan.place(mesh, self.k, flat(i));
        let index = (chords.len() * (pts.len() - rim) > 4096).then(|| {
            // The threshold across the triangle's smallest height.
            let c = fan.tris[self.k].map(|c| fan.corner(mesh, c));
            let two = vlen(vcross(vsub(c[1], c[0]), vsub(c[2], c[0])));
            let long = (0..3).fold(0.0f64, |m, k| m.max(vlen(vsub(c[(k + 1) % 3], c[k]))));
            let pad = (thr * long / two.max(1e-300)).min(1.0) * N as f64;
            let seg = |i: usize| (flat(chords[i].0[0]), flat(chords[i].0[1]));
            Segments::new(chords.len(), seg, pad + 1.0)
        });
        let mut on: Vec<(u32, f64, u32)> = Vec::new();
        let mut near: Vec<u32> = (0..chords.len() as u32).collect();
        for i in rim as u32..pts.len() as u32 {
            if let Some(x) = &index {
                near.clear();
                x.along(flat(i), flat(i), |c| {
                    near.push(c);
                    true
                });
                near.sort_unstable();
                near.dedup();
            }
            work.step(8 * near.len())?;
            let p = place(i);
            for &c in &near {
                let ends = chords[c as usize].0;
                let (r, d) = vnear(place(ends[0]), place(ends[1]), p);
                if d <= thr && !ends.contains(&i) && r > 0.0 && r < 1.0 {
                    on.push((c, r, i));
                }
            }
        }
        on.sort_unstable_by(|a, b| a.0.cmp(&b.0).then(a.1.total_cmp(&b.1)).then(a.2.cmp(&b.2)));
        let mut led = Vec::with_capacity(chords.len() + on.len());
        let mut on = on.into_iter().peekable();
        for (c, &(ends, run)) in (0..).zip(chords) {
            let mut at = ends[0];
            while let Some((_, _, i)) = on.next_if(|x| x.0 == c) {
                led.push(([at.min(i), at.max(i)], run));
                at = i;
            }
            led.push(([at.min(ends[1]), at.max(ends[1])], run));
        }
        once(&mut led);
        Ok(led)
    }

    /// Where the chords meet, exactly. Returns the edges between the nodes
    /// along them, and the new nodes.
    #[allow(clippy::type_complexity)]
    fn crossings(
        &self,
        mesh: &Mesh,
        fan: &Fan,
        chords: &[([u32; 2], Run)],
        pts: &[(u32, P)],
        net: &mut Net,
        work: &mut Work,
    ) -> Result<(Vec<([u32; 2], Run)>, Vec<(u32, HPoint)>), KnifeError> {
        let ends = |i: usize| chords[i].0.map(|x| pts[x as usize].1);
        // On each chord: how far along, and what.
        let mut on: Vec<Vec<((i64, i64), u32)>> = vec![Vec::new(); chords.len()];
        let old = net.nodes.len() as u32;
        let mut new: Vec<(u32, HPoint)> = Vec::new();
        let index = (chords.len() > 64).then(|| {
            let seg = |i: usize| {
                let [a, b] = ends(i).map(|p| p.map(|x| x as f64));
                (a, b)
            };
            Segments::new(chords.len(), seg, 1.0)
        });
        let mut near: Vec<u32> = Vec::new();
        for i in 0..chords.len() {
            near.clear();
            match &index {
                None => near.extend(i as u32 + 1..chords.len() as u32),
                Some(x) => {
                    let [a, b] = ends(i).map(|p| p.map(|x| x as f64));
                    x.along(a, b, |j| {
                        near.push(j);
                        true
                    });
                    work.step(near.len())?;
                    near.retain(|&j| j > i as u32);
                    near.sort_unstable();
                    near.dedup();
                }
            }
            work.step(4 * near.len())?;
            let [a, b] = ends(i);
            for &j in &near {
                let j = j as usize;
                let [c, d] = ends(j);
                let apart =
                    |k: usize| a[k].max(b[k]) < c[k].min(d[k]) || c[k].max(d[k]) < a[k].min(b[k]);
                if apart(0) || apart(1) {
                    continue;
                }
                let (oc, od) = (orient(a, b, c), orient(a, b, d));
                let (oa, ob) = (orient(c, d, a), orient(c, d, b));
                for (o, p, q, k, x) in [
                    (oc, [a, b], c, i, chords[j].0[0]),
                    (od, [a, b], d, i, chords[j].0[1]),
                    (oa, [c, d], a, j, chords[i].0[0]),
                    (ob, [c, d], b, j, chords[i].0[1]),
                ] {
                    if o == 0 {
                        if let Some(r) = along(p[0], p[1], q) {
                            work.crossing()?;
                            on[k].push((r, pts[x as usize].0));
                        }
                    }
                }
                let apart = |x: i64, y: i64| x != 0 && y != 0 && (x < 0) != (y < 0);
                if apart(oc, od) && apart(oa, ob) {
                    work.crossing()?;
                    let part = |x: i64, y: i64| match x - y {
                        d if d < 0 => (-x, -d),
                        d => (x, d),
                    };
                    let (r, s) = (part(oa, ob), part(oc, od));
                    let [p, q] = [a, b].map(|p| [p[0], p[1], 0]);
                    let at = lerp_point(&p, &q, r.0 as i128, r.1 as i128);
                    let t = r.0 as f64 / r.1 as f64;
                    let xy = [0, 1].map(|k| a[k] as f64 + (b[k] - a[k]) as f64 * t);
                    let place = fan.place(mesh, self.k, xy);
                    let place = place.map(|x| x as f32 as f64);
                    let id = net.node(Kind::Pass, place, fan.tris[self.k], Fan::shares(xy));
                    new.push((id, at));
                    on[i].push((r, id));
                    on[j].push((s, id));
                }
            }
        }
        // Several through one point: one node, the first.
        let mut same: Vec<u32> = (0..new.len() as u32).map(|k| old + k).collect();
        let find = |same: &[u32], mut x: u32| {
            while x >= old && same[(x - old) as usize] != x {
                x = same[(x - old) as usize];
            }
            x
        };
        for on in &mut on {
            on.sort_unstable_by(|a, b| less(a.0, b.0).then(a.1.cmp(&b.1)));
            for x in on.windows(2) {
                if less(x[0].0, x[1].0).is_eq() {
                    let [a, b] = [x[0].1, x[1].1].map(|x| find(&same, x));
                    if a != b {
                        same[(a.max(b) - old) as usize] = a.min(b);
                    }
                }
            }
        }
        let mut edges: Vec<([u32; 2], Run)> = Vec::with_capacity(chords.len());
        for ((c, run), on) in chords.iter().zip(&on) {
            let mut at = pts[c[0] as usize].0;
            for x in (on.iter().map(|x| x.1)).chain([pts[c[1] as usize].0]) {
                let x = find(&same, x);
                if x != at {
                    edges.push(([at.min(x), at.max(x)], *run));
                }
                at = x;
            }
        }
        once(&mut edges);
        new.retain(|x| find(&same, x.0) == x.0);
        Ok((edges, new))
    }
}

/// The parts of a face.
struct Parts {
    net: Net,
    /// A dart of each; the first is the one that stays the face.
    cells: Vec<u32>,
    /// Loose parts of the line, and those it takes there and back.
    trimmed: [usize; 2],
    stubs: [[usize; 2]; 3],
    /// Parts narrower than the snapping distance.
    narrow: usize,
}

impl Parts {
    /// Splits the face.
    fn cut(&self, mesh: &mut Mesh, fan: &Fan, res: &mut KnifeResult) {
        let net = &self.net;
        res.trimmed += self.trimmed[0];
        res.doubled += self.trimmed[1];
        for k in 0..2 {
            res.stubs[0][k] += self.stubs[0][k];
            res.stubs[1][k] += self.stubs[1][k];
            res.stubs[2][k] = res.stubs[2][k].max(self.stubs[2][k]);
        }
        res.narrow += self.narrow;
        res.split_faces += usize::from(self.cells.len() > 1);
        // The half-edges round the face. (Splitting an edge may have moved
        // the one it starts with, and the corners' data.)
        let mut hs: Vec<u32> = (mesh.face_halfedges(FaceId(fan.f))).map(|h| h.0).collect();
        let verts: Vec<u32> = net.ring.iter().map(|&x| net.verts[x as usize]).collect();
        let n = hs.len();
        let from: Vec<u32> = hs.iter().map(|&h| mesh.he[h as usize].from).collect();
        let first = (0..n).find(|&i| (0..n).all(|k| from[(i + k) % n] == verts[k]));
        hs.rotate_left(first.expect("the same outline"));
        let mut of = vec![NONE; net.verts.len()];
        for (&x, &h) in net.ring.iter().zip(&hs) {
            of[x as usize] = h;
        }
        let ring = |d: u32| net.twin[d as usize] == NONE;
        let on = |d: u32| net.line[d as usize] && net.run[d as usize] != Run::Link;
        for d in (0..net.from.len() as u32).filter(|&d| ring(d) && on(d)) {
            res.cut_edges
                .push(EdgeId(of[net.from[d as usize] as usize] >> 1));
        }
        if self.cells.len() < 2 {
            return;
        }
        // Vertices, half-edges, faces.
        let mut verts = net.verts.clone();
        verts.resize(net.nodes.len(), NONE);
        for x in net.verts.len()..net.nodes.len() {
            if net.darts(x as u32).next().is_some() {
                verts[x] = vertex(mesh, fan, &net.nodes[x], res);
            }
        }
        let mut he = vec![NONE; net.from.len()];
        // Darts with a vertex in the middle: the half-edge from there on, and
        // the two outline half-edges it lies between.
        let mut mid: Vec<(u32, u32, [u32; 2])> = Vec::new();
        for d in 0..net.from.len() as u32 {
            let t = net.twin[d as usize];
            if net.dead[d as usize] || he[d as usize] != NONE {
                continue;
            }
            let (x, y) = (net.from[d as usize], net.to(d));
            if t == NONE {
                he[d as usize] = of[x as usize];
                continue;
            }
            let (a, b) = (verts[x as usize], verts[y as usize]);
            let mut new = |a: u32, b: u32, mesh: &mut Mesh| {
                let h = mesh.new_edge(a, b);
                if on(d) {
                    res.cut_edges.push(EdgeId(h >> 1));
                }
                h
            };
            let outer = |x: u32| net.is_outline(x);
            if outer(x) && outer(y) && mesh.find_halfedge(VertId(a), VertId(b)).is_some() {
                // Joined outside this face: a vertex keeps the edges apart.
                let [p, q] = [x, y].map(|x| net.nodes[x as usize].p);
                let v = mesh.add_vertex(vlerp(p, q, 0.5).map(|x| x as f32)).0;
                blend_vertex(mesh, v, &[a, b], &[0.5; 2]);
                res.new_vertices.push(VertId(v));
                let (h, g) = (new(a, v, mesh), new(v, b, mesh));
                (he[d as usize], he[t as usize]) = (h, g ^ 1);
                mesh.v_he[v as usize] = g;
                mid.push((d, g, [x, y].map(|x| of[x as usize])));
            } else {
                let h = new(a, b, mesh);
                (he[d as usize], he[t as usize]) = (h, h ^ 1);
            }
        }
        // (The corners' data is read before the faces are linked anew.)
        for d in (0..net.from.len() as u32).filter(|&d| !net.dead[d as usize] && !ring(d)) {
            let x = net.from[d as usize];
            let h = he[d as usize];
            if net.is_outline(x) {
                for (_, l) in &mut mesh.cattrs.layers {
                    l.copy_value(of[x as usize] as usize, h as usize);
                }
            } else {
                let (c, w) = &net.nodes[x as usize].of;
                blend(mesh, &c.map(|c| of[c as usize]), w, h);
                mesh.v_he[verts[x as usize] as usize] = h;
            }
        }
        for (d, g, two) in &mid {
            for h in [*g, he[*d as usize] ^ 1] {
                blend(mesh, two, &[0.5; 2], h);
            }
        }
        for (k, &first) in self.cells.iter().enumerate() {
            let f = match k {
                0 => fan.f,
                _ => dup_face(mesh, fan.f, he[first as usize]),
            };
            mesh.f_he[f as usize] = he[first as usize];
            let mut d = first;
            loop {
                let next = net.next[d as usize];
                let h = he[d as usize];
                mesh.he[h as usize].face = f;
                let t = net.twin[d as usize];
                match mid.iter().find(|m| m.0 == d || m.0 == t) {
                    Some(m) => {
                        let g = if m.0 == d { m.1 } else { he[m.0 as usize] ^ 1 };
                        mesh.he[g as usize].face = f;
                        mesh.link(h, g);
                        mesh.link(g, he[next as usize]);
                    }
                    None => mesh.link(h, he[next as usize]),
                }
                d = next;
                if d == first {
                    break;
                }
            }
        }
    }
}

/// The vertex of a new node.
fn vertex(mesh: &mut Mesh, fan: &Fan, x: &Node, res: &mut KnifeResult) -> u32 {
    let v = mesh.add_vertex(x.p.map(|x| x as f32)).0;
    let c = x.of.0.map(|c| fan.vs[c as usize]);
    blend_vertex(mesh, v, &c, &x.of.1);
    res.new_vertices.push(VertId(v));
    v
}

/// Corner layers of the new half-edge `h` from those at `from`.
fn blend(mesh: &mut Mesh, from: &[u32], w: &[f64], h: u32) {
    for (_, l) in &mut mesh.cattrs.layers {
        blend_into(l, from, w, h as usize);
    }
}
