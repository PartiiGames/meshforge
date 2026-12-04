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
        // A diagonal between two corners that an edge of the mesh already
        // joins (or between two corners on one vertex) would add a second
        // edge there: a non-manifold edge once the triangles are rebuilt
        // into a mesh (decimate) or welded (glTF import). Only degenerate
        // faces have one, e.g. a pentagon whose extra corners sit on its
        // own vertices next to a triangle on the same points (fuzz).
        // `find_halfedge` walks the one fan of `a` that its outgoing
        // half-edge starts; at a vertex the builder left with several fans
        // (a repaired non-manifold vertex) an edge in another fan is not
        // seen, so a duplicate can remain there (as before this check).
        // A face with such a diagonal triangulates as before whenever the
        // other choice would fold (quads) or no ear is free (n-gons).
        let joined = |ha: u32, hb: u32| {
            let (a, b) = (self.he[ha as usize].from, self.he[hb as usize].from);
            a == b
                || self
                    .find_halfedge(crate::VertId(a), crate::VertId(b))
                    .is_some()
        };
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
            // Not a diagonal the mesh already has, if the other is free and
            // does not fold the quad (or the quad has no area to fold). The
            // chosen diagonal is looked up first: one ring walk per quad
            // unless it is joined.
            let flat = || length(n) <= 1e-6 * length(sub(p2, p0)) * length(sub(p3, p1));
            let use_a = if use_a {
                !(joined(h0, h2) && !joined(h1, h3) && (b_ok || flat()))
            } else {
                joined(h1, h3) && !joined(h0, h2) && (a_ok || flat())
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
        if convex && (2..m - 1).all(|i| !joined(scratch[0], scratch[i])) {
            for i in 1..m - 1 {
                out.push([id(scratch[0]), id(scratch[i]), id(scratch[i + 1])]);
            }
            return;
        }
        // A convex corner with no other outline point inside its triangle.
        let geo_ear = |s: &[u32], ia: usize, ib: usize, ic: usize| {
            let (a, b, c) = (p2(s[ia]), p2(s[ib]), p2(s[ic]));
            if cross2(a, b, c) <= 0.0 {
                return false;
            }
            for (k, &hk) in s.iter().enumerate() {
                if k == ia || k == ib || k == ic {
                    continue;
                }
                let q = p2(hk);
                if q == a || q == b || q == c {
                    continue;
                }
                if cross2(a, b, q) >= 0.0 && cross2(b, c, q) >= 0.0 && cross2(c, a, q) >= 0.0 {
                    return false;
                }
            }
            true
        };
        let mut i = 0usize;
        let mut misses = 0usize;
        while scratch.len() > 3 {
            let m = scratch.len();
            let (ia, ib, ic) = ((i + m - 1) % m, i % m, (i + 1) % m);
            let ear = geo_ear(scratch, ia, ib, ic) && !joined(scratch[ia], scratch[ic]);
            if !ear && misses >= m {
                // No ear with a free diagonal. First an ear whose only
                // flaw is a duplicate edge (a proper triangle, as before
                // this check), else (a degenerate outline) the first corner
                // whose diagonal adds no duplicate edge, else this corner.
                let around = |k: usize| ((k + m - 1) % m, k, (k + 1) % m);
                let pick = (0..m)
                    .map(|k| (i + k) % m)
                    .find(|&k| {
                        let (a, b, c) = around(k);
                        geo_ear(scratch, a, b, c)
                    })
                    .or_else(|| {
                        (0..m).map(|k| (i + k) % m).find(|&k| {
                            let (a, _, c) = around(k);
                            !joined(scratch[a], scratch[c])
                        })
                    });
                if let Some(k) = pick {
                    i = k;
                }
                let (ia, ib, ic) = ((i + m - 1) % m, i % m, (i + 1) % m);
                out.push([id(scratch[ia]), id(scratch[ib]), id(scratch[ic])]);
                scratch.remove(ib);
                misses = 0;
                i = if ib == 0 { 0 } else { ib - 1 };
            } else if ear {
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

    /// Review of the no-duplicate-diagonal rule: a concave quad (an
    /// arrowhead) whose only non-folding diagonal is also an edge of
    /// another face keeps that diagonal; the free one would fold it.
    #[test]
    fn concave_quad_keeps_its_valid_diagonal_even_if_joined() {
        let p: Vec<Point3> = vec![
            [0.0, 0.0, 0.0],
            [1.0, 0.3, 0.0], // reflex corner
            [2.0, 0.0, 0.0],
            [1.0, 1.0, 0.0],
            [1.0, 0.6, 1.0],
        ];
        // The triangle joins 1 and 3, the quad's only valid diagonal.
        let m = Mesh::from_polygons(&p, &[vec![0u32, 1, 2, 3], vec![3, 1, 4]]).unwrap();
        let t: Vec<[u32; 3]> = m.to_triangles().into_iter().take(2).collect();
        for tri in &t {
            let [a, b, c] = tri.map(|v| p[v as usize]);
            assert!(cross(sub(b, a), sub(c, a))[2] > 0.0, "folded: {t:?}");
            assert!(tri.contains(&1) && tri.contains(&3), "diagonal 1-3: {t:?}");
        }
        // Without the extra face the same diagonal is chosen (geometry).
        let m = Mesh::from_polygons(&p[..4], &[vec![0u32, 1, 2, 3]]).unwrap();
        assert_eq!(m.to_triangles().into_iter().collect::<Vec<_>>(), t);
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
