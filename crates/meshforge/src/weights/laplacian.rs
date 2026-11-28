//! Robust intrinsic Laplacian for nonmanifold triangle meshes (design §3.2).
//!
//! Implements the construction of N. Sharp and K. Crane, *A Laplacian for
//! Nonmanifold Triangle Meshes*, Computer Graphics Forum 39(5), SGP 2020,
//! written from the paper (no code read). Steps:
//!
//! 1. **Tufted cover.** Every triangle gets two sides (front and back). Around
//!    each undirected edge the incident triangles are sorted by angle, and each
//!    side is glued to the facing side of its neighbour in that radial order.
//!    The result is a closed, edge-manifold, orientable cover with the same
//!    vertices, whatever the input: boundary edges glue a triangle's two sides
//!    together, a 3-face hem edge becomes three manifold wedges, and flipped
//!    windings need no special case.
//! 2. **Intrinsic mollification.** All edge lengths grow by the smallest
//!    constant that makes every triangle satisfy the triangle inequality with
//!    margin `δ = mollify_factor × mean edge length`. Slivers and zero-area
//!    triangles get a small positive area instead of NaN cotangents.
//! 3. **Intrinsic Delaunay flips** (Bobenko and Springborn 2007): edges whose
//!    opposite angles sum to more than π are flipped, using edge lengths only.
//!    The embedding never changes; the cover's connectivity does.
//! 4. **Cotan stiffness and lumped mass** on the flipped cover, then halved
//!    (the cover has every triangle twice).
//!
//! The stiffness `K` is symmetric, positive semi-definite, has `K·1 = 0` and
//! non-positive off-diagonal entries (it is an M-matrix up to its null space).
//! With the lumped mass `M`, heat-type systems `K + M·H` with `H ≥ 0`, `H ≠ 0`
//! on every component are SPD and obey a discrete maximum principle.

use super::sparse::SymCsc;
use crate::math::Point3;

/// Options for [`robust_laplacian`].
#[derive(Clone, Copy, Debug)]
pub struct LaplacianOptions {
    /// Mollification margin as a fraction of the mean edge length (the paper's
    /// default is `1e-5`).
    pub mollify_factor: f64,
    /// Stop flipping after `max_flips_per_edge × edges` flips (a guard against
    /// float cycling; never reached in practice).
    pub max_flips_per_edge: usize,
}

impl Default for LaplacianOptions {
    fn default() -> Self {
        LaplacianOptions {
            mollify_factor: 1e-5,
            max_flips_per_edge: 20,
        }
    }
}

/// Counters describing a [`robust_laplacian`] run.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct LaplacianStats {
    /// Undirected input edges.
    pub edges: usize,
    /// Input edges with exactly one incident triangle.
    pub boundary_edges: usize,
    /// Input edges with three or more incident triangles.
    pub nonmanifold_edges: usize,
    /// Amount added to every edge length by mollification (0 if none was needed).
    pub mollify_shift: f64,
    /// Intrinsic edge flips performed on the cover.
    pub flips: usize,
    /// True if the flip guard stopped the flipping early.
    pub flip_limit_hit: bool,
    /// Off-diagonal entries that came out negative (float noise around zero)
    /// and were clamped. Their largest magnitude is `clamped_max`.
    pub clamped: usize,
    /// Largest clamped magnitude.
    pub clamped_max: f64,
}

/// A robust Laplacian: stiffness, lumped mass and run statistics.
#[derive(Clone, Debug)]
pub struct Laplacian {
    /// Cotan stiffness `K`: symmetric PSD, `K·1 = 0`, off-diagonals `≤ 0`.
    pub stiffness: SymCsc,
    /// Lumped (diagonal) mass, one entry per vertex: a third of the area of
    /// the incident intrinsic triangles. Vertices no triangle uses get 0.
    pub mass: Vec<f64>,
    /// Statistics.
    pub stats: LaplacianStats,
}

const NONE: u32 = u32::MAX;

/// The tufted cover as an intrinsic triangulation (a Δ-complex: a face may
/// use a vertex twice after flips, and an edge may join a vertex to itself).
struct Cover {
    /// Corner vertices of each face.
    fv: Vec<[u32; 3]>,
    /// Glued half-edge of half-edge `3f + k` (edge from corner k to k+1).
    twin: Vec<u32>,
    /// Edge id of each half-edge.
    he_edge: Vec<u32>,
    /// One half-edge of each edge.
    edge_he: Vec<u32>,
    /// Intrinsic length of each edge.
    len: Vec<f64>,
}

#[inline]
fn next(h: u32) -> u32 {
    if h % 3 == 2 {
        h - 2
    } else {
        h + 1
    }
}

/// The area of a triangle with side lengths a, b, c, by Kahan's
/// stable form of Heron's formula. Returns 0 for invalid triples.
#[inline]
fn tri_area(a: f64, b: f64, c: f64) -> f64 {
    // Sort descending: a >= b >= c.
    let (mut a, mut b, mut c) = (a, b, c);
    if a < b {
        std::mem::swap(&mut a, &mut b);
    }
    if b < c {
        std::mem::swap(&mut b, &mut c);
    }
    if a < b {
        std::mem::swap(&mut a, &mut b);
    }
    let p = (a + (b + c)) * (c - (a - b)) * (c + (a - b)) * (a + (b - c));
    if p > 0.0 {
        0.25 * p.sqrt()
    } else {
        0.0
    }
}

impl Cover {
    #[inline]
    fn length(&self, h: u32) -> f64 {
        self.len[self.he_edge[h as usize] as usize]
    }

    /// Cotangent of the angle opposite half-edge `h` in its face.
    #[inline]
    fn cot_opposite(&self, h: u32) -> f64 {
        let a = self.length(h);
        let b = self.length(next(h));
        let c = self.length(next(next(h)));
        let area = tri_area(a, b, c);
        if area <= 0.0 {
            // Cannot happen after mollification; treat as a flat, flippable angle.
            return if b * b + c * c - a * a >= 0.0 {
                f64::MAX
            } else {
                f64::MIN
            };
        }
        (b * b + c * c - a * a) / (4.0 * area)
    }

    fn is_delaunay(&self, e: u32) -> bool {
        let h = self.edge_he[e as usize];
        let t = self.twin[h as usize];
        if h / 3 == t / 3 {
            return true; // both sides in one face: not flippable
        }
        // Small tolerance so float noise cannot make two edges flip forever.
        self.cot_opposite(h) + self.cot_opposite(t) >= -1e-12
    }

    /// Flips edge `e`. Returns false (and changes nothing) if the flip is
    /// impossible (degenerate diamond).
    fn flip(&mut self, e: u32) -> bool {
        let h = self.edge_he[e as usize];
        let t = self.twin[h as usize];
        let (f, g) = (h / 3, t / 3);
        if f == g {
            return false;
        }
        // Face f: a -> b (h), b -> c, c -> a. Face g: b -> a (t), a -> d, d -> b.
        let h_bc = next(h);
        let h_ca = next(h_bc);
        let t_ad = next(t);
        let t_db = next(t_ad);
        let a = self.fv[f as usize][(h % 3) as usize];
        let b = self.fv[f as usize][(h_bc % 3) as usize];
        let c = self.fv[f as usize][(h_ca % 3) as usize];
        let d = self.fv[g as usize][(t_db % 3) as usize];
        let (lab, lbc, lca, lad, ldb) = (
            self.len[e as usize],
            self.length(h_bc),
            self.length(h_ca),
            self.length(t_ad),
            self.length(t_db),
        );
        // Lay the diamond out in the plane: a at the origin, b on +x, c above, d below.
        let cx = (lab * lab + lca * lca - lbc * lbc) / (2.0 * lab);
        let cy = (lca * lca - cx * cx).max(0.0).sqrt();
        let dx = (lab * lab + lad * lad - ldb * ldb) / (2.0 * lab);
        let dy = -(lad * lad - dx * dx).max(0.0).sqrt();
        let lcd = ((cx - dx) * (cx - dx) + (cy - dy) * (cy - dy)).sqrt();
        // The new triangles (c, a, d) and (d, b, c) must be valid.
        let ok = |x: f64, y: f64, z: f64| x < y + z && y < x + z && z < x + y;
        if !(lcd > 0.0 && lcd.is_finite() && ok(lca, lad, lcd) && ok(ldb, lbc, lcd)) {
            return false;
        }
        // Rewire. New face f = [c, a, d]: slots c->a, a->d, d->c (new).
        // New face g = [d, b, c]: slots d->b, b->c, c->d (new).
        let old = [h_ca, t_ad, t_db, h_bc];
        let new = [3 * f, 3 * f + 1, 3 * g, 3 * g + 1];
        let tw = old.map(|o| self.twin[o as usize]);
        let ed = old.map(|o| self.he_edge[o as usize]);
        let remap = |x: u32| -> u32 {
            for k in 0..4 {
                if x == old[k] {
                    return new[k];
                }
            }
            x
        };
        self.fv[f as usize] = [c, a, d];
        self.fv[g as usize] = [d, b, c];
        for k in 0..4 {
            let tk = remap(tw[k]);
            self.twin[new[k] as usize] = tk;
            self.twin[tk as usize] = new[k];
            self.he_edge[new[k] as usize] = ed[k];
            self.edge_he[ed[k] as usize] = new[k];
        }
        let (nf, ng) = (3 * f + 2, 3 * g + 2);
        self.twin[nf as usize] = ng;
        self.twin[ng as usize] = nf;
        self.he_edge[nf as usize] = e;
        self.he_edge[ng as usize] = e;
        self.edge_he[e as usize] = nf;
        self.len[e as usize] = lcd;
        true
    }
}

/// Builds the tufted cover of `tris`. Triangles must not repeat a vertex
/// ([`super::weld::weld`] guarantees it). Returns the cover and stats.
fn tufted_cover(positions: &[Point3], tris: &[[u32; 3]]) -> (Cover, LaplacianStats) {
    let nv = positions.len();
    let nf = tris.len();
    let mut stats = LaplacianStats::default();

    // Bucket the 3·nf directed corners by their lower vertex (counting sort),
    // then sort each small bucket by the upper vertex.
    let mut start = vec![0u32; nv + 1];
    for t in tris {
        for k in 0..3 {
            let (a, b) = (t[k], t[(k + 1) % 3]);
            start[a.min(b) as usize + 1] += 1;
        }
    }
    for v in 0..nv {
        start[v + 1] += start[v];
    }
    // (upper vertex, input face, local k)
    let mut items = vec![(0u32, 0u32, 0u8); 3 * nf];
    let mut fill = start.clone();
    for (f, t) in tris.iter().enumerate() {
        for k in 0..3 {
            let (a, b) = (t[k], t[(k + 1) % 3]);
            let lo = a.min(b) as usize;
            items[fill[lo] as usize] = (a.max(b), f as u32, k as u8);
            fill[lo] += 1;
        }
    }

    // Cover face 2f is the front side (a, b, c); 2f + 1 is the back (a, c, b).
    // Front half-edge k (v_k -> v_{k+1}) is the reverse of back half-edge 2 - k.
    let mut fv = Vec::with_capacity(2 * nf);
    for t in tris {
        fv.push(*t);
        fv.push([t[0], t[2], t[1]]);
    }
    let mut twin = vec![NONE; 6 * nf];
    let mut he_edge = vec![NONE; 6 * nf];
    let mut edge_he = Vec::with_capacity(3 * nf);
    let mut len = Vec::with_capacity(3 * nf);

    let mut group: Vec<(f64, u32, u32, u32)> = Vec::new(); // (angle, face, up he, down he)
    for lo in 0..nv {
        let bucket = &mut items[start[lo] as usize..start[lo + 1] as usize];
        bucket.sort_unstable();
        let mut i = 0;
        while i < bucket.len() {
            let hi = bucket[i].0;
            let mut j = i;
            while j < bucket.len() && bucket[j].0 == hi {
                j += 1;
            }
            stats.edges += 1;
            let m = j - i;
            if m == 1 {
                stats.boundary_edges += 1;
            } else if m >= 3 {
                stats.nonmanifold_edges += 1;
            }
            // For each incident face, the side whose half-edge runs lo -> hi
            // ("up") faces the next face counter-clockwise about lo -> hi, and
            // the side running hi -> lo ("down") faces the previous one. So
            // gluing up(f_i) to down(f_{i+1}) in radial order always pairs
            // opposite directions, which keeps the cover orientable.
            group.clear();
            let pl = positions[lo];
            let ph = positions[hi as usize];
            let d = [0, 1, 2].map(|c| ph[c] as f64 - pl[c] as f64);
            let dl = (d[0] * d[0] + d[1] * d[1] + d[2] * d[2]).sqrt();
            let dn = if dl > 0.0 {
                d.map(|x| x / dl)
            } else {
                [1.0, 0.0, 0.0]
            };
            let mut e1 = [0.0f64; 3];
            let mut e2 = [0.0f64; 3];
            for (idx, &(_, f, k)) in bucket[i..j].iter().enumerate() {
                let t = tris[f as usize];
                let front = 6 * f + k as u32;
                let back = 6 * f + 3 + (2 - k as u32);
                let runs_up = t[k as usize] as usize == lo;
                let (up, down) = if runs_up {
                    (front, back)
                } else {
                    (back, front)
                };
                let mut ang = 0.0;
                if m >= 3 {
                    let o = positions[t[(k as usize + 2) % 3] as usize];
                    let w = [0, 1, 2].map(|c| o[c] as f64 - pl[c] as f64);
                    let s = w[0] * dn[0] + w[1] * dn[1] + w[2] * dn[2];
                    let u = [w[0] - s * dn[0], w[1] - s * dn[1], w[2] - s * dn[2]];
                    if idx == 0 {
                        let ul = (u[0] * u[0] + u[1] * u[1] + u[2] * u[2]).sqrt();
                        e1 = if ul > 0.0 {
                            u.map(|x| x / ul)
                        } else {
                            any_perp(dn)
                        };
                        e2 = [
                            dn[1] * e1[2] - dn[2] * e1[1],
                            dn[2] * e1[0] - dn[0] * e1[2],
                            dn[0] * e1[1] - dn[1] * e1[0],
                        ];
                    }
                    let x = u[0] * e1[0] + u[1] * e1[1] + u[2] * e1[2];
                    let y = u[0] * e2[0] + u[1] * e2[1] + u[2] * e2[2];
                    ang = libm::atan2(y, x);
                    if ang < 0.0 {
                        ang += 2.0 * std::f64::consts::PI;
                    }
                    if idx == 0 {
                        ang = 0.0;
                    }
                }
                group.push((ang, f, up, down));
            }
            if m >= 3 {
                group.sort_by(|a, b| a.0.total_cmp(&b.0).then(a.1.cmp(&b.1)));
            }
            for q in 0..m {
                let up = group[q].2;
                let down = group[(q + 1) % m].3;
                let e = len.len() as u32;
                twin[up as usize] = down;
                twin[down as usize] = up;
                he_edge[up as usize] = e;
                he_edge[down as usize] = e;
                edge_he.push(up);
                len.push(dl);
            }
            i = j;
        }
    }
    (
        Cover {
            fv,
            twin,
            he_edge,
            edge_he,
            len,
        },
        stats,
    )
}

fn any_perp(d: [f64; 3]) -> [f64; 3] {
    let a = if d[0].abs() < 0.9 {
        [1.0, 0.0, 0.0]
    } else {
        [0.0, 1.0, 0.0]
    };
    let c = [
        d[1] * a[2] - d[2] * a[1],
        d[2] * a[0] - d[0] * a[2],
        d[0] * a[1] - d[1] * a[0],
    ];
    let l = (c[0] * c[0] + c[1] * c[1] + c[2] * c[2]).sqrt();
    c.map(|x| x / l)
}

/// Builds the robust Laplacian of a triangle mesh.
///
/// `tris` must not repeat a vertex within a triangle (weld first with
/// [`super::weld::weld`], which drops such triangles). Anything else is
/// accepted: open boundaries, non-manifold edges and vertices, duplicate and
/// zero-area triangles, inconsistent winding, several components. Vertices
/// that no triangle uses get an empty row and zero mass.
pub fn robust_laplacian(
    positions: &[Point3],
    tris: &[[u32; 3]],
    opts: &LaplacianOptions,
) -> Laplacian {
    let nv = positions.len();
    let (mut cover, mut stats) = tufted_cover(positions, tris);
    let ne = cover.len.len();

    // Mollification (each cover face has the lengths of its input triangle).
    if ne > 0 {
        let mean = cover.len.iter().sum::<f64>() / ne as f64;
        let delta = opts.mollify_factor * mean;
        let mut shift = 0f64;
        for f in (0..cover.fv.len()).step_by(2) {
            let l = [0, 1, 2].map(|k| cover.length(3 * f as u32 + k));
            for k in 0..3 {
                let slack = l[(k + 1) % 3] + l[(k + 2) % 3] - l[k];
                shift = shift.max(delta - slack);
            }
        }
        if shift > 0.0 {
            for l in &mut cover.len {
                *l += shift;
            }
            stats.mollify_shift = shift;
        }
    }

    // Intrinsic Delaunay flips: a stack of suspect edges.
    let mut in_stack = vec![true; ne];
    let mut stack: Vec<u32> = (0..ne as u32).rev().collect();
    let limit = opts.max_flips_per_edge.saturating_mul(ne).max(1000);
    while let Some(e) = stack.pop() {
        in_stack[e as usize] = false;
        if cover.is_delaunay(e) {
            continue;
        }
        if stats.flips >= limit {
            stats.flip_limit_hit = true;
            break;
        }
        if cover.flip(e) {
            stats.flips += 1;
            let h = cover.edge_he[e as usize];
            let t = cover.twin[h as usize];
            for x in [next(h), next(next(h)), next(t), next(next(t))] {
                let ex = cover.he_edge[x as usize];
                if !in_stack[ex as usize] {
                    in_stack[ex as usize] = true;
                    stack.push(ex);
                }
            }
        }
    }

    drop(stack);
    drop(in_stack);

    // Cotan stiffness and lumped mass, halved for the double cover.
    let mut off = Vec::with_capacity(ne);
    let mut diag = vec![0f64; nv];
    for e in 0..ne {
        let h = cover.edge_he[e];
        let t = cover.twin[h as usize];
        let i = cover.fv[(h / 3) as usize][(h % 3) as usize];
        let j = cover.fv[(h / 3) as usize][(next(h) % 3) as usize];
        if i == j {
            continue; // a loop edge adds w to K_ii and subtracts it again
        }
        let mut w = 0.25 * (cover.cot_opposite(h) + cover.cot_opposite(t));
        if w < 0.0 {
            stats.clamped += 1;
            stats.clamped_max = stats.clamped_max.max(-w);
            w = 0.0;
        }
        if w != 0.0 {
            off.push((i, j, -w));
            diag[i as usize] += w;
            diag[j as usize] += w;
        }
    }
    let mut mass = vec![0f64; nv];
    for (f, c) in cover.fv.iter().enumerate() {
        let l = [0, 1, 2].map(|k| cover.length(3 * f as u32 + k));
        let a = tri_area(l[0], l[1], l[2]) / 6.0; // a third, halved
        for &v in c {
            mass[v as usize] += a;
        }
    }
    // Free the cover before assembling, to keep the peak down.
    drop(cover);
    Laplacian {
        stiffness: SymCsc::from_entries(nv, &diag, &off),
        mass,
        stats,
    }
}

/// The plain cotangent Laplacian of the input triangles (no cover, no flips,
/// no clamping). For tests and comparisons only: it has negative weights on
/// obtuse triangles and NaNs on degenerate ones.
pub fn cotan_laplacian(positions: &[Point3], tris: &[[u32; 3]]) -> Laplacian {
    let nv = positions.len();
    let mut off = Vec::new();
    let mut diag = vec![0f64; nv];
    let mut mass = vec![0f64; nv];
    for t in tris {
        let p = t.map(|v| positions[v as usize].map(|x| x as f64));
        let l = [0, 1, 2].map(|k| {
            let (a, b) = (p[k], p[(k + 1) % 3]);
            ((a[0] - b[0]).powi(2) + (a[1] - b[1]).powi(2) + (a[2] - b[2]).powi(2)).sqrt()
        });
        let area = tri_area(l[0], l[1], l[2]);
        for k in 0..3 {
            let (a, b, c) = (l[k], l[(k + 1) % 3], l[(k + 2) % 3]);
            let w = 0.5 * (b * b + c * c - a * a) / (4.0 * area);
            let (i, j) = (t[k], t[(k + 1) % 3]);
            off.push((i, j, -w));
            diag[i as usize] += w;
            diag[j as usize] += w;
            mass[t[k] as usize] += area / 3.0;
        }
    }
    Laplacian {
        stiffness: SymCsc::from_entries(nv, &diag, &off),
        mass,
        stats: LaplacianStats::default(),
    }
}

#[cfg(test)]
mod tests;
