//! Inside/outside tests for a closed triangle mesh: generalized winding
//! numbers along +X rays, one ray per (y, z) row of sample points.
//!
//! Each triangle is projected onto the YZ plane; a row's ray crosses it when
//! the row's (y, z) is inside the projection. Edges and vertices hit exactly
//! are given to exactly one of the triangles sharing them (a top-left rule
//! on edge functions evaluated in a canonical vertex order, so both
//! neighbours compute the same bits), so a closed mesh is never counted
//! twice or missed. A point is inside when its winding number is non-zero,
//! which also makes overlapping shells (a part joined into another) read as
//! their union.

use super::Solid;

/// `orient2d` of edge (p, q) at s, evaluated in a canonical order of the
/// edge's endpoints so the two triangles sharing it get the same value
/// (negated). Returns (value, whether p->q is the canonical direction).
#[inline]
fn edge_fn(p: [f64; 2], q: [f64; 2], s: [f64; 2]) -> (f64, bool) {
    let fwd = (p[0], p[1]) < (q[0], q[1]);
    let (a, b) = if fwd { (p, q) } else { (q, p) };
    let e = (b[0] - a[0]) * (s[1] - a[1]) - (b[1] - a[1]) * (s[0] - a[0]);
    (if fwd { e } else { -e }, fwd)
}

/// Whether the 2D point `s` is inside triangle (a, b, c) (any orientation;
/// `o` = its signed area x2, non-zero), with the tie rule.
#[inline]
fn inside_2d(t: [[f64; 2]; 3], o: f64, s: [f64; 2]) -> bool {
    for k in 0..3 {
        let (p, q) = (t[k], t[(k + 1) % 3]);
        let (e, _) = edge_fn(p, q, s);
        let e = if o > 0.0 { e } else { -e };
        if e < 0.0 {
            return false;
        }
        if e == 0.0 {
            // On the edge line: owned by the side whose counter-clockwise
            // edge direction points "up" (dz > 0), or along -y when flat.
            let (dy, dz) = if o > 0.0 {
                (q[0] - p[0], q[1] - p[1])
            } else {
                (p[0] - q[0], p[1] - q[1])
            };
            if !(dz > 0.0 || (dz == 0.0 && dy < 0.0)) {
                return false;
            }
        }
    }
    true
}

/// Winding numbers of a grid of points `(xs[i], ys[j], zs[k])`, flattened
/// as `(k * ys.len() + j) * xs.len() + i`. `ys` and `zs` must be sorted
/// ascending. Non-zero = inside.
pub(crate) fn grid_winding(s: &Solid, xs: &[f64], ys: &[f64], zs: &[f64]) -> Vec<i32> {
    let (nx, ny, nz) = (xs.len(), ys.len(), zs.len());
    let mut rows: Vec<Vec<(f64, i32)>> = vec![Vec::new(); ny * nz];
    for t in &s.tris {
        let [a, b, c] = t.map(|i| s.pos[i as usize]);
        let p2 = [[a[1], a[2]], [b[1], b[2]], [c[1], c[2]]];
        let o = (p2[1][0] - p2[0][0]) * (p2[2][1] - p2[0][1])
            - (p2[1][1] - p2[0][1]) * (p2[2][0] - p2[0][0]);
        if o == 0.0 {
            continue;
        }
        // Normal x-component sign: + when the triangle faces +X.
        let n = super::cross(super::sub(b, a), super::sub(c, a));
        if n[0] == 0.0 {
            continue;
        }
        let sign = if n[0] > 0.0 { 1 } else { -1 };
        let ylo = a[1].min(b[1]).min(c[1]);
        let yhi = a[1].max(b[1]).max(c[1]);
        let zlo = a[2].min(b[2]).min(c[2]);
        let zhi = a[2].max(b[2]).max(c[2]);
        let j0 = ys.partition_point(|&y| y < ylo);
        let j1 = ys.partition_point(|&y| y <= yhi);
        let k0 = zs.partition_point(|&z| z < zlo);
        let k1 = zs.partition_point(|&z| z <= zhi);
        let d = super::dot(n, a);
        for k in k0..k1 {
            for j in j0..j1 {
                let sp = [ys[j], zs[k]];
                if inside_2d(p2, o, sp) {
                    let x = (d - n[1] * sp[0] - n[2] * sp[1]) / n[0];
                    rows[k * ny + j].push((x, sign));
                }
            }
        }
    }
    let mut out = vec![0i32; nx * ny * nz];
    let mut order: Vec<usize> = (0..nx).collect();
    order.sort_by(|&a, &b| xs[a].total_cmp(&xs[b]));
    for (r, row) in rows.iter_mut().enumerate() {
        if row.is_empty() {
            continue;
        }
        row.sort_by(|a, b| a.0.total_cmp(&b.0).then(a.1.cmp(&b.1)));
        // Winding at x = sum of signs of crossings with crossing.x > x.
        let mut w: i32 = row.iter().map(|c| c.1).sum();
        let mut c = 0;
        for &i in &order {
            while c < row.len() && row[c].0 <= xs[i] {
                w -= row[c].1;
                c += 1;
            }
            out[r * nx + i] = w;
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::physics::V3;

    fn point_winding(s: &Solid, p: V3) -> i32 {
        grid_winding(s, &[p[0]], &[p[1]], &[p[2]])[0]
    }

    #[test]
    fn cube_grid_and_shared_edges() {
        let s = Solid::from_mesh(&crate::Mesh::cube(1.0));
        // Rows through edges and vertices of the triangulation.
        let ys = [-0.5, -0.25, 0.0, 0.25, 0.5];
        let zs = [-0.5, -0.25, 0.0, 0.25, 0.5];
        let xs = [-0.75, -0.25, 0.0, 0.25, 0.75];
        let w = grid_winding(&s, &xs, &ys, &zs);
        for (k, z) in zs.iter().enumerate() {
            for (j, y) in ys.iter().enumerate() {
                for (i, x) in xs.iter().enumerate() {
                    let v = w[(k * ys.len() + j) * xs.len() + i];
                    let strictly_in = x.abs() < 0.5 && y.abs() < 0.5 && z.abs() < 0.5;
                    let out = x.abs() > 0.5;
                    if strictly_in {
                        assert_eq!(v, 1, "{x} {y} {z}");
                    }
                    if out {
                        assert_eq!(v, 0, "{x} {y} {z}");
                    }
                    assert!(v == 0 || v == 1, "{x} {y} {z}: {v}");
                }
            }
        }
        assert_eq!(point_winding(&s, [0.1, 0.2, 0.3]), 1);
        assert_eq!(point_winding(&s, [1.1, 0.2, 0.3]), 0);
    }
}
