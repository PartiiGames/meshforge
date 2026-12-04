//! Mass properties of a closed triangle mesh of uniform density: volume,
//! centre of mass and the inertia tensor about it, exact for the
//! polyhedron.
//!
//! Method (public domain textbook result): split the solid into signed
//! tetrahedra from a reference point `o` to every triangle. A tetrahedron
//! `(0, a, b, c)` has volume `det/6` and second moment
//! `∫ x xᵀ dV = det/120 · (a aᵀ + b bᵀ + c cᵀ + s sᵀ)`, `s = a + b + c`
//! (see e.g. Tonon, "Explicit exact formulas for the 3-D tetrahedron
//! inertia tensor in terms of its vertex coordinates", J. Math. Stat. 2004).
//! Sums give the solid's moments about `o`; the parallel-axis theorem moves
//! them to the centre of mass; the inertia tensor is
//! `I = ρ (tr(C) 1 − C)`. Principal axes come from a cyclic Jacobi
//! eigen-decomposition.

use super::{add, det3, dot, quat_from_basis, scale, sub, Quat, Solid, V3};

/// Mass properties of a uniform solid.
#[derive(Clone, Debug, PartialEq)]
pub struct MassProps {
    /// Enclosed volume (m³).
    pub volume: f64,
    /// Mass (kg).
    pub mass: f64,
    /// Density used (kg/m³): the given one, or mass / volume.
    pub density: f64,
    /// Centre of mass (object space).
    pub center_of_mass: V3,
    /// Inertia tensor about the centre of mass, in object axes (kg·m²).
    pub inertia: [V3; 3],
    /// Principal moments (kg·m²), one per column of `principal_axes`.
    pub inertia_diagonal: V3,
    /// Principal axes (columns), a right-handed rotation.
    pub principal_axes: [V3; 3],
    /// `principal_axes` as a quaternion `[x, y, z, w]` (glTF / KHR
    /// `inertiaOrientation`: rotates principal-axis space into node space).
    pub inertia_orientation: Quat,
}

/// Volume, centroid and the second moment `∫ (x-g)(x-g)ᵀ dV` about the
/// centroid `g`. `None` for an empty mesh.
pub fn moments(s: &Solid) -> Option<(f64, V3, [V3; 3])> {
    let (lo, hi) = s.bounds()?;
    let o = super::mid(lo, hi);
    let mut vol6 = 0.0; // 6 x volume
    let mut first = [0.0; 3]; // 24 x first moment
    let mut c = [[0.0; 3]; 3]; // 120 x second moment
    for t in &s.tris {
        let [a, b, cc] = t.map(|i| sub(s.pos[i as usize], o));
        let d = det3(a, b, cc);
        vol6 += d;
        let sm = add(add(a, b), cc);
        first = add(first, scale(sm, d));
        for i in 0..3 {
            for j in 0..3 {
                c[i][j] += d * (a[i] * a[j] + b[i] * b[j] + cc[i] * cc[j] + sm[i] * sm[j]);
            }
        }
    }
    let vol = vol6 / 6.0;
    if vol == 0.0 {
        return Some((0.0, o, [[0.0; 3]; 3]));
    }
    let g = scale(first, 1.0 / (24.0 * vol)); // relative to o
    let mut m = [[0.0; 3]; 3];
    for i in 0..3 {
        for j in 0..3 {
            m[i][j] = c[i][j] / 120.0 - vol * g[i] * g[j];
        }
    }
    Some((vol, add(o, g), m))
}

/// Mass properties at `density` (kg/m³), or of total `mass` (kg) when
/// `density` is `None`. `None` when the mesh is empty or encloses no
/// positive volume (open, flat or inside out: the caller says which).
pub fn mass_props(s: &Solid, density: Option<f64>, mass: Option<f64>) -> Option<MassProps> {
    let (vol, com, c) = moments(s)?;
    if !(vol > 0.0) || !vol.is_finite() {
        return None;
    }
    let rho = match (density, mass) {
        (Some(d), _) => d,
        (None, Some(m)) => m / vol,
        (None, None) => 1.0,
    };
    let tr = c[0][0] + c[1][1] + c[2][2];
    let mut inertia = [[0.0; 3]; 3];
    for i in 0..3 {
        for j in 0..3 {
            let id = if i == j { tr } else { 0.0 };
            inertia[i][j] = rho * (id - c[i][j]);
        }
    }
    let (diag, axes) = jacobi_eigen(inertia);
    Some(MassProps {
        volume: vol,
        mass: rho * vol,
        density: rho,
        center_of_mass: com,
        inertia,
        inertia_diagonal: diag,
        principal_axes: axes,
        inertia_orientation: quat_from_basis(axes),
    })
}

/// Eigenvalues and eigenvectors (columns, right-handed, each with its
/// largest component positive where that keeps the frame right-handed) of a
/// symmetric 3x3 matrix, by cyclic Jacobi rotations. A diagonal input comes
/// back unchanged with the identity basis.
pub fn jacobi_eigen(m: [V3; 3]) -> (V3, [V3; 3]) {
    let mut a = m;
    // v[r][k]: component r of eigenvector k.
    let mut v = [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]];
    let scale_ = (a[0][0].abs() + a[1][1].abs() + a[2][2].abs()).max(f64::MIN_POSITIVE);
    for _sweep in 0..64 {
        let off = a[0][1].abs() + a[0][2].abs() + a[1][2].abs();
        if off <= 1e-15 * scale_ {
            break;
        }
        for (p, q) in [(0usize, 1usize), (0, 2), (1, 2)] {
            if a[p][q] == 0.0 {
                continue;
            }
            let theta = (a[q][q] - a[p][p]) / (2.0 * a[p][q]);
            let t = theta.signum() / (theta.abs() + (theta * theta + 1.0).sqrt());
            let t = if theta == 0.0 { 1.0 } else { t };
            let c = 1.0 / (t * t + 1.0).sqrt();
            let s = t * c;
            // A' = Jᵀ A J with J the rotation in the (p, q) plane.
            for k in 0..3 {
                let akp = a[k][p];
                let akq = a[k][q];
                a[k][p] = c * akp - s * akq;
                a[k][q] = s * akp + c * akq;
            }
            for k in 0..3 {
                let apk = a[p][k];
                let aqk = a[q][k];
                a[p][k] = c * apk - s * aqk;
                a[q][k] = s * apk + c * aqk;
            }
            for k in 0..3 {
                let vkp = v[k][p];
                let vkq = v[k][q];
                v[k][p] = c * vkp - s * vkq;
                v[k][q] = s * vkp + c * vkq;
            }
        }
    }
    let diag = [a[0][0], a[1][1], a[2][2]];
    let mut cols: [V3; 3] = [
        [v[0][0], v[1][0], v[2][0]],
        [v[0][1], v[1][1], v[2][1]],
        [v[0][2], v[1][2], v[2][2]],
    ];
    // Canonical signs for the first two columns; the third follows.
    for col in cols.iter_mut().take(2) {
        let c = super::canonical_dir(*col);
        *col = c;
    }
    cols[2] = super::cross(cols[0], cols[1]);
    debug_assert!((dot(cols[2], cols[2]) - 1.0).abs() < 1e-9);
    (diag, cols)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn solid(m: &crate::Mesh) -> Solid {
        Solid::from_mesh(m)
    }

    #[test]
    fn unit_cube_density_1000() {
        let m = crate::Mesh::cube(1.0);
        let p = mass_props(&solid(&m), Some(1000.0), None).unwrap();
        assert!((p.mass - 1000.0).abs() < 1e-9, "{}", p.mass);
        for k in 0..3 {
            assert!(p.center_of_mass[k].abs() < 1e-12);
            assert!((p.inertia_diagonal[k] - 1000.0 / 6.0).abs() < 1e-9);
            for j in 0..3 {
                if j != k {
                    assert!(p.inertia[k][j].abs() < 1e-9);
                }
            }
        }
        assert_eq!(p.inertia_orientation, [0.0, 0.0, 0.0, 1.0]);
    }

    #[test]
    fn jacobi_sorts_out_a_rotated_tensor() {
        // diag(1, 2, 3) rotated 30 degrees about z.
        let (c, s) = (0.75f64.sqrt(), 0.5);
        let r = [[c, -s, 0.0], [s, c, 0.0], [0.0, 0.0, 1.0]];
        let d = [1.0, 2.0, 3.0];
        let mut m = [[0.0; 3]; 3];
        for i in 0..3 {
            for j in 0..3 {
                for k in 0..3 {
                    m[i][j] += r[i][k] * d[k] * r[j][k];
                }
            }
        }
        let (e, v) = jacobi_eigen(m);
        let mut es = e;
        es.sort_by(f64::total_cmp);
        for k in 0..3 {
            assert!((es[k] - d[k]).abs() < 1e-12);
        }
        // A v_k = e_k v_k
        for k in 0..3 {
            for i in 0..3 {
                let av: f64 = (0..3).map(|j| m[i][j] * v[k][j]).sum();
                assert!((av - e[k] * v[k][i]).abs() < 1e-12);
            }
        }
    }
}
