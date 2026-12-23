//! Weld: Blender's Weld modifier, written from its manual and measured
//! against headless Blender 5.0.1 as a black box.
//!
//! Unlike [`crate::ops::merge_by_distance`] (every chain of close vertices
//! becomes one vertex, which keeps its lowest-slot member's position), a
//! weld is greedy and not transitive, and a merged vertex sits at the mean
//! of its group:
//!
//! - [`WeldMode::All`]: the vertices are visited in slot order. A vertex
//!   that no earlier vertex took starts a group and takes every vertex not
//!   yet taken that lies less than `distance` from it. With vertices at 0,
//!   0.6 and 1.2 on a line and a distance of 0.7, the first two merge (at
//!   0.3) and the third stays, although it is 0.6 from the second.
//! - [`WeldMode::Connected`]: the edges are visited in meshforge's edge
//!   order. Each vertex starts as its own group; an edge whose two ends
//!   are in different groups joins the groups when their current means
//!   (f32 sums over f32 counts) are at most `distance` apart. Chains of
//!   short edges therefore merge, but a chain grows only while its mean
//!   stays close: with vertices at 0, 0.1, 0.2, 0.3 and 0.4 joined in a
//!   line and a distance of 0.15, the result is one vertex at 0.1 (from the
//!   first three) and one at 0.35 (from the last two). Measured on chains
//!   and stars of short edges in Blender 5.0.1: the same groups and
//!   positions, including "at most" (an edge exactly `distance` long
//!   merges, and at distance 0 coincident ends merge), while mode
//!   [`WeldMode::All`] needs strictly less. Blender visits the edges in its
//!   own edge order, so on meshes built from faces the two programs can
//!   pick different chains.
//!
//! Faces are then rebuilt as by merge by distance: faces that collapse
//! below three corners are removed, repeated corners are dropped, and
//! anything non-manifold the weld creates is repaired by the mesh builder.
//! Vertex layers and skin weights come from the group's first vertex;
//! corner and face layers follow their corners and faces. A marked seam or
//! sharp edge stays marked when its two welded ends still share an edge.
//!
//! Mode `all` keeps O(n) memory whatever the distance: it bins the
//! vertices in a grid and each group's first vertex looks through its
//! neighbouring cells, so no list of close pairs is ever stored.
//!
//! Differences from Blender: a meshforge mesh has no loose edges or
//! vertices, so a face that collapses to an edge leaves nothing behind
//! (Blender keeps the edge); Blender's vertex group and "Only Loose Edges"
//! options are not offered.

use crate::math::{Point3, Scalar};
use crate::mesh::{Mesh, DEAD, NONE};
use crate::ops::MergeResult;

/// Which vertices a weld may merge.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
#[cfg_attr(
    feature = "command",
    derive(serde::Serialize, serde::Deserialize),
    serde(rename_all = "snake_case")
)]
pub enum WeldMode {
    /// Any vertices strictly closer than the distance (greedy in slot
    /// order, not transitive).
    #[default]
    All,
    /// Only along edges: in edge order, an edge joins the groups of its two
    /// ends when their means are at most the distance apart, so chains of
    /// short edges merge while their mean stays close.
    Connected,
}

impl WeldMode {
    /// `"all"` or `"connected"`.
    pub fn as_str(self) -> &'static str {
        match self {
            WeldMode::All => "all",
            WeldMode::Connected => "connected",
        }
    }
}

/// Welds `mesh` (see the module docs). In mode `all` pairs strictly closer
/// than `distance` merge; in mode `connected` groups whose means are at most
/// `distance` apart. A negative or NaN distance merges nothing. If nothing
/// merges, or a position is not finite, the mesh is untouched; otherwise it
/// is renumbered and the result maps old vertices and faces to new ones.
pub fn weld(mesh: &mut Mesh, distance: Scalar, mode: WeldMode) -> MergeResult {
    match weld_from(mesh, distance, mode) {
        Ok((Some(out), r)) => {
            *mesh = out;
            r
        }
        Ok((None, r)) => r,
        Err(_) => crate::ops::identity_merge(mesh),
    }
}

/// [`weld`] that leaves `mesh` as it is: the welded mesh, or `None` when
/// nothing merges. Fails on a non-finite position (the vertex slot).
pub(crate) fn weld_from(
    mesh: &Mesh,
    distance: Scalar,
    mode: WeldMode,
) -> Result<(Option<Mesh>, MergeResult), usize> {
    let nv = mesh.v_he.len();
    let live: Vec<u32> = (0..nv as u32)
        .filter(|&v| mesh.v_he[v as usize] != DEAD)
        .collect();
    if let Some(&v) = live
        .iter()
        .find(|&&v| mesh.pos[v as usize].iter().any(|c| !c.is_finite()))
    {
        return Err(v as usize);
    }
    if distance.is_nan() || distance < 0.0 {
        return Ok((None, crate::ops::identity_merge(mesh)));
    }
    let rep = match mode {
        WeldMode::All => groups_all(&mesh.pos, &live, distance),
        WeldMode::Connected => groups_connected(mesh, &live, distance),
    };
    // Positions were checked above, so the rebuild cannot fail; report the
    // first vertex if it ever does.
    crate::ops::rebuild_welded(mesh, &live, &rep, true, true)
        .map_err(|_| live.first().copied().unwrap_or(0) as usize)
}

/// Greedy groups of `live` (as indices into it): each vertex not yet taken,
/// in order, takes every free vertex less than `d` from it. The group's
/// root is its first (lowest) index. The vertices are binned in a grid of
/// cells at least `2 * d` wide, and a root looks only through the 27 cells
/// around its own, so memory stays O(n) for any `d`; the time is the roots'
/// neighbourhood sizes, small when `d` is small and few roots when it is
/// large.
fn groups_all(pos: &[Point3], live: &[u32], d: Scalar) -> Vec<u32> {
    let n = live.len();
    if n < 2 || d.is_nan() || d <= 0.0 {
        return (0..n as u32).collect();
    }
    let g = crate::ops::MergeCells::new(pos, live, d);
    let p = |i: usize| pos[live[i] as usize];
    let d2 = d * d;
    let nc = g.cell_key.len();
    let (d1, d2s) = (g.dim[1] as i64, g.dim[2] as i64);
    let mut rep = vec![NONE; n];
    for i in 0..n {
        if rep[i] != NONE {
            continue;
        }
        rep[i] = i as u32;
        let x = p(i);
        let k = g.key_of(x) as i64;
        for dx in -1i64..=1 {
            for dy in -1i64..=1 {
                // The three cells along z are consecutive keys (the grid
                // has a one-cell border, so no key wraps).
                let base = k + (dx * d1 + dy) * d2s;
                let (lo, hi) = ((base - 1) as u64, (base + 1) as u64);
                let mut c = g.cell_key.partition_point(|&ck| ck < lo);
                while c < nc && g.cell_key[c] <= hi {
                    let (s, e) = (g.cell_start[c] as usize, g.cell_start[c + 1] as usize);
                    for &(_, j) in &g.keys[s..e] {
                        let j = j as usize;
                        if rep[j] != NONE {
                            continue;
                        }
                        let y = p(j);
                        let ddx = x[0] - y[0];
                        let ddy = x[1] - y[1];
                        let ddz = x[2] - y[2];
                        // Every free vertex this close comes later: an
                        // earlier one would have started its own group and
                        // taken `i`.
                        if ddx * ddx + ddy * ddy + ddz * ddz < d2 {
                            rep[j] = i as u32;
                        }
                    }
                    c += 1;
                }
            }
        }
    }
    rep
}

/// Connected groups (see the module docs), as indices into `live`.
fn groups_connected(mesh: &Mesh, live: &[u32], d: Scalar) -> Vec<u32> {
    let mut idx = vec![NONE; mesh.v_he.len()];
    for (i, &v) in live.iter().enumerate() {
        idx[v as usize] = i as u32;
    }
    let edges = mesh.edges().filter_map(|e| {
        let (a, b) = mesh.edge_vertices(e);
        let (ia, ib) = (idx[a.index()], idx[b.index()]);
        (ia != NONE && ib != NONE).then_some((ia, ib))
    });
    connected_groups(|i| mesh.pos[live[i] as usize], live.len(), edges, d)
}

/// Joins groups of the points `0..n` along `edges` in order while their
/// means are at most `d` apart. The root of a group is its lowest index.
fn connected_groups(
    p: impl Fn(usize) -> Point3,
    n: usize,
    edges: impl IntoIterator<Item = (u32, u32)>,
    d: Scalar,
) -> Vec<u32> {
    fn find(parent: &mut [u32], mut x: u32) -> u32 {
        while parent[x as usize] != x {
            let g = parent[parent[x as usize] as usize];
            parent[x as usize] = g;
            x = g;
        }
        x
    }
    let mut parent: Vec<u32> = (0..n as u32).collect();
    let mut sum: Vec<Point3> = (0..n).map(&p).collect();
    let mut count = vec![1u32; n];
    let d2 = d * d;
    for (a, b) in edges {
        let (ra, rb) = (find(&mut parent, a), find(&mut parent, b));
        if ra == rb {
            continue;
        }
        let (ra, rb) = (ra as usize, rb as usize);
        let (ca, cb) = (count[ra] as Scalar, count[rb] as Scalar);
        let mut q = 0.0;
        for k in 0..3 {
            let t = sum[ra][k] / ca - sum[rb][k] / cb;
            q += t * t;
        }
        if q <= d2 {
            let (lo, hi) = (ra.min(rb), ra.max(rb));
            parent[hi] = lo as u32;
            for k in 0..3 {
                sum[lo][k] += sum[hi][k];
            }
            count[lo] += count[hi];
        }
    }
    (0..n as u32).map(|i| find(&mut parent, i)).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn groups(p: &[[f32; 3]], d: f32) -> Vec<u32> {
        let live: Vec<u32> = (0..p.len() as u32).collect();
        groups_all(p, &live, d)
    }

    /// Groups of loose points measured with Blender 5.0.1's Weld modifier
    /// (mode All) as a black box.
    #[test]
    fn all_mode_groups_like_blender() {
        let line = |xs: &[f32]| xs.iter().map(|&x| [x, 0.0, 0.0]).collect::<Vec<_>>();
        // 0 takes 0.6 but not 1.2; 5 takes 5.3 and (5.25, 0.1).
        let mut p = line(&[0.0, 0.6, 1.2, 5.0, 5.3]);
        p.push([5.25, 0.1, 0.0]);
        assert_eq!(groups(&p, 0.7), [0, 0, 2, 3, 3, 3]);
        // The same points in reverse order group differently.
        p.reverse();
        assert_eq!(groups(&p, 0.7), [0, 0, 0, 3, 3, 5]);
        // A taken vertex starts nothing: -0.3 takes 0; 0.3 stays.
        assert_eq!(groups(&line(&[-0.3, 0.0, 0.3, 2.0]), 0.35), [0, 0, 2, 3]);
        assert_eq!(groups(&line(&[0.3, 0.0, -0.3]), 0.35), [0, 0, 2]);
        // Strictly closer: at exactly the distance nothing merges.
        assert_eq!(groups(&line(&[0.0, 0.5]), 0.5), [0, 1]);
        assert_eq!(groups(&line(&[0.0, 0.0]), 0.0), [0, 1]);
    }

    /// The pair-list grouping this module used before (every close pair
    /// stored), kept as the reference the grid walk must equal.
    fn groups_all_pairs(p: &[[f32; 3]], d: f32) -> Vec<u32> {
        let live: Vec<u32> = (0..p.len() as u32).collect();
        let n = live.len();
        let mut nb: Vec<Vec<u32>> = vec![Vec::new(); n];
        crate::ops::merge_close_pairs(p, &live, d, true, |a, b| {
            nb[a as usize].push(b);
            nb[b as usize].push(a);
        });
        let mut rep = vec![NONE; n];
        for i in 0..n {
            if rep[i] != NONE {
                continue;
            }
            rep[i] = i as u32;
            for &j in &nb[i] {
                if rep[j as usize] == NONE {
                    rep[j as usize] = i as u32;
                }
            }
        }
        rep
    }

    #[test]
    fn grid_walk_equals_the_pair_list() {
        let mut s = 0x2545_f491_4f6c_dd1du64;
        let mut r = move || {
            s ^= s << 13;
            s ^= s >> 7;
            s ^= s << 17;
            (s >> 40) as f32 / (1u64 << 24) as f32
        };
        for (n, d) in [
            (300, 0.05),
            (300, 0.2),
            (500, 0.01),
            (200, 3.0),
            (400, 0.0),
            (50, 1e-6),
        ] {
            let mut p: Vec<[f32; 3]> = (0..n).map(|_| [r(), r() * 0.5, r() * 2.0]).collect();
            // Some exact repeats and a pair exactly `d` apart.
            for k in 0..10 {
                p[n - 1 - k] = p[k];
            }
            p.push([0.25, 0.25, 0.25]);
            p.push([0.25 + d, 0.25, 0.25]);
            // Negative coordinates, and rows spaced by the cell width (2d)
            // with points half a distance and almost a distance either side.
            let c = 2.0 * d;
            for k in 0..8 {
                let x = -1.0 + c * k as f32;
                p.push([x, -0.5, -0.25]);
                p.push([x + 0.5 * d, -0.5, -0.25]);
                p.push([x - 0.999 * d, -0.5 + 0.5 * d, -0.25]);
                p.push([-x, -1.0 + c, -0.25 - d]);
            }
            assert_eq!(groups(&p, d), groups_all_pairs(&p, d), "n {n} d {d}");
        }
    }

    /// A distance far larger than the mesh: the old pair list held every
    /// pair (n^2 / 2, about 4.5e8 here); the grid walk keeps O(n) memory and
    /// one root takes everything.
    #[test]
    fn huge_distance_stays_linear() {
        let n = 30_000;
        let p: Vec<[f32; 3]> = (0..n)
            .map(|i| [(i % 173) as f32 * 0.01, (i / 173) as f32 * 0.01, 0.0])
            .collect();
        let g = groups(&p, 1e3);
        assert!(g.iter().all(|&r| r == 0));
    }

    fn chain(xs: &[f32], edges: &[(u32, u32)], d: f32) -> Vec<f32> {
        let p: Vec<Point3> = xs.iter().map(|&x| [x, 0.0, 0.0]).collect();
        let rep = connected_groups(|i| p[i], p.len(), edges.iter().copied(), d);
        let mut out = Vec::new();
        for (i, &r) in rep.iter().enumerate() {
            if r as usize == i {
                let m: Vec<f64> = (0..p.len())
                    .filter(|&j| rep[j] as usize == i)
                    .map(|j| p[j][0] as f64)
                    .collect();
                out.push((m.iter().sum::<f64>() / m.len() as f64) as f32);
            }
        }
        out
    }

    fn line(n: usize) -> Vec<(u32, u32)> {
        (0..n as u32 - 1).map(|i| (i, i + 1)).collect()
    }

    /// Chains, stars and edge orders measured with Blender 5.0.1's Weld
    /// modifier (mode Connected) on loose edges, as a black box: the
    /// resulting vertex positions (x, 4 decimals as Blender printed them).
    #[test]
    fn connected_chains_like_blender() {
        let close = |got: Vec<f32>, want: &[f32]| {
            assert_eq!(got.len(), want.len(), "{got:?} vs {want:?}");
            for (g, w) in got.iter().zip(want) {
                assert!((g - w).abs() < 6e-5, "{got:?} vs {want:?}");
            }
        };
        let k: Vec<f32> = (0..21).map(|i| i as f32 * 0.05).collect();
        // (points, edges (None: a line), distance, Blender's positions)
        type Case<'a> = (&'a [f32], Option<&'a [(u32, u32)]>, f32, &'a [f32]);
        let cases: &[Case] = &[
            (&[0.0, 0.1, 0.2, 0.3, 0.4], None, 0.15, &[0.1, 0.35]),
            (&[0.0, 0.1, 0.2, 0.3], None, 0.15, &[0.1, 0.3]),
            (&[0.0, 0.1, 0.15, 0.25], None, 0.12, &[0.0833, 0.25]),
            (&[0.0, 0.1, 0.22], None, 0.15, &[0.05, 0.22]),
            (&[0.0, 0.14, 0.27], None, 0.15, &[0.07, 0.27]),
            (&[0.27, 0.14, 0.0], None, 0.15, &[0.205, 0.0]),
            (
                &[0.0, 0.1, 0.2, 0.3, 0.4, 0.5, 0.6],
                None,
                0.15,
                &[0.1, 0.4, 0.6],
            ),
            (&[0.0, 0.1, 0.2, 0.25], None, 0.15, &[0.1375]),
            (&[0.0, 0.12, 0.24, 0.36], None, 0.15, &[0.06, 0.3]),
            (
                &[0.0, 0.14, 0.28, 0.42, 0.56],
                None,
                0.15,
                &[0.07, 0.35, 0.56],
            ),
            (&k, None, 0.15, &[0.125, 0.425, 0.7, 0.925]),
            (
                &[0.0, 0.1, 0.2, 0.3],
                Some(&[(0, 1), (2, 3), (1, 2)]),
                0.15,
                &[0.05, 0.25],
            ),
            (
                &[0.0, 0.1, 0.14, 0.24],
                Some(&[(0, 1), (2, 3), (1, 2)]),
                0.15,
                &[0.12],
            ),
            (&[0.0, 0.1, 0.21], None, 0.15, &[0.05, 0.21]),
            (&[0.0, 0.1, 0.19], None, 0.15, &[0.0967]),
            (&[0.0, 0.1, 0.19, 0.26], None, 0.15, &[0.0967, 0.26]),
            (&[0.0, 0.14, 0.2], None, 0.15, &[0.1133]),
            (
                &[0.0, 0.14, 0.2],
                Some(&[(1, 2), (0, 1)]),
                0.15,
                &[0.0, 0.17],
            ),
            (
                &[0.0, 0.1, 0.3],
                Some(&[(0, 2), (0, 1)]),
                0.15,
                &[0.05, 0.3],
            ),
            // At exactly the distance an edge merges; at 0, coincident ends.
            (&[0.0, 0.5], None, 0.5, &[0.25]),
            (&[0.0, 0.25], None, 0.25, &[0.125]),
            (&[0.0, 0.0], None, 0.0, &[0.0]),
        ];
        for &(xs, e, d, want) in cases {
            let l = line(xs.len());
            close(chain(xs, e.unwrap_or(&l), d), want);
        }
    }
}
