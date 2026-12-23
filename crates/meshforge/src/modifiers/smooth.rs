//! Smooth: Blender's Smooth modifier, written from its manual and measured
//! against headless Blender 5.0.1 as a black box.
//!
//! Each pass moves every vertex `factor` of the way to the mean of the
//! midpoints of its edges, all vertices at once from the previous pass's
//! positions (Jacobi), only along the axes in `axes`. Open-border vertices
//! are smoothed like the others, from all their edges (along the border
//! and inwards), so open borders shrink. The mean of the edge midpoints is
//! half way between the vertex and the mean of its neighbours, so this is
//! [`crate::ops::smooth_vertices`] at half the factor; it is written out
//! here with the neighbours taken from the edge list (one sequential pass,
//! no per-vertex ring walks) and one spare position buffer, because a
//! modifier smooths every vertex.

use super::moved::{split, Topo};
use crate::math::{Point3, Scalar};
use crate::mesh::{Mesh, DEAD};

/// Smooths every vertex of `mesh` (see the module docs) and returns how
/// many vertices have an edge (the ones that can move). Nothing changes
/// when `repeat` or `factor` is 0 or no axis is given. Dead vertex slots
/// are skipped. `factor` is used as given: outside 0..2 each pass grows
/// the shape instead of shrinking it, so many passes can overflow to
/// infinite or NaN positions. The modifier stage limits `factor` to
/// -10..10 and `repeat` to 1000 and fails on a non-finite result; callers
/// of this function check their own.
pub fn smooth(mesh: &mut Mesh, factor: Scalar, repeat: u32, axes: [bool; 3]) -> usize {
    let (t, pos) = split(mesh);
    smooth_pos(t, pos, factor, repeat, axes)
}

/// [`smooth`] on positions `pos` over topology `t`.
pub(crate) fn smooth_pos(
    t: Topo<'_>,
    pos: &mut Vec<Point3>,
    factor: Scalar,
    repeat: u32,
    axes: [bool; 3],
) -> usize {
    let mesh = t;
    let nv = mesh.v_he.len();
    let ne = mesh.he.len() / 2;
    // Edge neighbours as CSR, in edge id order.
    let mut off = vec![0u32; nv + 1];
    for e in 0..ne {
        let a = mesh.he[2 * e].from;
        if a == DEAD {
            continue;
        }
        let b = mesh.he[2 * e + 1].from;
        off[a as usize + 1] += 1;
        off[b as usize + 1] += 1;
    }
    let mut movable = 0;
    for v in 0..nv {
        movable += (off[v + 1] > 0) as usize;
        off[v + 1] += off[v];
    }
    if movable == 0 || repeat == 0 || factor == 0.0 || axes == [false; 3] {
        return movable;
    }
    let mut at = off.clone();
    let mut nb = vec![0u32; off[nv] as usize];
    for e in 0..ne {
        let a = mesh.he[2 * e].from;
        if a == DEAD {
            continue;
        }
        let b = mesh.he[2 * e + 1].from;
        nb[at[a as usize] as usize] = b;
        at[a as usize] += 1;
        nb[at[b as usize] as usize] = a;
        at[b as usize] += 1;
    }
    drop(at);
    let f = 0.5 * factor;
    let mut buf = pos.clone();
    for _ in 0..repeat {
        let cur = &*pos;
        crate::ops::util::fill(&mut buf, |v| {
            let p = cur[v];
            let (a, b) = (off[v] as usize, off[v + 1] as usize);
            if a == b {
                return p;
            }
            let mut s = [0.0 as Scalar; 3];
            for &w in &nb[a..b] {
                let q = cur[w as usize];
                s[0] += q[0];
                s[1] += q[1];
                s[2] += q[2];
            }
            let inv = 1.0 / (b - a) as Scalar;
            let mut q = p;
            for k in 0..3 {
                if axes[k] {
                    q[k] = p[k] + f * (s[k] * inv - p[k]);
                }
            }
            q
        });
        std::mem::swap(pos, &mut buf);
    }
    movable
}
