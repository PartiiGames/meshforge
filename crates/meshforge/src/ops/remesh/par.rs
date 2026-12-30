//! Block-parallel helpers: the block split never depends on the thread
//! count, so results are the same with and without `rayon`. All of them go
//! through one loop over `dyn Fn`: the blocks are few and large, and a copy
//! of rayon's machinery per caller would cost far more bytes than time.

use std::sync::Mutex;

/// Most tasks of one loop at the same time, however many threads there are:
/// each may hold working memory, and the estimate counts this many.
#[cfg(feature = "rayon")]
const AT_ONCE: usize = 8;

/// `f(0) .. f(n - 1)`, one task each with the `rayon` feature.
fn run(n: usize, f: &(dyn Fn(usize) + Sync)) {
    #[cfg(feature = "rayon")]
    {
        use rayon::prelude::*;
        use std::sync::atomic::{AtomicUsize, Ordering};
        let next = AtomicUsize::new(0);
        (0..n.min(AT_ONCE))
            .into_par_iter()
            .with_max_len(1)
            .for_each(|_| loop {
                let i = next.fetch_add(1, Ordering::Relaxed);
                if i >= n {
                    break;
                }
                f(i);
            });
    }
    #[cfg(not(feature = "rayon"))]
    (0..n).for_each(f);
}

/// What `m` holds. (A task that panicked ends the whole call, so no caller
/// sees a poisoned slot.)
fn take<T>(m: &Mutex<Option<T>>) -> Option<T> {
    m.lock().unwrap_or_else(|e| e.into_inner()).take()
}

fn put<T>(m: &Mutex<Option<T>>, v: T) {
    *m.lock().unwrap_or_else(|e| e.into_inner()) = Some(v);
}

/// `(0..n).map(f).collect()`, in parallel.
pub(super) fn map<R: Send>(n: usize, f: impl Fn(usize) -> R + Sync) -> Vec<R> {
    let slots: Vec<Mutex<Option<R>>> = (0..n).map(|_| Mutex::new(None)).collect();
    run(n, &|i| put(&slots[i], f(i)));
    slots.iter().filter_map(take).collect()
}

/// `f(i, block i)` for every block, in parallel.
pub(super) fn each<T: Send>(blocks: Vec<T>, f: impl Fn(usize, T) + Sync) {
    let slots: Vec<_> = blocks.into_iter().map(|b| Mutex::new(Some(b))).collect();
    run(slots.len(), &|i| {
        if let Some(b) = take(&slots[i]) {
            f(i, b);
        }
    });
}

/// Cuts `out` into consecutive blocks ending at `ends` (ascending, the last
/// one `out.len()`).
pub(super) fn split<'a, T>(mut out: &'a mut [T], ends: &[usize]) -> Vec<&'a mut [T]> {
    let mut v = Vec::with_capacity(ends.len());
    let mut at = 0;
    for &e in ends {
        let (a, b) = out.split_at_mut(e - at);
        v.push(a);
        out = b;
        at = e;
    }
    v
}
