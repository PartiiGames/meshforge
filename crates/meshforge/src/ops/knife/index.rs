//! Finding near segments fast: grid cells along them.

use super::poly::{sub2, P2};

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

/// Segments by the cells they run through.
pub(super) struct Segments {
    cells: Cells,
    pad: f64,
    ids: Vec<Vec<u32>>,
}

impl Segments {
    pub(super) fn new(n: usize, seg: impl Fn(usize) -> (P2, P2), pad: f64) -> Segments {
        let (cells, count) = Cells::fit(n, &seg, pad);
        let mut ids: Vec<Vec<u32>> = (count[1..].iter())
            .map(|&c| Vec::with_capacity(c as usize))
            .collect();
        for i in 0..n {
            let (a, b) = seg(i);
            cells.walk(a, b, pad, |c| ids[c].push(i as u32));
        }
        Segments { cells, pad, ids }
    }

    /// Calls `f` with every segment within `pad` of `a-b`, and others, some
    /// more than once.
    pub(super) fn along(&self, a: P2, b: P2, mut f: impl FnMut(u32)) {
        self.cells.walk(a, b, self.pad, |c| {
            self.ids[c].iter().for_each(|&i| f(i));
        });
    }
}
