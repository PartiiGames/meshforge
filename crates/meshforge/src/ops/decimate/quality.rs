//! Quality metrics for a simplified mesh against its source (or any two
//! meshes that describe the same surface).
//!
//! All distances are relative to the reference bounding-box diagonal.
//!
//! * **Surface distance.** Two-sided Hausdorff distance, mean and RMS,
//!   estimated from samples: every vertex plus `samples` area-uniform random
//!   points (deterministic) on each mesh, measured to the closest point on the
//!   other mesh ([`Bvh::closest_point_f64`]).
//! * **Normal deviation.** Angle between the simplified face normal at each
//!   area sample and the reference face normal at its closest point (mean,
//!   95th percentile, max). Vertex samples are left out: a vertex lies on
//!   every face around it, so its "closest face" is an arbitrary one of them.
//! * **Flipped faces.** Simplified triangles whose normal points away (dot < 0)
//!   from the reference face nearest to their centroid. Thin features (e.g.
//!   fingers) can produce a few false positives for any simplifier.
//! * **UV stretch.** Sander et al. 2001 L2 texture stretch of the first UV
//!   set, normalised so 1 = no stretch beyond a global scale. Triangles with
//!   a (near-)zero UV area are counted separately (`uv_degenerate`).
//! * **Boundary / seam preservation.** Total length of boundary and UV-seam
//!   edges (UVs differ across the edge at both ends), and the largest distance from a simplified boundary (seam) vertex to
//!   the reference boundary (seam) polyline.
//! * **Weight error.** For skinned meshes: at each simplified vertex, half the
//!   L1 difference between its weights and the reference weights interpolated
//!   at the closest reference point (0 = identical, 1 = disjoint).

use crate::attr::AttrDomain;
use crate::math::{cross, dot, length, sub, Point3, Vec3};
use crate::weights::bvh::Bvh;
use crate::{HalfEdgeId, Mesh};

/// Options for [`compare`].
#[derive(Clone, Copy, Debug)]
pub struct QualityOptions {
    /// Random surface samples per mesh, in addition to the vertices.
    pub samples: usize,
    /// Seed of the sample generator.
    pub seed: u64,
}

impl Default for QualityOptions {
    fn default() -> Self {
        QualityOptions {
            samples: 100_000,
            seed: 0x5eed,
        }
    }
}

/// Result of [`compare`]. Distances are relative to the reference diagonal.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct QualityReport {
    /// Reference triangle count (after triangulation).
    pub triangles_reference: usize,
    /// Simplified triangle count.
    pub triangles_simplified: usize,
    /// Two-sided Hausdorff distance (max of both directions).
    pub hausdorff: f32,
    /// Max distance from reference samples to the simplified mesh.
    pub hausdorff_ref_to_simplified: f32,
    /// Max distance from simplified samples to the reference.
    pub hausdorff_simplified_to_ref: f32,
    /// Mean distance over the samples of both directions.
    pub mean: f32,
    /// Root-mean-square distance over the samples of both directions.
    pub rms: f32,
    /// Mean normal deviation in degrees.
    pub normal_dev_mean_deg: f32,
    /// 95th-percentile normal deviation in degrees.
    pub normal_dev_p95_deg: f32,
    /// Largest normal deviation in degrees over the samples.
    pub normal_dev_max_deg: f32,
    /// Simplified triangles facing away from the reference.
    pub flipped_faces: usize,
    /// L2 stretch of the first UV set of the reference (`None`: no UVs).
    pub uv_stretch_reference: Option<f32>,
    /// L2 stretch of the first UV set of the simplified mesh.
    pub uv_stretch_simplified: Option<f32>,
    /// UV-degenerate triangles (reference, simplified), left out of the stretch.
    pub uv_degenerate: (usize, usize),
    /// Boundary length (reference, simplified), in mesh units.
    pub boundary_length: (f32, f32),
    /// Largest distance of a simplified boundary vertex to the reference boundary.
    pub boundary_max_dev: f32,
    /// UV seam length (reference, simplified), in mesh units.
    pub seam_length: (f32, f32),
    /// Largest distance of a simplified seam vertex to the reference seams.
    pub seam_max_dev: f32,
    /// Mean skin weight error (`None`: one of the meshes has no weights).
    pub weight_error_mean: Option<f32>,
    /// Max skin weight error.
    pub weight_error_max: Option<f32>,
}

struct Rng(u64);
impl Rng {
    fn next(&mut self) -> f64 {
        // splitmix64
        self.0 = self.0.wrapping_add(0x9e37_79b9_7f4a_7c15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        z ^= z >> 31;
        (z >> 11) as f64 / (1u64 << 53) as f64
    }
}

struct Tris {
    corners: Vec<[HalfEdgeId; 3]>,
    idx: Vec<[u32; 3]>,
    bvh: Bvh,
}

fn tris(m: &Mesh) -> Tris {
    let corners = m.triangulate();
    let idx: Vec<[u32; 3]> = corners
        .iter()
        .map(|t| t.map(|h| m.from_vertex(h).raw()))
        .collect();
    let bvh = Bvh::new(m.positions(), &idx);
    Tris { corners, idx, bvh }
}

fn tri_normal(m: &Mesh, t: [u32; 3]) -> Vec3 {
    let p = t.map(|v| m.positions()[v as usize]);
    cross(sub(p[1], p[0]), sub(p[2], p[0]))
}

/// Vertices plus `n` area-uniform points: `(point, triangle)`.
fn samples(m: &Mesh, t: &Tris, n: usize, rng: &mut Rng) -> Vec<(Point3, u32)> {
    let mut out = Vec::with_capacity(n + m.num_vertices());
    let mut seen = vec![false; m.vertex_slots()];
    for (i, tri) in t.idx.iter().enumerate() {
        for &v in tri {
            if !seen[v as usize] {
                seen[v as usize] = true;
                out.push((m.positions()[v as usize], i as u32));
            }
        }
    }
    let mut cdf = Vec::with_capacity(t.idx.len());
    let mut acc = 0f64;
    for tri in &t.idx {
        acc += 0.5 * length(tri_normal(m, *tri)) as f64;
        cdf.push(acc);
    }
    if acc <= 0.0 {
        return out;
    }
    for _ in 0..n {
        let r = rng.next() * acc;
        let i = cdf.partition_point(|&c| c < r).min(cdf.len() - 1);
        let (mut a, mut b) = (rng.next(), rng.next());
        if a + b > 1.0 {
            a = 1.0 - a;
            b = 1.0 - b;
        }
        let p = t.idx[i].map(|v| m.positions()[v as usize]);
        let q = std::array::from_fn(|k| {
            (p[0][k] as f64 + a * (p[1][k] - p[0][k]) as f64 + b * (p[2][k] - p[0][k]) as f64)
                as f32
        });
        out.push((q, i as u32));
    }
    out
}

/// Number of vertex samples [`samples`] puts first.
fn simplified_vertex_samples(m: &Mesh, t: &Tris) -> usize {
    let mut seen = vec![false; m.vertex_slots()];
    let mut n = 0;
    for tri in &t.idx {
        for &v in tri {
            if !std::mem::replace(&mut seen[v as usize], true) {
                n += 1;
            }
        }
    }
    n
}

fn angle_deg(a: Vec3, b: Vec3) -> f32 {
    let l = length(a) * length(b);
    if l <= 0.0 {
        return 0.0;
    }
    (dot(a, b) / l).clamp(-1.0, 1.0).acos().to_degrees()
}

/// Edges `(a, b)` of boundary half-edges and of UV seams.
fn special_edges(m: &Mesh) -> (Vec<[Point3; 2]>, Vec<[Point3; 2]>) {
    let mut boundary = Vec::new();
    let mut seam = Vec::new();
    let uv = m
        .attr_names(AttrDomain::Corner)
        .find(|n| n.starts_with("uv"))
        .and_then(|n| m.attr(AttrDomain::Corner, n))
        .and_then(|a| a.as_vec2());
    for e in m.edges() {
        let h = e.halfedge(0);
        let t = h.twin();
        let seg = [
            m.positions()[m.from_vertex(h).index()],
            m.positions()[m.to_vertex(h).index()],
        ];
        if m.is_boundary_halfedge(h) || m.is_boundary_halfedge(t) {
            boundary.push(seg);
        } else if let Some(uv) = uv {
            // Corner of `from(h)` in face(h) is h; in face(t) it is next(t).
            let a_differs = uv[h.index()] != uv[m.next(t).index()];
            let b_differs = uv[m.next(h).index()] != uv[t.index()];
            // Both ends cut: a seam along the edge (one end only, e.g. a
            // UV-sphere pole, is a point singularity, not a seam).
            if a_differs && b_differs {
                seam.push(seg);
            }
        }
    }
    (boundary, seam)
}

fn seg_dist2(p: Point3, s: &[Point3; 2]) -> f32 {
    let d = sub(s[1], s[0]);
    let l2 = dot(d, d);
    let t = if l2 > 0.0 {
        (dot(sub(p, s[0]), d) / l2).clamp(0.0, 1.0)
    } else {
        0.0
    };
    let q = [s[0][0] + d[0] * t, s[0][1] + d[1] * t, s[0][2] + d[2] * t];
    let e = sub(p, q);
    dot(e, e)
}

/// Max over the endpoints of `segs` of the distance to the polyline `to`.
fn polyline_dev(segs: &[[Point3; 2]], to: &[[Point3; 2]]) -> f32 {
    if segs.is_empty() {
        return 0.0;
    }
    if to.is_empty() {
        return f32::INFINITY;
    }
    // Subsample the queries to keep this quadratic check bounded.
    let step = ((segs.len() as f64 * to.len() as f64) / 4e7)
        .ceil()
        .max(1.0) as usize;
    let mut worst = 0f32;
    for s in segs.iter().step_by(step) {
        for p in s {
            let d = to
                .iter()
                .map(|x| seg_dist2(*p, x))
                .fold(f32::INFINITY, f32::min);
            worst = worst.max(d);
        }
    }
    worst.sqrt()
}

fn seg_len(s: &[[Point3; 2]]) -> f32 {
    s.iter().map(|x| length(sub(x[1], x[0]))).sum()
}

/// UV triangles smaller than this (in UV units², about a twentieth of a
/// texel at 4k) are degenerate: their stretch is unbounded, so they are
/// counted instead of averaged.
const UV_DEGENERATE: f64 = 3e-9;

/// Sander et al. 2001 L2 stretch of the first UV set, normalised, and the
/// number of UV-degenerate triangles.
fn uv_stretch(m: &Mesh, t: &Tris) -> Option<(f32, usize)> {
    let name = m
        .attr_names(AttrDomain::Corner)
        .find(|n| n.starts_with("uv"))?;
    let uv = m.attr(AttrDomain::Corner, name)?.as_vec2()?;
    let (mut num, mut a3, mut auv) = (0f64, 0f64, 0f64);
    let mut degenerate = 0;
    for (c, idx) in t.corners.iter().zip(&t.idx) {
        let q = idx.map(|v| m.positions()[v as usize]);
        let st = c.map(|h| uv[h.index()]);
        let (s1, t1, s2, t2, s3, t3) = (st[0][0], st[0][1], st[1][0], st[1][1], st[2][0], st[2][1]);
        let a = ((s2 - s1) * (t3 - t1) - (s3 - s1) * (t2 - t1)) as f64 / 2.0;
        let area3 = 0.5 * length(tri_normal(m, *idx)) as f64;
        if area3 <= 0.0 {
            continue;
        }
        if a.abs() < UV_DEGENERATE {
            degenerate += 1;
            continue;
        }
        let ss: [f64; 3] = std::array::from_fn(|k| {
            (q[0][k] as f64 * (t2 - t3) as f64
                + q[1][k] as f64 * (t3 - t1) as f64
                + q[2][k] as f64 * (t1 - t2) as f64)
                / (2.0 * a)
        });
        let sv: [f64; 3] = std::array::from_fn(|k| {
            (q[0][k] as f64 * (s3 - s2) as f64
                + q[1][k] as f64 * (s1 - s3) as f64
                + q[2][k] as f64 * (s2 - s1) as f64)
                / (2.0 * a)
        });
        let aa: f64 = ss.iter().map(|x| x * x).sum();
        let cc: f64 = sv.iter().map(|x| x * x).sum();
        num += (aa + cc) / 2.0 * area3;
        a3 += area3;
        auv += a.abs();
    }
    if a3 <= 0.0 || auv <= 0.0 {
        return None;
    }
    Some((((num / a3).sqrt() * (auv / a3).sqrt()) as f32, degenerate))
}

/// Compares `simplified` against `reference`. See the [module docs](self).
pub fn compare(reference: &Mesh, simplified: &Mesh, opts: &QualityOptions) -> QualityReport {
    let tr = tris(reference);
    let ts = tris(simplified);
    let mut rep = QualityReport {
        triangles_reference: tr.idx.len(),
        triangles_simplified: ts.idx.len(),
        ..Default::default()
    };
    let diag = reference
        .bounding_box()
        .map(|b| length(b.size()))
        .filter(|d| *d > 0.0)
        .unwrap_or(1.0);
    let mut rng = Rng(opts.seed);
    let sr = samples(reference, &tr, opts.samples, &mut rng);
    let ss = samples(simplified, &ts, opts.samples, &mut rng);

    let (mut sum, mut sum2, mut n) = (0f64, 0f64, 0usize);
    let mut fwd = 0f32;
    for (p, _) in &sr {
        if let Some(h) = ts.bvh.closest_point_f64(*p, f32::INFINITY) {
            let d = h.dist2.sqrt();
            fwd = fwd.max(d);
            sum += d as f64;
            sum2 += (d * d) as f64;
            n += 1;
        }
    }
    let mut bwd = 0f32;
    let mut angles = Vec::with_capacity(ss.len());
    let first_area_sample = simplified_vertex_samples(simplified, &ts);
    for (k, (p, t)) in ss.iter().enumerate() {
        if let Some(h) = tr.bvh.closest_point_f64(*p, f32::INFINITY) {
            let d = h.dist2.sqrt();
            bwd = bwd.max(d);
            sum += d as f64;
            sum2 += (d * d) as f64;
            n += 1;
            if k < first_area_sample {
                continue;
            }
            angles.push(angle_deg(
                tri_normal(simplified, ts.idx[*t as usize]),
                tri_normal(reference, tr.idx[h.tri as usize]),
            ));
        }
    }
    rep.hausdorff_ref_to_simplified = fwd / diag;
    rep.hausdorff_simplified_to_ref = bwd / diag;
    rep.hausdorff = fwd.max(bwd) / diag;
    if n > 0 {
        rep.mean = (sum / n as f64) as f32 / diag;
        rep.rms = (sum2 / n as f64).sqrt() as f32 / diag;
    }
    if !angles.is_empty() {
        rep.normal_dev_mean_deg =
            angles.iter().map(|&a| a as f64).sum::<f64>() as f32 / angles.len() as f32;
        angles.sort_by(|a, b| a.total_cmp(b));
        rep.normal_dev_p95_deg = angles[(angles.len() * 95 / 100).min(angles.len() - 1)];
        rep.normal_dev_max_deg = angles[angles.len() - 1];
    }

    for idx in &ts.idx {
        let p = idx.map(|v| simplified.positions()[v as usize]);
        let c = std::array::from_fn(|k| (p[0][k] + p[1][k] + p[2][k]) / 3.0);
        if let Some(h) = tr.bvh.closest_point_f64(c, f32::INFINITY) {
            let ns = tri_normal(simplified, *idx);
            let nr = tri_normal(reference, tr.idx[h.tri as usize]);
            if dot(ns, nr) < 0.0 {
                rep.flipped_faces += 1;
            }
        }
    }

    let (a, b) = (uv_stretch(reference, &tr), uv_stretch(simplified, &ts));
    rep.uv_stretch_reference = a.map(|x| x.0);
    rep.uv_stretch_simplified = b.map(|x| x.0);
    rep.uv_degenerate = (a.map_or(0, |x| x.1), b.map_or(0, |x| x.1));

    let (br, sr_) = special_edges(reference);
    let (bs, ss_) = special_edges(simplified);
    rep.boundary_length = (seg_len(&br), seg_len(&bs));
    rep.boundary_max_dev = polyline_dev(&bs, &br) / diag;
    rep.seam_length = (seg_len(&sr_), seg_len(&ss_));
    rep.seam_max_dev = polyline_dev(&ss_, &sr_) / diag;

    if let (Some(wr), Some(ws)) = (reference.skin_weights(), simplified.skin_weights()) {
        let (mut sum, mut worst, mut n) = (0f64, 0f32, 0usize);
        let mut acc: Vec<(u16, f32)> = Vec::new();
        for v in simplified.vertices() {
            let Some(h) = tr
                .bvh
                .closest_point_f64(simplified.position(v), f32::INFINITY)
            else {
                continue;
            };
            acc.clear();
            for (k, &rv) in tr.idx[h.tri as usize].iter().enumerate() {
                for inf in wr.get(rv as usize) {
                    let w = inf.weight * h.bary[k];
                    match acc.iter_mut().find(|x| x.0 == inf.bone) {
                        Some(x) => x.1 += w,
                        None => acc.push((inf.bone, w)),
                    }
                }
            }
            let tot_r: f32 = acc.iter().map(|x| x.1).sum();
            let mine = ws.get(v.index());
            let tot_s: f32 = mine.iter().map(|x| x.weight).sum();
            if tot_r <= 0.0 || tot_s <= 0.0 {
                continue;
            }
            let mut diff = 0f32;
            for (b, w) in &acc {
                let s = mine.iter().find(|x| x.bone == *b).map_or(0.0, |x| x.weight) / tot_s;
                diff += (w / tot_r - s).abs();
            }
            for inf in mine {
                if !acc.iter().any(|x| x.0 == inf.bone) {
                    diff += inf.weight / tot_s;
                }
            }
            let e = 0.5 * diff;
            sum += e as f64;
            worst = worst.max(e);
            n += 1;
        }
        if n > 0 {
            rep.weight_error_mean = Some((sum / n as f64) as f32);
            rep.weight_error_max = Some(worst);
        }
    }
    rep
}
