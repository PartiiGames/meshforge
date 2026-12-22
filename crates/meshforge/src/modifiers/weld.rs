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
//! - [`WeldMode::Connected`]: the edges are visited in id order. An edge
//!   shorter than `distance` whose two ends are both still free merges
//!   them (at its midpoint); so only pairs joined by an edge merge, and
//!   each vertex at most once.
//!
//! Faces are then rebuilt as by merge by distance: faces that collapse
//! below three corners are removed, repeated corners are dropped, and
//! anything non-manifold the weld creates is repaired by the mesh builder.
//! Vertex layers and skin weights come from the group's first vertex;
//! corner and face layers follow their corners and faces.
//!
//! Differences from Blender: a meshforge mesh has no loose edges or
//! vertices, so a face that collapses to an edge leaves nothing behind
//! (Blender keeps the edge); Blender's vertex group and "Only Loose Edges"
//! options are not offered.

use crate::math::Scalar;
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
    /// Any vertices closer than the distance (greedy in slot order).
    #[default]
    All,
    /// Only the two ends of an edge shorter than the distance.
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

/// Welds `mesh` (see the module docs). Pairs strictly closer than
/// `distance` merge, so a distance of 0 (or less, or NaN) merges nothing.
/// If nothing merges the mesh is untouched; otherwise it is renumbered and
/// the result maps old vertices and faces to new ones.
pub fn weld(mesh: &mut Mesh, distance: Scalar, mode: WeldMode) -> MergeResult {
    let (out, r) = weld_from(mesh, distance, mode);
    if let Some(out) = out {
        *mesh = out;
    }
    r
}

/// [`weld`] that leaves `mesh` as it is: the welded mesh, or `None` when
/// nothing merges.
pub(crate) fn weld_from(mesh: &Mesh, distance: Scalar, mode: WeldMode) -> (Option<Mesh>, MergeResult) {
    let nv = mesh.v_he.len();
    let live: Vec<u32> = (0..nv as u32)
        .filter(|&v| mesh.v_he[v as usize] != DEAD)
        .collect();
    let d = if distance.is_nan() { 0.0 } else { distance.max(0.0) };
    let rep = match mode {
        WeldMode::All => groups_all(&mesh.pos, &live, d),
        WeldMode::Connected => groups_connected(mesh, &live, d),
    };
    crate::ops::rebuild_welded(mesh, &live, &rep, true)
}

/// Greedy groups of `live` (as indices into it): each vertex not yet taken,
/// in order, takes every free vertex less than `d` from it. The group's
/// root is its first (lowest) index.
fn groups_all(pos: &[crate::math::Point3], live: &[u32], d: Scalar) -> Vec<u32> {
    let n = live.len();
    // Close pairs as a neighbour list (CSR).
    let mut pairs: Vec<(u32, u32)> = Vec::new();
    crate::ops::merge_close_pairs(pos, live, d, true, |a, b| pairs.push((a, b)));
    let mut rep = vec![NONE; n];
    if pairs.is_empty() {
        return (0..n as u32).collect();
    }
    let mut off = vec![0u32; n + 1];
    for &(a, b) in &pairs {
        off[a as usize + 1] += 1;
        off[b as usize + 1] += 1;
    }
    for i in 0..n {
        off[i + 1] += off[i];
    }
    let mut fill = off.clone();
    let mut nb = vec![0u32; off[n] as usize];
    for &(a, b) in &pairs {
        nb[fill[a as usize] as usize] = b;
        fill[a as usize] += 1;
        nb[fill[b as usize] as usize] = a;
        fill[b as usize] += 1;
    }
    drop(pairs);
    for i in 0..n {
        if rep[i] != NONE {
            continue;
        }
        rep[i] = i as u32;
        for &j in &nb[off[i] as usize..off[i + 1] as usize] {
            // Every free neighbour comes later: an earlier one would have
            // started its own group and taken `i`.
            if rep[j as usize] == NONE {
                rep[j as usize] = i as u32;
            }
        }
    }
    rep
}

/// Pairs joined by a short edge (edges in id order, both ends free).
fn groups_connected(mesh: &Mesh, live: &[u32], d: Scalar) -> Vec<u32> {
    let n = live.len();
    let mut idx = vec![NONE; mesh.v_he.len()];
    for (i, &v) in live.iter().enumerate() {
        idx[v as usize] = i as u32;
    }
    let mut rep = vec![NONE; n];
    let d2 = d * d;
    for e in mesh.edges() {
        let (a, b) = mesh.edge_vertices(e);
        let (ia, ib) = (idx[a.index()], idx[b.index()]);
        if ia == NONE || ib == NONE || ia == ib {
            continue;
        }
        if rep[ia as usize] != NONE || rep[ib as usize] != NONE {
            continue;
        }
        let (p, q) = (mesh.pos[a.index()], mesh.pos[b.index()]);
        let (dx, dy, dz) = (p[0] - q[0], p[1] - q[1], p[2] - q[2]);
        if dx * dx + dy * dy + dz * dz < d2 {
            let r = ia.min(ib);
            rep[ia as usize] = r;
            rep[ib as usize] = r;
        }
    }
    for (i, r) in rep.iter_mut().enumerate() {
        if *r == NONE {
            *r = i as u32;
        }
    }
    rep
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
}
