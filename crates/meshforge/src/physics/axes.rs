//! Rotation axes from geometry, so a joint needs no hand-written
//! coordinates.
//!
//! * [`symmetry_axis`]: a round part's axis. A part with 3-fold or higher
//!   rotational symmetry (a cylinder, a gear, a lathe/revolve part, a
//!   square prism) has an inertia tensor with two equal principal moments;
//!   the axis is the principal axis of the third, distinct moment, through
//!   the centre of mass. When that test is inconclusive (all three moments
//!   equal, e.g. a cylinder whose height is √3 times its radius), the same
//!   test runs on the area-weighted normal tensor `Σ a n nᵀ`, which is
//!   symmetric about the same axis.
//! * [`round_features`]: the cylindrical surfaces of a mesh: shafts and
//!   bosses (convex) and bores and drilled holes (concave). Found from
//!   "ruling" edges: an edge between two faces that bend by 1..50 degrees
//!   and runs along `n1 × n2` lies along a cylinder's axis direction.
//!   Ruling edges are grouped by axis line, convexity and radius; a group
//!   covering at least 180 degrees of turn is a feature, and a least-squares
//!   circle through its edge vertices gives the exact axis and radius.

use super::mass::jacobi_eigen;
use super::{
    add, basis_with_axis, canonical_dir, cross, dot, len, norm, rot, rot_t, scale, sub, Solid, V3,
};
use crate::{FaceId, Mesh};

/// A line: a point on it and a unit direction (canonical sign: its largest
/// component positive).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct AxisLine {
    /// A point on the axis.
    pub point: V3,
    /// Unit direction.
    pub dir: V3,
}

impl AxisLine {
    /// Distance from `p` to the line.
    pub fn distance(&self, p: V3) -> f64 {
        len(cross(sub(p, self.point), self.dir))
    }

    /// Whether `o` is the same line within `angle_cos` (cosine of the
    /// largest angle between them) and `dist`.
    pub fn same_line(&self, o: &AxisLine, angle_cos: f64, dist: f64) -> bool {
        dot(self.dir, o.dir).abs() >= angle_cos
            && self.distance(o.point) <= dist
            && o.distance(self.point) <= dist
    }
}

/// How a symmetry axis was found, or why not.
#[derive(Clone, Debug, PartialEq)]
pub enum SymmetryAxis {
    /// Found. `source`: `inertia` or `normals`; `ratio`: the distinct
    /// moment over the equal pair (1 = no distinction).
    Axis {
        /// The axis through the centre of mass (or area centroid).
        line: AxisLine,
        /// `inertia` or `normals`.
        source: &'static str,
        /// The distinct moment over the equal pair.
        ratio: f64,
    },
    /// All three moments equal (sphere- or cube-like): any axis would do.
    Isotropic,
    /// All three moments differ: the part is not round.
    NotRound {
        /// Principal moments.
        moments: V3,
    },
}

/// Second moment about the centroid and the centroid itself: volume-based
/// for a closed mesh, area-based (a thin shell) otherwise.
fn second_moment(s: &Solid, closed: bool) -> Option<(V3, [V3; 3])> {
    if closed {
        if let Some((v, g, c)) = super::mass::moments(s) {
            if v > 0.0 {
                return Some((g, c));
            }
        }
    }
    // Shell: ∫ x xᵀ dA over triangles = A/12 (Σ v vᵀ + s sᵀ).
    let (lo, hi) = s.bounds()?;
    let o = super::mid(lo, hi);
    let mut area = 0.0;
    let mut first = [0.0; 3];
    let mut c = [[0.0; 3]; 3];
    for t in &s.tris {
        let [a, b, cc] = t.map(|i| sub(s.pos[i as usize], o));
        let ar = 0.5 * len(cross(sub(b, a), sub(cc, a)));
        let sm = add(add(a, b), cc);
        area += ar;
        first = add(first, scale(sm, ar / 3.0));
        for i in 0..3 {
            for j in 0..3 {
                c[i][j] += ar / 12.0 * (a[i] * a[j] + b[i] * b[j] + cc[i] * cc[j] + sm[i] * sm[j]);
            }
        }
    }
    if !(area > 0.0) {
        return None;
    }
    let g = scale(first, 1.0 / area);
    for i in 0..3 {
        for j in 0..3 {
            c[i][j] -= area * g[i] * g[j];
        }
    }
    Some((add(o, g), c))
}

/// Relative tolerance for "equal" principal moments, and the smallest
/// relative gap for "distinct".
const EQ_TOL: f64 = 2e-4;
const GAP_TOL: f64 = 0.02;

/// The odd one out of three values: `Ok((index, ratio))` when two are
/// equal (within `EQ_TOL`) and the third differs from them (by more than
/// `GAP_TOL`); `Err(true)` when two are equal but the third is too close to
/// tell (inconclusive), `Err(false)` when no two are equal (not round).
fn odd_one(e: V3) -> Result<(usize, f64), bool> {
    let m = e[0]
        .abs()
        .max(e[1].abs())
        .max(e[2].abs())
        .max(f64::MIN_POSITIVE);
    let eq = |a: f64, b: f64| (a - b).abs() <= EQ_TOL * m;
    let gap = |a: f64, b: f64| (a - b).abs() > GAP_TOL * m;
    let mut pair = false;
    for k in 0..3 {
        let (i, j) = ((k + 1) % 3, (k + 2) % 3);
        if eq(e[i], e[j]) {
            pair = true;
            if gap(e[k], e[i]) && gap(e[k], e[j]) {
                let p = 0.5 * (e[i] + e[j]);
                return Ok((k, if p != 0.0 { e[k] / p } else { 0.0 }));
            }
        }
    }
    Err(pair)
}

/// The symmetry axis of a round part (see the module docs).
pub fn symmetry_axis(m: &Mesh) -> SymmetryAxis {
    let s = Solid::from_mesh(m);
    let closed = m.boundary_loops().is_empty();
    let Some((g, c)) = second_moment(&s, closed) else {
        return SymmetryAxis::NotRound { moments: [0.0; 3] };
    };
    let (e, v) = jacobi_eigen(c);
    match odd_one(e) {
        Ok((k, _)) => {
            // Report the ratio of the moments of inertia (tr C - e).
            let tr = e[0] + e[1] + e[2];
            let (i, j) = ((k + 1) % 3, (k + 2) % 3);
            let pair = tr - 0.5 * (e[i] + e[j]);
            let ratio = if pair != 0.0 { (tr - e[k]) / pair } else { 0.0 };
            return SymmetryAxis::Axis {
                line: AxisLine {
                    point: g,
                    dir: canonical_dir(v[k]),
                },
                source: "inertia",
                ratio: (ratio * 1e6).round() / 1e6,
            };
        }
        Err(false) => {
            // Moments of the second-moment tensor C, reported as inertia.
            let tr = e[0] + e[1] + e[2];
            return SymmetryAxis::NotRound {
                moments: [tr - e[0], tr - e[1], tr - e[2]],
            };
        }
        Err(true) => {}
    }
    // Isotropic inertia: try the normal tensor.
    let mut nt = [[0.0; 3]; 3];
    for f in m.faces() {
        let (n, a) = face_normal_area(m, f);
        for i in 0..3 {
            for j in 0..3 {
                nt[i][j] += a * n[i] * n[j];
            }
        }
    }
    let (e2, v2) = jacobi_eigen(nt);
    match odd_one(e2) {
        Ok((k, ratio)) => SymmetryAxis::Axis {
            line: AxisLine {
                point: g,
                dir: canonical_dir(v2[k]),
            },
            source: "normals",
            ratio: (ratio * 1e6).round() / 1e6,
        },
        Err(_) => SymmetryAxis::Isotropic,
    }
}

/// Unit normal (Newell, f64) and area of a face.
fn face_normal_area(m: &Mesh, f: FaceId) -> (V3, f64) {
    let p = m.positions();
    let vs: Vec<V3> = m
        .face_vertices(f)
        .map(|v| p[v.index()].map(f64::from))
        .collect();
    let mut n = [0.0; 3];
    for i in 0..vs.len() {
        let (a, b) = (vs[i], vs[(i + 1) % vs.len()]);
        n[0] += (a[1] - b[1]) * (a[2] + b[2]);
        n[1] += (a[2] - b[2]) * (a[0] + b[0]);
        n[2] += (a[0] - b[0]) * (a[1] + b[1]);
    }
    let l = len(n);
    (norm(n), 0.5 * l)
}

fn face_centroid(m: &Mesh, f: FaceId) -> V3 {
    let p = m.positions();
    let mut c = [0.0; 3];
    let mut k = 0.0;
    for v in m.face_vertices(f) {
        c = add(c, p[v.index()].map(f64::from));
        k += 1.0;
    }
    scale(c, 1.0 / k)
}

/// A cylindrical surface of a mesh.
#[derive(Clone, Debug, PartialEq)]
pub struct RoundFeature {
    /// Axis line; `point` is the middle of the surface along the axis.
    pub axis: AxisLine,
    /// Radius.
    pub radius: f64,
    /// Extent along the axis.
    pub length: f64,
    /// True for a bore or hole (normals face the axis), false for a shaft.
    pub hole: bool,
    /// Degrees of turn the surface covers (360 = a full ring).
    pub coverage_deg: f64,
    /// Faces of the surface (face slots).
    pub faces: Vec<u32>,
}

struct Ruling {
    dir: V3,
    approx_point: V3,
    approx_r: f64,
    concave: bool,
    angle: f64,
    ends: [V3; 2],
    faces: [u32; 2],
}

/// Least-squares circle through 2D points (Kåsa): centre and radius, and
/// the RMS radial residual.
fn fit_circle(pts: &[[f64; 2]]) -> Option<([f64; 2], f64, f64)> {
    if pts.len() < 3 {
        return None;
    }
    // Centre the data for conditioning.
    let n = pts.len() as f64;
    let mx = pts.iter().map(|p| p[0]).sum::<f64>() / n;
    let my = pts.iter().map(|p| p[1]).sum::<f64>() / n;
    // Solve [Σxx Σxy Σx; Σxy Σyy Σy; Σx Σy n] [a b c] = [Σx z; Σy z; Σz],
    // z = x² + y², circle: x² + y² = a x + b y + c.
    let mut m = [[0.0; 3]; 3];
    let mut r = [0.0; 3];
    for p in pts {
        let (x, y) = (p[0] - mx, p[1] - my);
        let z = x * x + y * y;
        let row = [x, y, 1.0];
        for i in 0..3 {
            for j in 0..3 {
                m[i][j] += row[i] * row[j];
            }
            r[i] += row[i] * z;
        }
    }
    let det = super::det3(m[0], m[1], m[2]);
    if det.abs() < 1e-300 {
        return None;
    }
    // Cramer's rule (3x3, symmetric).
    let col = |k: usize| -> f64 {
        let mut mm = m;
        for i in 0..3 {
            mm[i][k] = r[i];
        }
        super::det3(mm[0], mm[1], mm[2]) / det
    };
    let (a, b, c) = (col(0), col(1), col(2));
    let cx = a / 2.0;
    let cy = b / 2.0;
    let rad2 = c + cx * cx + cy * cy;
    if !(rad2 > 0.0) {
        return None;
    }
    let rad = rad2.sqrt();
    let mut res = 0.0;
    for p in pts {
        let d = ((p[0] - mx - cx).powi(2) + (p[1] - my - cy).powi(2)).sqrt() - rad;
        res += d * d;
    }
    Some(([cx + mx, cy + my], rad, (res / n).sqrt()))
}

/// The cylindrical surfaces of `m` (see the module docs), largest coverage
/// first (ties: larger radius, then mesh order).
pub fn round_features(m: &Mesh) -> Vec<RoundFeature> {
    let p = m.positions();
    let nf = m.face_slots();
    let mut fn_: Vec<(V3, f64)> = vec![([0.0; 3], 0.0); nf];
    let mut fc: Vec<V3> = vec![[0.0; 3]; nf];
    for f in m.faces() {
        fn_[f.index()] = face_normal_area(m, f);
        fc[f.index()] = face_centroid(m, f);
    }
    // Flat patches: faces joined across edges where they bend less than
    // 0.5 degrees (a cylinder facet a boolean split into fan triangles is
    // one patch). A ruling edge's facet width is its patch's.
    let mut parent: Vec<u32> = (0..nf as u32).collect();
    fn root(p: &mut [u32], mut x: u32) -> u32 {
        while p[x as usize] != x {
            p[x as usize] = p[p[x as usize] as usize];
            x = p[x as usize];
        }
        x
    }
    let flat_cos = libm::cos(0.5f64.to_radians());
    for e in m.edges() {
        let h = e.halfedge(0);
        let (Some(f), Some(g)) = (m.face(h), m.face(m.twin(h))) else {
            continue;
        };
        if dot(fn_[f.index()].0, fn_[g.index()].0) >= flat_cos {
            let (a, b) = (root(&mut parent, f.raw()), root(&mut parent, g.raw()));
            if a != b {
                parent[a.max(b) as usize] = a.min(b);
            }
        }
    }
    let patch_of: Vec<u32> = (0..nf as u32).map(|f| root(&mut parent, f)).collect();
    let mut patch_verts: crate::hash::FxHashMap<u32, Vec<u32>> = Default::default();
    for f in m.faces() {
        let list = patch_verts.entry(patch_of[f.index()]).or_default();
        if list.len() <= 512 {
            list.extend(m.face_vertices(f).map(|v| v.raw()));
        }
    }
    let lo_ang = 1.0f64.to_radians();
    let hi_ang = 50.0f64.to_radians();
    let mut rulings: Vec<Ruling> = Vec::new();
    for e in m.edges() {
        let h = e.halfedge(0);
        let (Some(f), Some(g)) = (m.face(h), m.face(m.twin(h))) else {
            continue;
        };
        let (nf_, ng) = (fn_[f.index()].0, fn_[g.index()].0);
        if fn_[f.index()].1 <= 0.0 || fn_[g.index()].1 <= 0.0 {
            continue;
        }
        let c = dot(nf_, ng).clamp(-1.0, 1.0);
        let ang = c.acos_approx();
        if !(ang > lo_ang && ang < hi_ang) {
            continue;
        }
        let (a, b) = m.edge_vertices(e);
        let (pa, pb) = (p[a.index()].map(f64::from), p[b.index()].map(f64::from));
        let ed = norm(sub(pb, pa));
        let ax = norm(cross(nf_, ng));
        if dot(ed, ax).abs() < 0.99 {
            continue;
        }
        let (qf, qg) = (fc[f.index()], fc[g.index()]);
        // Convex when the normals diverge along the way from f to g.
        let concave = dot(sub(ng, nf_), sub(qg, qf)) < 0.0;
        // Approximate axis point, exact for a regular polygonal cylinder:
        // in the cross-section the edge is a vertex of the polygon, the
        // normals' bisector is radial there, and each face's width w (its
        // farthest vertex from the edge line) gives r = w / (2 sin(θ/2)).
        let dir = canonical_dir(ax);
        let midp = super::mid(pa, pb);
        let width = |face: crate::FaceId| -> f64 {
            patch_verts[&patch_of[face.index()]]
                .iter()
                .map(|&v| {
                    let q = p[v as usize].map(f64::from);
                    len(cross(sub(q, midp), dir))
                })
                .fold(0.0, f64::max)
        };
        let w = 0.5 * (width(f) + width(g));
        let half_sin = (0.5 * (1.0 - c)).max(0.0).sqrt();
        if !(half_sin > 0.0) {
            continue;
        }
        let r = w / (2.0 * half_sin);
        let bis = add(nf_, ng);
        let bis = norm(sub(bis, scale(dir, dot(bis, dir))));
        let approx = if concave {
            add(midp, scale(bis, r))
        } else {
            sub(midp, scale(bis, r))
        };
        if !(r > 0.0) || !r.is_finite() {
            continue;
        }
        rulings.push(Ruling {
            dir,
            approx_point: approx,
            approx_r: r,
            concave,
            angle: ang,
            ends: [pa, pb],
            faces: [f.raw(), g.raw()],
        });
    }
    // Greedy grouping in edge order.
    struct Group {
        dir: V3,
        point: V3,
        r: f64,
        concave: bool,
        members: Vec<usize>,
    }
    let mut groups: Vec<Group> = Vec::new();
    let cos3 = 3.0f64.to_radians().cos_approx();
    for (i, ru) in rulings.iter().enumerate() {
        let line = AxisLine {
            point: ru.approx_point,
            dir: ru.dir,
        };
        let hit = groups.iter_mut().find(|g| {
            g.concave == ru.concave
                && (g.r - ru.approx_r).abs() <= 0.15 * g.r
                && line.same_line(
                    &AxisLine {
                        point: g.point,
                        dir: g.dir,
                    },
                    cos3,
                    0.15 * g.r,
                )
        });
        match hit {
            Some(g) => g.members.push(i),
            None => groups.push(Group {
                dir: ru.dir,
                point: ru.approx_point,
                r: ru.approx_r,
                concave: ru.concave,
                members: vec![i],
            }),
        }
    }
    let mut out = Vec::new();
    for g in &groups {
        let cover: f64 = g.members.iter().map(|&i| rulings[i].angle).sum();
        if cover.to_degrees() < 180.0 {
            continue;
        }
        // Exact axis: mean direction, then a circle through the edge ends.
        let mut d = [0.0; 3];
        for &i in &g.members {
            let r = rulings[i].dir;
            d = add(
                d,
                if dot(r, g.dir) < 0.0 {
                    scale(r, -1.0)
                } else {
                    r
                },
            );
        }
        let d = canonical_dir(norm(d));
        let basis = basis_with_axis(d, 1);
        let mut pts2 = Vec::new();
        let mut tmin = f64::INFINITY;
        let mut tmax = f64::NEG_INFINITY;
        let mut seen: Vec<[u64; 3]> = Vec::new();
        for &i in &g.members {
            for q in rulings[i].ends {
                let key = q.map(f64::to_bits);
                if seen.contains(&key) {
                    continue;
                }
                seen.push(key);
                let l = rot_t(&basis, q);
                pts2.push([l[0], l[2]]);
                tmin = tmin.min(l[1]);
                tmax = tmax.max(l[1]);
            }
        }
        let Some((c2, r, res)) = fit_circle(&pts2) else {
            continue;
        };
        if res > 0.02 * r {
            continue;
        }
        let point = rot(&basis, [c2[0], 0.5 * (tmin + tmax), c2[1]]);
        let mut faces: Vec<u32> = g.members.iter().flat_map(|&i| rulings[i].faces).collect();
        faces.sort_unstable();
        faces.dedup();
        out.push(RoundFeature {
            axis: AxisLine { point, dir: d },
            radius: r,
            length: tmax - tmin,
            hole: g.concave,
            coverage_deg: cover.to_degrees().min(360.0),
            faces,
        });
    }
    out.sort_by(|a, b| {
        b.coverage_deg
            .total_cmp(&a.coverage_deg)
            .then(b.radius.total_cmp(&a.radius))
    });
    out
}

/// `acos` and `cos` without the platform libm (whose last bits differ
/// between native and wasm32): via `libm`, which is portable.
trait Portable {
    fn acos_approx(self) -> f64;
    fn cos_approx(self) -> f64;
}
impl Portable for f64 {
    fn acos_approx(self) -> f64 {
        libm::acos(self)
    }
    fn cos_approx(self) -> f64 {
        libm::cos(self)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cylinder_axis_both_ways() {
        let mut m = Mesh::cylinder(0.5, 0.2, 32, true);
        // Rotate so the axis is +Z and move it.
        for p in m.positions_mut() {
            *p = [p[0] + 1.0, -p[2] + 2.0, p[1] + 3.0];
        }
        let SymmetryAxis::Axis { line, source, .. } = symmetry_axis(&m) else {
            panic!("{:?}", symmetry_axis(&m))
        };
        assert_eq!(source, "inertia");
        assert!((line.dir[2] - 1.0).abs() < 1e-9, "{line:?}");
        assert!(line.distance([1.0, 2.0, 3.0]) < 1e-6);
        let f = round_features(&m);
        assert_eq!(f.len(), 1, "{f:?}");
        assert!(!f[0].hole);
        assert!((f[0].radius - 0.5).abs() < 1e-6);
        assert!((f[0].axis.dir[2] - 1.0).abs() < 1e-9);
        assert!(f[0].axis.distance([1.0, 2.0, 3.0]) < 1e-6);
        assert!((f[0].coverage_deg - 360.0).abs() < 1e-6);
    }

    #[test]
    fn isotropic_cylinder_falls_back_to_normals() {
        // h = sqrt(3) r: all three moments of inertia are equal.
        let m = Mesh::cylinder(1.0, 3.0f32.sqrt(), 64, true);
        match symmetry_axis(&m) {
            SymmetryAxis::Axis { line, source, .. } => {
                assert_eq!(source, "normals");
                assert!((line.dir[1] - 1.0).abs() < 1e-6);
            }
            o => panic!("{o:?}"),
        }
        assert_eq!(symmetry_axis(&Mesh::cube(1.0)), SymmetryAxis::Isotropic);
    }

    #[test]
    fn box_is_not_round() {
        let mut m = Mesh::cube(1.0);
        for p in m.positions_mut() {
            *p = [p[0] * 1.0, p[1] * 2.0, p[2] * 3.0];
        }
        assert!(matches!(symmetry_axis(&m), SymmetryAxis::NotRound { .. }));
        assert!(round_features(&m).is_empty());
    }
}
