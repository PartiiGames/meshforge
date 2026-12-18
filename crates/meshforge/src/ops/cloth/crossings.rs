//! Self-intersection check for cloth: triangle pairs of one surface that
//! pass through each other.
//!
//! [`crossings_triangles`] takes a triangle list, builds the crate's BVH
//! over it (the one [`ClothCollider`](super::ClothCollider) uses) and tests
//! every pair of triangles whose boxes overlap. [`crossings`] does the same
//! on a [`Mesh`], faces fanned into triangles, and reports face pairs. The
//! `_capped` forms bound the work (`max_tests` pairs tested) and the memory
//! (the first `keep` pairs stored; all are counted) and say whether the
//! scan finished.
//!
//! **The test.** Two triangles cross when an edge of one passes strictly
//! through the interior of the other: its ends strictly on opposite sides
//! of the other's plane, and the line through it strictly inside the
//! other's three edges. Each side is the sign of an `orient3d` determinant
//! evaluated in `f64` (the `f32` coordinates convert exactly) with
//! Shewchuk's error bound for it ("Adaptive Precision Floating-Point
//! Arithmetic and Fast Robust Geometric Predicates", 1997): a sign the bound
//! cannot certify counts as zero. So a reported pair certainly crosses;
//! touching, coplanar overlap and configurations within about `1e-15` of
//! the coordinates' scale from touching (far below `f32` resolution) do not
//! count. Two non-coplanar triangles whose interiors meet always have an
//! edge of one meeting the other, so only such degenerate contacts are left
//! out.
//!
//! **Neighbours.** Triangles sharing an edge are not tested (they always
//! meet along it). Triangles sharing one vertex `v` (the 1-ring) are: each
//! one's edge opposite `v` is tested against the other, which finds a fold
//! that passes through a neighbour (their interiors can only meet along a
//! segment from `v` that ends on one of those two edges).
//!
//! **Determinism.** The predicates are plain `f64` arithmetic (no fused
//! multiply-add, no platform maths) and the scan runs in triangle order on
//! one thread, stopping at the same pair whatever the platform, so the
//! count, the pairs kept and `complete` are the same everywhere.

use crate::math::Point3;
use crate::mesh::Mesh;
use crate::weights::bvh::Bvh;

pub(super) type P = [f64; 3];

#[inline]
pub(super) fn p64(p: Point3) -> P {
    [p[0] as f64, p[1] as f64, p[2] as f64]
}

/// Shewchuk's `o3derrboundA`: `(7 + 56ε)ε` with `ε = 2^-53`.
const O3D_ERR_A: f64 = (7.0 + 56.0 * f64::EPSILON / 2.0) * (f64::EPSILON / 2.0);

/// Sign of `orient3d(a, b, c, d)` (positive when `d` is below the plane of
/// `a b c` seen counter-clockwise, as in Shewchuk), or 0 if the `f64` value
/// is within its error bound of zero.
#[inline]
fn orient(a: P, b: P, c: P, d: P) -> i8 {
    let (adx, ady, adz) = (a[0] - d[0], a[1] - d[1], a[2] - d[2]);
    let (bdx, bdy, bdz) = (b[0] - d[0], b[1] - d[1], b[2] - d[2]);
    let (cdx, cdy, cdz) = (c[0] - d[0], c[1] - d[1], c[2] - d[2]);
    let bdxcdy = bdx * cdy;
    let cdxbdy = cdx * bdy;
    let cdxady = cdx * ady;
    let adxcdy = adx * cdy;
    let adxbdy = adx * bdy;
    let bdxady = bdx * ady;
    let det = adz * (bdxcdy - cdxbdy) + bdz * (cdxady - adxcdy) + cdz * (adxbdy - bdxady);
    let permanent = (bdxcdy.abs() + cdxbdy.abs()) * adz.abs()
        + (cdxady.abs() + adxcdy.abs()) * bdz.abs()
        + (adxbdy.abs() + bdxady.abs()) * cdz.abs();
    let bound = O3D_ERR_A * permanent;
    if det > bound {
        1
    } else if -det > bound {
        -1
    } else {
        0
    }
}

/// True if segment `p q` passes strictly through the interior of `t`.
#[inline]
pub(super) fn segment_pierces(t: [P; 3], p: P, q: P) -> bool {
    let sp = orient(t[0], t[1], t[2], p);
    if sp == 0 || orient(t[0], t[1], t[2], q) != -sp {
        return false;
    }
    let u = orient(p, q, t[0], t[1]);
    u != 0 && orient(p, q, t[1], t[2]) == u && orient(p, q, t[2], t[0]) == u
}

/// True if an edge of `s` passes strictly through the interior of `t`
/// (see the module docs). `side[i]` is the sign of `s[i]` against `t`'s
/// plane.
#[inline]
fn edge_pierces(t: [P; 3], s: [P; 3], side: [i8; 3]) -> bool {
    (0..3).any(|i| {
        let j = (i + 1) % 3;
        if side[i] == 0 || side[i] != -side[j] {
            return false;
        }
        let (p, q) = (s[i], s[j]);
        let u = orient(p, q, t[0], t[1]);
        u != 0 && orient(p, q, t[1], t[2]) == u && orient(p, q, t[2], t[0]) == u
    })
}

/// True if triangles `t` and `s` (no shared vertex) cross.
fn tris_cross(t: [P; 3], s: [P; 3]) -> bool {
    let s_side = s.map(|p| orient(t[0], t[1], t[2], p));
    if !(s_side.contains(&1) && s_side.contains(&-1)) {
        // No edge of `s` crosses `t`'s plane; an edge of `t` piercing `s`
        // would put a point of `t`'s interior on `s`, so `s` would
        // straddle `t`'s plane.
        return false;
    }
    let t_side = t.map(|p| orient(s[0], s[1], s[2], p));
    if !(t_side.contains(&1) && t_side.contains(&-1)) {
        return false;
    }
    edge_pierces(t, s, s_side) || edge_pierces(s, t, t_side)
}

/// True if triangles `t` and `s`, sharing only their corners `t[a]` and
/// `s[b]`, cross: the edge of each opposite the shared vertex passes
/// through the other.
fn one_ring_cross(t: [P; 3], a: usize, s: [P; 3], b: usize) -> bool {
    let (t1, t2) = (t[(a + 1) % 3], t[(a + 2) % 3]);
    let (s1, s2) = (s[(b + 1) % 3], s[(b + 2) % 3]);
    segment_pierces(s, t1, t2) || segment_pierces(t, s1, s2)
}

/// Pairs tested by default per scan in `cloth_simulate` and the browser
/// report (the work bound charged to the call's budget: see
/// [`super::budget::CROSSING_WORK_PER_TEST`]).
pub const CROSSING_MAX_TESTS: u64 = 1 << 24;

/// Result of a capped crossing scan.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Crossings {
    /// Crossing pairs found (all of them when `complete`).
    pub count: usize,
    /// The first `keep` of them, sorted, lower index first.
    pub pairs: Vec<[u32; 2]>,
    /// Pairs tested: box overlaps, neighbours included (in the mesh forms,
    /// only pairs of triangles of different faces).
    pub tests: u64,
    /// Box overlaps visited (`j > i`), tested or not: in the mesh forms
    /// also the pairs of one face's own triangles, which are skipped
    /// untested. At most [`CROSSING_VISITS_PER_TEST`] x `max_tests`.
    /// These are box overlaps found, not BVH tree nodes: the nodes walked
    /// to find them, and the overlaps with `j <= i` (each overlapping pair
    /// is also reached from its other triangle), are not counted.
    pub visits: u64,
    /// True if every pair was tested; false if `max_tests` (or the visit
    /// bound) stopped the scan (then `count` is a lower bound).
    pub complete: bool,
}

/// A scan visits at most this many box overlaps per pair it may test
/// (`max_tests`), so the pairs it skips untested (one face's own
/// triangles, in the mesh forms: a big n-gon has about n^2/2) are bounded
/// too.
pub const CROSSING_VISITS_PER_TEST: u64 = 4;

/// Scans the triangles in order: for each `i`, the triangles `j > i`
/// whose boxes overlap it (and, with `group`, in another group: a face's
/// own triangles are never compared, nor counted as tests), testing at
/// most `max_tests` pairs and visiting at most [`CROSSING_VISITS_PER_TEST`]
/// x `max_tests` overlaps `j > i` in all, and calls `hits(i, js)` with the
/// `j`s that cross `i` (unsorted, each once; never empty). Returns
/// `(tests, visits, complete)`.
fn scan(
    positions: &[Point3],
    tris: &[[u32; 3]],
    group: Option<&[u32]>,
    max_tests: u64,
    mut hits: impl FnMut(u32, &mut Vec<u32>),
) -> (u64, u64, bool) {
    let max_visits = max_tests.saturating_mul(CROSSING_VISITS_PER_TEST);
    let n = positions.len();
    let ok = |t: &[u32; 3]| {
        t.iter().all(|&v| (v as usize) < n) && t[0] != t[1] && t[1] != t[2] && t[0] != t[2]
    };
    let valid: Vec<[u32; 3]> = tris.iter().map(|t| if ok(t) { *t } else { [u32::MAX; 3] }).collect();
    // Invalid triangles get an out-of-range index, which the BVH skips.
    let bvh = Bvh::new(positions, &valid);
    let corners = |t: [u32; 3]| t.map(|v| p64(positions[v as usize]));
    let (mut tests, mut visits) = (0u64, 0u64);
    let mut js: Vec<u32> = Vec::new();
    for (i, &t) in valid.iter().enumerate() {
        if t[0] == u32::MAX {
            continue;
        }
        let (mut mn, mut mx) = (positions[t[0] as usize], positions[t[0] as usize]);
        for &v in &t[1..] {
            let p = positions[v as usize];
            for k in 0..3 {
                mn[k] = mn[k].min(p[k]);
                mx[k] = mx[k].max(p[k]);
            }
        }
        let ct = corners(t);
        let mut stopped = false;
        bvh.for_each_box_overlap_while(mn, mx, |j| {
            if j as usize <= i {
                return true;
            }
            let same = group.is_some_and(|g| g[i] == g[j as usize]);
            if visits >= max_visits || (!same && tests >= max_tests) {
                stopped = true;
                return false;
            }
            visits += 1;
            if same {
                return true;
            }
            tests += 1;
            let s = valid[j as usize];
            // Shared corners: how many, and the last one (t's and s's slot).
            let (mut shared, mut at) = (0, (0, 0));
            for a in 0..3 {
                if let Some(b) = s.iter().position(|v| *v == t[a]) {
                    shared += 1;
                    at = (a, b);
                }
            }
            let cross = match shared {
                0 => tris_cross(ct, corners(s)),
                1 => one_ring_cross(ct, at.0, corners(s), at.1),
                _ => false,
            };
            if cross {
                js.push(j);
            }
            true
        });
        if !js.is_empty() {
            hits(i as u32, &mut js);
            js.clear();
        }
        if stopped {
            return (tests, visits, false);
        }
    }
    (tests, visits, true)
}

/// [`crossings_triangles`] testing at most `max_tests` pairs and keeping
/// the first `keep` pairs (all are counted).
pub fn crossings_triangles_capped(positions: &[Point3], tris: &[[u32; 3]], max_tests: u64, keep: usize) -> Crossings {
    let mut out = Crossings::default();
    let (tests, visits, complete) = scan(positions, tris, None, max_tests, |i, js| {
        out.count += js.len();
        if out.pairs.len() < keep {
            js.sort_unstable();
            let room = keep - out.pairs.len();
            out.pairs.extend(js.iter().take(room).map(|&j| [i, j]));
        }
    });
    out.tests = tests;
    out.visits = visits;
    out.complete = complete;
    out
}

/// Triangle pairs `[i, j]` (`i < j`, indices into `tris`) of the surface
/// `tris` over `positions` that pass through each other, sorted. Pairs
/// sharing an edge are not tested; pairs sharing one vertex are tested
/// across it (module docs). Triangles with an out-of-range or repeated
/// vertex are skipped.
pub fn crossings_triangles(positions: &[Point3], tris: &[[u32; 3]]) -> Vec<[u32; 2]> {
    crossings_triangles_capped(positions, tris, u64::MAX, usize::MAX).pairs
}

/// [`crossings`] testing at most `max_tests` triangle pairs and keeping
/// the first `keep` face pairs (all are counted).
pub fn crossings_capped(mesh: &Mesh, max_tests: u64, keep: usize) -> Crossings {
    let ht = mesh.triangulate();
    let tris: Vec<[u32; 3]> = ht
        .iter()
        .map(|t| t.map(|h| mesh.from_vertex(h).raw()))
        .collect();
    let face: Vec<u32> = ht
        .iter()
        .map(|t| mesh.face(t[0]).map_or(u32::MAX, |f| f.raw()))
        .collect();
    drop(ht);
    // Faces come in id order, each one's triangles together, and a pair is
    // found from its lower triangle, so a face pair `[f, g]` (`f < g`) is
    // found while the scan is in face `f`: collect face `f`'s distinct `g`s
    // (`last_seen[g] == f` once `g` is in), count them when the scan
    // leaves it. So `gs` holds at most one entry per face.
    let mut out = Crossings::default();
    let mut cur = u32::MAX;
    let mut gs: Vec<u32> = Vec::new();
    let faces = face.iter().filter(|&&f| f != u32::MAX).max().map_or(0, |&f| f as usize + 1);
    let mut last_seen: Vec<u32> = vec![u32::MAX; faces];
    let flush = |f: u32, gs: &mut Vec<u32>, out: &mut Crossings| {
        gs.sort_unstable();
        out.count += gs.len();
        let room = keep.saturating_sub(out.pairs.len());
        out.pairs.extend(gs.iter().take(room).map(|&g| [f, g]));
        gs.clear();
    };
    let (tests, visits, complete) = scan(mesh.positions(), &tris, Some(&face), max_tests, |i, js| {
        let f = face[i as usize];
        if f != cur {
            if cur != u32::MAX {
                flush(cur, &mut gs, &mut out);
            }
            cur = f;
        }
        for &j in js.iter() {
            let g = face[j as usize];
            if g != f && g != u32::MAX && last_seen[g as usize] != f {
                last_seen[g as usize] = f;
                gs.push(g);
            }
        }
    });
    if cur != u32::MAX {
        flush(cur, &mut gs, &mut out);
    }
    out.tests = tests;
    out.visits = visits;
    out.complete = complete;
    out
}

/// Face pairs `[f, g]` (`f < g`, raw face ids) of `mesh` that pass through
/// each other, sorted: faces fanned into triangles as the cloth does, and a
/// pair listed once if any of their triangles cross ([`crossings_triangles`]:
/// triangles sharing an edge are not tested, triangles sharing one vertex
/// are tested across it).
pub fn crossings(mesh: &Mesh) -> Vec<[u32; 2]> {
    crossings_capped(mesh, u64::MAX, usize::MAX).pairs
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Brute force over every pair, with the same predicates and rules.
    fn brute(pos: &[Point3], tris: &[[u32; 3]]) -> Vec<[u32; 2]> {
        let c = |t: [u32; 3]| t.map(|v| p64(pos[v as usize]));
        let mut out = Vec::new();
        for i in 0..tris.len() {
            for j in i + 1..tris.len() {
                let (t, s) = (tris[i], tris[j]);
                let shared: Vec<(usize, usize)> =
                    (0..3).filter_map(|a| s.iter().position(|v| *v == t[a]).map(|b| (a, b))).collect();
                let cross = match shared[..] {
                    [] => tris_cross(c(t), c(s)),
                    [(a, b)] => one_ring_cross(c(t), a, c(s), b),
                    _ => false,
                };
                if cross {
                    out.push([i as u32, j as u32]);
                }
            }
        }
        out
    }

    #[test]
    fn two_triangles_through_each_other() {
        // A horizontal triangle and a vertical one through its middle.
        let pos = vec![
            [-1.0, 0.0, -1.0],
            [1.0, 0.0, -1.0],
            [0.0, 0.0, 1.0],
            [0.0, -1.0, 0.0],
            [0.0, 1.0, 0.2],
            [0.1, 1.0, -0.2],
        ];
        let tris = [[0, 1, 2], [3, 4, 5]];
        assert_eq!(crossings_triangles(&pos, &tris), vec![[0, 1]]);
        // Lifted clear of the first, it no longer crosses.
        let mut up = pos.clone();
        for p in &mut up[3..] {
            p[1] += 1.5;
        }
        assert!(crossings_triangles(&up, &tris).is_empty());
        // Resting exactly on it (a vertex in its plane): touching only.
        let mut touch = pos.clone();
        touch[3][1] = 0.0;
        touch[4][1] = 1.0;
        touch[5][1] = 1.0;
        assert!(crossings_triangles(&touch, &tris).is_empty());
        // Coplanar overlap: not a crossing either.
        let flat = vec![
            [-1.0, 0.0, -1.0],
            [1.0, 0.0, -1.0],
            [0.0, 0.0, 1.0],
            [-1.0, 0.0, 0.5],
            [1.0, 0.0, 0.5],
            [0.0, 0.0, -1.5],
        ];
        assert!(crossings_triangles(&flat, &tris).is_empty());
    }

    #[test]
    fn one_ring_folds_count_and_shared_edges_are_not_tested() {
        let pos = vec![
            [0.0, 0.0, 0.0],
            [1.0, 0.0, 0.0],
            [0.0, 0.0, 1.0],
            [0.5, -1.0, 0.2],
            [0.6, 1.0, 0.2],
            [-1.0, 0.0, -0.2],
            [-0.2, 0.0, -1.0],
        ];
        // Sharing vertex 0, [0,3,4]'s edge 3-4 (opposite 0) passes through
        // [0,1,2]: a fold through a 1-ring neighbour.
        assert_eq!(crossings_triangles(&pos, &[[0, 1, 2], [0, 3, 4]]), vec![[0, 1]]);
        assert_eq!(crossings_triangles(&pos, &[[0, 3, 4], [0, 1, 2]]), vec![[0, 1]]);
        // Sharing vertex 0 and lying flat beside it: no crossing.
        assert!(crossings_triangles(&pos, &[[0, 1, 2], [0, 5, 6]]).is_empty());
        // Sharing edge 1-2: never tested, however the second one folds.
        assert!(crossings_triangles(&pos, &[[0, 1, 2], [1, 2, 3]]).is_empty());
        assert!(crossings_triangles(&pos, &[[0, 1, 2], [2, 1, 4]]).is_empty());
        // The same edge 3-4 on a triangle with its own third vertex.
        let mut pos2 = pos.clone();
        pos2.push([0.4, 0.0, -0.5]);
        assert_eq!(crossings_triangles(&pos2, &[[0, 1, 2], [7, 3, 4]]), vec![[0, 1]]);
    }

    /// A flat `n`-gon, one face (fanned into `n - 2` triangles whose boxes
    /// nearly all overlap).
    fn ngon(n: u32) -> Mesh {
        let pos: Vec<Point3> = (0..n)
            .map(|k| {
                let a = std::f32::consts::TAU * k as f32 / n as f32;
                [a.cos(), 0.0, a.sin()]
            })
            .collect();
        Mesh::from_polygons(&pos, &[(0..n).collect::<Vec<u32>>()]).unwrap()
    }

    #[test]
    fn a_face_is_not_compared_with_itself_and_visits_are_bounded() {
        // A face's own triangle pairs are visited but never tested: a
        // 3000-gon visits about 4.5M pairs, tests none, finishes.
        let c = crossings_capped(&ngon(3000), CROSSING_MAX_TESTS, 16);
        assert_eq!((c.count, c.tests, c.complete), (0, 0, true), "{c:?}");
        assert!(c.visits > 4_000_000 && c.visits <= 2998 * 2997 / 2, "{c:?}");
        // A 6000-gon (about 18M) at a cap of 1000 tests: the visit bound
        // (4 per test) stops it.
        let c = crossings_capped(&ngon(6000), 1000, 16);
        assert_eq!((c.count, c.tests, c.visits, c.complete), (0, 0, 4000, false), "{c:?}");
        // At the default cap it visits every pair (below 4 x 2^24) and
        // finishes.
        let c = crossings_capped(&ngon(6000), CROSSING_MAX_TESTS, 16);
        assert!(c.complete && c.tests == 0 && c.visits > 17_000_000, "{c:?}");
    }

    /// `rayon_and_serial_scans_agree`'s count, tests, visits and pair hash.
    const BIG_PIN: (usize, u64, u64, u64) = (91181, 200_000, 200_000, 0xc330_290b_709c_19e6);

    /// A scan big enough (at least 32,768 triangles) that the BVH builds
    /// in parallel with `rayon`: pinned, and the gate runs it with and
    /// without `rayon`.
    #[test]
    fn rayon_and_serial_scans_agree() {
        let n = 130u32;
        let mut s = 11u32;
        let mut rnd = || {
            s = s.wrapping_mul(1664525).wrapping_add(1013904223);
            (s >> 8) as f32 / (1u32 << 24) as f32
        };
        let pos: Vec<Point3> = (0..n * n).map(|_| [rnd(), 0.05 * rnd(), rnd()]).collect();
        let mut tris = Vec::new();
        for j in 0..n - 1 {
            for i in 0..n - 1 {
                let v = j * n + i;
                tris.push([v, v + 1, v + n]);
                tris.push([v + 1, v + n + 1, v + n]);
            }
        }
        assert!(tris.len() >= 1 << 15);
        let c = crossings_triangles_capped(&pos, &tris, 200_000, 64);
        let mut h = 0xcbf2_9ce4_8422_2325u64;
        for v in c.pairs.iter().flatten() {
            h = (h ^ *v as u64).wrapping_mul(0x100_0000_01b3);
        }
        assert!(!c.complete && c.tests == 200_000, "{c:?}");
        assert_eq!((c.count, c.tests, c.visits, h), BIG_PIN, "{h:#x}");
    }

    #[test]
    fn fans_flat_and_folded() {
        // An n-gon fanned from its centre: every pair shares the centre.
        let n = 400u32;
        let mut pos = vec![[0.0f32, 0.0, 0.0]];
        for k in 0..n {
            let a = std::f32::consts::TAU * k as f32 / n as f32;
            pos.push([a.cos(), 0.0, a.sin()]);
        }
        let tris: Vec<[u32; 3]> = (0..n).map(|k| [0, 1 + k, 1 + (k + 1) % n]).collect();
        let flat = crossings_triangles_capped(&pos, &tris, u64::MAX, 16);
        assert_eq!((flat.count, flat.complete), (0, true));
        // Rim vertices lifted up and down in turn, then the fan wound twice
        // round (each rim point at twice its angle): it passes through
        // itself, every crossing in the 1-ring of the centre.
        let mut twice = pos.clone();
        for k in 0..n as usize {
            let a = 2.0 * std::f32::consts::TAU * k as f32 / n as f32;
            twice[1 + k] = [a.cos(), if k % 2 == 0 { 0.05 } else { -0.05 }, a.sin()];
        }
        let all = crossings_triangles(&twice, &tris);
        assert!(!all.is_empty());
        assert_eq!(all, brute(&twice, &tris));
    }

    /// `capped_scans_keep_counting_and_stop_at_the_same_pair`'s full count,
    /// tests, capped count and a hash of the full pairs.
    const CAPPED_PIN: (usize, u64, usize, u64) = (72175, 189990, 23658, 0x3a72_4c1f_0b92_59e1);

    #[test]
    fn capped_scans_keep_counting_and_stop_at_the_same_pair() {
        // A sheet's triangles over vertices thrown at random into a 1 mm
        // cube: crumpled into a ball, most boxes overlapping most others.
        let n = 20;
        let mut s = 7u32;
        let mut rnd = || {
            s = s.wrapping_mul(1664525).wrapping_add(1013904223);
            (s >> 8) as f32 / (1u32 << 24) as f32 * 1e-3
        };
        let pos: Vec<Point3> = (0..n * n).map(|_| [rnd(), rnd(), rnd()]).collect();
        let mut tris = Vec::new();
        for j in 0..n - 1 {
            for i in 0..n - 1 {
                let v = (j * n + i) as u32;
                tris.push([v, v + 1, v + n as u32]);
                tris.push([v + 1, v + n as u32 + 1, v + n as u32]);
            }
        }
        let full = crossings_triangles_capped(&pos, &tris, u64::MAX, usize::MAX);
        assert!(full.complete && full.count > 20, "{} crossings", full.count);
        assert_eq!(full.pairs, brute(&pos, &tris));
        // Keep few: the same count, the first pairs.
        let few = crossings_triangles_capped(&pos, &tris, u64::MAX, 5);
        assert_eq!((few.count, few.tests, few.complete), (full.count, full.tests, true));
        assert_eq!(few.pairs, full.pairs[..5]);
        // Cap the tests: stops there, a lower count, the same every run.
        let cap = full.tests / 3;
        let part = crossings_triangles_capped(&pos, &tris, cap, 5);
        assert!(!part.complete && part.tests == cap && part.count < full.count, "{part:?}");
        assert_eq!(part, crossings_triangles_capped(&pos, &tris, cap, 5));
        // A cap of exactly every pair: complete; one fewer: not.
        let exact = crossings_triangles_capped(&pos, &tris, full.tests, usize::MAX);
        assert_eq!(exact, full);
        let short = crossings_triangles_capped(&pos, &tris, full.tests - 1, usize::MAX);
        assert!(!short.complete && short.tests == full.tests - 1, "{short:?}");
        // The same scan with and without `rayon` (the gate runs this test
        // under both): pinned.
        let mut h = 0xcbf2_9ce4_8422_2325u64;
        for v in [full.count as u64, full.tests, part.count as u64].into_iter().chain(full.pairs.iter().flatten().map(|&x| x as u64)) {
            h = (h ^ v).wrapping_mul(0x100_0000_01b3);
        }
        assert_eq!((full.count, full.tests, part.count, h), CAPPED_PIN, "{:#x}", h);
        // Flattened onto a plane: coplanar overlap does not count (and
        // every box still overlaps others).
        let flat: Vec<Point3> = pos.iter().map(|p| [p[0], 0.0, p[2]]).collect();
        assert_eq!(crossings_triangles_capped(&flat, &tris, u64::MAX, 5).count, 0);
        // Face pairs of the mesh agree (one triangle per face).
        let idx: Vec<u32> = tris.iter().flatten().copied().collect();
        if let Ok(m) = Mesh::from_triangles(&pos, &idx) {
            if m.num_faces() == tris.len() {
                assert_eq!(crossings_capped(&m, u64::MAX, 5).count, full.count);
            }
        }
    }

    #[test]
    fn matches_brute_force_and_is_deterministic() {
        // A crumpled sheet: a grid with pseudo-random heights folded over.
        let n = 14;
        let mut pos = Vec::new();
        let mut s = 12345u32;
        let mut rnd = || {
            s = s.wrapping_mul(1664525).wrapping_add(1013904223);
            (s >> 8) as f32 / (1u32 << 24) as f32
        };
        for j in 0..n {
            for i in 0..n {
                let (x, z) = (i as f32 / n as f32, j as f32 / n as f32);
                pos.push([(x * 6.0).sin() * 0.3 + x * 0.2, rnd() * 0.3, z + 0.2 * (x * 9.0).cos()]);
            }
        }
        let mut tris = Vec::new();
        for j in 0..n - 1 {
            for i in 0..n - 1 {
                let v = (j * n + i) as u32;
                tris.push([v, v + 1, v + n as u32]);
                tris.push([v + 1, v + n as u32 + 1, v + n as u32]);
            }
        }
        let got = crossings_triangles(&pos, &tris);
        assert!(!got.is_empty(), "the crumpled sheet should cross itself");
        assert_eq!(got, brute(&pos, &tris));
        assert_eq!(got, crossings_triangles(&pos, &tris));
    }

    #[test]
    fn bad_triangles_are_skipped() {
        let pos = vec![[0.0, 0.0, 0.0], [1.0, 0.0, 0.0], [0.0, 1.0, 0.0]];
        assert!(crossings_triangles(&pos, &[[0, 1, 9], [0, 0, 1], [0, 1, 2]]).is_empty());
        assert!(crossings_triangles(&[], &[]).is_empty());
    }
}
