//! Tier budgets: merge cards (agglomerative, nearest pairs first) and cut
//! points (greedy refinement of each centreline) until the triangle count
//! is at or under the budget. Every choice breaks ties by index, so the
//! same input always gives the same cards.

use super::build::SKind;
use super::geom::dist;
use crate::math::Point3;

/// Samples per centreline (uniform in arc length).
pub(crate) const NS: usize = 16;

/// A card before ribbon building: a clump, sub-clump or merge of them.
#[derive(Clone, Debug)]
pub(crate) struct Unit {
    /// Strand indices (into the prepared strand list), ascending.
    pub members: Vec<u32>,
    /// Centreline samples (NS of them).
    pub center: Vec<Point3>,
    /// Smallest clump id.
    pub clump: u32,
    /// Most points of any member strand (caps the segment count).
    pub npts: u32,
    /// Strand kind (of the larger part after merges).
    pub kind: super::build::SKind,
    /// Parting side (-1, 0, +1): units on opposite sides never merge.
    pub side: i8,
    /// Width factor for a unit kept by [`subsample_to`] (1 otherwise).
    pub boost: f32,
    /// Fixed card width (placed cards), 0 = from the members.
    pub fixed_w: f32,
}

/// Greedy refinement of a polyline: keeps the end points, then inserts the
/// sample farthest from the current approximation until `stop(count, err)`.
/// Returns the kept sample indices, ascending.
pub(crate) fn refine(c: &[Point3], stop: impl FnMut(usize, f32) -> bool) -> Vec<usize> {
    refine_around(c, None, stop)
}

/// As [`refine`]; with a head centre, a chord that passes inside a sample
/// (towards the head) counts three times its distance, so points go where
/// cutting them would sink the card into the head.
pub(crate) fn refine_around(c: &[Point3], head: Option<Point3>, mut stop: impl FnMut(usize, f32) -> bool) -> Vec<usize> {
    let n = c.len();
    let mut keep = vec![0, n - 1];
    if n <= 2 {
        keep.dedup();
        return keep;
    }
    loop {
        // Largest deviation over the intervals.
        let mut best = (-1.0f32, 0usize);
        for w in keep.windows(2) {
            let (a, b) = (w[0], w[1]);
            for i in a + 1..b {
                let (q, _) = super::geom::closest_on_seg(c[i], c[a], c[b]);
                let mut d = dist(q, c[i]);
                if let Some(h) = head {
                    if dist(q, h) < dist(c[i], h) {
                        d *= 3.0;
                    }
                }
                if d > best.0 {
                    best = (d, i);
                }
            }
        }
        if best.0 < 0.0 || stop(keep.len(), best.0) {
            return keep;
        }
        let pos = keep.partition_point(|&k| k < best.1);
        keep.insert(pos, best.1);
    }
}

/// Segments needed to follow the centreline within `tol`.
pub(crate) fn natural_segments(u: &Unit, tol: f32) -> usize {
    let cap = (u.npts.max(2) as usize - 1).min(NS - 1);
    let k = refine(&u.center, |count, err| err <= tol || count > cap);
    (k.len() - 1).clamp(1, cap.max(1))
}

fn merge_cost(a: &Unit, b: &Unit, by_layer: bool, turn: f32) -> f32 {
    if a.fixed_w > 0.0 || b.fixed_w > 0.0 {
        return f32::INFINITY;
    }
    if a.side != 0 && b.side != 0 && a.side != b.side {
        return f32::INFINITY;
    }
    if by_layer && (a.kind == SKind::Dense) != (b.kind == SKind::Dense) {
        return f32::INFINITY;
    }
    const S: [usize; 5] = [0, 4, 8, 12, NS - 1];
    let d: f32 = S.iter().map(|&i| dist(a.center[i], b.center[i])).sum::<f32>() / S.len() as f32;
    let (na, nb) = (a.members.len() as f32, b.members.len() as f32);
    let bend = if turn > 0.0 {
        let da = crate::math::normalize(crate::math::sub(a.center[NS - 1], a.center[0]));
        let db = crate::math::normalize(crate::math::sub(b.center[NS - 1], b.center[0]));
        1.0 + turn * (1.0 - crate::math::dot(da, db)).max(0.0)
    } else {
        1.0
    };
    // Ward-like weighting keeps merges balanced.
    d * bend * (na * nb / (na + nb)).sqrt()
}

fn merge(a: &Unit, b: &Unit) -> Unit {
    let (na, nb) = (a.members.len() as f32, b.members.len() as f32);
    let t = nb / (na + nb);
    let center = a
        .center
        .iter()
        .zip(&b.center)
        .map(|(&p, &q)| super::geom::lerp3(p, q, t))
        .collect();
    let mut members = a.members.clone();
    members.extend_from_slice(&b.members);
    members.sort_unstable();
    Unit {
        members,
        center,
        clump: a.clump.min(b.clump),
        npts: a.npts.max(b.npts),
        kind: if na >= nb { a.kind } else { b.kind },
        side: if a.side != 0 { a.side } else { b.side },
        boost: a.boost.max(b.boost),
        fixed_w: a.fixed_w.max(b.fixed_w),
    }
}

/// Keeps `k` units spread evenly over the scalp instead of merging (the
/// kept cards keep their strands' own shapes): farthest-point sampling on
/// the roots, per layer (dense, other) in proportion. Each kept unit is
/// widened by `(n / k)^0.25` of its layer.
pub(crate) fn subsample_to(units: Vec<Unit>, k: usize) -> Vec<Unit> {
    let n = units.len();
    if n <= k.max(1) {
        return units;
    }
    let dense: Vec<usize> = (0..n).filter(|&i| units[i].kind == SKind::Dense).collect();
    let other: Vec<usize> = (0..n).filter(|&i| units[i].kind != SKind::Dense).collect();
    let kd = if dense.is_empty() { 0 } else { ((k * dense.len()) as f64 / n as f64).round().max(1.0) as usize };
    let ko = k.saturating_sub(kd).max(if other.is_empty() { 0 } else { 1 });
    let mut keep = Vec::new();
    for (set, kk) in [(dense, kd), (other, ko)] {
        if set.is_empty() || kk == 0 {
            continue;
        }
        let kk = kk.min(set.len());
        let boost = ((set.len() as f32 / kk as f32).powf(0.25)).clamp(1.0, 2.5);
        let mut md = vec![f32::INFINITY; set.len()];
        let mut cur = 0usize;
        for _ in 0..kk {
            keep.push((set[cur], boost));
            md[cur] = -1.0;
            let p = units[set[cur]].center[0];
            for (j, &u) in set.iter().enumerate() {
                if md[j] >= 0.0 {
                    md[j] = md[j].min(dist(units[u].center[0], p));
                }
            }
            let mut best = (-1.0f32, usize::MAX);
            for (j, &d) in md.iter().enumerate() {
                if d > best.0 {
                    best = (d, j);
                }
            }
            if best.1 == usize::MAX {
                break;
            }
            cur = best.1;
        }
    }
    keep.sort_unstable_by_key(|x| x.0);
    let mut units = units;
    keep.into_iter()
        .map(|(i, b)| {
            let mut u = std::mem::replace(&mut units[i], Unit { members: Vec::new(), center: Vec::new(), clump: 0, npts: 2, kind: SKind::Other, side: 0, boost: 1.0, fixed_w: 0.0 });
            u.boost = b;
            u
        })
        .collect()
}

/// Merges units, nearest pairs first, until `k` remain.
pub(crate) fn merge_to(mut units: Vec<Unit>, k: usize, by_layer: bool, turn: f32) -> Vec<Unit> {
    let n = units.len();
    if n <= k.max(1) {
        return units;
    }
    let mut alive = vec![true; n];
    let mut nn: Vec<(f32, usize)> = vec![(f32::INFINITY, usize::MAX); n];
    let scan = |i: usize, units: &[Unit], alive: &[bool]| -> (f32, usize) {
        let mut best = (f32::INFINITY, usize::MAX);
        for j in 0..units.len() {
            if j != i && alive[j] {
                let c = merge_cost(&units[i], &units[j], by_layer, turn);
                if c < best.0 {
                    best = (c, j);
                }
            }
        }
        best
    };
    for i in 0..n {
        nn[i] = scan(i, &units, &alive);
    }
    let mut count = n;
    while count > k.max(1) {
        let mut i = usize::MAX;
        let mut bc = f32::INFINITY;
        for (x, &(c, _)) in nn.iter().enumerate() {
            if alive[x] && (c < bc || i == usize::MAX) {
                bc = c;
                i = x;
            }
        }
        let j = nn[i].1;
        if j == usize::MAX {
            break;
        }
        let (lo, hi) = (i.min(j), i.max(j));
        units[lo] = merge(&units[lo], &units[hi]);
        alive[hi] = false;
        count -= 1;
        nn[hi] = (f32::INFINITY, usize::MAX);
        nn[lo] = scan(lo, &units, &alive);
        for x in 0..n {
            if !alive[x] || x == lo {
                continue;
            }
            if nn[x].1 == lo || nn[x].1 == hi {
                nn[x] = scan(x, &units, &alive);
            } else {
                let c = merge_cost(&units[x], &units[lo], by_layer, turn);
                if c < nn[x].0 || (c == nn[x].0 && lo < nn[x].1) {
                    nn[x] = (c, lo);
                }
            }
        }
    }
    units
        .into_iter()
        .zip(alive)
        .filter(|(_, a)| *a)
        .map(|(u, _)| u)
        .collect()
}

/// Splits `segments` (the budget, in strip segments) over cards with
/// natural counts `nat`: each gets at least 1, the rest in proportion to
/// what it would need beyond 1 (largest remainder, ties by index), never
/// more than its natural count. The sum is <= `segments` when
/// `nat.len() <= segments`.
#[cfg(test)]
pub(crate) fn allocate(nat: &[usize], segments: usize) -> Vec<usize> {
    allocate_min(nat, &vec![1; nat.len()], segments)
}

/// As [`allocate`] with a per-card minimum `min[i]` (<= `nat[i]`) instead
/// of 1; the sum is <= `segments` when the minimums fit.
pub(crate) fn allocate_min(nat: &[usize], min: &[usize], segments: usize) -> Vec<usize> {
    let total: usize = nat.iter().sum();
    if total <= segments {
        return nat.to_vec();
    }
    let k = nat.len();
    let min: Vec<usize> = (0..k).map(|i| min[i].clamp(1, nat[i].max(1))).collect();
    let mut out = min.clone();
    let rem = segments.saturating_sub(min.iter().sum());
    let extra_total: usize = (0..k).map(|i| nat[i] - min[i]).sum();
    if rem == 0 || extra_total == 0 {
        return out;
    }
    let mut frac: Vec<(f64, usize)> = Vec::with_capacity(k);
    let mut used = 0usize;
    for (i, &n) in nat.iter().enumerate() {
        let room = n - min[i];
        let want = room as f64 * rem as f64 / extra_total as f64;
        let f = want.floor() as usize;
        let f = f.min(room);
        out[i] += f;
        used += f;
        frac.push((want - f as f64, i));
    }
    frac.sort_by(|a, b| b.0.partial_cmp(&a.0).unwrap_or(std::cmp::Ordering::Equal).then(a.1.cmp(&b.1)));
    let mut left = rem.saturating_sub(used);
    for &(_, i) in &frac {
        if left == 0 {
            break;
        }
        if out[i] < nat[i] {
            out[i] += 1;
            left -= 1;
        }
    }
    out
}

/// Plans a tier: how many cards to keep for `segments` strip segments
/// (budget / 2) and `max_cards`. Splits the reduction between fewer cards
/// and fewer points per card (cards take two thirds of it, in log terms).
pub(crate) fn plan_cards(nat: &[usize], segments: usize, max_cards: usize, pref: usize) -> usize {
    let n = nat.len();
    let total: usize = nat.iter().sum();
    if n == 0 {
        return 0;
    }
    if total <= segments && n <= max_cards {
        return n;
    }
    let avg = total as f64 / n as f64;
    let ratio = (segments as f64 / total as f64).min(1.0);
    let s_pref = if pref > 0 {
        (pref as f64).min(avg.max(1.0))
    } else {
        (avg * ratio.cbrt()).ceil().clamp(2.0f64.min(avg.max(1.0)), avg.max(1.0))
    };
    let k = (segments as f64 / s_pref).floor() as usize;
    k.clamp(1, n.min(max_cards).min(segments.max(1)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn allocate_respects_budget_and_natural() {
        let nat = [5, 1, 9, 3, 15];
        for budget in 5..40 {
            let a = allocate(&nat, budget);
            assert!(a.iter().sum::<usize>() <= budget.max(5));
            for (x, n) in a.iter().zip(nat) {
                assert!(*x >= 1 && *x <= n);
            }
        }
        assert_eq!(allocate(&nat, 100), nat.to_vec());
    }

    #[test]
    fn refine_keeps_corners() {
        let c: Vec<Point3> = (0..NS)
            .map(|i| if i < 8 { [i as f32, 0.0, 0.0] } else { [7.0, (i - 7) as f32, 0.0] })
            .collect();
        let k = refine(&c, |count, _| count >= 3);
        assert_eq!(k, vec![0, 7, NS - 1]);
    }

    #[test]
    fn merge_to_is_deterministic() {
        let units: Vec<Unit> = (0..20)
            .map(|i| Unit {
                members: vec![i],
                center: (0..NS).map(|s| [(i % 5) as f32 * 0.01, -(s as f32) * 0.01, (i / 5) as f32 * 0.013]).collect(),
                clump: i,
                npts: 10,
                kind: super::super::build::SKind::Other,
                boost: 1.0,
                fixed_w: 0.0,
                side: 0,
            })
            .collect();
        let a = merge_to(units.clone(), 6, false, 0.0);
        let b = merge_to(units, 6, false, 0.0);
        assert_eq!(a.len(), 6);
        let ma: Vec<_> = a.iter().map(|u| u.members.clone()).collect();
        let mb: Vec<_> = b.iter().map(|u| u.members.clone()).collect();
        assert_eq!(ma, mb);
        assert_eq!(ma.iter().map(|m| m.len()).sum::<usize>(), 20);
    }
}
