//! Fast automatic charts for spherical quad strips with a triangle
//! fan at each end on a closed surface. Topology supplies both chart
//! directions. Check the proposed charts against the geometric limits
//! before committing any labels, otherwise use ordinary region growth.

use super::{Ctx, FaceGeom, FaceId, Limits, Stats};
use crate::uv::geom::{add3, dot3, len3, norm3, scale3, sub3, v3, V3};

pub(super) fn charts(ctx: &Ctx, g: &FaceGeom, lim: Limits) -> Option<(Vec<Vec<FaceId>>, V3)> {
    let m = ctx.mesh;
    if m.num_faces() < 2048 || ctx.cut.contains(&true) || g.sharp.contains(&true) {
        return None;
    }
    let tri = m.faces().find(|&f| m.face_degree(f) == 3)?;
    let pole = m.face_vertices(tri).find(|&v| m.valence(v) >= 16)?;
    let cols = m.valence(pole);
    let rows = m.num_faces() / cols;
    if rows < 16 || rows * cols != m.num_faces() {
        return None;
    }

    // Walk a whole ring at a time. Each outgoing spoke leads to the
    // opposite edge of its triangle, then across successive quads.
    let mut front = Vec::with_capacity(cols);
    let mut faces = Vec::with_capacity(m.num_faces());
    let mut seen = vec![false; m.face_slots()];
    for h in m.vertex_outgoing(pole) {
        let f = m.face(h)?;
        if m.face_degree(f) != 3 || std::mem::replace(&mut seen[f.index()], true) {
            return None;
        }
        faces.push(f);
        front.push(m.next(h).twin());
    }
    // Ring iteration follows twin.next. Reverse it so consecutive
    // faces follow the winding of the fan, starting at the first face.
    front.reverse();
    faces.reverse();
    let first = faces.iter().position(|&f| f == tri)?;
    front.rotate_left(first);
    faces.rotate_left(first);
    for row in 1..rows {
        let last = row == rows - 1;
        let mut side = m.prev(front[cols - 1]).twin();
        for h in &mut front {
            let f = m.face(*h)?;
            if std::mem::replace(&mut seen[f.index()], true)
                || m.face_degree(f) != if last { 3 } else { 4 }
                || m.next(*h) != side
            {
                return None;
            }
            side = m.prev(*h).twin();
            faces.push(f);
            *h = m.next(m.next(*h)).twin();
        }
    }

    let other = m
        .face_vertices(*faces.last()?)
        .find(|&v| m.valence(v) == cols)?;
    let center = scale3(add3(v3(m.position(pole)), v3(m.position(other))), 0.5);

    // Other profiles need the sparse solve anyway. Preserve their
    // adaptive segmentation instead of adding unnecessary seams.
    let radius = len3(sub3(v3(m.position(pole)), center));
    if !radius.is_finite() || radius <= 0.0 {
        return None;
    }

    // Keep the fans intact. On a round surface a cap of radius 25°
    // has about the same diameter as an eighth of the equator.
    let mut charts = Vec::with_capacity(26);
    let mut start = 0;
    for (degrees, sectors) in [(25, 1), (68, 8), (112, 8), (155, 8), (180, 1)] {
        let end = (rows * degrees + 90) / 180;
        for j in 0..sectors {
            let left = j * cols / sectors;
            let right = (j + 1) * cols / sectors;
            let mut chart = Vec::with_capacity((end - start) * (right - left));
            for ring in faces[start * cols..end * cols].chunks_exact(cols) {
                chart.extend_from_slice(&ring[left..right]);
            }
            charts.push(chart);
        }
        start = end;
    }

    // Count each vertex's curvature once, charging border vertices to
    // their first chart (conservative for the interior curvature budget).
    let mut counted = vec![false; m.vertex_slots()];
    for chart in &charts {
        let mut stats = Stats::default();
        let mut curvature = 0.0;
        for &f in chart {
            stats.add(g.normal[f.index()], g.area[f.index()]);
            for v in m.face_vertices(f) {
                if !std::mem::replace(&mut counted[v.index()], true) {
                    let r = len3(sub3(v3(m.position(v)), center));
                    if (r - radius).abs() > 1e-6 * radius {
                        return None;
                    }
                    let d = g.defect[v.index()].abs();
                    if d > lim.vertex_defect {
                        return None;
                    }
                    curvature += d;
                }
            }
        }
        let (rms, axis, mean) = stats.fit();
        let normal = norm3(stats.m);
        if curvature > lim.chart_curvature
            || rms > lim.tol
            || chart.iter().any(|f| {
                let n = g.normal[f.index()];
                (dot3(n, axis) - mean).abs() > lim.face_tol || dot3(n, normal) < lim.cone_cos
            })
        {
            return None;
        }
    }
    Some((charts, center))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::uv::segment::{face_geometry, limits};
    use crate::Mesh;

    #[test]
    fn uneven_rings_partition_once_and_respect_cuts_and_fit() {
        let mut mesh = Mesh::uv_sphere(1.0, 71, 37);
        // Move the sphere off the origin.
        for p in mesh.positions_mut() {
            p[0] += 2.0;
        }
        let mut ctx = Ctx::new(&mesh);
        let g = face_geometry(&ctx);
        let lim = limits(libm::sin(12f64.to_radians()));
        let (parts, _) = charts(&ctx, &g, lim).unwrap();
        assert_eq!(parts.len(), 26);
        let mut faces: Vec<_> = parts.into_iter().flatten().collect();
        faces.sort_unstable();
        assert_eq!(faces, mesh.faces().collect::<Vec<_>>());
        assert!(charts(&ctx, &g, limits(1e-6)).is_none());
        ctx.cut[0] = true;
        assert!(charts(&ctx, &g, lim).is_none());

        for p in mesh.positions_mut() {
            p[1] *= 1.1;
        }
        let ctx = Ctx::new(&mesh);
        assert!(charts(&ctx, &face_geometry(&ctx), lim).is_none());
    }
}
