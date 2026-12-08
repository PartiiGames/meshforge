//! Strands -> clusters -> card strips -> atlas cells.

use super::cluster;
use super::{
    CardInfo, CardLod, CardOptions, CardsError, CardsReport, HairCards, StrandsRef,
    FEATURE_SAMPLES, MAX_CARDS, MAX_LODS, MAX_SEGMENTS,
};
use crate::math::{add, cross, dot, length, normalize, scale, sub, Point3, Vec3};

/// Wall clock where the target has one (`wasm32-unknown-unknown` does not).
struct Clock {
    #[cfg(not(all(target_arch = "wasm32", target_os = "unknown")))]
    t: std::time::Instant,
}

impl Clock {
    fn start() -> Clock {
        Clock {
            #[cfg(not(all(target_arch = "wasm32", target_os = "unknown")))]
            t: std::time::Instant::now(),
        }
    }
    #[allow(unused_variables, clippy::ptr_arg)]
    fn lap(&mut self, name: &'static str, out: &mut Vec<(&'static str, f32)>) {
        #[cfg(not(all(target_arch = "wasm32", target_os = "unknown")))]
        {
            let now = std::time::Instant::now();
            out.push((name, (now - self.t).as_secs_f32() * 1e3));
            self.t = now;
        }
    }
}

/// Most strands one card's shape statistics are taken from.
const STAT_MEMBERS: usize = 32;

/// The same on coarser levels (bigger clumps).
const STAT_MEMBERS_COARSE: usize = 48;

/// A strand ready for the builder.
#[derive(Clone, Copy)]
struct Prepared {
    /// Index of the strand in the input.
    index: u32,
    length: f32,
    radius: [f32; 2],
    normal: Vec3,
}

impl Prepared {
    fn points<'a>(&self, s: &StrandsRef<'a>) -> &'a [Point3] {
        let i = self.index as usize;
        &s.positions[s.offsets[i] as usize..s.offsets[i + 1] as usize]
    }
}

/// Walks a strand (at least 2 points) by arc length, forward only: no
/// table of cumulative lengths is kept, each segment's length is taken
/// when the walk reaches it.
struct ArcWalk<'a> {
    pts: &'a [Point3],
    seg: usize,
    /// Arc length at `pts[seg]`.
    c0: f32,
    /// Length of segment `seg`.
    l: f32,
}

impl<'a> ArcWalk<'a> {
    fn new(pts: &'a [Point3]) -> ArcWalk<'a> {
        ArcWalk {
            pts,
            seg: 0,
            c0: 0.0,
            l: length(sub(pts[1], pts[0])),
        }
    }
    /// Position at arc length `t` (not less than the previous call's).
    fn at(&mut self, t: f32) -> Point3 {
        while self.seg + 2 < self.pts.len() && self.c0 + self.l < t {
            self.c0 += self.l;
            self.seg += 1;
            self.l = length(sub(self.pts[self.seg + 1], self.pts[self.seg]));
        }
        let f = if self.l > 0.0 {
            ((t - self.c0) / self.l).clamp(0.0, 1.0)
        } else {
            0.0
        };
        let (a, b) = (self.pts[self.seg], self.pts[self.seg + 1]);
        [
            a[0] + (b[0] - a[0]) * f,
            a[1] + (b[1] - a[1]) * f,
            a[2] + (b[2] - a[2]) * f,
        ]
    }
}

fn finite3(p: Point3) -> bool {
    p.iter()
        .all(|c| c.is_finite() && c.abs() <= crate::MAX_COORDINATE)
}

fn validate(s: &StrandsRef, o: &CardOptions) -> Result<(), CardsError> {
    let bad = |m: String| Err(CardsError::BadInput(m));
    if s.offsets.is_empty() || s.offsets[0] != 0 {
        return bad("offsets must start at 0".into());
    }
    if s.offsets.windows(2).any(|w| w[1] < w[0]) {
        return bad("offsets must not decrease".into());
    }
    if *s.offsets.last().unwrap_or(&0) as usize != s.positions.len() {
        return bad("last offset must equal the point count".into());
    }
    let n = s.len();
    if !s.radius.is_empty() && s.radius.len() != n {
        return bad(format!(
            "radius has {} entries for {n} strands",
            s.radius.len()
        ));
    }
    if !s.root_normals.is_empty() && s.root_normals.len() != n {
        return bad(format!(
            "root_normals has {} entries for {n} strands",
            s.root_normals.len()
        ));
    }
    // Points are checked in the prepare pass (one read of the positions).
    let opt = |m: String| Err(CardsError::BadOption(m));
    if o.cards.len() > MAX_LODS {
        return opt(format!("at most {MAX_LODS} levels"));
    }
    if o.cards.iter().any(|&c| c == 0 || c > MAX_CARDS) {
        return opt(format!("cards must be 1..={MAX_CARDS}"));
    }
    if o.cards.windows(2).any(|w| w[1] > w[0]) {
        return opt("cards must not increase from one level to the next".into());
    }
    if o.max_segments.is_empty() || o.max_segments.iter().any(|&m| m == 0 || m > MAX_SEGMENTS) {
        return opt(format!(
            "max_segments must be 1..={MAX_SEGMENTS} (at least one value)"
        ));
    }
    if o.bend_tolerance.is_empty() || o.bend_tolerance.iter().any(|t| !t.is_finite() || *t < 0.0) {
        return opt("bend_tolerance must be finite and >= 0 (at least one value)".into());
    }
    if o.atlas_grid.iter().any(|&g| g == 0 || g > 4096) {
        return opt("atlas_grid must be 1..=4096 each way".into());
    }
    if o.atlas_rect.iter().any(|v| !v.is_finite() || v.abs() > 1e6) {
        return opt("atlas_rect must be finite".into());
    }
    let w_ok = |w: f32| w.is_finite() && (0.0..=crate::MAX_COORDINATE).contains(&w);
    if !w_ok(o.min_width) || !w_ok(o.max_width) {
        return opt("min_width and max_width must be finite and >= 0".into());
    }
    if !(0.0..=1.0).contains(&o.length_percentile) {
        return opt("length_percentile must be 0..=1".into());
    }
    Ok(())
}

/// Card counts per level for `n` usable strands.
fn lod_counts(n: usize, o: &CardOptions) -> Vec<u32> {
    if !o.cards.is_empty() {
        return o.cards.clone();
    }
    let c0 = (n.div_ceil(25)).clamp(1, 2000) as u32;
    vec![c0, (c0 / 3).max(1), (c0 / 9).max(1)]
}

#[cfg(test)]
thread_local! {
    /// Tests: skip the overlapped tree (the plain path's output to compare).
    pub(super) static FORCE_PLAIN: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    /// Tests: whether the last call used the overlapped tree.
    pub(super) static USED_EARLY: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// Strands the tree is grown on for `n` strands and `k0` finest cards:
/// at least 8192, 4 per finest card, an eighth of all.
fn tree_sample_size(n: usize, k0: u32) -> usize {
    n.min(8192.max(4 * k0 as usize).max(n / 8))
}

/// The tree's strands: an even stride of `ns` of the `n` strands (all of
/// them when `ns >= n`), ascending.
fn tree_sample(n: usize, ns: usize) -> Vec<u32> {
    if ns >= n {
        (0..n as u32).collect()
    } else {
        (0..ns).map(|i| (i * n / ns) as u32).collect()
    }
}

fn pick<T: Copy>(v: &[T], lod: usize) -> T {
    v[lod.min(v.len() - 1)]
}

/// Any unit vector perpendicular to `t`.
fn any_perp(t: Vec3) -> Vec3 {
    let a = if t[0].abs() <= t[1].abs() && t[0].abs() <= t[2].abs() {
        [1.0, 0.0, 0.0]
    } else if t[1].abs() <= t[2].abs() {
        [0.0, 1.0, 0.0]
    } else {
        [0.0, 0.0, 1.0]
    };
    normalize(cross(t, a))
}

/// Main spread axis of `pts` (weighted) around `c` in the plane across
/// `t`, and how clearly flat the spread is (0 round .. 1 a line).
fn spread_axis(pts: &[At], c: Point3, t: Vec3) -> Option<(Vec3, f32)> {
    if pts.len() < 3 {
        return None;
    }
    let e1 = any_perp(t);
    let e2 = cross(t, e1);
    let (mut sxx, mut sxy, mut syy) = (0.0f64, 0.0f64, 0.0f64);
    for a in pts {
        let d = sub(a.p, c);
        let (x, y) = (dot(d, e1) as f64, dot(d, e2) as f64);
        let w = a.w as f64;
        sxx += x * x * w;
        sxy += x * y * w;
        syy += y * y * w;
    }
    let tr = sxx + syy;
    if tr <= 1e-24 {
        return None;
    }
    let disc = ((sxx - syy) * (sxx - syy) * 0.25 + sxy * sxy).sqrt();
    let l1 = tr * 0.5 + disc;
    let l2 = tr * 0.5 - disc;
    // Eigenvector of l1.
    let (vx, vy) = if sxy.abs() > 1e-30 {
        (l1 - syy, sxy)
    } else if sxx >= syy {
        (1.0, 0.0)
    } else {
        (0.0, 1.0)
    };
    let axis = normalize(add(scale(e1, vx as f32), scale(e2, vy as f32)));
    if length(axis) < 0.5 {
        return None;
    }
    Some((axis, ((l1 - l2) / (l1 + l2)) as f32))
}

/// Rows kept by Douglas-Peucker on `c`, at most `max_seg` segments.
fn pick_rows(c: &[Point3], tol: f32, max_seg: usize) -> Vec<usize> {
    let mut rows = vec![0, c.len() - 1];
    while rows.len() - 1 < max_seg {
        let mut best = (tol, usize::MAX);
        for w in rows.windows(2) {
            let (a, b) = (c[w[0]], c[w[1]]);
            let ab = sub(b, a);
            let l2 = dot(ab, ab);
            for k in w[0] + 1..w[1] {
                let ap = sub(c[k], a);
                let f = if l2 > 0.0 {
                    (dot(ap, ab) / l2).clamp(0.0, 1.0)
                } else {
                    0.0
                };
                let d = length(sub(ap, scale(ab, f)));
                if d > best.0 {
                    best = (d, k);
                }
            }
        }
        if best.1 == usize::MAX {
            break;
        }
        let pos = rows.partition_point(|&r| r < best.1);
        rows.insert(pos, best.1);
    }
    rows
}

/// Quantile `q` of `v` (nearest rank), reordering `v`.
fn select_quantile(v: &mut [f32], q: f32) -> f32 {
    if v.is_empty() {
        return 0.0;
    }
    let i = ((q * (v.len() - 1) as f32).round() as usize).min(v.len() - 1);
    *v.select_nth_unstable_by(i, f32::total_cmp).1
}

/// Quantiles `q` and `1 - q` of `v` (nearest rank, as
/// [`select_quantile`]) for `q <= 0.5`, without reordering: the few
/// smallest and largest values are kept in small sorted lists (a full
/// selection only when the rank is far from either end).
fn low_high_quantiles(v: &mut [f32], q: f32) -> (f32, f32) {
    const K: usize = 8;
    let n = v.len();
    if n == 0 {
        return (0.0, 0.0);
    }
    let i0 = ((q * (n - 1) as f32).round() as usize).min(n - 1);
    let i1 = (((1.0 - q) * (n - 1) as f32).round() as usize).min(n - 1);
    let j1 = n - 1 - i1;
    if i0 >= K || j1 >= K {
        return (select_quantile(v, q), select_quantile(v, 1.0 - q));
    }
    let mut lo = [f32::INFINITY; K];
    let mut hi = [f32::NEG_INFINITY; K];
    for &x in v.iter() {
        if x.total_cmp(&lo[i0]).is_lt() {
            let mut p = i0;
            while p > 0 && x.total_cmp(&lo[p - 1]).is_lt() {
                lo[p] = lo[p - 1];
                p -= 1;
            }
            lo[p] = x;
        }
        if x.total_cmp(&hi[j1]).is_gt() {
            let mut p = j1;
            while p > 0 && x.total_cmp(&hi[p - 1]).is_gt() {
                hi[p] = hi[p - 1];
                p -= 1;
            }
            hi[p] = x;
        }
    }
    (lo[i0], hi[j1])
}

/// One card before atlas placement: rows of (left, right) with `v` in 0..1.
struct Strip {
    pos: Vec<Point3>,
    nrm: Vec<Vec3>,
    tan: Vec<[f32; 4]>,
    v: Vec<f32>,
    strands: u32,
    length: f32,
    max_width: f32,
}

/// A member point at one sample: position, strand radius, weight.
#[derive(Clone, Copy, Default)]
struct At {
    p: Point3,
    r: f32,
    w: f32,
}

/// What a card's shape is made from: member points at `ns` arc lengths
/// (sample-major, `cap` slots per sample), tips that ended within the last
/// two samples, the card length and the root normal sum.
struct Gathered {
    ns: usize,
    cap: usize,
    at: Vec<At>,
    at_n: Vec<usize>,
    tip: Vec<At>,
    tip_n: Vec<usize>,
    lcard: f32,
    nsum: Vec3,
    strands: u32,
    /// Width quantile (each side).
    q: f32,
}

impl Gathered {
    fn empty() -> Gathered {
        Gathered {
            ns: 0,
            cap: 0,
            at: Vec::new(),
            at_n: Vec::new(),
            tip: Vec::new(),
            tip_n: Vec::new(),
            lcard: 0.0,
            nsum: [0.0; 3],
            strands: 0,
            q: 0.0,
        }
    }
    /// Empties the buffers (kept allocated) for `ns` samples of `cap`
    /// lines.
    #[allow(clippy::too_many_arguments)]
    fn reset(&mut self, ns: usize, cap: usize, lcard: f32, nsum: Vec3, strands: u32, q: f32) {
        (self.ns, self.cap, self.lcard, self.nsum, self.strands, self.q) =
            (ns, cap, lcard, nsum, strands, q);
        // Slots past each sample's count are never read.
        self.at.resize(ns * cap, At::default());
        self.tip.resize(ns * cap, At::default());
        self.at_n.clear();
        self.at_n.resize(ns, 0);
        self.tip_n.clear();
        self.tip_n.resize(ns, 0);
    }
    /// Samples one member line (`pts`, arc length `len`, radius at root
    /// and tip) at every sample's arc length.
    fn add_line(&mut self, pts: &[Point3], len: f32, radius: [f32; 2], w: f32) {
        let (ns, cap) = (self.ns, self.cap);
        let step = self.lcard / (ns - 1) as f32;
        let mut walk = ArcWalk::new(pts);
        for k in 0..ns {
            let t = step * k as f32;
            if t > len * (1.0 + 1e-5) && k > 0 {
                // Tips still count towards the width there (so the card
                // covers them).
                if t - 2.0 * step < len {
                    let p = *pts.last().unwrap_or(&pts[0]);
                    self.tip[k * cap + self.tip_n[k]] = At { p, r: radius[1], w };
                    self.tip_n[k] += 1;
                    continue;
                }
                break;
            }
            let f = (t / len).min(1.0);
            let r = radius[0] + (radius[1] - radius[0]) * f;
            self.at[k * cap + self.at_n[k]] = At { p: walk.at(t.min(len)), r, w };
            self.at_n[k] += 1;
        }
    }
}

/// A card's shape statistics from its strands (at most STAT_MEMBERS of
/// them, an even stride of big clumps).
fn gather_strands(
    g: &mut Gathered,
    s: &StrandsRef,
    members: &[Prepared],
    o: &CardOptions,
    lod: usize,
) {
    let max_seg = pick(&o.max_segments, lod) as usize;
    // Dense samples along the clump: enough for the row cap to pick from.
    let ns = (max_seg + 2).max(6);
    let mut lens: Vec<f32> = members.iter().map(|p| p.length).collect();
    let lmin = lens.iter().copied().fold(f32::INFINITY, f32::min);
    let lcard = select_quantile(&mut lens, o.length_percentile).max(lmin);
    let nsum = members.iter().fold([0.0f32; 3], |a, p| add(a, p.normal));
    let stat = if lod == 0 { STAT_MEMBERS } else { STAT_MEMBERS_COARSE };
    let cap = members.len().min(stat);
    let member = |i: usize| {
        if members.len() <= stat {
            &members[i]
        } else {
            &members[i * members.len() / stat]
        }
    };
    // Only the stat members are sampled. When none of them reaches the
    // card's length, the member that sets it (the shortest at or past the
    // length percentile) is sampled too, so the card keeps its length;
    // the length is still capped at the longest sampled line, so no sample
    // is ever empty (an empty one centred at the origin before).
    let lstat = (0..cap).map(|i| member(i).length).fold(0.0f32, f32::max);
    let extra = if lstat < lcard {
        members
            .iter()
            .filter(|p| p.length >= lcard)
            .min_by(|a, b| a.length.total_cmp(&b.length))
    } else {
        None
    };
    let lines = cap + usize::from(extra.is_some());
    let lcard = lcard.min(extra.map_or(lstat, |p| p.length.max(lstat)));
    g.reset(ns, lines, lcard, nsum, members.len() as u32, 0.05);
    // Members are scattered through the input: load a word of each first
    // (independent loads, so the cache misses overlap instead of each
    // stalling its own walk).
    let mut touch = 0.0f32;
    for i in 0..cap {
        let pts = member(i).points(s);
        touch += pts[0][0] + pts[pts.len() / 2][0] + pts[pts.len() - 1][0];
    }
    std::hint::black_box(touch);
    for p in (0..cap).map(member).chain(extra) {
        g.add_line(p.points(s), p.length, p.radius, 1.0);
    }
}

fn build_strip(g: &Gathered, o: &CardOptions, lod: usize) -> Strip {
    let tol_frac = pick(&o.bend_tolerance, lod);
    let max_seg = pick(&o.max_segments, lod) as usize;
    let (ns, cap, lcard, nsum) = (g.ns, g.cap, g.lcard, g.nsum);
    let at: Vec<&[At]> = (0..ns)
        .map(|k| &g.at[k * cap..k * cap + g.at_n[k]])
        .collect();
    let tips: Vec<&[At]> = (0..ns)
        .map(|k| &g.tip[k * cap..k * cap + g.tip_n[k]])
        .collect();
    let nroot = {
        let n = normalize(nsum);
        if length(n) > 0.5 {
            n
        } else {
            [0.0, 1.0, 0.0]
        }
    };
    // Weighted centres; a sample with no points (never expected: the card
    // is no longer than its longest stat member) keeps the previous one.
    let mut cl: Vec<Point3> = Vec::with_capacity(ns);
    for v in &at {
        let mut c = [0.0f32; 3];
        let mut wsum = 0.0f32;
        for a in v.iter() {
            c = add(c, scale(a.p, a.w));
            wsum += a.w;
        }
        let c = if wsum > 0.0 {
            scale(c, 1.0 / wsum)
        } else {
            cl.last().copied().unwrap_or(c)
        };
        cl.push(c);
    }
    // Tangents.
    let tang: Vec<Vec3> = (0..ns)
        .map(|k| {
            let (a, b) = (cl[k.saturating_sub(1)], cl[(k + 1).min(ns - 1)]);
            let t = normalize(sub(b, a));
            if length(t) > 0.5 {
                t
            } else {
                nroot
            }
        })
        .collect();
    // Width axes: flat on the surface at the root, transported, leaning to
    // the clump's own flat direction.
    let mut wax: Vec<Vec3> = Vec::with_capacity(ns);
    for k in 0..ns {
        let t = tang[k];
        let spread = spread_axis(at[k], cl[k], t);
        let mut w = if k == 0 {
            let a = cross(nroot, t);
            if length(a) > 0.2 {
                normalize(a)
            } else if let Some((ax, _)) = spread {
                ax
            } else {
                any_perp(t)
            }
        } else {
            let p = wax[k - 1];
            let w = normalize(sub(p, scale(t, dot(p, t))));
            if length(w) > 0.5 {
                w
            } else {
                any_perp(t)
            }
        };
        if k > 0 {
            if let Some((mut ax, conf)) = spread {
                if dot(ax, w) < 0.0 {
                    ax = scale(ax, -1.0);
                }
                let beta = 0.5 * conf * conf;
                let b = add(scale(w, 1.0 - beta), scale(ax, beta));
                let b = normalize(sub(b, scale(t, dot(b, t))));
                if length(b) > 0.5 {
                    w = b;
                }
            }
        } else if dot(cross(t, w), nroot) < 0.0 {
            w = scale(w, -1.0);
        }
        wax.push(w);
    }
    // Width and centre offset per sample.
    let maxw = if o.max_width > 0.0 {
        o.max_width
    } else {
        f32::INFINITY
    };
    let mut width = vec![0.0f32; ns];
    let mut off = vec![0.0f32; ns];
    let mut pr: Vec<f32> = Vec::with_capacity(2 * cap);
    for k in 0..ns {
        pr.clear();
        pr.extend(
            at[k]
                .iter()
                .chain(tips[k])
                .map(|a| dot(sub(a.p, cl[k]), wax[k])),
        );
        let rmean = at[k].iter().map(|a| a.r).sum::<f32>() / at[k].len().max(1) as f32;
        let (q0, q1) = low_high_quantiles(&mut pr, g.q);
        width[k] = ((q1 - q0) + 2.0 * rmean).clamp(o.min_width, maxw.max(o.min_width));
        off[k] = (q0 + q1) * 0.5;
    }
    for arr in [&mut width, &mut off] {
        let src = arr.clone();
        for k in 1..ns - 1 {
            arr[k] = 0.25 * src[k - 1] + 0.5 * src[k] + 0.25 * src[k + 1];
        }
    }
    // Taper limit: towards the tip only a few strands are left to measure,
    // so the width may not drop below 80 % of the previous sample's.
    for k in 1..ns {
        width[k] = width[k].max(width[k - 1] * 0.8).min(maxw.max(o.min_width));
    }
    let centre: Vec<Point3> = (0..ns).map(|k| add(cl[k], scale(wax[k], off[k]))).collect();
    let rows = pick_rows(&centre, tol_frac * lcard, max_seg);
    // Arc length along the card centre for v.
    let mut cum = vec![0.0f32; ns];
    for k in 1..ns {
        cum[k] = cum[k - 1] + length(sub(centre[k], centre[k - 1]));
    }
    let total = cum[ns - 1].max(1e-30);
    let mut st = Strip {
        pos: Vec::with_capacity(rows.len() * 2),
        nrm: Vec::with_capacity(rows.len() * 2),
        tan: Vec::with_capacity(rows.len() * 2),
        v: Vec::with_capacity(rows.len()),
        strands: g.strands,
        length: cum[ns - 1],
        max_width: 0.0,
    };
    // Per row: centre, width axis, tangent, half width, normal.
    let rc: Vec<Point3> = rows.iter().map(|&k| centre[k]).collect();
    // Row tangents from the neighbouring rows (not the dense samples), so
    // the normals agree with the quads actually built.
    let nr = rows.len();
    let rt: Vec<Vec3> = (0..nr)
        .map(|j| {
            let t = normalize(sub(rc[(j + 1).min(nr - 1)], rc[j.saturating_sub(1)]));
            if length(t) > 0.5 {
                t
            } else {
                tang[rows[j]]
            }
        })
        .collect();
    let mut rw: Vec<Vec3> = rows
        .iter()
        .zip(&rt)
        .map(|(&k, &t)| {
            let w = normalize(sub(wax[k], scale(t, dot(wax[k], t))));
            if length(w) > 0.5 {
                w
            } else {
                any_perp(t)
            }
        })
        .collect();
    let mut rh: Vec<f32> = rows.iter().map(|&k| width[k] * 0.5).collect();
    let normal_of = |w: Vec3, t: Vec3| {
        let n = normalize(cross(t, w));
        if length(n) > 0.5 {
            n
        } else {
            nroot
        }
    };
    // Facing: the side that looks away from a point below the root (one
    // card length down the root normal), summed over the rows, so cards on
    // strands that leave the surface steeply still face outwards.
    let inside = sub(rc[0], scale(nroot, lcard.max(1e-6)));
    let score: f32 = (0..nr)
        .map(|j| dot(normal_of(rw[j], rt[j]), normalize(sub(rc[j], inside))))
        .sum();
    if score < 0.0 {
        rw.iter_mut().for_each(|w| *w = scale(*w, -1.0));
    }
    // Unfold: where a segment's quad would face against its row normal (a
    // wide card in a tight bend or a fast turn), narrow both rows, and as a
    // last resort carry the width axis over from the previous row.
    let folded = |r: usize, rw: &[Vec3], rh: &[f32]| {
        let n = normal_of(rw[r], rt[r]);
        let (l0, r0) = (
            sub(rc[r], scale(rw[r], rh[r])),
            add(rc[r], scale(rw[r], rh[r])),
        );
        let (l1, r1) = (
            sub(rc[r + 1], scale(rw[r + 1], rh[r + 1])),
            add(rc[r + 1], scale(rw[r + 1], rh[r + 1])),
        );
        let fa = normalize(cross(sub(l1, l0), sub(r0, l0)));
        let fb = normalize(cross(sub(l1, r0), sub(r1, r0)));
        dot(fa, n) < 0.05 || dot(fb, n) < 0.05
    };
    for _sweep in 0..4 {
        let mut any = false;
        for r in 0..nr - 1 {
            if !folded(r, &rw, &rh) {
                continue;
            }
            any = true;
            let p = rw[r];
            let t = rt[r + 1];
            let w = normalize(sub(p, scale(t, dot(p, t))));
            if length(w) > 0.5 && dot(w, rw[r + 1]) < 0.999 {
                let keep = rw[r + 1];
                rw[r + 1] = w;
                if folded(r, &rw, &rh) {
                    rw[r + 1] = keep;
                }
            }
            let mut tries = 0;
            while folded(r, &rw, &rh) && tries < 10 {
                rh[r] *= 0.7;
                rh[r + 1] *= 0.7;
                tries += 1;
            }
        }
        if !any {
            break;
        }
    }
    for (j, &k) in rows.iter().enumerate() {
        let (w, t) = (rw[j], rt[j]);
        let n = normal_of(w, t);
        // glTF / MikkTSpace: the bitangent `cross(n, t) * w` points to
        // decreasing `v` (image up), here tip to root.
        let sign = if dot(cross(n, w), t) >= 0.0 {
            -1.0
        } else {
            1.0
        };
        let hw = rh[j];
        st.pos.push(sub(rc[j], scale(w, hw)));
        st.pos.push(add(rc[j], scale(w, hw)));
        for _ in 0..2 {
            st.nrm.push(n);
            st.tan.push([w[0], w[1], w[2], sign]);
        }
        st.v.push(cum[k] / total);
        st.max_width = st.max_width.max(2.0 * hw);
    }
    st
}

/// Builds cards at every level of detail from `strands`.
pub fn cards_from_strands(
    strands: StrandsRef,
    opts: &CardOptions,
) -> Result<HairCards, CardsError> {
    let mut clock = Clock::start();
    let mut timings = Vec::new();
    validate(&strands, opts)?;
    clock.lap("validate", &mut timings);
    let n = strands.len();
    // One pass over the strands (in parallel): points checked, length,
    // and the clustering features (FEATURE_SAMPLES points uniform in arc
    // length), into rows indexed like the strands.
    let mut feats = vec![[0.0f32; cluster::D]; n];
    let first_bad = std::sync::atomic::AtomicUsize::new(usize::MAX);
    let prep_one = |(i, row): (usize, &mut cluster::Row)| -> Option<Prepared> {
        let (a, b) = (strands.offsets[i] as usize, strands.offsets[i + 1] as usize);
        let pts = &strands.positions[a..b];
        if let Some(j) = pts.iter().position(|&p| !finite3(p)) {
            first_bad.fetch_min(a + j, std::sync::atomic::Ordering::Relaxed);
            return None;
        }
        if b < a + 2 {
            return None;
        }
        // Segment lengths kept on the stack for short strands (the usual
        // case), so the feature walk doesn't take them again.
        const SHORT: usize = 64;
        let mut seg = [0.0f32; SHORT];
        let short = pts.len() <= SHORT;
        let mut len = 0.0f32;
        for (j, w) in pts.windows(2).enumerate() {
            let l = length(sub(w[1], w[0]));
            if short {
                seg[j] = l;
            }
            len += l;
        }
        if !(len > 0.0 && len.is_finite()) {
            return None;
        }
        if short {
            // The same walk as ArcWalk::at, on the stored lengths.
            let (mut j, mut c0) = (0usize, 0.0f32);
            for k in 0..FEATURE_SAMPLES {
                let t = len * k as f32 / (FEATURE_SAMPLES - 1) as f32;
                while j + 2 < pts.len() && c0 + seg[j] < t {
                    c0 += seg[j];
                    j += 1;
                }
                let l = seg[j];
                let f = if l > 0.0 { ((t - c0) / l).clamp(0.0, 1.0) } else { 0.0 };
                let (a, b) = (pts[j], pts[j + 1]);
                row[k * 3..k * 3 + 3].copy_from_slice(&[
                    a[0] + (b[0] - a[0]) * f,
                    a[1] + (b[1] - a[1]) * f,
                    a[2] + (b[2] - a[2]) * f,
                ]);
            }
        } else {
            let mut walk = ArcWalk::new(pts);
            for k in 0..FEATURE_SAMPLES {
                let t = len * k as f32 / (FEATURE_SAMPLES - 1) as f32;
                row[k * 3..k * 3 + 3].copy_from_slice(&walk.at(t));
            }
        }
        let normal = strands
            .root_normals
            .get(i)
            .map(|&v| normalize(v))
            .filter(|v| length(*v) > 0.5)
            .unwrap_or([0.0; 3]);
        Some(Prepared {
            index: i as u32,
            length: len,
            radius: strands.radius_of(i),
            normal,
        })
    };
    // The tree is grown on an even stride of the strands (below). When no
    // strand is skipped, that stride is known before the strands are
    // prepared: it is prepared first, and the tree grows on it while the
    // other strands are prepared alongside (the tree alone leaves most
    // threads idle). The tree is the same one; if any strand turns out
    // skipped or bad, it is dropped and everything runs the plain way.
    #[allow(unused_mut)]
    let mut early_tree: Option<cluster::Tree> = None;
    #[cfg(feature = "rayon")]
    let slots: Vec<Option<Prepared>> = {
        use rayon::prelude::*;
        let plain = |feats: &mut Vec<cluster::Row>| -> Vec<Option<Prepared>> {
            feats
                .par_iter_mut()
                .enumerate()
                .with_min_len(256)
                .map(prep_one)
                .collect()
        };
        let k0 = lod_counts(n, opts)[0];
        let ns = tree_sample_size(n, k0);
        #[cfg(test)]
        let ns = if FORCE_PLAIN.with(|f| f.get()) { n } else { ns };
        if ns < n {
            let sample = tree_sample(n, ns);
            let mut slots: Vec<Option<Prepared>> = vec![None; n];
            // The stride first.
            {
                let mut picked: Vec<(usize, &mut Option<Prepared>, &mut cluster::Row)> = Vec::with_capacity(ns);
                let mut want = sample.iter().peekable();
                for (i, (sl, row)) in slots.iter_mut().zip(feats.iter_mut()).enumerate() {
                    if want.peek().is_some_and(|&&j| j as usize == i) {
                        want.next();
                        picked.push((i, sl, row));
                    }
                }
                picked.into_par_iter().with_min_len(256).for_each(|(i, sl, row)| *sl = prep_one((i, row)));
            }
            let no_bad = || first_bad.load(std::sync::atomic::Ordering::Relaxed) == usize::MAX;
            if sample.iter().all(|&i| slots[i as usize].is_some()) && no_bad() {
                // The tree on a compact copy of the stride's rows (rows in
                // stride order, so members sort the same), while the rest
                // are prepared.
                let compact: Vec<cluster::Row> = sample.iter().map(|&i| feats[i as usize]).collect();
                let grow = || cluster::build((0..ns as u32).collect(), &compact, k0);
                let rest = |slots: &mut [Option<Prepared>], feats: &mut [cluster::Row]| {
                    let mut want = sample.iter().peekable();
                    let mut rest: Vec<(usize, &mut Option<Prepared>, &mut cluster::Row)> = Vec::with_capacity(n - ns);
                    for (i, (sl, row)) in slots.iter_mut().zip(feats.iter_mut()).enumerate() {
                        if want.peek().is_some_and(|&&j| j as usize == i) {
                            want.next();
                        } else {
                            rest.push((i, sl, row));
                        }
                    }
                    rest.into_par_iter().with_min_len(256).for_each(|(i, sl, row)| *sl = prep_one((i, row)));
                };
                // The tree's own loop runs on a thread outside the pool, so
                // it never stops to take preparing work (its parallel
                // batches still run in the pool); wasm has no such thread.
                #[cfg(not(target_family = "wasm"))]
                let mut tree = std::thread::scope(|sc| {
                    let h = sc.spawn(grow);
                    rest(&mut slots, &mut feats);
                    h.join().unwrap_or_else(|e| std::panic::resume_unwind(e))
                });
                #[cfg(target_family = "wasm")]
                let (mut tree, ()) = rayon::join(grow, || rest(&mut slots, &mut feats));
                if slots.iter().all(Option::is_some) && no_bad() {
                    for node in &mut tree.nodes {
                        for m in &mut node.members {
                            *m = sample[*m as usize];
                        }
                    }
                    early_tree = Some(tree);
                }
            }
            if early_tree.is_some() {
                slots
            } else {
                plain(&mut feats)
            }
        } else {
            plain(&mut feats)
        }
    };
    #[cfg(not(feature = "rayon"))]
    let slots: Vec<Option<Prepared>> = feats.iter_mut().enumerate().map(prep_one).collect();
    let bad_point = first_bad.into_inner();
    if bad_point != usize::MAX {
        return Err(CardsError::BadInput(format!(
            "point {bad_point} is not finite or beyond MAX_COORDINATE"
        )));
    }
    let mut prep: Vec<Prepared> = Vec::with_capacity(n);
    if slots.iter().all(Option::is_some) {
        prep.extend(slots.into_iter().flatten());
    } else {
        // Skipped strands: their feature rows go too (rows follow `prep`).
        let mut w = 0usize;
        for (i, p) in slots.into_iter().enumerate() {
            if let Some(p) = p {
                feats[w] = feats[i];
                w += 1;
                prep.push(p);
            }
        }
        feats.truncate(w);
    }
    // Estimated root normals: away from the centre of all roots.
    if prep.iter().any(|p| p.normal == [0.0; 3]) {
        let mut c = [0.0f64; 3];
        for p in &prep {
            let r = p.points(&strands)[0];
            for k in 0..3 {
                c[k] += r[k] as f64;
            }
        }
        let inv = 1.0 / prep.len().max(1) as f64;
        let c = [
            (c[0] * inv) as f32,
            (c[1] * inv) as f32,
            (c[2] * inv) as f32,
        ];
        for p in prep.iter_mut().filter(|p| p.normal == [0.0; 3]) {
            let pts = p.points(&strands);
            let mut v = normalize(sub(pts[0], c));
            if length(v) < 0.5 {
                v = normalize(sub(pts[1], pts[0]));
            }
            p.normal = if length(v) > 0.5 { v } else { [0.0, 1.0, 0.0] };
        }
    }
    let counts = lod_counts(prep.len(), opts);
    let mut report = CardsReport {
        strands: n as u32,
        skipped: (n - prep.len()) as u32,
        ..Default::default()
    };
    if prep.is_empty() {
        let lods = counts
            .iter()
            .map(|_| CardLod {
                strand_card: vec![u32::MAX; n],
                ..Default::default()
            })
            .collect::<Vec<_>>();
        report.cards = vec![0; lods.len()];
        report.triangles = vec![0; lods.len()];
        return Ok(HairCards { lods, report });
    }
    clock.lap("prepare", &mut timings);
    // Big sets: the tree is grown on an even stride of the strands (at
    // least 8192, 4 per finest card, an eighth of all), then every other
    // strand walks down its split planes.
    let np = prep.len();
    #[cfg(test)]
    USED_EARLY.with(|f| f.set(early_tree.is_some()));
    let tree = match early_tree {
        Some(t) => t,
        None => cluster::build(tree_sample(np, tree_sample_size(np, counts[0])), &feats, counts[0]),
    };
    clock.lap("tree", &mut timings);
    let leaf = cluster::leaves_of(&tree, &feats);
    drop(feats);
    clock.lap("assign", &mut timings);
    let [gc, gr] = opts.atlas_grid;
    let ncell = (gc * gr) as usize;
    let [ru0, rv0, ru1, rv1] = opts.atlas_rect;
    let mut lods = Vec::with_capacity(counts.len());
    let cuts: Vec<Vec<u32>> = counts.iter().map(|&k| tree.cut(k)).collect();
    // Strands in leaf order: every card is one contiguous range of them.
    let (order, range) = tree.order_by_leaves(&leaf);
    drop(leaf);
    let prep: Vec<Prepared> = order.iter().map(|&i| prep[i as usize]).collect();
    drop(order);
    let card_range = |lod: usize, k: usize| {
        let [a, b] = range[cuts[lod][k] as usize];
        &prep[a as usize..b as usize]
    };
    let jobs: Vec<(usize, u32)> = cuts
        .iter()
        .enumerate()
        .flat_map(|(lod, c)| (0..c.len() as u32).map(move |k| (lod, k)))
        .collect();
    let build = |g: &mut Gathered, &(lod, k): &(usize, u32)| {
        gather_strands(g, &strands, card_range(lod, k as usize), opts, lod);
        build_strip(g, opts, lod)
    };
    // Every level's strips in one parallel pass (levels are independent).
    // The tree is no longer needed: freed alongside (its node lists are
    // thousands of allocations).
    #[cfg(feature = "rayon")]
    let all_strips: Vec<Strip> = {
        use rayon::prelude::*;
        rayon::join(
            || jobs.par_iter().map_init(Gathered::empty, build).collect(),
            move || drop(tree),
        )
        .0
    };
    #[cfg(not(feature = "rayon"))]
    let all_strips: Vec<Strip> = {
        drop(tree);
        let mut g = Gathered::empty();
        jobs.iter().map(|j| build(&mut g, j)).collect()
    };
    let mut all_strips = all_strips.into_iter();
    let per_lod: Vec<Vec<Strip>> = cuts
        .iter()
        .map(|c| all_strips.by_ref().take(c.len()).collect())
        .collect();
    clock.lap("strips", &mut timings);
    // Levels are assembled in parallel (each is independent).
    let assemble = |(lod, strips): (usize, Vec<Strip>)| -> CardLod {
        // Atlas cells by width-to-length class.
        let mut order: Vec<usize> = (0..strips.len()).collect();
        let ratio = |s: &Strip| s.max_width / s.length.max(1e-30);
        order.sort_by(|&a, &b| {
            ratio(&strips[a])
                .total_cmp(&ratio(&strips[b]))
                .then(a.cmp(&b))
        });
        let mut cell = vec![0u32; strips.len()];
        for (rank, &i) in order.iter().enumerate() {
            cell[i] = (rank as u64 * ncell as u64 / strips.len() as u64) as u32;
        }
        let verts: usize = strips.iter().map(|st| st.pos.len()).sum();
        let mut out = CardLod {
            strand_card: vec![u32::MAX; n],
            positions: Vec::with_capacity(verts),
            normals: Vec::with_capacity(verts),
            tangents: Vec::with_capacity(verts),
            uvs: Vec::with_capacity(verts),
            triangles: Vec::with_capacity(verts.saturating_sub(2 * strips.len())),
            cards: Vec::with_capacity(strips.len()),
        };
        for (ci, st) in strips.iter().enumerate() {
            let first = out.positions.len() as u32;
            let rows = st.v.len() as u32;
            let (col, row) = (cell[ci] % gc, cell[ci] / gc);
            let cu0 = ru0 + (ru1 - ru0) * col as f32 / gc as f32;
            let cu1 = ru0 + (ru1 - ru0) * (col + 1) as f32 / gc as f32;
            let cv0 = rv0 + (rv1 - rv0) * row as f32 / gr as f32;
            let cv1 = rv0 + (rv1 - rv0) * (row + 1) as f32 / gr as f32;
            out.positions.extend_from_slice(&st.pos);
            out.normals.extend_from_slice(&st.nrm);
            out.tangents.extend_from_slice(&st.tan);
            for &v in &st.v {
                let vv = cv0 + (cv1 - cv0) * v;
                out.uvs.push([cu0, vv]);
                out.uvs.push([cu1, vv]);
            }
            for r in 0..rows - 1 {
                let (l0, r0, l1, r1) = (
                    first + 2 * r,
                    first + 2 * r + 1,
                    first + 2 * r + 2,
                    first + 2 * r + 3,
                );
                out.triangles.push([l0, l1, r0]);
                out.triangles.push([r0, l1, r1]);
            }
            for p in card_range(lod, ci) {
                out.strand_card[p.index as usize] = ci as u32;
            }
            out.cards.push(CardInfo {
                strands: st.strands,
                first_vertex: first,
                rows,
                cell: cell[ci],
                length: st.length,
                max_width: st.max_width,
            });
        }
        out
    };
    #[cfg(feature = "rayon")]
    let built: Vec<CardLod> = {
        use rayon::prelude::*;
        per_lod.into_par_iter().enumerate().map(assemble).collect()
    };
    #[cfg(not(feature = "rayon"))]
    let built: Vec<CardLod> = per_lod.into_iter().enumerate().map(assemble).collect();
    for out in built {
        report.cards.push(out.cards.len() as u32);
        report.triangles.push(out.triangles.len() as u32);
        lods.push(out);
    }
    clock.lap("assemble", &mut timings);
    drop((range, cuts, prep));
    clock.lap("free", &mut timings);
    report.timings_ms = timings;
    Ok(HairCards { lods, report })
}

#[cfg(test)]
mod quantile_tests {
    use super::{low_high_quantiles, select_quantile};

    #[test]
    fn low_high_matches_selection() {
        let mut seed = 7u32;
        for n in 0..300usize {
            let v: Vec<f32> = (0..n)
                .map(|_| {
                    seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
                    // Repeats too (ties).
                    ((seed >> 20) % 97) as f32 - 40.0
                })
                .collect();
            for q in [0.0f32, 0.05, 0.1, 0.25, 0.5] {
                let (mut a, mut b) = (v.clone(), v.clone());
                let want = (select_quantile(&mut a, q), select_quantile(&mut b, 1.0 - q));
                let mut c = v.clone();
                assert_eq!(low_high_quantiles(&mut c, q), want, "n {n} q {q}");
            }
        }
    }
}
