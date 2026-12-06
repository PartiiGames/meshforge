//! A static 3D k-d tree over points for k-nearest queries (deterministic:
//! ties break by point index).

use super::dist2;
use crate::math::Point3;

/// Most neighbours one query returns.
pub(crate) const MAX_K: usize = 32;

pub(crate) struct KdTree {
    /// Points in tree order (implicit balanced tree: the median of a range
    /// is its node, the halves its children).
    pts: Vec<Point3>,
    /// Original index of each point in tree order.
    ids: Vec<u32>,
    /// Split axis of each node (by tree position).
    axis: Vec<u8>,
}

impl KdTree {
    /// Builds the tree over `points` with their original ids.
    pub(crate) fn new(points: &[Point3], ids: &[u32]) -> KdTree {
        let mut items: Vec<(Point3, u32)> = points.iter().copied().zip(ids.iter().copied()).collect();
        let mut axis = vec![0u8; items.len()];
        build(&mut items, &mut axis, 0);
        KdTree {
            pts: items.iter().map(|x| x.0).collect(),
            ids: items.iter().map(|x| x.1).collect(),
            axis,
        }
    }

    /// The `k` nearest points to `q` as `(squared distance, id)`, nearest
    /// first, into `out` (cleared first). `k` is clamped to [`MAX_K`].
    pub(crate) fn nearest(&self, q: Point3, k: usize, out: &mut Nearest) {
        out.len = 0;
        let k = k.min(MAX_K).min(self.pts.len());
        if k == 0 {
            return;
        }
        self.search(0, self.pts.len(), q, k, out);
    }

    fn search(&self, lo: usize, hi: usize, q: Point3, k: usize, out: &mut Nearest) {
        if lo >= hi {
            return;
        }
        let mid = lo + (hi - lo) / 2;
        let p = self.pts[mid];
        let d = dist2(p, q);
        insert(out, k, (d, self.ids[mid]));
        if hi - lo == 1 {
            return;
        }
        let ax = self.axis[mid] as usize;
        let diff = q[ax] - p[ax];
        let (first, second) = if diff < 0.0 {
            ((lo, mid), (mid + 1, hi))
        } else {
            ((mid + 1, hi), (lo, mid))
        };
        self.search(first.0, first.1, q, k, out);
        if out.len < k || diff * diff <= out.items[out.len - 1].0 {
            self.search(second.0, second.1, q, k, out);
        }
    }
}

/// Up to [`MAX_K`] neighbours, nearest first (no heap allocation).
#[derive(Clone, Copy)]
pub(crate) struct Nearest {
    items: [(f32, u32); MAX_K],
    len: usize,
}

impl Default for Nearest {
    fn default() -> Self {
        Nearest {
            items: [(0.0, 0); MAX_K],
            len: 0,
        }
    }
}

impl std::ops::Deref for Nearest {
    type Target = [(f32, u32)];
    fn deref(&self) -> &[(f32, u32)] {
        &self.items[..self.len]
    }
}

/// Inserts into the sorted bounded list (by distance, then id).
#[inline]
fn insert(out: &mut Nearest, k: usize, item: (f32, u32)) {
    let less = |a: &(f32, u32), b: &(f32, u32)| a.0 < b.0 || (a.0 == b.0 && a.1 < b.1);
    if out.len == k {
        if !less(&item, &out.items[k - 1]) {
            return;
        }
        out.len -= 1;
    }
    let at = out.items[..out.len].partition_point(|x| less(x, &item));
    out.items.copy_within(at..out.len, at + 1);
    out.items[at] = item;
    out.len += 1;
}

fn build(items: &mut [(Point3, u32)], axis: &mut [u8], depth: usize) {
    let n = items.len();
    if n <= 1 {
        if n == 1 {
            axis[0] = 0;
        }
        return;
    }
    // Split along the widest extent.
    let mut lo = [f32::INFINITY; 3];
    let mut hi = [f32::NEG_INFINITY; 3];
    for (p, _) in items.iter() {
        for k in 0..3 {
            lo[k] = lo[k].min(p[k]);
            hi[k] = hi[k].max(p[k]);
        }
    }
    let ax = (0..3)
        .max_by(|&a, &b| (hi[a] - lo[a]).total_cmp(&(hi[b] - lo[b])).then(b.cmp(&a)))
        .unwrap_or(depth % 3);
    let mid = n / 2;
    items.select_nth_unstable_by(mid, |a, b| a.0[ax].total_cmp(&b.0[ax]).then(a.1.cmp(&b.1)));
    axis[mid] = ax as u8;
    let (l, r) = items.split_at_mut(mid);
    let (al, ar) = axis.split_at_mut(mid);
    build(l, al, depth + 1);
    build(&mut r[1..], &mut ar[1..], depth + 1);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn matches_brute_force() {
        let pts: Vec<Point3> = (0..500)
            .map(|i| {
                let f = |s| super::super::rand01(9, i, s) * 2.0 - 1.0;
                [f(0), f(1), f(2)]
            })
            .collect();
        let ids: Vec<u32> = (0..500).collect();
        let t = KdTree::new(&pts, &ids);
        let mut out = Nearest::default();
        for qi in 0..50u64 {
            let q = [super::super::rand01(3, qi, 0), 0.1, -0.2];
            t.nearest(q, 7, &mut out);
            let mut bf: Vec<(f32, u32)> = pts.iter().enumerate().map(|(i, &p)| (dist2(p, q), i as u32)).collect();
            bf.sort_by(|a, b| a.0.total_cmp(&b.0).then(a.1.cmp(&b.1)));
            assert_eq!(out.to_vec(), bf[..7].to_vec());
        }
    }
}
