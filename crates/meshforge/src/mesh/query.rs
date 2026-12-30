//! Read-only queries: normals, bounds, topology statistics, triangulation.

use super::triangles::{plane_axes, settle_quad, surely_left, turn, Rule, THIN};
use super::{Mesh, DEAD, NONE};
use crate::handles::{FaceId, HalfEdgeId};
use crate::math::{add, cross, dot, length, normalize, scale, sub, Aabb, Point3, Vec3};
use crate::ops::triangulate::{split_exact, EXACT_WORK_FACTOR};

/// Adds the part of the edge from `a` to `b` to the Newell normal `n`.
#[inline(always)]
fn newell_edge(n: &mut Vec3, a: Point3, b: Point3) {
    n[0] += (a[1] - b[1]) * (a[2] + b[2]);
    n[1] += (a[2] - b[2]) * (a[0] + b[0]);
    n[2] += (a[0] - b[0]) * (a[1] + b[1]);
}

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

    /// [`face_newell`](Self::face_newell) with positions `pos` (one per
    /// vertex slot) in place of the mesh's own: the same arithmetic in the
    /// same order (the plain method keeps its own copy so its code is
    /// unchanged), each corner looked up once.
    pub(crate) fn face_newell_at(&self, pos: &[Point3], f: FaceId) -> Vec3 {
        let start = self.f_he[f.index()];
        let o = pos[self.he[start as usize].from as usize];
        let (mut n, mut a, mut h) = ([0.0; 3], sub(o, o), start);
        loop {
            h = self.he[h as usize].next;
            let b = sub(pos[self.he[h as usize].from as usize], o);
            newell_edge(&mut n, a, b);
            if h == start {
                return n;
            }
            a = b;
        }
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

    /// [`face_normals`](Self::face_normals) with positions `pos` (one per
    /// vertex slot) in place of the mesh's own: the same arithmetic (the
    /// plain method keeps its own copy so its code is unchanged).
    pub(crate) fn face_normals_at(&self, pos: &[Point3]) -> Vec<Vec3> {
        #[cfg(feature = "rayon")]
        {
            use rayon::prelude::*;
            (0..self.f_he.len())
                .into_par_iter()
                .map(|f| {
                    if self.f_he[f] == DEAD {
                        [0.0; 3]
                    } else {
                        normalize(self.face_newell_at(pos, FaceId(f as u32)))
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
                        normalize(self.face_newell_at(pos, FaceId(f as u32)))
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
    /// larger polygons are ear-clipped in their best-fit plane. A flat face
    /// whose outline does not cross itself gets no reversed triangle, also
    /// when corners lie in line or it touches itself (exact signs decide; a
    /// touching one gets some triangles without area). Seen in
    /// that plane, one can be left in a quad that is bent, or bent by the
    /// rounding of its corners very far from the origin (it is judged along
    /// its normal), and in a polygon that is so hard to split that it takes
    /// more than 16 looks at a corner per pair of its corners, or that touches
    /// itself, needs triangles without area and has more than 256 corners.
    #[inline]
    pub fn triangulate(&self) -> Vec<[HalfEdgeId; 3]> {
        self.triangulate_at(&self.pos)
    }

    /// [`triangulate`](Self::triangulate) with positions `pos` (one per
    /// vertex slot) in place of the mesh's own.
    pub(crate) fn triangulate_at(&self, pos: &[Point3]) -> Vec<[HalfEdgeId; 3]> {
        let mut out = Vec::with_capacity(self.num_faces() * 2);
        let mut scratch = Vec::new();
        for f in 0..self.f_he.len() {
            if self.f_he[f] != DEAD {
                self.triangulate_face_into_at(FaceId(f as u32), pos, &mut out, &mut scratch);
            }
        }
        out
    }

    /// [`Mesh::triangulate`], except that a polygon whose triangles would
    /// put a third triangle on an edge (its diagonal is already an edge of
    /// the mesh, or another polygon's diagonal) is split another way where
    /// one exists: a fan from another corner, keeping the face orientation
    /// if possible. Only degenerate polygons (e.g. corners at the same
    /// position, or a quad whose diagonal is also an edge of a neighbour)
    /// can need this. `None` if no polygon changed.
    #[cfg(feature = "decimate")]
    pub(crate) fn triangulate_avoiding_overused_edges(&self) -> Option<Vec<[HalfEdgeId; 3]>> {
        use std::collections::HashMap;
        let mut tri = self.triangulate();
        let key = |a: u32, b: u32| if a < b { (a, b) } else { (b, a) };
        let vx = |h: HalfEdgeId| self.he[h.index()].from;
        let mut count: HashMap<(u32, u32), u32, crate::hash::FxBuild> = HashMap::default();
        let edges = |t: &[HalfEdgeId; 3]| [(t[0], t[1]), (t[1], t[2]), (t[2], t[0])];
        for t in &tri {
            for (x, y) in edges(t) {
                *count.entry(key(vx(x), vx(y))).or_default() += 1;
            }
        }
        let is_diag = |x: HalfEdgeId, y: HalfEdgeId| self.he[x.index()].next != y.0;
        let mut changed = false;
        let mut corners = Vec::new();
        let mut cand: Vec<[HalfEdgeId; 3]> = Vec::new();
        let mut i = 0;
        while i < tri.len() {
            let f = self.he[tri[i][0].index()].face;
            let mut j = i + 1;
            while j < tri.len() && self.he[tri[j][0].index()].face == f {
                j += 1;
            }
            let (s, e) = (i, j);
            i = j;
            if e - s < 2 {
                continue;
            }
            let overused = tri[s..e].iter().any(|t| {
                edges(t)
                    .iter()
                    .any(|&(x, y)| is_diag(x, y) && count[&key(vx(x), vx(y))] > 2)
            });
            if !overused {
                continue;
            }
            for t in &tri[s..e] {
                for (x, y) in edges(t) {
                    *count.get_mut(&key(vx(x), vx(y))).expect("counted") -= 1;
                }
            }
            corners.clear();
            corners.extend(self.face_halfedges(FaceId(f)));
            let m = corners.len();
            let n = self.face_newell(FaceId(f));
            let p = |h: HalfEdgeId| self.pos[vx(h) as usize];
            let mut best: Option<(usize, bool)> = None;
            for k in 0..m {
                let fan = |i: usize| {
                    [
                        corners[k],
                        corners[(k + i + 1) % m],
                        corners[(k + i + 2) % m],
                    ]
                };
                let free = (2..m - 1).all(|d| {
                    let (a, b) = (vx(corners[k]), vx(corners[(k + d) % m]));
                    count.get(&key(a, b)).copied().unwrap_or(0) == 0
                });
                if !free {
                    continue;
                }
                let facing = (0..m - 2).all(|i| {
                    let [a, b, c] = fan(i).map(p);
                    dot(cross(sub(b, a), sub(c, a)), n) > 0.0
                });
                if best.is_none_or(|b| facing && !b.1) {
                    best = Some((k, facing));
                }
                if facing {
                    break;
                }
            }
            if let Some((k, _)) = best {
                cand.clear();
                cand.extend((0..m - 2).map(|i| {
                    [
                        corners[k],
                        corners[(k + i + 1) % m],
                        corners[(k + i + 2) % m],
                    ]
                }));
                tri[s..e].copy_from_slice(&cand);
                changed = true;
            }
            for t in &tri[s..e] {
                for (x, y) in edges(t) {
                    *count.entry(key(vx(x), vx(y))).or_default() += 1;
                }
            }
        }
        changed.then_some(tri)
    }

    /// Triangulated vertex indices (vertex slots), see [`Mesh::triangulate`].
    pub fn to_triangles(&self) -> Vec<[u32; 3]> {
        self.triangulate()
            .iter()
            .map(|t| t.map(|h| self.he[h.index()].from))
            .collect()
    }

    /// A warning if there are faces that no triangles cover without one lying
    /// reversed over the others, by more than rounding makes: seen from the
    /// front their outline crosses itself, or touches itself and is too large
    /// to be split right.
    #[cfg(feature = "command")]
    pub fn crossed_outlines(&self) -> Option<String> {
        let (mut tris, mut scratch, mut parts) = (Vec::new(), Vec::new(), Vec::new());
        let (mut bad, mut first, mut most_corners) = (0, 0, 0);
        let dot = |a: [f64; 3], b: [f64; 3]| a[0] * b[0] + a[1] * b[1] + a[2] * b[2];
        for f in self.faces() {
            tris.clear();
            self.triangulate_face_into_at(f, &self.pos, &mut tris, &mut scratch);
            if tris.len() < 2 {
                continue;
            }
            let at = |h: HalfEdgeId| self.pos[self.he[h.index()].from as usize];
            let (mut n, mut most, mut sum) = ([0.0; 3], [0.0; 3], 0.0);
            parts.clear();
            for t in &tris {
                let [a, b, c] = t.map(at);
                let d = |p: Point3, k: usize| p[k] as f64 - a[k] as f64;
                let x: [f64; 3] = std::array::from_fn(|k| {
                    let (u, v) = ((k + 1) % 3, (k + 2) % 3);
                    d(b, u) * d(c, v) - d(b, v) * d(c, u)
                });
                n = [n[0] + x[0], n[1] + x[1], n[2] + x[2]];
                sum += dot(x, x).sqrt();
                if dot(x, x) > dot(most, most) {
                    most = x;
                }
                parts.push(x);
            }
            // If they cancel out, as in a bow tie: seen along the largest.
            let mut along = self.face_newell(f);
            if dot(n, n).sqrt() < 1e-4 * sum {
                n = most;
                along = n.map(|x| x as f32);
            }
            let (u, v, sign) = plane_axes(along);
            // By more than rounding makes, and (long thin faces) really.
            let folds = |(t, x): (&[HalfEdgeId; 3], &[f64; 3])| {
                let [a, b, c] = t.map(|h| [at(h)[u], at(h)[v] * sign]);
                dot(*x, n) < -1e-4 * dot(n, n) && turn(a, b, c) < 0.0
            };
            if tris.iter().zip(&parts).any(folds) {
                if bad == 0 {
                    first = f.raw();
                }
                bad += 1;
                most_corners = most_corners.max(tris.len() + 2);
            }
        }
        // (Up to 64 corners every split is tried: m³/6 is less than 16 m².)
        let large = if most_corners > 64 {
            " (or touches itself and has too many corners to split it right)"
        } else {
            ""
        };
        (bad > 0).then(|| {
            format!("{bad} faces have an outline that crosses itself{large}, or are bent so far that they fold (the first: {first}): they cannot be split into triangles without overlap, and booleans may leave holes there")
        })
    }

    /// The triangles of face `f` as [`triangulate`](Self::triangulate)
    /// gives them, appended to `out` (the STL writer for meshes).
    pub(crate) fn triangulate_face_into(
        &self,
        f: FaceId,
        out: &mut Vec<[HalfEdgeId; 3]>,
        scratch: &mut Vec<u32>,
    ) {
        self.triangulate_face_body(f, &self.pos, out, scratch, |_| true);
    }

    /// [`triangulate_face_into`](Self::triangulate_face_into) that stops,
    /// returning false with `out` incomplete, once `spend` (told how many
    /// vertices were looked at since the last call) does.
    pub(crate) fn triangulate_face_within(
        &self,
        f: FaceId,
        out: &mut Vec<[HalfEdgeId; 3]>,
        spend: impl FnMut(usize) -> bool,
    ) -> bool {
        self.triangulate_face_body(f, &self.pos, out, &mut Vec::new(), spend)
    }

    /// [`triangulate_face_into`](Self::triangulate_face_into) with positions
    /// `pos` (one per vertex slot) in place of the mesh's own.
    pub(crate) fn triangulate_face_into_at(
        &self,
        f: FaceId,
        pos: &[Point3],
        out: &mut Vec<[HalfEdgeId; 3]>,
        scratch: &mut Vec<u32>,
    ) {
        self.triangulate_face_body(f, pos, out, scratch, |_| true);
    }

    /// The body of all three, inlined into each, so the plain one stays a
    /// function of its own over the mesh's positions, as on main.
    #[inline(always)]
    fn triangulate_face_body(
        &self,
        f: FaceId,
        pos: &[Point3],
        out: &mut Vec<[HalfEdgeId; 3]>,
        scratch: &mut Vec<u32>,
        mut spend: impl FnMut(usize) -> bool,
    ) -> bool {
        let h0 = self.f_he[f.index()];
        let h1 = self.he[h0 as usize].next;
        let h2 = self.he[h1 as usize].next;
        let h3 = self.he[h2 as usize].next;
        let id = HalfEdgeId;
        if h3 == h0 {
            out.push([id(h0), id(h1), id(h2)]);
            return true;
        }
        let p = |h: u32| pos[self.he[h as usize].from as usize];
        if self.he[h3 as usize].next == h0 {
            let (p0, p1, p2, p3) = (p(h0), p(h1), p(h2), p(h3));
            // `face_newell_at`, the same to the bit, with the corners at hand.
            let (z, d1, d2, d3) = (sub(p0, p0), sub(p1, p0), sub(p2, p0), sub(p3, p0));
            let mut n = [0.0; 3];
            newell_edge(&mut n, z, d1);
            newell_edge(&mut n, d1, d2);
            newell_edge(&mut n, d2, d3);
            newell_edge(&mut n, d3, z);
            let along = |a: Point3, b: Point3, c: Point3| dot(cross(sub(b, a), sub(c, a)), n);
            // The halves of both cuts.
            let (a1, a2) = (along(p0, p1, p2), along(p0, p2, p3));
            let (b1, b2) = (along(p1, p2, p3), along(p1, p3, p0));
            let mut use_a = match (a1 > 0.0 && a2 > 0.0, b1 > 0.0 && b2 > 0.0) {
                (true, false) => true,
                (false, true) => false,
                _ => length(sub(p2, p0)) <= length(sub(p3, p1)),
            };
            let (x, y) = if use_a { (a1, a2) } else { (b1, b2) };
            let thin = THIN * dot(n, n);
            if x <= thin || y <= thin {
                use_a = settle_quad([p0, p1, p2, p3], n, use_a);
            }
            if use_a {
                out.push([id(h0), id(h1), id(h2)]);
                out.push([id(h0), id(h2), id(h3)]);
            } else {
                out.push([id(h1), id(h2), id(h3)]);
                out.push([id(h1), id(h3), id(h0)]);
            }
            return true;
        }
        // n-gon: ear clipping in the plane of the Newell normal.
        scratch.clear();
        scratch.extend(self.face_halfedges(f).map(|h| h.0));
        let n = self.face_newell_at(pos, f);
        let (u, v, sign) = plane_axes(n);
        let start = out.len();
        let p2 = |h: u32| {
            let q = p(h);
            [q[u], q[v] * sign]
        };
        let cross2 = |a: [f32; 2], b: [f32; 2], c: [f32; 2]| {
            (b[0] - a[0]) * (c[1] - a[1]) - (b[1] - a[1]) * (c[0] - a[0])
        };
        // Convex fast path: fan.
        let m = scratch.len();
        let (mut a, mut b) = (p2(scratch[m - 2]), p2(scratch[m - 1]));
        let (first, mut sure) = (p2(scratch[0]), true);
        let convex = scratch.iter().enumerate().all(|(i, &h)| {
            let c = p2(h);
            let left = cross2(a, b, c) >= 0.0;
            sure &= i < 2 || surely_left(first, b, c);
            (a, b) = (b, c);
            left
        });
        if convex {
            for i in 1..m - 1 {
                out.push([id(scratch[0]), id(scratch[i]), id(scratch[i + 1])]);
            }
            if sure {
                return true;
            }
        }
        let mut i = 0usize;
        let mut misses = 0usize;
        while !convex && scratch.len() > 3 {
            let m = scratch.len();
            let (ia, ib, ic) = ((i + m - 1) % m, i % m, (i + 1) % m);
            let (a, b, c) = (p2(scratch[ia]), p2(scratch[ib]), p2(scratch[ic]));
            let mut ear = cross2(a, b, c) > 0.0;
            let mut looked = 1;
            if ear {
                looked = m;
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
                        looked = k + 1;
                        break;
                    }
                }
            }
            if !spend(looked) {
                return false;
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
        if !convex {
            out.push([id(scratch[0]), id(scratch[1]), id(scratch[2])]);
        }
        self.reverse_none(f, &mut out[start..], pos, (u, v, sign), &mut spend)
    }

    /// Splits face `f` again if one of its triangles `out` is reversed, seen
    /// along `axes` ([`plane_axes`]). False once `spend` is.
    #[inline(never)]
    fn reverse_none(
        &self,
        f: FaceId,
        out: &mut [[HalfEdgeId; 3]],
        pos: &[Point3],
        (u, v, sign): (usize, usize, f32),
        spend: &mut dyn FnMut(usize) -> bool,
    ) -> bool {
        let at = |h: HalfEdgeId| {
            let q = pos[self.he[h.index()].from as usize];
            [q[u], q[v] * sign]
        };
        let reversed = |t: &[HalfEdgeId; 3]| turn(at(t[0]), at(t[1]), at(t[2])) < 0.0;
        !out.iter().any(reversed) || self.split_again(f, out, &at, spend)
    }

    /// Replaces the triangles of face `f`, one of which is reversed, by as many
    /// of which none is: not by the old [`Rule`], nor if none are found (the
    /// outline crosses itself, or is too much work). False once `spend`, told
    /// how many vertices were looked at since the last call, is.
    #[cold]
    #[inline(never)]
    fn split_again(
        &self,
        f: FaceId,
        out: &mut [[HalfEdgeId; 3]],
        at: &dyn Fn(HalfEdgeId) -> [f32; 2],
        spend: &mut dyn FnMut(usize) -> bool,
    ) -> bool {
        if Rule::keeps_reversed() {
            return true;
        }
        let corners: Vec<HalfEdgeId> = self.face_halfedges(f).collect();
        let p: Vec<[f32; 2]> = corners.iter().map(|&h| at(h)).collect();
        let mut tris = Vec::with_capacity(p.len() - 2);
        let (mut told, mut paid) = (0, true);
        let most = EXACT_WORK_FACTOR * (p.len() * p.len()) as u64;
        let mut go = |steps: u64| {
            paid = paid && spend((steps - told) as usize);
            told = steps;
            paid && steps < most
        };
        let (steps, done) = split_exact(&p, &mut go, &mut tris);
        paid = paid && spend((steps - told) as usize);
        if done {
            for (o, t) in out.iter_mut().zip(tris) {
                *o = t.map(|i| corners[i as usize]);
            }
        }
        paid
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
