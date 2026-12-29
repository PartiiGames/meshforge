//! 2D outline geometry for text: union of overlapping contours (nonzero
//! fill) on an integer grid, hole nesting, ear-clipping triangulation with
//! holes, and inset (bevel) rings.
//!
//! Everything that decides topology runs on integer coordinates with exact
//! predicates (`i128` cross products), so results are the same on every
//! platform. Written for meshforge from the textbook methods (winding-number
//! fill, ear clipping with hole bridges after Eberly); no outside code.

/// A point on the integer grid. Outlines stay within `GRID_LIMIT` (insets
/// within about 7 x that), so differences and cross products fit `i128`.
pub(crate) type IP = [i64; 2];

/// Largest absolute outline coordinate on the grid (2^40). Bevel insets
/// move points by at most the miter limit (3) times an inset no wider than
/// the glyph (2^41), so inset points stay within about 7 x 2^40 < 2^43:
/// differences below 2^44 and cross products below 2^89 fit `i128`.
#[cfg(feature = "ttf")]
pub(crate) const GRID_LIMIT: i64 = 1 << 40;

/// A work allowance for the outline algorithms (union, nesting,
/// triangulation, inset checks), counted in inner-loop steps so the result
/// is the same on every platform. Once spent, the algorithms stop early
/// and the caller reports the glyph as too complex: hostile or huge
/// outlines cost bounded time.
pub(crate) struct Work {
    left: u64,
    over: bool,
}

impl Work {
    pub(crate) fn new(steps: u64) -> Work {
        Work {
            left: steps,
            over: false,
        }
    }
    /// Spends `n` steps; false once the allowance is used up.
    #[inline]
    pub(crate) fn spend(&mut self, n: u64) -> bool {
        if self.over || self.left < n {
            self.left = 0;
            self.over = true;
            return false;
        }
        self.left -= n;
        true
    }
    /// Ends the allowance: the outlines need too much memory.
    fn stop(&mut self) {
        (self.left, self.over) = (0, true);
    }
    /// Has the allowance run out?
    pub(crate) fn over(&self) -> bool {
        self.over
    }
}

#[inline]
fn orient(a: IP, b: IP, c: IP) -> i128 {
    (b[0] - a[0]) as i128 * (c[1] - a[1]) as i128 - (b[1] - a[1]) as i128 * (c[0] - a[0]) as i128
}

#[inline]
fn sgn(x: i128) -> i32 {
    (x > 0) as i32 - (x < 0) as i32
}

/// Twice the signed area (positive = counter-clockwise).
pub(crate) fn area2(l: &[IP]) -> i128 {
    let mut a = 0i128;
    for k in 0..l.len() {
        let (p, q) = (l[k], l[(k + 1) % l.len()]);
        a += p[0] as i128 * q[1] as i128 - q[0] as i128 * p[1] as i128;
    }
    a
}

/// A filled region: one counter-clockwise outer loop and its clockwise holes
/// (filled side on the left of every loop).
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Shape {
    pub outer: Vec<IP>,
    pub holes: Vec<Vec<IP>>,
}

impl Shape {
    pub(crate) fn loops(&self) -> impl Iterator<Item = &Vec<IP>> {
        std::iter::once(&self.outer).chain(self.holes.iter())
    }
    /// Vertices over all loops.
    pub(crate) fn vertices(&self) -> usize {
        self.loops().map(|l| l.len()).sum()
    }
}

fn on_segment_interior(a: IP, b: IP, p: IP) -> bool {
    if p == a || p == b || orient(a, b, p) != 0 {
        return false;
    }
    let d = (p[0] - a[0]) as i128 * (b[0] - a[0]) as i128
        + (p[1] - a[1]) as i128 * (b[1] - a[1]) as i128;
    let l = (b[0] - a[0]) as i128 * (b[0] - a[0]) as i128
        + (b[1] - a[1]) as i128 * (b[1] - a[1]) as i128;
    d > 0 && d < l
}

fn bbox_overlap(a: IP, b: IP, c: IP, d: IP) -> bool {
    a[0].min(b[0]) <= c[0].max(d[0])
        && c[0].min(d[0]) <= a[0].max(b[0])
        && a[1].min(b[1]) <= c[1].max(d[1])
        && c[1].min(d[1]) <= a[1].max(b[1])
}

/// Most cut points [`split_all`] may store: a crossing costs one step like
/// any pair of segments, but 32 bytes and two more segments, so the steps
/// alone do not bound memory (10,000 points in a zigzag cross 50 million
/// times).
const MAX_CUTS: usize = 1 << 20;

/// Splits segments where they cross or touch, repeating while rounding the
/// crossing points makes new crossings (a few rounds at most).
///
/// Also returns whether anything was cut and, when nothing was, the number
/// of shared endpoints over all segment pairs (counted with multiplicity:
/// equal to the segment count exactly when no point is used twice).
fn split_all(mut segs: Vec<(IP, IP)>, work: &mut Work) -> (Vec<(IP, IP)>, bool, usize) {
    let mut cut = false;
    let mut shared = 0usize;
    let mut made = 0usize;
    for _round in 0..8 {
        let n = segs.len();
        let before = made;
        // Cut points per segment, made on the first cut (most outlines
        // have none).
        let mut cuts: Vec<Vec<IP>> = Vec::new();
        let add_cut = |cuts: &mut Vec<Vec<IP>>, k: usize, p: IP| {
            if cuts.is_empty() {
                cuts.resize(n, Vec::new());
            }
            cuts[k].push(p);
        };
        // Sweep in x so only segments with overlapping x ranges are tested.
        // Sorted copies (by min x, then index) keep the inner loop on
        // contiguous memory.
        let mut sorted: Vec<(i64, IP, IP, usize)> = segs
            .iter()
            .enumerate()
            .map(|(i, &(a, b))| (a[0].min(b[0]), a, b, i))
            .collect();
        sorted.sort_unstable_by_key(|x| (x.0, x.3));
        // y ranges in sweep order: with the x ranges overlapping (by the
        // sweep), the boxes overlap exactly when these do.
        let ys: Vec<(i64, i64)> = sorted
            .iter()
            .map(|&(_, a, b, _)| (a[1].min(b[1]), a[1].max(b[1])))
            .collect();
        shared = 0;
        for oi in 0..n {
            let (_, a, b, i) = sorted[oi];
            let xmax = a[0].max(b[0]);
            let (ylo, yhi) = ys[oi];
            // Every pair the sweep tests costs a step; a row that would
            // run out stops the split (as pair by pair would: the cuts so
            // far are discarded either way).
            let rest = &sorted[oi + 1..];
            let row = rest.partition_point(|x| x.0 <= xmax);
            if !work.spend(1 + row as u64) {
                return (segs, cut, 0);
            }
            for (&(_, c, d, j), &(clo, chi)) in rest[..row].iter().zip(&ys[oi + 1..]) {
                if clo > yhi || chi < ylo {
                    continue;
                }
                debug_assert!(bbox_overlap(a, b, c, d));
                if made >= MAX_CUTS {
                    work.stop();
                    return (segs, cut, 0);
                }
                shared +=
                    (a == c) as usize + (a == d) as usize + (b == c) as usize + (b == d) as usize;
                let (o1, o2) = (sgn(orient(a, b, c)), sgn(orient(a, b, d)));
                let (o3, o4) = (sgn(orient(c, d, a)), sgn(orient(c, d, b)));
                if o1 * o2 > 0 || o3 * o4 > 0 {
                    // One segment lies strictly on one side of the other's
                    // line: no crossing and no touching.
                    continue;
                }
                if o1 * o2 < 0 && o3 * o4 < 0 {
                    // Proper crossing: round the exact point to the grid.
                    let r = [(b[0] - a[0]) as f64, (b[1] - a[1]) as f64];
                    let s = [(d[0] - c[0]) as f64, (d[1] - c[1]) as f64];
                    let den = r[0] * s[1] - r[1] * s[0];
                    let t = ((c[0] - a[0]) as f64 * s[1] - (c[1] - a[1]) as f64 * s[0]) / den;
                    let p = [
                        (a[0] as f64 + t * r[0]).round() as i64,
                        (a[1] as f64 + t * r[1]).round() as i64,
                    ];
                    if p != a && p != b {
                        add_cut(&mut cuts, i, p);
                        made += 1;
                    }
                    if p != c && p != d {
                        add_cut(&mut cuts, j, p);
                        made += 1;
                    }
                    continue;
                }
                // A point off the other's line (orientation known) is
                // not on it.
                for (o, p, (s0, s1), k) in [
                    (o1, c, (a, b), i),
                    (o2, d, (a, b), i),
                    (o3, a, (c, d), j),
                    (o4, b, (c, d), j),
                ] {
                    if o == 0 && on_segment_interior(s0, s1, p) {
                        add_cut(&mut cuts, k, p);
                        made += 1;
                    }
                }
            }
        }
        if made == before {
            break;
        }
        cut = true;
        let mut out = Vec::with_capacity(n * 2);
        for (i, (a, b)) in segs.iter().copied().enumerate() {
            let mut c = std::mem::take(&mut cuts[i]);
            let dir = [(b[0] - a[0]) as i128, (b[1] - a[1]) as i128];
            c.sort_by_key(|p| (p[0] - a[0]) as i128 * dir[0] + (p[1] - a[1]) as i128 * dir[1]);
            c.dedup();
            let mut prev = a;
            for p in c.into_iter().chain(std::iter::once(b)) {
                if p != prev {
                    out.push((prev, p));
                    prev = p;
                }
            }
        }
        segs = out;
    }
    (segs, cut, shared)
}

/// Winding number just beside the midpoint of piece `k`, found with a ray
/// that ignores the piece itself: returns `(left, right)`.
fn side_windings(pieces: &[(IP, IP, i32)], k: usize, strips: &[Strips; 2]) -> (i32, i32) {
    let (p, q, c) = pieces[k];
    let m = [p[0] + q[0], p[1] + q[1]]; // doubled coordinates
    let horizontal = p[1] == q[1];
    let mut w = 0i32;
    // Only pieces spanning the ray's line can count: those of its strip.
    let cands = if horizontal {
        strips[0].at(m[0])
    } else {
        strips[1].at(m[1])
    };
    for &j in cands {
        let j = j as usize;
        let (a, b, cw) = pieces[j];
        if j == k {
            continue;
        }
        let (a, b) = ([2 * a[0], 2 * a[1]], [2 * b[0], 2 * b[1]]);
        if !horizontal {
            // Ray to +x.
            let (lo, hi) = (a[1].min(b[1]), a[1].max(b[1]));
            if !(lo <= m[1] && m[1] < hi) {
                continue;
            }
            let o = orient(a, b, m);
            if a[1] < b[1] && o > 0 {
                w += cw;
            } else if a[1] > b[1] && o < 0 {
                w -= cw;
            }
        } else {
            // Ray to +y.
            let (lo, hi) = (a[0].min(b[0]), a[0].max(b[0]));
            if !(lo <= m[0] && m[0] < hi) {
                continue;
            }
            let o = orient(a, b, m);
            if a[0] > b[0] && o > 0 {
                w += cw;
            } else if a[0] < b[0] && o < 0 {
                w -= cw;
            }
        }
    }
    let ray_is_left = if horizontal { p[0] < q[0] } else { p[1] > q[1] };
    if ray_is_left {
        (w, w - c)
    } else {
        (w + c, w)
    }
}

/// Pieces bucketed by their extent along one axis (doubled coordinates):
/// every piece with `lo <= t < hi` is in the strip of `t`. Pieces with no
/// extent along the axis never span a ray's line and are left out.
pub(crate) struct Strips {
    min: i64,
    width: i64,
    off: Vec<u32>,
    idx: Vec<u32>,
}

impl Strips {
    /// About `pieces / 4` strips; a piece goes into every strip it spans.
    /// When that would store more than 8 entries per piece (many pieces
    /// spanning many strips, e.g. a hostile outline), it falls back to one
    /// strip holding every piece, so memory stays O(pieces).
    fn new(pieces: &[(IP, IP, i32)], axis: usize) -> Strips {
        let s = Strips::with_count(pieces, axis, (pieces.len() / 4).clamp(1, 4096));
        match s {
            Some(s) => s,
            None => Strips::with_count(pieces, axis, 1).expect("one strip never exceeds the cap"),
        }
    }

    /// Entries a strip index may hold for `n` pieces.
    fn cap(n: usize) -> u64 {
        8 * n as u64 + 64
    }

    /// The index with `n` strips, or `None` if it would exceed [`Strips::cap`].
    fn with_count(pieces: &[(IP, IP, i32)], axis: usize, n: usize) -> Option<Strips> {
        let span = |&(a, b, _): &(IP, IP, i32)| {
            let (x, y) = (2 * a[axis], 2 * b[axis]);
            (x.min(y), x.max(y))
        };
        let (mut min, mut max) = (i64::MAX, i64::MIN);
        for p in pieces {
            let (lo, hi) = span(p);
            if lo < hi {
                min = min.min(lo);
                max = max.max(hi);
            }
        }
        if min >= max {
            return Some(Strips::empty());
        }
        let width = ((max - min) / n.max(1) as i64).max(1) + 1;
        let ns = ((max - min) / width + 1) as usize;
        let range = |p: &(IP, IP, i32)| {
            let (lo, hi) = span(p);
            ((lo - min) / width) as usize..=((hi - min) / width) as usize
        };
        // Count the entries first (arithmetic, no allocation).
        let total: u64 = pieces
            .iter()
            .filter(|p| {
                let (lo, hi) = span(p);
                lo < hi
            })
            .map(|p| {
                let r = range(p);
                (r.end() - r.start() + 1) as u64
            })
            .sum();
        if total > Strips::cap(pieces.len()) {
            return None;
        }
        let mut off = vec![0u32; ns + 1];
        for p in pieces {
            let (lo, hi) = span(p);
            if lo < hi {
                for s in range(p) {
                    off[s + 1] += 1;
                }
            }
        }
        for s in 0..ns {
            off[s + 1] += off[s];
        }
        let mut fill = off.clone();
        let mut idx = vec![0u32; off[ns] as usize];
        for (j, p) in pieces.iter().enumerate() {
            let (lo, hi) = span(p);
            if lo < hi {
                for s in range(p) {
                    idx[fill[s] as usize] = j as u32;
                    fill[s] += 1;
                }
            }
        }
        Some(Strips {
            min,
            width,
            off,
            idx,
        })
    }

    /// No pieces.
    fn empty() -> Strips {
        Strips {
            min: 0,
            width: 1,
            off: vec![0],
            idx: Vec::new(),
        }
    }

    /// Candidate pieces for coordinate `t` (doubled).
    fn at(&self, t: i64) -> &[u32] {
        if t < self.min {
            return &[];
        }
        let s = ((t - self.min) / self.width) as usize;
        if s + 1 >= self.off.len() {
            return &[];
        }
        &self.idx[self.off[s] as usize..self.off[s + 1] as usize]
    }
}

/// Union of closed polygons under the nonzero fill rule: simple loops with
/// the filled side on the left, nested into [`Shape`]s.
/// Stops early (returning no shapes) once `work` is spent.
pub(crate) fn union_nonzero(polys: &[Vec<IP>], work: &mut Work) -> Vec<Shape> {
    union_impl(polys, work, true, |w| w != 0)
}

/// Union of the areas whose winding number is positive: clockwise loops
/// take away from the counter-clockwise ones they lie in.
pub(crate) fn union_positive(polys: &[Vec<IP>], work: &mut Work) -> Vec<Shape> {
    union_impl(polys, work, true, |w| w > 0)
}

/// [`union_nonzero`] with the fill rule `fill`; `fast` allows the [`disjoint_loops`] shortcut (tests
/// compare it with the general path).
fn union_impl(polys: &[Vec<IP>], work: &mut Work, fast: bool, fill: fn(i32) -> bool) -> Vec<Shape> {
    let mut segs = Vec::new();
    for p in polys {
        for k in 0..p.len() {
            let (a, b) = (p[k], p[(k + 1) % p.len()]);
            if a != b {
                segs.push((a, b));
            }
        }
    }
    let (segs, cut, shared) = split_all(segs, work);
    if work.over() {
        return Vec::new();
    }
    if fast && !cut && shared == segs.len() {
        if let Some(loops) = disjoint_loops(polys, segs.len(), work, fill) {
            if work.over() {
                return Vec::new();
            }
            return nest(loops, work);
        }
    }
    // Merge coincident pieces: net winding weight along min -> max, in
    // (min, max) order.
    let mut dir: Vec<(IP, IP, i32)> = segs
        .into_iter()
        .map(|(a, b)| if a < b { (a, b, 1) } else { (b, a, -1) })
        .collect();
    dir.sort_unstable_by_key(|x| (x.0, x.1));
    let mut pieces: Vec<(IP, IP, i32)> = Vec::with_capacity(dir.len());
    let mut k = 0;
    while k < dir.len() {
        let (a, b, mut c) = dir[k];
        k += 1;
        while k < dir.len() && dir[k].0 == a && dir[k].1 == b {
            c += dir[k].2;
            k += 1;
        }
        if c != 0 {
            pieces.push((a, b, c));
        }
    }
    let mut edges: Vec<(IP, IP)> = Vec::new();
    // Only horizontal pieces cast rays along +y (the x strips).
    let strips = [
        if pieces.iter().any(|&(a, b, _)| a[1] == b[1]) {
            Strips::new(&pieces, 0)
        } else {
            Strips::empty()
        },
        Strips::new(&pieces, 1),
    ];
    for k in 0..pieces.len() {
        if !work.spend(pieces.len() as u64) {
            return Vec::new();
        }
        let (l, r) = side_windings(&pieces, k, &strips);
        let (p, q, _) = pieces[k];
        match (fill(l), fill(r)) {
            (true, false) => edges.push((p, q)),
            (false, true) => edges.push((q, p)),
            _ => {}
        }
    }
    let loops = chain(&edges);
    nest(loops, work)
}

/// Winding number of closed polygon `l` around `v` (not on its boundary),
/// exact.
fn winding(l: &[IP], v: IP) -> i32 {
    let mut w = 0;
    for k in 0..l.len() {
        let (a, b) = (l[k], l[(k + 1) % l.len()]);
        if a[1] <= v[1] {
            if b[1] > v[1] && orient(a, b, v) > 0 {
                w += 1;
            }
        } else if b[1] <= v[1] && orient(a, b, v) < 0 {
            w -= 1;
        }
    }
    w
}

/// The boundary loops of [`union_nonzero`], the same loops in the same
/// order, when its input is simple polygons that do not touch: no piece
/// was cut (`split_all` found nothing) and no point is used twice (so no
/// two segments share a point unless they follow each other in one
/// polygon; the caller checks this with `split_all`'s shared-endpoint
/// count, which needs every point to start a segment, checked here).
/// Then each polygon's sides have constant windings (the other
/// polygons' winding at any of its points, plus its own inside), so it is
/// kept whole or dropped, with no per-piece ray casts or chaining.
/// `None` when the input is not like that (the general path applies).
/// Charges `work` as the general path would.
fn disjoint_loops(
    polys: &[Vec<IP>],
    pieces: usize,
    work: &mut Work,
    fill: fn(i32) -> bool,
) -> Option<Vec<Vec<IP>>> {
    if polys.iter().any(|p| p.len() < 3) {
        return None;
    }
    if polys.iter().map(Vec::len).sum::<usize>() != pieces {
        return None; // a repeated point dropped a segment
    }
    let sides: Vec<i32> = polys.iter().map(|p| sgn(area2(p))).collect();
    if sides.contains(&0) {
        return None;
    }
    // The general path's per-piece allowance, all at once.
    if !work.spend((pieces as u64).saturating_mul(pieces as u64)) {
        return Some(Vec::new());
    }
    // (first piece key, loop) of every kept polygon.
    let mut kept: Vec<((IP, IP), Vec<IP>)> = Vec::new();
    for (ci, c) in polys.iter().enumerate() {
        let w: i32 = polys
            .iter()
            .enumerate()
            .filter(|&(di, _)| di != ci)
            .map(|(_, d)| winding(d, c[0]))
            .sum();
        // Left and right of every segment along the polygon's order.
        let (l, r) = if sides[ci] > 0 {
            (w + 1, w)
        } else {
            (w, w - 1)
        };
        let forward = match (fill(l), fill(r)) {
            (true, false) => true,
            (false, true) => false,
            _ => continue,
        };
        let n = c.len();
        let key = |k: usize| {
            let (a, b) = (c[k], c[(k + 1) % n]);
            (a.min(b), a.max(b))
        };
        let k0 = (0..n).min_by_key(|&k| key(k)).expect("3 or more points");
        let lp: Vec<IP> = if forward {
            (0..n).map(|i| c[(k0 + i) % n]).collect()
        } else {
            (0..n).map(|i| c[(k0 + 1 + n - i) % n]).collect()
        };
        kept.push((key(k0), lp));
    }
    kept.sort_unstable_by_key(|k| k.0);
    Some(
        kept.into_iter()
            .map(|(_, lp)| simplify(lp))
            .filter(|lp| lp.len() >= 3 && area2(lp) != 0)
            .collect(),
    )
}

/// Chains directed boundary edges into loops. Where several leave one
/// vertex (loops touching at a point), takes the first one clockwise from
/// the way back, which keeps the loops apart.
fn chain(edges: &[(IP, IP)]) -> Vec<Vec<IP>> {
    // Edges by start point (then index): those leaving `v` are one run.
    let mut out_of: Vec<(IP, u32)> = edges
        .iter()
        .enumerate()
        .map(|(i, e)| (e.0, i as u32))
        .collect();
    out_of.sort_unstable();
    let leaving = |v: IP| -> &[(IP, u32)] {
        let lo = out_of.partition_point(|x| x.0 < v);
        let hi = lo + out_of[lo..].partition_point(|x| x.0 == v);
        &out_of[lo..hi]
    };
    let mut used = vec![false; edges.len()];
    let mut loops = Vec::new();
    for start in 0..edges.len() {
        if used[start] {
            continue;
        }
        let mut lp = Vec::new();
        let mut e = start;
        used[start] = true;
        loop {
            let (u, v) = edges[e];
            lp.push(u);
            if lp.len() > edges.len() {
                break;
            }
            let back = [u[0] - v[0], u[1] - v[1]];
            let dir = |x: usize| {
                let w = edges[x].1;
                [w[0] - v[0], w[1] - v[1]]
            };
            // The first candidate (unused, or the start) clockwise from
            // the way back; ties keep the lowest index.
            let mut best: Option<usize> = None;
            for &(_, x) in leaving(v) {
                let x = x as usize;
                if used[x] && x != start {
                    continue;
                }
                best = Some(match best {
                    Some(b) if cw_order(back, dir(x), dir(b)) != std::cmp::Ordering::Less => b,
                    _ => x,
                });
            }
            let Some(next) = best else {
                break;
            };
            e = next;
            if e == start {
                break;
            }
            used[e] = true;
        }
        let lp = simplify(lp);
        if lp.len() >= 3 && area2(&lp) != 0 {
            loops.push(lp);
        }
    }
    loops
}

/// Compares directions `d1` and `d2` by their clockwise angle from `back`
/// (in `(0, 2 pi]`), exactly: no floating point, so the same on every
/// platform.
fn cw_order(back: IP, d1: IP, d2: IP) -> std::cmp::Ordering {
    let cross = |a: IP, b: IP| a[0] as i128 * b[1] as i128 - a[1] as i128 * b[0] as i128;
    let dot = |a: IP, b: IP| a[0] as i128 * b[0] as i128 + a[1] as i128 * b[1] as i128;
    // Group by angle range: (0, pi), pi, (pi, 2 pi), 2 pi.
    let group = |d: IP| {
        let c = cross(back, d);
        if c < 0 {
            0
        } else if c == 0 && dot(back, d) < 0 {
            1
        } else if c > 0 {
            2
        } else {
            3
        }
    };
    let (g1, g2) = (group(d1), group(d2));
    if g1 != g2 {
        return g1.cmp(&g2);
    }
    // Same open half-plane: d1 comes first if d2 is clockwise of it.
    cross(d1, d2).cmp(&0)
}

/// Drops collinear and doubled-back vertices.
fn simplify(mut l: Vec<IP>) -> Vec<IP> {
    loop {
        let n = l.len();
        if n < 3 {
            return l;
        }
        let mut keep = Vec::with_capacity(n);
        let mut changed = false;
        for k in 0..n {
            let (p, c, q) = (l[(k + n - 1) % n], l[k], l[(k + 1) % n]);
            if p == c || orient(p, c, q) == 0 {
                changed = true;
                continue;
            }
            keep.push(c);
        }
        if !changed {
            return l;
        }
        l = keep;
    }
}

/// Point strictly inside polygon `l` (even-odd ray test, exact)?
pub(crate) fn inside(l: &[IP], p: IP) -> bool {
    let mut c = false;
    for k in 0..l.len() {
        let (a, b) = (l[k], l[(k + 1) % l.len()]);
        if (a[1] > p[1]) != (b[1] > p[1]) {
            let o = orient(a, b, p);
            if (o > 0) == (b[1] > a[1]) {
                c = !c;
            }
        }
    }
    c
}

/// Point inside polygon `l` or on its outline?
pub(crate) fn inside_or_on(l: &[IP], p: IP) -> bool {
    inside(l, p)
        || (0..l.len()).any(|k| {
            let a = l[k];
            p == a || on_segment_interior(a, l[(k + 1) % l.len()], p)
        })
}

/// Outer loops (counter-clockwise) collect the holes (clockwise) they
/// contain; each hole goes to the smallest outer around it.
fn nest(loops: Vec<Vec<IP>>, work: &mut Work) -> Vec<Shape> {
    let (outers, holes): (Vec<_>, Vec<_>) = loops.into_iter().partition(|l| area2(l) > 0);
    let mut shapes: Vec<Shape> = outers
        .into_iter()
        .map(|o| Shape {
            outer: o,
            holes: Vec::new(),
        })
        .collect();
    for h in holes {
        let cost: usize = shapes.iter().map(|s| s.outer.len()).sum();
        if !work.spend((cost as u64).saturating_mul(h.len() as u64).max(1)) {
            return Vec::new();
        }
        let best = shapes
            .iter()
            .enumerate()
            .filter(|(_, s)| {
                h.iter()
                    .any(|&p| !s.outer.contains(&p) && inside(&s.outer, p))
                    || h.iter().all(|p| s.outer.contains(p))
            })
            .min_by_key(|(_, s)| area2(&s.outer))
            .map(|(i, _)| i);
        if let Some(i) = best {
            shapes[i].holes.push(h);
        }
    }
    shapes
}

// ---------------------------------------------------------------------------
// Triangulation
// ---------------------------------------------------------------------------

struct Node {
    p: IP,
    id: u32,
    prev: usize,
    next: usize,
}

/// Node indices (with their points) bucketed in a uniform grid; removed
/// nodes leave their cell, so lookups only see the live ones.
struct PointGrid {
    min: IP,
    /// Cell size as a power of two (shift), so cells need no division.
    shift: [u32; 2],
    dim: [usize; 2],
    off: Vec<u32>,
    /// Live entries per cell (from `off[c]`).
    len: Vec<u32>,
    idx: Vec<(u32, IP)>,
    /// Each node's slot in `idx` (`u32::MAX` if not in the grid).
    slot: Vec<u32>,
}

impl PointGrid {
    fn new(nodes: &[Node], ring: &[usize]) -> PointGrid {
        let (mut lo, mut hi) = ([i64::MAX; 2], [i64::MIN; 2]);
        for &i in ring {
            let p = nodes[i].p;
            for k in 0..2 {
                lo[k] = lo[k].min(p[k]);
                hi[k] = hi[k].max(p[k]);
            }
        }
        let g = ((ring.len() as f64).sqrt() as usize).clamp(1, 256);
        let shift = [0, 1].map(|k| {
            let cell = (hi[k].saturating_sub(lo[k]) / g as i64).max(0) as u64 + 1;
            cell.next_power_of_two().trailing_zeros()
        });
        let dim = [0, 1].map(|k| (hi[k].saturating_sub(lo[k]) >> shift[k]) as usize + 1);
        let at = |p: IP| {
            ((p[1] - lo[1]) >> shift[1]) as usize * dim[0] + ((p[0] - lo[0]) >> shift[0]) as usize
        };
        let mut len = vec![0u32; dim[0] * dim[1]];
        for &i in ring {
            len[at(nodes[i].p)] += 1;
        }
        let mut off = vec![0u32; dim[0] * dim[1] + 1];
        for c in 0..dim[0] * dim[1] {
            off[c + 1] = off[c] + len[c];
        }
        let mut fill = off.clone();
        let mut idx = vec![(0u32, [0i64; 2]); ring.len()];
        let mut slot = vec![u32::MAX; nodes.len()];
        for &i in ring {
            let c = at(nodes[i].p);
            idx[fill[c] as usize] = (i as u32, nodes[i].p);
            slot[i] = fill[c];
            fill[c] += 1;
        }
        PointGrid {
            min: lo,
            shift,
            dim,
            off,
            len,
            idx,
            slot,
        }
    }

    /// Takes node `i` (in the grid, at point `p`) out of its cell.
    fn remove(&mut self, i: usize, p: IP) {
        let c = ((p[1] - self.min[1]) >> self.shift[1]) as usize * self.dim[0]
            + ((p[0] - self.min[0]) >> self.shift[0]) as usize;
        let s = self.slot[i] as usize;
        let last = (self.off[c] + self.len[c] - 1) as usize;
        let moved = self.idx[last];
        self.idx[s] = moved;
        self.slot[moved.0 as usize] = s as u32;
        self.slot[i] = u32::MAX;
        self.len[c] -= 1;
    }

    /// The cells overlapping the box, as inclusive `(x, y)` ranges (`None`
    /// if the box misses the grid).
    #[inline]
    fn cells(&self, b0: IP, b1: IP) -> Option<((usize, usize), (usize, usize))> {
        let range = |k: usize| {
            let a = (b0[k].max(self.min[k]) - self.min[k]) >> self.shift[k];
            let b = (b1[k] - self.min[k]) >> self.shift[k];
            (a as usize, (b as usize).min(self.dim[k] - 1))
        };
        if b1[0] < self.min[0] || b1[1] < self.min[1] {
            return None;
        }
        Some((range(0), range(1)))
    }

    /// True if `hit` holds for any live node in the cells `cells`.
    fn any_in_cells(
        &self,
        ((x0, x1), (y0, y1)): ((usize, usize), (usize, usize)),
        mut hit: impl FnMut(usize, IP) -> bool,
    ) -> bool {
        for y in y0..=y1 {
            for x in x0..=x1 {
                let c = y * self.dim[0] + x;
                let o = self.off[c] as usize;
                for &(i, p) in &self.idx[o..o + self.len[c] as usize] {
                    if hit(i as usize, p) {
                        return true;
                    }
                }
            }
        }
        false
    }
}

fn link(nodes: &mut Vec<Node>, l: &[(IP, u32)]) -> usize {
    let base = nodes.len();
    let n = l.len();
    for (k, &(p, id)) in l.iter().enumerate() {
        nodes.push(Node {
            p,
            id,
            prev: base + (k + n - 1) % n,
            next: base + (k + 1) % n,
        });
    }
    base
}

/// Triangle (inclusive of edges) contains p?
fn in_tri(a: IP, b: IP, c: IP, p: IP) -> bool {
    orient(a, b, p) >= 0 && orient(b, c, p) >= 0 && orient(c, a, p) >= 0
}

/// Is `m` inside the angle at node `i` (between its edges, filled side)?
fn locally_inside(nodes: &[Node], i: usize, m: IP) -> bool {
    let (a, p, b) = (nodes[nodes[i].prev].p, nodes[i].p, nodes[nodes[i].next].p);
    if orient(a, p, b) >= 0 {
        orient(p, b, m) >= 0 && orient(a, p, m) >= 0
    } else {
        orient(p, b, m) >= 0 || orient(a, p, m) >= 0
    }
}

/// Connects the hole starting at node `h` to the outer list containing
/// `start` with a bridge (two coincident copies of both ends).
/// False if no bridge was found (the hole is left out; the caller counts
/// it like a forced triangle, so the open-mesh warning fires).
fn bridge(nodes: &mut Vec<Node>, start: usize, h: usize) -> bool {
    // Hole vertex with the largest x (then smallest y).
    let mut m = h;
    let mut i = nodes[h].next;
    while i != h {
        let (a, b) = (nodes[i].p, nodes[m].p);
        if a[0] > b[0] || (a[0] == b[0] && a[1] < b[1]) {
            m = i;
        }
        i = nodes[i].next;
    }
    let mp = nodes[m].p;
    // Nearest edge hit by the ray from mp towards +x.
    let mut best: Option<(f64, usize)> = None;
    let mut i = start;
    loop {
        let j = nodes[i].next;
        let (a, b) = (nodes[i].p, nodes[j].p);
        if (a[1] <= mp[1] && mp[1] <= b[1]) || (b[1] <= mp[1] && mp[1] <= a[1]) {
            let x = if a[1] == b[1] {
                a[0].max(b[0]) as f64
            } else {
                a[0] as f64 + (mp[1] - a[1]) as f64 * (b[0] - a[0]) as f64 / (b[1] - a[1]) as f64
            };
            if x >= mp[0] as f64 && best.is_none_or(|(bx, _)| x < bx) {
                let cand = if a[0] > b[0] || (a[0] == b[0] && a[1] == mp[1]) {
                    i
                } else {
                    j
                };
                best = Some((x, cand));
            }
        }
        i = j;
        if i == start {
            break;
        }
    }
    let Some((hx, mut p)) = best else {
        return false;
    };
    // A reflex vertex inside triangle (m, hit, p) blocks the view: take the
    // one closest in angle to the ray.
    let hit = [hx.round() as i64, mp[1]];
    let pp = nodes[p].p;
    let (ta, tb, tc) = if mp[1] < pp[1] {
        (mp, hit, pp)
    } else {
        (mp, pp, hit)
    };
    let mut best_t = f64::INFINITY;
    let mut i = start;
    if pp[1] != mp[1] {
        loop {
            let q = nodes[i].p;
            if i != p
                && q[0] >= mp[0]
                && q != mp
                && in_tri(ta, tb, tc, q)
                && orient(nodes[nodes[i].prev].p, q, nodes[nodes[i].next].p) <= 0
            {
                let t = ((q[1] - mp[1]) as f64).abs() / ((q[0] - mp[0]) as f64).max(1e-300);
                if (t < best_t || (t == best_t && q[0] < nodes[p].p[0]))
                    && locally_inside(nodes, i, mp)
                {
                    best_t = t;
                    p = i;
                }
            }
            i = nodes[i].next;
            if i == start {
                break;
            }
        }
    }
    // Among coincident copies of p (from earlier bridges) use the one whose
    // angle contains m.
    let pp = nodes[p].p;
    let mut i = start;
    loop {
        if nodes[i].p == pp && locally_inside(nodes, i, mp) {
            p = i;
            break;
        }
        i = nodes[i].next;
        if i == start {
            break;
        }
    }
    // Splice: p -> m -> (hole) -> m' -> p' -> p.next
    let (pn, mprev) = (nodes[p].next, nodes[m].prev);
    let p2 = nodes.len();
    nodes.push(Node {
        p: nodes[p].p,
        id: nodes[p].id,
        prev: 0,
        next: pn,
    });
    let m2 = nodes.len();
    nodes.push(Node {
        p: nodes[m].p,
        id: nodes[m].id,
        prev: mprev,
        next: p2,
    });
    nodes[p2].prev = m2;
    nodes[pn].prev = p2;
    nodes[mprev].next = m2;
    nodes[p].next = m;
    nodes[m].prev = p;
    true
}

/// Triangulates a polygon with holes (outer counter-clockwise, holes
/// clockwise, as `(point, vertex id)`), returning counter-clockwise
/// triangles of vertex ids and the number of ears taken without the
/// emptiness test (0 for well-formed input).
/// Stops early once `work` is spent (the caller then reports an error).
pub(crate) fn triangulate(
    outer: &[(IP, u32)],
    holes: &[Vec<(IP, u32)>],
    work: &mut Work,
) -> (Vec<[u32; 3]>, usize) {
    triangulate_impl(outer, holes, work, true)
}

/// [`triangulate`]; `use_grid: false` runs the ear test by walking the whole
/// ring (the reference the grid is tested against).
fn triangulate_impl(
    outer: &[(IP, u32)],
    holes: &[Vec<(IP, u32)>],
    work: &mut Work,
    use_grid: bool,
) -> (Vec<[u32; 3]>, usize) {
    let mut nodes: Vec<Node> = Vec::new();
    let start = link(&mut nodes, outer);
    let mut hs: Vec<(i64, usize)> = holes
        .iter()
        .map(|h| {
            let b = link(&mut nodes, h);
            (h.iter().map(|(p, _)| p[0]).max().unwrap_or(0), b)
        })
        .collect();
    hs.sort_by(|a, b| b.0.cmp(&a.0).then(a.1.cmp(&b.1)));
    let mut tris = Vec::new();
    let mut forced = 0;
    for &(_, h) in &hs {
        if !work.spend(nodes.len() as u64 * 2) {
            return (tris, forced);
        }
        if !bridge(&mut nodes, start, h) {
            forced += 1;
        }
    }
    let mut n = {
        let mut c = 1;
        let mut i = nodes[start].next;
        while i != start {
            c += 1;
            i = nodes[i].next;
        }
        c
    };
    // The ring's nodes (a failed bridge leaves a hole outside it), in a
    // uniform grid for the ear test.
    let mut alive = vec![false; nodes.len()];
    let mut ring = Vec::with_capacity(n);
    let mut i = start;
    loop {
        alive[i] = true;
        ring.push(i);
        i = nodes[i].next;
        if i == start {
            break;
        }
    }
    let mut grid = PointGrid::new(&nodes, &ring);
    // Why a node failed its last ear test, valid while its neighbours stay
    // the same (points never move): `(prev, next, blocker)`, the blocker
    // being `REFLEX` or a node inside the triangle. A blocker that is
    // still in the ring still blocks, so the test needs no repeat.
    const REFLEX: usize = usize::MAX;
    let mut failed: Vec<(usize, usize, usize)> = vec![(usize::MAX, usize::MAX, 0); nodes.len()];
    let mut cur = start;
    let mut stall = 0;
    while n > 3 {
        let (a, b) = (nodes[cur].prev, nodes[cur].next);
        if !work.spend(n as u64) {
            return (tris, forced);
        }
        let (fa, fb, blocker) = failed[cur];
        let ear = if fa == a && fb == b && (blocker == REFLEX || alive[blocker]) {
            false
        } else {
            let (pa, pc, pb) = (nodes[a].p, nodes[cur].p, nodes[b].p);
            if orient(pa, pc, pb) > 0 {
                // Any other remaining node strictly needed inside the
                // triangle? Only nodes in grid cells the triangle's box
                // touches can be.
                let (x0, x1) = (pa[0].min(pb[0]).min(pc[0]), pa[0].max(pb[0]).max(pc[0]));
                let (y0, y1) = (pa[1].min(pb[1]).min(pc[1]), pa[1].max(pb[1]).max(pc[1]));
                let mut hit = REFLEX;
                let mut test = |i: usize, q: IP| {
                    let inside = q[0] >= x0
                        && q[0] <= x1
                        && q[1] >= y0
                        && q[1] <= y1
                        && q != pa
                        && q != pb
                        && q != pc
                        && in_tri(pa, pc, pb, q);
                    if inside {
                        hit = i;
                    }
                    inside
                };
                // Scan the grid cells under the box, or walk the other
                // ring nodes when there are fewer of them than cells or
                // without `use_grid` (the same nodes either way: the live
                // ones).
                let blocked = match grid.cells([x0, y0], [x1, y1]) {
                    None => false,
                    Some(c)
                        if use_grid
                            && (c.0 .1.saturating_sub(c.0 .0) + 1)
                                * (c.1 .1.saturating_sub(c.1 .0) + 1)
                                <= n =>
                    {
                        grid.any_in_cells(c, |i, q| {
                            if i == a || i == cur || i == b {
                                return false;
                            }
                            test(i, q)
                        })
                    }
                    Some(_) => {
                        let mut i = nodes[b].next;
                        let mut found = false;
                        while i != a {
                            if test(i, nodes[i].p) {
                                found = true;
                                break;
                            }
                            i = nodes[i].next;
                        }
                        found
                    }
                };
                if blocked {
                    failed[cur] = (a, b, hit);
                }
                !blocked
            } else {
                failed[cur] = (a, b, REFLEX);
                false
            }
        };
        if ear || stall > n {
            if !ear {
                forced += 1;
            }
            tris.push([nodes[a].id, nodes[cur].id, nodes[b].id]);
            nodes[a].next = b;
            nodes[b].prev = a;
            alive[cur] = false;
            grid.remove(cur, nodes[cur].p);
            n -= 1;
            cur = b;
            stall = 0;
        } else {
            cur = b;
            stall += 1;
        }
    }
    let (a, b) = (nodes[cur].prev, nodes[cur].next);
    tris.push([nodes[a].id, nodes[cur].id, nodes[b].id]);
    (tris, forced)
}

// ---------------------------------------------------------------------------
// Bevel insets
// ---------------------------------------------------------------------------

/// `sin(x)` for `0 <= x <= pi/2` from its Taylor series: plain arithmetic,
/// so identical on every platform (std's `sin` may differ in the last bit).
pub(crate) fn sin_q(x: f64) -> f64 {
    let x2 = x * x;
    let mut term = x;
    let mut sum = x;
    for k in 1..12 {
        term *= -x2 / ((2 * k) as f64 * (2 * k + 1) as f64);
        sum += term;
    }
    sum
}

/// Per-vertex inset directions of a loop (filled side on the left): the
/// miter vector, length 1/cos(half the turn), clamped to `limit`.
pub(crate) fn miters(l: &[[f64; 2]], limit: f64) -> Vec<[f64; 2]> {
    let n = l.len();
    let unit = |a: [f64; 2], b: [f64; 2]| {
        let d = [b[0] - a[0], b[1] - a[1]];
        let len = (d[0] * d[0] + d[1] * d[1]).sqrt();
        [d[0] / len, d[1] / len]
    };
    (0..n)
        .map(|k| {
            let (p, c, q) = (l[(k + n - 1) % n], l[k], l[(k + 1) % n]);
            let (d1, d2) = (unit(p, c), unit(c, q));
            let (n1, n2) = ([-d1[1], d1[0]], [-d2[1], d2[0]]);
            let s = [n1[0] + n2[0], n1[1] + n2[1]];
            let den = 1.0 + n1[0] * n2[0] + n1[1] * n2[1];
            let mut m = if den > 1e-9 {
                [s[0] / den, s[1] / den]
            } else {
                [d1[0], d1[1]]
            };
            let len = (m[0] * m[0] + m[1] * m[1]).sqrt();
            if len > limit {
                m = [m[0] * limit / len, m[1] * limit / len];
            }
            m
        })
        .collect()
}

/// Do the loops (closed polylines) stay simple and apart, with the same
/// orientation and edge directions as `orig` (exact test on grid points)?
/// False as well once `work` is spent.
pub(crate) fn loops_valid(loops: &[Vec<IP>], orig: &[Vec<IP>], work: &mut Work) -> bool {
    let mut segs: Vec<(IP, IP, usize, usize)> = Vec::new();
    for (li, l) in loops.iter().enumerate() {
        if l.len() < 3 || sgn(area2(l)) != sgn(area2(&orig[li])) {
            return false;
        }
        let o = &orig[li];
        if o.len() != l.len() {
            return false;
        }
        for k in 0..l.len() {
            let (a, b) = (l[k], l[(k + 1) % l.len()]);
            if a == b {
                return false;
            }
            // Every edge keeps its direction: an inset past the opposite
            // side flips edges while the loop can keep its orientation
            // (a square inset past its middle turns 180 degrees).
            let (p, q) = (o[k], o[(k + 1) % o.len()]);
            let along = (b[0] - a[0]) as i128 * (q[0] - p[0]) as i128
                + (b[1] - a[1]) as i128 * (q[1] - p[1]) as i128;
            if along <= 0 {
                return false;
            }
            segs.push((a, b, li, k));
        }
    }
    let mut order: Vec<usize> = (0..segs.len()).collect();
    order.sort_by_key(|&i| segs[i].0[0].min(segs[i].1[0]));
    for oi in 0..order.len() {
        let (a, b, li, ki) = segs[order[oi]];
        let xmax = a[0].max(b[0]);
        for &j in &order[oi + 1..] {
            let (c, d, lj, kj) = segs[j];
            if c[0].min(d[0]) > xmax {
                break;
            }
            if !work.spend(1) {
                return false;
            }
            if !bbox_overlap(a, b, c, d) {
                continue;
            }
            let n = loops[li].len();
            let adjacent = li == lj && ((ki + 1) % n == kj || (kj + 1) % n == ki);
            let (o1, o2) = (sgn(orient(a, b, c)), sgn(orient(a, b, d)));
            let (o3, o4) = (sgn(orient(c, d, a)), sgn(orient(c, d, b)));
            if adjacent {
                // Neighbours share one point; they must not fold back.
                let (p, q, r) = if (ki + 1) % n == kj {
                    (a, b, d)
                } else {
                    (c, d, b)
                };
                if orient(p, q, r) == 0 {
                    let dot = (q[0] - p[0]) as i128 * (r[0] - q[0]) as i128
                        + (q[1] - p[1]) as i128 * (r[1] - q[1]) as i128;
                    if dot < 0 {
                        return false;
                    }
                }
                continue;
            }
            if o1 * o2 <= 0 && o3 * o4 <= 0 {
                // Crossing or touching (collinear overlap included).
                if o1 == 0 && o2 == 0 && !bbox_overlap(a, b, c, d) {
                    continue;
                }
                return false;
            }
        }
    }
    true
}

#[cfg(test)]
mod index_tests {
    use super::*;
    use proptest::prelude::*;

    fn pieces_of(polys: &[Vec<IP>]) -> Vec<(IP, IP, i32)> {
        let mut segs = Vec::new();
        for p in polys {
            for k in 0..p.len() {
                let (a, b) = (p[k], p[(k + 1) % p.len()]);
                if a != b {
                    segs.push((a, b));
                }
            }
        }
        let (segs, _, _) = split_all(segs, &mut Work::new(u64::MAX));
        let mut net: std::collections::BTreeMap<(IP, IP), i32> = Default::default();
        for (a, b) in segs {
            if a < b {
                *net.entry((a, b)).or_default() += 1;
            } else {
                *net.entry((b, a)).or_default() -= 1;
            }
        }
        net.into_iter()
            .filter(|&(_, c)| c != 0)
            .map(|((a, b), c)| (a, b, c))
            .collect()
    }

    /// Windings through the strip index equal a scan of every piece (one
    /// strip holding all pieces).
    fn windings_match(pieces: &[(IP, IP, i32)]) {
        let fast = [Strips::new(pieces, 0), Strips::new(pieces, 1)];
        let all = [0, 1].map(|ax| Strips::with_count(pieces, ax, 1).expect("one strip"));
        for s in &fast {
            assert!(s.idx.len() as u64 <= Strips::cap(pieces.len()));
        }
        for k in 0..pieces.len() {
            assert_eq!(
                side_windings(pieces, k, &fast),
                side_windings(pieces, k, &all)
            );
        }
    }

    fn poly() -> impl Strategy<Value = Vec<IP>> {
        prop::collection::vec([-50i64..50, -50i64..50], 3..14)
    }

    fn ring(poly: &[IP], first: u32) -> Vec<(IP, u32)> {
        poly.iter()
            .enumerate()
            .map(|(i, &p)| (p, first + i as u32))
            .collect()
    }

    fn circle(n: usize, r: f64, cx: i64, cy: i64, cw: bool) -> Vec<IP> {
        let mut v: Vec<IP> = (0..n)
            .map(|i| {
                let a = std::f64::consts::TAU * i as f64 / n as f64;
                [
                    cx + (r * a.cos()).round() as i64,
                    cy + (r * a.sin()).round() as i64,
                ]
            })
            .collect();
        v.dedup();
        if cw {
            v.reverse();
        }
        v
    }

    proptest! {
        #![proptest_config(ProptestConfig::with_cases(300))]

        #[test]
        fn strip_windings_equal_a_full_scan(polys in prop::collection::vec(poly(), 1..5)) {
            windings_match(&pieces_of(&polys));
        }

        #[test]
        fn grid_ear_test_equals_the_ring_walk(
            outer in poly(),
            holes in prop::collection::vec(poly(), 0..3),
        ) {
            // Arbitrary (even self-crossing) rings: both must take the same
            // ears, forced ones included.
            let o = ring(&outer, 0);
            let hs: Vec<Vec<(IP, u32)>> = holes
                .iter()
                .enumerate()
                .map(|(k, h)| ring(h, 100 * (k as u32 + 1)))
                .collect();
            let a = triangulate_impl(&o, &hs, &mut Work::new(u64::MAX), true);
            let b = triangulate_impl(&o, &hs, &mut Work::new(u64::MAX), false);
            prop_assert_eq!(a, b);
        }
    }

    #[test]
    fn grid_ear_test_on_glyph_like_rings() {
        // An O: a fine outer circle with a clockwise hole, and a comb.
        let outer = circle(400, 1000.0, 0, 0, false);
        let hole = circle(300, 600.0, 30, -20, true);
        let o = ring(&outer, 0);
        let h = vec![ring(&hole, 10_000)];
        assert_eq!(
            triangulate_impl(&o, &h, &mut Work::new(u64::MAX), true),
            triangulate_impl(&o, &h, &mut Work::new(u64::MAX), false)
        );
        let mut comb: Vec<IP> = vec![[0, 0], [2000, 0]];
        for k in (0..100).rev() {
            comb.extend([[20 * k + 15, 1000], [20 * k + 10, 50], [20 * k + 5, 1000]]);
        }
        let c = ring(&comb, 0);
        assert_eq!(
            triangulate_impl(&c, &[], &mut Work::new(u64::MAX), true),
            triangulate_impl(&c, &[], &mut Work::new(u64::MAX), false)
        );
    }

    #[test]
    fn pathological_outline_keeps_the_strip_index_small() {
        // 2000 tall pieces each spanning the whole height, plus 2000 short
        // ones that make many strips: the per-strip index would hold about
        // 2000 x 1000 entries; the cap falls back to one strip.
        let mut polys: Vec<Vec<IP>> = Vec::new();
        for k in 0..2000i64 {
            polys.push(vec![[3 * k, 0], [3 * k + 1, 0], [3 * k + 1, 100_000]]);
            polys.push(vec![
                [3 * k, 50 * k],
                [3 * k + 2, 50 * k + 1],
                [3 * k + 1, 50 * k + 2],
            ]);
        }
        let pieces: Vec<(IP, IP, i32)> = polys
            .iter()
            .flat_map(|p| (0..p.len()).map(move |i| (p[i], p[(i + 1) % p.len()], 1)))
            .collect();
        for axis in [0, 1] {
            let s = Strips::new(&pieces, axis);
            assert!(
                s.idx.len() as u64 <= Strips::cap(pieces.len()),
                "axis {axis}: {}",
                s.idx.len()
            );
        }
        assert!(Strips::with_count(&pieces, 1, pieces.len() / 4).is_none());
        windings_match(&pieces[..600]);
    }
}

#[cfg(test)]
mod fast_path_tests {
    use super::*;
    use proptest::prelude::*;

    /// `split_all` as it was before the sorted sweep (pair by pair work
    /// charges): the reference for its segments and work state.
    fn split_all_reference(mut segs: Vec<(IP, IP)>, work: &mut Work) -> Vec<(IP, IP)> {
        for _round in 0..8 {
            let n = segs.len();
            let mut cuts: Vec<Vec<IP>> = vec![Vec::new(); n];
            let mut any = false;
            // Sweep in x so only segments with overlapping x ranges are tested.
            let mut order: Vec<usize> = (0..n).collect();
            order.sort_by_key(|&i| (segs[i].0[0].min(segs[i].1[0]), i));
            for oi in 0..n {
                let i = order[oi];
                let (a, b) = segs[i];
                let xmax = a[0].max(b[0]);
                if !work.spend(1) {
                    return segs;
                }
                for &j in &order[oi + 1..] {
                    let (c, d) = segs[j];
                    if c[0].min(d[0]) > xmax {
                        break;
                    }
                    if !work.spend(1) {
                        return segs;
                    }
                    if !bbox_overlap(a, b, c, d) {
                        continue;
                    }
                    let (o1, o2) = (sgn(orient(a, b, c)), sgn(orient(a, b, d)));
                    let (o3, o4) = (sgn(orient(c, d, a)), sgn(orient(c, d, b)));
                    if o1 * o2 < 0 && o3 * o4 < 0 {
                        // Proper crossing: round the exact point to the grid.
                        let r = [(b[0] - a[0]) as f64, (b[1] - a[1]) as f64];
                        let s = [(d[0] - c[0]) as f64, (d[1] - c[1]) as f64];
                        let den = r[0] * s[1] - r[1] * s[0];
                        let t = ((c[0] - a[0]) as f64 * s[1] - (c[1] - a[1]) as f64 * s[0]) / den;
                        let p = [
                            (a[0] as f64 + t * r[0]).round() as i64,
                            (a[1] as f64 + t * r[1]).round() as i64,
                        ];
                        if p != a && p != b {
                            cuts[i].push(p);
                            any = true;
                        }
                        if p != c && p != d {
                            cuts[j].push(p);
                            any = true;
                        }
                        continue;
                    }
                    for (p, (s0, s1), k) in [
                        (c, (a, b), i),
                        (d, (a, b), i),
                        (a, (c, d), j),
                        (b, (c, d), j),
                    ] {
                        if on_segment_interior(s0, s1, p) {
                            cuts[k].push(p);
                            any = true;
                        }
                    }
                }
            }
            if !any {
                break;
            }
            let mut out = Vec::with_capacity(n * 2);
            for (i, (a, b)) in segs.iter().copied().enumerate() {
                let mut c = std::mem::take(&mut cuts[i]);
                let dir = [(b[0] - a[0]) as i128, (b[1] - a[1]) as i128];
                c.sort_by_key(|p| (p[0] - a[0]) as i128 * dir[0] + (p[1] - a[1]) as i128 * dir[1]);
                c.dedup();
                let mut prev = a;
                for p in c.into_iter().chain(std::iter::once(b)) {
                    if p != prev {
                        out.push((prev, p));
                        prev = p;
                    }
                }
            }
            segs = out;
        }
        segs
    }

    /// The ear clipping as first written: every ear test walks the whole
    /// ring. The fast one must give the same triangles.
    fn triangulate_reference(
        outer: &[(IP, u32)],
        holes: &[Vec<(IP, u32)>],
    ) -> (Vec<[u32; 3]>, usize) {
        let mut nodes: Vec<Node> = Vec::new();
        let start = link(&mut nodes, outer);
        let mut hs: Vec<(i64, usize)> = holes
            .iter()
            .map(|h| {
                let b = link(&mut nodes, h);
                (h.iter().map(|(p, _)| p[0]).max().unwrap_or(0), b)
            })
            .collect();
        hs.sort_by(|a, b| b.0.cmp(&a.0).then(a.1.cmp(&b.1)));
        let mut tris = Vec::new();
        let mut forced = 0;
        for &(_, h) in &hs {
            if !bridge(&mut nodes, start, h) {
                forced += 1;
            }
        }
        let mut n = 1;
        let mut i = nodes[start].next;
        while i != start {
            n += 1;
            i = nodes[i].next;
        }
        let (mut cur, mut stall) = (start, 0);
        while n > 3 {
            let (a, b) = (nodes[cur].prev, nodes[cur].next);
            let (pa, pc, pb) = (nodes[a].p, nodes[cur].p, nodes[b].p);
            let mut ear = orient(pa, pc, pb) > 0;
            if ear {
                let mut i = nodes[b].next;
                while i != a {
                    let q = nodes[i].p;
                    if q != pa && q != pb && q != pc && in_tri(pa, pc, pb, q) {
                        ear = false;
                        break;
                    }
                    i = nodes[i].next;
                }
            }
            if ear || stall > n {
                if !ear {
                    forced += 1;
                }
                tris.push([nodes[a].id, nodes[cur].id, nodes[b].id]);
                nodes[a].next = b;
                nodes[b].prev = a;
                n -= 1;
                cur = b;
                stall = 0;
            } else {
                cur = b;
                stall += 1;
            }
        }
        let (a, b) = (nodes[cur].prev, nodes[cur].next);
        tris.push([nodes[a].id, nodes[cur].id, nodes[b].id]);
        (tris, forced)
    }

    fn check(polys: &[Vec<IP>]) -> usize {
        let fast = union_impl(polys, &mut Work::new(u64::MAX), true, |w| w != 0);
        let general = union_impl(polys, &mut Work::new(u64::MAX), false, |w| w != 0);
        assert_eq!(
            union_impl(polys, &mut Work::new(u64::MAX), true, |w| w > 0),
            union_impl(polys, &mut Work::new(u64::MAX), false, |w| w > 0)
        );
        assert_eq!(fast, general, "union shortcut differs for {polys:?}");
        for sh in &fast {
            let mut id = 0u32;
            let mut tag = |l: &Vec<IP>| -> Vec<(IP, u32)> {
                l.iter()
                    .map(|&p| {
                        id += 1;
                        (p, id - 1)
                    })
                    .collect()
            };
            let outer = tag(&sh.outer);
            let holes: Vec<_> = sh.holes.iter().map(&mut tag).collect();
            let got = triangulate(&outer, &holes, &mut Work::new(u64::MAX));
            assert_eq!(got, triangulate_reference(&outer, &holes), "{sh:?}");
            if got.1 == 0 {
                // Every triangle turns left, the last one, which is not
                // tested as it is cut, included.
                let at: Vec<IP> = sh.loops().flatten().copied().collect();
                for t in &got.0 {
                    let t = t.map(|i| at[i as usize]);
                    assert!(area2(&t) > 0, "triangle {t:?} of {sh:?}");
                }
            }
        }
        fast.len()
    }

    fn square(x: i64, y: i64, s: i64, ccw: bool) -> Vec<IP> {
        let mut l = vec![[x, y], [x + s, y], [x + s, y + s], [x, y + s]];
        if !ccw {
            l.reverse();
        }
        l
    }

    fn circle(cx: i64, cy: i64, r: f64, n: usize, ccw: bool) -> Vec<IP> {
        let mut l: Vec<IP> = (0..n)
            .map(|k| {
                let t = k as f64 / n as f64 * std::f64::consts::TAU;
                [
                    cx + (r * t.cos()).round() as i64,
                    cy + (r * t.sin()).round() as i64,
                ]
            })
            .collect();
        l.dedup();
        if !ccw {
            l.reverse();
        }
        l
    }

    /// Work state after an operation: (left, over).
    fn state(w: &Work) -> (u64, bool) {
        (w.left, w.over)
    }

    /// Budgets from none to plenty, so runs stop at every stage.
    fn budgets() -> Vec<u64> {
        let mut b: Vec<u64> = (0..40).chain((40..2000).step_by(37)).collect();
        b.extend([5_000, 20_000, 100_000, u64::MAX]);
        b
    }

    /// Fast and general union (results and work state) at every budget,
    /// the split sweep against its reference, and the ear clipping
    /// against the original on every shape.
    fn check_budgets(polys: &[Vec<IP>]) {
        let segs: Vec<(IP, IP)> = polys
            .iter()
            .flat_map(|p| (0..p.len()).map(move |k| (p[k], p[(k + 1) % p.len()])))
            .filter(|(a, b)| a != b)
            .collect();
        for budget in budgets() {
            let (mut wf, mut wg) = (Work::new(budget), Work::new(budget));
            let fast = union_impl(polys, &mut wf, true, |w| w != 0);
            let general = union_impl(polys, &mut wg, false, |w| w != 0);
            assert_eq!(fast, general, "union at budget {budget}: {polys:?}");
            assert_eq!(state(&wf), state(&wg), "work at budget {budget}: {polys:?}");
            let (mut ws, mut wr) = (Work::new(budget), Work::new(budget));
            let (got, _, _) = split_all(segs.clone(), &mut ws);
            let want = split_all_reference(segs.clone(), &mut wr);
            assert_eq!(got, want, "split at budget {budget}: {polys:?}");
            assert_eq!(state(&ws), state(&wr), "split work at {budget}: {polys:?}");
        }
        check(polys);
    }

    /// A small-grid polygon: 1 to 8 points in 0..=6, so repeated points,
    /// collinear runs, spikes, T-touches, crossings and zero-area loops
    /// are common; either winding.
    fn small_poly() -> impl Strategy<Value = Vec<IP>> {
        prop::collection::vec((0i64..=6, 0i64..=6), 1..=8)
            .prop_map(|v| v.into_iter().map(|(x, y)| [x, y]).collect())
    }

    /// A box with the given winding, for nesting.
    fn boxed() -> impl Strategy<Value = Vec<IP>> {
        (0i64..=4, 0i64..=4, 1i64..=6, any::<bool>())
            .prop_map(|(x, y, s, ccw)| square(x, y, s, ccw))
    }

    proptest! {
        #![proptest_config(ProptestConfig::with_cases(300))]
        #[test]
        fn union_shortcut_matches_on_random_small_polygons(
            polys in prop::collection::vec(small_poly(), 1..4)
        ) {
            check_budgets(&polys);
        }

        #[test]
        fn union_shortcut_matches_on_nested_boxes(
            polys in prop::collection::vec(boxed(), 1..5),
            extra in prop::collection::vec(small_poly(), 0..2)
        ) {
            let mut all = polys;
            all.extend(extra);
            check_budgets(&all);
        }
    }

    #[test]
    fn union_shortcut_and_ear_test_match_the_general_paths() {
        // Disjoint, nested (both orientations), touching and overlapping.
        let cases: Vec<Vec<Vec<IP>>> = vec![
            vec![square(0, 0, 10, true)],
            vec![square(0, 0, 10, false)],
            vec![square(0, 0, 10, true), square(3, 3, 4, false)],
            vec![square(0, 0, 10, true), square(3, 3, 4, true)],
            vec![square(0, 0, 10, false), square(3, 3, 4, false)],
            vec![square(0, 0, 10, true), square(20, 0, 10, true)],
            vec![square(0, 0, 10, true), square(10, 0, 10, true)],
            vec![square(0, 0, 10, true), square(10, 10, 10, true)],
            vec![square(0, 0, 10, true), square(5, 5, 10, true)],
            vec![
                circle(0, 0, 1000.0, 97, true),
                circle(0, 0, 700.0, 61, false),
                circle(0, 0, 400.0, 41, true),
                circle(0, 0, 100.0, 17, false),
                circle(2000, 0, 300.0, 33, true),
            ],
            vec![
                circle(0, 0, 1000.0, 64, true),
                circle(300, 0, 1000.0, 64, true),
            ],
        ];
        for c in &cases {
            check_budgets(c);
        }
        // Spikes, 1-2 point loops and zero-area loops next to a square.
        for extra in [
            vec![[2, 2]],
            vec![[2, 2], [5, 5]],
            vec![[1, 1], [3, 3], [5, 5]],
            vec![[1, 1], [8, 1], [4, 1], [4, 6]],
            vec![[10, 0], [20, 0], [15, 5], [15, 0], [15, 5]],
        ] {
            check_budgets(&[square(0, 0, 10, true), extra]);
        }
    }

    /// Every glyph of the test fonts, at a few curve settings.
    #[cfg(feature = "ttf")]
    #[test]
    fn union_shortcut_and_ear_test_match_on_every_glyph() {
        let mut fonts = vec![crate::text::TtfFont::parse(crate::text::fixture::font()).unwrap()];
        let path = concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../testdata/fonts/syncopate/Syncopate-Regular.ttf"
        );
        if let Ok(bytes) = std::fs::read(path) {
            fonts.push(crate::text::TtfFont::parse(bytes).unwrap());
        }
        let mut shapes = 0;
        for f in fonts {
            let font = crate::text::Font::Ttf(f);
            for c in (33u8..127).map(char::from) {
                for segs in [1, 3, 8, 24] {
                    if let Ok(Some(g)) = font.glyph(c, segs) {
                        shapes += check(&g.polys);
                    }
                }
            }
        }
        assert!(shapes > 0);
    }
}
