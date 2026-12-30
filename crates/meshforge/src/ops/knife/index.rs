//! Finding near things fast: grid cells along segments, and the points
//! nearest to a point, one after the other.

use super::poly::{dot2, len2, lerp2, nearest_on_seg, seg_cross, sub2, P2};
use super::{KnifeError, Work};
use crate::mesh::NONE;

/// Square cells over a box.
#[derive(Clone, Copy)]
pub(super) struct Cells {
    pub(super) lo: P2,
    pub(super) hi: P2,
    pub(super) cell: f64,
    /// Cells per side.
    pub(super) g: usize,
}

impl Cells {
    /// Cells for `n` segments `seg`, reaching `pad` past them, and how many
    /// segments each cell gets, one place on (`[c + 1]`). As many cells as
    /// segments, or fewer when they are long: at most about 64 entries per
    /// segment.
    pub(super) fn fit(n: usize, seg: impl Fn(usize) -> (P2, P2), pad: f64) -> (Cells, Vec<u32>) {
        let (mut lo, mut hi) = ([f64::INFINITY; 2], [f64::NEG_INFINITY; 2]);
        for i in 0..n {
            let (a, b) = seg(i);
            for p in [a, b] {
                for k in 0..2 {
                    lo[k] = lo[k].min(p[k] - pad);
                    hi[k] = hi[k].max(p[k] + pad);
                }
            }
        }
        let ext = (hi[0] - lo[0]).max(hi[1] - lo[1]);
        let most = 64 * n as u64 + 4096;
        let mut g = ((n as f64).sqrt().ceil() as usize).clamp(1, 256);
        if !(ext > 0.0 && ext.is_finite()) {
            g = 1;
        }
        loop {
            let cell = if g > 1 { ext / g as f64 } else { 1.0 };
            let c = Cells { lo, hi, cell, g };
            let mut start = vec![0u32; g * g + 1];
            let mut all = 0u64;
            for i in 0..n {
                let (a, b) = seg(i);
                c.walk(a, b, pad, |c| {
                    start[c + 1] += 1;
                    all += 1;
                });
                if all > most && g > 1 {
                    break;
                }
            }
            if all <= most || g == 1 {
                return (c, start);
            }
            g = g.div_ceil(2);
        }
    }

    /// Calls `f` once with every cell the segment `a-b` comes within `pad`
    /// of (and a few around them).
    pub(super) fn walk(&self, a: P2, b: P2, pad: f64, mut f: impl FnMut(usize)) {
        // Past any rounding of the coordinates and of the cell bounds.
        let size = (self.lo.iter().chain(&self.hi)).fold(0.0f64, |s, x| s.max(x.abs()));
        let pad = pad + 1e-6 * self.cell + 1e-12 * size;
        let row = |y: f64| self.slot(y, 1);
        let (lo, hi) = (a[1].min(b[1]), a[1].max(b[1]));
        let d = sub2(b, a);
        for y in row(lo - pad)..=row(hi + pad) {
            // The part of the segment in this row, by its x.
            let (mut x0, mut x1) = (a[0].min(b[0]), a[0].max(b[0]));
            if d[1] != 0.0 && hi > lo {
                let at = |h: f64| a[0] + ((h - a[1]) / d[1]).clamp(0.0, 1.0) * d[0];
                let bottom = self.lo[1] + y as f64 * self.cell - pad;
                let (p, q) = (at(bottom), at(bottom + self.cell + 2.0 * pad));
                // (The end rows reach on outwards.)
                if y > 0 && y + 1 < self.g {
                    (x0, x1) = (p.min(q), p.max(q));
                }
            }
            for x in self.slot(x0 - pad, 0)..=self.slot(x1 + pad, 0) {
                f(y * self.g + x);
            }
        }
    }

    /// The column (`k` 0) or row (1) of a coordinate, the outer ones
    /// reaching on outwards.
    pub(super) fn slot(&self, x: f64, k: usize) -> usize {
        (((x - self.lo[k]) / self.cell).max(0.0) as usize).min(self.g - 1)
    }
}

/// Segments by the cells they run through; more can be added.
pub(super) struct Segments {
    cells: Cells,
    pad: f64,
    ids: Vec<Vec<u32>>,
}

impl Segments {
    pub(super) fn new(n: usize, seg: impl Fn(usize) -> (P2, P2), pad: f64) -> Segments {
        let (cells, count) = Cells::fit(n, &seg, pad);
        let mut s = Segments {
            cells,
            pad,
            ids: count[1..]
                .iter()
                .map(|&c| Vec::with_capacity(c as usize))
                .collect(),
        };
        for i in 0..n {
            let (a, b) = seg(i);
            s.add(i as u32, a, b);
        }
        s
    }

    pub(super) fn add(&mut self, id: u32, a: P2, b: P2) {
        let ids = &mut self.ids;
        self.cells.walk(a, b, self.pad, |c| ids[c].push(id));
    }

    /// Calls `f` with every segment within `pad` of `a-b`, and others, some
    /// more than once, until it returns false.
    pub(super) fn along(&self, a: P2, b: P2, mut f: impl FnMut(u32) -> bool) {
        let mut go = true;
        self.cells.walk(a, b, self.pad, |c| {
            for &i in &self.ids[c] {
                go = go && f(i);
                if !go {
                    break;
                }
            }
        });
    }
}

/// A squared distance (as bits: the order of the numbers) and a point.
pub(super) type Near = (u64, u32);

/// Points in a balanced k-d tree, each of them off until turned on.
pub(super) struct Points {
    pts: Vec<P2>,
    /// Ids by tree position, and back.
    ids: Vec<u32>,
    place: Vec<u32>,
    on: Vec<bool>,
    boxes: Vec<Part>,
}

#[derive(Clone, Copy)]
struct Part {
    lo: P2,
    hi: P2,
    /// Points turned on.
    on: u32,
}

const LEAF: usize = 8;

impl Points {
    pub(super) fn new(pts: &[P2]) -> Points {
        let mut t = Points {
            pts: pts.to_vec(),
            ids: (0..pts.len() as u32).collect(),
            place: vec![0; pts.len()],
            on: vec![false; pts.len()],
            boxes: Vec::new(),
        };
        t.build(0, 0, pts.len());
        for (i, &p) in t.ids.iter().enumerate() {
            t.place[p as usize] = i as u32;
        }
        t
    }

    fn build(&mut self, at: usize, l: usize, r: usize) {
        let (mut lo, mut hi) = ([f64::INFINITY; 2], [f64::NEG_INFINITY; 2]);
        for &i in &self.ids[l..r] {
            for k in 0..2 {
                lo[k] = lo[k].min(self.pts[i as usize][k]);
                hi[k] = hi[k].max(self.pts[i as usize][k]);
            }
        }
        if self.boxes.len() <= at {
            let none = Part {
                lo: [0.0; 2],
                hi: [0.0; 2],
                on: 0,
            };
            self.boxes.resize(at + 1, none);
        }
        self.boxes[at] = Part { lo, hi, on: 0 };
        if r - l <= LEAF {
            return;
        }
        let k = (hi[1] - lo[1] > hi[0] - lo[0]) as usize;
        let m = (l + r) / 2;
        let pts = &self.pts;
        self.ids[l..r].select_nth_unstable_by(m - l, |&a, &b| {
            pts[a as usize][k]
                .total_cmp(&pts[b as usize][k])
                .then(a.cmp(&b))
        });
        self.build(2 * at + 1, l, m);
        self.build(2 * at + 2, m, r);
    }

    pub(super) fn turn_on(&mut self, id: u32) {
        if std::mem::replace(&mut self.on[id as usize], true) {
            return;
        }
        let p = self.place[id as usize] as usize;
        let (mut at, mut l, mut r) = (0, 0, self.ids.len());
        loop {
            self.boxes[at].on += 1;
            if r - l <= LEAF {
                return;
            }
            let m = (l + r) / 2;
            (at, l, r) = if p < m {
                (2 * at + 1, l, m)
            } else {
                (2 * at + 2, m, r)
            };
        }
    }

    /// The nearest point to `q` (ties: the lowest id) that is on, not
    /// `skip`ped and, if given, further along than `after`.
    pub(super) fn next(
        &self,
        q: P2,
        after: Option<Near>,
        skip: impl Fn(u32) -> bool,
        work: &mut Work,
    ) -> Result<Option<Near>, KnifeError> {
        let mut best: Option<Near> = None;
        let mut steps = 0;
        let mut stack = vec![(0usize, 0usize, self.ids.len())];
        while let Some((at, l, r)) = stack.pop() {
            steps += 1;
            let b = self.boxes[at];
            if b.on == 0 || best.is_some_and(|x| gap(q, &b) > x.0) {
                continue;
            }
            // All of it nearer than `after`?
            let far = |k: usize| (b.lo[k] - q[k]).abs().max((b.hi[k] - q[k]).abs());
            if after.is_some_and(|x| bits([far(0), far(1)]) < x.0) {
                continue;
            }
            if r - l > LEAF {
                let m = (l + r) / 2;
                let (x, y) = ((2 * at + 1, l, m), (2 * at + 2, m, r));
                // The nearer half is looked at first.
                if gap(q, &self.boxes[x.0]) <= gap(q, &self.boxes[y.0]) {
                    stack.extend([y, x]);
                } else {
                    stack.extend([x, y]);
                }
                continue;
            }
            steps += r - l;
            for &i in &self.ids[l..r] {
                let x = (bits(sub2(q, self.pts[i as usize])), i);
                if self.on[i as usize]
                    && after.is_none_or(|a| x > a)
                    && best.is_none_or(|b| x < b)
                    && !skip(i)
                {
                    best = Some(x);
                }
            }
        }
        work.step(4 * steps)?;
        Ok(best)
    }
}

fn bits(d: P2) -> u64 {
    dot2(d, d).to_bits()
}

/// The squared distance from `q` to a box.
fn gap(q: P2, b: &Part) -> u64 {
    bits(std::array::from_fn(|k| {
        (b.lo[k] - q[k]).max(q[k] - b.hi[k]).max(0.0)
    }))
}

/// Pairs of points not further than `eps` apart, at least one of them from
/// `fixed` on: calls `f` with each (the lower id first).
pub(super) fn close_pairs(
    pts: &[P2],
    fixed: usize,
    eps: f64,
    work: &mut Work,
    mut f: impl FnMut(u32, u32),
) -> Result<(), KnifeError> {
    let new = pts.len() - fixed;
    if new * pts.len() <= 2048 {
        work.step(new * pts.len())?;
        for a in fixed..pts.len() {
            for b in 0..a {
                if len2(sub2(pts[a], pts[b])) <= eps {
                    f(b as u32, a as u32);
                }
            }
        }
        return Ok(());
    }
    let (lo, hi) = pts
        .iter()
        .fold((f64::INFINITY, f64::NEG_INFINITY), |(lo, hi), p| {
            (lo.min(p[1]), hi.max(p[1]))
        });
    // Rows, each sorted by x.
    let rows = (pts.len() as f64).sqrt().ceil().max(1.0);
    let h = ((hi - lo) / rows).max(1.001 * eps);
    let row = |y: f64| if h > 0.0 { ((y - lo) / h) as u32 } else { 0 };
    let key = |i: u32| (row(pts[i as usize][1]), pts[i as usize][0]);
    let mut order: Vec<u32> = (0..pts.len() as u32).collect();
    order.sort_unstable_by(|&a, &b| {
        let (x, y) = (key(a), key(b));
        x.0.cmp(&y.0).then(x.1.total_cmp(&y.1)).then(a.cmp(&b))
    });
    for a in fixed as u32..pts.len() as u32 {
        let p = pts[a as usize];
        let r = row(p[1]);
        for r in r.saturating_sub(1)..=r + 1 {
            let from = order.partition_point(|&b| {
                let k = key(b);
                k.0 < r || k.0 == r && k.1 < p[0] - eps
            });
            let mut steps = 1;
            for &b in &order[from..] {
                let k = key(b);
                if k.0 != r || k.1 - p[0] > eps {
                    break;
                }
                steps += 1;
                // (A pair of new points once.)
                if b < a && len2(sub2(p, pts[b as usize])) <= eps {
                    f(b, a);
                }
            }
            work.step(4 * steps)?;
        }
    }
    Ok(())
}

/// The parts of a knife line in one face that are not joined to the mesh
/// yet, and what finding a helper edge for them takes. Built when the first
/// one is needed.
pub(super) struct Hanging {
    points: Points,
    segments: Segments,
    /// Nodes below this one do not hang any more.
    from: u32,
    seen: Vec<u32>,
    round: u32,
}

/// A helper edge from a hanging node to one in the mesh, and the mesh nodes
/// the hanging part was joined to.
pub(super) struct Helper {
    pub(super) a: u32,
    pub(super) b: u32,
    pub(super) hooks: Vec<u32>,
}

/// What [`Hanging::helper`] looks at.
pub(super) struct Net<'a> {
    pub(super) pts: &'a [P2],
    pub(super) edges: &'a [(u32, u32)],
    pub(super) used: &'a [bool],
    pub(super) adj: &'a [Vec<(u32, u32)>],
    pub(super) is_done: &'a [bool],
    /// Nodes on the outline: the first ones.
    pub(super) n: usize,
    pub(super) eps: f64,
}

impl Net<'_> {
    /// Edge `k`: first those of the outline, then `edges`.
    fn seg(&self, k: usize) -> (u32, u32) {
        if k < self.n {
            (k as u32, ((k + 1) % self.n) as u32)
        } else {
            self.edges[k - self.n]
        }
    }
}

impl Hanging {
    pub(super) fn new(net: &Net) -> Hanging {
        let mut points = Points::new(net.pts);
        for (i, &d) in net.is_done.iter().enumerate() {
            if d {
                points.turn_on(i as u32);
            }
        }
        let at = |k: usize| {
            let (c, d) = net.seg(k);
            (net.pts[c as usize], net.pts[d as usize])
        };
        Hanging {
            points,
            segments: Segments::new(net.n + net.edges.len(), at, net.eps),
            from: 0,
            seen: vec![0; net.pts.len()],
            round: 0,
        }
    }

    /// Node `i` is in the mesh now.
    pub(super) fn done(&mut self, i: u32) {
        self.points.turn_on(i);
    }

    /// Edge `k` of the net was added.
    pub(super) fn added(&mut self, net: &Net, k: usize) {
        let (a, b) = net.edges[k];
        let (a, b) = (net.pts[a as usize], net.pts[b as usize]);
        self.segments.add((net.n + k) as u32, a, b);
    }

    /// An edge joining a part of the line that hangs on the mesh by one
    /// node or none to the mesh: the shortest that crosses nothing.
    /// `inside`: whether a point lies in the face. The error value of the
    /// inner result says whether anything hangs.
    pub(super) fn helper(
        &mut self,
        net: &Net,
        inside: impl Fn(P2, &mut Work) -> Result<bool, KnifeError>,
        work: &mut Work,
    ) -> Result<Result<Helper, bool>, KnifeError> {
        let hangs = |i: u32| {
            !net.is_done[i as usize] && net.adj[i as usize].iter().any(|x| !net.used[x.1 as usize])
        };
        self.round += 1;
        let mut any = false;
        let mut first = true;
        for start in self.from..net.pts.len() as u32 {
            work.step(1)?;
            if self.seen[start as usize] == self.round || !hangs(start) {
                continue;
            }
            if first {
                self.from = start;
                first = false;
            }
            any = true;
            // The hanging part and the mesh nodes it hangs on.
            self.seen[start as usize] = self.round;
            let mut part = vec![start];
            let mut hooks: Vec<u32> = Vec::new();
            let mut i = 0;
            while i < part.len() {
                let x = part[i];
                i += 1;
                work.step(1 + net.adj[x as usize].len())?;
                for &(y, e) in &net.adj[x as usize] {
                    if net.used[e as usize] {
                        continue;
                    }
                    if net.is_done[y as usize] {
                        hooks.push(y);
                    } else if self.seen[y as usize] != self.round {
                        self.seen[y as usize] = self.round;
                        part.push(y);
                    }
                }
            }
            let hook = hooks.last().copied().unwrap_or(NONE);
            if let Some((a, b)) = self.join(net, &part, hook, &inside, work)? {
                return Ok(Ok(Helper { a, b, hooks }));
            }
        }
        Ok(Err(any))
    }

    fn join(
        &self,
        net: &Net,
        part: &[u32],
        hook: u32,
        inside: &impl Fn(P2, &mut Work) -> Result<bool, KnifeError>,
        work: &mut Work,
    ) -> Result<Option<(u32, u32)>, KnifeError> {
        use std::cmp::Reverse;
        let adj = |x: u32| &net.adj[x as usize];
        let hooked = |x: u32| hook != NONE && adj(x).iter().any(|a| a.0 == hook);
        let loose = |x: u32| {
            let left = adj(x).iter().filter(|a| !net.used[a.1 as usize]);
            left.count() == 1
        };
        // Loose ends first, then nodes not beside the hook, then any (each
        // once: one that found nothing would find nothing again).
        let rank = |a: u32| match () {
            _ if loose(a) => 0,
            _ if !hooked(a) => 1,
            _ => 2,
        };
        for pass in 0..3 {
            let starts: Vec<u32> = part.iter().copied().filter(|&a| rank(a) == pass).collect();
            // What was in the way of each start last: often in the way of
            // its next nearest point as well.
            let mut block = vec![NONE; starts.len()];
            // The nearest pair, then the next nearest, until one is clear:
            // per start its nearest point, the best start on top.
            let next = |i: u32, after: Option<Near>, work: &mut Work| {
                let a = starts[i as usize];
                // (A pair joined already did not help: not again.)
                let skip = |b: u32| b == hook || adj(a).iter().any(|y| y.0 == b);
                let p = net.pts[a as usize];
                let x = self.points.next(p, after, skip, work)?;
                Ok::<_, KnifeError>(x.map(|(d, b)| Reverse((d, i, b))))
            };
            let mut heap = std::collections::BinaryHeap::with_capacity(starts.len());
            for i in 0..starts.len() as u32 {
                heap.extend(next(i, None, work)?);
            }
            while let Some(Reverse((d, i, b))) = heap.pop() {
                let a = starts[i as usize];
                let before = block[i as usize];
                work.step(8)?;
                if (before == NONE || !blocks(net, a, b, before))
                    && self.clear(net, a, b, &mut block[i as usize], work)?
                {
                    let mid = lerp2(net.pts[a as usize], net.pts[b as usize], 0.5);
                    if inside(mid, work)? {
                        return Ok(Some((a, b)));
                    }
                }
                heap.extend(next(i, Some((d, b)), work)?);
            }
        }
        Ok(None)
    }

    /// Whether the straight way from node `a` to `b` meets no other node or
    /// edge; `block` is set to one that is in the way.
    fn clear(
        &self,
        net: &Net,
        a: u32,
        b: u32,
        block: &mut u32,
        work: &mut Work,
    ) -> Result<bool, KnifeError> {
        let (pa, pb) = (net.pts[a as usize], net.pts[b as usize]);
        let (mut ok, mut steps) = (true, 1);
        self.segments.along(pa, pb, |k| {
            steps += 8;
            ok = !blocks(net, a, b, k);
            if !ok {
                *block = k;
            }
            ok
        });
        work.step(steps)?;
        Ok(ok)
    }
}

/// Whether edge `k` or an end of it is in the way from node `a` to `b`.
fn blocks(net: &Net, a: u32, b: u32, k: u32) -> bool {
    let (c, d) = net.seg(k as usize);
    let at = |x: u32| net.pts[x as usize];
    let (pa, pb) = (at(a), at(b));
    let near = |x: u32| x != a && x != b && nearest_on_seg(pa, pb, at(x)).1 <= net.eps;
    let joined = c == a || c == b || d == a || d == b;
    near(c) || near(d) || !joined && seg_cross(pa, pb, at(c), at(d)).is_some()
}
