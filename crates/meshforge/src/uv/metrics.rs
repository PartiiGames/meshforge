//! UV quality metrics.
//!
//! All metrics are measured on the triangles of [`Mesh::triangulate`], the
//! same triangulation glTF export writes, so they describe what a renderer
//! will sample.
//!
//! * **Stretch** follows P. Sander, J. Snyder, S. Gortler, H. Hoppe,
//!   "Texture Mapping Progressive Meshes", SIGGRAPH 2001: for the affine map
//!   from UV to 3D on each triangle with singular values `Γ >= γ`,
//!   `L2 = sqrt((Γ² + γ²) / 2)` and `L∞ = Γ`. The mesh value is
//!   `sqrt(Σ A·L2² / Σ A)` over 3D areas `A`, multiplied by
//!   `sqrt(Σ A_uv / Σ A)` so that a global UV scale does not change it. 1.0 is
//!   an isometry up to scale; larger is worse. `max_stretch` is the largest
//!   normalised `L∞`.
//! * **Angle distortion** is the 3D-area-weighted mean of `|angle_uv -
//!   angle_3d|` over triangle corners, in degrees, and `conformal_mean` the
//!   area-weighted mean of `Γ / γ` (1.0 is conformal).
//! * **Orientation**: UVs are stored in the glTF convention (v down), so a
//!   triangle that is counter-clockwise in 3D (seen from its front) is
//!   *clockwise* in stored `(u, v)`. A triangle whose UV winding disagrees is
//!   **flipped** (its texture is mirrored). Triangles with no 3D area are
//!   skipped by every metric.
//! * **Charts** are the connected groups of faces joined by edges whose two
//!   corners carry bitwise identical UVs on both sides (exactly where glTF
//!   export splits vertices), and **seam length** is the total 3D length of
//!   interior edges where they differ.
//! * **Pack efficiency** is total UV area divided by the area of the unit
//!   square; `overlap` is the fraction of covered texels (sampled at
//!   texel centres on a 1024² grid) covered more than once.

use super::geom::*;
use crate::attr::AttrDomain;
use crate::mesh::Mesh;

/// UV quality numbers for one corner UV layer. See the module docs.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct UvMetrics {
    /// Triangles measured (non-degenerate in 3D).
    pub triangles: usize,
    /// Total 3D area of the measured triangles.
    pub surface_area: f64,
    /// Normalised area-weighted L2 stretch (Sander et al. 2001). 1 = ideal.
    pub l2_stretch: f64,
    /// Largest normalised L∞ stretch over the triangles with UV area.
    pub max_stretch: f64,
    /// 99th percentile (by triangle count) of the normalised L∞ stretch.
    pub p99_stretch: f64,
    /// Area-weighted mean absolute corner-angle error, degrees.
    pub angle_distortion_deg: f64,
    /// Area-weighted mean of `Γ / γ` (1 = conformal).
    pub conformal_mean: f64,
    /// Triangles whose UV winding is reversed.
    pub flipped: usize,
    /// Triangles with 3D area but no UV area (excluded from stretch).
    pub uv_degenerate: usize,
    /// Number of UV charts (islands).
    pub charts: usize,
    /// Total 3D length of seam edges.
    pub seam_length: f64,
    /// Total UV area / unit square area.
    pub pack_efficiency: f64,
    /// Total UV area / area of the UV bounding box.
    pub bbox_efficiency: f64,
    /// Face corners with a UV outside `[0, 1]²` (tolerance 1e-6).
    pub out_of_bounds: usize,
    /// Fraction of covered texels covered more than once (1024² samples).
    pub overlap: f64,
}

/// Measures the corner layer `layer` (a `Vec2` layer). Returns `None` if the
/// layer is missing or not `Vec2`.
pub fn measure(mesh: &Mesh, layer: &str) -> Option<UvMetrics> {
    let uv = mesh.attr(AttrDomain::Corner, layer)?.as_vec2()?;
    // Stored v points down; flip it so counter-clockwise is positive.
    let st = |h: usize| -> V2 { [uv[h][0] as f64, 1.0 - uv[h][1] as f64] };
    let mut m = UvMetrics::default();
    let tris = mesh.triangulate();
    let (mut sum_a, mut sum_auv, mut sum_l2) = (0.0f64, 0.0f64, 0.0f64);
    let (mut sum_ang, mut sum_conf, mut sum_conf_w) = (0.0f64, 0.0f64, 0.0f64);
    let mut linf: Vec<f64> = Vec::with_capacity(tris.len());
    let (mut lo, mut hi) = ([f64::INFINITY; 2], [f64::NEG_INFINITY; 2]);
    let mut raster_tris: Vec<[V2; 3]> = Vec::with_capacity(tris.len());
    for t in &tris {
        let q = t.map(|h| v3(mesh.position(mesh.from_vertex(h))));
        let s = t.map(|h| st(h.index()));
        let n = cross3(sub3(q[1], q[0]), sub3(q[2], q[0]));
        let a3 = 0.5 * len3(n);
        let scale =
            dot3(sub3(q[1], q[0]), sub3(q[1], q[0])).max(dot3(sub3(q[2], q[0]), sub3(q[2], q[0])));
        if super::geom::not_gt(a3, 1e-12 * scale) || !a3.is_finite() {
            continue;
        }
        for p in &s {
            for k in 0..2 {
                lo[k] = lo[k].min(p[k]);
                hi[k] = hi[k].max(p[k]);
            }
        }
        m.triangles += 1;
        sum_a += a3;
        let auv2 = orient2(s[0], s[1], s[2]);
        let suv = s
            .iter()
            .map(|p| p[0].abs() + p[1].abs())
            .fold(0.0, f64::max)
            .max(1e-30);
        if auv2.abs() <= 1e-14 * suv * suv {
            m.uv_degenerate += 1;
            continue;
        }
        if auv2 < 0.0 {
            m.flipped += 1;
        }
        raster_tris.push(s);
        let auv = 0.5 * auv2.abs();
        sum_auv += auv;
        // Partial derivatives of the UV -> 3D map (Sander et al. 2001).
        let inv = 1.0 / auv2;
        let ss = scale3(
            add3(
                add3(
                    scale3(q[0], s[1][1] - s[2][1]),
                    scale3(q[1], s[2][1] - s[0][1]),
                ),
                scale3(q[2], s[0][1] - s[1][1]),
            ),
            inv,
        );
        let sv = scale3(
            add3(
                add3(
                    scale3(q[0], s[2][0] - s[1][0]),
                    scale3(q[1], s[0][0] - s[2][0]),
                ),
                scale3(q[2], s[1][0] - s[0][0]),
            ),
            inv,
        );
        let (a, b, c) = (dot3(ss, ss), dot3(ss, sv), dot3(sv, sv));
        let disc = ((a - c) * (a - c) + 4.0 * b * b).sqrt();
        let g_max = (0.5 * (a + c + disc)).max(0.0).sqrt();
        let g_min = (0.5 * (a + c - disc)).max(0.0).sqrt();
        sum_l2 += a3 * 0.5 * (a + c);
        linf.push(g_max);
        if g_min > 0.0 {
            sum_conf += a3 * g_max / g_min;
            sum_conf_w += a3;
        }
        // Corner angles.
        for k in 0..3 {
            let (i, j) = ((k + 1) % 3, (k + 2) % 3);
            let a3d = angle3(sub3(q[i], q[k]), sub3(q[j], q[k]));
            let a2d = angle2(sub2(s[i], s[k]), sub2(s[j], s[k]));
            sum_ang += a3 / 3.0 * (a3d - a2d).abs();
        }
    }
    if sum_a > 0.0 && sum_auv > 0.0 {
        let norm = (sum_auv / sum_a).sqrt();
        m.l2_stretch = (sum_l2 / sum_a).sqrt() * norm;
        for x in &mut linf {
            *x *= norm;
        }
        linf.sort_by(f64::total_cmp);
        m.max_stretch = linf.last().copied().unwrap_or(0.0);
        m.p99_stretch = linf[((linf.len() - 1) as f64 * 0.99).round() as usize];
        m.angle_distortion_deg = (sum_ang / sum_a).to_degrees();
        if sum_conf_w > 0.0 {
            m.conformal_mean = sum_conf / sum_conf_w;
        }
    }
    m.surface_area = sum_a;
    m.pack_efficiency = sum_auv;
    let bbox = (hi[0] - lo[0]) * (hi[1] - lo[1]);
    if bbox > 0.0 {
        m.bbox_efficiency = sum_auv / bbox;
    }
    m.overlap = overlap_fraction(&raster_tris, 1024);

    // Charts, seams, bounds.
    let nh = mesh.halfedge_slots();
    let mut parent: Vec<u32> = (0..mesh.face_slots() as u32).collect();
    let same = |a: usize, b: usize| {
        uv[a][0].to_bits() == uv[b][0].to_bits() && uv[a][1].to_bits() == uv[b][1].to_bits()
    };
    for e in mesh.edges() {
        let h = e.halfedge(0);
        let t = h.twin();
        let (Some(f), Some(g)) = (mesh.face(h), mesh.face(t)) else {
            continue;
        };
        let joined = same(h.index(), mesh.next(t).index()) && same(mesh.next(h).index(), t.index());
        if joined {
            uf_union(&mut parent, f.raw(), g.raw());
        } else {
            let (a, b) = mesh.edge_vertices(e);
            m.seam_length += len3(sub3(v3(mesh.position(a)), v3(mesh.position(b))));
        }
    }
    let mut roots = 0;
    for f in mesh.faces() {
        if uf_find(&mut parent, f.raw()) == f.raw() {
            roots += 1;
        }
        for h in mesh.face_halfedges(f) {
            debug_assert!(h.index() < nh);
            let p = uv[h.index()];
            let tol = 1e-6;
            if !(p[0] >= -tol && p[0] <= 1.0 + tol && p[1] >= -tol && p[1] <= 1.0 + tol) {
                m.out_of_bounds += 1;
            }
        }
    }
    m.charts = roots;
    Some(m)
}

fn angle3(a: V3, b: V3) -> f64 {
    libm::atan2(len3(cross3(a, b)), dot3(a, b))
}
fn angle2(a: V2, b: V2) -> f64 {
    libm::atan2(cross2(a, b).abs(), dot2(a, b))
}

pub(crate) fn uf_find(p: &mut [u32], mut x: u32) -> u32 {
    while p[x as usize] != x {
        let g = p[p[x as usize] as usize];
        p[x as usize] = g;
        x = g;
    }
    x
}
pub(crate) fn uf_union(p: &mut [u32], a: u32, b: u32) {
    let (ra, rb) = (uf_find(p, a), uf_find(p, b));
    if ra != rb {
        let (lo, hi) = if ra < rb { (ra, rb) } else { (rb, ra) };
        p[hi as usize] = lo;
    }
}

/// Fraction of texel centres (on an `res`² grid over the unit square) inside
/// at least one triangle that are inside two or more.
fn overlap_fraction(tris: &[[V2; 3]], res: usize) -> f64 {
    let mut count = vec![0u8; res * res];
    let r = res as f64;
    for t in tris {
        let ccw = orient2(t[0], t[1], t[2]) > 0.0;
        let p = if ccw { *t } else { [t[0], t[2], t[1]] };
        let (mut x0, mut y0, mut x1, mut y1) = (
            f64::INFINITY,
            f64::INFINITY,
            f64::NEG_INFINITY,
            f64::NEG_INFINITY,
        );
        for q in &p {
            x0 = x0.min(q[0]);
            y0 = y0.min(q[1]);
            x1 = x1.max(q[0]);
            y1 = y1.max(q[1]);
        }
        let ix0 = ((x0 * r - 0.5).ceil().max(0.0)) as usize;
        let iy0 = ((y0 * r - 0.5).ceil().max(0.0)) as usize;
        let ix1 = ((x1 * r - 0.5).floor().min(r - 1.0)).max(-1.0);
        let iy1 = ((y1 * r - 0.5).floor().min(r - 1.0)).max(-1.0);
        if ix1 < 0.0 || iy1 < 0.0 {
            continue;
        }
        for iy in iy0..=iy1 as usize {
            let y = (iy as f64 + 0.5) / r;
            for ix in ix0..=ix1 as usize {
                let c = [(ix as f64 + 0.5) / r, y];
                // Strict inside: texel centres on shared edges count for neither side.
                if orient2(p[0], p[1], c) > 0.0
                    && orient2(p[1], p[2], c) > 0.0
                    && orient2(p[2], p[0], c) > 0.0
                {
                    let k = &mut count[iy * res + ix];
                    *k = k.saturating_add(1);
                }
            }
        }
    }
    let covered = count.iter().filter(|&&c| c > 0).count();
    let multi = count.iter().filter(|&&c| c > 1).count();
    if covered == 0 {
        0.0
    } else {
        multi as f64 / covered as f64
    }
}
