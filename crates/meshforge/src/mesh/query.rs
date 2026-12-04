//! Read-only queries: normals, bounds, topology statistics, triangulation.

use super::{Mesh, DEAD, NONE};
use crate::handles::{FaceId, HalfEdgeId};
use crate::math::{add, cross, dot, length, normalize, scale, sub, Aabb, Point3, Vec3};

impl Mesh {
    /// Newell vector of face `f`: direction = face normal, length = 2 x area.
    /// Robust for non-planar and concave polygons. Computed relative to the
    /// face's first vertex, so small faces far from the origin keep their
    /// precision.
    pub fn face_newell(&self, f: FaceId) -> Vec3 {
        let o = self.pos[self.he[self.f_he[f.index()] as usize].from as usize];
        let mut n = [0.0; 3];
        for h in self.face_halfedges(f) {
            let a = sub(self.pos[self.he[h.index()].from as usize], o);
            let b = sub(self.pos[self.he[h.index() ^ 1].from as usize], o);
            n[0] += (a[1] - b[1]) * (a[2] + b[2]);
            n[1] += (a[2] - b[2]) * (a[0] + b[0]);
            n[2] += (a[0] - b[0]) * (a[1] + b[1]);
        }
        n
    }

    /// Unit normal of face `f` (zero for degenerate faces).
    pub fn face_normal(&self, f: FaceId) -> Vec3 {
        normalize(self.face_newell(f))
    }

    /// Area of face `f`.
    pub fn face_area(&self, f: FaceId) -> f32 {
        0.5 * length(self.face_newell(f))
    }

    /// Average of face `f`'s vertex positions.
    pub fn face_centroid(&self, f: FaceId) -> Point3 {
        let mut c = [0.0; 3];
        let mut n = 0;
        for v in self.face_vertices(f) {
            c = add(c, self.pos[v.index()]);
            n += 1;
        }
        scale(c, 1.0 / n.max(1) as f32)
    }

    /// Unit normals of all faces, indexed by face slot (zero for deleted slots).
    pub fn face_normals(&self) -> Vec<Vec3> {
        #[cfg(feature = "rayon")]
        {
            use rayon::prelude::*;
            (0..self.f_he.len())
                .into_par_iter()
                .map(|f| {
                    if self.f_he[f] == DEAD {
                        [0.0; 3]
                    } else {
                        self.face_normal(FaceId(f as u32))
                    }
                })
                .collect()
        }
        #[cfg(not(feature = "rayon"))]
        {
            (0..self.f_he.len())
                .map(|f| {
                    if self.f_he[f] == DEAD {
                        [0.0; 3]
                    } else {
                        self.face_normal(FaceId(f as u32))
                    }
                })
                .collect()
        }
    }

    /// Angle-weighted vertex normals (Thürmer & Wüthrich 1998), indexed by
    /// vertex slot. Isolated/deleted vertices get zero. Same as
    /// [`crate::ops::vertex_normals`]; for repeated recomputes while only
    /// positions change, see [`crate::ops::NormalTopology`].
    pub fn vertex_normals(&self) -> Vec<Vec3> {
        crate::ops::vertex_normals(self)
    }

    /// Bounding box of the live vertices, `None` if there are none.
    pub fn bounding_box(&self) -> Option<Aabb> {
        Aabb::from_points(self.vertices().map(|v| self.pos[v.index()]))
    }

    /// Euler characteristic `V - E + F` of the live elements.
    pub fn euler_characteristic(&self) -> i64 {
        self.num_vertices() as i64 - self.num_edges() as i64 + self.num_faces() as i64
    }

    /// Connected components ("shells") of faces, connected through shared edges.
    /// Each shell lists its faces; shells are ordered by their lowest face slot.
    pub fn shells(&self) -> Vec<Vec<FaceId>> {
        let (ids, n) = self.shell_ids();
        let mut out: Vec<Vec<FaceId>> = vec![Vec::new(); n];
        for (f, &s) in ids.iter().enumerate() {
            if s != NONE {
                out[s as usize].push(FaceId(f as u32));
            }
        }
        out
    }

    /// Shell index per face slot (`u32::MAX` for deleted faces) and the shell count.
    pub fn shell_ids(&self) -> (Vec<u32>, usize) {
        let mut ids = vec![NONE; self.f_he.len()];
        let mut count = 0u32;
        let mut stack: Vec<u32> = Vec::new();
        for f0 in 0..self.f_he.len() {
            if self.f_he[f0] == DEAD || ids[f0] != NONE {
                continue;
            }
            ids[f0] = count;
            stack.push(f0 as u32);
            while let Some(f) = stack.pop() {
                let h0 = self.f_he[f as usize];
                let mut h = h0;
                loop {
                    let g = self.he[(h ^ 1) as usize].face;
                    if g != NONE && ids[g as usize] == NONE {
                        ids[g as usize] = count;
                        stack.push(g);
                    }
                    h = self.he[h as usize].next;
                    if h == h0 {
                        break;
                    }
                }
            }
            count += 1;
        }
        (ids, count as usize)
    }

    /// All boundary loops, each as its boundary half-edges in `next` order.
    pub fn boundary_loops(&self) -> Vec<Vec<HalfEdgeId>> {
        let mut seen = vec![false; self.he.len()];
        let mut out = Vec::new();
        for h0 in 0..self.he.len() {
            let x = self.he[h0];
            if x.from == DEAD || x.face != NONE || seen[h0] {
                continue;
            }
            let mut l = Vec::new();
            for h in self.loop_halfedges(HalfEdgeId(h0 as u32)) {
                seen[h.index()] = true;
                l.push(h);
            }
            out.push(l);
        }
        out
    }

    /// Triangulates every face. Each triangle is given by its three corners
    /// (half-edges leaving each corner vertex inside the face), so callers can
    /// read both vertices (`from_vertex`) and corner attributes. Triangles of a
    /// face are contiguous and in face slot order.
    ///
    /// Triangles are passed through, quads are split along the diagonal that
    /// keeps both halves facing the face normal (shorter one if both do),
    /// larger polygons are ear-clipped in their best-fit plane.
    pub fn triangulate(&self) -> Vec<[HalfEdgeId; 3]> {
        let mut out = Vec::with_capacity(self.num_faces() * 2);
        let mut scratch = Vec::new();
        for f in 0..self.f_he.len() {
            if self.f_he[f] != DEAD {
                self.triangulate_face_into(FaceId(f as u32), &mut out, &mut scratch);
            }
        }
        out
    }

    /// Triangulated vertex indices (vertex slots), see [`Mesh::triangulate`].
    pub fn to_triangles(&self) -> Vec<[u32; 3]> {
        self.triangulate()
            .iter()
            .map(|t| t.map(|h| self.he[h.index()].from))
            .collect()
    }

    pub(crate) fn triangulate_face_into(
        &self,
        f: FaceId,
        out: &mut Vec<[HalfEdgeId; 3]>,
        scratch: &mut Vec<u32>,
    ) {
        let h0 = self.f_he[f.index()];
        let h1 = self.he[h0 as usize].next;
        let h2 = self.he[h1 as usize].next;
        let h3 = self.he[h2 as usize].next;
        let id = HalfEdgeId;
        if h3 == h0 {
            out.push([id(h0), id(h1), id(h2)]);
            return;
        }
        let p = |h: u32| self.pos[self.he[h as usize].from as usize];
        if self.he[h3 as usize].next == h0 {
            let (p0, p1, p2, p3) = (p(h0), p(h1), p(h2), p(h3));
            let n = self.face_newell(f);
            let ok = |a: Point3, b: Point3, c: Point3| dot(cross(sub(b, a), sub(c, a)), n) > 0.0;
            let a_ok = ok(p0, p1, p2) && ok(p0, p2, p3);
            let b_ok = ok(p1, p2, p3) && ok(p1, p3, p0);
            let use_a = match (a_ok, b_ok) {
                (true, false) => true,
                (false, true) => false,
                _ => length(sub(p2, p0)) <= length(sub(p3, p1)),
            };
            if use_a {
                out.push([id(h0), id(h1), id(h2)]);
                out.push([id(h0), id(h2), id(h3)]);
            } else {
                out.push([id(h1), id(h2), id(h3)]);
                out.push([id(h1), id(h3), id(h0)]);
            }
            return;
        }
        // n-gon: ear clipping in the plane of the Newell normal.
        scratch.clear();
        scratch.extend(self.face_halfedges(f).map(|h| h.0));
        let n = self.face_newell(f);
        let ax = if n[0].abs() >= n[1].abs() && n[0].abs() >= n[2].abs() {
            0
        } else if n[1].abs() >= n[2].abs() {
            1
        } else {
            2
        };
        let (u, v) = match ax {
            0 => (1, 2),
            1 => (2, 0),
            _ => (0, 1),
        };
        let sign = if n[ax] < 0.0 { -1.0 } else { 1.0 };
        let p2 = |h: u32| {
            let q = p(h);
            [q[u], q[v] * sign]
        };
        let cross2 = |a: [f32; 2], b: [f32; 2], c: [f32; 2]| {
            (b[0] - a[0]) * (c[1] - a[1]) - (b[1] - a[1]) * (c[0] - a[0])
        };
        // Convex fast path: fan.
        let m = scratch.len();
        let convex = (0..m).all(|i| {
            cross2(
                p2(scratch[i]),
                p2(scratch[(i + 1) % m]),
                p2(scratch[(i + 2) % m]),
            ) >= 0.0
        });
        // A triangle (a, b, c) is a sliver at a when a lies on the line of
        // b, c: e.g. a fan from v0 across a straight side through v0 with a
        // vertex in the middle (a T-junction, as `tidy` leaves).
        let sliver = |a: [f32; 2], b: [f32; 2], c: [f32; 2]| {
            let l = |p: [f32; 2], q: [f32; 2]| (q[0] - p[0]).hypot(q[1] - p[1]);
            cross2(a, b, c) <= 1e-5 * l(a, b) * l(a, c)
        };
        let any_sliver = |tris: &[[HalfEdgeId; 3]]| {
            tris.iter().any(|t| {
                let [a, b, c] = t.map(|h| p2(h.0));
                sliver(a, b, c) || sliver(b, c, a) || sliver(c, a, b)
            })
        };
        // Convex up to rounding: no corner turns back by more than 1e-5 rad.
        let nearly_convex = (0..m).all(|i| {
            let (a, b, c) = (
                p2(scratch[i]),
                p2(scratch[(i + 1) % m]),
                p2(scratch[(i + 2) % m]),
            );
            let l = |p: [f32; 2], q: [f32; 2]| (q[0] - p[0]).hypot(q[1] - p[1]);
            cross2(a, b, c) >= -1e-5 * l(a, b) * l(b, c)
        });
        // For a (nearly) convex polygon with straight runs: clip only real
        // corners, never one whose removal leaves the rest on one line (a
        // convex polygon always has such a corner). No sliver triangles.
        let strict = |poly: &mut Vec<u32>, out: &mut Vec<[HalfEdgeId; 3]>| {
            let q0 = p2(poly[0]);
            let mut area2: f32 = (1..poly.len() - 1)
                .map(|i| cross2(q0, p2(poly[i]), p2(poly[i + 1])))
                .sum();
            while poly.len() > 3 {
                let k = poly.len();
                let pick = (0..k).find(|&i| {
                    let (a, b, c) = (p2(poly[(i + k - 1) % k]), p2(poly[i]), p2(poly[(i + 1) % k]));
                    !sliver(b, c, a) && area2 - cross2(a, b, c) > 1e-5 * area2
                });
                let Some(i) = pick else { break };
                let (ia, ic) = ((i + k - 1) % k, (i + 1) % k);
                area2 -= cross2(p2(poly[ia]), p2(poly[i]), p2(poly[ic]));
                out.push([id(poly[ia]), id(poly[i]), id(poly[ic])]);
                poly.remove(i);
            }
            for i in 1..poly.len() - 1 {
                out.push([id(poly[0]), id(poly[i]), id(poly[i + 1])]);
            }
        };
        let start = out.len();
        let orig: Vec<u32> = if nearly_convex { scratch.clone() } else { Vec::new() };
        if convex {
            for i in 1..m - 1 {
                out.push([id(scratch[0]), id(scratch[i]), id(scratch[i + 1])]);
            }
            if nearly_convex && any_sliver(&out[start..]) {
                out.truncate(start);
                let mut poly = orig;
                strict(&mut poly, out);
            }
            return;
        }
        let mut i = 0usize;
        let mut misses = 0usize;
        while scratch.len() > 3 {
            let m = scratch.len();
            let (ia, ib, ic) = ((i + m - 1) % m, i % m, (i + 1) % m);
            let (a, b, c) = (p2(scratch[ia]), p2(scratch[ib]), p2(scratch[ic]));
            let mut ear = cross2(a, b, c) > 0.0;
            if ear {
                for (k, &hk) in scratch.iter().enumerate() {
                    if k == ia || k == ib || k == ic {
                        continue;
                    }
                    let q = p2(hk);
                    if q == a || q == b || q == c {
                        continue;
                    }
                    if cross2(a, b, q) >= 0.0 && cross2(b, c, q) >= 0.0 && cross2(c, a, q) >= 0.0 {
                        ear = false;
                        break;
                    }
                }
            }
            if ear || misses >= m {
                out.push([id(scratch[ia]), id(scratch[ib]), id(scratch[ic])]);
                scratch.remove(ib);
                misses = 0;
                i = if ib == 0 { 0 } else { ib - 1 };
            } else {
                i = (i + 1) % m;
                misses += 1;
            }
        }
        out.push([id(scratch[0]), id(scratch[1]), id(scratch[2])]);
        if nearly_convex && any_sliver(&out[start..]) {
            out.truncate(start);
            let mut poly = orig;
            strict(&mut poly, out);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cube_queries() {
        let m = Mesh::cube(2.0);
        m.validate().unwrap();
        assert_eq!(m.euler_characteristic(), 2);
        assert!(m.boundary_loops().is_empty());
        assert_eq!(m.shells().len(), 1);
        let b = m.bounding_box().unwrap();
        assert_eq!(b.min, [-1.0; 3]);
        assert_eq!(b.max, [1.0; 3]);
        for f in m.faces() {
            let n = m.face_normal(f);
            let c = m.face_centroid(f);
            assert!(dot(n, c) > 0.0, "outward normals");
            assert!((m.face_area(f) - 4.0).abs() < 1e-5);
        }
        let vn = m.vertex_normals();
        for v in m.vertices() {
            let p = normalize(m.position(v));
            assert!((dot(vn[v.index()], p) - 1.0).abs() < 1e-5);
        }
        assert_eq!(m.to_triangles().len(), 12);
        for v in m.vertices() {
            assert_eq!(m.valence(v), 3);
            assert_eq!(m.vertex_faces(v).count(), 3);
        }
    }

    #[test]
    fn concave_ngon_triangulation() {
        // An L-shaped hexagon.
        let p: Vec<Point3> = vec![
            [0.0, 0.0, 0.0],
            [2.0, 0.0, 0.0],
            [2.0, 1.0, 0.0],
            [1.0, 1.0, 0.0],
            [1.0, 2.0, 0.0],
            [0.0, 2.0, 0.0],
        ];
        let m = Mesh::from_polygons(&p, &[vec![0u32, 1, 2, 3, 4, 5]]).unwrap();
        let t = m.to_triangles();
        assert_eq!(t.len(), 4);
        let mut area = 0.0;
        for tri in &t {
            let [a, b, c] = tri.map(|v| p[v as usize]);
            let z = cross(sub(b, a), sub(c, a))[2];
            assert!(z > 0.0, "all triangles keep orientation");
            area += 0.5 * z;
        }
        assert!((area - 3.0).abs() < 1e-5);
    }

    #[test]
    fn shells_and_boundaries() {
        let p: Vec<Point3> = (0..6).map(|i| [i as f32, (i % 2) as f32, 0.0]).collect();
        let m = Mesh::from_polygons(&p, &[[0u32, 1, 2], [3, 4, 5]]).unwrap();
        assert_eq!(m.shells().len(), 2);
        assert_eq!(m.boundary_loops().len(), 2);
        assert_eq!(m.euler_characteristic(), 2);
    }
}
