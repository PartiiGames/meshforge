//! Inside/outside classification of sub-triangle patches.
//!
//! A patch is a set of sub-triangles of one mesh connected across edges that
//! do not lie on the other mesh's surface; all of it is on the same side of
//! the other mesh. Each patch is labelled once:
//!
//! * at an edge `(u, v)` it shares with the other surface, by comparing the
//!   patch's half-plane with the wedge formed there by the other mesh's two
//!   faces (exact plane-side tests on the supporting planes);
//! * otherwise (a patch that only touches the other mesh at points, or not
//!   at all) by an exact ray-crossing count against the other mesh.

use super::exact::{orient2d_p3, side, HPoint, Plane, P3};
use super::input::Operand;
use super::{ekey, find, SubMesh};
use crate::hash::FxBuild;
use std::collections::HashMap;

/// Where a sub-triangle is relative to the other mesh.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Label {
    In,
    Out,
    /// On the other surface, facing the same way.
    Same,
    /// On the other surface, facing the opposite way.
    Opposite,
}

#[inline]
fn dkey(u: u32, v: u32) -> u64 {
    ((u as u64) << 32) | v as u64
}

fn directed_map(sm: &SubMesh) -> HashMap<u64, u32, FxBuild> {
    let mut m: HashMap<u64, u32, FxBuild> =
        HashMap::with_capacity_and_hasher(sm.tris.len() * 3, Default::default());
    for (t, tv) in sm.tris.iter().enumerate() {
        for i in 0..3 {
            m.insert(dkey(tv[i], tv[(i + 1) % 3]), t as u32);
        }
    }
    m
}

/// Labels every sub-triangle of mesh `s`.
pub(crate) fn label(ops: &[Operand; 2], subs: &[SubMesh], pts: &[HPoint], s: usize) -> Vec<Label> {
    let o = 1 - s;
    let (sm, so) = (&subs[s], &subs[o]);
    let n = sm.tris.len();
    if n == 0 {
        return Vec::new();
    }
    let mine = directed_map(sm);
    // Patches.
    let mut uf: Vec<u32> = (0..n as u32).collect();
    for (t, tv) in sm.tris.iter().enumerate() {
        for i in 0..3 {
            let (u, v) = (tv[i], tv[(i + 1) % 3]);
            if u > v || sm.cut.contains(&ekey(u, v)) {
                continue;
            }
            if let Some(&t2) = mine.get(&dkey(v, u)) {
                let (r1, r2) = (find(&mut uf, t as u32), find(&mut uf, t2));
                if r1 != r2 {
                    uf[r1.max(r2) as usize] = r1.min(r2);
                }
            }
        }
    }
    drop(mine);
    let root: Vec<u32> = (0..n as u32).map(|t| find(&mut uf, t)).collect();
    drop(uf);
    // Members of each patch, grouped.
    let mut order: Vec<u32> = (0..n as u32).collect();
    order.sort_unstable_by_key(|&t| root[t as usize]);
    let theirs = if sm.cut.is_empty() {
        HashMap::default()
    } else {
        directed_map(so)
    };
    let mut labels = vec![Label::Out; n];
    let mut i = 0;
    while i < n {
        let r = root[order[i] as usize];
        let mut j = i;
        while j < n && root[order[j] as usize] == r {
            j += 1;
        }
        let members = &order[i..j];
        let mut l = None;
        if !sm.cut.is_empty() {
            'search: for &t in members {
                let tv = sm.tris[t as usize];
                for k in 0..3 {
                    let (u, v) = (tv[k], tv[(k + 1) % 3]);
                    if !sm.cut.contains(&ekey(u, v)) {
                        continue;
                    }
                    let (Some(&b1), Some(&b2)) = (theirs.get(&dkey(u, v)), theirs.get(&dkey(v, u)))
                    else {
                        continue;
                    };
                    let pm = &ops[s].planes[sm.src[t as usize] as usize];
                    if let Some(x) = wedge(ops, so, o, pts, pm, tv[(k + 2) % 3], u, v, b1, b2) {
                        l = Some(x);
                        break 'search;
                    }
                }
            }
        }
        let l = l.unwrap_or_else(|| ray_label(ops, sm, s, pts, members));
        for &t in members {
            labels[t as usize] = l;
        }
        i = j;
    }
    labels
}

/// Classifies the half-plane of a sub-triangle `(u, v, wt)` against the
/// other mesh's faces `b1 ∋ u→v` and `b2 ∋ v→u` meeting at edge `(u, v)`.
#[allow(clippy::too_many_arguments)]
fn wedge(
    ops: &[Operand; 2],
    so: &SubMesh,
    o: usize,
    pts: &[HPoint],
    pm: &Plane,
    wt: u32,
    u: u32,
    v: u32,
    b1: u32,
    b2: u32,
) -> Option<Label> {
    let p1 = &ops[o].planes[so.src[b1 as usize] as usize];
    let p2 = &ops[o].planes[so.src[b2 as usize] as usize];
    if p1.is_degenerate() || p2.is_degenerate() {
        return None;
    }
    let t2 = so.tris[b2 as usize];
    let w2 = *t2.iter().find(|&&x| x != u && x != v)?;
    let wpt = &pts[wt as usize];
    let conv = side(p1, &pts[w2 as usize]);
    let s1 = side(p1, wpt);
    let s2 = side(p2, wpt);
    let dot =
        |a: &[i64; 3], b: &[i64; 3]| -> i128 { (0..3).map(|k| a[k] as i128 * b[k] as i128).sum() };
    Some(match conv {
        c if c < 0 => {
            if s1 == 0 && s2 == 0 {
                return None;
            } else if s1 == 0 && s2 < 0 {
                Label::Same
            } else if s2 == 0 && s1 < 0 {
                Label::Opposite
            } else if s1 < 0 && s2 < 0 {
                Label::In
            } else {
                Label::Out
            }
        }
        c if c > 0 => {
            if s1 == 0 && s2 == 0 {
                return None;
            } else if s1 == 0 && s2 > 0 {
                Label::Same
            } else if s2 == 0 && s1 > 0 {
                Label::Opposite
            } else if s1 < 0 || s2 < 0 {
                Label::In
            } else {
                Label::Out
            }
        }
        _ => {
            if dot(&p1.n, &p2.n) <= 0 {
                return None; // a zero-thickness fold
            }
            if s1 < 0 {
                Label::In
            } else if s1 > 0 {
                Label::Out
            } else if dot(&pm.n, &p1.n) > 0 {
                Label::Same
            } else {
                Label::Opposite
            }
        }
    })
}

/// Exact `((b-a)×(c-a))·(d-a)` sign for coordinates up to 2^33.
fn orient3d_w(a: &P3, b: &P3, c: &P3, d: &P3) -> i32 {
    let s = |p: &P3, q: &P3| {
        [
            (p[0] - q[0]) as i128,
            (p[1] - q[1]) as i128,
            (p[2] - q[2]) as i128,
        ]
    };
    let (u, v, w) = (s(b, a), s(c, a), s(d, a));
    let n = [
        u[1] * v[2] - u[2] * v[1],
        u[2] * v[0] - u[0] * v[2],
        u[0] * v[1] - u[1] * v[0],
    ];
    let x = n[0] * w[0] + n[1] * w[1] + n[2] * w[2];
    (x > 0) as i32 - (x < 0) as i32
}

/// Inside test of point `p` (coordinates scaled by `mult`) against operand
/// `op`: `Some(true)` inside, `Some(false)` outside, `None` on the surface or
/// undecidable.
fn ray_inside(op: &Operand, p: P3, mult: i64) -> Option<bool> {
    ray_winding(op, p, mult).map(|n| n > 0)
}

/// How many times `op` winds round `p`, see [`ray_inside`].
pub(crate) fn ray_winding(op: &Operand, p: P3, mult: i64) -> Option<i32> {
    let mut lo = [i64::MAX; 3];
    let mut hi = [i64::MIN; 3];
    for t in &op.tris {
        for &v in t {
            for k in 0..3 {
                lo[k] = lo[k].min(op.pos[v as usize][k] * mult);
                hi[k] = hi[k].max(op.pos[v as usize][k] * mult);
            }
        }
    }
    if op.tris.is_empty() || (0..3).any(|k| p[k] < lo[k] || p[k] > hi[k]) {
        return Some(0);
    }
    let mut seed: u64 = 0x9E37_79B9_7F4A_7C15 ^ (p[0] as u64).wrapping_mul(31);
    let mut rnd = || {
        seed = seed
            .wrapping_mul(6364136223846793005)
            .wrapping_add(1442695040888963407);
        ((seed >> 33) as i64 % (1 << 20)) - (1 << 19)
    };
    'attempt: for attempt in 0..48 {
        let axis = attempt % 3;
        let mut q = p;
        for k in 0..3 {
            q[k] += if k == axis { 1 << 31 } else { rnd() };
        }
        let mut wind = 0i32;
        for (t, tv) in op.tris.iter().enumerate() {
            if op.planes[t].is_degenerate() {
                continue;
            }
            let [a, b, c] = tv.map(|v| op.pos[v as usize].map(|x| x * mult));
            let sp = orient3d_w(&a, &b, &c, &p);
            let sq = orient3d_w(&a, &b, &c, &q);
            if sp == 0 {
                let pr = op.planes[t].projection();
                let o = [
                    orient2d_p3(pr, &a, &b, &p),
                    orient2d_p3(pr, &b, &c, &p),
                    orient2d_p3(pr, &c, &a, &p),
                ];
                if o.iter().all(|&x| x >= 0) {
                    return None;
                }
                continue;
            }
            if sq == 0 {
                continue 'attempt;
            }
            if sp == sq {
                continue;
            }
            let s = [
                orient3d_w(&p, &q, &a, &b),
                orient3d_w(&p, &q, &b, &c),
                orient3d_w(&p, &q, &c, &a),
            ];
            let pos = s.iter().all(|&x| x >= 0);
            let neg = s.iter().all(|&x| x <= 0);
            if !(pos || neg) {
                continue;
            }
            if s.contains(&0) {
                continue 'attempt;
            }
            wind += if sp < 0 { 1 } else { -1 };
        }
        return Some(wind);
    }
    None
}

/// Labels a patch that never meets the other surface along an edge.
fn ray_label(ops: &[Operand; 2], sm: &SubMesh, s: usize, pts: &[HPoint], members: &[u32]) -> Label {
    let other = &ops[1 - s];
    // Explicit vertices first, then centroids of input triangles (scaled by 3).
    for &t in members {
        for &v in &sm.tris[t as usize] {
            let p = &pts[v as usize];
            if p.is_explicit() {
                if let Some(inside) = ray_inside(other, p.p3(), 1) {
                    return if inside { Label::In } else { Label::Out };
                }
            }
        }
    }
    for &t in members {
        let tv = sm.tris[t as usize];
        if tv.iter().all(|&v| pts[v as usize].is_explicit()) {
            let c = tv.map(|v| pts[v as usize].p3());
            let p = [
                c[0][0] + c[1][0] + c[2][0],
                c[0][1] + c[1][1] + c[2][1],
                c[0][2] + c[1][2] + c[2][2],
            ];
            if let Some(inside) = ray_inside(other, p, 3) {
                return if inside { Label::In } else { Label::Out };
            }
        }
    }
    Label::Out
}
