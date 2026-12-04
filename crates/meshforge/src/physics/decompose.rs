//! Approximate convex decomposition: a few convex hulls whose union covers
//! a closed mesh, for dynamic bodies (which cannot use a triangle mesh).
//!
//! Written for meshforge from the published idea of hierarchical
//! decomposition by cutting planes (Mamou & Ghorbel, "A simple and
//! efficient approach for 3D mesh approximate convex decomposition", ICIP
//! 2009; Wei et al., "Approximate Convex Decomposition for 3D Meshes with
//! Collision-Aware Concavity and Tree Search", SIGGRAPH 2022). No code from
//! any implementation is used.
//!
//! 1. A voxel grid (`resolution` cells along the longest side) measures how
//!    much of each region is solid.
//! 2. Every part is the solid inside an axis-aligned box. Its hull is the
//!    convex hull of the mesh triangles clipped to the box plus the box
//!    corners inside the solid, which is exactly the hull of (solid ∩ box):
//!    the union of the parts' hulls always covers the mesh.
//! 3. While there are fewer than `max_hulls` parts, the part with the most
//!    concavity (hull volume minus solid volume, over the mesh volume) above
//!    `threshold` is cut in two by the axis plane (on voxel boundaries) that
//!    minimises the two hulls' total volume.
//! 4. Hulls with more than `max_vertices` vertices are reduced to their
//!    furthest points (they then cover slightly less; reported).
//!
//! Deterministic: fixed candidate order, ties to the lowest axis and
//! position, `f64` with `+ - * / sqrt` only.

use super::hull::{convex_hull, Hull};
use super::{bounds, Solid, V3};

/// Decomposition settings.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct DecomposeOptions {
    /// Most hulls (1..=64).
    pub max_hulls: usize,
    /// Most vertices per hull (4..=256).
    pub max_vertices: usize,
    /// Voxel cells along the longest side (8..=96).
    pub resolution: usize,
    /// Stop cutting a part once its concavity (hull volume over solid
    /// volume, as a fraction of the whole mesh volume) is at most this.
    pub threshold: f64,
}

impl Default for DecomposeOptions {
    fn default() -> Self {
        DecomposeOptions {
            max_hulls: 8,
            max_vertices: 32,
            resolution: 40,
            threshold: 0.01,
        }
    }
}

/// One part of a decomposition.
#[derive(Clone, Debug, PartialEq)]
pub struct Part {
    /// Its hull.
    pub hull: Hull,
    /// Concavity left: (hull volume - solid volume) / mesh volume.
    pub concavity: f64,
    /// True when the hull was reduced to `max_vertices`.
    pub capped: bool,
}

/// Why a decomposition failed.
#[derive(Clone, Debug, PartialEq)]
pub enum DecomposeError {
    /// The mesh encloses no volume.
    NoVolume,
    /// No hull could be built (flat input).
    Flat,
}

struct Grid {
    lo: V3,
    h: V3,
    n: [usize; 3],
    /// Solid cells (cell-centre winding non-zero), index (k*ny + j)*nx + i.
    cell: Vec<bool>,
    /// Lattice nodes inside the solid, ((k*(ny+1)) + j)*(nx+1) + i, per
    /// octant: the node moved a hair into octant `o` (bit k set = +k), so a
    /// region corner counts only when the solid fills the region there (a
    /// corner merely touching the surface does not).
    node: [Vec<bool>; 8],
}

impl Grid {
    fn coord(&self, axis: usize, i: usize) -> f64 {
        if i == self.n[axis] {
            // The far boundary exactly (no rounding past the mesh).
            self.lo[axis] + self.h[axis] * self.n[axis] as f64
        } else {
            self.lo[axis] + self.h[axis] * i as f64
        }
    }
    fn cells_in(&self, lo: [usize; 3], hi: [usize; 3]) -> usize {
        let (nx, ny) = (self.n[0], self.n[1]);
        let mut c = 0;
        for k in lo[2]..hi[2] {
            for j in lo[1]..hi[1] {
                for i in lo[0]..hi[0] {
                    c += self.cell[(k * ny + j) * nx + i] as usize;
                }
            }
        }
        c
    }
}

/// A box region in cell indices `[lo, hi)`.
#[derive(Clone, Copy, Debug)]
struct Region {
    lo: [usize; 3],
    hi: [usize; 3],
}

struct Eval {
    hull: Option<Hull>,
    hull_vol: f64,
    points: Vec<V3>,
}

/// Clips triangle `t` to the axis box `[blo, bhi]` (Sutherland–Hodgman)
/// and appends the polygon's vertices to `out`, unless the polygon has no
/// area (squared doubled area at most `min_area2`).
fn clip_tri(t: [V3; 3], blo: V3, bhi: V3, min_area2: f64, out: &mut Vec<V3>) {
    let mut poly: Vec<V3> = t.to_vec();
    let mut next: Vec<V3> = Vec::with_capacity(9);
    for axis in 0..3 {
        for (bound, keep_below) in [(bhi[axis], true), (blo[axis], false)] {
            if poly.is_empty() {
                return;
            }
            next.clear();
            let inside = |p: &V3| {
                if keep_below {
                    p[axis] <= bound
                } else {
                    p[axis] >= bound
                }
            };
            for i in 0..poly.len() {
                let a = poly[i];
                let b = poly[(i + 1) % poly.len()];
                let (ia, ib) = (inside(&a), inside(&b));
                if ia {
                    next.push(a);
                }
                if ia != ib {
                    let s = (bound - a[axis]) / (b[axis] - a[axis]);
                    let mut p = [
                        a[0] + (b[0] - a[0]) * s,
                        a[1] + (b[1] - a[1]) * s,
                        a[2] + (b[2] - a[2]) * s,
                    ];
                    p[axis] = bound;
                    next.push(p);
                }
            }
            std::mem::swap(&mut poly, &mut next);
        }
    }
    // A polygon of no area only touches the box (along its boundary): it
    // adds no solid inside the box, and its points would widen the hull.
    let mut n = [0.0; 3];
    for i in 0..poly.len() {
        n = super::add(n, super::cross(poly[i], poly[(i + 1) % poly.len()]));
    }
    if super::dot(n, n) <= min_area2 {
        return;
    }
    out.extend_from_slice(&poly);
}

/// Decomposes a closed solid into convex parts.
pub fn decompose(s: &Solid, opts: &DecomposeOptions) -> Result<Vec<Part>, DecomposeError> {
    let total = s.volume();
    if !(total > 0.0) || !total.is_finite() {
        return Err(DecomposeError::NoVolume);
    }
    let (lo, hi) = s.bounds().ok_or(DecomposeError::NoVolume)?;
    let ext: V3 = std::array::from_fn(|k| hi[k] - lo[k]);
    let maxe = ext[0].max(ext[1]).max(ext[2]);
    let res = opts.resolution.clamp(8, 96);
    let n: [usize; 3] =
        std::array::from_fn(|k| ((ext[k] / maxe * res as f64).ceil() as usize).max(1));
    let h: V3 = std::array::from_fn(|k| ext[k] / n[k] as f64);
    let cell_vol = h[0] * h[1] * h[2];
    let centres =
        |k: usize| -> Vec<f64> { (0..n[k]).map(|i| lo[k] + h[k] * (i as f64 + 0.5)).collect() };
    let nodes = |k: usize, nudge: f64| -> Vec<f64> {
        (0..=n[k])
            .map(|i| {
                let x = if i == n[k] {
                    hi[k]
                } else {
                    lo[k] + h[k] * i as f64
                };
                x + nudge * h[k]
            })
            .collect()
    };
    let cell: Vec<bool> = super::solid::grid_winding(s, &centres(0), &centres(1), &centres(2))
        .into_iter()
        .map(|w| w != 0)
        .collect();
    let node: [Vec<bool>; 8] = std::array::from_fn(|o| {
        let d = |k: usize| if o >> k & 1 == 1 { 1e-6 } else { -1e-6 };
        super::solid::grid_winding(s, &nodes(0, d(0)), &nodes(1, d(1)), &nodes(2, d(2)))
            .into_iter()
            .map(|w| w != 0)
            .collect()
    });
    let grid = Grid {
        lo,
        h,
        n,
        cell,
        node,
    };
    let tris: Vec<[V3; 3]> = s
        .tris
        .iter()
        .map(|t| t.map(|i| s.pos[i as usize]))
        .collect();
    let tri_box: Vec<(V3, V3)> = tris.iter().map(|t| bounds(t).expect("3 points")).collect();

    let plane_eps = maxe * 1e-9;
    let min_area2 = (maxe * maxe * 1e-12) * (maxe * maxe * 1e-12);
    let eval = |r: &Region, cand: &[usize]| -> (Eval, Vec<usize>) {
        let blo: V3 = std::array::from_fn(|k| grid.coord(k, r.lo[k]));
        let bhi: V3 = std::array::from_fn(|k| grid.coord(k, r.hi[k]));
        let mut pts = Vec::new();
        let mut kept = Vec::new();
        for &ti in cand {
            let (tl, th) = tri_box[ti];
            if (0..3).any(|k| th[k] < blo[k] || tl[k] > bhi[k]) {
                continue;
            }
            kept.push(ti);
            // A triangle lying in one of the box's faces bounds the solid
            // inside the box only when it faces out of the box; otherwise
            // the solid is on the far side and the triangle is no part of
            // (solid ∩ box).
            let t = tris[ti];
            let outside_facing = (0..3).all(|k| {
                let on_lo = t.iter().all(|p| (p[k] - blo[k]).abs() <= plane_eps);
                let on_hi = t.iter().all(|p| (p[k] - bhi[k]).abs() <= plane_eps);
                if !(on_lo || on_hi) {
                    return true;
                }
                let n = super::cross(super::sub(t[1], t[0]), super::sub(t[2], t[0]));
                (on_lo && n[k] < 0.0) || (on_hi && n[k] > 0.0)
            });
            if !outside_facing {
                continue;
            }
            clip_tri(t, blo, bhi, min_area2, &mut pts);
        }
        // Box corners inside the solid.
        let (nx1, ny1) = (grid.n[0] + 1, grid.n[1] + 1);
        for c in 0..8 {
            let idx: [usize; 3] =
                std::array::from_fn(|k| if c >> k & 1 == 1 { r.hi[k] } else { r.lo[k] });
            // Look into the region: + from a low corner, - from a high one.
            let oct = !c & 7;
            if grid.node[oct][(idx[2] * ny1 + idx[1]) * nx1 + idx[0]] {
                pts.push(std::array::from_fn(|k| grid.coord(k, idx[k])));
            }
        }
        let hull = convex_hull(&pts, None).ok();
        let hull_vol = hull.as_ref().map_or(0.0, Hull::volume);
        (
            Eval {
                hull,
                hull_vol,
                points: pts,
            },
            kept,
        )
    };

    struct Node {
        r: Region,
        tris: Vec<usize>,
        ev: Eval,
        solid: f64,
    }
    let concavity = |nd: &Node| -> f64 { ((nd.ev.hull_vol - nd.solid) / total).max(0.0) };
    let all: Vec<usize> = (0..tris.len()).collect();
    let root_r = Region { lo: [0; 3], hi: n };
    let (ev, kept) = eval(&root_r, &all);
    let mut parts = vec![Node {
        r: root_r,
        tris: kept,
        solid: grid.cells_in(root_r.lo, root_r.hi) as f64 * cell_vol,
        ev,
    }];
    let max_hulls = opts.max_hulls.clamp(1, 64);
    while parts.len() < max_hulls {
        // The most concave part that can still be cut.
        let mut pick: Option<(usize, f64)> = None;
        for (i, p) in parts.iter().enumerate() {
            let c = concavity(p);
            let splittable = (0..3).any(|k| p.r.hi[k] - p.r.lo[k] >= 2);
            if c > opts.threshold && splittable && pick.is_none_or(|(_, bc)| c > bc) {
                pick = Some((i, c));
            }
        }
        let Some((pi, _)) = pick else { break };
        let p = &parts[pi];
        let mut best: Option<(f64, Region, Region)> = None;
        for axis in 0..3 {
            let (a, b) = (p.r.lo[axis], p.r.hi[axis]);
            if b - a < 2 {
                continue;
            }
            let steps = (b - a - 1).min(15);
            for s in 1..=steps {
                let cut = a + (s * (b - a)) / (steps + 1);
                if cut <= a || cut >= b {
                    continue;
                }
                let mut r1 = p.r;
                let mut r2 = p.r;
                r1.hi[axis] = cut;
                r2.lo[axis] = cut;
                let (e1, _) = eval(&r1, &p.tris);
                let (e2, _) = eval(&r2, &p.tris);
                let cost = e1.hull_vol + e2.hull_vol;
                if best
                    .as_ref()
                    .is_none_or(|(c, _, _)| cost < c - 1e-12 * total)
                {
                    best = Some((cost, r1, r2));
                }
            }
        }
        let Some((cost, r1, r2)) = best else { break };
        // A cut that does not shrink the hulls gains nothing.
        if cost >= p.ev.hull_vol * (1.0 - 1e-9) {
            break;
        }
        let parent_tris = parts[pi].tris.clone();
        let mut children = Vec::new();
        for r in [r1, r2] {
            let (ev, kept) = eval(&r, &parent_tris);
            if ev.points.is_empty() {
                continue;
            }
            children.push(Node {
                solid: grid.cells_in(r.lo, r.hi) as f64 * cell_vol,
                r,
                tris: kept,
                ev,
            });
        }
        parts.remove(pi);
        // Keep region order stable: children go where the parent was.
        for (k, c) in children.into_iter().enumerate() {
            parts.insert(pi + k, c);
        }
    }

    let mut out = Vec::new();
    for p in &parts {
        if p.ev.points.is_empty() {
            continue;
        }
        let full = match &p.ev.hull {
            Some(h) => h.clone(),
            None => continue, // a flat sliver: covered by its neighbours' hulls
        };
        let capped = full.points.len() > opts.max_vertices.max(4);
        let hull = if capped {
            convex_hull(&full.points, Some(opts.max_vertices.max(4)))
                .map_err(|_| DecomposeError::Flat)?
        } else {
            full
        };
        let c = ((hull.volume() - p.solid) / total).max(0.0);
        out.push(Part {
            hull,
            concavity: (c * 1e6).round() / 1e6,
            capped,
        });
    }
    if out.is_empty() {
        return Err(DecomposeError::Flat);
    }
    Ok(out)
}

/// A content hash of a decomposition (hull vertex bits and triangles), for
/// determinism checks.
pub fn hash_parts(parts: &[Part]) -> u64 {
    use std::hash::Hasher;
    let mut h = crate::hash::FxHasher::default();
    for p in parts {
        h.write_usize(p.hull.points.len());
        for q in &p.hull.points {
            for c in q {
                h.write_u64(c.to_bits());
            }
        }
        for t in &p.hull.tris {
            for &i in t {
                h.write_u32(i);
            }
        }
    }
    h.finish()
}

/// The determinism fixture: a six-pointed star prism (outline radii 1 and
/// 0.45, height 0.5) with exact decimal coordinates (no trigonometry, so
/// every target builds the same input). `tests/determinism.rs` and
/// `bench-weights --det-hash` pin the hash of its decomposition, native and
/// wasm32.
#[doc(hidden)]
pub fn fixture_star_prism() -> Solid {
    const C: f64 = 0.866_025_403_784_438_6; // cos 30°
    let mut outline = Vec::new();
    for k in 0..12 {
        // Points at 30° steps: outer on even k, inner on odd k.
        let (c, s) = match k % 12 {
            0 => (1.0, 0.0),
            1 => (C, 0.5),
            2 => (0.5, C),
            3 => (0.0, 1.0),
            4 => (-0.5, C),
            5 => (-C, 0.5),
            6 => (-1.0, 0.0),
            7 => (-C, -0.5),
            8 => (-0.5, -C),
            9 => (0.0, -1.0),
            10 => (0.5, -C),
            _ => (C, -0.5),
        };
        let r = if k % 2 == 0 { 1.0 } else { 0.45 };
        outline.push([r * c, r * s]);
    }
    let mut pos: Vec<V3> = Vec::new();
    for z in [0.0, 0.5] {
        pos.push([0.0, 0.0, z]);
        for q in &outline {
            pos.push([q[0], q[1], z]);
        }
    }
    let n = 12u32;
    let (b0, t0) = (0u32, n + 1);
    let mut tris = Vec::new();
    for i in 0..n {
        let j = (i + 1) % n;
        tris.push([b0, b0 + 1 + j, b0 + 1 + i]); // bottom, facing -z
        tris.push([t0, t0 + 1 + i, t0 + 1 + j]); // top, facing +z
        tris.push([b0 + 1 + i, b0 + 1 + j, t0 + 1 + j]);
        tris.push([b0 + 1 + i, t0 + 1 + j, t0 + 1 + i]);
    }
    Solid { pos, tris }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Mesh;

    /// An L-shaped prism: a 2x1 bar plus a 1x1 block on top of one end,
    /// depth 1.
    pub(crate) fn l_shape() -> Mesh {
        let p2 = [
            [0.0, 0.0],
            [2.0, 0.0],
            [2.0, 1.0],
            [1.0, 1.0],
            [1.0, 2.0],
            [0.0, 2.0],
        ];
        let mut pos = Vec::new();
        for z in [0.0f32, 1.0] {
            for q in p2 {
                pos.push([q[0], q[1], z]);
            }
        }
        let n = 6u32;
        let mut faces: Vec<Vec<u32>> = vec![(0..n).rev().collect(), (n..2 * n).collect()];
        for i in 0..n {
            let j = (i + 1) % n;
            faces.push(vec![i, j, n + j, n + i]);
        }
        Mesh::from_polygons(&pos, &faces).unwrap()
    }

    #[test]
    fn l_shape_gives_two_covering_hulls() {
        let m = l_shape();
        let s = Solid::from_mesh(&m);
        assert!((s.volume() - 3.0).abs() < 1e-9);
        let parts = decompose(&s, &DecomposeOptions::default()).unwrap();
        assert!(parts.len() >= 2, "{}", parts.len());
        let vol: f64 = parts.iter().map(|p| p.hull.volume()).sum();
        assert!((vol - 3.0).abs() < 1e-9, "{vol}");
        for v in &s.pos {
            assert!(parts.iter().any(|p| p.hull.contains(*v, 1e-9)), "{v:?}");
        }
        // Same input, same bits.
        let again = decompose(&s, &DecomposeOptions::default()).unwrap();
        assert_eq!(hash_parts(&parts), hash_parts(&again));
    }

    #[test]
    fn star_fixture_is_closed_and_decomposes() {
        let s = fixture_star_prism();
        let v = s.volume();
        assert!(v > 0.0, "{v}");
        let parts = decompose(&s, &DecomposeOptions::default()).unwrap();
        assert!(parts.len() >= 3, "{}", parts.len());
        for p in &s.pos {
            assert!(parts.iter().any(|h| h.hull.contains(*p, 1e-9)), "{p:?}");
        }
    }

    #[test]
    fn convex_input_stays_one_hull() {
        let s = Solid::from_mesh(&Mesh::cube(1.0));
        let parts = decompose(&s, &DecomposeOptions::default()).unwrap();
        assert_eq!(parts.len(), 1);
        assert!((parts[0].hull.volume() - 1.0).abs() < 1e-12);
    }
}
