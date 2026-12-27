//! Block-parallel helpers: the block split never depends on the thread
//! count, so results are the same with and without `rayon`.

/// `(0..n).map(f).collect()`, one task per item with the `rayon` feature.
pub(super) fn map<R: Send>(n: usize, f: impl Fn(usize) -> R + Sync + Send) -> Vec<R> {
    #[cfg(feature = "rayon")]
    {
        use rayon::prelude::*;
        (0..n).into_par_iter().with_max_len(1).map(f).collect()
    }
    #[cfg(not(feature = "rayon"))]
    (0..n).map(f).collect()
}

/// `f(i, block i)` for every block, in parallel with `rayon`.
pub(super) fn each<T: Send>(blocks: Vec<T>, f: impl Fn(usize, T) + Sync + Send) {
    #[cfg(feature = "rayon")]
    {
        use rayon::prelude::*;
        blocks
            .into_par_iter()
            .enumerate()
            .with_max_len(1)
            .for_each(|(i, b)| f(i, b));
    }
    #[cfg(not(feature = "rayon"))]
    for (i, b) in blocks.into_iter().enumerate() {
        f(i, b);
    }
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

/// Runs three closures, in parallel with `rayon`.
pub(super) fn join3<A: Send, B: Send, C: Send>(
    a: impl FnOnce() -> A + Send,
    b: impl FnOnce() -> B + Send,
    c: impl FnOnce() -> C + Send,
) -> (A, B, C) {
    #[cfg(feature = "rayon")]
    {
        let (x, (y, z)) = rayon::join(a, || rayon::join(b, c));
        (x, y, z)
    }
    #[cfg(not(feature = "rayon"))]
    (a(), b(), c())
}
