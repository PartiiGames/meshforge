//! Self-intersection check for cloth: triangle pairs of one surface that
//! pass through each other.
//!
//! [`crossings_triangles`] takes a triangle list, builds the crate's BVH
//! over it (the one [`ClothCollider`](super::ClothCollider) uses) and tests
//! every pair of triangles whose boxes overlap and that share no vertex
//! (so neighbours across an edge or a corner never count). [`crossings`]
//! does the same on a [`Mesh`], faces fanned into triangles, and reports
//! face pairs.
//!
//! **The test.** Two triangles cross when an edge of one passes strictly
//! through the interior of the other: its ends strictly on opposite sides
//! of the other's plane, and the line through it strictly inside the
//! other's three edges. Each side is the sign of an `orient3d` determinant
//! evaluated in `f64` (the `f32` coordinates convert exactly) with
//! Shewchuk's error bound for it ("Adaptive Precision Floating-Point
//! Arithmetic and Fast Robust Geometric Predicates", 1997): a sign the bound
//! cannot certify counts as zero. So a reported pair certainly crosses;
//! touching, coplanar contact and configurations within about `1e-15` of
//! the coordinates' scale from touching (far below `f32` resolution) do not
//! count. Two non-coplanar triangles whose interiors meet always have an
//! edge of one meeting the other, so only such degenerate contacts are left
//! out.
//!
//! **Determinism.** The predicates are plain `f64` arithmetic (no fused
//! multiply-add, no platform maths), and the result is sorted, so it is the
//! same on every platform, with or without `rayon`.

use crate::math::Point3;
use crate::mesh::Mesh;
use crate::weights::bvh::Bvh;

type P = [f64; 3];

#[inline]
fn p64(p: Point3) -> P {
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

/// Triangle pairs `[i, j]` (`i < j`, indices into `tris`) of the surface
/// `tris` over `positions` that pass through each other, sorted; pairs
/// sharing a vertex are never tested. Triangles with an out-of-range or
/// repeated vertex are skipped. See the module docs for the test.
pub fn crossings_triangles(positions: &[Point3], tris: &[[u32; 3]]) -> Vec<[u32; 2]> {
    let n = positions.len();
    let ok = |t: &[u32; 3]| {
        t.iter().all(|&v| (v as usize) < n) && t[0] != t[1] && t[1] != t[2] && t[0] != t[2]
    };
    let valid: Vec<[u32; 3]> = tris.iter().map(|t| if ok(t) { *t } else { [u32::MAX; 3] }).collect();
    // Invalid triangles get an out-of-range index, which the BVH skips.
    let bvh = Bvh::new(positions, &valid);
    let corners = |t: [u32; 3]| t.map(|v| p64(positions[v as usize]));
    let of = |i: usize| -> Vec<[u32; 2]> {
        let t = valid[i];
        if t[0] == u32::MAX {
            return Vec::new();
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
        let mut out = Vec::new();
        bvh.for_each_box_overlap(mn, mx, |j| {
            if j as usize <= i {
                return;
            }
            let s = valid[j as usize];
            if s.iter().any(|v| t.contains(v)) {
                return;
            }
            if tris_cross(ct, corners(s)) {
                out.push([i as u32, j]);
            }
        });
        out
    };
    #[cfg(feature = "rayon")]
    let mut pairs: Vec<[u32; 2]> = {
        use rayon::prelude::*;
        (0..valid.len()).into_par_iter().flat_map_iter(of).collect()
    };
    #[cfg(not(feature = "rayon"))]
    let mut pairs: Vec<[u32; 2]> = (0..valid.len()).flat_map(of).collect();
    pairs.sort_unstable();
    pairs
}

/// Face pairs `[f, g]` (`f < g`, raw face ids) of `mesh` that pass through
/// each other, sorted: faces fanned into triangles as the cloth does, and a
/// pair listed once if any of their triangles cross ([`crossings_triangles`]:
/// triangles sharing a vertex are never tested, so neither are faces
/// sharing an edge or a corner where they meet).
pub fn crossings(mesh: &Mesh) -> Vec<[u32; 2]> {
    let ht = mesh.triangulate();
    let tris: Vec<[u32; 3]> = ht
        .iter()
        .map(|t| t.map(|h| mesh.from_vertex(h).raw()))
        .collect();
    let face: Vec<u32> = ht
        .iter()
        .map(|t| mesh.face(t[0]).map_or(u32::MAX, |f| f.raw()))
        .collect();
    let mut pairs: Vec<[u32; 2]> = crossings_triangles(mesh.positions(), &tris)
        .into_iter()
        .map(|[i, j]| {
            let (f, g) = (face[i as usize], face[j as usize]);
            [f.min(g), f.max(g)]
        })
        .filter(|[f, g]| f != g)
        .collect();
    pairs.sort_unstable();
    pairs.dedup();
    pairs
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Brute force over every pair, with the same predicate.
    fn brute(pos: &[Point3], tris: &[[u32; 3]]) -> Vec<[u32; 2]> {
        let c = |t: [u32; 3]| t.map(|v| p64(pos[v as usize]));
        let mut out = Vec::new();
        for i in 0..tris.len() {
            for j in i + 1..tris.len() {
                if tris[j].iter().any(|v| tris[i].contains(v)) {
                    continue;
                }
                if tris_cross(c(tris[i]), c(tris[j])) {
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
    fn shared_vertex_and_edge_pairs_are_not_counted() {
        // A folded-over fan: triangles sharing an edge or a corner that
        // fold through each other's planes are never tested.
        let pos = vec![
            [0.0, 0.0, 0.0],
            [1.0, 0.0, 0.0],
            [0.0, 0.0, 1.0],
            [0.5, -1.0, 0.2],
            [0.6, 1.0, 0.2],
        ];
        // [0,1,2] and [0,3,4] share vertex 0, and [0,3,4]'s edge 3-4 passes
        // through [0,1,2]; [0,1,2] and [1,2,3] share edge 1-2.
        let tris = [[0, 1, 2], [0, 3, 4], [1, 2, 3]];
        assert!(crossings_triangles(&pos, &tris).is_empty());
        // The same edge 3-4 on a triangle with its own third vertex does.
        let mut pos2 = pos.clone();
        pos2.push([0.4, 0.0, -0.5]);
        assert_eq!(crossings_triangles(&pos2, &[[0, 1, 2], [5, 3, 4]]), vec![[0, 1]]);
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
