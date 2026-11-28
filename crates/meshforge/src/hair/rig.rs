//! Binding cards to the head bone and `hair_{k}_{i}` chains (a small chain
//! rule: by arc length along the chain, blending with the parent bone over
//! the first half of each segment). Chains come from the guides, so every
//! tier of one groom gets the same skeleton.

use super::build::Prepared;
use super::geom::{dist, lerp3};
use super::lod::NS;
use super::{CardKind, HairCards, RigOptions};
use crate::math::{mat4_from_trs, Point3};
use crate::skin::Skeleton;
use std::collections::BTreeMap;

type Weights = Vec<([u16; 4], [f32; 4])>;

fn sector(p: Point3, center: Point3, n: u32) -> u32 {
    let a = (p[0] - center[0]).atan2(p[2] - center[2]); // 0 = front (+Z)
    let f = (a + std::f32::consts::PI) / (2.0 * std::f32::consts::PI);
    ((f * n as f32) as u32).min(n - 1)
}

/// Parses `hair_{k}_{i}`.
pub(crate) fn chain_bone(name: &str) -> Option<(u32, u32)> {
    let rest = name.rsplit(':').next()?.strip_prefix("hair_")?;
    let (k, i) = rest.split_once('_')?;
    Some((k.parse().ok()?, i.parse().ok()?))
}

/// Chains (joint positions then tip) of a skeleton's `hair_{k}_{i}` bones,
/// with their bone indices.
pub(crate) fn chains_of(sk: &Skeleton) -> BTreeMap<u32, Vec<(u32, u16, Point3)>> {
    let mut m: BTreeMap<u32, Vec<(u32, u16, Point3)>> = BTreeMap::new();
    for (bi, b) in sk.bones.iter().enumerate() {
        if let Some((k, i)) = chain_bone(&b.name) {
            m.entry(k).or_default().push((i, bi as u16, [b.bind[12], b.bind[13], b.bind[14]]));
        }
    }
    for v in m.values_mut() {
        v.sort_by_key(|x| x.0);
    }
    m
}

fn translate(p: Point3) -> [f32; 16] {
    mat4_from_trs(p, [0.0, 0.0, 0.0, 1.0], [1.0; 3])
}

/// Skeleton, per-vertex weights and chain polylines for `out`'s cards.
pub(crate) fn rig(
    out: &mut HairCards,
    st: &[Prepared],
    opts: &RigOptions,
    center: Point3,
    pivot: Point3,
) -> (Skeleton, Weights, Vec<Vec<Point3>>) {
    let mut sk = opts.skeleton.clone().unwrap_or_else(|| Skeleton::with_root("Root"));
    let head = match sk.find(&opts.head_bone) {
        Some(h) => h,
        None => match sk.bones.iter().position(|b| b.name.to_ascii_lowercase().ends_with("head")) {
            Some(h) => h as u16,
            None => {
                let parent = if sk.is_empty() { None } else { Some(0) };
                sk.add_bone(&opts.head_bone, parent, translate(pivot)).unwrap_or(0)
            }
        },
    };
    let joints = opts.joints.max(1);
    let mut chains = chains_of(&sk);
    if chains.is_empty() {
        // Generate from the long guides: one chain per azimuth sector.
        let n = if opts.chains == 0 { 8 } else { opts.chains };
        let mut acc: Vec<(Vec<Point3>, u32)> = vec![(vec![[0.0; 3]; NS], 0); n as usize];
        for s in st.iter().filter(|s| s.length > opts.rigid_length) {
            let k = sector(s.samples[0], center, n) as usize;
            for i in 0..NS {
                for c in 0..3 {
                    acc[k].0[i][c] += s.samples[i][c];
                }
            }
            acc[k].1 += 1;
        }
        let mut next = 0u32;
        for (sum, cnt) in acc {
            if cnt == 0 {
                continue;
            }
            let line: Vec<Point3> = sum.iter().map(|p| p.map(|c| c / cnt as f32)).collect();
            // Joints at equal arc fractions.
            let mut cum = [0.0f32; NS];
            for i in 1..NS {
                cum[i] = cum[i - 1] + dist(line[i - 1], line[i]);
            }
            let total = cum[NS - 1];
            let at = |s: f32| -> Point3 {
                let i = cum.partition_point(|&c| c < s).clamp(1, NS - 1);
                let l = cum[i] - cum[i - 1];
                let t = if l > 0.0 { (s - cum[i - 1]) / l } else { 0.0 };
                lerp3(line[i - 1], line[i], t.clamp(0.0, 1.0))
            };
            let mut parent = head;
            let mut list = Vec::new();
            for j in 0..joints {
                let p = at(total * j as f32 / joints as f32);
                let name = format!("hair_{next}_{j}");
                let b = sk.add_bone(&name, Some(parent), translate(p)).unwrap_or(head);
                list.push((j, b, p));
                parent = b;
            }
            // The tip rides on the last bone; keep it as the chain end.
            chains.insert(next, list);
            let tip = at(total);
            chains.get_mut(&next).expect("inserted").push((joints, u16::MAX, tip));
            next += 1;
        }
    }
    // Chain polylines (joints then tip) and their roots.
    let mut lines: Vec<(u32, Vec<(u16, Point3)>)> = Vec::new();
    for (k, v) in &chains {
        let mut l: Vec<(u16, Point3)> = v.iter().map(|x| (x.1, x.2)).collect();
        if l.last().is_some_and(|x| x.0 != u16::MAX) && l.len() >= 2 {
            // A rig from outside: extend past the last joint by one segment.
            let a = l[l.len() - 2].1;
            let b = l[l.len() - 1].1;
            l.push((u16::MAX, [2.0 * b[0] - a[0], 2.0 * b[1] - a[1], 2.0 * b[2] - a[2]]));
        }
        lines.push((*k, l));
    }
    let nv = out.positions.len();
    let mut w: Weights = vec![([head, 0, 0, 0], [1.0, 0.0, 0.0, 0.0]); nv];
    let nchains = lines.len() as u32;
    for c in out.cards.iter_mut() {
        if c.kind != CardKind::Guide || c.length <= opts.rigid_length || nchains == 0 {
            continue;
        }
        let rp = out.positions[c.first_vertex as usize];
        let rp2 = out.positions[c.first_vertex as usize + 1];
        let root = lerp3(rp, rp2, 0.5);
        // Nearest chain root.
        let (ci, _) = lines
            .iter()
            .enumerate()
            .map(|(i, l)| (i, dist(l.1[0].1, root)))
            .fold((0usize, f32::INFINITY), |a, b| if b.1 < a.1 { b } else { a });
        let line = &lines[ci].1;
        c.chain = Some(lines[ci].0);
        let mut acum = vec![0.0f32; line.len()];
        for i in 1..line.len() {
            acum[i] = acum[i - 1] + dist(line[i - 1].1, line[i].1);
        }
        let bones: Vec<u16> = line.iter().map(|x| x.0).filter(|&b| b != u16::MAX).collect();
        if bones.is_empty() {
            continue;
        }
        let mut s = 0.0f32;
        for r in 0..c.rows {
            let v = (c.first_vertex + 2 * r) as usize;
            if r > 0 {
                let pv = (c.first_vertex + 2 * (r - 1)) as usize;
                let m0 = lerp3(out.positions[pv], out.positions[pv + 1], 0.5);
                let m1 = lerp3(out.positions[v], out.positions[v + 1], 0.5);
                s += dist(m0, m1);
            }
            // Segment b of the chain holding arc length s.
            let nb = bones.len();
            let mut b = acum.partition_point(|&a| a <= s).saturating_sub(1);
            b = b.min(nb - 1);
            let seg = (acum.get(b + 1).copied().unwrap_or(acum[b]) - acum[b]).max(1e-6);
            let f = ((s - acum[b]) / seg).clamp(0.0, 1.0);
            let own = bones[b];
            let parent = if b == 0 { head } else { bones[b - 1] };
            let g = if f < 0.5 { 0.5 - f } else { 0.0 };
            let infl = if g > 0.0 {
                ([own, parent, 0, 0], [1.0 - g, g, 0.0, 0.0])
            } else {
                ([own, 0, 0, 0], [1.0, 0.0, 0.0, 0.0])
            };
            w[v] = infl;
            w[v + 1] = infl;
        }
    }
    let polylines = lines.into_iter().map(|(_, l)| l.into_iter().map(|x| x.1).collect()).collect();
    (sk, w, polylines)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_chain_names() {
        assert_eq!(chain_bone("hair_3_1"), Some((3, 1)));
        assert_eq!(chain_bone("rig:hair_0_12"), Some((0, 12)));
        assert_eq!(chain_bone("hair_x_1"), None);
        assert_eq!(chain_bone("Head"), None);
    }
}
