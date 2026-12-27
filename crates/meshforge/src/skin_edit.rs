//! Weight editing: the vertex-group tools of a rigging package, on a mesh's
//! skin weights ([`SkinWeights`]) and on float vertex layers.
//!
//! In meshforge a *bone group* is a joint of the skeleton a mesh is skinned
//! to: its weights are the mesh's skin influences on that joint (at most
//! [`MAX_INFLUENCES`] per vertex). A *weight layer* is a float vertex layer
//! used as a group that no joint deforms (a mask for hair, cloth or a
//! smooth). The functions here act on the chosen vertices (`None`: every
//! live vertex) and say what they did in a [`WeightEditReport`]:
//!
//! * [`normalize_weights`]: each vertex's weights scaled to sum to 1,
//!   optionally keeping locked joints as they are (Blender's Normalize All);
//! * [`limit_weights`]: keep the `limit` largest influences per vertex (Limit
//!   Total), optionally renormalized;
//! * [`clean_weights`]: drop weights at or below a threshold (Clean),
//!   optionally keeping each vertex's largest one;
//! * [`smooth_weights`] / [`smooth_layer`]: blend each vertex's weights
//!   towards the mean of its edge neighbours (Smooth);
//! * [`assign_weight`] / [`remove_weights`]: set, add or subtract one
//!   joint's weight, or remove influences (Assign / Remove from group);
//! * [`adjust_weights`]: levels, invert and quantize;
//! * [`mirror_weights`] / [`mirror_layer`]: swap or copy the sides of a
//!   symmetric mesh, left joints becoming right ones.
//!
//! Everything runs serially in a fixed order with `f64` sums, so results
//! are the same bits on every target, with or without `rayon`.

use crate::handles::VertId;
use crate::mesh::Mesh;
use crate::skin::{Influence, SkinWeights, MAX_INFLUENCES};
use crate::{AttrData, AttrDomain};

mod adjust;
pub use adjust::{
    adjust_weights, flip_joint_name, mirror_layer, mirror_weights, MirrorFrom, WeightCurve,
};

/// How far below 0 the unlocked share may be in [`normalize_weights`] (locked
/// weights summing to 1 plus float error) and still count as 0.
const NORMALIZE_TOLERANCE: f64 = 1e-6;

/// Most passes [`smooth_weights`] and [`smooth_layer`] accept.
pub const MAX_WEIGHT_SMOOTH_REPEAT: u32 = 1000;

/// What a weight edit did.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct WeightEditReport {
    /// Live vertices chosen.
    pub vertices: usize,
    /// Chosen vertices whose weights changed.
    pub changed: usize,
    /// Influences removed.
    pub removed: usize,
    /// Influences added (a smooth spreading a joint, an assign).
    pub added: usize,
    /// Vertices left as they were: normalize with no unlocked weight to
    /// scale or locked weights over 1; an assign that would not fit (the
    /// vertex holds [`MAX_INFLUENCES`] larger weights).
    pub skipped: usize,
    /// Influences dropped to stay within [`MAX_INFLUENCES`] (assign; smooth:
    /// in its last pass only, since every pass starts again from the
    /// previous one).
    pub capped: usize,
    /// Chosen vertices without any influence afterwards.
    pub unweighted: usize,
}

/// How [`assign_weight`] combines the new weight with the old one.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum AssignMode {
    /// The weight replaces the old one (0 removes the influence).
    #[default]
    Replace,
    /// Added to the old weight, at most 1.
    Add,
    /// Subtracted from the old weight; at 0 the influence is removed.
    Subtract,
}

/// Chosen vertices (all live when `None`), alive, deduplicated, ascending.
fn chosen(mesh: &Mesh, verts: Option<&[VertId]>) -> Vec<u32> {
    match verts {
        None => mesh.vertices().map(|v| v.raw()).collect(),
        Some(vs) => {
            let mut mark = vec![false; mesh.vertex_slots()];
            for &v in vs {
                if v.index() < mark.len() && mesh.is_vertex_alive(v) {
                    mark[v.index()] = true;
                }
            }
            (0..mark.len() as u32)
                .filter(|&i| mark[i as usize])
                .collect()
        }
    }
}

/// Descending weight, then ascending joint: the order "largest first" uses.
fn by_weight(a: &Influence, b: &Influence) -> std::cmp::Ordering {
    b.weight.total_cmp(&a.weight).then(a.bone.cmp(&b.bone))
}

/// True if `a` and `b` hold the same (joint, weight bits) pairs, in any order.
fn same_set(a: &[Influence], b: &[Influence]) -> bool {
    if a.len() != b.len() {
        return false;
    }
    // Most edits keep the order: compare in place first.
    if a.iter().zip(b).all(|(p, q)| p.bone == q.bone) {
        return a
            .iter()
            .zip(b)
            .all(|(p, q)| p.weight.to_bits() == q.weight.to_bits());
    }
    let mut x = [Influence::default(); MAX_INFLUENCES];
    let mut y = [Influence::default(); MAX_INFLUENCES];
    x[..a.len()].copy_from_slice(a);
    y[..b.len()].copy_from_slice(b);
    x[..a.len()].sort_unstable_by_key(|i| i.bone);
    y[..b.len()].sort_unstable_by_key(|i| i.bone);
    x[..a.len()]
        .iter()
        .zip(&y[..b.len()])
        .all(|(p, q)| p.bone == q.bone && p.weight.to_bits() == q.weight.to_bits())
}

/// Scales `infl` to sum to 1 (nothing when the sum is 0).
fn rescale_to_one(infl: &mut [Influence]) {
    let s: f64 = infl.iter().map(|i| i.weight as f64).sum();
    if s > 0.0 {
        for i in infl.iter_mut() {
            i.weight = (i.weight as f64 / s) as f32;
        }
    }
}

/// Writes `new` (zeros dropped) to vertex `v` if it differs from the old
/// influences, and counts it.
fn put(w: &mut SkinWeights, v: usize, new: &[Influence], rep: &mut WeightEditReport) {
    let mut buf = [Influence::default(); MAX_INFLUENCES];
    let mut n = 0;
    for i in new {
        if i.weight > 0.0 && i.weight.is_finite() && n < MAX_INFLUENCES {
            buf[n] = *i;
            n += 1;
        }
    }
    let old = w.get(v);
    let before = old.len();
    if same_set(old, &buf[..n]) {
        if n == 0 {
            rep.unweighted += 1;
        }
        return;
    }
    let kept = old
        .iter()
        .filter(|o| buf[..n].iter().any(|b| b.bone == o.bone))
        .count();
    rep.removed += before - kept;
    rep.added += n - kept;
    rep.changed += 1;
    if n == 0 {
        rep.unweighted += 1;
    }
    // Weights are finite, positive and at most MAX_INFLUENCES: set cannot fail.
    let r = w.set(v, &buf[..n]);
    debug_assert!(r.is_ok());
}

/// Merges a joint listed more than once on a vertex (weights from
/// [`SkinWeights::set`] or a glTF file with `JOINTS_0 = [3, 3, ..]`) into one
/// influence holding the sum (f64, then f32), at the first copy's place.
/// Every edit starts with it, so "a joint's weight" is always one entry.
fn merge_repeats(w: &mut SkinWeights) {
    let mut buf = [Influence::default(); MAX_INFLUENCES];
    for v in 0..w.len() {
        let src = w.get(v);
        let n = src.len();
        let repeated = (1..n).any(|k| src[..k].iter().any(|x| x.bone == src[k].bone));
        if !repeated {
            continue;
        }
        let mut m = 0;
        let mut sums = [0.0f64; MAX_INFLUENCES];
        for x in src {
            match buf[..m].iter().position(|b| b.bone == x.bone) {
                Some(k) => sums[k] += x.weight as f64,
                None => {
                    buf[m] = *x;
                    sums[m] = x.weight as f64;
                    m += 1;
                }
            }
        }
        for k in 0..m {
            buf[k].weight = sums[k] as f32;
        }
        let r = w.set(v, &buf[..m]);
        debug_assert!(r.is_ok());
    }
}

/// Runs `f` on the mesh's skin weights (taken out and put back), creating
/// empty ones first when `create` is set. `None` without skin weights.
fn with_weights<R>(
    mesh: &mut Mesh,
    create: bool,
    f: impl FnOnce(&Mesh, &mut SkinWeights) -> R,
) -> Option<R> {
    let mut w = match mesh.clear_skin_weights() {
        Some(w) => w,
        None if create => SkinWeights::new(mesh.vertex_slots()),
        None => return None,
    };
    if w.len() != mesh.vertex_slots() {
        w.resize(mesh.vertex_slots());
    }
    merge_repeats(&mut w);
    let r = f(mesh, &mut w);
    w.compact_storage();
    let r2 = mesh.set_skin_weights(w);
    debug_assert!(r2.is_ok());
    Some(r)
}

/// Scales each chosen vertex's weights so they sum to 1. Influences on
/// `locked` joints keep their weight; the others share `1 - locked sum`.
/// A vertex with no unlocked weight, or whose locked weights already sum
/// to more than 1, is left as it is (`skipped`); a vertex without weights
/// counts as `unweighted`. A mesh without skin weights: `None`.
pub fn normalize_weights(
    mesh: &mut Mesh,
    verts: Option<&[VertId]>,
    locked: &[u16],
) -> Option<WeightEditReport> {
    let sel = chosen(mesh, verts);
    with_weights(mesh, false, |_, w| {
        let mut rep = WeightEditReport {
            vertices: sel.len(),
            ..Default::default()
        };
        let mut buf = [Influence::default(); MAX_INFLUENCES];
        for &v in &sel {
            let v = v as usize;
            let src = w.get(v);
            let n = src.len();
            if n == 0 {
                rep.unweighted += 1;
                continue;
            }
            buf[..n].copy_from_slice(src);
            let (mut lock_sum, mut free_sum) = (0.0f64, 0.0f64);
            for i in &buf[..n] {
                if locked.contains(&i.bone) {
                    lock_sum += i.weight as f64;
                } else {
                    free_sum += i.weight as f64;
                }
            }
            // Locked weights that sum to 1 within float error (target just
            // below 0) leave 0 for the others rather than skipping the vertex.
            let mut target = 1.0 - lock_sum;
            if (-NORMALIZE_TOLERANCE..0.0).contains(&target) {
                target = 0.0;
            }
            if free_sum <= 0.0 || target < 0.0 {
                rep.skipped += 1;
                continue;
            }
            let s = target / free_sum;
            for i in &mut buf[..n] {
                if !locked.contains(&i.bone) {
                    i.weight = (i.weight as f64 * s) as f32;
                }
            }
            put(w, v, &buf[..n], &mut rep);
        }
        rep
    })
}

/// Keeps each chosen vertex's `limit` largest influences (ties: the lower
/// joint index), dropping the rest; `limit` is clamped to
/// `1..=MAX_INFLUENCES`. With `normalize`, every chosen vertex's weights
/// are then scaled to sum to 1. A mesh without skin weights: `None`.
pub fn limit_weights(
    mesh: &mut Mesh,
    verts: Option<&[VertId]>,
    limit: usize,
    normalize: bool,
) -> Option<WeightEditReport> {
    let limit = limit.clamp(1, MAX_INFLUENCES);
    let sel = chosen(mesh, verts);
    with_weights(mesh, false, |_, w| {
        let mut rep = WeightEditReport {
            vertices: sel.len(),
            ..Default::default()
        };
        let mut buf = [Influence::default(); MAX_INFLUENCES];
        let mut order = [Influence::default(); MAX_INFLUENCES];
        for &v in &sel {
            let v = v as usize;
            let src = w.get(v);
            let n = src.len();
            if n == 0 {
                rep.unweighted += 1;
                continue;
            }
            buf[..n].copy_from_slice(src);
            let mut m = n;
            if n > limit {
                // The smallest kept weight (by the "largest first" order):
                // keep entries that sort before it, in their old order.
                order[..n].copy_from_slice(&buf[..n]);
                order[..n].sort_unstable_by(by_weight);
                let keep = &order[..limit];
                m = 0;
                for k in 0..n {
                    let i = buf[k];
                    if keep.iter().any(|x| x.bone == i.bone) {
                        buf[m] = i;
                        m += 1;
                    }
                }
            }
            if normalize {
                rescale_to_one(&mut buf[..m]);
            }
            put(w, v, &buf[..m], &mut rep);
        }
        rep
    })
}

/// Drops each chosen vertex's weights at or below `threshold` (only joint
/// `only`'s when given). With `keep_single`, a vertex that would lose every
/// influence keeps its largest one. With `normalize`, every chosen vertex's
/// weights are then scaled to sum to 1. A mesh without skin weights: `None`.
pub fn clean_weights(
    mesh: &mut Mesh,
    verts: Option<&[VertId]>,
    threshold: f32,
    keep_single: bool,
    only: Option<u16>,
    normalize: bool,
) -> Option<WeightEditReport> {
    let sel = chosen(mesh, verts);
    with_weights(mesh, false, |_, w| {
        let mut rep = WeightEditReport {
            vertices: sel.len(),
            ..Default::default()
        };
        let mut buf = [Influence::default(); MAX_INFLUENCES];
        for &v in &sel {
            let v = v as usize;
            let src = w.get(v);
            let n = src.len();
            if n == 0 {
                rep.unweighted += 1;
                continue;
            }
            let mut m = 0;
            let mut best: Option<Influence> = None;
            for &i in src {
                let candidate = only.is_none_or(|b| b == i.bone);
                if candidate && i.weight <= threshold {
                    if best.is_none_or(|b| by_weight(&i, &b).is_lt()) {
                        best = Some(i);
                    }
                    continue;
                }
                buf[m] = i;
                m += 1;
            }
            if m == 0 && keep_single {
                if let Some(b) = best {
                    buf[0] = b;
                    m = 1;
                }
            }
            if normalize {
                rescale_to_one(&mut buf[..m]);
            }
            put(w, v, &buf[..m], &mut rep);
        }
        rep
    })
}

/// Edge neighbours of the chosen vertices, as a CSR table.
fn neighbours(mesh: &Mesh, sel: &[u32]) -> (Vec<u32>, Vec<u32>) {
    let mut off = Vec::with_capacity(sel.len() + 1);
    off.push(0u32);
    let mut nb: Vec<u32> = Vec::with_capacity(sel.len() * 6);
    for &v in sel {
        let start = nb.len();
        nb.extend(mesh.vertex_neighbors(VertId(v)).map(|w| w.0));
        // A neighbour reached through two half-edges (non-manifold fans)
        // counts once.
        let tail = &mut nb[start..];
        tail.sort_unstable();
        let mut k = 0;
        for j in 0..tail.len() {
            if j == 0 || tail[j] != tail[j - 1] {
                tail[k] = tail[j];
                k += 1;
            }
        }
        nb.truncate(start + k);
        off.push(nb.len() as u32);
    }
    (off, nb)
}

/// Adds `x` to joint `bone`'s entry of `acc` (a short list, linear search).
fn accumulate(acc: &mut Vec<(u16, f64)>, bone: u16, x: f64) {
    match acc.iter_mut().find(|e| e.0 == bone) {
        Some(e) => e.1 += x,
        None => acc.push((bone, x)),
    }
}

/// Rows of influences for the chosen vertices, in one flat buffer sized to
/// the real counts (row `i`: `data[off[i]..off[i + 1]]`).
struct Rows {
    off: Vec<u32>,
    data: Vec<Influence>,
}

impl Rows {
    fn with_capacity(rows: usize, influences: usize) -> Self {
        let mut off = Vec::with_capacity(rows + 1);
        off.push(0);
        Rows {
            off,
            data: Vec::with_capacity(influences),
        }
    }
    fn clear(&mut self) {
        self.off.truncate(1);
        self.data.clear();
    }
    fn push(&mut self, r: &[Influence]) {
        self.data.extend_from_slice(r);
        self.off.push(self.data.len() as u32);
    }
    fn get(&self, i: usize) -> &[Influence] {
        &self.data[self.off[i] as usize..self.off[i + 1] as usize]
    }
}

/// The edge neighbours of `v`, each once, ascending, into `out`.
fn neighbours_of(mesh: &Mesh, v: u32, out: &mut Vec<u32>) {
    out.clear();
    out.extend(mesh.vertex_neighbors(VertId(v)).map(|w| w.0));
    // A neighbour reached through two half-edges (non-manifold fans)
    // counts once.
    out.sort_unstable();
    out.dedup();
}

/// Smooths skin weights: each pass sets every chosen vertex's weight on a
/// joint to `(1 - factor) * own + factor * mean of its edge neighbours'`
/// (a neighbour without the joint counts as 0), all vertices from the
/// previous pass's values. `only`: that joint alone (the other influences
/// stay); `None`: every joint. Neighbours outside the choice are read, not
/// changed; a vertex without neighbours stays. A vertex that would end up
/// with more than [`MAX_INFLUENCES`] joints: with `only`, that joint does
/// not enter it (the other joints stay as they are); with every joint, it
/// keeps its largest, scaled to keep its sum. `capped` counts the entries
/// dropped in the last pass. `factor` in 0..=1, `repeat` passes. A mesh
/// without skin weights: `None`.
pub fn smooth_weights(
    mesh: &mut Mesh,
    verts: Option<&[VertId]>,
    only: Option<u16>,
    factor: f32,
    repeat: u32,
) -> Option<WeightEditReport> {
    let sel = chosen(mesh, verts);
    let f = factor.clamp(0.0, 1.0) as f64;
    let repeat = if f == 0.0 {
        0
    } else {
        repeat.min(MAX_WEIGHT_SMOOTH_REPEAT)
    };
    with_weights(mesh, false, |mesh, w| {
        let mut rep = WeightEditReport {
            vertices: sel.len(),
            ..Default::default()
        };
        // Row index of each chosen vertex (u32::MAX: not chosen).
        let mut slot = vec![u32::MAX; w.len()];
        for (i, &v) in sel.iter().enumerate() {
            slot[v as usize] = i as u32;
        }
        let guess: usize = sel.iter().map(|&v| w.get(v as usize).len()).sum::<usize>() * 3 / 2;
        // `cur`: the previous pass (the first pass reads `w`); `nxt`: this one.
        let mut cur: Option<Rows> = None;
        let mut nxt = Rows::with_capacity(sel.len(), guess);
        let mut acc: Vec<(u16, f64)> = Vec::with_capacity(64);
        let mut out: Vec<Influence> = Vec::with_capacity(64);
        let mut nbs: Vec<u32> = Vec::with_capacity(32);
        let mut capped_last = 0usize;
        for _ in 0..repeat {
            nxt.clear();
            capped_last = 0;
            let read = |v: u32| -> &[Influence] {
                match (&cur, slot[v as usize]) {
                    (Some(c), i) if i != u32::MAX => c.get(i as usize),
                    _ => w.get(v as usize),
                }
            };
            for &v in &sel {
                let own = read(v);
                neighbours_of(mesh, v, &mut nbs);
                if nbs.is_empty() {
                    nxt.push(&own[..own.len().min(MAX_INFLUENCES)]);
                    continue;
                }
                let inv = 1.0 / nbs.len() as f64;
                acc.clear();
                // Every joint of the vertex and its neighbours (or `only`).
                for x in own {
                    if only.is_none_or(|o| o == x.bone) {
                        accumulate(&mut acc, x.bone, (1.0 - f) * x.weight as f64);
                    }
                }
                for &n in &nbs {
                    for x in read(n) {
                        if only.is_none_or(|o| o == x.bone) {
                            accumulate(&mut acc, x.bone, f * inv * x.weight as f64);
                        }
                    }
                }
                out.clear();
                out.extend(
                    acc.iter()
                        .filter(|e| e.1 > 0.0)
                        .map(|e| Influence {
                            bone: e.0,
                            weight: e.1 as f32,
                        })
                        .filter(|x| x.weight > 0.0),
                );
                if let Some(o) = only {
                    // The other joints stay as they were; no room: the
                    // smoothed joint does not enter this vertex.
                    let others = own.iter().filter(|x| x.bone != o).count();
                    if others + out.len() > MAX_INFLUENCES {
                        capped_last += out.len();
                        out.clear();
                    }
                    out.extend(own.iter().filter(|x| x.bone != o).copied());
                }
                out.sort_unstable_by_key(|x| x.bone);
                if out.len() > MAX_INFLUENCES {
                    let sum: f64 = out.iter().map(|x| x.weight as f64).sum();
                    out.sort_unstable_by(by_weight);
                    capped_last += out.len() - MAX_INFLUENCES;
                    out.truncate(MAX_INFLUENCES);
                    let kept: f64 = out.iter().map(|x| x.weight as f64).sum();
                    if kept > 0.0 {
                        let s = sum / kept;
                        for x in &mut out {
                            x.weight = (x.weight as f64 * s) as f32;
                        }
                    }
                    out.sort_unstable_by_key(|x| x.bone);
                }
                nxt.push(&out);
            }
            // This pass becomes the previous one; the old buffer is reused.
            let old = cur.replace(std::mem::replace(&mut nxt, Rows::with_capacity(0, 0)));
            if let Some(o) = old {
                nxt = o;
            }
        }
        rep.capped = capped_last;
        // Count against the weights before the first pass (still in `w`).
        for (i, &v) in sel.iter().enumerate() {
            let old = w.get(v as usize);
            let new = cur.as_ref().map_or(old, |c| c.get(i));
            if new.is_empty() {
                rep.unweighted += 1;
            }
            if same_set(old, new) {
                continue;
            }
            rep.changed += 1;
            let kept = old
                .iter()
                .filter(|o| new.iter().any(|b| b.bone == o.bone))
                .count();
            rep.removed += old.len() - kept;
            rep.added += new.len() - kept;
        }
        drop(nxt);
        if let Some(c) = cur {
            // The result, built once at its exact size.
            let total: usize = (0..w.len())
                .map(|v| match slot[v] {
                    u32::MAX => w.get(v).len(),
                    i => c.get(i as usize).len(),
                })
                .sum();
            let mut fresh = SkinWeights::with_capacity(w.len(), total);
            for (v, &i) in slot.iter().enumerate() {
                let r = if i == u32::MAX {
                    fresh.push(w.get(v))
                } else {
                    fresh.push(c.get(i as usize))
                };
                debug_assert!(r.is_ok());
            }
            *w = fresh;
        }
        rep
    })
}

/// Smooths the float vertex layer `layer` like [`smooth_weights`] smooths
/// one joint. Returns the vertices whose value changed, or `None` when the
/// mesh has no float vertex layer of that name.
pub fn smooth_layer(
    mesh: &mut Mesh,
    layer: &str,
    verts: Option<&[VertId]>,
    factor: f32,
    repeat: u32,
) -> Option<WeightEditReport> {
    mesh.attr(AttrDomain::Vertex, layer)?.as_f32()?;
    let sel = chosen(mesh, verts);
    let (off, nb) = neighbours(mesh, &sel);
    let f = factor.clamp(0.0, 1.0) as f64;
    let repeat = repeat.min(MAX_WEIGHT_SMOOTH_REPEAT);
    let Some(AttrData::F32(vals)) = mesh.attr_mut(AttrDomain::Vertex, layer) else {
        return None;
    };
    let before: Vec<f32> = sel.iter().map(|&v| vals[v as usize]).collect();
    let mut next = before.clone();
    if f > 0.0 {
        for _ in 0..repeat {
            for (i, &v) in sel.iter().enumerate() {
                let (a, b) = (off[i] as usize, off[i + 1] as usize);
                if a == b {
                    next[i] = vals[v as usize];
                    continue;
                }
                let mut s = 0.0f64;
                for &n in &nb[a..b] {
                    s += vals[n as usize] as f64;
                }
                let own = vals[v as usize] as f64;
                next[i] = ((1.0 - f) * own + f * s / (b - a) as f64) as f32;
            }
            for (i, &v) in sel.iter().enumerate() {
                vals[v as usize] = next[i];
            }
        }
    }
    let changed = sel
        .iter()
        .zip(&before)
        .filter(|(&v, &b)| vals[v as usize].to_bits() != b.to_bits())
        .count();
    Some(WeightEditReport {
        vertices: sel.len(),
        changed,
        ..Default::default()
    })
}

/// Sets joint `bone`'s weight on each chosen vertex: `weight` replaces the
/// old one, or is added (at most 1) or subtracted (at 0 the influence is
/// removed; vertices without the joint are left as they are). A vertex that
/// already holds [`MAX_INFLUENCES`] other joints gives up its smallest one
/// when the new weight is larger (`capped`), else it is `skipped`. Creates
/// empty skin weights on a mesh without them. `weight` is clamped to 0..=1.
pub fn assign_weight(
    mesh: &mut Mesh,
    verts: Option<&[VertId]>,
    bone: u16,
    weight: f32,
    mode: AssignMode,
) -> WeightEditReport {
    let sel = chosen(mesh, verts);
    let weight = if weight.is_finite() {
        weight.clamp(0.0, 1.0)
    } else {
        0.0
    };
    with_weights(mesh, true, |_, w| {
        let mut rep = WeightEditReport {
            vertices: sel.len(),
            ..Default::default()
        };
        let mut buf = [Influence::default(); MAX_INFLUENCES];
        for &v in &sel {
            let v = v as usize;
            let src = w.get(v);
            let n = src.len();
            buf[..n].copy_from_slice(src);
            let at = buf[..n].iter().position(|i| i.bone == bone);
            let old = at.map_or(0.0, |k| buf[k].weight);
            let new = match mode {
                AssignMode::Replace => weight,
                AssignMode::Add => (old + weight).min(1.0),
                AssignMode::Subtract if at.is_none() => {
                    if n == 0 {
                        rep.unweighted += 1;
                    }
                    continue;
                }
                AssignMode::Subtract => (old - weight).max(0.0),
            };
            let m = match at {
                Some(k) => {
                    buf[k].weight = new;
                    n
                }
                None if new <= 0.0 => n,
                None if n < MAX_INFLUENCES => {
                    buf[n] = Influence { bone, weight: new };
                    n + 1
                }
                None => {
                    // Full: replace the smallest if the new weight is larger.
                    let k = (0..n)
                        .min_by(|&a, &b| by_weight(&buf[b], &buf[a]))
                        .unwrap_or(0);
                    if new > buf[k].weight {
                        buf[k] = Influence { bone, weight: new };
                        rep.capped += 1;
                    } else {
                        rep.skipped += 1;
                    }
                    n
                }
            };
            put(w, v, &buf[..m], &mut rep);
        }
        rep
    })
    .unwrap_or_default()
}

/// Removes joint `bone`'s influence (`None`: every influence) from each
/// chosen vertex. A mesh without skin weights: `None`.
pub fn remove_weights(
    mesh: &mut Mesh,
    verts: Option<&[VertId]>,
    bone: Option<u16>,
) -> Option<WeightEditReport> {
    let sel = chosen(mesh, verts);
    with_weights(mesh, false, |_, w| {
        let mut rep = WeightEditReport {
            vertices: sel.len(),
            ..Default::default()
        };
        let mut buf = [Influence::default(); MAX_INFLUENCES];
        for &v in &sel {
            let v = v as usize;
            let mut m = 0;
            for &i in w.get(v) {
                if bone.is_some_and(|b| b != i.bone) {
                    buf[m] = i;
                    m += 1;
                }
            }
            put(w, v, &buf[..m], &mut rep);
        }
        rep
    })
}

/// Over the live vertices: (most influences on a vertex, vertices whose
/// weights do not sum to 1 within `1e-4`, vertices without weights).
pub fn weight_stats(mesh: &Mesh) -> (usize, usize, usize) {
    let Some(w) = mesh.skin_weights() else {
        return (0, 0, mesh.num_vertices());
    };
    let (mut most, mut off, mut none) = (0, 0, 0);
    for v in mesh.vertices() {
        let infl = if v.index() < w.len() {
            w.get(v.index())
        } else {
            &[]
        };
        if infl.is_empty() {
            none += 1;
            continue;
        }
        most = most.max(infl.len());
        let s: f64 = infl.iter().map(|i| i.weight as f64).sum();
        if (s - 1.0).abs() > 1e-4 {
            off += 1;
        }
    }
    (most, off, none)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn infl(pairs: &[(u16, f32)]) -> Vec<Influence> {
        pairs
            .iter()
            .map(|&(bone, weight)| Influence { bone, weight })
            .collect()
    }

    /// A 3 x 3 vertex grid (2 x 2 quads) with given weights per vertex.
    fn grid(rows: &[&[(u16, f32)]]) -> Mesh {
        let mut m = Mesh::grid(2, 2, 2.0, 2.0);
        let mut w = SkinWeights::new(m.vertex_slots());
        for (v, r) in rows.iter().enumerate() {
            w.set(v, &infl(r)).unwrap();
        }
        m.set_skin_weights(w).unwrap();
        m
    }

    fn sorted(m: &Mesh, v: usize) -> Vec<(u16, f32)> {
        let mut x: Vec<(u16, f32)> = m
            .skin_weights()
            .unwrap()
            .get(v)
            .iter()
            .map(|i| (i.bone, i.weight))
            .collect();
        x.sort_by_key(|p| p.0);
        x
    }

    fn sum(m: &Mesh, v: usize) -> f32 {
        m.skin_weights()
            .unwrap()
            .get(v)
            .iter()
            .map(|i| i.weight)
            .sum()
    }

    const NINE: [&[(u16, f32)]; 9] = [
        &[(0, 0.5), (1, 0.25)],
        &[(0, 2.0)],
        &[],
        &[(1, 0.1), (2, 0.1), (3, 0.3)],
        &[(0, 1.0)],
        &[(2, 1.0)],
        &[(0, 0.4), (1, 0.4), (2, 0.2)],
        &[(3, 0.6), (4, 0.4)],
        &[(1, 1.0)],
    ];

    #[test]
    fn normalize_sums_to_one_and_respects_locks() {
        let mut m = grid(&NINE);
        let r = normalize_weights(&mut m, None, &[]).unwrap();
        assert_eq!(r.vertices, 9);
        assert_eq!(r.unweighted, 1);
        for v in [0, 1, 3, 6, 7] {
            assert!((sum(&m, v) - 1.0).abs() < 1e-6, "{v}");
        }
        assert_eq!(sorted(&m, 1), vec![(0, 1.0)]);
        assert!(r.changed >= 3, "{r:?}");
        // Lock joint 3 on vertex 3: it keeps 0.3, the others share 0.7.
        let mut m = grid(&NINE);
        normalize_weights(&mut m, Some(&[VertId(3)]), &[3]).unwrap();
        let x = sorted(&m, 3);
        assert_eq!(x[2], (3, 0.3));
        assert!(
            (x[0].1 - 0.35).abs() < 1e-6 && (x[1].1 - 0.35).abs() < 1e-6,
            "{x:?}"
        );
        // All locked: nothing to scale, skipped.
        let mut m = grid(&NINE);
        let r = normalize_weights(&mut m, None, &[0, 1, 2, 3, 4]).unwrap();
        assert_eq!(r.changed, 0);
        assert_eq!(r.skipped, 8);
        // Locked over 1: skipped.
        let mut m = grid(&NINE);
        let r = normalize_weights(&mut m, Some(&[VertId(1)]), &[0]).unwrap();
        assert_eq!((r.skipped, r.changed), (1, 0));
        // No skin weights.
        let mut bare = Mesh::grid(2, 2, 2.0, 2.0);
        assert!(normalize_weights(&mut bare, None, &[]).is_none());
    }

    #[test]
    fn limit_keeps_the_largest_and_handles_large_limits() {
        let mut m = grid(&NINE);
        let r = limit_weights(&mut m, None, 1, false).unwrap();
        assert_eq!(sorted(&m, 3), vec![(3, 0.3)]);
        // Tie on vertex 6: the lower joint index stays.
        assert_eq!(sorted(&m, 6), vec![(0, 0.4)]);
        assert_eq!(r.removed, 1 + 2 + 2 + 1);
        // Normalized.
        let mut m = grid(&NINE);
        limit_weights(&mut m, None, 2, true).unwrap();
        let x = sorted(&m, 3);
        assert_eq!(x.len(), 2);
        assert!((sum(&m, 3) - 1.0).abs() < 1e-6);
        // A limit over the influence count changes nothing without
        // normalize (and is clamped to MAX_INFLUENCES).
        let mut m = grid(&NINE);
        let r = limit_weights(&mut m, None, 100, false).unwrap();
        assert_eq!((r.changed, r.removed), (0, 0));
        assert_eq!(m.skin_weights(), grid(&NINE).skin_weights());
    }

    #[test]
    fn clean_drops_small_weights_and_can_keep_one() {
        let mut m = grid(&NINE);
        let r = clean_weights(&mut m, None, 0.25, false, None, false).unwrap();
        assert_eq!(sorted(&m, 0), vec![(0, 0.5)]);
        assert_eq!(sorted(&m, 3), vec![(3, 0.3)]);
        assert!(sorted(&m, 6).len() == 2);
        assert!(r.removed >= 4, "{r:?}");
        // Everything below: keep_single keeps the largest.
        let mut m = grid(&NINE);
        let r = clean_weights(&mut m, None, 5.0, true, None, false).unwrap();
        assert_eq!(sorted(&m, 3), vec![(3, 0.3)]);
        assert_eq!(sorted(&m, 7), vec![(3, 0.6)]);
        assert_eq!(r.unweighted, 1);
        // Without keep_single everything goes.
        let mut m = grid(&NINE);
        let r = clean_weights(&mut m, None, 5.0, false, None, false).unwrap();
        assert_eq!(r.unweighted, 9);
        // One joint only.
        let mut m = grid(&NINE);
        clean_weights(&mut m, None, 0.45, false, Some(1), true).unwrap();
        assert_eq!(sorted(&m, 0), vec![(0, 1.0)]);
        let x = sorted(&m, 6);
        assert_eq!(x.iter().map(|p| p.0).collect::<Vec<_>>(), vec![0, 2]);
        assert!((sum(&m, 6) - 1.0).abs() < 1e-6);
    }

    #[test]
    fn smooth_averages_neighbours_and_caps() {
        // A line of joint 0 on the left column, joint 1 on the right.
        let left: &[(u16, f32)] = &[(0, 1.0)];
        let right: &[(u16, f32)] = &[(1, 1.0)];
        let rows: Vec<&[(u16, f32)]> = (0..9)
            .map(|v| {
                if v % 3 == 0 {
                    left
                } else if v % 3 == 2 {
                    right
                } else {
                    &[][..]
                }
            })
            .collect();
        let mut m = grid(&rows);
        let r = smooth_weights(&mut m, Some(&[VertId(4)]), None, 1.0, 1).unwrap();
        assert_eq!(r.changed, 1);
        // Vertex 4's neighbours: 1, 3, 5, 7 (grid edges): 3 -> joint 0, 5 -> joint 1.
        let x = sorted(&m, 4);
        assert_eq!(x, vec![(0, 0.25), (1, 0.25)], "{x:?}");
        // Factor 0 changes nothing.
        let mut m = grid(&rows);
        let r = smooth_weights(&mut m, None, None, 0.0, 5).unwrap();
        assert_eq!(r.changed, 0);
        // A partition of unity stays one (interior, all chosen).
        let mut m = grid(&NINE);
        normalize_weights(&mut m, None, &[]).unwrap();
        assign_weight(&mut m, Some(&[VertId(2)]), 4, 1.0, AssignMode::Replace);
        smooth_weights(&mut m, None, None, 0.5, 3).unwrap();
        for v in 0..9 {
            assert!((sum(&m, v) - 1.0).abs() < 1e-5, "{v}: {}", sum(&m, v));
        }
        // One joint: the others stay.
        let mut m = grid(&NINE);
        smooth_weights(&mut m, Some(&[VertId(7)]), Some(0), 0.5, 1).unwrap();
        let x = sorted(&m, 7);
        assert!(x.contains(&(3, 0.6)) && x.contains(&(4, 0.4)), "{x:?}");
        assert!(x.iter().any(|p| p.0 == 0));
        // Many joints around: capped at MAX_INFLUENCES, sum kept.
        let rows: Vec<Vec<(u16, f32)>> = (0..9u16)
            .map(|v| {
                if v == 4 {
                    vec![]
                } else {
                    vec![(v, 1.0 / 3.0), (v + 20, 1.0 / 3.0), (v + 40, 1.0 / 3.0)]
                }
            })
            .collect();
        let refs: Vec<&[(u16, f32)]> = rows.iter().map(|r| r.as_slice()).collect();
        let mut m = grid(&refs);
        let r = smooth_weights(&mut m, Some(&[VertId(4)]), None, 1.0, 1).unwrap();
        assert_eq!(m.skin_weights().unwrap().get(4).len(), MAX_INFLUENCES);
        assert!(r.capped > 0);
        assert!((sum(&m, 4) - 1.0).abs() < 1e-5);
    }

    #[test]
    fn repeated_joints_are_merged_first() {
        // Joint 3 twice on vertex 0 (as SkinWeights::set or a glTF file with
        // JOINTS_0 = [3, 3, ..] leave it).
        let mut m = grid(&[&[(3, 0.25), (3, 0.25), (1, 0.3), (2, 0.2)]]);
        assert_eq!(m.skin_weights().unwrap().get(0).len(), 4);
        let r = limit_weights(&mut m, Some(&[VertId(0)]), 1, false).unwrap();
        assert_eq!(sorted(&m, 0), vec![(3, 0.5)], "{r:?}");
        let mut m = grid(&[&[(3, 0.25), (1, 0.3), (3, 0.25)]]);
        assign_weight(&mut m, Some(&[VertId(0)]), 3, 0.9, AssignMode::Replace);
        assert_eq!(sorted(&m, 0), vec![(1, 0.3), (3, 0.9)]);
        let mut m = grid(&[&[(3, 0.25), (1, 0.5), (3, 0.25)]]);
        normalize_weights(&mut m, None, &[]).unwrap();
        assert_eq!(sorted(&m, 0), vec![(1, 0.5), (3, 0.5)]);
    }

    #[test]
    fn locked_weights_at_one_within_float_error_zero_the_rest() {
        // 0.6 + 0.4 as f32 sums a little over 1 in f64.
        let mut m = grid(&[&[(0, 0.6), (1, 0.4), (2, 0.2)]]);
        let s: f64 = 0.6f32 as f64 + 0.4f32 as f64;
        assert!(s > 1.0 && s - 1.0 < 1e-6, "{s}");
        let r = normalize_weights(&mut m, None, &[0, 1]).unwrap();
        assert_eq!(r.skipped, 0);
        assert_eq!(sorted(&m, 0), vec![(0, 0.6), (1, 0.4)]);
        // Clearly over 1: skipped.
        let mut m = grid(&[&[(0, 0.8), (1, 0.3), (2, 0.2)]]);
        let r = normalize_weights(&mut m, None, &[0, 1]).unwrap();
        assert_eq!(r.skipped, 1);
    }

    #[test]
    fn smoothing_one_joint_into_a_full_vertex_leaves_the_others() {
        // Vertex 4 holds 8 other joints; its neighbours hold joint 30.
        let full: Vec<(u16, f32)> = (0..8).map(|b| (b, 0.125)).collect();
        let rows: Vec<Vec<(u16, f32)>> = (0..9)
            .map(|v| {
                if v == 4 {
                    full.clone()
                } else {
                    vec![(30, 1.0)]
                }
            })
            .collect();
        let refs: Vec<&[(u16, f32)]> = rows.iter().map(|r| r.as_slice()).collect();
        let mut m = grid(&refs);
        let r = smooth_weights(&mut m, Some(&[VertId(4)]), Some(30), 0.5, 3).unwrap();
        assert_eq!(sorted(&m, 4), full);
        assert_eq!((r.capped, r.changed), (1, 0));
    }

    #[test]
    fn assign_and_remove() {
        let mut bare = Mesh::grid(2, 2, 2.0, 2.0);
        let r = assign_weight(
            &mut bare,
            Some(&[VertId(0), VertId(1)]),
            7,
            0.75,
            AssignMode::Replace,
        );
        assert_eq!((r.vertices, r.changed, r.added), (2, 2, 2));
        assert_eq!(sorted(&bare, 0), vec![(7, 0.75)]);
        assert!(sorted(&bare, 5).is_empty());
        assign_weight(&mut bare, Some(&[VertId(0)]), 7, 0.5, AssignMode::Add);
        assert_eq!(sorted(&bare, 0), vec![(7, 1.0)]);
        assign_weight(&mut bare, Some(&[VertId(0)]), 7, 0.25, AssignMode::Subtract);
        assert_eq!(sorted(&bare, 0), vec![(7, 0.75)]);
        let r = assign_weight(&mut bare, Some(&[VertId(0)]), 7, 1.0, AssignMode::Subtract);
        assert_eq!(r.removed, 1);
        assert!(sorted(&bare, 0).is_empty());
        // Subtract on a vertex without the joint: unchanged.
        let r = assign_weight(&mut bare, Some(&[VertId(1)]), 3, 0.5, AssignMode::Subtract);
        assert_eq!(r.changed, 0);
        // Full vertex: the smallest goes if the new one is larger.
        let full: Vec<(u16, f32)> = (0..8).map(|b| (b, 0.1 + b as f32 * 0.01)).collect();
        let mut m = grid(&[&full]);
        let r = assign_weight(&mut m, Some(&[VertId(0)]), 9, 0.05, AssignMode::Replace);
        assert_eq!((r.skipped, r.changed), (1, 0));
        let r = assign_weight(&mut m, Some(&[VertId(0)]), 9, 0.5, AssignMode::Replace);
        assert_eq!(r.capped, 1);
        let x = sorted(&m, 0);
        assert!(
            !x.iter().any(|p| p.0 == 0) && x.iter().any(|p| p.0 == 9),
            "{x:?}"
        );
        // Remove one joint, then all.
        let mut m = grid(&NINE);
        let r = remove_weights(&mut m, None, Some(0)).unwrap();
        assert_eq!(r.removed, 4);
        assert!(sorted(&m, 0) == vec![(1, 0.25)]);
        let r = remove_weights(&mut m, Some(&[]), None).unwrap();
        assert_eq!(r.vertices, 0);
        remove_weights(&mut m, None, None).unwrap();
        assert_eq!(weight_stats(&m), (0, 0, 9));
    }

    #[test]
    fn layers_smooth_like_one_joint() {
        let mut m = Mesh::grid(2, 2, 2.0, 2.0);
        let mut vals = vec![0.0f32; m.vertex_slots()];
        vals[4] = 1.0;
        m.set_attr(AttrDomain::Vertex, "mask", AttrData::F32(vals))
            .unwrap();
        let r = smooth_layer(&mut m, "mask", None, 0.5, 1).unwrap();
        assert_eq!(r.changed, 5);
        let v = m
            .attr(AttrDomain::Vertex, "mask")
            .unwrap()
            .as_f32()
            .unwrap();
        assert_eq!(v[4], 0.5);
        assert!((v[1] - 1.0 / 6.0).abs() < 1e-7, "{}", v[1]);
        assert!(smooth_layer(&mut m, "nope", None, 0.5, 1).is_none());
    }

    #[test]
    fn open_and_non_manifold_meshes_and_dead_vertices() {
        // Two triangles sharing only a vertex (a bow tie: non-manifold
        // vertex), weights smoothed across it.
        let p = vec![
            [0.0, 0.0, 0.0],
            [1.0, 0.0, 0.0],
            [0.0, 1.0, 0.0],
            [-1.0, 0.0, 0.0],
            [0.0, -1.0, 0.0],
        ];
        let (mut m, _) =
            Mesh::from_polygons_with_report(&p, &[vec![0, 1, 2], vec![0, 3, 4]]).unwrap();
        let mut w = SkinWeights::new(m.vertex_slots());
        for v in 0..m.vertex_slots() {
            w.set(v, &infl(&[((v % 2) as u16, 1.0)])).unwrap();
        }
        m.set_skin_weights(w).unwrap();
        let r = smooth_weights(&mut m, None, None, 0.5, 2).unwrap();
        assert_eq!(r.vertices, m.num_vertices());
        for v in m.vertices() {
            assert!((sum(&m, v.index()) - 1.0).abs() < 1e-6);
        }
        // Out-of-range and dead ids are ignored.
        let r = remove_weights(&mut m, Some(&[VertId(99)]), None).unwrap();
        assert_eq!(r.vertices, 0);
    }
}
