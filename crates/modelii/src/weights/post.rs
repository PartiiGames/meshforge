//! Weight post-processing shared by `auto_weights` and `transfer_weights`
//! (design §3.5).
//!
//! Pipeline: solver columns are folded into a per-vertex running top-8
//! ([`TopK`], so peak memory is `O(n · batch)` and never `O(n · bones)`), then
//! optionally smoothed ([`smooth`]), then pruned, cut and normalised into the
//! engine format ([`finalize4`] / [`finalize8`]). Sparse weights are the core
//! [`SkinWeights`] type; `u8` quantisation is the core
//! [`quantize_weights_u8`].

use super::sparse::SymCsc;
use crate::skin::{prune_top_k, quantize_weights_u8, Influence, SkinWeights, MAX_INFLUENCES};

/// Four influences per vertex: joint indices and weights, weights descending
/// and summing to 1, unused slots `(0, 0.0)`.
pub type Influences4 = ([u16; 4], [f32; 4]);

/// Eight influences per vertex, same conventions as [`Influences4`].
pub type Influences8 = ([u16; 8], [f32; 8]);

/// Quantises weights to `u8` summing to exactly 255 (largest remainder, ties
/// by slot order). Same as [`quantize_weights_u8`]; this is the name in the
/// weights API.
pub fn quantize_u8_255(w: &[f32; 4]) -> [u8; 4] {
    quantize_weights_u8(w)
}

/// `u8` joint indices, or `None` if any index does not fit (more than 256
/// joints). three.js and glTF accept `UNSIGNED_BYTE` `JOINTS_0`.
pub fn joints_to_u8<const N: usize>(joints: &[[u16; N]]) -> Option<Vec<[u8; N]>> {
    if joints.iter().flatten().any(|&j| j > u8::MAX as u16) {
        return None;
    }
    Some(joints.iter().map(|j| j.map(|x| x as u8)).collect())
}

/// Per-vertex running top-`k` of bone weights (`k ≤ 8`).
///
/// Fold solver output column by column (or batch by batch); only the `k`
/// largest positive weights per vertex survive. Negative values are clamped
/// to zero and counted (the robust Laplacian should make that a no-op).
#[derive(Clone, Debug)]
pub struct TopK {
    k: usize,
    bone: Vec<u16>,
    w: Vec<f32>,
    /// Negative values seen (clamped to 0).
    pub negative_clamped: usize,
    /// Most negative value seen (0 if none).
    pub most_negative: f64,
}

impl TopK {
    /// Empty accumulator for `n` vertices keeping `k` (clamped to 1..=8) weights.
    pub fn new(n: usize, k: usize) -> TopK {
        let k = k.clamp(1, MAX_INFLUENCES);
        TopK {
            k,
            bone: vec![0; n * k],
            w: vec![0.0; n * k],
            negative_clamped: 0,
            most_negative: 0.0,
        }
    }

    /// Number of vertices.
    pub fn len(&self) -> usize {
        self.w.len() / self.k
    }

    /// True if there are no vertices.
    pub fn is_empty(&self) -> bool {
        self.w.is_empty()
    }

    /// Folds one bone's weight per vertex. `values[v]` belongs to vertex
    /// `rows[v]` if `rows` is given (a solve on a subset of vertices), else to
    /// vertex `v`.
    pub fn fold(&mut self, bone: u16, values: &[f64], rows: Option<&[u32]>) {
        for (i, &x) in values.iter().enumerate() {
            let v = rows.map_or(i, |r| r[i] as usize);
            self.push(v, bone, x);
        }
    }

    /// Folds a column-major batch `values` (`rows.len()` or `len()` rows,
    /// `bones.len()` columns).
    pub fn fold_batch(&mut self, bones: &[u16], values: &[f64], rows: Option<&[u32]>) {
        let n = rows.map_or(self.len(), |r| r.len());
        assert_eq!(values.len(), n * bones.len());
        for (c, &b) in bones.iter().enumerate() {
            self.fold(b, &values[c * n..(c + 1) * n], rows);
        }
    }

    /// Offers weight `x` of `bone` to vertex `v`.
    #[inline]
    pub fn push(&mut self, v: usize, bone: u16, x: f64) {
        if !(x > 0.0) {
            if x < 0.0 {
                self.negative_clamped += 1;
                self.most_negative = self.most_negative.min(x);
            }
            return;
        }
        let x = x as f32;
        let s = v * self.k;
        let slots = &mut self.w[s..s + self.k];
        let mut min_i = 0;
        for i in 1..slots.len() {
            if slots[i] < slots[min_i] {
                min_i = i;
            }
        }
        if x > slots[min_i] {
            slots[min_i] = x;
            self.bone[s + min_i] = bone;
        }
    }

    /// The accumulated weights as sparse [`SkinWeights`] (not normalised).
    pub fn into_skin_weights(self) -> SkinWeights {
        let n = self.len();
        let mut out = SkinWeights::default();
        let mut buf = Vec::with_capacity(self.k);
        for v in 0..n {
            buf.clear();
            for i in v * self.k..(v + 1) * self.k {
                if self.w[i] > 0.0 {
                    buf.push(Influence {
                        bone: self.bone[i],
                        weight: self.w[i],
                    });
                }
            }
            buf.sort_unstable_by(|a, b| b.weight.total_cmp(&a.weight).then(a.bone.cmp(&b.bone)));
            out.push(&buf).expect("at most 8 finite positive weights");
        }
        out
    }
}

/// Explicit Laplacian smoothing of sparse weights: `iterations` Jacobi steps
/// of `w ← (1 − λ)·w + λ·(Σ_j a_ij w_j / Σ_j a_ij)`, where `a_ij = −K_ij` are
/// the (non-negative) robust stiffness weights. Each vertex keeps its 8
/// largest influences. With `mask`, only vertices where `mask[v]` is true move
/// (the rest act as fixed boundary values).
pub fn smooth(
    weights: &mut SkinWeights,
    k: &SymCsc,
    iterations: usize,
    lambda: f32,
    mask: Option<&[bool]>,
) {
    let n = weights.len();
    assert_eq!(
        k.n(),
        n,
        "stiffness and weights must cover the same vertices"
    );
    let lambda = lambda.clamp(0.0, 1.0);
    let mut acc: Vec<(u16, f32)> = Vec::with_capacity(64);
    for _ in 0..iterations {
        let mut next = SkinWeights::default();
        for v in 0..n {
            if mask.is_some_and(|m| !m[v]) {
                next.push(weights.get(v)).expect("unchanged");
                continue;
            }
            acc.clear();
            let mut total = 0f64;
            for (j, a) in k.col(v) {
                if j == v || a >= 0.0 {
                    continue;
                }
                total += -a;
            }
            if total <= 0.0 {
                next.push(weights.get(v)).expect("unchanged");
                continue;
            }
            for i in weights.get(v) {
                add(&mut acc, i.bone, (1.0 - lambda) * i.weight);
            }
            for (j, a) in k.col(v) {
                if j == v || a >= 0.0 {
                    continue;
                }
                let s = (lambda as f64 * -a / total) as f32;
                for i in weights.get(j) {
                    add(&mut acc, i.bone, s * i.weight);
                }
            }
            acc.sort_unstable_by(|a, b| b.1.total_cmp(&a.1).then(a.0.cmp(&b.0)));
            acc.truncate(MAX_INFLUENCES);
            let infl: Vec<Influence> = acc
                .iter()
                .filter(|x| x.1 > 0.0)
                .map(|&(bone, weight)| Influence { bone, weight })
                .collect();
            next.push(&infl).expect("at most 8 finite positive weights");
        }
        *weights = next;
    }
}

#[inline]
fn add(acc: &mut Vec<(u16, f32)>, bone: u16, w: f32) {
    if let Some(e) = acc.iter_mut().find(|e| e.0 == bone) {
        e.1 += w;
    } else {
        acc.push((bone, w));
    }
}

/// Options for [`finalize4`] / [`finalize8`].
#[derive(Clone, Copy, Debug)]
pub struct FinalizeOptions {
    /// Influences kept per vertex before the cut (4, or 8 for the 8-wide output).
    pub max_influences: usize,
    /// Influences below this (after the top-k renormalisation) are dropped,
    /// then the rest renormalised. The largest influence is always kept.
    pub min_weight: f32,
}

impl Default for FinalizeOptions {
    fn default() -> Self {
        FinalizeOptions {
            max_influences: 4,
            min_weight: 0.01,
        }
    }
}

/// Counters from finalisation.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct FinalizeReport {
    /// Vertices with no influence at all (left as all zeros; quantisation
    /// binds them fully to joint 0).
    pub empty_rows: usize,
    /// Influences removed by the top-k prune.
    pub pruned: usize,
    /// Influences removed by the min-weight cut.
    pub cut: usize,
}

fn finalize_row<const N: usize>(
    infl: &[Influence],
    opts: &FinalizeOptions,
    rep: &mut FinalizeReport,
) -> ([u16; N], [f32; N]) {
    let mut buf = [Influence::default(); MAX_INFLUENCES];
    buf[..infl.len()].copy_from_slice(infl);
    let k = opts.max_influences.clamp(1, N);
    let positive = infl.iter().filter(|i| i.weight > 0.0).count();
    let mut n = prune_top_k(&mut buf[..infl.len()], k);
    rep.pruned += positive - n;
    // Min-weight cut, keeping the largest.
    let before = n;
    while n > 1 && buf[n - 1].weight < opts.min_weight {
        n -= 1;
    }
    rep.cut += before - n;
    let mut j = [0u16; N];
    let mut w = [0f32; N];
    if n == 0 {
        rep.empty_rows += 1;
        return (j, w);
    }
    let sum: f64 = buf[..n].iter().map(|i| i.weight as f64).sum();
    for i in 0..n {
        j[i] = buf[i].bone;
        w[i] = (buf[i].weight as f64 / sum) as f32;
    }
    (j, w)
}

/// Engine output, 4 influences per vertex: top-k prune, min-weight cut,
/// renormalise (in `f64`), weights descending, unused slots `(0, 0.0)`.
pub fn finalize4(
    weights: &SkinWeights,
    opts: &FinalizeOptions,
) -> (Vec<Influences4>, FinalizeReport) {
    let mut rep = FinalizeReport::default();
    let out = weights
        .iter()
        .map(|(_, i)| finalize_row::<4>(i, opts, &mut rep))
        .collect();
    (out, rep)
}

/// As [`finalize4`] with 8 slots (`max_influences` up to 8).
pub fn finalize8(
    weights: &SkinWeights,
    opts: &FinalizeOptions,
) -> (Vec<Influences8>, FinalizeReport) {
    let mut rep = FinalizeReport::default();
    let out = weights
        .iter()
        .map(|(_, i)| finalize_row::<8>(i, opts, &mut rep))
        .collect();
    (out, rep)
}

/// `u8` weights for every row (see [`quantize_u8_255`]).
pub fn quantize_all(rows: &[Influences4]) -> Vec<([u16; 4], [u8; 4])> {
    rows.iter().map(|(j, w)| (*j, quantize_u8_255(w))).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::prelude::*;

    fn inf(bone: u16, weight: f32) -> Influence {
        Influence { bone, weight }
    }

    #[test]
    fn topk_keeps_largest_and_counts_negatives() {
        let mut t = TopK::new(2, 2);
        t.fold(3, &[0.1, 0.5], None);
        t.fold(4, &[0.3, -0.01], None);
        t.fold(5, &[0.2, 0.0], None);
        t.fold_batch(&[6], &[0.05], Some(&[1]));
        assert_eq!(t.negative_clamped, 1);
        let sw = t.into_skin_weights();
        assert_eq!(sw.get(0), &[inf(4, 0.3), inf(5, 0.2)]);
        assert_eq!(sw.get(1), &[inf(3, 0.5), inf(6, 0.05)]);
    }

    #[test]
    fn finalize_prunes_cuts_normalises() {
        let mut sw = SkinWeights::new(3);
        sw.set(
            0,
            &[
                inf(1, 0.5),
                inf(2, 0.3),
                inf(3, 0.1),
                inf(4, 0.06),
                inf(5, 0.04),
            ],
        )
        .unwrap();
        sw.set(1, &[inf(7, 0.995), inf(8, 0.005)]).unwrap();
        let (rows, rep) = finalize4(&sw, &FinalizeOptions::default());
        assert_eq!(rows[0].0, [1, 2, 3, 4]);
        assert!((rows[0].1.iter().sum::<f32>() - 1.0).abs() < 1e-6);
        assert_eq!(rows[1], ([7, 0, 0, 0], [1.0, 0.0, 0.0, 0.0]));
        assert_eq!(rows[2], ([0; 4], [0.0; 4]));
        assert_eq!(
            rep,
            FinalizeReport {
                empty_rows: 1,
                pruned: 1,
                cut: 1
            }
        );
        let (rows8, _) = finalize8(
            &sw,
            &FinalizeOptions {
                max_influences: 8,
                min_weight: 0.0,
            },
        );
        assert_eq!(rows8[0].0[..5], [1, 2, 3, 4, 5]);
        let q = quantize_all(&rows);
        assert_eq!(q[1].1, [255, 0, 0, 0]);
    }

    #[test]
    fn smoothing_spreads_and_respects_mask() {
        // Path 0 - 1 - 2 with unit weights.
        let k = SymCsc::from_entries(3, &[1.0, 2.0, 1.0], &[(0, 1, -1.0), (1, 2, -1.0)]);
        let mut sw = SkinWeights::new(3);
        sw.set(0, &[inf(1, 1.0)]).unwrap();
        sw.set(1, &[inf(1, 1.0)]).unwrap();
        sw.set(2, &[inf(2, 1.0)]).unwrap();
        let mut a = sw.clone();
        smooth(&mut a, &k, 1, 0.5, None);
        assert_eq!(a.get(1), &[inf(1, 0.75), inf(2, 0.25)]);
        let mut b = sw.clone();
        smooth(&mut b, &k, 3, 0.5, Some(&[false, true, false]));
        assert_eq!(b.get(0), sw.get(0));
        assert_eq!(b.get(2), sw.get(2));
    }

    #[test]
    fn u8_joints() {
        assert_eq!(
            joints_to_u8(&[[1u16, 255, 0, 3]]),
            Some(vec![[1u8, 255, 0, 3]])
        );
        assert_eq!(joints_to_u8(&[[256u16, 0, 0, 0]]), None);
    }

    fn weights4() -> impl Strategy<Value = [f32; 4]> {
        prop_oneof![
            // General non-negative weights, some exactly zero.
            prop::array::uniform4(prop_oneof![Just(0.0f32), 0.0f32..1.0]),
            // Nearly one-hot.
            (0.9f32..1.0, 0.0f32..0.1).prop_map(|(a, b)| [a, b, 0.0, 0.0]),
            // Ties.
            (0.0f32..1.0).prop_map(|a| [a, a, a, a]),
        ]
    }

    // T6 (design §6.1): quantisation property tests.
    proptest! {
        #![proptest_config(ProptestConfig::with_cases(4096))]

        #[test]
        fn t6_sum_is_255(w in weights4()) {
            let q = quantize_u8_255(&w);
            prop_assert_eq!(q.iter().map(|&x| x as u32).sum::<u32>(), 255);
        }

        #[test]
        fn t6_error_within_one_step(w in weights4()) {
            let s: f32 = w.iter().sum();
            prop_assume!(s > 1e-6);
            let q = quantize_u8_255(&w);
            for k in 0..4 {
                let err = (q[k] as f32 / 255.0 - w[k] / s).abs();
                prop_assert!(err <= 1.0 / 255.0 + 1e-6, "slot {} err {} q {:?} w {:?}", k, err, q, w);
            }
        }

        #[test]
        fn t6_idempotent(w in weights4()) {
            let q = quantize_u8_255(&w);
            let back = q.map(|x| x as f32 / 255.0);
            prop_assert_eq!(quantize_u8_255(&back), q);
        }

        #[test]
        fn t6_finalized_rows_quantise_cleanly(
            raw in prop::collection::vec((0u16..130, 0.0f32..1.0), 0..8)
        ) {
            let infl: Vec<Influence> = raw.iter().map(|&(b, w)| inf(b, w)).collect();
            let mut sw = SkinWeights::new(1);
            // Duplicate bones are legal in the sparse type; keep the first.
            let mut seen = Vec::new();
            let uniq: Vec<Influence> = infl.into_iter().filter(|i| {
                let fresh = !seen.contains(&i.bone);
                seen.push(i.bone);
                fresh
            }).collect();
            sw.set(0, &uniq).unwrap();
            let (rows, _) = finalize4(&sw, &FinalizeOptions::default());
            let (j, w) = rows[0];
            let s: f32 = w.iter().sum();
            prop_assert!(s == 0.0 || (s - 1.0).abs() < 1e-6);
            prop_assert!(w.windows(2).all(|p| p[0] >= p[1]));
            for k in 0..4 {
                if w[k] == 0.0 { prop_assert_eq!(j[k], 0); }
            }
            let q = quantize_u8_255(&w);
            prop_assert_eq!(q.iter().map(|&x| x as u32).sum::<u32>(), 255);
        }
    }
}
