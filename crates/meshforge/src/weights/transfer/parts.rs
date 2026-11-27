//! Per-part rules applied after the transfer (design §4.6 step 6 and hlab's
//! answer 5): bracers and armour rigid to a joint, chains and pendants keep
//! the nearby skin weights, mantles smoothed with the arm share capped,
//! helmets blended into the head. hlab picks a mode per part and call.

use crate::skin::{Influence, SkinWeights, MAX_INFLUENCES};
use crate::weights::api::PartMode;
use crate::weights::laplacian::Laplacian;
use crate::weights::post::smooth;
use crate::weights::weld::Shells;

fn normalized_top8(acc: &mut Vec<(u16, f64)>) -> Vec<Influence> {
    acc.retain(|e| e.1 > 0.0 && e.1.is_finite());
    acc.sort_unstable_by(|a, b| b.1.total_cmp(&a.1).then(a.0.cmp(&b.0)));
    acc.truncate(MAX_INFLUENCES);
    let s: f64 = acc.iter().map(|e| e.1).sum();
    acc.iter()
        .map(|&(bone, w)| Influence {
            bone,
            weight: (w / s) as f32,
        })
        .collect()
}

fn add(acc: &mut Vec<(u16, f64)>, j: u16, w: f64) {
    if let Some(e) = acc.iter_mut().find(|e| e.0 == j) {
        e.1 += w;
    } else {
        acc.push((j, w));
    }
}

/// Applies `mode` to the selected welded vertices. Returns true if the part
/// is now rigid (for the report).
pub(crate) fn apply(
    mode: &PartMode,
    sel: &[bool],
    shells: &Shells,
    lap: Option<&Laplacian>,
    weights: &mut SkinWeights,
) -> bool {
    let n = sel.len();
    let mut acc: Vec<(u16, f64)> = Vec::new();
    match mode {
        PartMode::Transfer => false,
        PartMode::Rigid => {
            for s in 0..shells.count() as u32 {
                acc.clear();
                let mut any = false;
                for v in 0..n {
                    if sel[v] && shells.vert_shell[v] == s {
                        any = true;
                        let m = lap.map_or(1.0, |l| l.mass[v].max(0.0));
                        for i in weights.get(v) {
                            add(&mut acc, i.bone, m * i.weight as f64);
                        }
                    }
                }
                if !any || acc.is_empty() {
                    continue;
                }
                let row = normalized_top8(&mut acc);
                for v in 0..n {
                    if sel[v] && shells.vert_shell[v] == s {
                        weights.set(v, &row).ok();
                    }
                }
            }
            true
        }
        PartMode::RigidTo(j) => {
            let row = [Influence {
                bone: *j,
                weight: 1.0,
            }];
            for v in 0..n {
                if sel[v] {
                    weights.set(v, &row).ok();
                }
            }
            true
        }
        PartMode::CapJoints {
            joints,
            max_share,
            fallback,
            smoothing_iters,
        } => {
            if let Some(l) = lap {
                if *smoothing_iters > 0 {
                    smooth(
                        weights,
                        &l.stiffness,
                        *smoothing_iters as usize,
                        0.5,
                        Some(sel),
                    );
                }
            }
            let cap = max_share.clamp(0.0, 1.0) as f64;
            for v in 0..n {
                if !sel[v] {
                    continue;
                }
                let row = weights.get(v);
                let total: f64 = row.iter().map(|i| i.weight as f64).sum();
                if !(total > 0.0) {
                    continue;
                }
                let capped: f64 = row
                    .iter()
                    .filter(|i| joints.contains(&i.bone))
                    .map(|i| i.weight as f64)
                    .sum::<f64>()
                    / total;
                if capped <= cap {
                    continue;
                }
                let other = 1.0 - capped;
                let excess = capped - cap;
                acc.clear();
                for i in row {
                    let w = i.weight as f64 / total;
                    if joints.contains(&i.bone) {
                        add(&mut acc, i.bone, w * cap / capped);
                    } else {
                        add(&mut acc, i.bone, w + excess * w / other);
                    }
                }
                if other <= 0.0 {
                    add(&mut acc, *fallback, excess);
                }
                let r = normalized_top8(&mut acc);
                weights.set(v, &r).ok();
            }
            false
        }
        PartMode::BlendTo { joint, amount } => {
            let a = amount.clamp(0.0, 1.0) as f64;
            for v in 0..n {
                if !sel[v] {
                    continue;
                }
                acc.clear();
                let row = weights.get(v);
                let total: f64 = row.iter().map(|i| i.weight as f64).sum();
                if total > 0.0 {
                    for i in row {
                        add(&mut acc, i.bone, (1.0 - a) * i.weight as f64 / total);
                    }
                    add(&mut acc, *joint, a);
                } else {
                    add(&mut acc, *joint, 1.0);
                }
                let r = normalized_top8(&mut acc);
                weights.set(v, &r).ok();
            }
            a >= 1.0
        }
    }
}
