//! Sparse Cholesky (LLᵀ / LLᴴ) of the chart systems: a fill-reducing
//! ordering, the symbolic analysis and a supernodal numeric factor, all in
//! plain scalar Rust in a fixed order. The factor (and so every layout built
//! on it) is bit-identical on every target and for any thread count: no
//! fused multiply-add, no kernels chosen by CPU features, no parallel
//! reductions.
//!
//! Written from the textbook methods, not from any library's code:
//!
//! * ordering: nested dissection by BFS level structures (A. George,
//!   "Nested dissection of a regular finite element mesh", SIAM J. Numer.
//!   Anal. 10, 1973; A. George and J. W. H. Liu, *Computer Solution of Large
//!   Sparse Positive Definite Systems*, 1981, ch. 8): each part is split at
//!   the median level of a BFS from a pseudo-peripheral node, the level
//!   being the separator, ordered after both halves;
//! * symbolic: elimination tree with path compression, postorder, and the
//!   pattern of `L` row by row from row subtrees (J. W. H. Liu, "The role of
//!   elimination trees in sparse factorization", SIAM J. Matrix Anal. Appl.
//!   11, 1990; T. A. Davis, *Direct Methods for Sparse Linear Systems*,
//!   SIAM 2006, ch. 4); fundamental supernodes (consecutive columns, each the
//!   only child of the next, with nested patterns);
//! * numeric: left-looking supernodal factorization (E. Ng and B. W. Peyton,
//!   "Block sparse Cholesky algorithms on advanced uniprocessor computers",
//!   SIAM J. Sci. Comput. 14, 1993): each supernode gathers its matrix
//!   entries, subtracts the updates of the descendant supernodes that reach
//!   it (kept in linked lists, one per supernode), then factors its dense
//!   panel.

use super::solve::Scalar;

const NONE: u32 = u32::MAX;

/// Parts of at most this many unknowns end the nested dissection (kept in
/// BFS order).
const ND_LEAF: usize = 32;

/// Supernodes of up to this many columns are merged whatever the zeros.
const RELAX_ALWAYS: usize = 4;

/// The symbolic factor: ordering, supernodes and the gather map of `A`.
pub(crate) struct Symbolic {
    n: usize,
    /// `perm[k]`: the original unknown eliminated `k`-th.
    perm: Vec<u32>,
    /// Columns `first[s]..first[s + 1]` form supernode `s`.
    first: Vec<u32>,
    /// Supernode of each (permuted) column.
    sn_of: Vec<u32>,
    /// `rows[rows_ptr[s]..rows_ptr[s + 1]]`: the sorted row pattern of
    /// supernode `s` (its own columns first).
    rows_ptr: Vec<u32>,
    rows: Vec<u32>,
    /// Supernode `s`'s values: the column-major `nrows x ncols` panel at
    /// `val_ptr[s]`.
    val_ptr: Vec<usize>,
    /// Per permuted column `j`, the entries of `A` that land in it
    /// (`a_ptr[j]..a_ptr[j + 1]`): `a_src` = value index `<< 1 | conj`,
    /// `a_row` = permuted row (`>= j`).
    a_ptr: Vec<u32>,
    a_src: Vec<u32>,
    a_row: Vec<u32>,
}

impl Symbolic {
    /// Number of stored values of the factor.
    pub(crate) fn len_val(&self) -> usize {
        self.val_ptr[self.val_ptr.len() - 1]
    }

    fn ns(&self) -> usize {
        self.first.len() - 1
    }

    fn cols(&self, s: usize) -> (usize, usize) {
        (self.first[s] as usize, self.first[s + 1] as usize)
    }

    fn rows_of(&self, s: usize) -> &[u32] {
        &self.rows[self.rows_ptr[s] as usize..self.rows_ptr[s + 1] as usize]
    }
}

/// Neighbours of `v` in the full CSC pattern (diagonal included).
#[inline]
fn adj<'a>(col_ptr: &[u32], row_idx: &'a [u32], v: usize) -> &'a [u32] {
    &row_idx[col_ptr[v] as usize..col_ptr[v + 1] as usize]
}

/// Nested-dissection order of the pattern: `out[k]` is the `k`-th
/// eliminated unknown.
pub(crate) fn nd_order(n: usize, col_ptr: &[u32], row_idx: &[u32], leaf: usize) -> Vec<u32> {
    // Split(nodes, part id, start): `start` a peripheral node of the part
    // (the far end of its parent's BFS), or NONE to search for one.
    enum Work {
        Split(Vec<u32>, u32, u32),
        Emit(Vec<u32>),
    }
    let mut out: Vec<u32> = Vec::with_capacity(n);
    // part[v]: the part v belongs to (NONE once it is in a separator).
    let mut part = vec![0u32; n];
    let mut level = vec![NONE; n];
    let mut next_part = 1u32;
    let mut queue: Vec<u32> = Vec::new();
    // BFS inside part `pid` from `s`; `queue` ends in BFS order.
    let bfs = |s: u32, pid: u32, part: &[u32], level: &mut [u32], queue: &mut Vec<u32>| {
        queue.clear();
        level[s as usize] = 0;
        queue.push(s);
        let mut h = 0;
        while h < queue.len() {
            let v = queue[h] as usize;
            h += 1;
            for &w in adj(col_ptr, row_idx, v) {
                let wi = w as usize;
                if part[wi] == pid && level[wi] == NONE {
                    level[wi] = level[v] + 1;
                    queue.push(w);
                }
            }
        }
    };
    let mut stack = vec![Work::Split((0..n as u32).collect(), 0, NONE)];
    while let Some(w) = stack.pop() {
        let (nodes, pid, start) = match w {
            Work::Emit(v) => {
                out.extend_from_slice(&v);
                continue;
            }
            Work::Split(v, pid, start) => (v, pid, start),
        };
        if nodes.len() <= leaf {
            out.extend_from_slice(&nodes);
            continue;
        }
        // Pseudo-peripheral start: the given one, else the last node of a
        // BFS from the first node.
        let far = if start != NONE {
            start
        } else {
            bfs(nodes[0], pid, &part, &mut level, &mut queue);
            let far = queue[queue.len() - 1];
            for &v in &queue {
                level[v as usize] = NONE;
            }
            far
        };
        bfs(far, pid, &part, &mut level, &mut queue);
        let comp = std::mem::take(&mut queue);
        let (a, b) = (next_part, next_part + 1);
        next_part += 2;
        if comp.len() < nodes.len() {
            // Disconnected: the reached component, then the rest.
            for &v in &comp {
                level[v as usize] = NONE;
                part[v as usize] = a;
            }
            let rest: Vec<u32> = nodes
                .iter()
                .copied()
                .filter(|&v| part[v as usize] != a)
                .collect();
            for &v in &rest {
                part[v as usize] = b;
            }
            stack.push(Work::Split(rest, b, NONE));
            stack.push(Work::Split(comp, a, far));
            continue;
        }
        let maxl = level[comp[comp.len() - 1] as usize];
        let m = level[comp[comp.len() / 2] as usize].clamp(1, maxl.max(1));
        let (mut va, mut vb, mut sep) = (Vec::new(), Vec::new(), Vec::new());
        for &v in &comp {
            let l = level[v as usize];
            level[v as usize] = NONE;
            if l < m {
                part[v as usize] = a;
                va.push(v);
            } else if l > m {
                part[v as usize] = b;
                vb.push(v);
            } else {
                part[v as usize] = NONE;
                sep.push(v);
            }
        }
        // The halves' far ends: the BFS start, and its last node.
        let end = if vb.is_empty() { NONE } else { comp[comp.len() - 1] };
        queue = comp;
        stack.push(Work::Emit(sep));
        stack.push(Work::Split(vb, b, end));
        stack.push(Work::Split(va, a, far));
    }
    out
}

/// Approximate minimum degree order (faer's AMD: integer code, the same
/// on every target): `out[k]` is the `k`-th eliminated unknown.
fn amd_order(n: usize, col_ptr: &[u32], row_idx: &[u32]) -> Option<Vec<u32>> {
    use faer::dyn_stack::{MemBuffer, MemStack};
    use faer::sparse::linalg::amd;
    use faer::sparse::SymbolicSparseColMatRef;
    let a = SymbolicSparseColMatRef::new_checked(n, n, col_ptr, None, row_idx);
    let mut perm = vec![0u32; n];
    let mut inv = vec![0u32; n];
    let mut mem = MemBuffer::try_new(amd::order_scratch::<u32>(n, row_idx.len())).ok()?;
    amd::order(
        &mut perm,
        &mut inv,
        a,
        amd::Control::default(),
        MemStack::new(&mut mem),
    )
    .ok()?;
    Some(perm)
}

/// Elimination tree of the pattern under `perm` (`iperm` its inverse):
/// `parent[k]` in permuted numbering, `NONE` for roots.
fn etree(n: usize, col_ptr: &[u32], row_idx: &[u32], perm: &[u32], iperm: &[u32]) -> Vec<u32> {
    let mut parent = vec![NONE; n];
    // Path-compressed ancestor links.
    let mut anc = vec![NONE; n];
    for k in 0..n {
        for &v in adj(col_ptr, row_idx, perm[k] as usize) {
            let mut i = iperm[v as usize];
            while i != NONE && (i as usize) < k {
                let up = anc[i as usize];
                anc[i as usize] = k as u32;
                if up == NONE {
                    parent[i as usize] = k as u32;
                }
                i = up;
            }
        }
    }
    parent
}

/// Calls `f` on every column `x < k` with `L[k][x] != 0` (the row subtree
/// of row `k`), marking with `k`.
#[allow(clippy::too_many_arguments)]
#[inline]
fn row_reach(
    col_ptr: &[u32],
    row_idx: &[u32],
    perm: &[u32],
    iperm: &[u32],
    parent: &[u32],
    k: usize,
    mark: &mut [u32],
    mut f: impl FnMut(usize),
) {
    mark[k] = k as u32;
    for &v in adj(col_ptr, row_idx, perm[k] as usize) {
        let mut x = iperm[v as usize] as usize;
        if x >= k {
            continue;
        }
        while mark[x] != k as u32 {
            mark[x] = k as u32;
            f(x);
            x = parent[x] as usize;
        }
    }
}

/// Postorder of a forest (`parent` links): children in increasing order,
/// roots in increasing order. `post[k]` is the `k`-th node.
fn postorder(parent: &[u32]) -> Vec<u32> {
    let n = parent.len();
    // Children lists, increasing (built from the highest child down).
    let mut head = vec![NONE; n];
    let mut next = vec![NONE; n];
    for j in (0..n).rev() {
        let p = parent[j];
        if p != NONE {
            next[j] = head[p as usize];
            head[p as usize] = j as u32;
        }
    }
    let mut post = Vec::with_capacity(n);
    let mut stack: Vec<u32> = Vec::new();
    for r in 0..n {
        if parent[r] != NONE {
            continue;
        }
        stack.push(r as u32);
        while let Some(&top) = stack.last() {
            let c = head[top as usize];
            if c == NONE {
                stack.pop();
                post.push(top);
            } else {
                head[top as usize] = next[c as usize];
                stack.push(c);
            }
        }
    }
    post
}

/// Symbolic analysis of the full symmetric CSC pattern (`n x n`, sorted
/// rows, diagonal in every column). `None` if the sizes overflow.
pub(crate) fn analyse(n: usize, col_ptr: &[u32], row_idx: &[u32]) -> Option<Symbolic> {
    analyse_with(n, col_ptr, row_idx, &Tune::DEFAULT)
}

/// The analysis' tuning: nested-dissection leaf size and supernode
/// relaxation (`relax`: (columns up to, zero fraction up to), in order).
#[derive(Clone, Debug)]
pub(crate) struct Tune {
    pub leaf: usize,
    pub always: usize,
    pub relax: [(usize, f64); 3],
}

impl Tune {
    pub(crate) const DEFAULT: Tune = Tune {
        leaf: ND_LEAF,
        always: RELAX_ALWAYS,
        relax: [(16, 0.8), (48, 0.1), (usize::MAX, 0.05)],
    };
}

/// [`analyse`] with explicit tuning.
pub(crate) fn analyse_with(
    n: usize,
    col_ptr: &[u32],
    row_idx: &[u32],
    tune: &Tune,
) -> Option<Symbolic> {
    // Ordering, then its elimination tree's postorder (same fill, columns of
    // a subtree contiguous: supernodes are runs of columns).
    let nd = if tune.leaf == 0 {
        amd_order(n, col_ptr, row_idx)?
    } else {
        nd_order(n, col_ptr, row_idx, tune.leaf)
    };
    let mut inv = vec![0u32; n];
    for (k, &v) in nd.iter().enumerate() {
        inv[v as usize] = k as u32;
    }
    let parent0 = etree(n, col_ptr, row_idx, &nd, &inv);
    let post = postorder(&parent0);
    let perm: Vec<u32> = post.iter().map(|&k| nd[k as usize]).collect();
    let mut iperm = vec![0u32; n];
    for (k, &v) in perm.iter().enumerate() {
        iperm[v as usize] = k as u32;
    }
    let parent = etree(n, col_ptr, row_idx, &perm, &iperm);

    // Pattern of L by rows (row subtrees), twice: counts, then the column
    // lists (each column's rows come out increasing).
    let mut mark = vec![NONE; n];
    let mut cnt = vec![0u32; n];
    for k in 0..n {
        row_reach(
            col_ptr,
            row_idx,
            &perm,
            &iperm,
            &parent,
            k,
            &mut mark,
            |x| cnt[x] += 1,
        );
    }
    let mut cptr = vec![0usize; n + 1];
    for j in 0..n {
        cptr[j + 1] = cptr[j] + cnt[j] as usize;
    }
    let mut crow = vec![0u32; cptr[n]];
    let mut fill = cptr.clone();
    mark.iter_mut().for_each(|m| *m = NONE);
    for k in 0..n {
        row_reach(
            col_ptr,
            row_idx,
            &perm,
            &iperm,
            &parent,
            k,
            &mut mark,
            |x| {
                crow[fill[x]] = k as u32;
                fill[x] += 1;
            },
        );
    }
    drop(fill);

    // Fundamental supernodes: runs of columns, each the only child of the
    // next, with nested patterns.
    let mut nchild = vec![0u32; n];
    for &p in &parent {
        if p != NONE {
            nchild[p as usize] += 1;
        }
    }
    let mut fund: Vec<u32> = Vec::new();
    for j in 0..n {
        let joins =
            j > 0 && parent[j - 1] == j as u32 && cnt[j - 1] == cnt[j] + 1 && nchild[j] == 1;
        if !joins {
            fund.push(j as u32);
        }
    }
    fund.push(n as u32);
    // Relaxed supernodes: a run is merged into the next fundamental
    // supernode when that one starts at its parent column, if the stored
    // zeros stay few (small panels run faster than many tiny ones).
    let mut first: Vec<u32> = vec![0];
    let mut true_nz = 0usize;
    for t in 0..fund.len() - 1 {
        let (a, e) = (fund[t] as usize, fund[t + 1] as usize);
        let nz_t: usize = (a..e).map(|j| 1 + cnt[j] as usize).sum();
        let f = *first.last().unwrap() as usize;
        if f < a {
            // Candidate: the open group f..a merged with a..e.
            let joins = parent[a - 1] == a as u32 && {
                let nc = e - f;
                let nr = (a - f) + 1 + cnt[a] as usize;
                let stored = nc * nr - nc * (nc - 1) / 2;
                let z = stored - (true_nz + nz_t);
                let frac = z as f64 / stored as f64;
                nc <= tune.always || tune.relax.iter().any(|&(c, z)| nc <= c && frac <= z)
            };
            if joins {
                true_nz += nz_t;
                continue;
            }
            first.push(a as u32);
        }
        true_nz = nz_t;
    }
    first.push(n as u32);
    first.dedup();
    let ns = first.len() - 1;
    let mut sn_of = vec![0u32; n];
    let mut rows_ptr = vec![0u32; ns + 1];
    let mut val_ptr = vec![0usize; ns + 1];
    let mut rows: Vec<u32> = Vec::new();
    for s in 0..ns {
        let (f, e) = (first[s] as usize, first[s + 1] as usize);
        for c in sn_of.iter_mut().take(e).skip(f) {
            *c = s as u32;
        }
        // Its columns, then the last column's rows below (they hold every
        // other column's rows past the supernode: nested patterns).
        rows.extend(f as u32..e as u32);
        rows.extend_from_slice(&crow[cptr[e - 1]..cptr[e]]);
        let nr = (e - f) + cnt[e - 1] as usize;
        rows_ptr[s + 1] = u32::try_from(rows.len()).ok()?;
        val_ptr[s + 1] = val_ptr[s].checked_add(nr.checked_mul(e - f)?)?;
    }

    // Gather map of A's lower triangle into the permuted lower triangle.
    let mut acnt = vec![0u32; n + 1];
    let target = |c: usize, r: usize| -> (usize, usize, bool) {
        let (a, b) = (iperm[r] as usize, iperm[c] as usize);
        if a >= b {
            (b, a, false)
        } else {
            (a, b, true)
        }
    };
    for c in 0..n {
        for &r in adj(col_ptr, row_idx, c) {
            if r as usize >= c {
                acnt[target(c, r as usize).0 + 1] += 1;
            }
        }
    }
    for j in 0..n {
        acnt[j + 1] += acnt[j];
    }
    let total = acnt[n] as usize;
    let mut a_src = vec![0u32; total];
    let mut a_row = vec![0u32; total];
    let mut afill: Vec<u32> = acnt[..n].to_vec();
    for c in 0..n {
        let s = col_ptr[c] as usize;
        for (o, &r) in adj(col_ptr, row_idx, c).iter().enumerate() {
            if (r as usize) < c {
                continue;
            }
            let (col, row, conj) = target(c, r as usize);
            let q = afill[col] as usize;
            afill[col] += 1;
            let p = u32::try_from(s + o).ok()?;
            if p > u32::MAX >> 1 {
                return None;
            }
            a_src[q] = p << 1 | conj as u32;
            a_row[q] = row as u32;
        }
    }
    Some(Symbolic {
        n,
        perm,
        first,
        sn_of,
        rows_ptr,
        rows,
        val_ptr,
        a_ptr: acnt,
        a_src,
        a_row,
    })
}

/// Numeric factor of the matrix with these values (indexed like the CSC
/// pattern given to [`analyse`]; only the lower triangle is read: entry
/// `(i, j)`, `i >= j`, holds `A[i][j]`). `None` on a pivot that is not
/// positive and finite (not positive definite, or NaN / infinite input).
pub(crate) fn factor<T: Scalar>(sym: &Symbolic, values: &[T]) -> Option<Vec<T>> {
    let n = sym.n;
    let ns = sym.ns();
    let mut l = vec![T::zero_(); sym.len_val()];
    let mut map = vec![0u32; n];
    // Descendants waiting to update each supernode (linked lists), and
    // where each one's next block of rows starts.
    let mut head = vec![NONE; ns];
    let mut next = vec![NONE; ns];
    let mut pos = vec![0u32; ns];
    let mut upd: Vec<T> = Vec::new();
    let mut rel: Vec<u32> = Vec::new();
    for s in 0..ns {
        let (f, e) = sym.cols(s);
        let nc = e - f;
        let rs = sym.rows_of(s);
        let nr = rs.len();
        let base = sym.val_ptr[s];
        for (i, &r) in rs.iter().enumerate() {
            map[r as usize] = i as u32;
        }
        let (done, rest) = l.split_at_mut(base);
        let blk = &mut rest[..nr * nc];
        // Gather A.
        for j in f..e {
            let col = (j - f) * nr;
            for q in sym.a_ptr[j] as usize..sym.a_ptr[j + 1] as usize {
                let src = sym.a_src[q];
                let v = values[(src >> 1) as usize];
                blk[col + map[sym.a_row[q] as usize] as usize] =
                    if src & 1 == 1 { v.conj_() } else { v };
            }
        }
        // Updates of the descendants that reach these columns.
        let mut k = head[s];
        head[s] = NONE;
        while k != NONE {
            let ku = k as usize;
            let k_next = next[ku];
            let (kf, ke) = sym.cols(ku);
            let knc = ke - kf;
            let krs = sym.rows_of(ku);
            let knr = krs.len();
            let kb = sym.val_ptr[ku];
            let p1 = pos[ku] as usize;
            let mut p2 = p1;
            while p2 < knr && (krs[p2] as usize) < e {
                p2 += 1;
            }
            let m = knr - p1;
            let m1 = p2 - p1;
            // upd[jj * m + i] = sum over K's columns of L[p1+i] * conj(L[p1+jj]),
            // lower part (i >= jj) only.
            upd.clear();
            upd.resize(m * m1, T::zero_());
            for jj in 0..m1 {
                let out = &mut upd[jj * m + jj..(jj + 1) * m];
                for c in 0..knc {
                    let colv = &done[kb + c * knr + p1..kb + (c + 1) * knr];
                    let w = colv[jj].conj_();
                    for (o, &x) in out.iter_mut().zip(&colv[jj..]) {
                        *o = o.add_(x.mul_(w));
                    }
                }
            }
            // Local rows of K's rows in this panel.
            rel.clear();
            rel.extend(krs[p1..].iter().map(|&r| map[r as usize]));
            for jj in 0..m1 {
                let dst = &mut blk[(krs[p1 + jj] as usize - f) * nr..];
                for (&t, &u) in rel[jj..].iter().zip(&upd[jj * m + jj..(jj + 1) * m]) {
                    dst[t as usize] = dst[t as usize].sub_(u);
                }
            }
            pos[ku] = p2 as u32;
            if p2 < knr {
                let t = sym.sn_of[krs[p2] as usize] as usize;
                next[ku] = head[t];
                head[t] = k;
            }
            k = k_next;
        }
        // Dense panel: LLᴴ of the diagonal block, the rows below scaled.
        for j in 0..nc {
            let d = blk[j * nr + j].re();
            if !(d > 0.0 && d.is_finite()) {
                return None;
            }
            let ljj = d.sqrt();
            let inv = 1.0 / ljj;
            blk[j * nr + j] = T::from_re(ljj);
            for x in &mut blk[j * nr + j + 1..(j + 1) * nr] {
                *x = x.scale_(inv);
            }
            let (left, right) = blk.split_at_mut((j + 1) * nr);
            let cj = &left[j * nr..];
            for k2 in j + 1..nc {
                let w = cj[k2].conj_();
                let ck = &mut right[(k2 - j - 1) * nr + k2..(k2 - j) * nr];
                for (c, &x) in ck.iter_mut().zip(&cj[k2..]) {
                    *c = c.sub_(x.mul_(w));
                }
            }
        }
        if nr > nc {
            pos[s] = nc as u32;
            let t = sym.sn_of[rs[nc] as usize] as usize;
            next[s] = head[t];
            head[t] = s as u32;
        }
    }
    Some(l)
}

/// Solves `A x = b` in place for the `ncols` column-major right-hand sides
/// in `rhs` (`n x ncols`), with `y` as scratch.
pub(crate) fn solve<T: Scalar>(
    sym: &Symbolic,
    l: &[T],
    rhs: &mut [T],
    ncols: usize,
    y: &mut Vec<T>,
) {
    let n = sym.n;
    assert_eq!(rhs.len(), n * ncols);
    y.clear();
    y.resize(n, T::zero_());
    for col in rhs.chunks_mut(n.max(1)).take(ncols) {
        for k in 0..n {
            y[k] = col[sym.perm[k] as usize];
        }
        // L y = b.
        for s in 0..sym.ns() {
            let (f, e) = sym.cols(s);
            let rs = sym.rows_of(s);
            let nr = rs.len();
            let b = sym.val_ptr[s];
            for jj in 0..e - f {
                let cl = &l[b + jj * nr..b + (jj + 1) * nr];
                let yj = y[f + jj].scale_(1.0 / cl[jj].re());
                y[f + jj] = yj;
                for i in jj + 1..nr {
                    let r = rs[i] as usize;
                    y[r] = y[r].sub_(cl[i].mul_(yj));
                }
            }
        }
        // Lᴴ x = y.
        for s in (0..sym.ns()).rev() {
            let (f, e) = sym.cols(s);
            let rs = sym.rows_of(s);
            let nr = rs.len();
            let b = sym.val_ptr[s];
            for jj in (0..e - f).rev() {
                let cl = &l[b + jj * nr..b + (jj + 1) * nr];
                let mut v = y[f + jj];
                for i in jj + 1..nr {
                    v = v.sub_(cl[i].conj_().mul_(y[rs[i] as usize]));
                }
                y[f + jj] = v.scale_(1.0 / cl[jj].re());
            }
        }
        for k in 0..n {
            col[sym.perm[k] as usize] = y[k];
        }
    }
}

impl Symbolic {
    pub(crate) fn zz_info(&self) -> String {
        let ns = self.ns();
        let big = (0..ns)
            .filter(|&s| self.cols(s).1 - self.cols(s).0 >= 4)
            .count();
        format!("nnzL {} supernodes {ns} (>=4 cols: {big})", self.len_val())
    }
}
