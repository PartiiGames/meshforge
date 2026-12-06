//! Strands -> clusters -> card strips -> atlas cells.

use super::cluster;
use super::{
    CardInfo, CardLod, CardOptions, CardsError, CardsReport, HairCards, StrandsRef,
    FEATURE_SAMPLES, MAX_CARDS, MAX_LODS, MAX_SEGMENTS,
};
use crate::math::{add, cross, dot, length, normalize, scale, sub, Point3, Vec3};

/// Wall clock where the target has one (`wasm32-unknown-unknown` does not).
struct Clock {
    #[cfg(not(all(target_arch = "wasm32", target_os = "unknown")))]
    t: std::time::Instant,
}

impl Clock {
    fn start() -> Clock {
        Clock {
            #[cfg(not(all(target_arch = "wasm32", target_os = "unknown")))]
            t: std::time::Instant::now(),
        }
    }
    #[allow(unused_variables, clippy::ptr_arg)]
    fn lap(&mut self, name: &'static str, out: &mut Vec<(&'static str, f32)>) {
        #[cfg(not(all(target_arch = "wasm32", target_os = "unknown")))]
        {
            let now = std::time::Instant::now();
            out.push((name, (now - self.t).as_secs_f32() * 1e3));
            self.t = now;
        }
    }
}

/// Most strands one card's shape statistics are taken from.
const STAT_MEMBERS: usize = 32;

/// A strand ready for the builder.
struct Prepared {
    /// Index of the strand in the input.
    index: u32,
    length: f32,
    radius: [f32; 2],
    normal: Vec3,
}

impl Prepared {
    fn points<'a>(&self, s: &StrandsRef<'a>) -> &'a [Point3] {
        let i = self.index as usize;
        &s.positions[s.offsets[i] as usize..s.offsets[i + 1] as usize]
    }
    /// Cumulative arc length at each point (from the flat table, which is
    /// indexed like the positions).
    fn cum<'a>(&self, s: &StrandsRef, cum: &'a [f32]) -> &'a [f32] {
        let i = self.index as usize;
        &cum[s.offsets[i] as usize..s.offsets[i + 1] as usize]
    }
}

/// Position at arc length `t` along `pts` (cumulative lengths `cum`),
/// walking forward from segment `*seg`.
fn at_arc(pts: &[Point3], cum: &[f32], t: f32, seg: &mut usize) -> Point3 {
    while *seg + 2 < pts.len() && cum[*seg + 1] < t {
        *seg += 1;
    }
    let l = cum[*seg + 1] - cum[*seg];
    let f = if l > 0.0 {
        ((t - cum[*seg]) / l).clamp(0.0, 1.0)
    } else {
        0.0
    };
    let (a, b) = (pts[*seg], pts[*seg + 1]);
    [
        a[0] + (b[0] - a[0]) * f,
        a[1] + (b[1] - a[1]) * f,
        a[2] + (b[2] - a[2]) * f,
    ]
}

fn finite3(p: Point3) -> bool {
    p.iter()
        .all(|c| c.is_finite() && c.abs() <= crate::MAX_COORDINATE)
}

fn validate(s: &StrandsRef, o: &CardOptions) -> Result<(), CardsError> {
    let bad = |m: String| Err(CardsError::BadInput(m));
    if s.offsets.is_empty() || s.offsets[0] != 0 {
        return bad("offsets must start at 0".into());
    }
    if s.offsets.windows(2).any(|w| w[1] < w[0]) {
        return bad("offsets must not decrease".into());
    }
    if *s.offsets.last().unwrap_or(&0) as usize != s.positions.len() {
        return bad("last offset must equal the point count".into());
    }
    let n = s.len();
    if !s.radius.is_empty() && s.radius.len() != n {
        return bad(format!(
            "radius has {} entries for {n} strands",
            s.radius.len()
        ));
    }
    if !s.root_normals.is_empty() && s.root_normals.len() != n {
        return bad(format!(
            "root_normals has {} entries for {n} strands",
            s.root_normals.len()
        ));
    }
    #[cfg(feature = "rayon")]
    let first_bad = {
        use rayon::prelude::*;
        s.positions.par_iter().position_first(|&p| !finite3(p))
    };
    #[cfg(not(feature = "rayon"))]
    let first_bad = s.positions.iter().position(|&p| !finite3(p));
    if let Some(i) = first_bad {
        return bad(format!("point {i} is not finite or beyond MAX_COORDINATE"));
    }
    let opt = |m: String| Err(CardsError::BadOption(m));
    if o.cards.len() > MAX_LODS {
        return opt(format!("at most {MAX_LODS} levels"));
    }
    if o.cards.iter().any(|&c| c == 0 || c > MAX_CARDS) {
        return opt(format!("cards must be 1..={MAX_CARDS}"));
    }
    if o.cards.windows(2).any(|w| w[1] > w[0]) {
        return opt("cards must not increase from one level to the next".into());
    }
    if o.max_segments.is_empty() || o.max_segments.iter().any(|&m| m == 0 || m > MAX_SEGMENTS) {
        return opt(format!(
            "max_segments must be 1..={MAX_SEGMENTS} (at least one value)"
        ));
    }
    if o.bend_tolerance.is_empty() || o.bend_tolerance.iter().any(|t| !t.is_finite() || *t < 0.0) {
        return opt("bend_tolerance must be finite and >= 0 (at least one value)".into());
    }
    if o.atlas_grid.iter().any(|&g| g == 0 || g > 4096) {
        return opt("atlas_grid must be 1..=4096 each way".into());
    }
    if o.atlas_rect.iter().any(|v| !v.is_finite() || v.abs() > 1e6) {
        return opt("atlas_rect must be finite".into());
    }
    let w_ok = |w: f32| w.is_finite() && (0.0..=crate::MAX_COORDINATE).contains(&w);
    if !w_ok(o.min_width) || !w_ok(o.max_width) {
        return opt("min_width and max_width must be finite and >= 0".into());
    }
    if !(0.0..=1.0).contains(&o.length_percentile) {
        return opt("length_percentile must be 0..=1".into());
    }
    Ok(())
}

/// Card counts per level for `n` usable strands.
fn lod_counts(n: usize, o: &CardOptions) -> Vec<u32> {
    if !o.cards.is_empty() {
        return o.cards.clone();
    }
    let c0 = (n.div_ceil(25)).clamp(1, 2000) as u32;
    vec![c0, (c0 / 3).max(1), (c0 / 9).max(1)]
}

fn pick<T: Copy>(v: &[T], lod: usize) -> T {
    v[lod.min(v.len() - 1)]
}

/// Any unit vector perpendicular to `t`.
fn any_perp(t: Vec3) -> Vec3 {
    let a = if t[0].abs() <= t[1].abs() && t[0].abs() <= t[2].abs() {
        [1.0, 0.0, 0.0]
    } else if t[1].abs() <= t[2].abs() {
        [0.0, 1.0, 0.0]
    } else {
        [0.0, 0.0, 1.0]
    };
    normalize(cross(t, a))
}

/// Main spread axis of `pts` around `c` in the plane across `t`, and how
/// clearly flat the spread is (0 round .. 1 a line).
fn spread_axis(pts: &[(Point3, f32)], c: Point3, t: Vec3) -> Option<(Vec3, f32)> {
    if pts.len() < 3 {
        return None;
    }
    let e1 = any_perp(t);
    let e2 = cross(t, e1);
    let (mut sxx, mut sxy, mut syy) = (0.0f64, 0.0f64, 0.0f64);
    for &(p, _) in pts {
        let d = sub(p, c);
        let (x, y) = (dot(d, e1) as f64, dot(d, e2) as f64);
        sxx += x * x;
        sxy += x * y;
        syy += y * y;
    }
    let tr = sxx + syy;
    if tr <= 1e-24 {
        return None;
    }
    let disc = ((sxx - syy) * (sxx - syy) * 0.25 + sxy * sxy).sqrt();
    let l1 = tr * 0.5 + disc;
    let l2 = tr * 0.5 - disc;
    // Eigenvector of l1.
    let (vx, vy) = if sxy.abs() > 1e-30 {
        (l1 - syy, sxy)
    } else if sxx >= syy {
        (1.0, 0.0)
    } else {
        (0.0, 1.0)
    };
    let axis = normalize(add(scale(e1, vx as f32), scale(e2, vy as f32)));
    if length(axis) < 0.5 {
        return None;
    }
    Some((axis, ((l1 - l2) / (l1 + l2)) as f32))
}

/// Rows kept by Douglas-Peucker on `c`, at most `max_seg` segments.
fn pick_rows(c: &[Point3], tol: f32, max_seg: usize) -> Vec<usize> {
    let mut rows = vec![0, c.len() - 1];
    while rows.len() - 1 < max_seg {
        let mut best = (tol, usize::MAX);
        for w in rows.windows(2) {
            let (a, b) = (c[w[0]], c[w[1]]);
            let ab = sub(b, a);
            let l2 = dot(ab, ab);
            for k in w[0] + 1..w[1] {
                let ap = sub(c[k], a);
                let f = if l2 > 0.0 {
                    (dot(ap, ab) / l2).clamp(0.0, 1.0)
                } else {
                    0.0
                };
                let d = length(sub(ap, scale(ab, f)));
                if d > best.0 {
                    best = (d, k);
                }
            }
        }
        if best.1 == usize::MAX {
            break;
        }
        let pos = rows.partition_point(|&r| r < best.1);
        rows.insert(pos, best.1);
    }
    rows
}

fn quantile(sorted: &[f32], q: f32) -> f32 {
    if sorted.is_empty() {
        return 0.0;
    }
    let i = (q * (sorted.len() - 1) as f32).round() as usize;
    sorted[i.min(sorted.len() - 1)]
}

/// Quantile `q` of `v` (nearest rank), reordering `v`.
fn select_quantile(v: &mut [f32], q: f32) -> f32 {
    if v.is_empty() {
        return 0.0;
    }
    let i = ((q * (v.len() - 1) as f32).round() as usize).min(v.len() - 1);
    *v.select_nth_unstable_by(i, f32::total_cmp).1
}

/// One card before atlas placement: rows of (left, right) with `v` in 0..1.
struct Strip {
    pos: Vec<Point3>,
    nrm: Vec<Vec3>,
    tan: Vec<[f32; 4]>,
    v: Vec<f32>,
    strands: u32,
    length: f32,
    max_width: f32,
}

fn build_strip(
    s: &StrandsRef,
    cum: &[f32],
    prep: &[Prepared],
    members: &[u32],
    o: &CardOptions,
    lod: usize,
) -> Strip {
    let max_seg = pick(&o.max_segments, lod) as usize;
    let tol_frac = pick(&o.bend_tolerance, lod);
    // Dense samples along the clump: enough for the row cap to pick from.
    let ns = (max_seg + 2).max(6);
    let mut lens: Vec<f32> = members.iter().map(|&m| prep[m as usize].length).collect();
    lens.sort_by(f32::total_cmp);
    let lcard = quantile(&lens, o.length_percentile).max(lens[0]);
    let nsum = members
        .iter()
        .fold([0.0f32; 3], |a, &m| add(a, prep[m as usize].normal));
    // Shape statistics from at most STAT_MEMBERS strands (an even stride of
    // big clumps; coarse levels merge many).
    let stat: Vec<u32> = if members.len() <= STAT_MEMBERS {
        members.to_vec()
    } else {
        (0..STAT_MEMBERS)
            .map(|i| members[i * members.len() / STAT_MEMBERS])
            .collect()
    };
    // Member points at matching arc lengths (none past a strand's tip), and
    // tips that ended within the last two samples, sample-major in two flat
    // grids of `cap` slots per sample.
    let cap = stat.len();
    let mut at_buf = vec![([0.0f32; 3], 0.0f32); ns * cap];
    let mut at_n = vec![0usize; ns];
    let mut tip_buf = vec![([0.0f32; 3], 0.0f32); ns * cap];
    let mut tip_n = vec![0usize; ns];
    let step = lcard / (ns - 1) as f32;
    for &m in &stat {
        let p = &prep[m as usize];
        let pts = p.points(s);
        let mut seg = 0usize;
        for k in 0..ns {
            let t = step * k as f32;
            if t > p.length * (1.0 + 1e-5) && k > 0 {
                // Tips still count towards the width there (so the card
                // covers them).
                if t - 2.0 * step < p.length {
                    tip_buf[k * cap + tip_n[k]] = (*pts.last().unwrap_or(&pts[0]), p.radius[1]);
                    tip_n[k] += 1;
                    continue;
                }
                break;
            }
            let f = (t / p.length).min(1.0);
            let r = p.radius[0] + (p.radius[1] - p.radius[0]) * f;
            at_buf[k * cap + at_n[k]] = (at_arc(pts, p.cum(s, cum), t.min(p.length), &mut seg), r);
            at_n[k] += 1;
        }
    }
    let at: Vec<&[(Point3, f32)]> = (0..ns)
        .map(|k| &at_buf[k * cap..k * cap + at_n[k]])
        .collect();
    let tips: Vec<&[(Point3, f32)]> = (0..ns)
        .map(|k| &tip_buf[k * cap..k * cap + tip_n[k]])
        .collect();
    let nroot = {
        let n = normalize(nsum);
        if length(n) > 0.5 {
            n
        } else {
            [0.0, 1.0, 0.0]
        }
    };
    let cl: Vec<Point3> = at
        .iter()
        .map(|v| {
            let mut c = [0.0f32; 3];
            for (p, _) in v.iter() {
                c = add(c, *p);
            }
            scale(c, 1.0 / v.len().max(1) as f32)
        })
        .collect();
    // Tangents.
    let tang: Vec<Vec3> = (0..ns)
        .map(|k| {
            let (a, b) = (cl[k.saturating_sub(1)], cl[(k + 1).min(ns - 1)]);
            let t = normalize(sub(b, a));
            if length(t) > 0.5 {
                t
            } else {
                nroot
            }
        })
        .collect();
    // Width axes: flat on the surface at the root, transported, leaning to
    // the clump's own flat direction.
    let mut wax: Vec<Vec3> = Vec::with_capacity(ns);
    for k in 0..ns {
        let t = tang[k];
        let spread = spread_axis(at[k], cl[k], t);
        let mut w = if k == 0 {
            let a = cross(nroot, t);
            if length(a) > 0.2 {
                normalize(a)
            } else if let Some((ax, _)) = spread {
                ax
            } else {
                any_perp(t)
            }
        } else {
            let p = wax[k - 1];
            let w = normalize(sub(p, scale(t, dot(p, t))));
            if length(w) > 0.5 {
                w
            } else {
                any_perp(t)
            }
        };
        if k > 0 {
            if let Some((mut ax, conf)) = spread {
                if dot(ax, w) < 0.0 {
                    ax = scale(ax, -1.0);
                }
                let beta = 0.5 * conf * conf;
                let b = add(scale(w, 1.0 - beta), scale(ax, beta));
                let b = normalize(sub(b, scale(t, dot(b, t))));
                if length(b) > 0.5 {
                    w = b;
                }
            }
        } else if dot(cross(t, w), nroot) < 0.0 {
            w = scale(w, -1.0);
        }
        wax.push(w);
    }
    // Width and centre offset per sample.
    let maxw = if o.max_width > 0.0 {
        o.max_width
    } else {
        f32::INFINITY
    };
    let mut width = vec![0.0f32; ns];
    let mut off = vec![0.0f32; ns];
    let mut pr: Vec<f32> = Vec::with_capacity(2 * members.len().min(STAT_MEMBERS));
    for k in 0..ns {
        pr.clear();
        pr.extend(
            at[k]
                .iter()
                .chain(tips[k])
                .map(|(p, _)| dot(sub(*p, cl[k]), wax[k])),
        );
        let rmean = at[k].iter().map(|p| p.1).sum::<f32>() / at[k].len().max(1) as f32;
        let (q0, q1) = (
            select_quantile(&mut pr, 0.05),
            select_quantile(&mut pr, 0.95),
        );
        width[k] = ((q1 - q0) + 2.0 * rmean).clamp(o.min_width, maxw.max(o.min_width));
        off[k] = (q0 + q1) * 0.5;
    }
    for arr in [&mut width, &mut off] {
        let src = arr.clone();
        for k in 1..ns - 1 {
            arr[k] = 0.25 * src[k - 1] + 0.5 * src[k] + 0.25 * src[k + 1];
        }
    }
    // Taper limit: towards the tip only a few strands are left to measure,
    // so the width may not drop below 80 % of the previous sample's.
    for k in 1..ns {
        width[k] = width[k].max(width[k - 1] * 0.8).min(maxw.max(o.min_width));
    }
    let centre: Vec<Point3> = (0..ns).map(|k| add(cl[k], scale(wax[k], off[k]))).collect();
    let rows = pick_rows(&centre, tol_frac * lcard, max_seg);
    // Arc length along the card centre for v.
    let mut cum = vec![0.0f32; ns];
    for k in 1..ns {
        cum[k] = cum[k - 1] + length(sub(centre[k], centre[k - 1]));
    }
    let total = cum[ns - 1].max(1e-30);
    let mut st = Strip {
        pos: Vec::with_capacity(rows.len() * 2),
        nrm: Vec::with_capacity(rows.len() * 2),
        tan: Vec::with_capacity(rows.len() * 2),
        v: Vec::with_capacity(rows.len()),
        strands: members.len() as u32,
        length: cum[ns - 1],
        max_width: 0.0,
    };
    // Per row: centre, width axis, tangent, half width, normal.
    let rc: Vec<Point3> = rows.iter().map(|&k| centre[k]).collect();
    // Row tangents from the neighbouring rows (not the dense samples), so
    // the normals agree with the quads actually built.
    let nr = rows.len();
    let rt: Vec<Vec3> = (0..nr)
        .map(|j| {
            let t = normalize(sub(rc[(j + 1).min(nr - 1)], rc[j.saturating_sub(1)]));
            if length(t) > 0.5 {
                t
            } else {
                tang[rows[j]]
            }
        })
        .collect();
    let mut rw: Vec<Vec3> = rows
        .iter()
        .zip(&rt)
        .map(|(&k, &t)| {
            let w = normalize(sub(wax[k], scale(t, dot(wax[k], t))));
            if length(w) > 0.5 {
                w
            } else {
                any_perp(t)
            }
        })
        .collect();
    let mut rh: Vec<f32> = rows.iter().map(|&k| width[k] * 0.5).collect();
    let normal_of = |w: Vec3, t: Vec3| {
        let n = normalize(cross(t, w));
        if length(n) > 0.5 {
            n
        } else {
            nroot
        }
    };
    // Facing: the side that looks away from a point below the root (one
    // card length down the root normal), summed over the rows, so cards on
    // strands that leave the surface steeply still face outwards.
    let inside = sub(rc[0], scale(nroot, lcard.max(1e-6)));
    let score: f32 = (0..nr)
        .map(|j| dot(normal_of(rw[j], rt[j]), normalize(sub(rc[j], inside))))
        .sum();
    if score < 0.0 {
        rw.iter_mut().for_each(|w| *w = scale(*w, -1.0));
    }
    // Unfold: where a segment's quad would face against its row normal (a
    // wide card in a tight bend or a fast turn), narrow both rows, and as a
    // last resort carry the width axis over from the previous row.
    let folded = |r: usize, rw: &[Vec3], rh: &[f32]| {
        let n = normal_of(rw[r], rt[r]);
        let (l0, r0) = (
            sub(rc[r], scale(rw[r], rh[r])),
            add(rc[r], scale(rw[r], rh[r])),
        );
        let (l1, r1) = (
            sub(rc[r + 1], scale(rw[r + 1], rh[r + 1])),
            add(rc[r + 1], scale(rw[r + 1], rh[r + 1])),
        );
        let fa = normalize(cross(sub(l1, l0), sub(r0, l0)));
        let fb = normalize(cross(sub(l1, r0), sub(r1, r0)));
        dot(fa, n) < 0.05 || dot(fb, n) < 0.05
    };
    for _sweep in 0..4 {
        let mut any = false;
        for r in 0..nr - 1 {
            if !folded(r, &rw, &rh) {
                continue;
            }
            any = true;
            let p = rw[r];
            let t = rt[r + 1];
            let w = normalize(sub(p, scale(t, dot(p, t))));
            if length(w) > 0.5 && dot(w, rw[r + 1]) < 0.999 {
                let keep = rw[r + 1];
                rw[r + 1] = w;
                if folded(r, &rw, &rh) {
                    rw[r + 1] = keep;
                }
            }
            let mut tries = 0;
            while folded(r, &rw, &rh) && tries < 10 {
                rh[r] *= 0.7;
                rh[r + 1] *= 0.7;
                tries += 1;
            }
        }
        if !any {
            break;
        }
    }
    for (j, &k) in rows.iter().enumerate() {
        let (w, t) = (rw[j], rt[j]);
        let n = normal_of(w, t);
        let sign = if dot(cross(n, w), t) >= 0.0 {
            1.0
        } else {
            -1.0
        };
        let hw = rh[j];
        st.pos.push(sub(rc[j], scale(w, hw)));
        st.pos.push(add(rc[j], scale(w, hw)));
        for _ in 0..2 {
            st.nrm.push(n);
            st.tan.push([w[0], w[1], w[2], sign]);
        }
        st.v.push(cum[k] / total);
        st.max_width = st.max_width.max(2.0 * hw);
    }
    st
}

/// Builds cards at every level of detail from `strands`.
pub fn cards_from_strands(
    strands: StrandsRef,
    opts: &CardOptions,
) -> Result<HairCards, CardsError> {
    let mut clock = Clock::start();
    let mut timings = Vec::new();
    validate(&strands, opts)?;
    clock.lap("validate", &mut timings);
    let n = strands.len();
    // Cumulative arc length per point, flat like the positions: segment
    // lengths in parallel, then a running sum per strand.
    let npts = strands.positions.len();
    let seglen = |j: usize| -> f32 {
        if j == 0 {
            0.0
        } else {
            length(sub(strands.positions[j], strands.positions[j - 1]))
        }
    };
    #[cfg(feature = "rayon")]
    let mut cum: Vec<f32> = {
        use rayon::prelude::*;
        (0..npts).into_par_iter().map(seglen).collect()
    };
    #[cfg(not(feature = "rayon"))]
    let mut cum: Vec<f32> = (0..npts).map(seglen).collect();
    for i in 0..n {
        let (a, b) = (strands.offsets[i] as usize, strands.offsets[i + 1] as usize);
        if a < b {
            cum[a] = 0.0;
            for j in a + 1..b {
                cum[j] += cum[j - 1];
            }
        }
    }
    let prep_one = |i: usize| -> Option<Prepared> {
        let (a, b) = (strands.offsets[i] as usize, strands.offsets[i + 1] as usize);
        if b < a + 2 {
            return None;
        }
        let len = cum[b - 1];
        if !(len > 0.0 && len.is_finite()) {
            return None;
        }
        let normal = strands
            .root_normals
            .get(i)
            .map(|&v| normalize(v))
            .filter(|v| length(*v) > 0.5)
            .unwrap_or([0.0; 3]);
        Some(Prepared {
            index: i as u32,
            length: len,
            radius: strands.radius_of(i),
            normal,
        })
    };
    let mut prep: Vec<Prepared> = (0..n).filter_map(prep_one).collect();
    // Estimated root normals: away from the centre of all roots.
    if prep.iter().any(|p| p.normal == [0.0; 3]) {
        let mut c = [0.0f64; 3];
        for p in &prep {
            let r = p.points(&strands)[0];
            for k in 0..3 {
                c[k] += r[k] as f64;
            }
        }
        let inv = 1.0 / prep.len().max(1) as f64;
        let c = [
            (c[0] * inv) as f32,
            (c[1] * inv) as f32,
            (c[2] * inv) as f32,
        ];
        for p in prep.iter_mut().filter(|p| p.normal == [0.0; 3]) {
            let pts = p.points(&strands);
            let mut v = normalize(sub(pts[0], c));
            if length(v) < 0.5 {
                v = normalize(sub(pts[1], pts[0]));
            }
            p.normal = if length(v) > 0.5 { v } else { [0.0, 1.0, 0.0] };
        }
    }
    let counts = lod_counts(prep.len(), opts);
    let mut report = CardsReport {
        strands: n as u32,
        skipped: (n - prep.len()) as u32,
        ..Default::default()
    };
    if prep.is_empty() {
        let lods = counts
            .iter()
            .map(|_| CardLod {
                strand_card: vec![u32::MAX; n],
                ..Default::default()
            })
            .collect::<Vec<_>>();
        report.cards = vec![0; lods.len()];
        report.triangles = vec![0; lods.len()];
        return Ok(HairCards { lods, report });
    }
    // Features: FEATURE_SAMPLES points uniform in arc length.
    let d = FEATURE_SAMPLES * 3;
    let mut feats = vec![0.0f32; prep.len() * d];
    let feat_one = |(row, p): (&mut [f32], &Prepared)| {
        let pts = p.points(&strands);
        let mut seg = 0usize;
        for k in 0..FEATURE_SAMPLES {
            let t = p.length * k as f32 / (FEATURE_SAMPLES - 1) as f32;
            let q = at_arc(pts, p.cum(&strands, &cum), t, &mut seg);
            row[k * 3..k * 3 + 3].copy_from_slice(&q);
        }
    };
    #[cfg(feature = "rayon")]
    {
        use rayon::prelude::*;
        feats
            .par_chunks_mut(d)
            .zip(prep.par_iter())
            .for_each(feat_one);
    }
    #[cfg(not(feature = "rayon"))]
    feats.chunks_mut(d).zip(prep.iter()).for_each(feat_one);
    clock.lap("prepare", &mut timings);
    // Big sets: the tree is grown on an even stride of the strands (at
    // least 8192, 4 per finest card, an eighth of all), then every other
    // strand walks down its split planes.
    let np = prep.len();
    let ns = np.min(8192.max(4 * counts[0] as usize).max(np / 8));
    let sample: Vec<u32> = if ns >= np {
        (0..np as u32).collect()
    } else {
        (0..ns).map(|i| (i * np / ns) as u32).collect()
    };
    let tree = cluster::build(sample, &feats, d, counts[0]);
    clock.lap("tree", &mut timings);
    let leaf = cluster::leaves_of(&tree, np, &feats, d);
    drop(feats);
    clock.lap("assign", &mut timings);
    let [gc, gr] = opts.atlas_grid;
    let ncell = (gc * gr) as usize;
    let [ru0, rv0, ru1, rv1] = opts.atlas_rect;
    let mut lods = Vec::with_capacity(counts.len());
    // Every level's strips in one parallel pass (levels are independent).
    let cuts: Vec<Vec<u32>> = counts.iter().map(|&k| tree.cut(k)).collect();
    let cut_members: Vec<Vec<Vec<u32>>> = cuts.iter().map(|c| tree.cut_members(c, &leaf)).collect();
    let jobs: Vec<(usize, u32)> = cuts
        .iter()
        .enumerate()
        .flat_map(|(lod, c)| (0..c.len() as u32).map(move |k| (lod, k)))
        .collect();
    let build = |&(lod, k): &(usize, u32)| {
        build_strip(
            &strands,
            &cum,
            &prep,
            &cut_members[lod][k as usize],
            opts,
            lod,
        )
    };
    #[cfg(feature = "rayon")]
    let all_strips: Vec<Strip> = {
        use rayon::prelude::*;
        jobs.par_iter().map(build).collect()
    };
    #[cfg(not(feature = "rayon"))]
    let all_strips: Vec<Strip> = jobs.iter().map(build).collect();
    clock.lap("strips", &mut timings);
    let mut all_strips = all_strips.into_iter();
    let per_lod: Vec<Vec<Strip>> = cuts
        .iter()
        .map(|c| all_strips.by_ref().take(c.len()).collect())
        .collect();
    // Levels are assembled in parallel (each is independent).
    let assemble = |(lod, strips): (usize, &Vec<Strip>)| -> CardLod {
        // Atlas cells by width-to-length class.
        let mut order: Vec<usize> = (0..strips.len()).collect();
        let ratio = |s: &Strip| s.max_width / s.length.max(1e-30);
        order.sort_by(|&a, &b| {
            ratio(&strips[a])
                .total_cmp(&ratio(&strips[b]))
                .then(a.cmp(&b))
        });
        let mut cell = vec![0u32; strips.len()];
        for (rank, &i) in order.iter().enumerate() {
            cell[i] = (rank * ncell / strips.len()) as u32;
        }
        let mut out = CardLod {
            strand_card: vec![u32::MAX; n],
            ..Default::default()
        };
        for (ci, st) in strips.iter().enumerate() {
            let first = out.positions.len() as u32;
            let rows = st.v.len() as u32;
            let (col, row) = (cell[ci] % gc, cell[ci] / gc);
            let cu0 = ru0 + (ru1 - ru0) * col as f32 / gc as f32;
            let cu1 = ru0 + (ru1 - ru0) * (col + 1) as f32 / gc as f32;
            let cv0 = rv0 + (rv1 - rv0) * row as f32 / gr as f32;
            let cv1 = rv0 + (rv1 - rv0) * (row + 1) as f32 / gr as f32;
            out.positions.extend_from_slice(&st.pos);
            out.normals.extend_from_slice(&st.nrm);
            out.tangents.extend_from_slice(&st.tan);
            for &v in &st.v {
                let vv = cv0 + (cv1 - cv0) * v;
                out.uvs.push([cu0, vv]);
                out.uvs.push([cu1, vv]);
            }
            for r in 0..rows - 1 {
                let (l0, r0, l1, r1) = (
                    first + 2 * r,
                    first + 2 * r + 1,
                    first + 2 * r + 2,
                    first + 2 * r + 3,
                );
                out.triangles.push([l0, l1, r0]);
                out.triangles.push([r0, l1, r1]);
            }
            for &m in &cut_members[lod][ci] {
                out.strand_card[prep[m as usize].index as usize] = ci as u32;
            }
            out.cards.push(CardInfo {
                strands: st.strands,
                first_vertex: first,
                rows,
                cell: cell[ci],
                length: st.length,
                max_width: st.max_width,
            });
        }
        out
    };
    #[cfg(feature = "rayon")]
    let built: Vec<CardLod> = {
        use rayon::prelude::*;
        per_lod.par_iter().enumerate().map(assemble).collect()
    };
    #[cfg(not(feature = "rayon"))]
    let built: Vec<CardLod> = per_lod.iter().enumerate().map(assemble).collect();
    for out in built {
        report.cards.push(out.cards.len() as u32);
        report.triangles.push(out.triangles.len() as u32);
        lods.push(out);
    }
    clock.lap("assemble", &mut timings);
    drop((tree, cut_members, per_lod, prep, cum, leaf));
    clock.lap("free", &mut timings);
    report.timings_ms = timings;
    Ok(HairCards { lods, report })
}
