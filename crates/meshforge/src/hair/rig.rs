//! Binding cards to the head bone and `hair_{k}_{i}` chains (a small chain
//! rule: by arc length along the chain, blending with the parent bone over
//! the first half of each segment). Chains come from the guides, so every
//! tier of one groom gets the same skeleton.

use super::build::Prepared;
use super::geom::{dist, lerp3, Grid, Surface};
use super::lod::NS;
use super::{CardKind, HairCards, RigOptions};
use crate::math::{mat4_from_trs, Point3};
use crate::skin::Skeleton;
use std::collections::BTreeMap;

type Weights = Vec<([u16; 4], [f32; 4])>;

/// Baby and fill cards (lying on the scalp, rigid by default) take the
/// weights of the nearest guide-card vertex within 20 mm, so they move
/// with the hair rooted around them instead of standing still beside it.
fn follow_lying(out: &HairCards, w: &mut Weights) {
    let mut guide = vec![false; out.positions.len()];
    for c in &out.cards {
        if c.kind == CardKind::Guide {
            for v in c.first_vertex..c.first_vertex + 2 * c.rows {
                guide[v as usize] = true;
            }
        }
    }
    let gv: Vec<u32> = (0..out.positions.len() as u32).filter(|&v| guide[v as usize]).collect();
    let boxes: Vec<(Point3, Point3)> = gv.iter().map(|&v| (out.positions[v as usize], out.positions[v as usize])).collect();
    let grid = Grid::build(&boxes, 0.01);
    let mut buf = Vec::new();
    let r = 0.02;
    for c in &out.cards {
        if !matches!(c.kind, CardKind::Baby | CardKind::Fill) {
            continue;
        }
        for v in c.first_vertex..c.first_vertex + 2 * c.rows {
            let p = out.positions[v as usize];
            grid.query([p[0] - r, p[1] - r, p[2] - r], [p[0] + r, p[1] + r, p[2] + r], &mut buf);
            let best = buf
                .iter()
                .map(|&i| (dist(out.positions[gv[i as usize] as usize], p), gv[i as usize]))
                .filter(|x| x.0 <= r)
                .min_by(|a, b| a.0.partial_cmp(&b.0).unwrap_or(std::cmp::Ordering::Equal).then(a.1.cmp(&b.1)));
            if let Some((_, g)) = best {
                w[v as usize] = w[g as usize];
            }
        }
    }
}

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
    head_s: Option<&Surface>,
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
    if chains.is_empty() && opts.add_chains {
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
    if opts.blend_chains && nchains > 0 {
        let k = if opts.chain_k == 0 { 2 } else { opts.chain_k as usize };
        let soft = if opts.chain_soft > 0.0 { opts.chain_soft } else { 0.01 };
        let hold = |p: Point3, buf: &mut Vec<u32>| -> f32 {
            let [d0, d1, strength] = opts.skull_hold;
            match head_s {
                Some(hs) if strength > 0.0 && d1 > d0 => {
                    let d = hs.closest(p, buf).map_or(f32::INFINITY, |h| h.dist);
                    let t = ((d - d0) / (d1 - d0)).clamp(0.0, 1.0);
                    1.0 - strength.clamp(0.0, 1.0) * (1.0 - t * t * (3.0 - 2.0 * t))
                }
                _ => 1.0,
            }
        };
        blend(out, &lines, head, opts.rigid_length, opts.root_pin, k, soft, &hold, opts.head_shift, opts.root_bind, opts.chain_sigma, &mut w);
        smooth_across(out, &mut w, opts.smooth_radius, opts.smooth_passes, opts.smooth_all_cards, opts.smooth_movers_only);
        if opts.follow_lying {
            follow_lying(out, &mut w);
        }
        if opts.crown_hold[1] > opts.crown_hold[0] {
            let top = st.iter().filter_map(|g| g.samples.first()).map(|p| p[1]).fold(f32::NEG_INFINITY, f32::max);
            crown_hold(out, &mut w, head, top - opts.crown_hold[0], top - opts.crown_hold[1], opts.crown_hold[2]);
        }
        let polylines = lines.into_iter().map(|(_, l)| l.into_iter().map(|x| x.1).collect()).collect();
        return (sk, w, polylines);
    }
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

/// Closest point of a polyline: (distance, segment, fraction along it).
fn closest_on_line(p: Point3, l: &[(u16, Point3)]) -> (f32, usize, f32) {
    let mut best = (f32::INFINITY, 0usize, 0.0f32);
    for i in 0..l.len().saturating_sub(1) {
        let (q, t) = super::geom::closest_on_seg(p, l[i].1, l[i + 1].1);
        let d = dist(p, q);
        if d < best.0 {
            best = (d, i, t);
        }
    }
    best
}

/// Chain weights of one point on one chain: hat functions centred on each
/// bone's segment midpoint (linear between joints), the head taking the
/// part above the chain root. Returns (bone, weight) pairs.
#[cfg(test)]
fn chain_weights(p: Point3, line: &[(u16, Point3)], head: u16) -> Vec<(u16, f32)> {
    chain_weights_shifted(p, line, head, 0.0)
}

/// [`chain_weights`] with the head's hat moved `shift` segments up the
/// chain: the head lets go of the hair sooner below the chain root.
fn chain_weights_shifted(p: Point3, line: &[(u16, Point3)], head: u16, shift: f32) -> Vec<(u16, f32)> {
    let bones: Vec<u16> = line.iter().map(|x| x.0).filter(|&b| b != u16::MAX).collect();
    let nb = bones.len();
    if nb == 0 || line.len() < 2 {
        return vec![(head, 1.0)];
    }
    let (_, i, f) = closest_on_line(p, line);
    // Position along the chain in segment units; above the root (eye level)
    // it goes negative with the height over it.
    let mut s = i as f32 + f;
    let root = line[0].1;
    let seg0 = dist(line[0].1, line[1].1).max(1e-4);
    if i == 0 && f <= 0.0 && p[1] > root[1] {
        s = -(p[1] - root[1]) / seg0;
    }
    let mut out: Vec<(u16, f32)> = Vec::new();
    let hw = (1.0 - (s + 0.5 + shift).abs()).max(0.0);
    if s < -0.5 {
        return vec![(head, 1.0)];
    }
    if hw > 0.0 {
        out.push((head, hw));
    }
    for (b, &bone) in bones.iter().enumerate() {
        let c = b as f32 + 0.5;
        let mut x = (1.0 - (s - c).abs()).max(0.0);
        if b + 1 == nb && s > c {
            x = 1.0;
        }
        if x > 0.0 {
            out.push((bone, x));
        }
    }
    let sum: f32 = out.iter().map(|x| x.1).sum();
    if sum <= 0.0 {
        return vec![(head, 1.0)];
    }
    out.iter().map(|&(b, x)| (b, x / sum)).collect()
}

/// Blended binding: every vertex of a long card mixes its two nearest
/// chains (inverse square distance to the chain polylines) and blends
/// linearly between joints, so neighbouring cards move together. Within
/// `pin` of the root (arc length along the card) the head takes over.
#[allow(clippy::too_many_arguments)]
fn blend(
    out: &mut HairCards,
    lines: &[(u32, Vec<(u16, Point3)>)],
    head: u16,
    rigid: f32,
    pin: f32,
    k_near: usize,
    soft: f32,
    hold: &dyn Fn(Point3, &mut Vec<u32>) -> f32,
    head_shift: f32,
    root_bind: [f32; 2],
    sigma: f32,
    w: &mut Weights,
) {
    let mut buf = Vec::new();
    for c in out.cards.iter_mut() {
        if c.kind != CardKind::Guide || c.length <= rigid {
            continue;
        }
        let mut primary: Option<(f32, u32)> = None;
        let f0 = c.first_vertex as usize;
        let mid = |r: usize| lerp3(out.positions[f0 + 2 * r], out.positions[f0 + 2 * r + 1], 0.5);
        let mut arc = vec![0.0f32; c.rows as usize];
        for r in 1..c.rows as usize {
            arc[r] = arc[r - 1] + dist(mid(r - 1), mid(r));
        }
        let root_d: Vec<(f32, usize)> = {
            let r = mid(0);
            let mut d: Vec<(f32, usize)> = lines.iter().enumerate().map(|(i, l)| (closest_on_line(r, &l.1).0, i)).collect();
            d.sort_by(|a, b| a.0.partial_cmp(&b.0).unwrap_or(std::cmp::Ordering::Equal).then(a.1.cmp(&b.1)));
            d
        };
        let root_bind_share = |a: f32| -> f32 {
            let [a0, a1] = root_bind;
            if a1 <= 0.0 {
                0.0
            } else if a <= a0 {
                1.0
            } else if a >= a1 {
                0.0
            } else {
                let t = (a - a0) / (a1 - a0);
                1.0 - t * t * (3.0 - 2.0 * t)
            }
        };
        for v in c.first_vertex as usize..(c.first_vertex + 2 * c.rows) as usize {
            let p = out.positions[v];
            // Share of the chains: 0 at the root, 1 past `pin`.
            let chain_share = if pin > 0.0 {
                let t = (arc[(v - f0) / 2] / pin).clamp(0.0, 1.0);
                t * t * (3.0 - 2.0 * t)
            } else {
                1.0
            } * hold(p, &mut buf);
            let mut d: Vec<(f32, usize)> = lines
                .iter()
                .enumerate()
                .map(|(i, l)| (closest_on_line(p, &l.1).0, i))
                .collect();
            d.sort_by(|a, b| a.0.partial_cmp(&b.0).unwrap_or(std::cmp::Ordering::Equal).then(a.1.cmp(&b.1)));
            if primary.is_none_or(|x| d[0].0 < x.0) {
                primary = Some((d[0].0, lines[d[0].1].0));
            }
            // The two nearest chains, inverse-square, less the third's
            // weight: a chain's share falls to zero just as it stops being
            // one of the two nearest, so weights stay continuous across the
            // groom (neighbouring cards move together, no clump flares out).
            let mix = |d: &[(f32, usize)]| -> Vec<(usize, f32)> {
                if sigma > 0.0 {
                    // A smooth field over every chain (Gaussian in the
                    // distance): no chain drops out of the mix abruptly, so
                    // neighbouring cards see nearly the same chains.
                    let mut g: Vec<(usize, f32)> = d.iter().take(8).map(|x| (x.1, (-(x.0 / sigma).powi(2)).exp())).collect();
                    let tot: f32 = g.iter().map(|x| x.1).sum();
                    if tot <= 1e-12 {
                        return vec![(d[0].1, 1.0)];
                    }
                    g.iter_mut().for_each(|x| x.1 /= tot);
                    return g;
                }
                let take = d.len().min(k_near.max(1));
                let floor = d.get(take).map_or(0.0, |x| 1.0 / (x.0 + soft).powi(2));
                let mut inv: Vec<f32> = d[..take].iter().map(|x| 1.0 / (x.0 + soft).powi(2) - floor).collect();
                if inv.iter().sum::<f32>() <= 1e-9 {
                    inv = vec![1.0; take];
                }
                let tot: f32 = inv.iter().sum();
                d[..take].iter().zip(inv).map(|(x, i)| (x.1, i / tot)).collect()
            };
            // The k nearest chains, inverse-square, less the next one's
            // weight: a chain's share falls to zero just as it stops being
            // one of the nearest, so weights stay continuous across the
            // groom (neighbouring cards move together, no clump flares out).
            let mut coef = mix(&d);
            // Near the root, the card's own chains (from its root) instead.
            let rt = root_bind_share(arc[(v - f0) / 2]);
            if rt > 0.0 {
                let rm = mix(&root_d);
                for c in coef.iter_mut() {
                    c.1 *= 1.0 - rt;
                }
                for (i, x) in rm {
                    match coef.iter_mut().find(|c| c.0 == i) {
                        Some(c) => c.1 += rt * x,
                        None => coef.push((i, rt * x)),
                    }
                }
            }
            let mut acc: Vec<(u16, f32)> = Vec::new();
            if chain_share < 1.0 {
                acc.push((head, 1.0 - chain_share));
            }
            for &(li, ck) in &coef {
                for (b, x) in chain_weights_shifted(p, &lines[li].1, head, head_shift) {
                    let x = x * ck * chain_share;
                    match acc.iter_mut().find(|a| a.0 == b) {
                        Some(a) => a.1 += x,
                        None => acc.push((b, x)),
                    }
                }
            }
            acc.sort_by(|a, b| b.1.partial_cmp(&a.1).unwrap_or(std::cmp::Ordering::Equal).then(a.0.cmp(&b.0)));
            acc.truncate(4);
            let sum: f32 = acc.iter().map(|x| x.1).sum::<f32>().max(1e-9);
            let mut j = [head, 0, 0, 0];
            let mut wt = [0.0f32; 4];
            for (k, &(b, x)) in acc.iter().enumerate() {
                j[k] = b;
                wt[k] = x / sum;
            }
            w[v] = (j, wt);
        }
        c.chain = primary.map(|x| x.1);
    }
}

/// Holds the crown still: a vertex at or above `y_full` takes the head's
/// weight (`strength` of it; 1: alone); below it the head's share eases out (smoothstep, so no
/// seam where the fade starts) to nothing at `y_free`. Applied after the
/// smoothing, so neighbours cannot mix chain weights back in.
fn crown_hold(out: &HairCards, w: &mut Weights, head: u16, y_full: f32, y_free: f32, strength: f32) {
    for (v, p) in out.positions.iter().enumerate() {
        let t = ((p[1] - y_free) / (y_full - y_free)).clamp(0.0, 1.0);
        let h = strength.clamp(0.0, 1.0) * t * t * (3.0 - 2.0 * t);
        if h <= 0.0 {
            continue;
        }
        let (j, x) = &mut w[v];
        let mut acc: Vec<(u16, f32)> = (0..4).filter(|&k| x[k] > 0.0).map(|k| (j[k], x[k] * (1.0 - h))).collect();
        match acc.iter_mut().find(|a| a.0 == head) {
            Some(a) => a.1 += h,
            None => acc.push((head, h)),
        }
        acc.sort_by(|a, b| b.1.partial_cmp(&a.1).unwrap_or(std::cmp::Ordering::Equal).then(a.0.cmp(&b.0)));
        acc.truncate(4);
        let sum: f32 = acc.iter().map(|a| a.1).sum::<f32>().max(1e-9);
        *j = [head, 0, 0, 0];
        *x = [0.0; 4];
        for (k, &(b, y)) in acc.iter().enumerate() {
            j[k] = b;
            x[k] = y / sum;
        }
    }
}

/// Averages each guide-card vertex's weights (every card's with `all`)
/// with those of up to 12 vertices of other cards within `radius` (`iters`
/// Jacobi passes, four influences kept): cards lying together get nearly
/// the same skinning, so a clump cannot swing out of the mass on a run.
/// With `movers`, only smoothed vertices count as neighbours.
fn smooth_across(out: &HairCards, w: &mut Weights, radius: f32, iters: u32, all: bool, movers: bool) {
    if iters == 0 || radius <= 0.0 {
        return;
    }
    let nv = out.positions.len();
    let mut vcard = vec![u32::MAX; nv];
    let mut moving = vec![false; nv];
    // Smoothed: every guide-card vertex but the root row, so short cards
    // lying on long ones (baby hairs, short layers) move with them; band
    // and fill cards too with `all` (else they stay on the head).
    for (ci, c) in out.cards.iter().enumerate() {
        for v in c.first_vertex..c.first_vertex + 2 * c.rows {
            vcard[v as usize] = ci as u32;
            moving[v as usize] = (all || c.kind == CardKind::Guide) && v >= c.first_vertex + 2;
        }
    }
    let boxes: Vec<(Point3, Point3)> = out.positions.iter().map(|p| (*p, *p)).collect();
    let grid = Grid::build(&boxes, radius);
    let mut buf = Vec::new();
    let mut nb: Vec<Vec<u32>> = vec![Vec::new(); nv];
    for v in 0..nv {
        if !moving[v] || vcard[v] == u32::MAX {
            continue;
        }
        let p = out.positions[v];
        grid.query([p[0] - radius, p[1] - radius, p[2] - radius], [p[0] + radius, p[1] + radius, p[2] + radius], &mut buf);
        let mut c: Vec<(f32, u32)> = buf
            .iter()
            .filter(|&&u| vcard[u as usize] != vcard[v] && vcard[u as usize] != u32::MAX && (!movers || moving[u as usize]))
            .map(|&u| (dist(p, out.positions[u as usize]), u))
            .filter(|x| x.0 <= radius)
            .collect();
        c.sort_by(|a, b| a.0.partial_cmp(&b.0).unwrap_or(std::cmp::Ordering::Equal).then(a.1.cmp(&b.1)));
        c.truncate(12);
        nb[v] = c.into_iter().map(|x| x.1).collect();
    }
    for _ in 0..iters {
        let prev = w.clone();
        for v in 0..nv {
            if nb[v].is_empty() {
                continue;
            }
            let mut acc: Vec<(u16, f32)> = Vec::new();
            let mut add_w = |x: &([u16; 4], [f32; 4]), k: f32| {
                for i in 0..4 {
                    if x.1[i] <= 0.0 {
                        continue;
                    }
                    match acc.iter_mut().find(|a| a.0 == x.0[i]) {
                        Some(a) => a.1 += x.1[i] * k,
                        None => acc.push((x.0[i], x.1[i] * k)),
                    }
                }
            };
            add_w(&prev[v], nb[v].len() as f32);
            for &u in &nb[v] {
                add_w(&prev[u as usize], 1.0);
            }
            acc.sort_by(|a, b| b.1.partial_cmp(&a.1).unwrap_or(std::cmp::Ordering::Equal).then(a.0.cmp(&b.0)));
            acc.truncate(4);
            let sum: f32 = acc.iter().map(|x| x.1).sum::<f32>().max(1e-9);
            let mut j = [prev[v].0[0], 0, 0, 0];
            let mut wt = [0.0f32; 4];
            for (k, &(b, x)) in acc.iter().enumerate() {
                j[k] = b;
                wt[k] = x / sum;
            }
            w[v] = (j, wt);
        }
    }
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

    #[test]
    fn chain_weights_are_linear_between_joints() {
        let line = vec![(1u16, [0.0, 1.0, 0.0]), (2, [0.0, 0.9, 0.0]), (u16::MAX, [0.0, 0.8, 0.0])];
        // Mid first segment: all bone 1.
        let w = chain_weights([0.0, 0.95, 0.0], &line, 0);
        assert_eq!(w, vec![(1, 1.0)]);
        // On joint 2 (between the midpoints): half and half.
        let w = chain_weights([0.0, 0.9, 0.0], &line, 0);
        assert!(w.iter().all(|x| (x.1 - 0.5).abs() < 1e-5) && w.len() == 2, "{w:?}");
        // Well above the root: head only. At the root: half head.
        assert_eq!(chain_weights([0.0, 1.2, 0.0], &line, 0), vec![(0, 1.0)]);
        let w = chain_weights([0.0, 1.0, 0.0], &line, 0);
        assert!((w[0].1 - 0.5).abs() < 1e-5 && w[0].0 == 0, "{w:?}");
        // Past the tip: the last bone.
        assert_eq!(chain_weights([0.0, 0.7, 0.0], &line, 0), vec![(2, 1.0)]);
    }
}
