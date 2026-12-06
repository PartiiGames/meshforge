//! A 4-wide BVH for bake rays ("QBVH": Dammertz, Hanika and Keller,
//! "Shallow bounding volume hierarchies for fast SIMD ray tracing of
//! incoherent rays", EGSR 2008; Wald et al., "Getting rid of packets",
//! 2008).
//!
//! Built by collapsing the crate's binary SAH BVH ([`Bvh`]): every
//! interior node takes up to four descendants, repeatedly opening the
//! child with the largest surface area. Nodes store their four child boxes
//! as structure-of-arrays (`[[f32; 4]; 3]`), so one ray is tested against
//! four boxes in lane-wise loops the compiler turns into 4-wide SIMD; leaves
//! (at most four triangles, the binary tree's leaf size) are stored the same
//! way and tested four at a time (Möller–Trumbore, the binary BVH's exact
//! formula and edge tolerance, so any-hit answers match it). Single rays,
//! no packets: bake rays from one texel go in every direction.

use crate::math::{Point3, Vec3};
use crate::weights::bvh::{Bvh, RayHit, MAX_LEAF};

const LEAF: u32 = 1 << 31;
const NONE: u32 = u32::MAX;
/// Edge tolerance of the triangle test (as `weights::bvh`).
const TOL: f32 = 1e-6;

#[derive(Clone, Copy, Debug)]
struct Node4 {
    bmin: [[f32; 4]; 3],
    bmax: [[f32; 4]; 3],
    /// Interior child: node index; leaf: `LEAF | packet`; empty: `NONE`.
    child: [u32; 4],
}

#[derive(Clone, Copy, Debug)]
struct Packet {
    v0: [[f32; 4]; 3],
    e1: [[f32; 4]; 3],
    e2: [[f32; 4]; 3],
    /// Input triangle index per lane (`NONE` for padding).
    id: [u32; 4],
}

/// A 4-wide BVH over a triangle list.
#[derive(Clone, Debug, Default)]
pub struct Bvh4 {
    nodes: Vec<Node4>,
    packets: Vec<Packet>,
}

#[inline]
fn half_area(min: [f32; 3], max: [f32; 3]) -> f32 {
    let d = [max[0] - min[0], max[1] - min[1], max[2] - min[2]];
    d[0] * d[1] + d[1] * d[2] + d[2] * d[0]
}

/// `1 / x`, kept finite (sign of `x`, ±1e30 for zero or subnormal) so slab
/// products never make NaN.
#[inline]
fn safe_inv(x: f32) -> f32 {
    let r = 1.0 / x;
    if r.is_finite() {
        r
    } else {
        1e30f32.copysign(x)
    }
}

/// Sorts up to four `(distance, child)` far to near (insertion sort).
#[inline]
fn sort_far_first(v: &mut [(f32, u32)]) {
    for i in 1..v.len() {
        let mut j = i;
        while j > 0 && v[j - 1].0 < v[j].0 {
            v.swap(j - 1, j);
            j -= 1;
        }
    }
}

impl Bvh4 {
    /// Builds over the triangles `tris` of `positions` (out-of-range
    /// triangles are skipped, as in [`Bvh::new`]).
    pub fn new(positions: &[Point3], tris: &[[u32; 3]]) -> Bvh4 {
        Self::from_binary(&Bvh::new(positions, tris))
    }

    /// Collapses a binary BVH.
    pub fn from_binary(b: &Bvh) -> Bvh4 {
        let mut out = Bvh4::default();
        if b.num_nodes() == 0 {
            return out;
        }
        let (verts, ids) = b.leaf_triangles();
        let (_, _, _, root_count) = b.node(0);
        if root_count > 0 {
            // A single leaf: one node with one slot.
            let mut n = Node4 { bmin: [[0.0; 4]; 3], bmax: [[0.0; 4]; 3], child: [NONE; 4] };
            let (mn, mx, first, count) = b.node(0);
            for a in 0..3 {
                n.bmin[a][0] = mn[a];
                n.bmax[a][0] = mx[a];
            }
            n.child[0] = LEAF | out.leaf(verts, ids, first, count);
            out.nodes.push(n);
            return out;
        }
        out.collapse(b, 0, verts, ids);
        out
    }

    fn leaf(&mut self, verts: &[[Point3; 3]], ids: &[u32], first: u32, count: u32) -> u32 {
        debug_assert!(count as usize <= MAX_LEAF && MAX_LEAF <= 4);
        let mut p = Packet { v0: [[0.0; 4]; 3], e1: [[0.0; 4]; 3], e2: [[0.0; 4]; 3], id: [NONE; 4] };
        for k in 0..count as usize {
            let v = verts[first as usize + k];
            for a in 0..3 {
                p.v0[a][k] = v[0][a];
                p.e1[a][k] = v[1][a] - v[0][a];
                p.e2[a][k] = v[2][a] - v[0][a];
            }
            p.id[k] = ids[first as usize + k];
        }
        self.packets.push(p);
        (self.packets.len() - 1) as u32
    }

    /// Makes a 4-wide node for interior binary node `bi`; returns its index.
    fn collapse(&mut self, b: &Bvh, bi: u32, verts: &[[Point3; 3]], ids: &[u32]) -> u32 {
        let (_, _, first, _) = b.node(bi as usize);
        let mut kids: Vec<u32> = vec![first, first + 1];
        while kids.len() < 4 {
            // Open the interior child with the largest surface area.
            let best = kids
                .iter()
                .enumerate()
                .filter(|(_, &c)| b.node(c as usize).3 == 0)
                .max_by(|(_, &x), (_, &y)| {
                    let (ax, bx, _, _) = b.node(x as usize);
                    let (ay, by, _, _) = b.node(y as usize);
                    half_area(ax, bx).total_cmp(&half_area(ay, by))
                })
                .map(|(i, _)| i);
            let Some(i) = best else { break };
            let c = kids.remove(i);
            let (_, _, f, _) = b.node(c as usize);
            kids.insert(i, f + 1);
            kids.insert(i, f);
        }
        let at = self.nodes.len();
        self.nodes.push(Node4 { bmin: [[0.0; 4]; 3], bmax: [[0.0; 4]; 3], child: [NONE; 4] });
        let mut node = self.nodes[at];
        for (k, &c) in kids.iter().enumerate() {
            let (mn, mx, f, count) = b.node(c as usize);
            for a in 0..3 {
                node.bmin[a][k] = mn[a];
                node.bmax[a][k] = mx[a];
            }
            node.child[k] = if count > 0 { LEAF | self.leaf(verts, ids, f, count) } else { self.collapse(b, c, verts, ids) };
        }
        self.nodes[at] = node;
        at as u32
    }

    /// Entry distances of the ray into the node's four boxes (`f32::INFINITY`
    /// where it misses or the slot is empty).
    #[inline]
    fn boxes(n: &Node4, o: Point3, inv: Vec3, t_min: f32, t_max: f32) -> [f32; 4] {
        let mut tn = [t_min; 4];
        let mut tf = [t_max; 4];
        // Plain compares (not f32::min/max, whose NaN rules block SIMD);
        // inv is finite, so no NaN arises from finite boxes.
        for a in 0..3 {
            for k in 0..4 {
                let t1 = (n.bmin[a][k] - o[a]) * inv[a];
                let t2 = (n.bmax[a][k] - o[a]) * inv[a];
                let (lo, hi) = if t1 < t2 { (t1, t2) } else { (t2, t1) };
                tn[k] = if lo > tn[k] { lo } else { tn[k] };
                tf[k] = if hi < tf[k] { hi } else { tf[k] };
            }
        }
        let mut out = [f32::INFINITY; 4];
        for k in 0..4 {
            out[k] = if (tn[k] <= tf[k]) & (n.child[k] != NONE) { tn[k] } else { f32::INFINITY };
        }
        out
    }

    /// Möller–Trumbore against a packet's four triangles: `(t, u, v)` per
    /// lane, `t = INFINITY` for a miss.
    #[inline]
    fn tris(p: &Packet, o: Point3, d: Vec3, t_min: f32, t_max: f32) -> ([f32; 4], [f32; 4], [f32; 4]) {
        let mut tt = [f32::INFINITY; 4];
        let mut uu = [0.0f32; 4];
        let mut ww = [0.0f32; 4];
        for k in 0..4 {
            let e1 = [p.e1[0][k], p.e1[1][k], p.e1[2][k]];
            let e2 = [p.e2[0][k], p.e2[1][k], p.e2[2][k]];
            let pv = [d[1] * e2[2] - d[2] * e2[1], d[2] * e2[0] - d[0] * e2[2], d[0] * e2[1] - d[1] * e2[0]];
            let det = e1[0] * pv[0] + e1[1] * pv[1] + e1[2] * pv[2];
            let inv = 1.0 / det;
            let tv = [o[0] - p.v0[0][k], o[1] - p.v0[1][k], o[2] - p.v0[2][k]];
            let u = (tv[0] * pv[0] + tv[1] * pv[1] + tv[2] * pv[2]) * inv;
            let qv = [tv[1] * e1[2] - tv[2] * e1[1], tv[2] * e1[0] - tv[0] * e1[2], tv[0] * e1[1] - tv[1] * e1[0]];
            let w = (d[0] * qv[0] + d[1] * qv[1] + d[2] * qv[2]) * inv;
            let t = (e2[0] * qv[0] + e2[1] * qv[1] + e2[2] * qv[2]) * inv;
            // Non-short-circuit `&` so the lanes stay branch-free.
            let ok = (det != 0.0)
                & det.is_finite()
                & (u >= -TOL)
                & (u <= 1.0 + TOL)
                & (w >= -TOL)
                & (u + w <= 1.0 + TOL)
                & (t > t_min)
                & (t < t_max);
            tt[k] = if ok { t } else { f32::INFINITY };
            uu[k] = u;
            ww[k] = w;
        }
        (tt, uu, ww)
    }

    /// True if the ray `origin + t·dir` hits a triangle for some `t` in `(t_min, t_max)`.
    pub fn intersect_any(&self, o: Point3, d: Vec3, t_min: f32, t_max: f32) -> bool {
        if self.nodes.is_empty() {
            return false;
        }
        let inv = d.map(safe_inv);
        let mut stack = [0u32; 128];
        let mut sp = 1usize;
        while sp > 0 {
            sp -= 1;
            let n = &self.nodes[stack[sp] as usize];
            let hit = Self::boxes(n, o, inv, t_min, t_max);
            // Leaves first; interior children pushed far to near, so the
            // nearest (where occluders are likeliest) is visited next.
            let mut order = [(f32::INFINITY, NONE); 4];
            let mut m = 0;
            for k in 0..4 {
                if hit[k] == f32::INFINITY {
                    continue;
                }
                let c = n.child[k];
                if c & LEAF != 0 {
                    let (t, _, _) = Self::tris(&self.packets[(c & !LEAF) as usize], o, d, t_min, t_max);
                    if (t[0] < f32::INFINITY) | (t[1] < f32::INFINITY) | (t[2] < f32::INFINITY) | (t[3] < f32::INFINITY) {
                        return true;
                    }
                } else {
                    order[m] = (hit[k], c);
                    m += 1;
                }
            }
            sort_far_first(&mut order[..m]);
            for &(_, c) in &order[..m] {
                if sp < stack.len() {
                    stack[sp] = c;
                    sp += 1;
                }
            }
        }
        false
    }

    /// The nearest hit with `t` in `(t_min, t_max)` (barycentrics as [`Bvh::intersect_closest`]).
    pub fn intersect_closest(&self, o: Point3, d: Vec3, t_min: f32, t_max: f32) -> Option<RayHit> {
        if self.nodes.is_empty() {
            return None;
        }
        let inv = d.map(safe_inv);
        let mut best: Option<RayHit> = None;
        let mut t_far = t_max;
        let mut stack = [(0u32, 0.0f32); 128];
        let mut sp = 1usize;
        stack[0] = (0, t_min);
        while sp > 0 {
            sp -= 1;
            let (ni, tn) = stack[sp];
            if tn >= t_far {
                continue;
            }
            let n = &self.nodes[ni as usize];
            let hit = Self::boxes(n, o, inv, t_min, t_far);
            // Leaves now; interior children pushed far to near.
            let mut order = [(f32::INFINITY, NONE); 4];
            let mut m = 0;
            for k in 0..4 {
                if hit[k] == f32::INFINITY {
                    continue;
                }
                let c = n.child[k];
                if c & LEAF != 0 {
                    let p = &self.packets[(c & !LEAF) as usize];
                    let (t, u, w) = Self::tris(p, o, d, t_min, t_far);
                    for j in 0..4 {
                        if t[j] < t_far {
                            t_far = t[j];
                            best = Some(RayHit { t: t[j], tri: p.id[j], bary: [1.0 - u[j] - w[j], u[j], w[j]] });
                        }
                    }
                } else {
                    order[m] = (hit[k], c);
                    m += 1;
                }
            }
            sort_far_first(&mut order[..m]);
            for &(t, c) in &order[..m] {
                if t < t_far && sp < stack.len() {
                    stack[sp] = (c, t);
                    sp += 1;
                }
            }
        }
        best
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Deterministic pseudo-random values in [-1, 1).
    /// Build time of a 2M-triangle heightfield (the normal bake's source).
    #[test]
    #[ignore]
    fn build_2m() {
        let n = 1024u32;
        let w = n + 1;
        let mut pos = Vec::new();
        for j in 0..=n {
            for i in 0..=n {
                let (x, y) = (i as f32 / n as f32 * 2.0 - 1.0, j as f32 / n as f32 * 2.0 - 1.0);
                pos.push([x, y, 0.3 * (3.0 * x).sin() * (2.5 * y).cos() + 0.02 * (40.0 * x).sin() * (37.0 * y).sin()]);
            }
        }
        let mut tris = Vec::new();
        for j in 0..n {
            for i in 0..n {
                let v = j * w + i;
                tris.push([v, v + 1, v + 1 + w]);
                tris.push([v, v + 1 + w, v + w]);
            }
        }
        let build = || {
            for _ in 0..2 {
                let t0 = std::time::Instant::now();
                let b = Bvh::new(&pos, &tris);
                let tb = t0.elapsed();
                let t0 = std::time::Instant::now();
                let b4 = Bvh4::from_binary(&b);
                let tc = t0.elapsed();
                // Normal-bake-like rays: straight down from 0.05 above, 1M of them.
                let t0 = std::time::Instant::now();
                let mut h = 0usize;
                for i in 0..1_000_000u32 {
                    let (x, y) = ((i % 1000) as f32 / 500.0 - 1.0, (i / 1000) as f32 / 500.0 - 1.0);
                    h += b4.intersect_closest([x, y, 0.5], [0.0, 0.0, -1.0], 0.0, 1.0).is_some() as usize;
                }
                eprintln!("2M build {:?} collapse {:?} ({} nodes); 1M down rays {:?} ({h} hits)", tb, tc, b4.nodes.len(), t0.elapsed());
            }
        };
        #[cfg(feature = "rayon")]
        rayon::ThreadPoolBuilder::new().num_threads(4).build().unwrap().install(build);
        #[cfg(not(feature = "rayon"))]
        build();
        // AO-like rays over the field.
        let b4 = Bvh4::new(&pos, &tris);
        let b = Bvh::new(&pos, &tris);
        let mut s = 3u64;
        let rays: Vec<(Point3, Vec3)> = (0..400_000)
            .map(|i| {
                let p = pos[(i * 7919) % pos.len()];
                let d = [rng(&mut s) * 0.7, rng(&mut s) * 0.7, rng(&mut s).abs() + 0.1];
                ([p[0], p[1], p[2] + 1e-4], d)
            })
            .collect();
        for (name, any) in [("bin", false), ("b4", true)] {
            let t0 = std::time::Instant::now();
            let h: usize = rays.iter().map(|&(o, d)| if any { b4.intersect_any(o, d, 0.0, 0.5) } else { b.intersect_any(o, d, 0.0, 0.5) } as usize).sum();
            eprintln!("terrain AO {name}: {:.2} Mrays/s, hits {h}", rays.len() as f64 / t0.elapsed().as_secs_f64() / 1e6);
        }
    }

    fn rng(seed: &mut u64) -> f32 {
        *seed = seed.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
        ((*seed >> 40) as f32 / (1u64 << 24) as f32) * 2.0 - 1.0
    }

    #[test]
    fn matches_the_binary_bvh() {
        let mut s = 7u64;
        let mut pos = Vec::new();
        let mut tris = Vec::new();
        for i in 0..2000u32 {
            let c = [rng(&mut s) * 5.0, rng(&mut s) * 5.0, rng(&mut s) * 5.0];
            for _ in 0..3 {
                pos.push([c[0] + rng(&mut s) * 0.4, c[1] + rng(&mut s) * 0.4, c[2] + rng(&mut s) * 0.4]);
            }
            tris.push([3 * i, 3 * i + 1, 3 * i + 2]);
        }
        let b = Bvh::new(&pos, &tris);
        let b4 = Bvh4::from_binary(&b);
        let mut hits = 0;
        for _ in 0..5000 {
            let o = [rng(&mut s) * 6.0, rng(&mut s) * 6.0, rng(&mut s) * 6.0];
            let mut d = [rng(&mut s), rng(&mut s), rng(&mut s)];
            if hits % 7 == 0 {
                d[1] = 0.0; // axis-parallel components
            }
            let tm = if hits % 3 == 0 { 2.0 } else { f32::INFINITY };
            assert_eq!(b.intersect_any(o, d, 0.0, tm), b4.intersect_any(o, d, 0.0, tm));
            let (x, y) = (b.intersect_closest(o, d, 0.0, tm), b4.intersect_closest(o, d, 0.0, tm));
            assert_eq!(x.map(|h| h.t), y.map(|h| h.t));
            hits += x.is_some() as usize;
        }
        assert!(hits > 500, "{hits}");
    }

    #[test]
    fn small_and_empty() {
        let b4 = Bvh4::new(&[], &[]);
        assert!(!b4.intersect_any([0.0; 3], [0.0, 0.0, 1.0], 0.0, 1.0));
        let pos = [[-1.0, -1.0, 1.0], [1.0, -1.0, 1.0], [0.0, 1.0, 1.0]];
        let b4 = Bvh4::new(&pos, &[[0, 1, 2]]);
        assert!(b4.intersect_any([0.0; 3], [0.0, 0.0, 1.0], 0.0, 2.0));
        let h = b4.intersect_closest([0.0; 3], [0.0, 0.0, 1.0], 0.0, 2.0).unwrap();
        assert!((h.t - 1.0).abs() < 1e-6 && h.tri == 0);
        assert!(!b4.intersect_any([0.0; 3], [0.0, 0.0, -1.0], 0.0, 2.0));
    }
}

#[cfg(test)]
mod perf {
    use super::*;

    /// `cargo test --profile loop -p meshforge --lib bvh4::perf -- --ignored --nocapture`
    #[test]
    #[ignore]
    fn rays_per_second() {
        let m = crate::Mesh::torus(1.0, 0.3, 512, 128);
        let t = m.to_tri_mesh();
        let tris: Vec<[u32; 3]> = t.indices.chunks_exact(3).map(|c| [c[0], c[1], c[2]]).collect();
        let t0 = std::time::Instant::now();
        let b = Bvh::new(&t.positions, &tris);
        let tb = t0.elapsed();
        let t0 = std::time::Instant::now();
        let b4 = Bvh4::from_binary(&b);
        let tc = t0.elapsed();
        eprintln!("tris {} build {:?} collapse {:?} nodes {} packets {}", tris.len(), tb, tc, b4.nodes.len(), b4.packets.len());
        let mut s = 1u64;
        let mut rays = Vec::new();
        for i in 0..400_000 {
            let v = t.positions[(i * 7919) % t.positions.len()];
            let n = t.normals.as_ref().unwrap()[(i * 7919) % t.positions.len()];
            let mut d = [rng(&mut s), rng(&mut s), rng(&mut s)];
            if d[0] * n[0] + d[1] * n[1] + d[2] * n[2] > 0.0 {
                d = d.map(|x| -x);
            }
            rays.push(([v[0] - n[0] * 1e-4, v[1] - n[1] * 1e-4, v[2] - n[2] * 1e-4], d));
        }
        for (name, f) in [
            ("bin any", &(|o, d| b.intersect_any(o, d, 0.0, 0.6)) as &dyn Fn(Point3, Vec3) -> bool),
            ("b4 any", &|o, d| b4.intersect_any(o, d, 0.0, 0.6)),
            ("bin closest", &|o, d| b.intersect_closest(o, d, 0.0, 0.6).is_some()),
            ("b4 closest", &|o, d| b4.intersect_closest(o, d, 0.0, 0.6).is_some()),
        ] {
            let t0 = std::time::Instant::now();
            let mut h = 0;
            for &(o, d) in &rays {
                h += f(o, d) as usize;
            }
            let dt = t0.elapsed().as_secs_f64();
            eprintln!("{name}: {:.2} Mrays/s, hits {h}", rays.len() as f64 / dt / 1e6);
        }
    }

    /// Build time of a 2M-triangle heightfield (the normal bake's source).
    #[test]
    #[ignore]
    fn build_2m() {
        let n = 1024u32;
        let w = n + 1;
        let mut pos = Vec::new();
        for j in 0..=n {
            for i in 0..=n {
                let (x, y) = (i as f32 / n as f32 * 2.0 - 1.0, j as f32 / n as f32 * 2.0 - 1.0);
                pos.push([x, y, 0.3 * (3.0 * x).sin() * (2.5 * y).cos() + 0.02 * (40.0 * x).sin() * (37.0 * y).sin()]);
            }
        }
        let mut tris = Vec::new();
        for j in 0..n {
            for i in 0..n {
                let v = j * w + i;
                tris.push([v, v + 1, v + 1 + w]);
                tris.push([v, v + 1 + w, v + w]);
            }
        }
        let build = || {
            for _ in 0..2 {
                let t0 = std::time::Instant::now();
                let b = Bvh::new(&pos, &tris);
                let tb = t0.elapsed();
                let t0 = std::time::Instant::now();
                let b4 = Bvh4::from_binary(&b);
                let tc = t0.elapsed();
                // Normal-bake-like rays: straight down from 0.05 above, 1M of them.
                let t0 = std::time::Instant::now();
                let mut h = 0usize;
                for i in 0..1_000_000u32 {
                    let (x, y) = ((i % 1000) as f32 / 500.0 - 1.0, (i / 1000) as f32 / 500.0 - 1.0);
                    h += b4.intersect_closest([x, y, 0.5], [0.0, 0.0, -1.0], 0.0, 1.0).is_some() as usize;
                }
                eprintln!("2M build {:?} collapse {:?} ({} nodes); 1M down rays {:?} ({h} hits)", tb, tc, b4.nodes.len(), t0.elapsed());
            }
        };
        #[cfg(feature = "rayon")]
        rayon::ThreadPoolBuilder::new().num_threads(4).build().unwrap().install(build);
        #[cfg(not(feature = "rayon"))]
        build();
        // AO-like rays over the field.
        let b4 = Bvh4::new(&pos, &tris);
        let b = Bvh::new(&pos, &tris);
        let mut s = 3u64;
        let rays: Vec<(Point3, Vec3)> = (0..400_000)
            .map(|i| {
                let p = pos[(i * 7919) % pos.len()];
                let d = [rng(&mut s) * 0.7, rng(&mut s) * 0.7, rng(&mut s).abs() + 0.1];
                ([p[0], p[1], p[2] + 1e-4], d)
            })
            .collect();
        for (name, any) in [("bin", false), ("b4", true)] {
            let t0 = std::time::Instant::now();
            let h: usize = rays.iter().map(|&(o, d)| if any { b4.intersect_any(o, d, 0.0, 0.5) } else { b.intersect_any(o, d, 0.0, 0.5) } as usize).sum();
            eprintln!("terrain AO {name}: {:.2} Mrays/s, hits {h}", rays.len() as f64 / t0.elapsed().as_secs_f64() / 1e6);
        }
    }

    fn rng(seed: &mut u64) -> f32 {
        *seed = seed.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
        ((*seed >> 40) as f32 / (1u64 << 24) as f32) * 2.0 - 1.0
    }
}
