//! Top-down strand clustering: a binary tree whose cuts are the clumps of
//! every level of detail.

use std::cmp::Ordering;
use std::collections::BinaryHeap;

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
    pub plane: Option<(Vec<f32>, f64, [u32; 2])>,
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
const CHUNK: usize = 4096;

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

fn centroid(members: &[u32], feats: &[f32], d: usize) -> Vec<f64> {
    let mut c = vec![0.0f64; d];
    chunked(
        members,
        |ch| {
            let mut p = vec![0.0f64; d];
            for &m in ch {
                let f = &feats[m as usize * d..m as usize * d + d];
                for k in 0..d {
                    p[k] += f[k] as f64;
                }
            }
            p
        },
        |p| c.iter_mut().zip(p).for_each(|(a, b)| *a += b),
    );
    let inv = 1.0 / members.len().max(1) as f64;
    c.iter_mut().for_each(|x| *x *= inv);
    c
}

fn dist2(f: &[f32], c: &[f64]) -> f64 {
    f.iter()
        .zip(c)
        .map(|(&a, &b)| (a as f64 - b) * (a as f64 - b))
        .sum()
}

/// Squared error of `members` around their centroid, in one pass
/// (`sum |x|^2 - n |mean|^2`).
pub(crate) fn sse(members: &[u32], feats: &[f32], d: usize) -> f64 {
    let mut sum = vec![0.0f64; d];
    let mut sq = 0.0f64;
    chunked(
        members,
        |ch| {
            let mut p = vec![0.0f64; d + 1];
            for &m in ch {
                let f = &feats[m as usize * d..m as usize * d + d];
                for k in 0..d {
                    let x = f[k] as f64;
                    p[k] += x;
                    p[d] += x * x;
                }
            }
            p
        },
        |p| {
            for k in 0..d {
                sum[k] += p[k];
            }
            sq += p[d];
        },
    );
    let n = members.len().max(1) as f64;
    (sq - sum.iter().map(|x| x * x).sum::<f64>() / n).max(0.0)
}

/// Members the split direction is found on: all of a small node, an even
/// stride of a big one (every member is then assigned in one pass).
const SAMPLE: usize = 256;

/// A split: the two halves, their squared errors and the hyperplane.
type Split = (Vec<u32>, f64, Vec<u32>, f64, Vec<f32>, f64);

/// Two centroids that split `sample`, or `None` when its members cannot be
/// told apart.
fn split_centroids(sample: &[u32], feats: &[f32], d: usize) -> Option<(Vec<f64>, Vec<f64>)> {
    let row = |m: u32| &feats[m as usize * d..m as usize * d + d];
    let c = centroid(sample, feats, d);
    // Seeds: the member farthest from the centroid, then the member
    // farthest from that one (first on ties); one 2-means step from there.
    let farthest = |from: &[f64]| {
        let mut best = (-1.0f64, sample[0]);
        for &m in sample {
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
    let ra: Vec<f64> = row(a).iter().map(|&x| x as f64).collect();
    let (e, b) = farthest(&ra);
    if e <= 1e-18 {
        return None;
    }
    let rb: Vec<f64> = row(b).iter().map(|&x| x as f64).collect();
    let mut sums = [vec![0.0f64; d], vec![0.0f64; d]];
    let mut counts = [0usize; 2];
    for &m in sample {
        let f = row(m);
        let side = usize::from(dist2(f, &ra) >= dist2(f, &rb));
        counts[side] += 1;
        for k in 0..d {
            sums[side][k] += f[k] as f64;
        }
    }
    if counts[0] == 0 || counts[1] == 0 {
        return None;
    }
    let [s0, s1] = sums;
    let ca = s0.into_iter().map(|x| x / counts[0] as f64).collect();
    let cb = s1.into_iter().map(|x| x / counts[1] as f64).collect();
    Some((ca, cb))
}

/// Splits `members` in two, or `None` when they cannot be told apart.
fn split(members: &[u32], feats: &[f32], d: usize) -> Option<Split> {
    if members.len() < 2 {
        return None;
    }
    let sample: Vec<u32> = if members.len() <= SAMPLE {
        members.to_vec()
    } else {
        (0..SAMPLE)
            .map(|i| members[i * members.len() / SAMPLE])
            .collect()
    };
    let (ca, cb) = split_centroids(&sample, feats, d)?;
    // Nearer centroid = side of the bisecting hyperplane: one dot product
    // per member. Each chunk also sums its members per side, so the halves'
    // squared errors come out of the same pass.
    let w: Vec<f32> = cb.iter().zip(&ca).map(|(b, a)| (b - a) as f32).collect();
    let thr = (cb.iter().map(|x| x * x).sum::<f64>() - ca.iter().map(|x| x * x).sum::<f64>()) * 0.5;
    let mut side = Vec::with_capacity(members.len());
    // Per side: sum (d), sum of squares, count.
    let mut acc = [
        (vec![0.0f64; d], 0.0f64, 0usize),
        (vec![0.0f64; d], 0.0f64, 0usize),
    ];
    chunked(
        members,
        |ch| {
            let mut part = [
                (vec![0.0f64; d], 0.0f64, 0usize),
                (vec![0.0f64; d], 0.0f64, 0usize),
            ];
            let mut sides = Vec::with_capacity(ch.len());
            for &m in ch {
                let f = &feats[m as usize * d..m as usize * d + d];
                let pr: f32 = f.iter().zip(&w).map(|(x, y)| x * y).sum();
                let is_a = (pr as f64) < thr;
                sides.push(is_a);
                let slot = &mut part[usize::from(!is_a)];
                let mut sq = 0.0f64;
                for k in 0..d {
                    let x = f[k] as f64;
                    slot.0[k] += x;
                    sq += x * x;
                }
                slot.1 += sq;
                slot.2 += 1;
            }
            (part, sides)
        },
        |(part, sides)| {
            for (a, p) in acc.iter_mut().zip(part) {
                a.0.iter_mut().zip(p.0).for_each(|(x, y)| *x += y);
                a.1 += p.1;
                a.2 += p.2;
            }
            side.extend(sides);
        },
    );
    if acc[0].2 == 0 || acc[1].2 == 0 {
        return None;
    }
    let mut a = Vec::with_capacity(acc[0].2);
    let mut b = Vec::with_capacity(acc[1].2);
    for (&m, &s) in members.iter().zip(&side) {
        if s {
            a.push(m);
        } else {
            b.push(m);
        }
    }
    let err = |(sum, sq, n): &(Vec<f64>, f64, usize)| {
        (sq - sum.iter().map(|x| x * x).sum::<f64>() / *n as f64).max(0.0)
    };
    Some((a, err(&acc[0]), b, err(&acc[1]), w, thr))
}

/// Nodes whose splits are computed ahead, together, from the top of the
/// queue. The result is the same as splitting one node at a time (a split
/// depends only on the node's members); this only lets small nodes split
/// in parallel.
const BATCH: usize = 32;

fn split_many(ids: &[u32], nodes: &[Node], feats: &[f32], d: usize) -> Vec<Option<Split>> {
    let one = |&id: &u32| split(&nodes[id as usize].members, feats, d);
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

/// Builds the tree over `members` (feature rows of width `d`) until it has
/// `k` leaves or no leaf can split.
pub(crate) fn build(members: Vec<u32>, feats: &[f32], d: usize, k: u32) -> Tree {
    let e = sse(&members, feats, d);
    let mut nodes = vec![Node {
        members,
        born: 0,
        split: u32::MAX,
        plane: None,
    }];
    let mut heap = BinaryHeap::new();
    heap.push(Pending { sse: e, node: 0 });
    let mut ready: std::collections::HashMap<u32, Option<Split>> = std::collections::HashMap::new();
    let mut step = 0u32;
    let mut leaves = 1u32;
    while leaves < k {
        let Some(p) = heap.pop() else { break };
        if !ready.contains_key(&p.node) {
            let mut ids = vec![p.node];
            let mut held = Vec::new();
            // Big nodes split alone (their passes run in parallel inside).
            if nodes[p.node as usize].members.len() < PAR_MIN {
                while ids.len() < BATCH {
                    let Some(q) = heap.pop() else { break };
                    if !ready.contains_key(&q.node)
                        && nodes[q.node as usize].members.len() < PAR_MIN
                    {
                        ids.push(q.node);
                    }
                    held.push(q);
                }
            }
            heap.extend(held);
            let res = split_many(&ids, &nodes, feats, d);
            ready.extend(ids.into_iter().zip(res));
        }
        let Some((a, ea, b, eb, w, thr)) = ready.remove(&p.node).flatten() else {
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
            heap.push(Pending { sse: e, node: id });
        }
        leaves += 1;
    }
    Tree { nodes }
}

/// Adds `rest` (feature rows not in the tree yet, ascending) to the tree:
/// each walks down the split hyperplanes from the root to a leaf; every
/// node's members are then rebuilt bottom-up (children partition their
/// parent). Members stay sorted.
pub(crate) fn assign(tree: &mut Tree, rest: &[u32], feats: &[f32], d: usize) {
    if rest.is_empty() {
        return;
    }
    let walk = |&m: &u32| -> u32 {
        let f = &feats[m as usize * d..m as usize * d + d];
        let mut at = 0usize;
        while let Some((w, thr, ch)) = &tree.nodes[at].plane {
            let pr: f32 = f.iter().zip(w).map(|(x, y)| x * y).sum();
            at = ch[usize::from((pr as f64) >= *thr)] as usize;
        }
        at as u32
    };
    #[cfg(feature = "rayon")]
    let leaf: Vec<u32> = {
        use rayon::prelude::*;
        rest.par_iter().map(walk).collect()
    };
    #[cfg(not(feature = "rayon"))]
    let leaf: Vec<u32> = rest.iter().map(walk).collect();
    let mut extra: Vec<Vec<u32>> = vec![Vec::new(); tree.nodes.len()];
    for (&m, &l) in rest.iter().zip(&leaf) {
        extra[l as usize].push(m);
    }
    let merge = |a: &[u32], b: &[u32]| -> Vec<u32> {
        let mut out = Vec::with_capacity(a.len() + b.len());
        let (mut i, mut j) = (0, 0);
        while i < a.len() && j < b.len() {
            if a[i] < b[j] {
                out.push(a[i]);
                i += 1;
            } else {
                out.push(b[j]);
                j += 1;
            }
        }
        out.extend_from_slice(&a[i..]);
        out.extend_from_slice(&b[j..]);
        out
    };
    // Children always have larger ids than their parent.
    for id in (0..tree.nodes.len()).rev() {
        let merged = match &tree.nodes[id].plane {
            None => {
                if extra[id].is_empty() {
                    continue;
                }
                merge(&tree.nodes[id].members, &extra[id])
            }
            Some((_, _, [c0, c1])) => merge(
                &tree.nodes[*c0 as usize].members,
                &tree.nodes[*c1 as usize].members,
            ),
        };
        tree.nodes[id].members = merged;
    }
}
