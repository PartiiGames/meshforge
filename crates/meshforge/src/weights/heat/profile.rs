//! Trunk profile pass (design §20.14): after the clavicle pass, the
//! clavicles' and `UpperChest`'s shares of the trunk rows between the arm
//! roots are moved toward a target profile, front and back, from `Chest`'s
//! head up to the clavicle line.
//!
//! Why: on hlab's cast probe (26 tee cells more than 10° worse than
//! MakeHuman's weights with meshforge bf7ce02, design §20.14) the worst tee
//! edges sit beside the armpit, front and back. There the heat result and
//! the clavicle pass leave the clavicles 0.08–0.37 of the row where
//! MakeHuman's artist weights give 0–0.04, and give `UpperChest` 0–0.16
//! where MakeHuman gives 0.11–0.44. In a bend (`UpperChest`, the clavicles
//! and the arms turn together) the share that moves with `UpperChest` then
//! ramps from 0 at the midline to 1 at the arm instead of from about 0.25,
//! and the tee folds.
//!
//! The target is one table for every body, in coordinates that follow the
//! rig: `|x|` from the neck joint over the half span to that side's upper
//! arm joint (0..1, five bins), the height anchored on the spine joints
//! (`Chest`'s head 0, `UpperChest`'s head 1, the neck joint 2; five bands of
//! 0.5 from −0.5), front or back of the `Chest` joint. The constants are
//! summary statistics only: the median, over hlab's ten council cast bodies
//! (uncut skin, MakeHuman weights as hlab ships them), of the mean share in
//! each cell. MakeHuman's skin weights (`rigs/default_weights.mhw`,
//! makehumancommunity/makehuman a8bc2d5) are CC0 1.0. On the table, nine of
//! the ten bodies sit within 0.07 of it on average (the older 0.12 on
//! `UpperChest`).
//!
//! The rule only moves weight among `Chest`, the joint below it on the spine
//! chain (`Spine2`), `UpperChest` and the clavicles: the arm columns, the
//! neck and every other joint keep their weights, so the row still sums to
//! one. Inside the region (faded in over the last 0.15 of the half span, the
//! band below `Chest`'s head and the band under the clavicle line) each row
//! takes `strength · fade` of the way from its clavicle and `UpperChest`
//! shares to the target's, read bilinearly between bin centres and blended
//! between front and back over a few centimetres around the `Chest` joint's
//! depth; what is left of the pool goes to `Chest` and `Spine2` in their own
//! proportion. A continuous top-`k` follows on the rows it wrote.
//!
//! No diffusion: rows outside the region are never written.
//!
//! Design §20.14.4 (the combined form): only `UpperChest`'s share moves on
//! the trunk (the clavicle part broke every pose that moves the
//! clavicles, §20.14.3), a second table moves the clavicles' and the neck's
//! shares at the neck base (h 1.5–2.25, |x| 0–0.6 of the half span, front
//! or back of the neck joint), and a slot rule keeps every other column
//! exact: weight moves only within a pool (`Chest`, the joint below it and
//! `UpperChest` on the trunk; the clavicles, the neck joints and
//! `UpperChest` at the neck base), a joint new to the row takes a slot only
//! from the pool's own joints (the smallest pool joint is merged into the
//! largest one first), and a row with no slot to give is left as it is.
//! There is no top-`k` cut afterwards: it would move arm and clavicle
//! weight. The pass runs last among the body passes (after the face pass
//! and the final smoothing), so no later pass reads its rows.

use super::clavicle::soft_top_k;
use super::set_row;
use super::smoothstep;
use super::spine::SpineChain;
use crate::math::Point3;
use crate::skin::{Influence, SkinWeights};
use crate::weights::skeleton_roles::Rig;

/// MakeHuman's clavicle share (both clavicles), `[front, back][band][bin]`.
/// Bands: height −0.5..0, 0..0.5, 0.5..1, 1..1.5, 1.5..2 (`Chest` head 0,
/// `UpperChest` head 1, neck 2); bins: `|x|` / half span 0..0.2 … 0.8..1.
#[rustfmt::skip]
const CLAV: [[[f32; 5]; 5]; 2] = [
    [
        [0.000, 0.000, 0.000, 0.000, 0.000],
        [0.000, 0.000, 0.000, 0.000, 0.000],
        [0.003, 0.016, 0.010, 0.004, 0.000],
        [0.106, 0.151, 0.155, 0.166, 0.076],
        [0.068, 0.193, 0.384, 0.437, 0.370],
    ],
    [
        [0.000, 0.000, 0.000, 0.000, 0.000],
        [0.000, 0.000, 0.000, 0.000, 0.000],
        [0.000, 0.000, 0.000, 0.000, 0.000],
        [0.000, 0.000, 0.018, 0.041, 0.098],
        [0.010, 0.111, 0.242, 0.273, 0.315],
    ],
];

/// MakeHuman's `UpperChest` share, same layout as [`CLAV`].
#[rustfmt::skip]
const UPPER_CHEST: [[[f32; 5]; 5]; 2] = [
    [
        [0.000, 0.000, 0.000, 0.000, 0.000],
        [0.012, 0.041, 0.092, 0.069, 0.121],
        [0.173, 0.254, 0.202, 0.216, 0.224],
        [0.377, 0.302, 0.233, 0.223, 0.196],
        [0.450, 0.301, 0.234, 0.158, 0.088],
    ],
    [
        [0.000, 0.000, 0.000, 0.000, 0.000],
        [0.032, 0.049, 0.067, 0.094, 0.094],
        [0.284, 0.405, 0.361, 0.366, 0.334],
        [0.830, 0.848, 0.876, 0.815, 0.524],
        [0.807, 0.713, 0.585, 0.573, 0.355],
    ],
];

/// MakeHuman's clavicle share (both clavicles) at the neck base,
/// `[front, back][band][bin]` (front or back of the neck joint). Bands: h
/// 1.5–1.75, 1.75–2, 2–2.25; bins: `|x|` / half span 0–0.15 … 0.45–0.6.
/// Same source as [`CLAV`].
#[rustfmt::skip]
const NB_CLAV: [[[f32; 4]; 3]; 2] = [
    [
        [0.124, 0.263, 0.417, 0.476],
        [0.027, 0.083, 0.215, 0.390],
        [0.000, 0.000, 0.010, 0.075],
    ],
    [
        [0.013, 0.097, 0.097, 0.184],
        [0.005, 0.065, 0.180, 0.306],
        [0.000, 0.011, 0.081, 0.081],
    ],
];

/// MakeHuman's neck share (the neck joints and the head), same layout as
/// [`NB_CLAV`].
#[rustfmt::skip]
const NB_NECK: [[[f32; 4]; 3]; 2] = [
    [
        [0.109, 0.132, 0.067, 0.056],
        [0.427, 0.522, 0.524, 0.304],
        [0.402, 0.598, 0.794, 0.808],
    ],
    [
        [0.016, 0.004, 0.004, 0.004],
        [0.273, 0.270, 0.342, 0.218],
        [0.698, 0.739, 0.627, 0.627],
    ],
];

/// Bilinear read of the neck-base `[band][bin]` tables.
fn read_nb(t: &[[f32; 4]; 3], h: f32, xr: f32) -> f32 {
    let fb = ((h - 1.625) / 0.25).clamp(0.0, 2.0);
    let fx = ((xr - 0.075) / 0.15).clamp(0.0, 3.0);
    let (b0, x0) = (fb.floor() as usize, fx.floor() as usize);
    let (b1, x1) = ((b0 + 1).min(2), (x0 + 1).min(3));
    let (tb, tx) = (fb - b0 as f32, fx - x0 as f32);
    let a = t[b0][x0] * (1.0 - tx) + t[b0][x1] * tx;
    let c = t[b1][x0] * (1.0 - tx) + t[b1][x1] * tx;
    a * (1.0 - tb) + c * tb
}

/// Rebuilds a row: `keep` (entries outside the pool, unchanged) plus the
/// pool's new entries, within `k` slots. A pool joint that is new to the
/// row needs a free slot; while the row is over `k`, the pool's smallest
/// entry is merged into its largest one. `None` when the row cannot fit
/// (the caller leaves the row as it was).
fn fit(keep: &[Influence], mut pool: Vec<Influence>, k: usize) -> Option<Vec<Influence>> {
    pool.retain(|x| x.weight > 0.0);
    pool.sort_by(|a, b| b.weight.total_cmp(&a.weight).then(a.bone.cmp(&b.bone)));
    while keep.len() + pool.len() > k && pool.len() > 1 {
        let last = pool.pop().unwrap();
        pool[0].weight += last.weight;
    }
    if keep.len() + pool.len() > k {
        return None;
    }
    let mut out = keep.to_vec();
    out.extend(pool);
    Some(out)
}

/// Bilinear read of a `[band][bin]` table at height `h` and `xr`, between
/// bin centres (clamped at the edges).
fn read(t: &[[f32; 5]; 5], h: f32, xr: f32) -> f32 {
    let fb = ((h + 0.25) / 0.5).clamp(0.0, 4.0);
    let fx = ((xr - 0.1) / 0.2).clamp(0.0, 4.0);
    let (b0, x0) = (fb.floor() as usize, fx.floor() as usize);
    let (b1, x1) = ((b0 + 1).min(4), (x0 + 1).min(4));
    let (tb, tx) = (fb - b0 as f32, fx - x0 as f32);
    let a = t[b0][x0] * (1.0 - tx) + t[b0][x1] * tx;
    let c = t[b1][x0] * (1.0 - tx) + t[b1][x1] * tx;
    a * (1.0 - tb) + c * tb
}

/// The pass. `strength` in 0..=1 (0 = off). Returns the rows it wrote.
pub(super) fn trunk_profile_pass(
    w: &mut SkinWeights,
    pos: &[Point3],
    rig: &Rig,
    chain: Option<&SpineChain>,
    k_out: usize,
    strength: f32,
) -> Vec<bool> {
    let n = w.len().min(pos.len());
    let mut wrote = vec![false; n];
    if strength <= 0.0 || rig.shoulders.len() != 2 {
        return wrote;
    }
    let Some(chain) = chain else { return wrote };
    let js = chain.joints();
    if js.len() < 3 {
        return wrote;
    }
    let upper = js[js.len() - 1];
    let chest = js[js.len() - 2];
    let below = js[js.len() - 3];
    let Some(neck) = rig.shoulders[0].neck else { return wrote };
    if rig.shoulders.iter().any(|s| s.spine != upper) {
        return wrote;
    }
    let p = |j: u16| rig.pos[j as usize];
    let (cy, uy, ny) = (p(chest)[1], p(upper)[1], p(neck)[1]);
    if !(cy < uy && uy < ny) {
        return wrote;
    }
    let cx = p(neck)[0];
    let cz = p(chest)[2];
    let height = |y: f32| if y < uy { (y - cy) / (uy - cy) } else { 1.0 + (y - uy) / (ny - uy) };
    let clav_line = rig.shoulders.iter().map(|s| height(p(s.clavicle)[1])).fold(f32::MAX, f32::min);
    let mut buf: Vec<Influence> = Vec::with_capacity(12);
    for v in 0..n {
        let q = pos[v];
        let side = rig.shoulders.iter().find(|s| (q[0] - cx) * (p(s.arm)[0] - cx) > 0.0);
        let Some(sh) = side else { continue };
        let hx = (p(sh.arm)[0] - cx).abs();
        if hx <= 0.0 {
            continue;
        }
        let xr = (q[0] - cx).abs() / hx;
        let h = height(q[1]);
        let fade = (1.0 - smoothstep((xr - 0.85) / 0.15)) * smoothstep((h + 0.25) / 0.25) * (1.0 - smoothstep((h - (clav_line - 0.25)) / 0.25));
        if fade <= 0.0 {
            continue;
        }
        // front/back blend over ±0.1 of the half span around the Chest joint's depth
        let f = smoothstep((q[2] - cz) / (0.2 * hx) + 0.5);
        let tc = f * read(&CLAV[0], h, xr) + (1.0 - f) * read(&CLAV[1], h, xr);
        let tu = f * read(&UPPER_CHEST[0], h, xr) + (1.0 - f) * read(&UPPER_CHEST[1], h, xr);
        let row = w.get(v);
        let is_clav = |b: u16| rig.shoulders.iter().any(|s| s.clavicle == b);
        let mut c = 0.0f32;
        let (mut u, mut ch, mut bl) = (0.0f32, 0.0f32, 0.0f32);
        for x in row {
            if is_clav(x.bone) {
                c += x.weight;
            } else if x.bone == upper {
                u += x.weight;
            } else if x.bone == chest {
                ch += x.weight;
            } else if x.bone == below {
                bl += x.weight;
            }
        }
        let pool = c + u + ch + bl;
        if pool <= 1e-6 {
            continue;
        }
        let s = strength * fade;
        let mut c1 = (c + s * (tc - c)).max(0.0);
        let mut u1 = (u + s * (tu - u)).max(0.0);
        if c1 + u1 > pool {
            let k = pool / (c1 + u1);
            c1 *= k;
            u1 *= k;
        }
        let rest = pool - c1 - u1;
        let (ch1, bl1) = if ch + bl > 1e-9 { (rest * ch / (ch + bl), rest * bl / (ch + bl)) } else { (rest, 0.0) };
        buf.clear();
        for x in row {
            if !(is_clav(x.bone) || x.bone == upper || x.bone == chest || x.bone == below) {
                buf.push(*x);
            }
        }
        // the clavicle share: in the row's own proportion, or the row's side
        if c > 1e-9 {
            for x in row.iter().filter(|x| is_clav(x.bone)) {
                buf.push(Influence { bone: x.bone, weight: c1 * x.weight / c });
            }
        } else if c1 > 0.0 {
            buf.push(Influence { bone: sh.clavicle, weight: c1 });
        }
        for (b, x) in [(upper, u1), (chest, ch1), (below, bl1)] {
            if x > 0.0 {
                buf.push(Influence { bone: b, weight: x });
            }
        }
        set_row(w, v, &buf);
        wrote[v] = true;
    }
    soft_top_k(w, &wrote, k_out);
    wrote
}
