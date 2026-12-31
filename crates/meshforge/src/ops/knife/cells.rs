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

use super::super::loop_cut::split_edge;
use super::super::poly2::{blend_into, blend_vertex};
use super::super::util::dup_face;
use super::cross::{crossings, triangles, Edge, P};
use super::fan::{pos64, unit, vcross, vdot, vlen, vlerp, vnear, vsub, At, Bit, Fan, Run, N, V};
use super::index::Segments;
use super::project::{Hidden, Sides, FAR};
use super::{KnifeEnds, KnifeError, KnifeResult, Work};
use crate::handles::{EdgeId, FaceId, HalfEdgeId, VertId};
use crate::hash::FxHashMap;
use crate::math::{Point3, Scalar};
use crate::mesh::{Mesh, NONE};
use std::collections::{hash_map::Entry, VecDeque};

/// A face and the bits of the line in it.
pub(super) struct Cut {
    pub(super) fan: Fan,
    pub(super) bits: Vec<Bit>,
    /// Where an open line begins and ends in it, as far as it does.
    pub(super) tips: Vec<Tip>,
}

/// An end of an open line.
#[derive(Clone, Copy)]
pub(super) struct Tip {
    pub(super) p: V,
    /// The way on from there, in the plane through the line along `up`.
    pub(super) on: V,
    pub(super) up: V,
}

/// Where a line may stop (but for its own two ends, if it has them).
pub(super) enum Stop<'a> {
    /// Nowhere: an open line over the surface.
    Open,
    /// Nowhere: a closed one, which is whole in the cuts.
    Shut,
    /// Anywhere on an open border: an open line seen along a direction.
    Border,
    /// At open borders: a closed line seen along a direction, whole in the
    /// cuts. It runs wherever what is beside it is on different sides.
    Sides(&'a Sides<'a>),
}

/// Splits `mesh` along `cuts` (`inside` of the result has the parts of the
/// faces cut, and only with [`Stop::Sides`]), and names the edges the line
/// runs along an odd number of times, and between what heights over their
/// plane the faces of `inside` were. A refused cut leaves the mesh as it was.
pub(super) fn apply(
    mesh: &mut Mesh,
    cuts: Vec<Cut>,
    thr: f64,
    ends: KnifeEnds,
    stop: &Stop,
    work: &mut Work,
) -> Result<(KnifeResult, Vec<EdgeId>, Vec<f64>), KnifeError> {
    Ok(Plan::new(mesh, cuts, thr, ends, stop, work)?.cut(mesh))
}

/// How many faces cutting along `cuts` leaves.
pub(super) fn count_faces(
    mesh: &Mesh,
    cuts: Vec<Cut>,
    thr: f64,
    ends: KnifeEnds,
    stop: &Stop,
) -> Result<u64, KnifeError> {
    let plan = Plan::new(mesh, cuts, thr, ends, stop, &mut Work::new())?;
    let more = plan.faces.iter().map(|x| x.1.cells.len() as u64 - 1);
    Ok(mesh.num_faces() as u64 + more.sum::<u64>())
}

impl Parts {
    /// See [`Plan::encloses`]: the smaller of the two sides of the line in this
    /// face.
    fn encloses(&self) -> f64 {
        let net = &self.net;
        let part = |d: u32| {
            let mut c = net.cell[d as usize];
            while net.up[c as usize] != c {
                c = net.up[c as usize];
            }
            c
        };
        // Which parts are beside each other, and whether the line is between.
        let mut two: Vec<(u32, u32, bool)> = Vec::new();
        let mut round: FxHashMap<u32, u32> = FxHashMap::default();
        for d in (0..net.from.len() as u32).filter(|&d| !net.dead[d as usize]) {
            let twin = net.twin[d as usize];
            let odd = net.line[d as usize] && net.run[d as usize].odd;
            round.insert(part(d), d);
            if twin != NONE {
                two.push((part(d), part(twin), odd));
            }
        }
        two.sort_unstable();
        let mut side: FxHashMap<u32, bool> = FxHashMap::default();
        let mut area = [0.0; 2];
        for &d in &self.cells {
            let mut open = vec![(part(d), false)];
            let mut own = [0.0; 2];
            while let Some((c, s)) = open.pop() {
                if side.insert(c, s).is_some() {
                    continue;
                }
                let p: Vec<V> = net.around(round[&c]).collect();
                let n = (1..p.len().max(2) - 1).fold([0.0; 3], |n: V, i| {
                    let x = vcross(vsub(p[i], p[0]), vsub(p[i + 1], p[0]));
                    std::array::from_fn(|k| n[k] + x[k])
                });
                own[usize::from(s)] += 0.5 * vlen(n);
                let first = two.partition_point(|x| x.0 < c);
                let next = two[first..].iter().take_while(|x| x.0 == c);
                open.extend(next.map(|x| (x.1, s ^ x.2)));
            }
            area = [0, 1].map(|k| area[k] + own[k]);
        }
        area[0].min(area[1])
    }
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

// A fault for the tests to find: a piece of the line dropped (true) or an
// edge of it left out of a face, the one this number falls on.
#[cfg(test)]
thread_local! {
    pub(super) static SPOIL: std::cell::Cell<Option<(bool, usize)>> =
        const { std::cell::Cell::new(None) };
}

/// All a cut will do, worked out before the mesh is touched.
pub(super) struct Plan {
    /// By edge and place on it.
    splits: Vec<Split>,
    faces: Vec<(Fan, Parts)>,
    /// See [`KnifeResult::unsure`].
    unsure: usize,
    /// Of [`KnifeResult::doubled`] those left out beforehand.
    doubled: usize,
}

impl Plan {
    pub(super) fn new(
        mesh: &Mesh,
        mut cuts: Vec<Cut>,
        thr: f64,
        ends: KnifeEnds,
        stop: &Stop,
        work: &mut Work,
    ) -> Result<Plan, KnifeError> {
        if ends == KnifeEnds::Extend {
            for c in &mut cuts {
                extend(mesh, c, thr, work)?;
            }
        }
        #[cfg(test)]
        if let Some((true, k)) = SPOIL.get().filter(|_| !super::check::ALONE.get()) {
            let all = cuts.iter().map(|c| c.bits.len()).sum::<usize>().max(1);
            let mut k = k % all;
            for c in &mut cuts {
                if k < c.bits.len() {
                    c.bits.remove(k);
                    break;
                }
                k -= c.bits.len();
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
        let mut splits = join(at, thr, mesh.v_he.len() as u32, |e| {
            [0, 1].map(|k| {
                let v = mesh.he[2 * e as usize + k].from;
                (v, pos64(mesh, v))
            })
        });
        let mut nets = Vec::with_capacity(cuts.len());
        for c in &cuts {
            nets.push(Net::new(mesh, c, &splits, thr, work)?);
        }
        let past = (mesh.v_he.len() + splits.len()) as u32;
        let ran = |nets: &[(Net, Vec<Vec<u32>>, Vec<Edge<Run>>)]| -> Vec<[u32; 2]> {
            let all = nets.iter().flat_map(|x| &x.2);
            all.filter(|x| x.1.ran).map(|x| x.0).collect()
        };
        let before = cfg!(debug_assertions).then(|| ran(&nets));
        let (inside, unsure) = match stop {
            Stop::Sides(sides) => by_sides(mesh, &cuts, &mut nets, sides),
            _ => {
                let unsure = drop_links(&mut nets, past, mesh, &splits, stop, thr);
                (Vec::new(), unsure)
            }
        };
        if let Some(before) = before {
            let same = || before == ran(&nets);
            assert!(
                matches!(stop, Stop::Sides(_)) || same(),
                "links changed the line"
            );
            // The links joined all odd nodes in pairs, so the names of each
            // end of the line were met an even number of times together, and
            // every other node by itself. It may stop at an open border.
            let border = border(mesh, &splits);
            let mut odd = odd_nodes(&nets, past);
            let shut = matches!(stop, Stop::Shut);
            odd.retain(|&v| shut || v >= past || !rim(mesh, &border, v));
            let sides = matches!(stop, Stop::Sides(s) if s.whole);
            let whole = shut || sides;
            assert!(!whole || odd.is_empty(), "the line stops at {odd:?}");
        }
        let (goes_on, hidden) = match stop {
            Stop::Sides(sides) => (&sides.goes_on[..], sides.hidden),
            _ => (&[][..], None),
        };
        if !matches!(stop, Stop::Sides(_)) {
            book_once(&mut nets);
        }
        let (doubled, spurs) = drop_spurs(&mut nets, past, mesh, &splits, goes_on, thr);
        // (Once it is joined and what hangs loose is gone.)
        if let Some(hidden) = hidden {
            for (net, _, line) in &mut nets {
                keep_seen(net, line, hidden);
            }
        }
        #[cfg(test)]
        if let Some((false, k)) = SPOIL.get().filter(|_| !super::check::ALONE.get()) {
            let some = nets.iter().filter(|x| !x.2.is_empty()).count().max(1);
            let own = nets.iter_mut().filter(|x| !x.2.is_empty()).nth(k % some);
            if let Some((_, _, line)) = own {
                line.remove(k / some % line.len());
            }
        }
        let mut faces = Vec::with_capacity(cuts.len());
        let mut inside = inside.into_iter();
        for (c, (mut net, cells, line)) in cuts.into_iter().zip(nets) {
            net.connect(&cells, &line);
            let mut parts = net.parts(mesh, ends, work)?;
            if let Some(cells) = inside.next() {
                // (Where a hidden piece was left out a part has both: how far
                // each goes from the line.)
                let mut most = vec![[-1.0f64; 2]; cells.len()];
                for (mut c, (own, off)) in cells.into_iter().enumerate() {
                    while parts.net.up[c] as usize != c {
                        c = parts.net.up[c] as usize;
                    }
                    let most = &mut most[c][usize::from(own)];
                    *most = most.max(off);
                }
                let own = parts.cells.iter().map(|&d| parts.net.cell(d));
                let is_in = |[out, own]: [f64; 2]| own > out && out <= FAR * thr;
                parts.inside = own.map(|c| is_in(most[c as usize])).collect();
            }
            faces.push((c.fan, parts));
        }
        if spurs || hidden.is_some() {
            leave_out(&mut splits, &mut faces, mesh.v_he.len() as u32);
        }
        Ok(Plan {
            splits,
            faces,
            unsure,
            doubled,
        })
    }

    /// The least a closed line can enclose, whichever side of it is inside. What it cuts out of the faces it runs
    /// through is looked at, each by itself: an enclosed face it runs round
    /// counts for nothing.
    pub(super) fn encloses(&self) -> f64 {
        self.faces.iter().map(|x| x.1.encloses()).sum()
    }

    pub(super) fn cut(self, mesh: &mut Mesh) -> (KnifeResult, Vec<EdgeId>, Vec<f64>) {
        let mut res = KnifeResult {
            unsure: self.unsure,
            doubled: self.doubled,
            ..Default::default()
        };
        let mut odd = Vec::new();
        let size = (mesh.bounding_box()).map_or(0.0, |b| {
            (0..3).fold(0.0f64, |s, k| s.max((b.max[k] - b.min[k]) as f64))
        });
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
        let mut bent = Vec::new();
        for (fan, parts) in &self.faces {
            parts.cut(mesh, fan, 0.01 * size, &mut res, &mut odd);
            bent.resize(res.inside.len(), parts.net.bent);
        }
        res.cut_edges.sort_unstable();
        res.cut_edges.dedup();
        // (Along an edge of the mesh each of its two faces may count one.)
        odd.sort_unstable();
        let odd = odd.chunk_by(|a, b| a == b);
        let odd = odd.filter(|x| x.len() % 2 == 1).map(|x| x[0]).collect();
        (res, odd, bent)
    }
}

/// Keeps of the links (see [`Run::link`]) those needed, over all faces: the
/// line meets a point an odd number of times if it stops there, and a link
/// counts once more where that joins two such points. On an open border it may
/// (see [`Stop`]). Vertices of the mesh, new ones too, have ids below `past`.
/// Returns in how many places there was more than one way to join them, and
/// not all within what the line may be moved by.
fn drop_links(
    nets: &mut [(Net, Vec<Vec<u32>>, Vec<Edge<Run>>)],
    past: u32,
    mesh: &Mesh,
    splits: &[Split],
    stop: &Stop,
    thr: f64,
) -> usize {
    if nets.iter().all(|x| x.2.iter().all(|x| !x.1.link)) {
        return 0;
    }
    // Nodes by one id each, over all faces.
    let mut from = past;
    let (mut links, mut own, mut long) = (Vec::new(), Vec::new(), Vec::new());
    let mut place: FxHashMap<u32, u32> = FxHashMap::default();
    let id = |net: &Net, from: u32, x: u32| match net.verts.get(x as usize) {
        Some(&v) => v,
        None => from + x,
    };
    for (f, (net, _, line)) in nets.iter().enumerate() {
        for (i, (e, _)) in line.iter().enumerate().filter(|x| x.1 .1.link) {
            let [a, b] = e.map(|x| net.nodes[x as usize].p);
            long.push(vlen(vsub(a, b)) > 4.0 * thr);
            let e = e.map(|x| {
                let n = place.len() as u32;
                *place.entry(id(net, from, x)).or_insert(n)
            });
            links.push(e);
            own.push([f, i]);
        }
        from += net.nodes.len() as u32;
    }
    let mut odd = vec![false; place.len()];
    let mut from = past;
    for (net, _, line) in nets.iter() {
        for x in (line.iter().filter(|x| x.1.odd)).flat_map(|x| x.0) {
            if let Some(&k) = place.get(&id(net, from, x)) {
                odd[k as usize] ^= true;
            }
        }
        from += net.nodes.len() as u32;
    }
    let mut free = vec![false; odd.len()];
    let mut edge = vec![false; odd.len()];
    if matches!(stop, Stop::Border) {
        place
            .iter()
            .for_each(|(&v, &k)| edge[k as usize] = v < past);
        let border = border(mesh, splits);
        for (&v, &k) in place.iter().filter(|x| *x.0 < past) {
            free[k as usize] = rim(mesh, &border, v);
            odd[k as usize] &= !free[k as usize];
        }
    }
    let (keep, unsure) = pair_up(odd, &links, &long, &free, &edge);
    for ([f, i], _) in own.iter().zip(keep).filter(|x| x.1) {
        let run = &mut nets[*f].2[*i].1;
        run.odd = !run.odd;
    }
    for (_, _, line) in nets {
        line.iter_mut().for_each(|x| x.1.link = false);
        line.retain(|x| x.1.ran || x.1.odd);
    }
    unsure
}

/// Which of the links join the `odd` nodes in pairs, and one left over with
/// the nearest `free` one: or else, as an end of the line, with one on an
/// `edge`, where the triangle it was met in may not have that. And how often
/// others could have done that too, a `long` one among them: links in a ring,
/// or a second free node.
fn pair_up(
    mut odd: Vec<bool>,
    links: &[[u32; 2]],
    long: &[bool],
    free: &[bool],
    edge: &[bool],
) -> (Vec<bool>, usize) {
    let mut at: Vec<Vec<(u32, usize)>> = vec![Vec::new(); odd.len()];
    for (k, e) in links.iter().enumerate() {
        at[e[0] as usize].push((e[1], k));
        at[e[1] as usize].push((e[0], k));
    }
    // A tree from every such point; of its links those with an odd number of
    // them beyond.
    let mut keep = vec![false; links.len()];
    let mut unsure = 0;
    let mut seen = vec![false; odd.len()];
    for root in 0..odd.len() as u32 {
        if !odd[root as usize] || seen[root as usize] {
            continue;
        }
        seen[root as usize] = true;
        let mut tree = vec![(root, root, 0)];
        let mut k = 0;
        while k < tree.len() {
            let x = tree[k].0;
            for &(y, link) in &at[x as usize] {
                if !seen[y as usize] {
                    seen[y as usize] = true;
                    tree.push((y, x, link));
                }
            }
            k += 1;
        }
        // (Every link is met from both its ends.)
        let all = || tree.iter().flat_map(|x| &at[x.0 as usize]);
        let ring = all().count() / 2 >= tree.len();
        let left = tree.iter().filter(|x| odd[x.0 as usize]).count() % 2 == 1;
        let ends = tree.iter().filter(|x| free[x.0 as usize]).count();
        unsure += usize::from((ring || left && ends > 1) && all().any(|x| long[x.1]));
        // (One that is on an edge itself stays there.)
        let near = |of: &[bool]| tree.iter().position(|x| of[x.0 as usize]);
        let own = (tree.iter()).position(|x| odd[x.0 as usize] && edge[x.0 as usize]);
        let end = near(free).or(own).or_else(|| near(edge));
        for &(x, up, link) in tree[1..].iter().rev() {
            if odd[x as usize] {
                keep[link] = true;
                odd[up as usize] ^= true;
            }
        }
        // One is left over: on to there.
        if let Some(mut k) = end.filter(|_| odd[root as usize]) {
            while k > 0 {
                let (_, up, link) = tree[k];
                keep[link] = !keep[link];
                k = tree[..k].iter().rposition(|x| x.0 == up).unwrap_or(0);
            }
        }
    }
    (keep, unsure)
}

/// Has what the line runs along an edge of the mesh in the first of its two
/// faces alone, however often in each: there and back may be once in either,
/// which neither can tell. (What [`by_sides`] finds both have.)
fn book_once(nets: &mut [(Net, Vec<Vec<u32>>, Vec<Edge<Run>>)]) {
    let mut had: FxHashMap<[u32; 2], [usize; 2]> = FxHashMap::default();
    for f in 0..nets.len() {
        let (first, rest) = nets.split_at_mut(f);
        let (net, _, line) = &mut rest[0];
        let n = net.ring.len();
        for i in 0..n {
            let two = [net.ring[i], net.ring[(i + 1) % n]];
            let e = [two[0].min(two[1]), two[0].max(two[1])];
            let Ok(k) = line.binary_search_by_key(&e, |x| x.0) else {
                continue;
            };
            let [a, b] = two.map(|x| net.verts[x as usize]);
            match had.entry([a.min(b), a.max(b)]) {
                Entry::Occupied(at) if at.get()[0] < f => {
                    let [g, j] = *at.get();
                    let run = std::mem::replace(&mut line[k].1, Run::LINK);
                    let to = &mut first[g].2[j].1;
                    (to.ran, to.odd) = (to.ran || run.ran, to.odd != run.odd);
                }
                Entry::Occupied(_) => {}
                Entry::Vacant(at) => {
                    at.insert([f, k]);
                }
            }
        }
    }
    for (_, _, line) in nets {
        line.retain(|x| x.1.ran || x.1.odd);
    }
}

/// Leaves out what the line takes there and back and hangs on the rest by
/// one end, piece by piece, over all faces ([`Net::trim`] knows one face alone): however short,
/// it would be a needless edge. Returns how many are longer than the snapping
/// distance, and whether there were any.
fn drop_spurs(
    nets: &mut [(Net, Vec<Vec<u32>>, Vec<Edge<Run>>)],
    past: u32,
    mesh: &Mesh,
    splits: &[Split],
    goes_on: &[bool],
    thr: f64,
) -> (usize, bool) {
    struct Piece {
        ends: [u32; 2],
        long: f64,
        odd: bool,
        gone: bool,
    }
    // Every edge of the line once: those of the mesh by their ends, for both
    // faces, others by the face, too.
    let mut pieces: Vec<Piece> = Vec::new();
    let mut place: FxHashMap<(u32, [u32; 2]), usize> = FxHashMap::default();
    let mut own: Vec<Vec<usize>> = Vec::with_capacity(nets.len());
    let mut from = past;
    for (f, (net, _, line)) in (0..).zip(nets.iter()) {
        let n = net.ring.len();
        let ring: FxHashMap<[u32; 2], ()> = (0..n)
            .map(|i| [net.ring[i], net.ring[(i + 1) % n]])
            .map(|[a, b]| ([a.min(b), a.max(b)], ()))
            .collect();
        let all = line.iter().map(|(e, run)| {
            let id = |x: u32| net.verts.get(x as usize).copied().unwrap_or(from + x);
            let [a, b] = e.map(id);
            let ends = [a.min(b), a.max(b)];
            let f = if ring.contains_key(e) { NONE } else { f };
            let k = *place.entry((f, ends)).or_insert_with(|| {
                let [a, b] = e.map(|x| net.nodes[x as usize].p);
                pieces.push(Piece {
                    ends,
                    long: vlen(vsub(a, b)),
                    odd: false,
                    gone: false,
                });
                pieces.len() - 1
            });
            pieces[k].odd |= run.odd;
            k
        });
        own.push(all.collect());
        from += net.nodes.len() as u32;
    }
    let mut at: Vec<(u32, usize)> = (pieces.iter().enumerate())
        .flat_map(|(k, x)| x.ends.map(|v| (v, k)))
        .collect();
    at.sort_unstable();
    let border = border(mesh, splits);
    // The one piece at `v`, if that is all and `v` is on no open border.
    let last = |pieces: &[Piece], v: u32| {
        let first = at.partition_point(|x| x.0 < v);
        let here = at[first..].iter().take_while(|x| x.0 == v);
        let mut left = here.map(|x| x.1).filter(|&k| !pieces[k].gone);
        let one = left.next().filter(|_| left.next().is_none())?;
        let on = goes_on.get(v as usize) == Some(&true);
        let free = v >= past || !on && !rim(mesh, &border, v);
        (free && !pieces[one].odd).then_some(one)
    };
    let (mut longer, mut any) = (0, false);
    for x in at.chunk_by(|a, b| a.0 == b.0) {
        let (mut v, mut long) = (x[0].0, 0.0);
        while let Some(k) = last(&pieces, v) {
            pieces[k].gone = true;
            long += pieces[k].long;
            let [a, b] = pieces[k].ends;
            v = if v == a { b } else { a };
            any = true;
        }
        longer += usize::from(long > thr);
    }
    if any {
        for ((_, _, line), own) in nets.iter_mut().zip(&own) {
            let mut own = own.iter();
            line.retain(|_| !pieces[*own.next().expect("one each")].gone);
        }
    }
    (longer, any)
}

/// Leaves out the new points on edges that no face has a use for: those where
/// only hidden or hanging pieces of the line would have met the edge. In a face one is
/// of use if a part has a side there, or the line stops there on the edge.
fn leave_out(splits: &mut Vec<Split>, faces: &mut [(Fan, Parts)], old: u32) {
    let new = splits.iter().filter(|s| s.vert >= old).count();
    let mut at: Vec<Vec<(usize, u32)>> = vec![Vec::new(); new];
    for (f, (_, parts)) in faces.iter().enumerate() {
        for (&v, x) in parts.net.verts.iter().zip(0..).filter(|x| *x.0 >= old) {
            at[(v - old) as usize].push((f, x));
        }
    }
    let lines =
        |faces: &[(Fan, Parts)]| -> Vec<f64> { faces.iter().map(|x| x.1.net.on_edges()).collect() };
    let had = cfg!(debug_assertions).then(|| lines(faces));
    // What stays gets the ids in the order it had.
    let (mut ids, mut id) = (Vec::with_capacity(new), old);
    for at in &at {
        if at.iter().all(|&(f, x)| faces[f].1.net.spare(x).is_some()) {
            for &(f, x) in at {
                faces[f].1.take_off(x);
            }
            ids.push(NONE);
        } else {
            ids.push(id);
            id += 1;
        }
    }
    let to = |v: &mut u32| {
        if *v >= old {
            *v = ids[(*v - old) as usize];
        }
    };
    splits.iter_mut().for_each(|s| to(&mut s.vert));
    splits.retain(|s| s.vert != NONE);
    if let Some(had) = had {
        // The line runs as far along every face's edges as before.
        for ((_, parts), (had, has)) in faces.iter().zip(had.iter().zip(lines(faces))) {
            let play = parts.net.thr * (1 + parts.net.ring.len()) as f64;
            assert!((had - has).abs() <= play, "of {had} along edges {has} left");
        }
    }
    for (_, parts) in faces {
        let net = &mut parts.net;
        net.verts.iter_mut().for_each(to);
        net.ring.retain(|&x| net.verts[x as usize] != NONE);
    }
}

/// Keeps the pieces of a closed line in a face that are in sight: each whole,
/// from the face's outline or a crossing to the next, if at least half of it
/// is.
fn keep_seen(net: &Net, line: &mut Vec<Edge<Run>>, hidden: &Hidden) {
    let n = net.ring.len();
    let mut rim: Vec<[u32; 2]> = (0..n)
        .map(|i| [net.ring[i], net.ring[(i + 1) % n]])
        .map(|[a, b]| [a.min(b), a.max(b)])
        .collect();
    rim.sort_unstable();
    let edge: Vec<bool> = (line.iter())
        .map(|x| rim.binary_search(&x.0).is_ok())
        .collect();
    let mut at: Vec<(u32, u32)> = (0..)
        .zip(line.iter())
        .filter(|x: &(u32, _)| !edge[x.0 as usize])
        .flat_map(|(k, x)| x.0.map(|v| (v, k)))
        .collect();
    at.sort_unstable();
    let on = |x: u32| {
        let first = at.partition_point(|a| a.0 < x);
        let rest = &at[first..];
        &rest[..rest.partition_point(|a| a.0 == x)]
    };
    let mut done = vec![false; line.len()];
    let mut keep = vec![false; line.len()];
    for k in 0..line.len() {
        if done[k] {
            continue;
        }
        done[k] = true;
        let mut way = vec![k];
        // Its nodes, from end to end.
        let mut at = VecDeque::from(line[k].0);
        for (back, mut x) in (0..).zip(line[k].0).filter(|_| !edge[k]) {
            while !net.is_outline(x) {
                let &[(_, a), (_, b)] = on(x) else { break };
                let next = if done[a as usize] { b } else { a } as usize;
                if done[next] {
                    break;
                }
                done[next] = true;
                way.push(next);
                let [a, b] = line[next].0;
                x = if a == x { b } else { a };
                match back {
                    0 => at.push_front(x),
                    _ => at.push_back(x),
                }
            }
        }
        let mut at: Vec<V> = (at.iter()).map(|&x| net.nodes[x as usize].p).collect();
        let n = at.len() - 1;
        if n > 1 && at[0] == at[n] {
            // (Round and round it starts at the least of them, by place.)
            at.pop();
            let first = (0..n).fold(0, |m, i| if at[i] < at[m] { i } else { m });
            at.rotate_left(first);
            at.push(at[0]);
        }
        let see = hidden.half_of_line(&at);
        for k in way {
            keep[k] = see;
        }
    }
    let mut keep = keep.into_iter();
    line.retain(|_| keep.next() == Some(true));
}

/// Where a closed line seen along a direction runs: along every edge of the
/// nets, and of the mesh, that has the inside of it on one side alone. What
/// the line cuts the faces into has one side each, asked of the outline, so
/// it has no gaps or ends, whatever was near what, and `inside` is the same
/// sides. An edge it takes there and back stays in as such.
///
/// Returns per net which cells are inside, and how many places with room for
/// it are on both sides: the line should part them and does not.
#[allow(clippy::type_complexity)]
fn by_sides(
    mesh: &Mesh,
    cuts: &[Cut],
    nets: &mut [(Net, Vec<Vec<u32>>, Vec<Edge<Run>>)],
    sides: &Sides,
) -> (Vec<Vec<(bool, f64)>>, usize) {
    let mut inside = Vec::with_capacity(nets.len());
    let mut unsure = 0;
    // Every stretch of the outlines by the edge it is on: its side here, and
    // which it is.
    let mut ring: Vec<((u32, [u32; 2]), bool, [usize; 2])> = Vec::new();
    for (f, (net, cells, line)) in nets.iter_mut().enumerate() {
        let mut two: Vec<([u32; 2], u32)> = Vec::new();
        for (k, c) in (0..).zip(cells.iter()) {
            let next = c.iter().cycle().skip(1);
            two.extend(c.iter().zip(next).map(|(&x, &y)| ([x.min(y), x.max(y)], k)));
        }
        two.sort_unstable();
        // Cells with nothing between them are one place.
        let mut of: Vec<u32> = (0..cells.len() as u32).collect();
        fn top(of: &mut [u32], mut c: u32) -> u32 {
            while of[c as usize] != c {
                of[c as usize] = of[of[c as usize] as usize];
                c = of[c as usize];
            }
            c
        }
        for x in two.chunk_by(|a, b| a.0 == b.0) {
            if let &[(e, a), (_, b)] = x {
                if line.binary_search_by_key(&e, |x| x.0).is_err() {
                    let (a, b) = (top(&mut of, a), top(&mut of, b));
                    of[a.max(b) as usize] = a.min(b);
                }
            }
        }
        // The point of each farthest from the line speaks for it.
        let mut best = vec![(-1.0, false); cells.len()];
        let mut both = vec![[false; 2]; cells.len()];
        for (k, c) in (0..).zip(cells.iter()) {
            let p = c.iter().fold([0.0; 3], |s: V, &x| {
                let p = net.nodes[x as usize].p;
                std::array::from_fn(|k| s[k] + p[k] / c.len() as f64)
            });
            let (is_in, off, sure) = sides.at(p);
            let k = top(&mut of, k) as usize;
            if off > best[k].0 {
                best[k] = (off, is_in);
            }
            both[k][usize::from(is_in)] |= sure;
        }
        unsure += both.iter().filter(|x| **x == [true; 2]).count();
        let own: Vec<(bool, f64)> = (0..cells.len() as u32)
            .map(|c| best[top(&mut of, c) as usize])
            .map(|(off, is_in)| (is_in, off))
            .collect();
        let at = |e: [u32; 2]| two.partition_point(|x| x.0 < e);
        line.retain_mut(|(e, run)| {
            let k = at(*e);
            // (Those of the outline follow, with the face over there.)
            let parts = match two.get(k + 1).filter(|x| x.0 == *e) {
                Some(x) => own[two[k].1 as usize].0 != own[x.1 as usize].0,
                None => false,
            };
            *run = Run {
                odd: parts,
                ran: run.ran || parts,
                link: false,
            };
            run.ran
        });
        let (n, corners) = (net.ring.len(), cuts[f].fan.hs.len());
        let mut e = 0;
        for i in 0..n {
            let two_ends = [net.ring[i], net.ring[(i + 1) % n]];
            // The edge it is on starts with the last corner before it.
            if (two_ends[0] as usize) < corners {
                e = cuts[f].fan.hs[two_ends[0] as usize] >> 1;
            }
            let [a, b] = two_ends.map(|x| net.verts[x as usize]);
            let k = at([two_ends[0].min(two_ends[1]), two_ends[0].max(two_ends[1])]);
            let own = own[two[k].1 as usize].0;
            ring.push(((e, [a.min(b), a.max(b)]), own, [f, i]));
        }
        inside.push(own);
    }
    ring.sort_unstable_by_key(|x| (x.0, x.2));
    for two in ring.chunk_by(|a, b| a.0 == b.0) {
        let ((e, _), own, [f, i]) = two[0];
        let other = match two.get(1) {
            Some(x) => Some(x.1),
            None => ([0, 1].map(|k| mesh.he[2 * e as usize + k].face).into_iter())
                .find(|&g| g != cuts[f].fan.f && g != NONE)
                .and_then(|g| sides.faces.get(g as usize).copied().flatten()),
        };
        let net = &nets[f].0;
        let ends = [net.ring[i], net.ring[(i + 1) % net.ring.len()]];
        let ends = [ends[0].min(ends[1]), ends[0].max(ends[1])];
        // (There and back for the face over there it is so here.)
        let line = &mut nets[f].2;
        match (line.binary_search_by_key(&ends, |x| x.0), other) {
            (Ok(k), Some(other)) => line[k].1.odd = own != other,
            // (On an open border, or beside a face that faces away if those
            // are not cut, it runs along that.)
            (Ok(k), None) => line[k].1.odd = true,
            (Err(k), Some(other)) if own != other => line.insert(k, (ends, Run::ODD)),
            _ => {}
        }
    }
    (inside, unsure)
}

/// Which of the new vertices are on an open border.
fn border(mesh: &Mesh, splits: &[Split]) -> Vec<bool> {
    let old = mesh.v_he.len();
    let mut out = vec![false; splits.len()];
    for s in splits.iter().filter(|s| s.vert as usize >= old) {
        out[s.vert as usize - old] = mesh.is_boundary_edge(EdgeId(s.e));
    }
    out
}

/// Whether vertex `v`, maybe a new one, is.
fn rim(mesh: &Mesh, border: &[bool], v: u32) -> bool {
    match (v as usize).checked_sub(mesh.v_he.len()) {
        Some(k) => border[k],
        None => mesh.is_boundary_vertex(VertId(v)),
    }
}

/// The nodes the line meets an odd number of times, over all faces.
fn odd_nodes(nets: &[(Net, Vec<Vec<u32>>, Vec<Edge<Run>>)], past: u32) -> Vec<u32> {
    let (mut all, mut from) = (Vec::new(), past);
    for (net, _, line) in nets {
        let id = |x: u32| net.verts.get(x as usize).copied().unwrap_or(from + x);
        all.extend(line.iter().filter(|x| x.1.odd).flat_map(|x| x.0.map(id)));
        from += net.nodes.len() as u32;
    }
    all.sort_unstable();
    let odd = all.chunk_by(|a, b| a == b).filter(|x| x.len() % 2 == 1);
    odd.map(|x| x[0]).collect()
}

/// Where a new vertex on an edge is, rounded as the mesh will have it.
fn place(mesh: &Mesh, s: &Split) -> Point3 {
    let [a, b] = [0, 1].map(|k| pos64(mesh, mesh.he[2 * s.e as usize + k].from));
    vlerp(a, b, s.t as f64 / N as f64).map(|x| x as f32)
}

/// Carries each end of the line inside the face straight on to its outline, the
/// way it was drawn. An end on another piece (a line back at its first point)
/// is not loose.
///
/// The end may have several names, a rounding step or a snapping distance
/// apart, and one piece may be there twice: along a diagonal both triangles
/// have it. So pieces with both ends at the end's place count for nothing, and
/// neither does the piece itself, again. Nor does the last piece say which way
/// the line goes: it can be as short as the snapping distance.
fn extend(mesh: &Mesh, c: &mut Cut, thr: f64, work: &mut Work) -> Result<(), KnifeError> {
    let fan = &c.fan;
    // (One on a diagonal, as the middle of a square is, is inside, too.)
    let key = |k: u32, x: At| match x {
        At::In { key, .. } => Some((k, key)),
        At::Wire { w, t } if !fan.is_edge(w) => Some((u32::MAX - w, t as u32)),
        _ => None,
    };
    let point = |k: u32, x: At| fan.point(mesh, k as usize, x);
    let normal = |k: u32| {
        let [a, b, c] = fan.tris[k as usize].map(|c| fan.corner(mesh, c));
        unit(vcross(vsub(b, a), vsub(c, a)))
    };
    let mut done = Vec::new();
    let mut add = Vec::new();
    for b in c.bits.iter().filter(|b| b.run.ran) {
        for (x, y) in [(b.a, b.b), (b.b, b.a)] {
            let Some(id) = key(b.tri, x).filter(|id| !done.contains(id)) else {
                continue;
            };
            let p = point(b.tri, x);
            work.step(c.tips.len())?;
            // (Any other point of the line may have one name in one triangle
            // and another in the next: it ends in neither.)
            let tip = (c.tips.iter())
                .map(|t| (vlen(vsub(t.p, p)), t))
                .min_by(|a, b| a.0.total_cmp(&b.0))
                .filter(|t| t.0 <= 2.0 * thr);
            let here = |k: u32, x: At| vlen(vsub(point(k, x), p)) <= thr;
            let Some((_, tip)) = tip.filter(|_| !here(b.tri, y)) else {
                continue;
            };
            let two = match x {
                At::Wire { w, .. } => fan.at[w as usize],
                _ => [b.tri; 2],
            };
            work.step(12 * c.bits.len())?;
            // (Under another name it is on the outline, where a diagonal lies
            // along that.)
            let there = |k: u32, z: At| key(k, z).is_none() && here(k, z);
            if (c.bits.iter()).any(|o| there(o.tri, o.a) || there(o.tri, o.b)) {
                continue;
            }
            if c.bits.iter().any(|o| {
                let same = [(o.a, o.b), (o.b, o.a)].contains(&(x, y));
                let near = || {
                    let [a, b] = [o.a, o.b].map(|x| point(o.tri, x));
                    vnear(a, b, p).1 <= thr
                };
                let on = o.run.ran && two.contains(&o.tri) && !same;
                on && near() && !(here(o.tri, o.a) && here(o.tri, o.b))
            }) {
                continue;
            }
            done.push(id);
            let plane = vcross(tip.on, tip.up);
            let step = |k: u32, x: At| {
                let d = vcross(normal(k), plane);
                let d = d.map(|v| if vdot(d, tip.on) < 0.0 { -v } else { v });
                // (One along the outline is stepped over: which way it faces
                // means nothing.)
                match fan.narrow(mesh, k as usize, thr) {
                    true => fan.beside(mesh, k as usize, x, point(k, x)),
                    false => fan.onward(mesh, k as usize, x, d, thr),
                }
            };
            // Of the triangles here it goes on in the one with most ahead.
            let ahead = |k: u32| {
                let to = step(k, x).map(|to| vdot(vsub(point(k, to), p), tip.on));
                to.unwrap_or(0.0)
            };
            let mut k = two[usize::from(ahead(two[1]) > ahead(two[0]))];
            if ahead(k) <= 0.0 {
                continue;
            }
            let mut at = x;
            for _ in 0..fan.tris.len() + 4 {
                let Some(to) = step(k, at) else { break };
                add.push(Bit {
                    tri: k,
                    a: at,
                    b: to,
                    run: Run::ODD,
                });
                let At::Wire { w, .. } = to else { break };
                if fan.is_edge(w) {
                    break;
                }
                let two = fan.at[w as usize];
                k = two[usize::from(two[0] == k)];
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
    /// Between what heights over its plane the face's corners are.
    bent: f64,
    /// Four rounding steps.
    round: f64,
    /// The area of every cell as a vector, and its length round. (Only for
    /// assertions.)
    pieces: Vec<(V, f64)>,
}

/// Every edge named once.
fn once(line: &mut Vec<Edge<Run>>) {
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
    /// The net, its cells and the edges of the line.
    #[allow(clippy::type_complexity)]
    fn new(
        mesh: &Mesh,
        c: &Cut,
        splits: &[Split],
        thr: f64,
        work: &mut Work,
    ) -> Result<(Net, Vec<Vec<u32>>, Vec<Edge<Run>>), KnifeError> {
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
        let (mut lo, mut hi, mut far) = (0.0f64, 0.0f64, 0.0f64);
        for x in &net.nodes {
            let up = vdot(vsub(x.p, net.nodes[0].p), normal);
            (lo, hi) = (lo.min(up), hi.max(up));
            far = x.p.iter().fold(far, |m, x| m.max(x.abs()));
        }
        net.round = 4.0 * far * f32::EPSILON as f64;
        // On a flat face what is straight is so up to rounding.
        let off = hi.max(-lo);
        net.bent = hi - lo;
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
        let mut line: Vec<Edge<Run>> = Vec::new();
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
        Ok((net, cells, line))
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
    fn connect(&mut self, cells: &[Vec<u32>], line: &[Edge<Run>]) {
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
        self.run = vec![Run::EVEN; n];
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

    /// How long the line is along the edges of the face.
    fn on_edges(&self) -> f64 {
        let p = |x: u32| self.nodes[x as usize].p;
        (0..self.from.len() as u32)
            .filter(|&d| self.twin[d as usize] == NONE && !self.dead[d as usize])
            .filter(|&d| self.line[d as usize])
            .map(|d| vlen(vsub(p(self.to(d)), p(self.from[d as usize]))))
            .sum()
    }

    /// If node `x` on an edge is where nothing happens in this face, and the
    /// nodes beside it are not joined otherwise: the edge's dart from there.
    fn spare(&self, x: u32) -> Option<u32> {
        let mut d = self.darts(x);
        let on = d.next().filter(|_| d.next().is_none())?;
        let back = self.prev[on as usize];
        let (a, b) = (self.from[back as usize], self.to(on));
        let joined = |a: u32, b: u32| self.darts(a).any(|d| self.to(d) == b);
        let how = |d: u32| (self.line[d as usize], self.run[d as usize].odd);
        let same = how(on) == how(back);
        (same && a != b && !joined(a, b) && !joined(b, a)).then_some(on)
    }

    /// Where the nodes round the cell at dart `d` are.
    fn around(&self, d: u32) -> impl Iterator<Item = V> + '_ {
        let mut at = Some(d);
        std::iter::from_fn(move || {
            let x = at?;
            at = Some(self.next[x as usize]).filter(|&y| y != d);
            Some(self.nodes[self.from[x as usize] as usize].p)
        })
    }

    /// Takes away loose ends of the line (with [`KnifeEnds::Join`] only
    /// stubs and what it takes there and back). Returns how many, how many of
    /// those it takes there and back, and how many stubs.
    fn trim(&mut self, ends: KnifeEnds) -> [usize; 3] {
        let mut trimmed = [0; 3];
        let lines =
            |s: &Net, x: u32| -> Vec<u32> { s.darts(x).filter(|&d| s.line[d as usize]).collect() };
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
            // An end a hair past an edge is as good as on it.
            let stub = len <= self.thr;
            let odd = run.iter().any(|&d| self.run[d as usize].odd);
            if ends == KnifeEnds::Join && !stub && odd {
                continue;
            }
            match (odd, stub) {
                (true, true) => trimmed[2] += 1,
                (true, false) => trimmed[0] += 1,
                (false, false) => trimmed[1] += 1,
                // (Snapping makes such ones; nobody drew them.)
                (false, true) => {}
            }
            for d in run {
                self.line[d as usize] = false;
                self.line[self.twin[d as usize] as usize] = false;
            }
        }
        // Points without the line are worth no vertex.
        for i in self.verts.len() as u32..self.nodes.len() as u32 {
            if lines(self, i).is_empty() {
                self.nodes[i as usize].kind = Kind::Pass;
            }
        }
        trimmed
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

    /// Where only one way goes on through node `x` and it is worth no vertex:
    /// its two darts.
    fn passed(&self, x: u32) -> Option<[u32; 2]> {
        let mut d = self.darts(x);
        let two = [d.next()?, d.next()?];
        let [a, b] = two.map(|d| (self.line[d as usize], self.run[d as usize]));
        let pass = self.nodes[x as usize].kind == Kind::Pass;
        (pass && d.next().is_none() && a == b).then_some(two)
    }

    /// Takes the nodes worth no vertex out of the ways through them, but for
    /// those where a way bends.
    fn straighten(&mut self, mesh: &Mesh) {
        let mut seen = vec![false; self.nodes.len()];
        for x in self.verts.len() as u32..self.nodes.len() as u32 {
            let Some(two) = self.passed(x).filter(|_| !seen[x as usize]) else {
                continue;
            };
            // The whole way from node to node that stays.
            let mut way = vec![x];
            for mut d in two {
                loop {
                    let y = self.to(d);
                    way.push(y);
                    let Some(on) = self.passed(y).filter(|_| y != x) else {
                        break;
                    };
                    d = on[usize::from(on[0] == self.twin[d as usize])];
                }
                if way.len() > 1 && way[way.len() - 1] == x {
                    // (Round and back.)
                    break;
                }
                way.reverse();
            }
            for &y in &way {
                seen[y as usize] = true;
            }
            // Straight from end to end if all are near that, else by the
            // farthest.
            let p = |i: usize| self.nodes[way[i] as usize].p;
            let mut stays = vec![false; way.len()];
            let mut open = vec![(0, way.len() - 1)];
            while let Some((i, j)) = open.pop() {
                (stays[i], stays[j]) = (true, true);
                let off = (i + 1..j).map(|k| (vnear(p(i), p(j), p(k)).1, k));
                let far = off.fold((self.play, i), |m, x| if x.0 > m.0 { x } else { m });
                if far.1 != i {
                    open.extend([(i, far.1), (far.1, j)]);
                }
            }
            for (&y, _) in way.iter().zip(&stays).filter(|x| !x.1) {
                self.take_out(mesh, y);
            }
        }
    }

    /// Takes node `x` out of the way through it, unless its two neighbours
    /// would be joined twice then.
    fn take_out(&mut self, mesh: &Mesh, x: u32) {
        let Some([y, z]) = self.passed(x) else { return };
        let (a, b) = (self.to(y), self.to(z));
        let far = |d: u32| self.to(d) == b || self.from[self.prev[d as usize] as usize] == b;
        if a == b || self.darts(a).any(far) || self.joined(mesh, a, b) {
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
        let trimmed = self.trim(ends);
        // First those to nodes that go with them, then those of cells narrower
        // than the threshold, then the longest: what must stay, so that no
        // part has a hole, is short. A part of wide cells alone is wide: its
        // area is theirs, and its outline no longer than all theirs. So a
        // narrow one is left only where the line makes it, or where nothing
        // else can keep a hole out.
        let thin: Vec<bool> = (0..self.dart.len())
            .map(|c| width(self.around(self.dart[c])) < self.thr)
            .collect();
        let pass = |d: u32| {
            let ends = [self.from[d as usize], self.to(d)];
            ends.iter()
                .any(|&x| self.nodes[x as usize].kind == Kind::Pass)
        };
        let thin = |d: u32| {
            let two = [d, self.twin[d as usize]];
            two.iter().any(|&d| thin[self.cell[d as usize] as usize])
        };
        let mut inner: Vec<([bool; 2], f64, u32)> = (0..self.from.len() as u32)
            .filter(|&d| self.twin[d as usize] != NONE && d < self.twin[d as usize])
            .filter(|&d| !self.line[d as usize])
            .map(|d| ([pass(d), thin(d)], self.long(d), d))
            .collect();
        inner.sort_unstable_by(|a, b| {
            let long = b.1.total_cmp(&a.1);
            b.0.cmp(&a.0).then(long).then(a.2.cmp(&b.2))
        });
        for (_, _, d) in inner {
            self.merge(d, work)?;
        }
        self.straighten(mesh);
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
                narrow += usize::from(width(self.around(d)) < self.thr);
            }
        }
        Ok(Parts {
            net: self,
            cells,
            trimmed,
            narrow,
            inside: Vec::new(),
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
        line: &mut Vec<Edge<Run>>,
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
        let mut chords: Vec<Edge<Run>> = Vec::new();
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
        let first = net.nodes.len() as u32;
        let made = |xy: [f64; 2]| {
            let p = fan.place(mesh, self.k, xy).map(|x| x as f32 as f64);
            net.node(Kind::Pass, p, fan.tris[self.k], Fan::shares(xy));
        };
        let (mut edges, cross) = crossings(&chords, &pts, first, made, work)?;
        for (e, _) in &mut edges {
            e.sort_unstable();
        }
        once(&mut edges);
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
        let c = [c[0], c[1], c[2]];
        let tris = triangles(&pts, c, &cross, &edges, work)?;
        cells.extend(tris.iter().map(|x| x.to_vec()));
        Ok(())
    }

    /// Leads every chord over the ends inside within the threshold of it, as
    /// they lie before any of that.
    #[allow(clippy::too_many_arguments)]
    fn lead(
        &self,
        mesh: &Mesh,
        fan: &Fan,
        chords: &[Edge<Run>],
        pts: &[(u32, P)],
        rim: usize,
        thr: f64,
        work: &mut Work,
    ) -> Result<Vec<Edge<Run>>, KnifeError> {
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
                x.along(flat(i), flat(i), |c| near.push(c));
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
}

/// The parts of a face.
struct Parts {
    net: Net,
    /// A dart of each; the first is the one that stays the face.
    cells: Vec<u32>,
    /// What [`Net::trim`] took away.
    trimmed: [usize; 3],
    /// Parts narrower than the snapping distance.
    narrow: usize,
    /// Whether each is inside the line; empty if that is not known here.
    inside: Vec<bool>,
}

impl Parts {
    /// Takes the [`Net::spare`] node `x` out of its edge.
    fn take_off(&mut self, x: u32) {
        let net = &mut self.net;
        let Some(on) = net.spare(x) else { return };
        let (back, after) = (net.prev[on as usize], net.next[on as usize]);
        net.link(back, after);
        net.dead[on as usize] = true;
        let c = net.cell(back) as usize;
        net.size[c] -= 1;
        net.dart[c] = back;
        for d in self.cells.iter_mut().filter(|d| **d == on) {
            *d = back;
        }
    }

    /// Splits the face. If its surface may move by over `much` that way, how
    /// far it does is looked up.
    fn cut(
        &self,
        mesh: &mut Mesh,
        fan: &Fan,
        much: f64,
        res: &mut KnifeResult,
        odd: &mut Vec<EdgeId>,
    ) {
        let net = &self.net;
        res.trimmed += self.trimmed[0];
        res.doubled += self.trimmed[1];
        res.stubs += self.trimmed[2];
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
        let on = |d: u32| net.line[d as usize];
        let stays = |d: &u32| !net.dead[*d as usize];
        let had = res.cut_edges.len();
        for d in (0..net.from.len() as u32).filter(|&d| stays(&d) && ring(d) && on(d)) {
            let e = EdgeId(of[net.from[d as usize] as usize] >> 1);
            debug_assert!(of[net.from[d as usize] as usize] != NONE, "no such edge");
            res.cut_edges.push(e);
            if net.run[d as usize].odd {
                odd.push(e);
            }
        }
        if self.cells.len() < 2 {
            if self.inside == [true] {
                res.inside.push(FaceId(fan.f));
            }
            return;
        }
        // Vertices, half-edges, faces.
        let mut verts = net.verts.clone();
        verts.resize(net.nodes.len(), NONE);
        for x in net.verts.len()..net.nodes.len() {
            if net.darts(x as u32).next().is_some() {
                verts[x] = vertex(mesh, fan, &net.nodes[x]);
                res.new_vertices.push(VertId(verts[x]));
            }
        }
        let mut he = vec![NONE; net.from.len()];
        // The surface as it is, if it may move by much.
        let bent = (net.bent > much).then(|| -> Vec<[V; 3]> {
            (fan.tris.iter())
                .map(|t| t.map(|c| fan.corner(mesh, c)))
                .collect()
        });
        // Darts with a vertex in the middle: the half-edge from there on, and
        // where in the face that is.
        let mut mid: Vec<(u32, u32, ([u32; 3], [f64; 3]))> = Vec::new();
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
                if on(d) && net.run[d as usize].odd {
                    odd.push(EdgeId(h >> 1));
                }
                h
            };
            let outer = |x: u32| net.is_outline(x);
            if outer(x) && outer(y) && mesh.find_halfedge(VertId(a), VertId(b)).is_some() {
                // Joined outside this face: a vertex keeps the edges apart.
                let [p, q] = [x, y].map(|x| net.nodes[x as usize].p);
                let p = vlerp(p, q, 0.5);
                let of = fan.shares_at(mesh, p);
                // (On the face, too, if that is bent.)
                let on = of.0.map(|c| fan.corner(mesh, c));
                let p = std::array::from_fn(|k| (0..3).map(|i| of.1[i] * on[i][k]).sum());
                let kind = Kind::End;
                let v = vertex(mesh, fan, &Node { kind, p, of });
                res.new_vertices.push(VertId(v));
                let (h, g) = (new(a, v, mesh), new(v, b, mesh));
                (he[d as usize], he[t as usize]) = (h, g ^ 1);
                mesh.v_he[v as usize] = g;
                mid.push((d, g, of));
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
        for (d, g, (c, w)) in &mid {
            for h in [*g, he[*d as usize] ^ 1] {
                blend(mesh, &c.map(|c| of[c as usize]), w, h);
            }
        }
        let mut parts = Vec::with_capacity(self.cells.len());
        for (k, &first) in self.cells.iter().enumerate() {
            let f = match k {
                0 => fan.f,
                _ => dup_face(mesh, fan.f, he[first as usize]),
            };
            mesh.f_he[f as usize] = he[first as usize];
            parts.push(f);
            if self.inside.get(k) == Some(&true) {
                res.inside.push(FaceId(f));
            }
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
        if cfg!(debug_assertions) {
            // Named is every edge between two parts but those that only keep
            // holes out, and no other; of the old ones those along the line.
            let named: FxHashMap<u32, ()> =
                (res.cut_edges[had..].iter()).map(|e| (e.0, ())).collect();
            let mut keeps: FxHashMap<u32, ()> = FxHashMap::default();
            for d in (0..net.from.len() as u32).filter(|d| stays(d) && !ring(*d) && !on(*d)) {
                keeps.insert(he[d as usize] >> 1, ());
            }
            for (d, g, _) in mid.iter().filter(|x| !on(x.0)) {
                keeps.insert(he[*d as usize] >> 1, ());
                keeps.insert(*g >> 1, ());
            }
            let old: FxHashMap<u32, ()> = hs.iter().map(|h| (h >> 1, ())).collect();
            let mut met = FxHashMap::default();
            for &f in &parts {
                for h in mesh.face_halfedges(FaceId(f)) {
                    let (e, over) = (h.0 >> 1, mesh.he[(h.0 ^ 1) as usize].face);
                    if named.contains_key(&e) {
                        met.insert(e, ());
                    }
                    if !old.contains_key(&e) {
                        assert!(over != f && parts.contains(&over), "edge {e} parts nothing");
                        let two = [&named, &keeps].map(|x| x.contains_key(&e));
                        assert!(two[0] != two[1], "edge {e} between parts: {two:?}");
                    }
                }
            }
            assert!(met.len() == named.len(), "an edge named is not there");
        }
        if let Some(old) = bent {
            let mut tris = Vec::new();
            for f in parts {
                mesh.triangulate_face_into(FaceId(f), &mut tris, &mut Vec::new());
            }
            let at = |h: HalfEdgeId| pos64(mesh, mesh.he[h.index()].from);
            let new: Vec<[V; 3]> = tris.iter().map(|t| t.map(at)).collect();
            let moved = apart(&new, &old).max(apart(&old, &new));
            res.moved = res.moved.max(moved as Scalar);
        }
    }
}

/// How far the middles of the triangles `a` and of their sides are from the
/// surface `b` at most. (Of very many every so many are looked at.)
fn apart(a: &[[V; 3]], b: &[[V; 3]]) -> f64 {
    let from = |p: V, t: &[V; 3]| {
        let n = unit(vcross(vsub(t[1], t[0]), vsub(t[2], t[0])));
        let (mut near, mut over) = (f64::INFINITY, true);
        for i in 0..3 {
            let (x, y) = (t[i], t[(i + 1) % 3]);
            near = near.min(vnear(x, y, p).1);
            over &= vdot(vcross(vsub(y, x), vsub(p, x)), n) > 0.0;
        }
        if over {
            vdot(vsub(p, t[0]), n).abs()
        } else {
            near
        }
    };
    let every = (a.len() * b.len()).div_ceil(1 << 20).max(1);
    let mut far = 0.0f64;
    for [x, y, z] in a.iter().step_by(every).copied() {
        let mid = |a: V, b: V| vlerp(a, b, 0.5);
        for p in [
            vlerp(z, mid(x, y), 2.0 / 3.0),
            mid(x, y),
            mid(y, z),
            mid(z, x),
        ] {
            far = far.max(b.iter().fold(f64::INFINITY, |m, t| m.min(from(p, t))));
        }
    }
    far
}

/// The vertex of a new node.
fn vertex(mesh: &mut Mesh, fan: &Fan, x: &Node) -> u32 {
    let v = mesh.add_vertex(x.p.map(|x| x as f32)).0;
    let c = x.of.0.map(|c| fan.vs[c as usize]);
    blend_vertex(mesh, v, &c, &x.of.1);
    v
}

/// Corner layers of the new half-edge `h` from those at `from`.
fn blend(mesh: &mut Mesh, from: &[u32], w: &[f64], h: u32) {
    for (_, l) in &mut mesh.cattrs.layers {
        blend_into(l, from, w, h as usize);
    }
}
