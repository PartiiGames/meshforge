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

/// Maps every member (in parallel for big nodes; order kept).
fn map_members<T: Send>(members: &[u32], f: impl Fn(u32) -> T + Sync) -> Vec<T> {
    #[cfg(feature = "rayon")]
    if members.len() >= PAR_MIN {
        use rayon::prelude::*;
        return members.par_iter().map(|&m| f(m)).collect();
    }
    members.iter().map(|&m| f(m)).collect()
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
const SAMPLE: usize = 2048;

/// A split: the two halves and their squared errors.
type Split = (Vec<u32>, f64, Vec<u32>, f64);

/// Two centroids that split `sample`, or `None` when its members cannot be
/// told apart.
fn split_centroids(sample: &[u32], feats: &[f32], d: usize) -> Option<(Vec<f64>, Vec<f64>)> {
    let row = |m: u32| &feats[m as usize * d..m as usize * d + d];
    let c = centroid(sample, feats, d);
    // Start the principal direction at the farthest member (first on ties),
    // then one power-iteration step.
    let mut far = sample[0];
    let mut best = -1.0f64;
    for &m in sample {
        let e = dist2(row(m), &c);
        if e > best {
            best = e;
            far = m;
        }
    }
    if best <= 1e-18 {
        return None;
    }
    let mut v: Vec<f64> = row(far)
        .iter()
        .zip(&c)
        .map(|(&a, &b)| a as f64 - b)
        .collect();
    let mut nv = vec![0.0f64; d];
    for &m in sample {
        let f = row(m);
        let pr: f64 = (0..d).map(|k| (f[k] as f64 - c[k]) * v[k]).sum();
        for k in 0..d {
            nv[k] += pr * (f[k] as f64 - c[k]);
        }
    }
    let n = nv.iter().map(|x| x * x).sum::<f64>().sqrt();
    if n > 1e-30 {
        v = nv.into_iter().map(|x| x / n).collect();
    }
    let mut side: Vec<bool> = sample
        .iter()
        .map(|&m| {
            let f = row(m);
            (0..d).map(|k| (f[k] as f64 - c[k]) * v[k]).sum::<f64>() > 0.0
        })
        .collect();
    let halves = |side: &[bool]| -> (Vec<u32>, Vec<u32>) {
        let a = sample
            .iter()
            .zip(side)
            .filter(|p| *p.1)
            .map(|p| *p.0)
            .collect();
        let b = sample
            .iter()
            .zip(side)
            .filter(|p| !*p.1)
            .map(|p| *p.0)
            .collect();
        (a, b)
    };
    let (mut a, mut b) = halves(&side);
    if a.is_empty() || b.is_empty() {
        return None;
    }
    // Two 2-means steps.
    for _ in 0..2 {
        let ca = centroid(&a, feats, d);
        let cb = centroid(&b, feats, d);
        let next: Vec<bool> = sample
            .iter()
            .map(|&m| dist2(row(m), &ca) < dist2(row(m), &cb))
            .collect();
        if next == side || next.iter().all(|&s| s) || next.iter().all(|&s| !s) {
            break;
        }
        side = next;
        (a, b) = halves(&side);
    }
    Some((centroid(&a, feats, d), centroid(&b, feats, d)))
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
    let row = |m: u32| &feats[m as usize * d..m as usize * d + d];
    let side = map_members(members, |m| dist2(row(m), &ca) < dist2(row(m), &cb));
    let a: Vec<u32> = members
        .iter()
        .zip(&side)
        .filter(|p| *p.1)
        .map(|p| *p.0)
        .collect();
    let b: Vec<u32> = members
        .iter()
        .zip(&side)
        .filter(|p| !*p.1)
        .map(|p| *p.0)
        .collect();
    if a.is_empty() || b.is_empty() {
        return None;
    }
    let (ea, eb) = (sse(&a, feats, d), sse(&b, feats, d));
    Some((a, ea, b, eb))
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
        let Some((a, ea, b, eb)) = ready.remove(&p.node).flatten() else {
            continue;
        };
        step += 1;
        nodes[p.node as usize].split = step;
        for (half, e) in [(a, ea), (b, eb)] {
            let id = nodes.len() as u32;
            nodes.push(Node {
                members: half,
                born: step,
                split: u32::MAX,
            });
            heap.push(Pending { sse: e, node: id });
        }
        leaves += 1;
    }
    Tree { nodes }
}
