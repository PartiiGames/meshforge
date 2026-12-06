//! Static collision surfaces for [`super::ClothSim`].
//!
//! A [`ClothCollider`] is a triangle list with a BVH, face normals and
//! angle-weighted pseudo-normals on its edges and vertices, so a cloth point
//! near the surface gets a signed distance with the right sign at faces,
//! creases and corners (Bærentzen and Aanæs, "Signed distance computation
//! using the angle weighted pseudonormal", IEEE TVCG 2005). The sign is
//! positive in front of the faces: a closed collider must face outwards, an
//! open one (a floor, a table top) towards the cloth.
//!
//! Queries are bounded by a search radius (the collision thickness plus how
//! far the point moved this substep), so points far from the surface cost a
//! few box tests.

use std::collections::HashMap;

use crate::math::{add, cross, dot, normalize, scale, sub, Point3, Vec3};
use crate::mesh::Mesh;
use crate::weights::bvh::Bvh;

/// Barycentric coordinates at or below this count as zero (the point lies
/// on an edge or a vertex of the triangle).
const BARY_EPS: f32 = 1e-5;

/// A static surface cloth collides with.
#[derive(Clone, Debug)]
pub struct ClothCollider {
    bvh: Bvh,
    /// Triangle corners, for the per-frame candidate tests.
    corners: Vec<[Point3; 3]>,
    tris: Vec<[u32; 3]>,
    face_n: Vec<Vec3>,
    /// Pseudo-normal of each triangle's edge opposite corner `k`.
    edge_n: Vec<[Vec3; 3]>,
    vert_n: Vec<Vec3>,
    closed: bool,
}

/// A point close to a [`ClothCollider`].
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ColliderHit {
    /// Signed distance (positive in front of the surface).
    pub signed_distance: f32,
    /// The closest surface point.
    pub point: Point3,
    /// Unit direction that leaves the surface (towards the front).
    pub normal: Vec3,
}

impl ClothCollider {
    /// Prepares the live faces of `m` (triangulated). `None` if it has no
    /// faces.
    pub fn new(m: &Mesh) -> Option<ClothCollider> {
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
        Self::from_triangles(pos, tris)
    }

    /// Prepares a triangle list. `None` if it is empty or an index is out
    /// of range.
    pub fn from_triangles(pos: Vec<Point3>, mut tris: Vec<[u32; 3]>) -> Option<ClothCollider> {
        if tris.is_empty() || tris.iter().flatten().any(|&i| i as usize >= pos.len()) {
            return None;
        }
        // A closed surface wound inside out (negative volume) is turned
        // around, so its front is always the outside.
        let vol6: f64 = tris
            .iter()
            .map(|t| {
                let [a, b, c] = t.map(|i| pos[i as usize].map(f64::from));
                a[0] * (b[1] * c[2] - b[2] * c[1]) - a[1] * (b[0] * c[2] - b[2] * c[0])
                    + a[2] * (b[0] * c[1] - b[1] * c[0])
            })
            .sum();
        if vol6 < 0.0 && closed_edges(&tris) {
            for t in &mut tris {
                t.swap(1, 2);
            }
        }
        let face_n: Vec<Vec3> = tris
            .iter()
            .map(|t| {
                let [a, b, c] = t.map(|i| pos[i as usize]);
                normalize(cross(sub(b, a), sub(c, a)))
            })
            .collect();
        let mut vert_n = vec![[0.0f32; 3]; pos.len()];
        for (ti, t) in tris.iter().enumerate() {
            for k in 0..3 {
                let p = pos[t[k] as usize];
                let e1 = normalize(sub(pos[t[(k + 1) % 3] as usize], p));
                let e2 = normalize(sub(pos[t[(k + 2) % 3] as usize], p));
                let w = libm::acosf(dot(e1, e2).clamp(-1.0, 1.0));
                let v = t[k] as usize;
                vert_n[v] = add(vert_n[v], scale(face_n[ti], w));
            }
        }
        for n in &mut vert_n {
            *n = normalize(*n);
        }
        let mut edges: HashMap<(u32, u32), (Vec3, u32)> = HashMap::with_capacity(tris.len() * 2);
        for (ti, t) in tris.iter().enumerate() {
            for k in 0..3 {
                let (a, b) = (t[(k + 1) % 3], t[(k + 2) % 3]);
                let e = edges.entry((a.min(b), a.max(b))).or_insert(([0.0; 3], 0));
                e.0 = add(e.0, face_n[ti]);
                e.1 += 1;
            }
        }
        let closed = edges.values().all(|e| e.1 == 2);
        let edge_n: Vec<[Vec3; 3]> = tris
            .iter()
            .enumerate()
            .map(|(ti, t)| {
                let mut out = [face_n[ti]; 3];
                for (k, o) in out.iter_mut().enumerate() {
                    let (a, b) = (t[(k + 1) % 3], t[(k + 2) % 3]);
                    if let Some(e) = edges.get(&(a.min(b), a.max(b))) {
                        let n = normalize(e.0);
                        if n != [0.0; 3] {
                            *o = n;
                        }
                    }
                }
                out
            })
            .collect();
        let bvh = Bvh::new(&pos, &tris);
        let corners = tris.iter().map(|t| t.map(|i| pos[i as usize])).collect();
        Some(ClothCollider {
            bvh,
            corners,
            tris,
            face_n,
            edge_n,
            vert_n,
            closed,
        })
    }

    /// True if every edge has exactly two triangles (inside is well defined).
    pub fn is_closed(&self) -> bool {
        self.closed
    }

    /// Number of triangles.
    pub fn num_triangles(&self) -> usize {
        self.tris.len()
    }

    /// Heap bytes held.
    pub fn memory_bytes(&self) -> usize {
        self.bvh.memory_bytes() + self.tris.len() * (12 + 12 + 36) + self.vert_n.len() * 12
    }

    fn pseudo_normal(&self, tri: u32, bary: [f32; 3]) -> Vec3 {
        let t = tri as usize;
        let zero = [
            bary[0] <= BARY_EPS,
            bary[1] <= BARY_EPS,
            bary[2] <= BARY_EPS,
        ];
        match zero.iter().filter(|&&z| z).count() {
            1 => {
                let k = zero.iter().position(|&z| z).unwrap_or(0);
                self.edge_n[t][k]
            }
            2 => {
                let k = zero.iter().position(|&z| !z).unwrap_or(0);
                let n = self.vert_n[self.tris[t][k] as usize];
                if n == [0.0; 3] {
                    self.face_n[t]
                } else {
                    n
                }
            }
            _ => self.face_n[t],
        }
    }

    /// Appends to `out` the triangles whose bounding boxes come within
    /// `radius` of `p` (the candidates a point moving at most `radius`
    /// can touch). Returns false (and leaves `out` as it was) when more
    /// than `max` would be listed.
    pub(crate) fn candidates(
        &self,
        p: Point3,
        radius: f32,
        max: usize,
        out: &mut Vec<u32>,
    ) -> bool {
        let start = out.len();
        let lo = [p[0] - radius, p[1] - radius, p[2] - radius];
        let hi = [p[0] + radius, p[1] + radius, p[2] + radius];
        let mut over = false;
        self.bvh.for_each_box_overlap(lo, hi, |t| {
            if out.len() - start < max {
                out.push(t);
            } else {
                over = true;
            }
        });
        if over {
            out.truncate(start);
            return false;
        }
        out[start..].sort_unstable();
        true
    }

    /// Like [`ClothCollider::query`], over the triangles `tris` only.
    pub(crate) fn query_in(&self, p: Point3, radius: f32, tris: &[u32]) -> Option<ColliderHit> {
        let mut best: Option<(f32, u32, Point3, [f32; 3])> = None;
        let r2 = radius * radius;
        for &t in tris {
            let (q, bary) = crate::weights::bvh::closest_on_tri(p, &self.corners[t as usize]);
            let d = sub(p, q);
            let d2 = dot(d, d);
            if d2 <= r2 && best.is_none_or(|b| d2 < b.0) {
                best = Some((d2, t, q, bary));
            }
        }
        let (d2, t, q, bary) = best?;
        Some(self.hit(p, d2, t, q, bary))
    }

    fn hit(&self, p: Point3, d2: f32, tri: u32, point: Point3, bary: [f32; 3]) -> ColliderHit {
        let pn = self.pseudo_normal(tri, bary);
        let d = sub(p, point);
        let dist = d2.max(0.0).sqrt();
        let outside = dot(d, pn) >= 0.0;
        let normal = if outside && dist > 1e-7 {
            scale(d, 1.0 / dist)
        } else {
            pn
        };
        ColliderHit {
            signed_distance: if outside { dist } else { -dist },
            point,
            normal,
        }
    }

    /// The closest surface point to `p` within `radius`, with the signed
    /// distance and the direction that leaves the surface. `None` if
    /// nothing is that close.
    pub fn query(&self, p: Point3, radius: f32) -> Option<ColliderHit> {
        let h = self.bvh.closest_point(p, radius * radius)?;
        Some(self.hit(p, h.dist2, h.tri, h.point, h.bary))
    }
}

/// True if every edge of `tris` is used by exactly two triangles.
fn closed_edges(tris: &[[u32; 3]]) -> bool {
    let mut e: Vec<(u32, u32)> = tris
        .iter()
        .flat_map(|t| (0..3).map(move |k| (t[k].min(t[(k + 1) % 3]), t[k].max(t[(k + 1) % 3]))))
        .collect();
    e.sort_unstable();
    let mut i = 0;
    while i < e.len() {
        let mut j = i + 1;
        while j < e.len() && e[j] == e[i] {
            j += 1;
        }
        if j - i != 2 {
            return false;
        }
        i = j;
    }
    true
}
