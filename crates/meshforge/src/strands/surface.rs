//! Root sampling on a mesh surface.

use super::{dist2, rand01, StrandsError, SurfaceRoot};
use crate::math::{cross, normalize, sub, Point3, Vec3};
use crate::mesh::Mesh;

/// Where and how many roots to place.
#[derive(Clone, Debug, PartialEq)]
pub struct DistributeOptions {
    /// Exact number of roots (before `min_distance` thinning). Takes
    /// precedence over `density`.
    pub count: Option<u32>,
    /// Roots per square unit of (masked) area; used when `count` is `None`.
    pub density: f32,
    /// Seed.
    pub seed: u32,
    /// Per face slot: may hair grow here (`None`: every face).
    pub face_mask: Option<Vec<bool>>,
    /// Per vertex slot density weight in `[0, 1]` (`None`: 1). A triangle's
    /// share is its area times the mean of its corners' weights.
    pub vertex_weight: Option<Vec<f32>>,
    /// Minimum distance between roots (0: none). Roots closer than this to
    /// an earlier root are dropped, like Blender's Poisson disk mode, so
    /// fewer than `count` may remain.
    pub min_distance: f32,
}

impl Default for DistributeOptions {
    fn default() -> Self {
        DistributeOptions {
            count: None,
            density: 1000.0,
            seed: 0,
            face_mask: None,
            vertex_weight: None,
            min_distance: 0.0,
        }
    }
}

/// A mesh prepared for root sampling: its triangles (from
/// [`Mesh::triangulate`]), their faces, the vertex positions and corner
/// normals: the mesh's corner `normal` layer when it has one, else
/// auto-smooth at 30 degrees (smooth across soft edges, the face normal
/// across hard ones), the same normals `export_glb` writes by default, so
/// hair on a box's face stands straight up and hair on a sphere follows
/// its curve.
#[derive(Clone, Debug)]
pub struct Surface {
    /// Vertex positions (by vertex slot).
    pub positions: Vec<Point3>,
    /// Corner normals of each triangle (same order as `tris`).
    pub tri_normals: Vec<[Vec3; 3]>,
    /// Corners of each face slot: `face_corners[face_start[f]..face_start[f + 1]]`
    /// as `(vertex, normal)`, for normals of roots by face and vertex.
    face_start: Vec<u32>,
    face_corners: Vec<(u32, Vec3)>,
    /// Triangles: vertex ids.
    pub tris: Vec<[u32; 3]>,
    /// Face of each triangle.
    pub tri_face: Vec<u32>,
    /// Shell (mesh island) per face slot (`u32::MAX` for dead faces).
    pub face_shell: Vec<u32>,
}

impl Surface {
    /// Prepares `mesh`.
    pub fn new(mesh: &Mesh) -> Surface {
        use crate::attr::{AttrDomain, NORMAL};
        let cn: Vec<Vec3> = match mesh.attr(AttrDomain::Corner, NORMAL).and_then(|a| a.as_vec3()) {
            Some(l) if l.len() == mesh.halfedge_slots() => l.iter().map(|&n| normalize(n)).collect(),
            _ => crate::ops::corner_normals(mesh, crate::ops::NormalMode::Auto { angle_deg: 30.0 }),
        };
        let ht = mesh.triangulate();
        let mut tris = Vec::with_capacity(ht.len());
        let mut tri_face = Vec::with_capacity(ht.len());
        let mut tri_normals = Vec::with_capacity(ht.len());
        for t in &ht {
            tris.push(t.map(|h| mesh.from_vertex(h).raw()));
            tri_face.push(mesh.face(t[0]).map_or(u32::MAX, |f| f.raw()));
            tri_normals.push(t.map(|h| cn[h.index()]));
        }
        let mut face_start = Vec::with_capacity(mesh.face_slots() + 1);
        let mut face_corners = Vec::with_capacity(mesh.num_halfedges() / 2 + 8);
        for f in 0..mesh.face_slots() {
            face_start.push(face_corners.len() as u32);
            let f = crate::FaceId::new(f as u32);
            if mesh.is_face_alive(f) {
                for h in mesh.face_halfedges(f) {
                    face_corners.push((mesh.from_vertex(h).raw(), cn[h.index()]));
                }
            }
        }
        face_start.push(face_corners.len() as u32);
        Surface {
            positions: mesh.positions().to_vec(),
            tri_normals,
            face_start,
            face_corners,
            tris,
            tri_face,
            face_shell: mesh.shell_ids().0,
        }
    }

    /// Area of triangle `t`.
    #[inline]
    pub fn tri_area(&self, t: usize) -> f32 {
        let [a, b, c] = self.tris[t].map(|v| self.positions[v as usize]);
        0.5 * crate::math::length(cross(sub(b, a), sub(c, a)))
    }

    /// Whether `r` still names live vertices of this surface.
    #[inline]
    pub fn root_valid(&self, r: &SurfaceRoot) -> bool {
        r.verts.iter().all(|&v| (v as usize) < self.positions.len())
    }

    /// Position of a root.
    #[inline]
    pub fn point(&self, r: &SurfaceRoot) -> Point3 {
        r.position(&self.positions)
    }

    /// Corner normal of vertex `v` in face `f` (zero when not found).
    fn corner_normal(&self, f: u32, v: u32) -> Vec3 {
        let f = f as usize;
        if f + 1 >= self.face_start.len() {
            return [0.0; 3];
        }
        let (a, b) = (self.face_start[f] as usize, self.face_start[f + 1] as usize);
        self.face_corners[a..b]
            .iter()
            .find(|c| c.0 == v)
            .map_or([0.0; 3], |c| c.1)
    }

    /// Unit normal at a root: its triangle's corner normals blended by the
    /// barycentric weights (the face normal where they cancel).
    pub fn normal(&self, r: &SurfaceRoot) -> Vec3 {
        let [a, b, c] = r.verts.map(|v| self.corner_normal(r.face, v));
        let [u, v, w] = r.bary;
        let n = normalize(std::array::from_fn(|k| u * a[k] + v * b[k] + w * c[k]));
        if n != [0.0; 3] {
            return n;
        }
        let [p, q, s] = r.verts.map(|v| self.positions[v as usize]);
        normalize(cross(sub(q, p), sub(s, p)))
    }

    /// Mesh island of a root's face.
    #[inline]
    pub fn shell(&self, r: &SurfaceRoot) -> u32 {
        self.face_shell.get(r.face as usize).copied().unwrap_or(u32::MAX)
    }

    /// Sampling weight per triangle (area x mask x mean vertex weight).
    fn tri_weights(&self, o: &DistributeOptions) -> Result<Vec<f64>, StrandsError> {
        if let Some(m) = &o.face_mask {
            if m.len() < self.face_shell.len() {
                return Err(StrandsError::Invalid(format!(
                    "face mask has {} entries, the mesh has {} face slots",
                    m.len(),
                    self.face_shell.len()
                )));
            }
        }
        if let Some(w) = &o.vertex_weight {
            if w.len() < self.positions.len() {
                return Err(StrandsError::Invalid(format!(
                    "vertex weights have {} entries, the mesh has {} vertex slots",
                    w.len(),
                    self.positions.len()
                )));
            }
        }
        Ok(crate::ops::util::collect(self.tris.len(), |t| {
            if let Some(m) = &o.face_mask {
                if !m[self.tri_face[t] as usize] {
                    return 0.0;
                }
            }
            let mut a = self.tri_area(t) as f64;
            if let Some(w) = &o.vertex_weight {
                let s: f32 = self.tris[t]
                    .iter()
                    .map(|&v| {
                        let x = w[v as usize];
                        if x.is_finite() {
                            x.clamp(0.0, 1.0)
                        } else {
                            0.0
                        }
                    })
                    .sum();
                a *= (s / 3.0) as f64;
            }
            if a.is_finite() {
                a
            } else {
                0.0
            }
        }))
    }

    /// The (masked, weighted) area roots are spread over.
    pub fn weighted_area(&self, o: &DistributeOptions) -> Result<f64, StrandsError> {
        Ok(self.tri_weights(o)?.iter().sum())
    }

    /// How many roots `o` asks for (before `min_distance` thinning).
    pub fn root_count(&self, o: &DistributeOptions) -> Result<u64, StrandsError> {
        match o.count {
            Some(c) => Ok(c as u64),
            None => {
                if !(o.density.is_finite() && o.density >= 0.0) {
                    return Err(StrandsError::Invalid(format!(
                        "density must be finite and >= 0, got {}",
                        o.density
                    )));
                }
                Ok((self.weighted_area(o)? * o.density as f64).round().min(u64::MAX as f64) as u64)
            }
        }
    }

    /// Samples roots.
    ///
    /// Stratified: the `n` samples are spread along the cumulative weight
    /// of the triangles with one random shift, so each triangle gets its
    /// expected share rounded up or down (never a Poisson clump), and the
    /// samples inside one triangle follow the R2 low-discrepancy sequence
    /// (Roberts 2018) with a per-triangle random shift. Then roots closer
    /// than `min_distance` to an earlier root are dropped.
    pub fn sample_roots(&self, o: &DistributeOptions) -> Result<Vec<SurfaceRoot>, StrandsError> {
        let w = self.tri_weights(o)?;
        let n = self.root_count(o)?;
        if n > super::MAX_POINTS {
            return Err(StrandsError::Invalid(format!(
                "{n} roots is more than the {} a set may hold",
                super::MAX_POINTS
            )));
        }
        let n = n as usize;
        if n == 0 {
            return Ok(Vec::new());
        }
        let mut cdf = Vec::with_capacity(w.len());
        let mut acc = 0.0f64;
        for x in &w {
            acc += x;
            cdf.push(acc);
        }
        let total = acc;
        if total.is_nan() || total <= 0.0 {
            return Err(StrandsError::EmptySurface);
        }
        let shift = rand01(o.seed, u64::MAX, 1) as f64;
        let nf = n as f64;
        // Triangle of sample i: first t with cdf[t] > (i + shift) / n * total.
        let tri_of: Vec<u32> = crate::ops::util::collect(n, |i| {
            let u = (i as f64 + shift) / nf * total;
            let t = cdf.partition_point(|&c| c <= u);
            // Skip zero-weight triangles at the end (rounding at u ~ total).
            let mut t = t.min(cdf.len() - 1);
            while w[t] <= 0.0 && t > 0 {
                t -= 1;
            }
            t as u32
        });
        const A1: f64 = 0.754_877_666_246_692_8; // 1 / plastic number
        const A2: f64 = 0.569_840_290_998_053_3; // 1 / plastic number^2
        let roots: Vec<SurfaceRoot> = crate::ops::util::collect(n, |i| {
            let t = tri_of[i];
            let first = tri_of.partition_point(|&x| x < t);
            let j = (i - first) as f64;
            let s1 = rand01(o.seed, t as u64, 2) as f64;
            let s2 = rand01(o.seed, t as u64, 3) as f64;
            let mut a = (s1 + j * A1).fract() as f32;
            let mut b = (s2 + j * A2).fract() as f32;
            if a + b > 1.0 {
                a = 1.0 - a;
                b = 1.0 - b;
            }
            let c = (1.0 - a - b).max(0.0);
            SurfaceRoot {
                face: self.tri_face[t as usize],
                verts: self.tris[t as usize],
                bary: [c, a, b],
            }
        });
        if o.min_distance > 0.0 && o.min_distance.is_finite() {
            return Ok(self.thin(roots, o.min_distance));
        }
        Ok(roots)
    }

    /// Drops roots closer than `r` to an earlier kept root (grid hash).
    fn thin(&self, roots: Vec<SurfaceRoot>, r: f32) -> Vec<SurfaceRoot> {
        use std::collections::HashMap;
        let r2 = r * r;
        let cell = |p: Point3| p.map(|x| (x / r).floor() as i64);
        let mut grid: HashMap<[i64; 3], Vec<Point3>, crate::hash::FxBuild> = HashMap::default();
        let mut out = Vec::with_capacity(roots.len());
        for root in roots {
            let p = self.point(&root);
            let c = cell(p);
            let mut near = false;
            'outer: for dx in -1..=1 {
                for dy in -1..=1 {
                    for dz in -1..=1 {
                        if let Some(v) = grid.get(&[c[0].wrapping_add(dx), c[1].wrapping_add(dy), c[2].wrapping_add(dz)]) {
                            if v.iter().any(|&q| dist2(p, q) < r2) {
                                near = true;
                                break 'outer;
                            }
                        }
                    }
                }
            }
            if !near {
                grid.entry(c).or_default().push(p);
                out.push(root);
            }
        }
        out
    }
}

/// Per-strand random length factor in `[1 - random, 1]`.
#[inline]
pub(crate) fn length_factor(seed: u32, i: u64, random: f32) -> f32 {
    1.0 - random * rand01(seed, i, 7)
}
