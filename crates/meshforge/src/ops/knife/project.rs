//! Lines seen along a direction: the view plane, a cutter's outline and the
//! pieces it cuts in every face.

use super::super::fill_loops::plane_basis;
use super::super::util::collect;
use super::cells::{Cut, Tip};
use super::cross::{crossings, triangles, Edge, P};
use super::fan::{pos64, unit, vcross, vdot, vlen, vlerp, vsub, At, Bit, Fan, Run, N, V};
use super::index::{Cells, Segments};
use super::poly::{cross2, dot2, len2, nearest_on_seg, point_in_polygon, sub2, P2};
use super::{rounding, KnifeError, SharedWork, Work, MAX_KNIFE_POINTS};
use crate::handles::{FaceId, HalfEdgeId};
use crate::hash::FxHashMap;
use crate::math::{dot, length, normalize, Point3, Vec3};
use crate::mesh::triangles::Rule;
use crate::mesh::{Mesh, DEAD, NONE};
use crate::weights::bvh::Bvh;

/// The plane seen along `w`.
pub(super) struct View {
    u: [f64; 3],
    v: [f64; 3],
    w: Vec3,
}

impl View {
    pub(super) fn new(direction: Vec3) -> View {
        let w = normalize(direction);
        let (u, v) = plane_basis(w);
        View {
            u: u.map(|x| x as f64),
            v: v.map(|x| x as f64),
            w,
        }
    }
    fn p64(&self, x: [f64; 3]) -> P2 {
        let d = |a: &[f64; 3]| a[0] * x[0] + a[1] * x[1] + a[2] * x[2];
        [d(&self.u), d(&self.v)]
    }
    fn p(&self, x: Point3) -> P2 {
        self.p64(x.map(|x| x as f64))
    }
    /// The direction `d` of the view plane.
    fn dir(&self, d: P2) -> V {
        std::array::from_fn(|k| d[0] * self.u[k] + d[1] * self.v[k])
    }
    /// Turned towards the viewer.
    fn front(&self, newell: Vec3) -> bool {
        dot(newell, self.w) < -1e-6 * length(newell)
    }
}

/// Which surface points something else hides from the viewer.
pub(super) struct Hidden {
    bvh: Bvh,
    /// What was taken off every position: far from the origin the tests
    /// would be as coarse as the coordinates are there.
    mid: [f64; 3],
    back: Vec3,
    near: f32,
}

impl Hidden {
    pub(super) fn new(mesh: &Mesh, view: &View) -> Hidden {
        let tris: Vec<[u32; 3]> = mesh
            .triangulate()
            .iter()
            .map(|t| t.map(|h| mesh.he[h.index()].from))
            .collect();
        let near = mesh.bounding_box().map_or(1e-4, |b| {
            let d: Vec3 = std::array::from_fn(|k| b.max[k] - b.min[k]);
            (length(d) * 1e-4).max(8.0 * rounding(&b) as f32)
        });
        let mid = (mesh.bounding_box()).map_or([0.0; 3], |b| b.center().map(|x| x as f64));
        let own = |p: &Point3| std::array::from_fn(|k| (p[k] as f64 - mid[k]) as f32);
        let pos: Vec<Point3> = mesh.positions().iter().map(own).collect();
        Hidden {
            bvh: Bvh::new(&pos, &tris),
            mid,
            back: view.w.map(|x| -x),
            near,
        }
    }
    pub(super) fn hides(&self, p: V) -> bool {
        self.beyond(p, 0.0)
    }
    /// The same, but for what is no more than `slack` before `p`.
    fn beyond(&self, p: V, slack: f64) -> bool {
        let p = std::array::from_fn(|k| (p[k] - self.mid[k]) as f32);
        let from = self.near + slack as f32;
        self.bvh.intersect_any(p, self.back, from, f32::INFINITY)
    }

    /// Whether at least half of the polyline `line` is in sight, by places
    /// evenly along it. (Which end it starts from makes no difference.)
    pub(super) fn half_of_line(&self, line: &[V]) -> bool {
        const PLACES: usize = 64;
        let long = |x: &[V]| vlen(vsub(x[0], x[1]));
        let all: f64 = line.windows(2).map(long).sum();
        let mut at = [[0.0; 3]; PLACES];
        let mut rest = line.windows(2);
        let (mut now, mut from) = (rest.next().expect("an edge"), 0.0);
        for (k, at) in at.iter_mut().enumerate() {
            let t = (k as f64 + 0.5) / PLACES as f64 * all;
            while t > from + long(now) {
                let Some(next) = rest.next() else { break };
                from += long(now);
                now = next;
            }
            let part = (t - from) / long(now).max(1e-300);
            *at = vlerp(now[0], now[1], part.min(1.0));
        }
        let few = [3, 11, 19, 27, 36, 44, 52, 60];
        self.half(&few, PLACES, |k| (at[k], 1.0), 0.0)
    }

    /// Whether at least half of the polygon `p` is in sight, as large as it
    /// looks: asked at eight places in each of sixteen rows, which hang on
    /// its outline in the view alone, not on its triangles or where it
    /// starts.
    ///
    /// Its own surface is within `bent` of it, or of what its corners make it.
    fn half_of_face(&self, view: &View, p: &[V], bent: f64) -> bool {
        const ROWS: usize = 16;
        const PLACES: usize = 8;
        // (Turned by 0.37: rows along the edges of what is in front, often
        // along an axis, would be on one side of them or not by rounding.)
        const TURN: [f64; 2] = [0.932_327_345_606_034, 0.361_615_431_964_962];
        let at: Vec<(P2, V)> = (p.iter())
            .map(|&p| {
                let [x, y] = view.p64(p);
                let [c, s] = TURN;
                ([x * c - y * s, x * s + y * c], p)
            })
            .collect();
        let n = unit((1..p.len() - 1).fold([0.0; 3], |n: V, i| {
            let x = vcross(vsub(p[i], p[0]), vsub(p[i + 1], p[0]));
            std::array::from_fn(|k| n[k] + x[k])
        }));
        let up = |p: &V| vdot(vsub(*p, at[0].1), n);
        let (lo, hi) = (p.iter().map(up)).fold((0.0f64, 0.0f64), |a, x| (a.0.min(x), a.1.max(x)));
        let slope = vdot(n, view.w.map(|x| x as f64)).abs();
        let slack = bent.max(hi - lo) / slope.max(1e-6);
        let (lo, hi) = (at.iter()).fold((f64::INFINITY, f64::NEG_INFINITY), |a, x| {
            (a.0.min(x.0[1]), a.1.max(x.0[1]))
        });
        let mut rows: Vec<(Vec<[(f64, V); 2]>, f64)> = Vec::with_capacity(ROWS);
        for j in 0..ROWS {
            let y = lo + (j as f64 + 0.5) / ROWS as f64 * (hi - lo);
            let mut met: Vec<(f64, V)> = Vec::new();
            for (i, &a) in at.iter().enumerate() {
                let b = at[(i + 1) % at.len()];
                if (a.0[1] > y) != (b.0[1] > y) {
                    let (a, b) = if a.0[1] > y { (b, a) } else { (a, b) };
                    let t = (y - a.0[1]) / (b.0[1] - a.0[1]);
                    met.push((a.0[0] + t * (b.0[0] - a.0[0]), vlerp(a.1, b.1, t)));
                }
            }
            met.sort_by(|a, b| a.0.total_cmp(&b.0));
            let two: Vec<_> = met.chunks_exact(2).map(|x| [x[0], x[1]]).collect();
            let long = two.iter().map(|[a, b]| b.0 - a.0).sum();
            rows.push((two, long));
        }
        let place = |k: usize| {
            let (two, long) = &rows[k / PLACES];
            let mut t = ((k % PLACES) as f64 + 0.5) / PLACES as f64 * long;
            let mut p = at[0].1;
            for [a, b] in two {
                let own = b.0 - a.0;
                p = vlerp(a.1, b.1, (t / own.max(1e-300)).min(1.0));
                if t <= own {
                    break;
                }
                t -= own;
            }
            (p, *long)
        };
        let few = [9, 13, 42, 46, 73, 77, 106, 110];
        self.half(&few, ROWS * PLACES, place, slack)
    }

    /// Whether at least half of `n` places, each with its weight, is in sight:
    /// only `few` are asked if those all agree. (Half of it hidden to within a
    /// hundredth is half.)
    fn half(&self, few: &[usize], n: usize, at: impl Fn(usize) -> (V, f64), slack: f64) -> bool {
        let hides = |k: usize| self.beyond(at(k).0, slack);
        let first = hides(few[0]);
        if few[1..].iter().all(|&k| hides(k) == first) {
            return !first;
        }
        let all: f64 = (0..n).map(|k| at(k).1).sum();
        let (mut seen, mut not) = (0.0, 0.0);
        for k in 0..n {
            let sum = if hides(k) { &mut not } else { &mut seen };
            *sum += at(k).1;
            if not > 0.505 * all {
                return false;
            }
            if seen >= 0.495 * all {
                return true;
            }
        }
        true
    }
}

/// Straight segments in the view plane, found by box through a grid.
pub(super) struct Outline {
    pts: Vec<P2>,
    /// (Each from the lesser end, by place: which way it was drawn makes no
    /// difference to the cut.)
    segs: Vec<(u32, u32)>,
    /// The first and last point of an open one.
    tips: Option<[u32; 2]>,
    pub(super) closed: bool,
    cells: Cells,
    /// Per cell: the range of `ids` with its segments.
    start: Vec<u32>,
    ids: Vec<u32>,
}

impl Outline {
    /// The polyline `points`.
    pub(super) fn from_points(
        view: &View,
        points: &[Point3],
        closed: bool,
        thr: f64,
    ) -> Result<Outline, KnifeError> {
        let pts: Vec<P2> = points.iter().map(|&p| view.p(p)).collect();
        let n = pts.len() as u32;
        let mut segs: Vec<(u32, u32)> = (1..n).map(|i| (i - 1, i)).collect();
        if closed {
            segs.push((n - 1, 0));
        }
        let same = weld(&pts, thr);
        for s in &mut segs {
            *s = (same[s.0 as usize], same[s.1 as usize]);
        }
        segs.retain(|s| s.0 != s.1);
        // (What it goes there and back must be the same both ways: led over a
        // corner of the mesh one way alone it would not cancel.)
        lead(&pts, &mut segs, thr, &mut Work::new())?;
        for s in &mut segs {
            if pts[s.1 as usize] < pts[s.0 as usize] {
                *s = (s.1, s.0);
            }
        }
        let tips = [same[0], same[n as usize - 1]];
        let mut line = Outline::new(pts, segs, closed, thr);
        line.tips = (!closed).then_some(tips);
        Ok(line)
    }

    /// The outline of `cutter`: its open border, or its silhouette if it is
    /// closed, without the parts inside another part's outline.
    pub(super) fn from_mesh(view: &View, cutter: &Mesh, thr: f64) -> Result<Outline, KnifeError> {
        let mut segs: Vec<(u32, u32)> = Vec::new();
        for h in 0..cutter.he.len() {
            let x = cutter.he[h];
            if x.from != DEAD && x.face != NONE && cutter.he[h ^ 1].face == NONE {
                segs.push((x.from, cutter.he[h ^ 1].from));
            }
        }
        if segs.is_empty() {
            let front: Vec<bool> = collect(cutter.f_he.len(), |f| {
                cutter.f_he[f] != DEAD && view.front(cutter.face_newell(FaceId(f as u32)))
            });
            for h in 0..cutter.he.len() {
                let x = cutter.he[h];
                if x.from != DEAD
                    && x.face != NONE
                    && front[x.face as usize]
                    && !front[cutter.he[h ^ 1].face as usize]
                {
                    segs.push((x.from, cutter.he[h ^ 1].from));
                }
            }
        }
        if segs.len() > MAX_KNIFE_POINTS {
            return Err(KnifeError::PointCount(segs.len()));
        }
        // Keep only the used points.
        let mut slot = vec![NONE; cutter.v_he.len()];
        let mut pts: Vec<P2> = Vec::new();
        for s in &mut segs {
            for v in [&mut s.0, &mut s.1] {
                let k = &mut slot[*v as usize];
                if *k == NONE {
                    *k = pts.len() as u32;
                    pts.push(view.p(cutter.pos[*v as usize]));
                }
                *v = *k;
            }
        }
        // Seen edge-on, a flat cutter covers nothing.
        let at = |s: &(u32, u32)| (pts[s.0 as usize], pts[s.1 as usize]);
        let (cover, len) = segs.iter().map(at).fold((0.0, 0.0), |(c, l), (a, b)| {
            let o = pts[segs[0].0 as usize];
            (c + cross2(sub2(a, o), sub2(b, o)), l + len2(sub2(b, a)))
        });
        if segs.is_empty() || cover.abs() <= 1e-9 * len * len {
            return Err(KnifeError::NoOutline);
        }
        // (Leaving short edges out instead would open the outline.)
        let to = weld(&pts, thr);
        for s in &mut segs {
            *s = (to[s.0 as usize], to[s.1 as usize]);
        }
        segs.retain(|s| s.0 != s.1);
        if segs.is_empty() {
            return Err(KnifeError::TooSmall);
        }
        let (pts, mut segs) = border(pts, &segs)?;
        // (Points nearer than that may come up where parts cross.)
        let to = weld(&pts, thr);
        for s in &mut segs {
            *s = (to[s.0 as usize], to[s.1 as usize]);
        }
        segs.retain(|s| s.0 != s.1);
        // What it goes over twice, there and back, as round a face of the
        // cutter seen edge-on, cancels.
        lead(&pts, &mut segs, thr, &mut Work::new())?;
        segs.sort_unstable();
        let odd = segs.chunk_by(|a, b| a == b).filter(|x| x.len() % 2 == 1);
        segs = odd.map(|x| x[0]).collect();
        if segs.is_empty() {
            return Err(KnifeError::TooSmall);
        }
        Ok(Outline::new(pts, segs, true, thr))
    }

    fn new(pts: Vec<P2>, segs: Vec<(u32, u32)>, closed: bool, pad: f64) -> Outline {
        let at = |k: usize| {
            let s: (u32, u32) = segs[k];
            (pts[s.0 as usize], pts[s.1 as usize])
        };
        let (cells, mut start) = Cells::fit(segs.len(), at, pad);
        let g = cells.g;
        for c in 0..g * g {
            start[c + 1] += start[c];
        }
        let mut next = start.clone();
        let mut ids = vec![0u32; start[g * g] as usize];
        for k in 0..segs.len() {
            let (a, b) = at(k);
            cells.walk(a, b, pad, |c| {
                ids[next[c] as usize] = k as u32;
                next[c] += 1;
            });
        }
        Outline {
            pts,
            segs,
            tips: None,
            closed,
            cells,
            start,
            ids,
        }
    }

    /// Entries in one row of the grid on average: what an inside test costs.
    pub(super) fn row_len(&self) -> u64 {
        (self.ids.len() / self.cells.g + 1) as u64
    }

    #[cfg(test)]
    pub(super) fn all(&self) -> Vec<(P2, P2)> {
        (0..self.segs.len()).map(|k| self.seg(k)).collect()
    }

    /// Entries in the grid.
    #[cfg(test)]
    pub(super) fn index_len(&self) -> usize {
        self.ids.len()
    }

    fn seg(&self, k: usize) -> (P2, P2) {
        let s = self.segs[k];
        (self.pts[s.0 as usize], self.pts[s.1 as usize])
    }

    /// Cells the box touches: `[x0, y0, x1, y1]`.
    fn reach(&self, lo: P2, hi: P2) -> Option<[usize; 4]> {
        if !(lo[0] <= self.cells.hi[0]
            && lo[1] <= self.cells.hi[1]
            && hi[0] >= self.cells.lo[0]
            && hi[1] >= self.cells.lo[1])
        {
            return None;
        }
        let c = |x: f64, k: usize| self.cells.slot(x, k);
        Some([c(lo[0], 0), c(lo[1], 1), c(hi[0], 0), c(hi[1], 1)])
    }

    /// Segments that may touch the box, ascending, into `out`; returns how
    /// many entries were looked at.
    fn near(&self, lo: P2, hi: P2, out: &mut Vec<u32>) -> usize {
        out.clear();
        let Some([x0, y0, x1, y1]) = self.reach(lo, hi) else {
            return 0;
        };
        for y in y0..=y1 {
            for x in x0..=x1 {
                let c = y * self.cells.g + x;
                out.extend_from_slice(
                    &self.ids[self.start[c] as usize..self.start[c + 1] as usize],
                );
            }
        }
        let all = out.len();
        if x1 > x0 || y1 > y0 {
            out.sort_unstable();
            out.dedup();
        }
        all
    }

    /// How far `q` is from the line, if no farther than `pad`.
    fn off(&self, q: P2, pad: f64) -> f64 {
        let mut near = Vec::new();
        let [lo, hi] = [-pad, pad].map(|d| [q[0] + d, q[1] + d]);
        self.near(lo, hi, &mut near);
        let off = near.iter().map(|&k| {
            let (a, b) = self.seg(k as usize);
            nearest_on_seg(a, b, q).1
        });
        off.fold(f64::INFINITY, f64::min)
    }

    /// Even-odd inside test.
    pub(super) fn inside(&self, q: P2) -> bool {
        let Some([x0, y0, _, _]) = self.reach(q, q) else {
            return false;
        };
        // (Over the segments a ray from `q` to +x crosses.)
        let mut odd = false;
        for x in x0..self.cells.g {
            let c = y0 * self.cells.g + x;
            for &k in &self.ids[self.start[c] as usize..self.start[c + 1] as usize] {
                let (a, b) = self.seg(k as usize);
                if (a[1] > q[1]) == (b[1] > q[1]) {
                    continue;
                }
                let at = a[0] + (q[1] - a[1]) / (b[1] - a[1]) * (b[0] - a[0]);
                // A segment lies in several cells: count it where it
                // crosses the ray's height.
                odd ^= at > q[0] && self.cells.slot(at, 0) == x;
            }
        }
        odd
    }
}

/// The border of what the closed outlines `segs` go round, some other than
/// zero times in all: the pieces with that on one side only, new points where
/// they cross. As the border of an area it is closed itself, whatever the
/// outlines do: worked out exactly, on a grid finer than an f32.
#[allow(clippy::type_complexity)]
fn border(mut pts: Vec<P2>, segs: &[(u32, u32)]) -> Result<(Vec<P2>, Vec<(u32, u32)>), KnifeError> {
    let (mut lo, mut ext) = ([f64::INFINITY; 2], 0.0f64);
    let used = || segs.iter().flat_map(|s| [s.0, s.1]);
    for p in used().map(|i| pts[i as usize]) {
        lo = [lo[0].min(p[0]), lo[1].min(p[1])];
    }
    for p in used().map(|i| pts[i as usize]) {
        ext = ext.max(p[0] - lo[0]).max(p[1] - lo[1]);
    }
    // Within a triangle with corners 0, `2 N` and `2 N`, off its sides.
    let step = ext / (N - 2) as f64;
    let first = pts.len() as u32;
    let mut at: Vec<(u32, P)> = vec![
        (first, [0, 0]),
        (first + 1, [2 * N, 0]),
        (first + 2, [0, 2 * N]),
    ];
    let mut slot = vec![NONE; pts.len()];
    let mut same: FxHashMap<P, u32> = FxHashMap::default();
    for i in used() {
        if slot[i as usize] == NONE {
            let p = [0, 1].map(|k| 1 + ((pts[i as usize][k] - lo[k]) / step).round() as i64);
            slot[i as usize] = *same.entry(p).or_insert_with(|| {
                at.push((i, p));
                at.len() as u32 - 1
            });
        }
    }
    let ways: Vec<Edge<()>> = (segs.iter())
        .map(|s| ([slot[s.0 as usize], slot[s.1 as usize]], ()))
        .filter(|s| s.0[0] != s.0[1])
        .collect();
    pts.resize(first as usize + 3, [0.0; 2]);
    let made = |p: [f64; 2]| pts.push([0, 1].map(|k| lo[k] + (p[k] - 1.0) * step));
    let mut work = Work::new();
    let (ways, cross) = crossings(&ways, &at, first + 3, made, &mut work)?;
    // How often more each piece runs up the ids than down.
    let mut up: Vec<Edge<i32>> = (ways.iter())
        .map(|(e, _)| {
            (
                [e[0].min(e[1]), e[0].max(e[1])],
                if e[0] < e[1] { 1 } else { -1 },
            )
        })
        .collect();
    up.sort_unstable();
    up.dedup_by(|x, kept| {
        let same = x.0 == kept.0;
        kept.1 += if same { x.1 } else { 0 };
        same
    });
    let tris = triangles(&at, [0, 1, 2], &cross, &up, &mut work)?;
    // From the outermost triangle on inwards: over a piece that runs with it
    // on the left, a triangle is gone round once more than the next one.
    let mut sides: Vec<([u32; 2], u32, u32)> = Vec::with_capacity(3 * tris.len());
    for (t, c) in (0..).zip(&tris) {
        for i in 0..3 {
            let (a, b) = (c[i], c[(i + 1) % 3]);
            sides.push(([a.min(b), a.max(b)], u32::from(a > b), t));
        }
    }
    sides.sort_unstable();
    // Per triangle the next ones, and how much more often those are gone
    // round.
    let mut next: Vec<[(u32, i32); 3]> = vec![[(NONE, 0); 3]; tris.len()];
    let mut start = 0;
    let more = |e: [u32; 2]| (up.binary_search_by_key(&e, |x| x.0)).map_or(0, |k| up[k].1);
    for two in sides.chunk_by(|a, b| a.0 == b.0) {
        let &[(e, _, l), (_, _, r)] = two else {
            if two[0].0 == [first, first + 1] {
                start = two[0].2;
            }
            continue;
        };
        // (`l` has it running up on its left.)
        let n = more(e);
        for (t, o, n) in [(l, r, -n), (r, l, n)] {
            let free = next[t as usize].iter_mut().find(|x| x.0 == NONE);
            *free.expect("three sides") = (o, n);
        }
    }
    let mut round = vec![i32::MAX; tris.len()];
    round[start as usize] = 0;
    let mut open = vec![start];
    while let Some(t) = open.pop() {
        for (o, n) in next[t as usize].into_iter().filter(|x| x.0 != NONE) {
            if round[o as usize] == i32::MAX {
                round[o as usize] = round[t as usize] + n;
                open.push(o);
            }
        }
    }
    let mut out = Vec::new();
    for two in sides.chunk_by(|a, b| a.0 == b.0) {
        if let &[(e, _, l), (_, _, r)] = two {
            if (round[l as usize] == 0) != (round[r as usize] == 0) {
                out.push((e[0], e[1]));
            }
        }
    }
    Ok((pts, out))
}

/// Leads an outline over its points beside it (within the threshold, which is
/// where a cut would lead it over them), so that what it goes over twice,
/// there and back, is the same pieces both ways.
fn lead(
    pts: &[P2],
    segs: &mut Vec<(u32, u32)>,
    thr: f64,
    work: &mut Work,
) -> Result<(), KnifeError> {
    for s in segs.iter_mut() {
        if pts[s.1 as usize] < pts[s.0 as usize] {
            *s = (s.1, s.0);
        }
    }
    let at = |i: usize| (pts[segs[i].0 as usize], pts[segs[i].1 as usize]);
    let index = Segments::new(segs.len(), at, thr);
    let mut used: Vec<u32> = segs.iter().flat_map(|s| [s.0, s.1]).collect();
    used.sort_unstable();
    used.dedup();
    let mut on: Vec<(u32, f64, u32)> = Vec::new();
    let mut near: Vec<u32> = Vec::new();
    for i in used {
        let p = pts[i as usize];
        near.clear();
        index.along(p, p, |s| near.push(s));
        near.sort_unstable();
        near.dedup();
        work.step(8 * near.len())?;
        for &s in &near {
            let (a, b) = segs[s as usize];
            let (r, d) = nearest_on_seg(pts[a as usize], pts[b as usize], p);
            if d <= thr && a != i && b != i && r > 0.0 && r < 1.0 {
                on.push((s, r, i));
            }
        }
    }
    on.sort_unstable_by(|a, b| a.0.cmp(&b.0).then(a.1.total_cmp(&b.1)).then(a.2.cmp(&b.2)));
    let mut led = Vec::with_capacity(segs.len() + on.len());
    let mut on = on.into_iter().peekable();
    for (k, &(a, b)) in (0..).zip(segs.iter()) {
        let mut from = a;
        while let Some((_, _, i)) = on.next_if(|x| x.0 == k) {
            led.push((from.min(i), from.max(i)));
            from = i;
        }
        led.push((from.min(b), from.max(b)));
    }
    *segs = led;
    Ok(())
}

/// For every point itself or, within the threshold, the nearest lesser point
/// that stayed itself: by place, so that it is the same whichever way round
/// the line is drawn.
fn weld(pts: &[P2], thr: f64) -> Vec<u32> {
    let far = (pts.iter().flatten()).fold(0.0f64, |m, x| m.max(x.abs()));
    let size = thr.max(1e-12 * far).max(1e-300);
    // (Points that stayed are apart, so few share a cell.)
    let mut last: FxHashMap<[i64; 2], u32> = FxHashMap::default();
    let mut before = vec![NONE; pts.len()];
    let mut to = vec![NONE; pts.len()];
    let mut order: Vec<u32> = (0..pts.len() as u32).collect();
    let place = |i: u32| pts[i as usize];
    order.sort_by(|&a, &b| {
        let ([ax, ay], [bx, by]) = (place(a), place(b));
        ax.total_cmp(&bx).then(ay.total_cmp(&by)).then(a.cmp(&b))
    });
    for i in order {
        let p = place(i);
        let c = p.map(|x| (x / size).floor() as i64);
        let mut best = (f64::INFINITY, p, i);
        for k in 0..9 {
            let mut at = last.get(&[c[0] + k % 3 - 1, c[1] + k / 3 - 1]).copied();
            while let Some(q) = at.filter(|&q| q != NONE) {
                let d = len2(sub2(p, pts[q as usize]));
                if d <= thr && (d, place(q), q) < best {
                    best = (d, place(q), q);
                }
                at = Some(before[q as usize]);
            }
        }
        if best.2 == i {
            before[i as usize] = last.insert(c, i).unwrap_or(NONE);
        }
        to[i as usize] = best.2;
    }
    to
}

/// [`collect`] for what splits polygons: by this thread's [`Rule`].
fn by_rule<T: Send, F: Fn(usize) -> T + Sync + Send>(n: usize, f: F) -> Vec<T> {
    let rule = Rule::here();
    collect(n, |k| {
        let _rule = rule.enter();
        f(k)
    })
}

/// The bits the outline cuts in every face.
pub(super) fn cuts(
    mesh: &Mesh,
    view: &View,
    line: &Outline,
    hidden: Option<&Hidden>,
    thr: f64,
) -> Result<Vec<Cut>, KnifeError> {
    let work = SharedWork::default();
    let per_face: Vec<Option<Cut>> = by_rule(mesh.f_he.len(), |f| {
        // (Over the limit nothing is kept.)
        (mesh.f_he[f] != DEAD)
            .then(|| face_bits(mesh, view, line, hidden, thr, f as u32, &work))
            .flatten()
    });
    work.check()?;
    Ok(per_face.into_iter().flatten().collect())
}

/// The box of a face in the view, or `None` if it misses `line`.
fn seen(mesh: &Mesh, view: &View, line: &Outline, f: u32, pad: f64) -> Option<[P2; 2]> {
    let (mut lo, mut hi) = ([f64::INFINITY; 2], [f64::NEG_INFINITY; 2]);
    for v in mesh.face_vertices(FaceId(f)) {
        let p = view.p(mesh.pos[v.index()]);
        for k in 0..2 {
            lo[k] = lo[k].min(p[k] - pad);
            hi[k] = hi[k].max(p[k] + pad);
        }
    }
    line.reach(lo, hi).map(|_| [lo, hi])
}

/// Where a segment of the line meets a corner or wire, and whether that is
/// before its start (-1), after its end (1) or on it.
#[derive(Clone, Copy)]
struct Hit {
    at: At,
    r: f64,
    out: i8,
}

/// The bits in one face; `None` without any, or once `work` is used up.
///
/// Per segment every corner of the face is on the left, on the right or, up
/// to the threshold, on it. That alone says how the segment runs through each
/// triangle, so what one triangle says of a side the next one says too: the
/// line has no gaps, however the triangles lie to the view. A wire is met at
/// a place worked out from its two ends in its own order, the same for all
/// who share it; one between two corners on the segment is met along it.
fn face_bits(
    mesh: &Mesh,
    view: &View,
    line: &Outline,
    hidden: Option<&Hidden>,
    thr: f64,
    f: u32,
    work: &SharedWork,
) -> Option<Cut> {
    let [lo, hi] = seen(mesh, view, line, f, thr)?;
    work.add(0, 0).then_some(())?;
    let mut near = Vec::new();
    // (Gathering and sorting them costs a few steps each.)
    let looked = line.near(lo, hi, &mut near);
    work.add(8 * looked as u64, 0).then_some(())?;
    if near.is_empty() || hidden.is_some() && !view.front(mesh.face_newell(FaceId(f))) {
        return None;
    }
    let fan = Fan::new(mesh, f);
    let flat: Vec<P2> = fan
        .vs
        .iter()
        .map(|&v| view.p(mesh.pos[v as usize]))
        .collect();
    let mut bits: Vec<Bit> = Vec::new();
    let mut tips: Vec<Tip> = Vec::new();
    let is_tip = |id: u32| line.tips.is_some_and(|t| t.contains(&id));
    // Per bit how far along the segment it starts and ends.
    let mut own: Vec<([f64; 2], Bit)> = Vec::new();
    let mut corners: Vec<(f64, Hit)> = Vec::with_capacity(flat.len());
    for &k in &near {
        let (q0, q1) = line.seg(k as usize);
        let (id0, id1) = line.segs[k as usize];
        let d = sub2(q1, q0);
        let len = len2(d);
        let d = d.map(|x| x / len);
        // (`s`: 1 for the end of what is before it, -1 of what is after it.)
        let tip = |p: V, s: f64| Tip {
            p,
            on: view.dir(d.map(|x| s * x)),
            up: view.w.map(|x| x as f64),
        };
        work.add(16 * flat.len() as u64, 0).then_some(())?;
        // (An end of the line just on an edge, or on a face seen edge-on, would
        // reach it or not by rounding: it does, up to half the threshold.)
        let [slack0, slack1] = [id0, id1].map(|x| if is_tip(x) { 0.5 } else { 1e-6 } * thr);
        let out = |r: f64| match r {
            r if r < -slack0 => -1,
            r if r > len + slack1 => 1,
            _ => 0,
        };
        corners.clear();
        corners.extend(flat.iter().zip(0..).map(|(&p, c)| {
            let to = sub2(p, q0);
            let (s, r) = (cross2(d, to), dot2(d, to));
            let end = len2(to) <= thr || len2(sub2(p, q1)) <= thr;
            let hit = Hit {
                at: At::Corner(c),
                r,
                out: if end { 0 } else { out(r) },
            };
            (if end || s.abs() <= thr { 0.0 } else { s }, hit)
        }));
        if corners.iter().all(|c| c.0 > 0.0) || corners.iter().all(|c| c.0 < 0.0) {
            continue;
        }
        let had = bits.len();
        own.clear();
        for (t, tri) in fan.tris.iter().enumerate() {
            let c = tri.map(|c| corners[c as usize]);
            let mut hits = [None; 3];
            for i in 0..3 {
                let (a, b) = (c[i], c[(i + 1) % 3]);
                hits[i] = if a.0 == 0.0 {
                    Some(a.1)
                } else if a.0 * b.0 < 0.0 {
                    let w = fan.sides[t][i];
                    let [a, b] = fan.wires[w as usize].map(|c| corners[c as usize]);
                    let x = a.0 / (a.0 - b.0);
                    let r = a.1.r + x * (b.1.r - a.1.r);
                    let t = (x * N as f64).round() as i64;
                    let at = At::Wire {
                        w,
                        t: t.clamp(1, N - 1),
                    };
                    Some(Hit { at, r, out: out(r) })
                } else {
                    None
                };
            }
            if hits.iter().all(|h| h.is_none()) {
                continue;
            }
            // The names each end of the segment has here belong together.
            // (A triangle seen edge-on may be all that joins them.)
            let tri = t as u32;
            let names = [(q0, id0), (q1, id1)].map(|(q, id)| within(&fan, t, &flat, q, id, thr));
            for (names, r) in names.iter().zip([0.0, len]) {
                let mut names = names.iter().flatten();
                let a = *names.next().expect("it has a place");
                for &b in names.filter(|&&b| b != a) {
                    let run = Run::LINK;
                    own.push(([r; 2], Bit { tri, a, b, run }));
                }
            }
            let mut two = hits.into_iter().flatten();
            let (Some(a), Some(b), None) = (two.next(), two.next(), two.next()) else {
                continue;
            };
            if a.out == b.out && a.out != 0 {
                continue;
            }
            // (Nor is anything here of an end met where it goes in or later.)
            let past = |a: Hit, b: Hit| {
                b.out < 0 && a.r <= 0.0 && is_tip(id0) || b.out > 0 && a.r >= len && is_tip(id1)
            };
            if past(a, b) || past(b, a) {
                continue;
            }
            // From where it is met, or from the end of the segment within: of
            // its names there one beside where the segment is met, if any.
            let end = |h: Hit, other: Hit| {
                let (names, r) = match h.out {
                    0 => return (h.at, h.r),
                    -1 => (names[0], 0.0),
                    _ => (names[1], len),
                };
                let mut all = names.into_iter().flatten();
                let beside = |x: &At| other.out == 0 && fan.same_side(t, *x, other.at);
                let at = all.clone().find(beside).or(all.next());
                (at.expect("it has a place"), r)
            };
            // Corners on the segment count as just right of it, so it runs
            // along a side between two of them only in a triangle on its left.
            let run = match c.iter().filter(|c| c.0 == 0.0).count() {
                2 if c.iter().any(|c| c.0 < 0.0) => Run::EVEN,
                _ => Run::ODD,
            };
            let ((a, ra), (b, rb)) = (end(a, b), end(b, a));
            if a != b {
                let ([a, b], r) = match ra <= rb {
                    true => ([a, b], [ra, rb]),
                    false => ([b, a], [rb, ra]),
                };
                own.push((r, Bit { tri, a, b, run }));
                if is_tip(id0) && r[0] <= 2.0 * thr {
                    tips.push(tip(fan.point(mesh, t, a), -1.0));
                }
                if is_tip(id1) && r[1] >= len - 2.0 * thr {
                    tips.push(tip(fan.point(mesh, t, b), 1.0));
                }
            }
        }
        // (What a closed line has hidden goes once it is joined.)
        if let Some(h) = hidden.filter(|_| !line.closed) {
            visible(mesh, &fan, h, &mut own, &mut tips, tip);
        }
        if corners.iter().filter(|c| c.0 == 0.0).count() > 2 {
            let (links, ran): (Vec<Bit>, _) = own.iter().map(|x| x.1).partition(|x| x.run.link);
            bits.extend(links);
            bits.extend(over_corners(&fan, ran, &flat, &corners));
        } else {
            bits.extend(own.iter().map(|x| x.1));
        }
        work.add(0, (bits.len() - had) as u64).then_some(())?;
    }
    (!bits.is_empty()).then_some(Cut { fan, bits, tips })
}

/// The bits of one segment, led over the corners it touches: where those are
/// all three of a triangle, it goes along two of its sides. The triangle
/// beside it has it along the third, a diagonal, which is there or not by how
/// the face is split. (Points go to the nearest place there as the viewer sees
/// it: a triangle seen edge-on may be wide, and what is nearest in it off the
/// line.)
fn over_corners(fan: &Fan, bits: Vec<Bit>, flat: &[P2], corners: &[(f64, Hit)]) -> Vec<Bit> {
    let mut over: Vec<Option<usize>> = vec![None; fan.wires.len()];
    let mut thin = vec![false; fan.tris.len()];
    for (t, tri) in fan.tris.iter().enumerate() {
        let c = tri.map(|c| corners[c as usize]);
        if c.iter().any(|c| c.0 != 0.0) {
            continue;
        }
        let r = c.map(|c| c.1.r);
        for i in 0..3 {
            let (a, b) = (r[(i + 1) % 3], r[(i + 2) % 3]);
            let w = fan.sides[t][(i + 1) % 3];
            if a.min(b) < r[i] && r[i] < a.max(b) && !fan.is_edge(w) {
                thin[t] = true;
                over[w as usize].get_or_insert(t);
            }
        }
    }
    let at = |c: u32| [flat[c as usize][0], flat[c as usize][1], 0.0];
    super::surface::lead_over(fan, at, bits, &over, &thin)
}

/// Where the point `q` of the line is in triangle `t`: at a corner, or on a
/// side, within the threshold, or inside. The same for every segment that
/// ends there. All the sides as near are named, the nearest first: another
/// triangle there may have taken any of them.
fn within(fan: &Fan, t: usize, flat: &[P2], q: P2, key: u32, thr: f64) -> [Option<At>; 4] {
    let c = fan.tris[t];
    let p = c.map(|c| flat[c as usize]);
    let mut near = [(f64::INFINITY, None); 4];
    for i in 0..3 {
        let d = len2(sub2(q, p[i]));
        if d <= thr * (1.0 - 1e-6) && (near[0].1.is_none() || -d > near[0].0) {
            // (Before any side.)
            near[0] = (-d, Some(At::Corner(c[i])));
        }
        let w = fan.sides[t][i];
        let [a, b] = fan.wires[w as usize].map(|c| flat[c as usize]);
        let (r, d) = nearest_on_seg(a, b, q);
        if d <= thr * (1.0 + 1e-6) {
            near[i + 1] = (d, Some(fan.on(w, (r * N as f64).round() as i64)));
        }
    }
    near[0].0 = if near[0].1.is_some() {
        -1.0
    } else {
        f64::INFINITY
    };
    near.sort_by(|a, b| a.0.total_cmp(&b.0));
    if near[0].1.is_some() {
        return near.map(|x| x.1);
    }
    let (u, v, x) = (sub2(p[1], p[0]), sub2(p[2], p[0]), sub2(q, p[0]));
    let all = cross2(u, v);
    let part = |x: f64| ((x / all * N as f64).round() as i64).clamp(1, N - 2);
    let x1 = part(cross2(x, v));
    let y = part(cross2(u, x)).min(N - 1 - x1);
    [Some(At::In { key, x: x1, y }), None, None, None]
}

/// Keeps what the viewer sees of the bits of one segment, and adds to `tips`
/// where the rest ends. A run of bits through the face is judged by its
/// middle, whole: it is in sight if it is on either side of the line there,
/// in any of its layers if the face folds back in the view. (Lines are often
/// drawn just where the edge of something before them is seen, or end as far
/// on both sides of it; which side of that the middle itself is on is up to
/// rounding.)
fn visible(
    mesh: &Mesh,
    fan: &Fan,
    hidden: &Hidden,
    own: &mut Vec<([f64; 2], Bit)>,
    tips: &mut Vec<Tip>,
    tip: impl Fn(V, f64) -> Tip,
) {
    own.sort_by(|a, b| a.0[0].total_cmp(&b.0[0]).then(a.0[1].total_cmp(&b.0[1])));
    let mut keep = Vec::with_capacity(own.len());
    let mut rest = &own[..];
    while let Some(first) = rest.first() {
        // The pieces that overlap or follow on from each other.
        let (from, mut to, mut end, mut n) = (first.0[0], first.0[1], first.1.b, 1);
        for (r, x) in &rest[1..] {
            if r[0] >= to && r[0] < r[1] && x.a != end && x.a != rest[n - 1].1.b {
                break;
            }
            if r[1] >= to {
                (to, end) = (r[1], x.b);
            }
            n += 1;
        }
        let run;
        (run, rest) = rest.split_at(n);
        let m = 0.5 * (from + to);
        let see = |(r, x): &([f64; 2], Bit)| {
            let t = ((m - r[0]) / (r[1] - r[0]).max(1e-300)).clamp(0.0, 1.0);
            let [p, q] = [x.a, x.b].map(|e| fan.point(mesh, x.tri as usize, e));
            let c = fan.tris[x.tri as usize].map(|c| fan.corner(mesh, c));
            let normal = unit(vcross(vsub(c[1], c[0]), vsub(c[2], c[0])));
            let along = unit(vsub(q, p));
            let side = vcross(normal, along);
            // (At no angle that edges have to each other.)
            let by = 0.1 * hidden.near as f64;
            let off: V = std::array::from_fn(|k| by * (side[k] + 0.618 * along[k]));
            let mid = vlerp(p, q, t);
            let beside = |s: f64| std::array::from_fn(|k| mid[k] + s * off[k]);
            !hidden.hides(beside(1.0)) || !hidden.hides(beside(-1.0))
        };
        let play = 1e-9 * (to - from);
        let at = |x: &&([f64; 2], Bit)| x.0[0] <= m + play && m <= x.0[1] + play;
        if run.iter().filter(at).any(see) {
            keep.extend_from_slice(run);
        } else {
            // (What is before it ends where it begins.)
            let ends = (run.iter()).flat_map(|(_, x)| [(x.tri, x.a, 1.0), (x.tri, x.b, -1.0)]);
            tips.extend(ends.map(|(k, x, s)| tip(fan.point(mesh, k as usize, x), s)));
        }
    }
    *own = keep;
}

/// The point that speaks for a face: one far from the line, or the farthest.
/// (A line there and back, or a tip of it narrower than the threshold, may
/// run through the middle of a face.)
pub(super) fn spot(mesh: &Mesh, view: &View, line: &Outline, f: FaceId, thr: f64) -> [f64; 3] {
    let mut tris = Vec::new();
    mesh.triangulate_face_into(f, &mut tris, &mut Vec::new());
    let at = |h: HalfEdgeId| pos64(mesh, mesh.he[h.index()].from);
    let normal = mesh.face_newell(f).map(|x| x as f64);
    let mut large: Vec<(f64, [[f64; 3]; 3])> = (tris.iter())
        .map(|t| {
            let p = t.map(at);
            let [a, b, c] = p.map(|p| view.p64(p));
            let n = vcross(vsub(p[1], p[0]), vsub(p[2], p[0]));
            // (Edge-on the largest at all; one the wrong way round is none.)
            let size = cross2(sub2(b, a), sub2(c, a)).abs() + 1e-6 * vlen(n);
            (if vdot(n, normal) < 0.0 { 0.0 } else { size }, p)
        })
        .collect();
    large.sort_by(|a, b| b.0.total_cmp(&a.0));
    // In the plane of the face, which has room however it is seen.
    let k = (0..3).fold(0, |m, k| {
        if normal[k].abs() > normal[m].abs() {
            k
        } else {
            m
        }
    });
    let own = |p: [f64; 3]| -> P2 { [p[(k + 1) % 3], p[(k + 2) % 3]] };
    let rim: Vec<P2> = (mesh.face_vertices(f))
        .map(|v| own(mesh.pos[v.index()].map(|x| x as f64)))
        .collect();
    // The one farthest from the line, if all are near it.
    let mut best: Option<(f64, [f64; 3])> = None;
    for (_, p) in large.iter().take(16) {
        for w in [
            [4, 4, 4],
            [8, 2, 2],
            [2, 8, 2],
            [2, 2, 8],
            [6, 5, 1],
            [1, 6, 5],
            [5, 1, 6],
        ] {
            let w = w.map(|x| x as f64 / 12.0);
            let q: [f64; 3] =
                std::array::from_fn(|k| w[0] * p[0][k] + w[1] * p[1][k] + w[2] * p[2][k]);
            let v = view.p64(q);
            if rim.len() > 3 && !point_in_polygon(&rim, own(q)) {
                continue;
            }
            let off = line.off(v, FAR * thr);
            if off > FAR * thr {
                return q;
            }
            if best.is_none_or(|b| off > b.0) {
                best = Some((off, q));
            }
        }
    }
    let p = large[0].1;
    let middle = || std::array::from_fn(|k| (p[0][k] + p[1][k] + p[2][k]) / 3.0);
    best.map_or_else(middle, |b| b.1)
}

/// What is inside a closed line.
pub(super) struct Sides<'a> {
    pub(super) view: &'a View,
    pub(super) line: &'a Outline,
    pub(super) thr: f64,
    /// Whether each face is that is not cut (see [`inside_faces`]). (Empty if
    /// only the parts are to be counted, which these change nothing about.)
    pub(super) faces: Vec<Option<bool>>,
    /// If only what is in sight is to be cut.
    pub(super) hidden: Option<&'a Hidden>,
    /// Whether all of the line is in or round the faces that are cut. (Only
    /// asserted.)
    pub(super) whole: bool,
    /// The vertices at which it goes on between two faces that are not.
    pub(super) goes_on: Vec<bool>,
}

impl Sides<'_> {
    /// Whether `p` is inside, how far from the line it is (up to a point),
    /// and whether that is so far that nothing can change it.
    pub(super) fn at(&self, p: V) -> (bool, f64, bool) {
        let (q, far) = (self.view.p64(p), FAR * self.thr);
        let off = self.line.off(q, far).min(2.0 * far);
        (self.line.inside(q), off, off > far)
    }
}

/// Nearer to the line than so many snapping distances the cut may have a
/// point on its other side: it moves by that much at most (`Drawn::new` in
/// `check.rs` counts them).
pub(super) const FAR: f64 = 8.0;

/// Which faces are inside the closed outline. `None`: not known, as they face
/// away and only the others are to be cut (`front`).
pub(super) fn inside_faces(
    mesh: &Mesh,
    view: &View,
    line: &Outline,
    front: bool,
    thr: f64,
) -> Vec<Option<bool>> {
    by_rule(mesh.f_he.len(), |f| {
        let id = FaceId(f as u32);
        if mesh.f_he[f] == DEAD || front && !view.front(mesh.face_newell(id)) {
            return None;
        }
        let near = seen(mesh, view, line, f as u32, 0.0).is_some();
        Some(near && line.inside(view.p64(spot(mesh, view, line, id, thr))))
    })
}

/// Those of `faces` the viewer sees, at least half of each. `bent`: between
/// what heights the first ones' faces were before they were cut.
pub(super) fn in_sight(
    mesh: &Mesh,
    view: &View,
    hidden: &Hidden,
    faces: &[FaceId],
    bent: &[f64],
) -> Vec<FaceId> {
    let see = collect(faces.len(), |k| {
        view.front(mesh.face_newell(faces[k])) && {
            let p: Vec<V> = (mesh.face_vertices(faces[k]))
                .map(|v| pos64(mesh, v.0))
                .collect();
            hidden.half_of_face(view, &p, bent.get(k).copied().unwrap_or(0.0))
        }
    });
    let seen = faces.iter().zip(see).filter(|x| x.1);
    seen.map(|x| *x.0).collect()
}
