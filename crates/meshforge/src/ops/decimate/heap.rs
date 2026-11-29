//! A monotone radix heap (Ahuja, Mehlhorn, Orlin & Tarjan 1990, "Faster
//! algorithms for the shortest path problem") over non-negative `f32` costs.
//!
//! Non-negative IEEE floats order like their bit patterns, so the key is the
//! cost's bits. Bucket `i` holds keys whose highest bit differing from the
//! last popped key is bit `i - 1` (bucket 0: equal to it). Pushes append to a
//! bucket; a pop that finds bucket 0 empty takes the smallest key of the
//! first non-empty bucket as the new minimum and redistributes that bucket
//! into lower ones. Every entry moves down at most 32 times, and buckets are
//! plain vectors, so pushes and pops touch memory sequentially (unlike a
//! binary heap of millions of entries).
//!
//! Monotone: a key below the last popped one is raised to it (decimation
//! costs only grow, and the rare cheaper entry is simply taken next).
//! Entries with equal keys come out last-in, first-out; the order is
//! deterministic.

/// A queued edge collapse: cost bits, end points and a version tag of the
/// end points (stale entries are skipped).
#[derive(Clone, Copy, Debug)]
pub(super) struct Entry {
    pub key: u32,
    pub a: u32,
    pub b: u32,
    pub tag: u32,
    /// For entries carrying a measured cost: the geometry version of the
    /// end points it was measured at.
    pub ver: u32,
}

impl Entry {
    #[inline]
    pub fn cost(&self) -> f64 {
        f32::from_bits(self.key) as f64
    }
}

/// The key of a cost (clamped to `[0, +inf]`, NaN as +inf).
#[inline]
pub(super) fn key_of(cost: f64) -> u32 {
    let c = cost as f32;
    if c.is_nan() {
        f32::INFINITY.to_bits()
    } else if c <= 0.0 {
        0
    } else {
        c.to_bits()
    }
}

pub(super) struct RadixHeap {
    last: u32,
    buckets: [Vec<Entry>; 33],
    len: usize,
}

#[inline]
fn bucket(x: u32) -> usize {
    if x == 0 {
        0
    } else {
        32 - x.leading_zeros() as usize
    }
}

impl RadixHeap {
    pub fn new() -> RadixHeap {
        RadixHeap {
            last: 0,
            buckets: std::array::from_fn(|_| Vec::new()),
            len: 0,
        }
    }

    /// Builds a heap from entries in any order.
    pub fn from_vec(v: Vec<Entry>) -> RadixHeap {
        let mut h = RadixHeap::new();
        let min = v.iter().map(|e| e.key).min().unwrap_or(0);
        h.last = min;
        for e in v {
            h.push(e);
        }
        h
    }

    #[inline]
    pub fn push(&mut self, mut e: Entry) {
        if e.key < self.last {
            e.key = self.last;
        }
        self.buckets[bucket(e.key ^ self.last)].push(e);
        self.len += 1;
    }

    /// Makes bucket 0 non-empty if the heap is not empty.
    fn refill(&mut self) -> bool {
        if !self.buckets[0].is_empty() {
            return true;
        }
        let Some(i) = (1..33).find(|&i| !self.buckets[i].is_empty()) else {
            return false;
        };
        let mut b = std::mem::take(&mut self.buckets[i]);
        self.last = b.iter().map(|e| e.key).min().expect("non-empty");
        for e in b.drain(..) {
            self.buckets[bucket(e.key ^ self.last)].push(e);
        }
        // Keep the allocation for later pushes into this bucket.
        if self.buckets[i].is_empty() {
            self.buckets[i] = b;
        }
        true
    }

    #[inline]
    pub fn pop(&mut self) -> Option<Entry> {
        if !self.refill() {
            return None;
        }
        self.len -= 1;
        self.buckets[0].pop()
    }

    /// The smallest queued cost (`+inf` when empty).
    #[inline]
    pub fn peek_cost(&mut self) -> f64 {
        if self.refill() {
            f32::from_bits(self.last) as f64
        } else {
            f64::INFINITY
        }
    }

    #[allow(dead_code)]
    pub fn len(&self) -> usize {
        self.len
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pops_in_order() {
        let mut s = 7u32;
        let mut costs = Vec::new();
        let mut v = Vec::new();
        for i in 0..2000u32 {
            s ^= s << 13;
            s ^= s >> 17;
            s ^= s << 5;
            let c = (s % 100_000) as f64 * 1e-7;
            costs.push(c as f32);
            v.push(Entry {
                key: key_of(c),
                a: i,
                b: 0,
                tag: 0,
                ver: 0,
            });
        }
        let mut h = RadixHeap::from_vec(v);
        costs.sort_by(f32::total_cmp);
        let mut got = Vec::new();
        while let Some(e) = h.pop() {
            got.push(f32::from_bits(e.key));
        }
        assert_eq!(got, costs);
    }

    #[test]
    fn interleaved_pushes_and_monotone_clamp() {
        let mut h = RadixHeap::new();
        for (i, c) in [5.0, 1.0, 3.0].into_iter().enumerate() {
            h.push(Entry {
                key: key_of(c),
                a: i as u32,
                b: 0,
                tag: 0,
                ver: 0,
            });
        }
        assert_eq!(h.peek_cost(), 1.0);
        assert_eq!(h.pop().unwrap().a, 1);
        // Below the last popped key: clamped, comes out next.
        h.push(Entry {
            key: key_of(0.5),
            a: 9,
            b: 0,
            tag: 0,
            ver: 0,
        });
        let e = h.pop().unwrap();
        assert_eq!((e.a, e.cost()), (9, 1.0));
        h.push(Entry {
            key: key_of(4.0),
            a: 7,
            b: 0,
            tag: 0,
            ver: 0,
        });
        let order: Vec<u32> = std::iter::from_fn(|| h.pop().map(|e| e.a)).collect();
        assert_eq!(order, vec![2, 7, 0]);
        assert_eq!(h.len(), 0);
        assert_eq!(h.peek_cost(), f64::INFINITY);
    }
}
