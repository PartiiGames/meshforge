//! Top-down strand clustering: a binary tree whose cuts are the clumps of
//! every level of detail.

use std::cmp::Ordering;
use std::collections::BinaryHeap;

/// Width of a feature row: `FEATURE_SAMPLES` points.
pub(crate) const D: usize = super::FEATURE_SAMPLES * 3;

/// One strand's clustering features.
pub(crate) type Row = [f32; D];

/// One tree node.
pub(crate) struct Node {
    /// Members (strand indices into the feature table), sorted.
    pub members: Vec<u32>,
    /// Split step that made the node (0 for the root).
    pub born: u32,
    /// Split step that split it (`u32::MAX`: still a leaf).
    pub split: u32,
    /// Split nodes: the bisecting hyperplane (`dot(x, w) < thr`: first
    /// child) and the two children.
    pub plane: Option<(Row, f64, [u32; 2])>,
}

/// The clustering tree.
pub(crate) struct Tree {
    pub nodes: Vec<Node>,
}

impl Tree {
    /// Leaves of the cut with `k` clumps (or fewer, when the tree could
    /// not split further), in node order.
    pub fn cut(&self, k: u32) -> Vec<u32> {
        let j = k.saturating_sub(1);
        (0..self.nodes.len() as u32)
            .filter(|&i| {
                let n = &self.nodes[i as usize];
                n.born <= j && n.split > j
            })
            .collect()
    }
}

struct Pending {
    sse: f64,
    node: u32,
}

impl PartialEq for Pending {
    fn eq(&self, o: &Self) -> bool {
        self.cmp(o) == Ordering::Equal
    }
}
impl Eq for Pending {}
impl PartialOrd for Pending {
    fn partial_cmp(&self, o: &Self) -> Option<Ordering> {
        Some(self.cmp(o))
    }
}
impl Ord for Pending {
    fn cmp(&self, o: &Self) -> Ordering {
        // Largest error first; ties: the older node first.
        self.sse
            .total_cmp(&o.sse)
            .then_with(|| o.node.cmp(&self.node))
    }
}

/// Members per chunk of a reduction. Fixed (not tied to the thread count),
/// so sums add up in the same order with or without threads.
const CHUNK: usize = 1024;

/// Below this many members a node is split on one thread.
const PAR_MIN: usize = 4 * CHUNK;

/// Maps each chunk of `members` to a partial result and folds the partials
/// in chunk order.
fn chunked<T: Send>(members: &[u32], map: impl Fn(&[u32]) -> T + Sync, mut fold: impl FnMut(T)) {
    #[cfg(feature = "rayon")]
    if members.len() >= PAR_MIN {
        use rayon::prelude::*;
        let parts: Vec<T> = members.par_chunks(CHUNK).map(&map).collect();
        parts.into_iter().for_each(fold);
        return;
    }
    members.chunks(CHUNK).map(map).for_each(&mut fold);
}

const _: () = assert!(D % 6 == 0);

/// Squared distance, in a fixed order of six partial sums (as [`dot_row`]).
fn dist2(f: &Row, c: &[f64; D]) -> f64 {
    let mut acc = [0.0f64; 6];
    for g in 0..D / 6 {
        for l in 0..6 {
            let e = f[g * 6 + l] as f64 - c[g * 6 + l];
            acc[l] += e * e;
        }
    }
    ((acc[0] + acc[1]) + (acc[2] + acc[3])) + (acc[4] + acc[5])
}

/// `f . w` in a fixed order of six partial sums (short dependency chains;
/// the same order everywhere, so the planes and the walks agree).
fn dot_row(f: &Row, w: &Row) -> f32 {
    let mut acc = [0.0f32; 6];
    for g in 0..D / 6 {
        for l in 0..6 {
            acc[l] += f[g * 6 + l] * w[g * 6 + l];
        }
    }
    ((acc[0] + acc[1]) + (acc[2] + acc[3])) + (acc[4] + acc[5])
}

/// Squared error of `members` around their centroid, in one pass
/// (`sum |x|^2 - n |mean|^2`).
pub(crate) fn sse(members: &[u32], feats: &[Row]) -> f64 {
    let mut sum = [0.0f64; D];
    let mut sq = 0.0f64;
    chunked(
        members,
        |ch| {
            let mut p = [0.0f64; D + 1];
            for &m in ch {
                let f = &feats[m as usize];
                for k in 0..D {
                    let x = f[k] as f64;
                    p[k] += x;
                    p[D] += x * x;
                }
            }
            p
        },
        |p| {
            for k in 0..D {
                sum[k] += p[k];
            }
            sq += p[D];
        },
    );
    let n = members.len().max(1) as f64;
    (sq - sum.iter().map(|x| x * x).sum::<f64>() / n).max(0.0)
}

/// Members the split direction is found on: all of a small node, an even
/// stride of a big one (every member is then assigned in one pass).
const SAMPLE: usize = 256;

/// A split: the two halves, their squared errors and the hyperplane.
type Split = (Vec<u32>, f64, Vec<u32>, f64, Row, f64);

/// Per side of a split: sum, sum of squares, count.
type SideAcc = ([f64; D], f64, usize);

/// Two centroids that split `sample` (an even stride of `members`), or
/// `None` when its members cannot be told apart.
fn split_centroids(members: &[u32], feats: &[Row]) -> Option<([f64; D], [f64; D])> {
    let ns = members.len().min(SAMPLE);
    let sample = |i: usize| -> u32 {
        if members.len() <= SAMPLE {
            members[i]
        } else {
            members[i * members.len() / SAMPLE]
        }
    };
    let row = |m: u32| &feats[m as usize];
    let mut c = [0.0f64; D];
    for i in 0..ns {
        let f = row(sample(i));
        for k in 0..D {
            c[k] += f[k] as f64;
        }
    }
    let inv = 1.0 / ns.max(1) as f64;
    c.iter_mut().for_each(|x| *x *= inv);
    // Seeds: the member farthest from the centroid, then the member
    // farthest from that one (first on ties); one 2-means step from there.
    let farthest = |from: &[f64; D]| {
        let mut best = (-1.0f64, sample(0));
        for i in 0..ns {
            let m = sample(i);
            let e = dist2(row(m), from);
            if e > best.0 {
                best = (e, m);
            }
        }
        best
    };
    let (e, a) = farthest(&c);
    if e <= 1e-18 {
        return None;
    }
    let ra: [f64; D] = row(a).map(|x| x as f64);
    let (e, b) = farthest(&ra);
    if e <= 1e-18 {
        return None;
    }
    let rb: [f64; D] = row(b).map(|x| x as f64);
    let mut sums = [[0.0f64; D]; 2];
    let mut counts = [0usize; 2];
    for i in 0..ns {
        let f = row(sample(i));
        let side = usize::from(dist2(f, &ra) >= dist2(f, &rb));
        counts[side] += 1;
        for k in 0..D {
            sums[side][k] += f[k] as f64;
        }
    }
    if counts[0] == 0 || counts[1] == 0 {
        return None;
    }
    let [s0, s1] = sums;
    let ca = s0.map(|x| x / counts[0] as f64);
    let cb = s1.map(|x| x / counts[1] as f64);
    Some((ca, cb))
}

/// Splits `members` in two, or `None` when they cannot be told apart.
fn split(members: &[u32], feats: &[Row]) -> Option<Split> {
    if members.len() < 2 {
        return None;
    }
    let (ca, cb) = split_centroids(members, feats)?;
    // Nearer centroid = side of the bisecting hyperplane: one dot product
    // per member. Each chunk also sums its members per side, so the halves'
    // squared errors come out of the same pass.
    let mut w = [0.0f32; D];
    for k in 0..D {
        w[k] = (cb[k] - ca[k]) as f32;
    }
    let thr = (cb.iter().map(|x| x * x).sum::<f64>() - ca.iter().map(|x| x * x).sum::<f64>()) * 0.5;
    let mut a = Vec::new();
    let mut b = Vec::new();
    let zero: SideAcc = ([0.0f64; D], 0.0, 0);
    let mut acc = [zero, zero];
    let pass = |ch: &[u32], part: &mut [SideAcc; 2], a: &mut Vec<u32>, b: &mut Vec<u32>| {
        for &m in ch {
            let f = &feats[m as usize];
            let is_a = (dot_row(f, &w) as f64) < thr;
            if is_a {
                a.push(m);
            } else {
                b.push(m);
            }
            let slot = &mut part[usize::from(!is_a)];
            let mut sq = 0.0f64;
            for k in 0..D {
                let x = f[k] as f64;
                slot.0[k] += x;
                sq += x * x;
            }
            slot.1 += sq;
            slot.2 += 1;
        }
    };
    if members.len() < PAR_MIN {
        // One thread: straight into the halves, chunk by chunk (the same
        // summation order as the parallel path).
        for ch in members.chunks(CHUNK) {
            let mut part = [zero, zero];
            pass(ch, &mut part, &mut a, &mut b);
            for (x, p) in acc.iter_mut().zip(part) {
                x.0.iter_mut().zip(p.0).for_each(|(u, v)| *u += v);
                x.1 += p.1;
                x.2 += p.2;
            }
        }
    } else {
        chunked(
            members,
            |ch| {
                let mut part = [zero, zero];
                let (mut pa, mut pb) = (Vec::new(), Vec::new());
                pass(ch, &mut part, &mut pa, &mut pb);
                (part, pa, pb)
            },
            |(part, pa, pb)| {
                for (x, p) in acc.iter_mut().zip(part) {
                    x.0.iter_mut().zip(p.0).for_each(|(u, v)| *u += v);
                    x.1 += p.1;
                    x.2 += p.2;
                }
                a.extend(pa);
                b.extend(pb);
            },
        );
    }
    if acc[0].2 == 0 || acc[1].2 == 0 {
        return None;
    }
    let err = |(sum, sq, n): &SideAcc| {
        (sq - sum.iter().map(|x| x * x).sum::<f64>() / *n as f64).max(0.0)
    };
    Some((a, err(&acc[0]), b, err(&acc[1]), w, thr))
}

/// Nodes whose splits are computed ahead, together, from the top of the
/// queue. The result is the same as splitting one node at a time (a split
/// depends only on the node's members); this only lets small nodes split
/// in parallel.
const BATCH: usize = 32;

fn split_many(ids: &[u32], nodes: &[Node], feats: &[Row]) -> Vec<Option<Split>> {
    let one = |&id: &u32| split(&nodes[id as usize].members, feats);
    #[cfg(feature = "rayon")]
    {
        use rayon::prelude::*;
        ids.par_iter().map(one).collect()
    }
    #[cfg(not(feature = "rayon"))]
    {
        ids.iter().map(one).collect()
    }
}

/// Builds the tree over `members` (rows of `feats`) until it has `k`
/// leaves or no leaf can split.
pub(crate) fn build(members: Vec<u32>, feats: &[Row], k: u32) -> Tree {
    let e = sse(&members, feats);
    let mut nodes = vec![Node {
        members,
        born: 0,
        split: u32::MAX,
        plane: None,
    }];
    let mut heap = BinaryHeap::new();
    heap.push(Pending { sse: e, node: 0 });
    // Splits computed ahead, by node (`None`: not computed yet).
    let mut ready: Vec<Option<Option<Split>>> = vec![None];
    let mut step = 0u32;
    let mut leaves = 1u32;
    while leaves < k {
        let Some(p) = heap.pop() else { break };
        if ready[p.node as usize].is_none() {
            let mut ids = vec![p.node];
            let mut held = Vec::new();
            // Big nodes split alone (their passes run in parallel inside).
            if nodes[p.node as usize].members.len() < PAR_MIN {
                while ids.len() < BATCH {
                    let Some(q) = heap.pop() else { break };
                    if ready[q.node as usize].is_none()
                        && nodes[q.node as usize].members.len() < PAR_MIN
                    {
                        ids.push(q.node);
                    }
                    held.push(q);
                }
            }
            heap.extend(held);
            let res = split_many(&ids, &nodes, feats);
            for (id, r) in ids.into_iter().zip(res) {
                ready[id as usize] = Some(r);
            }
        }
        let Some((a, ea, b, eb, w, thr)) = ready[p.node as usize].take().flatten() else {
            continue;
        };
        step += 1;
        let first = nodes.len() as u32;
        nodes[p.node as usize].split = step;
        nodes[p.node as usize].plane = Some((w, thr, [first, first + 1]));
        for (half, e) in [(a, ea), (b, eb)] {
            let id = nodes.len() as u32;
            nodes.push(Node {
                members: half,
                born: step,
                split: u32::MAX,
                plane: None,
            });
            ready.push(None);
            heap.push(Pending { sse: e, node: id });
        }
        leaves += 1;
    }
    Tree { nodes }
}

/// The leaf of every feature row: the tree's own members by their leaves,
/// every other row by walking down the split hyperplanes.
pub(crate) fn leaves_of(tree: &Tree, feats: &[Row]) -> Vec<u32> {
    const NONE: u32 = u32::MAX;
    let mut leaf = vec![NONE; feats.len()];
    // The planes in one flat table (children: `!leaf` for a leaf).
    let mut planes: Vec<(Row, f64, [u32; 2])> = Vec::with_capacity(tree.nodes.len());
    for (id, node) in tree.nodes.iter().enumerate() {
        match &node.plane {
            Some(p) => planes.push(*p),
            None => {
                planes.push(([0.0; D], 0.0, [!(id as u32); 2]));
                for &m in &node.members {
                    leaf[m as usize] = id as u32;
                }
            }
        }
    }
    // Rows walk down in groups of LANES at a time (independent chains, no
    // data-dependent branch per level), each to its own leaf.
    const LANES: usize = 8;
    let walk = |(fs, ls): (&[Row], &mut [u32])| {
        let mut at = [0u32; LANES];
        let mut live = 0usize;
        let mut idx = [0usize; LANES];
        for (i, &l) in ls.iter().enumerate() {
            if l == NONE {
                idx[live] = i;
                live += 1;
            }
        }
        let mut done = [true; LANES];
        for d in done.iter_mut().take(live) {
            *d = false;
        }
        let mut left = live;
        while left > 0 {
            for j in 0..live {
                if done[j] {
                    continue;
                }
                let (w, thr, ch) = &planes[at[j] as usize];
                if ch[0] == !at[j] {
                    done[j] = true;
                    left -= 1;
                    continue;
                }
                at[j] = ch[usize::from((dot_row(&fs[idx[j]], w) as f64) >= *thr)];
            }
        }
        for j in 0..live {
            ls[idx[j]] = at[j];
        }
    };
    #[cfg(feature = "rayon")]
    {
        use rayon::prelude::*;
        feats
            .par_chunks(LANES)
            .zip(leaf.par_chunks_mut(LANES))
            .with_min_len(128)
            .for_each(walk);
    }
    #[cfg(not(feature = "rayon"))]
    feats.chunks(LANES).zip(leaf.chunks_mut(LANES)).for_each(walk);
    leaf
}
impl Tree {
    /// Strands ordered by leaf, leaves in depth-first order (first child
    /// first), strands of one leaf ascending; and every node's range in
    /// that order. Every node, so every card of every cut, is one
    /// contiguous range.
    pub fn order_by_leaves(&self, leaf: &[u32]) -> (Vec<u32>, Vec<[u32; 2]>) {
        let nn = self.nodes.len();
        let mut count = vec![0u32; nn];
        for &l in leaf {
            count[l as usize] += 1;
        }
        // Depth-first: leaf starts and node ranges.
        let mut range = vec![[0u32; 2]; nn];
        let mut start = vec![0u32; nn];
        let mut next = 0u32;
        let mut stack = vec![(0u32, false)];
        while let Some((id, done)) = stack.pop() {
            match (&self.nodes[id as usize].plane, done) {
                (None, _) => {
                    start[id as usize] = next;
                    range[id as usize] = [next, next + count[id as usize]];
                    next += count[id as usize];
                }
                (Some((_, _, [a, b])), false) => {
                    stack.push((id, true));
                    stack.push((*b, false));
                    stack.push((*a, false));
                }
                (Some((_, _, [a, b])), true) => {
                    range[id as usize] = [range[*a as usize][0], range[*b as usize][1]];
                }
            }
        }
        let mut order = vec![0u32; leaf.len()];
        for (m, &l) in leaf.iter().enumerate() {
            let p = &mut start[l as usize];
            order[*p as usize] = m as u32;
            *p += 1;
        }
        (order, range)
    }
}
