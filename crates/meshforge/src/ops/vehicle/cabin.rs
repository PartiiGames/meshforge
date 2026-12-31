//! The glass house: a closed shell that stands in the lower body, with sunk
//! windows, posts and a rounded roof.

use super::layout::{at, Build, Lay};
use super::shell::{lerp, poly, Look, Mat, Shell, Uv, P2, P3};
use super::tub::{cap, outs, paint, quarter, trim, BLACK, CHROME};

/// Levels: share of the height between belt and roof edge, and how far the
/// skin lies inside the straight line between them.
const LEVELS: [P2; 8] = [
    [-0.16, 0.0],
    [0.0, 0.0],
    [0.05, 0.0],
    [0.48, -0.016],
    [0.875, 0.0],
    [0.94, 0.014],
    [0.97, 0.046],
    [1.0, 0.100],
];

/// How much the windscreen and the rear window bow out between belt and
/// roof, metres: the roof line flows instead of breaking.
const BOW: P2 = [0.030, 0.065];

pub(super) const GLASS: Look = Look {
    mat: Mat::Glass,
    tag: "glass",
    color: [1.0; 3],
    uv: Uv::Flat(at::GLASS, 28.0),
};

pub(super) struct Cabin {
    /// Skin `[level][column]`, before the windows sink.
    pub grid: Vec<Vec<P3>>,
}

pub(super) fn cabin(b: &mut Shell, l: &Lay) -> Cabin {
    let (v0, f0) = (b.pos.len(), b.faces.len());
    let s = &l.s;
    let roof = l.roof();
    let crown = 0.045;
    let across = l.n(4, 2);
    let corner = l.n(2, 1);
    let nq = across + corner;
    // Along the side: the outline of the glass, posts between the panes.
    let keep: Vec<usize> = if l.far {
        s.glass_far.clone()
    } else {
        (0..s.glass.len()).collect()
    };
    let (low, high) = (LEVELS[2][0], LEVELS[4][0]);
    let mut side: Vec<P3> = vec![[0.0, low, high]];
    let mut post: Vec<bool> = vec![true];
    let mut blank = vec![false];
    for &k in &keep {
        side.push(s.glass[k]);
        post.push(s.posts.contains(&k) || s.blank.contains(&k) || Some(&k) == keep.last());
        blank.push(s.blank.contains(&k));
    }
    side.push([1.0, low, high]);
    let ns = side.len() - 1;
    let n = 2 * nq + ns + 1;

    let mut levels: Vec<P2> = if l.far {
        [0, 1, 2, 4, 6, 7].map(|i| LEVELS[i]).to_vec()
    } else {
        LEVELS.to_vec()
    };
    if l.far && !matches!(s.build, Build::Car | Build::Tractor) {
        // The trim at the belt starts in the body: one level less.
        levels.remove(1);
        if s.build == Build::Pickup {
            levels.remove(3);
        }
    }
    // Rear and front `z` at a share of the height.
    let ends = |t: f32| {
        let bow = 4.0 * t.max(0.0) * (1.0 - t);
        (
            lerp(s.belt_z[0], s.roof_z[0], t) - BOW[1] * bow,
            lerp(s.belt_z[1], s.roof_z[1], t) + BOW[0] * bow,
        )
    };
    let (lf, lr) = (0.23f32, 0.24f32);
    // Where a share of the side lies between its ends `a` and `e`.
    let u = s.upright;
    let post_z = lerp(s.belt_z[1] - lf, s.belt_z[0] + lr, u);
    let along = |a: f32, e: f32, q: f32| {
        if u == 0.0 {
            lerp(a, e, q)
        } else if q < u {
            lerp(a, post_z, q / u)
        } else {
            lerp(post_z, e, (q - u) / (1.0 - u))
        }
    };
    // The far version keeps some of the near one's columns, so that its
    // windscreen and rear window end at the same posts.
    let arc = |half: f32, l0: f32| -> Vec<P2> {
        let all = quarter(half, l0, 2.9, 6);
        if l.far {
            [0, 3, 5, 6].map(|i| all[i]).to_vec()
        } else {
            all
        }
    };
    let mut grid: Vec<Vec<P3>> = levels
        .iter()
        .map(|&[t, _]| {
            let half = lerp(s.belt_half, s.roof_half, t);
            let (zr, zf) = ends(t);
            let (a, e) = (zf - lf, zr + lr);
            let mut plan: Vec<P2> = arc(half, lf)
                .iter()
                .map(|p| [p[0], zf - lf + p[1]])
                .collect();
            plan.extend(side[1..].iter().map(|q| [half, along(a, e, q[0])]));
            plan.extend(
                arc(half, lr)
                    .iter()
                    .rev()
                    .skip(1)
                    .map(|p| [p[0], zr + lr - p[1]]),
            );
            let out = outs(&plan);
            plan.iter()
                .zip(&out)
                .enumerate()
                .map(|(i, (p, o))| {
                    // The glass keeps to its outline: its rows bend with it.
                    let (mut t, mut p) = (t, *p);
                    if let Some(&[q, b, h]) = side.get(i.wrapping_sub(nq)) {
                        if t >= low && t <= high {
                            t = lerp(b, h, (t - low) / (high - low));
                            let (zr, zf) = ends(t);
                            let x = lerp(s.belt_half, s.roof_half, t);
                            p = [x, along(zf - lf, zr + lr, q)];
                        }
                    }
                    let inset = poly(&LEVELS, t);
                    let x = p[0] - o[0] * inset;
                    // The roof bends in more at its front and back edge.
                    let z = p[1] - o[1] * inset * 1.6;
                    let belt = l.deck(x, z, l.width(z) - 0.1) + 0.012;
                    let y = lerp(belt, roof - crown, t);
                    [if i == 0 || i == n - 1 { 0.0 } else { x }, y, z]
                })
                .collect()
        })
        .collect();

    // The inset may not pull a corner past the side's first or last column:
    // the roof would fold over itself there.
    // Only above the glass, whose rows bend with its outline.
    for (g, _) in grid.iter_mut().zip(&levels).filter(|(_, l)| l[0] > high) {
        for i in (nq - corner..=nq).rev() {
            g[i][2] = g[i][2].max(g[i + 1][2] + 0.012);
        }
        for i in nq + ns..=nq + ns + corner {
            g[i][2] = g[i][2].min(g[i - 1][2] - 0.012);
        }
        // Nor past its line: only a corner drawn in by little can.
        if s.build != Build::Car {
            let x = g[nq][0];
            for i in (nq - corner..nq).chain(nq + ns + 1..=nq + ns + corner) {
                g[i][0] = g[i][0].min(x - 0.002);
            }
        }
    }

    // A level floor, under the lowest dip of the body's edge.
    if s.build != Build::Car {
        let y = grid[0].iter().map(|p| p[1]).fold(f32::MAX, f32::min);
        grid[0].iter_mut().for_each(|p| p[1] = y);
    }

    let ids: Vec<Vec<u32>> = grid.iter().map(|g| b.verts(g)).collect();
    let nl = levels.len();
    let win = |r: usize| levels[r][0] >= 0.05 && levels[r + 1][0] <= 0.88;
    let (mut front, mut rear, mut sides) = (vec![], vec![], vec![Vec::new()]);
    for r in 0..nl - 1 {
        for i in 0..n - 1 {
            let f = b.faces.len();
            let sill = (levels[r][0] >= 0.0 || r == 0) && (0.05..=0.06).contains(&levels[r + 1][0]);
            let k = i.wrapping_sub(nq);
            let is_post = k < ns && k > 0 && k < ns - 1 && post[k];
            let look = if win(r) && k < ns && blank[k] {
                paint("body", Uv::Side)
            } else if sill && k < ns && blank[k] {
                paint("roof", Uv::Flat(at::PLAIN, 24.0))
            } else if sill && k < ns {
                Look {
                    color: if s.chrome { CHROME } else { BLACK },
                    ..trim("window_trim", BLACK)
                }
            } else if sill || (win(r) && is_post) {
                trim("window_trim", BLACK)
            } else {
                paint("roof", Uv::Flat(at::PLAIN, 24.0))
            };
            b.face(
                &[ids[r][i], ids[r][i + 1], ids[r + 1][i + 1], ids[r + 1][i]],
                look,
            );
            if !win(r) {
                continue;
            }
            if i < nq - 1 {
                front.push(f);
            } else if i >= n - 1 - (nq - 1) {
                rear.push(f);
            } else if k < ns && !post[k] {
                // One region per pane.
                let pane = post[..k].iter().filter(|&&p| p).count() - 1;
                if sides.len() <= pane {
                    sides.resize(pane + 1, Vec::new());
                }
                sides[pane].push(f);
            }
        }
    }
    // The panes show the dark cabin: atlas places by position.
    for (region, k) in [(&front, 0), (&rear, 1)]
        .into_iter()
        .chain(sides.iter().enumerate().map(|(i, p)| (p, if i < s.seats { 2 } else { 3 })))
    {
        let ends = k < 2;
        // No seat behind the last side windows, nor against the ends where
        // there is none.
        let none = s.build == Build::Tractor || (s.build == Build::Bus && k == 1);
        let k = if ends && none { 3 } else { k };
        let r = at::PANES.get(k).copied().unwrap_or(at::GLASS);
        let on = |p: P3| if ends { p[0] } else { -p[2] };
        let ps = || region.iter().flat_map(|&f| b.faces[f].v.iter().map(|&v| b.pos[v as usize]));
        let lo = ps().fold([f32::MAX; 2], |a, p| [a[0].min(on(p)), a[1].min(p[1])]);
        let hi = ps().fold([f32::MIN; 2], |a, p| [a[0].max(on(p)), a[1].max(p[1])]);
        for &f in region {
            let px = b.faces[f].v.iter().map(|&v| {
                let p = b.pos[v as usize];
                let u = (on(p) - lo[0]) / (hi[0] - lo[0]);
                let w = (hi[1] - p[1]) / (hi[1] - lo[1]);
                [r[0] + 3.0 + u * (r[2] - 6.0), r[1] + 3.0 + w * (r[3] - 6.0)]
            });
            let px = px.collect();
            b.faces[f].px = px;
        }
    }
    let rim = trim("window_trim", BLACK);
    let pane = Look {
        uv: Uv::Given,
        ..GLASS
    };
    b.recess(&front, 0.014, 0.012, pane, rim);
    b.recess(&rear, 0.014, 0.012, pane, rim);
    for p in sides.iter().filter(|p| !p.is_empty()) {
        b.recess(p, 0.016, 0.010, pane, rim);
    }
    // Roof and floor.
    let edge = roof - crown;
    cap(
        b,
        &ids[nl - 1],
        across,
        |x, z, w, _| {
            let a = (x / w.max(1e-3)).clamp(0.0, 1.0);
            let (z1, z0) = (s.roof_z[1] - 0.16, s.roof_z[0] + 0.16);
            let e = ((z1 - z).min(z - z0) / 0.60).clamp(0.0, 1.0);
            edge + crown * (1.0 - a * a) * (e * (2.0 - e))
        },
        [0.0; 2],
        paint("roof", Uv::Top),
    );
    let under = trim("underside", BLACK);
    // Along the sides of a level floor it has no area: there one face takes
    // it all.
    let whole = if s.build == Build::Car { n } else { nq - 1 };
    for i in 0..(n / 2).min(whole + 1) {
        let j = n - 1 - i;
        if i == whole {
            let mut f = vec![ids[0][i]];
            f.extend((i + 1..=j).rev().map(|k| ids[0][k]));
            b.face(&f, under);
            break;
        }
        if j > i + 1 {
            b.face(&[ids[0][i], ids[0][j], ids[0][j - 1], ids[0][i + 1]], under);
        }
    }
    b.mirror_since(v0, f0);
    Cabin { grid }
}
