//! Straight segments between whole points: where they meet, exactly, and the
//! triangles between them.

use super::super::cdt::Cdt;
use super::super::exact::{lerp_point, HPoint, Proj};
use super::index::Segments;
use super::{KnifeError, Work};
use crate::mesh::NONE;
use std::cmp::Ordering;

pub(super) type P = [i64; 2];

/// Two points and what is known of the way between them.
pub(super) type Edge<T> = ([u32; 2], T);

/// `a / b` against `c / d` (positive denominators).
fn less(a: (i64, i64), b: (i64, i64)) -> Ordering {
    (a.0 as i128 * b.1 as i128).cmp(&(b.0 as i128 * a.1 as i128))
}

fn orient(a: P, b: P, c: P) -> i64 {
    (b[0] - a[0]) * (c[1] - a[1]) - (b[1] - a[1]) * (c[0] - a[0])
}

/// How far along `a-b` the point `c` of that line lies, if between them.
fn along(a: P, b: P, c: P) -> Option<(i64, i64)> {
    let k = usize::from((b[0] - a[0]).abs() < (b[1] - a[1]).abs());
    let (d, r) = (b[k] - a[k], c[k] - a[k]);
    let (d, r) = if d < 0 { (-d, -r) } else { (d, r) };
    (r > 0 && r < d).then_some((r, d))
}

/// Cuts the segments `segs` where they meet. Their ends are places in `pts`,
/// each an id and where it is, all of them apart. Returns the pieces, from id
/// to id the way their segment runs, and the new points: their ids count up
/// from `first` (past all others), and `new` is told where each is.
#[allow(clippy::type_complexity)]
pub(super) fn crossings<T: Copy>(
    segs: &[Edge<T>],
    pts: &[(u32, P)],
    first: u32,
    mut new: impl FnMut([f64; 2]),
    work: &mut Work,
) -> Result<(Vec<Edge<T>>, Vec<(u32, HPoint)>), KnifeError> {
    let ends = |i: usize| segs[i].0.map(|x| pts[x as usize].1);
    // On each segment: how far along, and what.
    let mut on: Vec<Vec<((i64, i64), u32)>> = vec![Vec::new(); segs.len()];
    let mut cross: Vec<(u32, HPoint)> = Vec::new();
    let index = (segs.len() > 64).then(|| {
        let seg = |i: usize| {
            let [a, b] = ends(i).map(|p| p.map(|x| x as f64));
            (a, b)
        };
        Segments::new(segs.len(), seg, 1.0)
    });
    let mut near: Vec<u32> = Vec::new();
    for i in 0..segs.len() {
        near.clear();
        match &index {
            None => near.extend(i as u32 + 1..segs.len() as u32),
            Some(x) => {
                let [a, b] = ends(i).map(|p| p.map(|x| x as f64));
                x.along(a, b, |j| near.push(j));
                work.step(near.len())?;
                near.retain(|&j| j > i as u32);
                near.sort_unstable();
                near.dedup();
            }
        }
        work.step(4 * near.len())?;
        let [a, b] = ends(i);
        for &j in &near {
            let j = j as usize;
            let [c, d] = ends(j);
            let apart =
                |k: usize| a[k].max(b[k]) < c[k].min(d[k]) || c[k].max(d[k]) < a[k].min(b[k]);
            if apart(0) || apart(1) {
                continue;
            }
            let (oc, od) = (orient(a, b, c), orient(a, b, d));
            let (oa, ob) = (orient(c, d, a), orient(c, d, b));
            for (o, p, q, k, x) in [
                (oc, [a, b], c, i, segs[j].0[0]),
                (od, [a, b], d, i, segs[j].0[1]),
                (oa, [c, d], a, j, segs[i].0[0]),
                (ob, [c, d], b, j, segs[i].0[1]),
            ] {
                if o == 0 {
                    if let Some(r) = along(p[0], p[1], q) {
                        work.crossing()?;
                        on[k].push((r, pts[x as usize].0));
                    }
                }
            }
            let apart = |x: i64, y: i64| x != 0 && y != 0 && (x < 0) != (y < 0);
            if apart(oc, od) && apart(oa, ob) {
                work.crossing()?;
                let part = |x: i64, y: i64| match x - y {
                    d if d < 0 => (-x, -d),
                    d => (x, d),
                };
                let (r, s) = (part(oa, ob), part(oc, od));
                let [p, q] = [a, b].map(|p| [p[0], p[1], 0]);
                let t = r.0 as f64 / r.1 as f64;
                new([0, 1].map(|k| a[k] as f64 + (b[k] - a[k]) as f64 * t));
                let id = first + cross.len() as u32;
                cross.push((id, lerp_point(&p, &q, r.0 as i128, r.1 as i128)));
                on[i].push((r, id));
                on[j].push((s, id));
            }
        }
    }
    // Several through one point: one, the first.
    let mut same: Vec<u32> = (0..cross.len() as u32).map(|k| first + k).collect();
    let find = |same: &[u32], mut x: u32| {
        while x >= first && same[(x - first) as usize] != x {
            x = same[(x - first) as usize];
        }
        x
    };
    for on in &mut on {
        on.sort_unstable_by(|a, b| less(a.0, b.0).then(a.1.cmp(&b.1)));
        for x in on.windows(2) {
            if less(x[0].0, x[1].0).is_eq() {
                let [a, b] = [x[0].1, x[1].1].map(|x| find(&same, x));
                if a != b {
                    same[(a.max(b) - first) as usize] = a.min(b);
                }
            }
        }
    }
    let mut out = Vec::with_capacity(segs.len());
    for ((c, what), on) in segs.iter().zip(&on) {
        let mut at = pts[c[0] as usize].0;
        for x in (on.iter().map(|x| x.1)).chain([pts[c[1] as usize].0]) {
            let x = find(&same, x);
            if x != at {
                out.push(([at, x], *what));
            }
            at = x;
        }
    }
    cross.retain(|x| find(&same, x.0) == x.0);
    Ok((out, cross))
}

/// The triangles, by ids and counter-clockwise, that fill the triangle with
/// its corners at the places `corners` of `pts` and have all `pts`, `cross`
/// and `edges` (what [`crossings`] gave) among their corners and sides.
pub(super) fn triangles<T>(
    pts: &[(u32, P)],
    corners: [u32; 3],
    cross: &[(u32, HPoint)],
    edges: &[Edge<T>],
    work: &mut Work,
) -> Result<Vec<[u32; 3]>, KnifeError> {
    let mut h: Vec<HPoint> = (pts.iter())
        .map(|p| HPoint::explicit(&[p.1[0], p.1[1], 0]))
        .collect();
    let mut ids: Vec<u32> = pts.iter().map(|p| p.0).collect();
    for (id, p) in cross {
        ids.push(*id);
        h.push(*p);
    }
    work.step(64 * h.len())?;
    let mut t = Cdt::new(&h, Proj { i: 0, j: 1, k: 2 }, corners);
    let wrong = |_| KnifeError::TooComplex;
    let mut local = vec![NONE; h.len()];
    for (k, &c) in (0..).zip(&corners) {
        local[c as usize] = k;
    }
    for i in 0..h.len() {
        if local[i] == NONE {
            local[i] = t.insert_point(i as u32).map_err(wrong)?;
        }
    }
    let mut by: Vec<(u32, u32)> = ids.iter().zip(0..).map(|(&x, i)| (x, i)).collect();
    by.sort_unstable();
    let of = |x: u32| {
        let k = by.binary_search_by_key(&x, |b| b.0).expect("one of them");
        local[by[k].1 as usize]
    };
    for (e, _) in edges {
        t.insert_constraint(of(e[0]), of(e[1])).map_err(wrong)?;
    }
    let tris = t.finish(true).tris;
    Ok((tris.iter()).map(|x| x.map(|i| ids[i as usize])).collect())
}
