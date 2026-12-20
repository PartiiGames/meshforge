//! Filling open boundary loops: `fill_holes` (one n-gon per loop, or
//! triangles with optional beauty flips, nested loops as holes; Blender's
//! Fill / Make Face), `fill_fan` (a triangle fan around a centre vertex per
//! loop) and `grid_fill` (a quad grid over one loop; Blender's
//! Grid Fill), written from the Blender manual.
//!
//! Grid fill splits a loop of `2 (a + b)` vertices into four sides of `a`,
//! `b`, `a`, `b` edges starting `offset` vertices along the loop, and fills
//! it with `a x b` quads; inner vertices come from the bilinearly blended
//! Coons patch of the four sides, so a planar loop gives a planar grid and
//! a curved loop a smooth patch. Vertex layers and skin weights of inner
//! vertices blend the four side points the same way.
//!
//! Corner layers (UVs, colours): a new face's corner at a loop vertex takes
//! the value of the old face across the boundary edge leaving that vertex
//! (as Blender's Make Face copies from the faces around); corners at new
//! vertices blend those values with the vertex's position weights.

use super::fill_loops::{fill_loops_with, inherit_face_layers, CornerSources, FillStyle};
use super::util::{blend_weights, lerp_value};
use crate::handles::{FaceId, HalfEdgeId, VertId};
use crate::math::{add, cross, scale, sub, Point3, Vec3};
use crate::mesh::Mesh;
use std::fmt;

/// Longest loop the `fill` command triangulates (mode triangles): the
/// exact ear clipping has a fixed work allowance, which loops up to this
/// size stay well inside. Longer loops are refused there (n-gon and fan
/// fills have no limit); [`fill_holes`] itself leaves an outline it cannot
/// finish within the allowance unfilled.
pub const MAX_TRIANGULATED_LOOP: usize = 2048;

/// What [`fill_holes`] / [`grid_fill`] made.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct FillResult {
    /// New faces.
    pub faces: Vec<FaceId>,
    /// New inner vertices (grid fill).
    pub new_vertices: Vec<VertId>,
    /// Loops that could not be filled.
    pub unfilled: usize,
}

/// Why a fill refused (the mesh is unchanged).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum FillError {
    /// A half-edge is not on an open boundary.
    NotBoundary,
    /// Grid fill: the loop has an odd vertex count, fewer than 4, or the
    /// span leaves no room for the other side.
    BadSpan {
        /// Vertices in the loop.
        loop_len: usize,
    },
    /// Grid fill: a face could not be added (the loop touches itself).
    Topology,
}

impl fmt::Display for FillError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            FillError::NotBoundary => write!(f, "the edge is not on an open boundary"),
            FillError::BadSpan { loop_len } => write!(
                f,
                "grid fill needs an even loop of 4 or more vertices and a span below half of it (loop has {loop_len})"
            ),
            FillError::Topology => write!(f, "the loop touches itself, so no grid fits"),
        }
    }
}

impl std::error::Error for FillError {}

fn loop_of(mesh: &Mesh, h: HalfEdgeId) -> Result<Vec<VertId>, FillError> {
    if !mesh.is_halfedge_alive(h) || !mesh.is_boundary_halfedge(h) {
        return Err(FillError::NotBoundary);
    }
    Ok(mesh
        .loop_halfedges(h)
        .map(|x| mesh.from_vertex(x))
        .collect())
}

/// Newell normal of a vertex loop (unnormalised).
fn newell(mesh: &Mesh, l: &[VertId]) -> Vec3 {
    let mut n = [0.0f32; 3];
    for i in 0..l.len() {
        let (a, b) = (mesh.position(l[i]), mesh.position(l[(i + 1) % l.len()]));
        n = add(n, cross(a, b));
    }
    n
}

/// Fills the boundary loops through `loops` (one boundary half-edge per
/// loop; duplicates of a loop are ignored). Loops are grouped first: loops
/// whose planes are parallel and close together (a loop and the loops
/// inside it, like a cut through a hollow part) are filled together along
/// their group's summed normal, so loops inside others become holes; every
/// other loop is filled on its own along its own normal (the two rims of an
/// open tube each get a cap).
pub fn fill_holes(
    mesh: &mut Mesh,
    loops: &[HalfEdgeId],
    triangles: bool,
    beauty: bool,
) -> Result<FillResult, FillError> {
    let mut ls: Vec<Vec<VertId>> = Vec::new();
    let mut seen: Vec<HalfEdgeId> = Vec::new();
    for &h in loops {
        let l = loop_of(mesh, h)?;
        if seen.iter().any(|&s| mesh.loop_halfedges(h).any(|x| x == s)) {
            continue;
        }
        seen.push(h);
        ls.push(l);
    }
    let style = FillStyle { triangles, beauty };
    let mut res = FillResult::default();
    for (group, n) in coplanar_groups(mesh, &ls) {
        let gl: Vec<Vec<VertId>> = group.iter().map(|&i| ls[i].clone()).collect();
        let o = fill_loops_with(mesh, &gl, n, style);
        res.faces.extend(o.faces);
        res.unfilled += o.unfilled;
    }
    Ok(res)
}

/// Groups of loops (indices, in order of their first loop) that lie in
/// one plane, each with its summed Newell normal ([0, 0, 1] if that
/// cancels). Two loops share a plane when their normals are parallel or
/// opposite within about 10 degrees (a hole runs against its outline) and
/// each one's centroid lies within 2% of the pair's size of the other's
/// plane.
fn coplanar_groups(mesh: &Mesh, ls: &[Vec<VertId>]) -> Vec<(Vec<usize>, Vec3)> {
    let k = ls.len();
    let info: Vec<(Vec3, [f64; 3], f64)> = ls
        .iter()
        .map(|l| {
            let n = newell(mesh, l);
            let (mut c, mut lo, mut hi) = ([0.0f64; 3], [f64::INFINITY; 3], [f64::NEG_INFINITY; 3]);
            for &v in l {
                let p = mesh.position(v);
                for a in 0..3 {
                    c[a] += p[a] as f64;
                    lo[a] = lo[a].min(p[a] as f64);
                    hi[a] = hi[a].max(p[a] as f64);
                }
            }
            let m = l.len().max(1) as f64;
            let size = (0..3).map(|a| hi[a] - lo[a]).fold(0.0f64, f64::max);
            (
                n,
                c.map(|x| x / m),
                if size.is_finite() { size } else { 0.0 },
            )
        })
        .collect();
    let unit = |n: Vec3| -> Option<[f64; 3]> {
        let l = ((n[0] as f64).powi(2) + (n[1] as f64).powi(2) + (n[2] as f64).powi(2)).sqrt();
        (l > 0.0 && l.is_finite()).then(|| [n[0] as f64 / l, n[1] as f64 / l, n[2] as f64 / l])
    };
    let mut parent: Vec<usize> = (0..k).collect();
    fn find(p: &mut [usize], mut i: usize) -> usize {
        while p[i] != i {
            p[i] = p[p[i]];
            i = p[i];
        }
        i
    }
    let cos_limit = 10f64.to_radians().cos();
    for i in 0..k {
        let Some(ni) = unit(info[i].0) else { continue };
        for j in i + 1..k {
            let Some(nj) = unit(info[j].0) else { continue };
            let d = ni[0] * nj[0] + ni[1] * nj[1] + ni[2] * nj[2];
            if d.abs() < cos_limit {
                continue;
            }
            let (ci, cj) = (info[i].1, info[j].1);
            let off = [cj[0] - ci[0], cj[1] - ci[1], cj[2] - ci[2]];
            let tol = 0.02 * info[i].2.max(info[j].2);
            let di = (off[0] * ni[0] + off[1] * ni[1] + off[2] * ni[2]).abs();
            let dj = (off[0] * nj[0] + off[1] * nj[1] + off[2] * nj[2]).abs();
            if di <= tol && dj <= tol {
                let (a, b) = (find(&mut parent, i), find(&mut parent, j));
                if a != b {
                    parent[a.max(b)] = a.min(b);
                }
            }
        }
    }
    let mut groups: Vec<(Vec<usize>, Vec3)> = Vec::new();
    let mut slot: Vec<usize> = vec![usize::MAX; k];
    for i in 0..k {
        let r = find(&mut parent, i);
        if slot[r] == usize::MAX {
            slot[r] = groups.len();
            groups.push((Vec::new(), [0.0; 3]));
        }
        let g = &mut groups[slot[r]];
        g.0.push(i);
        g.1 = add(g.1, info[i].0);
    }
    for g in &mut groups {
        if g.1 == [0.0; 3] {
            g.1 = [0.0, 0.0, 1.0];
        }
    }
    groups
}

/// Closes each boundary loop through `loops` (one boundary half-edge per
/// loop; duplicates ignored) with a triangle fan around a new centre
/// vertex at the mean of the loop's vertices (Blender's Make Face then
/// Poke with the median centre). Each loop is fanned on its own: loops
/// inside others are not kept as holes. The centre's vertex layers, skin
/// weights and corner layers are the loop's mean; loops of fewer than 3
/// vertices are counted in `unfilled`.
pub fn fill_fan(mesh: &mut Mesh, loops: &[HalfEdgeId]) -> Result<FillResult, FillError> {
    let mut ls: Vec<(HalfEdgeId, Vec<VertId>)> = Vec::new();
    for &h in loops {
        let l = loop_of(mesh, h)?;
        if ls
            .iter()
            .any(|(s, _)| mesh.loop_halfedges(h).any(|x| x == *s))
        {
            continue;
        }
        ls.push((h, l));
    }
    let corners = CornerSources::from_loops(mesh, ls.iter().map(|(h, _)| *h));
    let total: usize = ls.iter().map(|(_, l)| l.len()).sum();
    mesh.reserve_grow(ls.len(), total, total);
    let mut res = FillResult::default();
    for (_, l) in &ls {
        let n = l.len();
        if n < 3 {
            res.unfilled += 1;
            continue;
        }
        // f64 mean in loop order: the same on every target.
        let mut c = [0.0f64; 3];
        for &v in l {
            let p = mesh.position(v);
            for k in 0..3 {
                c[k] += p[k] as f64;
            }
        }
        let c = c.map(|x| (x / n as f64) as f32);
        let w = 1.0 / n as f32;
        let srcs: Vec<(u32, f32)> = l.iter().map(|v| (v.0, w)).collect();
        let m = mesh.add_vertex(c).0;
        for (_, d) in &mut mesh.vattrs.layers {
            for (k, &(s, _)) in srcs.iter().enumerate() {
                if k == 0 {
                    d.copy_value(s as usize, m as usize);
                } else {
                    lerp_value(d, m as usize, s as usize, 1.0 / (k + 1) as f32, m as usize);
                }
            }
        }
        if let Some(sw) = &mut mesh.weights {
            let (buf, k) = blend_weights(sw, &srcs);
            sw.set(m as usize, &buf[..k as usize]).expect("valid blend");
        }
        res.new_vertices.push(VertId(m));
        for i in 0..n {
            let t = [l[i], l[(i + 1) % n], VertId(m)];
            match mesh.add_face(&t) {
                Ok(f) => {
                    inherit_face_layers(mesh, f);
                    corners.apply_blended(mesh, f, &|v| (v == m).then(|| srcs.clone()));
                    res.faces.push(f);
                }
                Err(_) => {
                    // Not expected (the loop is open and the centre new);
                    // undo this loop's fan.
                    let k = res.faces.len() - i;
                    for f in res.faces.drain(k..) {
                        let _ = mesh.delete_face(f, false);
                    }
                    let _ = mesh.delete_isolated_vertex(VertId(m));
                    res.new_vertices.pop();
                    res.unfilled += 1;
                    break;
                }
            }
        }
    }
    Ok(res)
}

/// Fills the boundary loop through `h` with an `a x b` quad grid, `a` =
/// `span` (default: a quarter of the loop, rounded down, at least 1),
/// sides starting `offset` vertices after `h`'s origin.
pub fn grid_fill(
    mesh: &mut Mesh,
    h: HalfEdgeId,
    span: Option<usize>,
    offset: usize,
) -> Result<FillResult, FillError> {
    let l0 = loop_of(mesh, h)?;
    let n = l0.len();
    let a = span.unwrap_or(n / 4).max(1);
    if n < 4 || n % 2 == 1 || 2 * a >= n {
        return Err(FillError::BadSpan { loop_len: n });
    }
    let b = n / 2 - a;
    let l: Vec<u32> = (0..n).map(|i| l0[(i + offset) % n].0).collect();
    // Grid g[i][j], i in 0..=a, j in 0..=b, boundary from the loop.
    let idx = |i: usize, j: usize| -> Option<u32> {
        if j == 0 {
            Some(l[i])
        } else if i == a {
            Some(l[a + j])
        } else if j == b {
            Some(l[2 * a + b - i])
        } else if i == 0 {
            Some(l[(n - j) % n])
        } else {
            None
        }
    };
    // A loop through one vertex twice cannot take a grid.
    let mut sorted = l.clone();
    sorted.sort_unstable();
    if sorted.windows(2).any(|w| w[0] == w[1]) {
        return Err(FillError::Topology);
    }
    mesh.reserve_grow((a - 1) * (b - 1), 2 * a * b, a * b);
    let mut res = FillResult::default();
    let corners = CornerSources::from_loops(mesh, [h]);
    // Source vertices and weights of each inner vertex (for corner layers).
    let mut inner_src: Vec<Vec<(u32, f32)>> = Vec::new();
    let mut g = vec![0u32; (a + 1) * (b + 1)];
    let p = |m: &Mesh, v: u32| -> Point3 { m.pos[v as usize] };
    for j in 0..=b {
        for i in 0..=a {
            if let Some(v) = idx(i, j) {
                g[j * (a + 1) + i] = v;
                continue;
            }
            let (u, w) = (i as f32 / a as f32, j as f32 / b as f32);
            // Coons patch: ruled in u + ruled in w - bilinear corners.
            let (b0, b1) = (idx(i, 0).unwrap(), idx(i, b).unwrap());
            let (s0, s1) = (idx(0, j).unwrap(), idx(a, j).unwrap());
            let (c00, c10, c01, c11) = (
                idx(0, 0).unwrap(),
                idx(a, 0).unwrap(),
                idx(0, b).unwrap(),
                idx(a, b).unwrap(),
            );
            let lin = |x: Point3, y: Point3, t: f32| add(scale(x, 1.0 - t), scale(y, t));
            let ruled_w = lin(p(mesh, b0), p(mesh, b1), w);
            let ruled_u = lin(p(mesh, s0), p(mesh, s1), u);
            let bil = lin(
                lin(p(mesh, c00), p(mesh, c10), u),
                lin(p(mesh, c01), p(mesh, c11), u),
                w,
            );
            let q = sub(add(ruled_w, ruled_u), bil);
            let m = mesh.add_vertex(q).0;
            // Layers: blend the two ruled pairs equally.
            let srcs = [
                (b0, (1.0 - w) * 0.5),
                (b1, w * 0.5),
                (s0, (1.0 - u) * 0.5),
                (s1, u * 0.5),
            ];
            for (_, d) in &mut mesh.vattrs.layers {
                let mut acc = 0.0f32;
                for &(s, wt) in &srcs {
                    if wt <= 0.0 {
                        continue;
                    }
                    acc += wt;
                    if acc == wt {
                        d.copy_value(s as usize, m as usize);
                    } else {
                        lerp_value(d, m as usize, s as usize, wt / acc, m as usize);
                    }
                }
            }
            if let Some(sw) = &mut mesh.weights {
                let (buf, k) = blend_weights(sw, &srcs);
                sw.set(m as usize, &buf[..k as usize]).expect("valid blend");
            }
            res.new_vertices.push(VertId(m));
            inner_src.push(srcs.to_vec());
            g[j * (a + 1) + i] = m;
        }
    }
    for j in 0..b {
        for i in 0..a {
            let q = [
                g[j * (a + 1) + i],
                g[j * (a + 1) + i + 1],
                g[(j + 1) * (a + 1) + i + 1],
                g[(j + 1) * (a + 1) + i],
            ];
            match mesh.add_face(&q.map(VertId)) {
                Ok(f) => {
                    inherit_face_layers(mesh, f);
                    let first = res.new_vertices.first().map_or(u32::MAX, |v| v.0);
                    corners.apply_blended(mesh, f, &|v| {
                        v.checked_sub(first)
                            .and_then(|k| inner_src.get(k as usize).cloned())
                    });
                    res.faces.push(f);
                }
                Err(_) => {
                    // Not expected after the check above; undo what was added
                    // (their slots stay as tombstones).
                    for &f in &res.faces {
                        let _ = mesh.delete_face(f, false);
                    }
                    for &v in &res.new_vertices {
                        let _ = mesh.delete_isolated_vertex(v);
                    }
                    return Err(FillError::Topology);
                }
            }
        }
    }
    Ok(res)
}

#[cfg(test)]
mod tests;
