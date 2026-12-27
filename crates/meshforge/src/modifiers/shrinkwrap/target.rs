//! The shrinkwrap target: the target's triangles in the crate's BVH, plus
//! the normals the snap modes read (face normals, angle-weighted vertex
//! normals and, on demand, edge normals from a vertex-to-triangle table).
//! A lighter build than `ops::fit::FitTarget` (no crease corner normals, no
//! edge map) with the same pseudo-normals, so the side test is the same.

use crate::math::{add, cross, dot, normalize, scale, sub, Point3, Vec3};
use crate::mesh::Mesh;
use crate::weights::bvh::{Bvh, PairBoxes};

pub(super) struct WrapTarget {
    /// Ray hits this close to the origin count as on the surface.
    eps: f32,
    pos: Vec<Point3>,
    tris: Vec<[u32; 3]>,
    face_n: Vec<Vec3>,
    vert_pn: Vec<Vec3>,
    /// Triangles around each vertex (CSR: `ring[start[v]..start[v + 1]]`,
    /// in triangle order).
    start: Vec<u32>,
    ring: Vec<u32>,
    bvh: Bvh,
    /// The BVH's child boxes for its paired box test.
    pairs: PairBoxes,
}

/// Barycentrics at most this small put a point on an edge or a vertex.
const ZERO: f32 = 1e-5;

/// The triangles around each vertex (CSR `start`, `ring`, in triangle
/// order) and the angle-weighted vertex normals. Each vertex sums its
/// triangles' weighted normals in triangle order, the order of one pass
/// over the triangles, so the sums are the same bits; the vertices run in
/// parallel with rayon.
fn side_tables(pos: &[Point3], tris: &[[u32; 3]], face_n: &[Vec3]) -> (Vec<u32>, Vec<u32>, Vec<Vec3>) {
    let mut start = vec![0u32; pos.len() + 1];
    for t in tris {
        for &v in t {
            start[v as usize + 1] += 1;
        }
    }
    for i in 0..pos.len() {
        start[i + 1] += start[i];
    }
    let mut fill = start.clone();
    let mut ring = vec![0u32; tris.len() * 3];
    for (ti, t) in tris.iter().enumerate() {
        for &v in t {
            ring[fill[v as usize] as usize] = ti as u32;
            fill[v as usize] += 1;
        }
    }
    let vert_pn = crate::ops::util::collect(pos.len(), |v| {
        let mut n = [0.0f32; 3];
        let r = &ring[start[v] as usize..start[v + 1] as usize];
        let mut i = 0;
        while i < r.len() {
            // A triangle listed j times here has v at j corners: one
            // weighted normal per corner, in corner order.
            let ti = r[i] as usize;
            let t = tris[ti];
            for k in 0..3 {
                if t[k] as usize != v {
                    continue;
                }
                let p = pos[v];
                let e1 = normalize(sub(pos[t[(k + 1) % 3] as usize], p));
                let e2 = normalize(sub(pos[t[(k + 2) % 3] as usize], p));
                let w = libm::acosf(dot(e1, e2).clamp(-1.0, 1.0));
                n = add(n, scale(face_n[ti], w));
                i += 1;
            }
        }
        normalize(n)
    });
    (start, ring, vert_pn)
}

impl WrapTarget {
    /// `None` if `m` has no faces. Without `side_normals` the tables that
    /// [`WrapTarget::pseudo_normal`] and [`WrapTarget::smooth_normal`] read
    /// are not built, and neither may be called (a projection whose snap
    /// mode reads no normal: `on_surface`). Without `side_normals` or
    /// `face_normals` the face normals are not built either, and
    /// [`WrapTarget::ray_first`] may not cull (a projection on the surface
    /// with no culling reads no normal at all).
    pub(super) fn new(m: &Mesh, side_normals: bool, face_normals: bool) -> Option<WrapTarget> {
        let mut map = vec![u32::MAX; m.vertex_slots()];
        let mut pos = Vec::with_capacity(m.num_vertices());
        for v in m.vertices() {
            map[v.index()] = pos.len() as u32;
            pos.push(m.positions()[v.index()]);
        }
        let tris: Vec<[u32; 3]> = m
            .to_triangles()
            .into_iter()
            .map(|t| t.map(|i| map[i as usize]))
            .collect();
        if tris.is_empty() {
            return None;
        }
        let face_n: Vec<Vec3> = if side_normals || face_normals {
            crate::ops::util::collect(tris.len(), |i| {
                let [a, b, c] = tris[i].map(|v| pos[v as usize]);
                normalize(cross(sub(b, a), sub(c, a)))
            })
        } else {
            Vec::new()
        };
        // The side normals (the triangles around each vertex and their
        // angle-weighted sums), for the snap modes that read them.
        let (start, ring, vert_pn) = if side_normals {
            side_tables(&pos, &tris, &face_n)
        } else {
            (Vec::new(), Vec::new(), Vec::new())
        };
        // Built on the clock of every evaluation: spread it over the
        // threads (the same tree at any threshold).
        let bvh = Bvh::new_par(&pos, &tris, 2048);
        let pairs = bvh.pair_boxes();
        // The on-surface tolerance: 1e-6 of the target's size, or of its
        // largest coordinate when it sits far from the origin (f32
        // rounding grows with the coordinates, not with the size).
        let diag = crate::math::Aabb::from_points(pos.iter().copied())
            .map_or(1.0, |b| crate::math::length(b.size()));
        let far = pos
            .iter()
            .flat_map(|p| p.iter())
            .fold(0.0f32, |m, &c| m.max(c.abs()));
        let eps = 1e-6 * diag.max(far).max(1e-30);
        Some(WrapTarget {
            eps,
            pos,
            tris,
            face_n,
            vert_pn,
            start,
            ring,
            bvh,
            pairs,
        })
    }

    /// The normal deciding which side of the surface a point beyond
    /// (`tri`, `bary`) lies on: the face normal inside a triangle, the sum
    /// of its triangles' normals on an edge, the angle-weighted normal at a
    /// vertex (Bærentzen and Aanæs' pseudo-normals).
    pub(super) fn pseudo_normal(&self, tri: u32, bary: [f32; 3]) -> Vec3 {
        let t = self.tris[tri as usize];
        let mut fz = self.face_n[tri as usize];
        if fz == [0.0; 3] {
            // A zero-area triangle has no side of its own: its corners'
            // normals (made by the faces around them) decide.
            let mut n = [0.0f32; 3];
            for &v in &t {
                n = add(n, self.vert_pn[v as usize]);
            }
            fz = normalize(n);
        }
        let on = bary.map(|b| b <= ZERO);
        let zeros = on.iter().filter(|&&z| z).count();
        let n = match zeros {
            1 => {
                let k = on.iter().position(|&z| z).unwrap_or(0);
                let (a, b) = (t[(k + 1) % 3], t[(k + 2) % 3]);
                let mut n = [0.0f32; 3];
                let (s0, s1) = (
                    self.start[a as usize] as usize,
                    self.start[a as usize + 1] as usize,
                );
                for &tj in &self.ring[s0..s1] {
                    if self.tris[tj as usize].contains(&b) {
                        n = add(n, self.face_n[tj as usize]);
                    }
                }
                normalize(n)
            }
            2 => {
                let k = on.iter().position(|&z| !z).unwrap_or(0);
                self.vert_pn[t[k] as usize]
            }
            _ => fz,
        };
        if n == [0.0; 3] {
            fz
        } else {
            n
        }
    }

    /// The squared distance from `p` to triangle `tri`, as the BVH's
    /// closest-point search measures it.
    pub(super) fn dist2_to(&self, p: Point3, tri: u32) -> f32 {
        let t = self.tris[tri as usize].map(|v| self.pos[v as usize]);
        crate::weights::bvh::dist2_to_tri_f64(p, &t)
    }

    /// The closest surface point to `p` as (point, triangle, barycentrics,
    /// pseudo-normal), searching only within `sqrt(max_dist2)`.
    pub(super) fn nearest(
        &self,
        p: Point3,
        max_dist2: f32,
    ) -> Option<(Point3, u32, [f32; 3], Vec3)> {
        let h = self.bvh.closest_point_f64_pairs(&self.pairs, p, max_dist2)?;
        Some((h.point, h.tri, h.bary, self.pseudo_normal(h.tri, h.bary)))
    }

    /// The first surface hit along the ray `o + t·d` (`d` unit) with
    /// `-eps < t < t_max`, as (point, triangle, barycentrics, t; the
    /// side's normal there is [`WrapTarget::pseudo_normal`]), or `None` if it misses or the first hit is
    /// culled. A hit with `|t| <= eps` is `o` itself, at `t = 0` (`eps`:
    /// 1e-6 of the larger of the target's size and its largest
    /// coordinate). `cull_front` refuses a hit on a face's front side (its
    /// normal against the ray), `cull_back` one on its back side. A culled
    /// hit blocks the ray (the faces behind it are not tried), as Blender's
    /// shrinkwrap modifier does. Culling reads the face normals: the target
    /// must have been built with them.
    pub(super) fn ray_first(
        &self,
        o: Point3,
        d: Vec3,
        t_max: f32,
        cull_front: bool,
        cull_back: bool,
    ) -> Option<(Point3, u32, [f32; 3], f32)> {
        // A vertex on the surface (within rounding) hits it at t = 0 in
        // either direction, so it stays instead of being cast through.
        let eps = self.eps;
        let h = self.bvh.intersect_closest_padded_pairs(&self.pairs, o, d, -eps, t_max)?;
        if cull_front || cull_back {
            let front = dot(self.face_n[h.tri as usize], d) < 0.0;
            if (front && cull_front) || (!front && cull_back) {
                return None;
            }
        }
        let (point, t) = if h.t.abs() <= eps {
            (o, 0.0)
        } else {
            (add(o, scale(d, h.t)), h.t)
        };
        Some((point, h.tri, h.bary, t))
    }

    /// The smooth normal at barycentrics `bary` of triangle `tri`: the
    /// angle-weighted vertex normals interpolated (no crease), unit; the
    /// face normal where they cancel.
    pub(super) fn smooth_normal(&self, tri: u32, bary: [f32; 3]) -> Vec3 {
        let t = self.tris[tri as usize];
        let mut n = [0.0f32; 3];
        for k in 0..3 {
            n = add(n, scale(self.vert_pn[t[k] as usize], bary[k]));
        }
        let n = normalize(n);
        if n == [0.0; 3] {
            self.face_n[tri as usize]
        } else {
            n
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// [`side_tables`]' normals against one serial pass over the triangles
    /// (the build before the per-vertex gather), bit for bit, on a sphere,
    /// a fan with repeated corners and a vertex no triangle uses.
    #[test]
    fn side_normals_are_the_one_pass_sums() {
        let s = Mesh::uv_sphere(1.0, 40, 20).to_tri_mesh();
        let mut pos = s.positions.clone();
        let mut tris: Vec<[u32; 3]> = s.indices.chunks_exact(3).map(|c| [c[0], c[1], c[2]]).collect();
        let b = pos.len() as u32;
        pos.extend([[3.0, 0.0, 0.0], [4.0, 0.0, 0.0], [3.0, 1.0, 0.0], [3.0, 0.0, 1.0], [9.0, 9.0, 9.0]]);
        tris.extend([[b, b + 1, b + 2], [b, b, b + 3], [b + 1, b + 3, b + 1], [b, b + 2, b + 3]]);
        let face_n: Vec<Vec3> = tris
            .iter()
            .map(|t| {
                let [a, b, c] = t.map(|v| pos[v as usize]);
                normalize(cross(sub(b, a), sub(c, a)))
            })
            .collect();
        let mut want = vec![[0.0f32; 3]; pos.len()];
        for (ti, t) in tris.iter().enumerate() {
            for k in 0..3 {
                let p = pos[t[k] as usize];
                let e1 = normalize(sub(pos[t[(k + 1) % 3] as usize], p));
                let e2 = normalize(sub(pos[t[(k + 2) % 3] as usize], p));
                let w = libm::acosf(dot(e1, e2).clamp(-1.0, 1.0));
                let v = t[k] as usize;
                want[v] = add(want[v], scale(face_n[ti], w));
            }
        }
        for n in &mut want {
            *n = normalize(*n);
        }
        let (_, _, got) = side_tables(&pos, &tris, &face_n);
        let bits = |v: &[Vec3]| v.iter().map(|n| n.map(f32::to_bits)).collect::<Vec<_>>();
        assert_eq!(bits(&got), bits(&want));
    }
}
