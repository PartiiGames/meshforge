//! Quadric error metrics.
//!
//! * Position quadric: Garland & Heckbert 1997, `Q(p) = pᵀAp + 2bᵀp + c`,
//!   summed over area-weighted face planes.
//! * Attribute quadric: Hoppe 1999 ("New quadric metric for simplifying meshes
//!   with appearance attributes"). Each face fits a linear attribute field
//!   `s_j(p) = g_j·p + d_j` in its plane; the error of a vertex with position
//!   `p` and attribute `s` is `Σ_f a_f [(n_f·p + d_f)² + Σ_j (g_j·p + d_j − s_j)²]`.
//!   The `p`-only parts (`a g gᵀ`, `a d g`, `a d²`) are folded into the vertex
//!   [`Quadric`]; the parts that couple `p` with `s_j` (`G_j = Σ a g_j`,
//!   `D_j = Σ a d_j`, `W = Σ a`) are kept per *wedge* (a vertex's corner
//!   attribute value), because wedges on either side of a UV seam have
//!   different `s`. Minimising over `s` gives `s_j = (G_j·p + D_j) / W` and the
//!   reduced 3×3 quadric `A − Σ G Gᵀ/W`, `b − Σ G D/W`, `c − Σ D²/W`
//!   (the Schur complement), so placement stays a 3×3 solve.

/// Symmetric 3×3 quadric `pᵀAp + 2bᵀp + c` plus the face-area weight `w`.
/// `a` stores `[xx, xy, xz, yy, yz, zz]`.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(super) struct Quadric {
    pub a: [f64; 6],
    pub b: [f64; 3],
    pub c: f64,
    /// Sum of face areas that contributed (normalises the error).
    pub w: f64,
}

impl Quadric {
    /// `weight * (n·p + d)²`. Does not touch `w`.
    #[inline]
    pub fn add_plane(&mut self, n: [f64; 3], d: f64, weight: f64) {
        self.add_outer(n, d, weight);
    }

    /// Adds `weight * (g·p + d)²` (an outer product term).
    #[inline]
    pub fn add_outer(&mut self, g: [f64; 3], d: f64, weight: f64) {
        let a = &mut self.a;
        a[0] += weight * g[0] * g[0];
        a[1] += weight * g[0] * g[1];
        a[2] += weight * g[0] * g[2];
        a[3] += weight * g[1] * g[1];
        a[4] += weight * g[1] * g[2];
        a[5] += weight * g[2] * g[2];
        self.b[0] += weight * d * g[0];
        self.b[1] += weight * d * g[1];
        self.b[2] += weight * d * g[2];
        self.c += weight * d * d;
    }

    #[inline]
    pub fn add(&mut self, o: &Quadric) {
        for k in 0..6 {
            self.a[k] += o.a[k];
        }
        for k in 0..3 {
            self.b[k] += o.b[k];
        }
        self.c += o.c;
        self.w += o.w;
    }

    /// Subtracts the attribute coupling of one wedge with attribute part
    /// `wq = [G_0 (3), …, G_{m-1} (3), D_0, …, D_{m-1}, W]` (Schur complement).
    #[inline]
    pub fn reduce_by(&mut self, wq: &[f64], m: usize) {
        let w = wq[4 * m];
        if w <= 0.0 {
            return;
        }
        let inv = 1.0 / w;
        for j in 0..m {
            let g = [wq[3 * j], wq[3 * j + 1], wq[3 * j + 2]];
            let d = wq[3 * m + j];
            self.add_outer(g, d, -inv);
        }
    }

    /// Like [`Quadric::reduce_by`] for the sum of two wedges' attribute parts.
    #[inline]
    pub fn reduce_by_sum(&mut self, w1: &[f64], w2: &[f64], m: usize) {
        let w = w1[4 * m] + w2[4 * m];
        if w <= 0.0 {
            return;
        }
        let inv = 1.0 / w;
        for j in 0..m {
            let g = [
                w1[3 * j] + w2[3 * j],
                w1[3 * j + 1] + w2[3 * j + 1],
                w1[3 * j + 2] + w2[3 * j + 2],
            ];
            let d = w1[3 * m + j] + w2[3 * m + j];
            self.add_outer(g, d, -inv);
        }
    }

    /// `Q(p)`.
    #[inline]
    pub fn eval(&self, p: [f64; 3]) -> f64 {
        let a = &self.a;
        let [x, y, z] = p;
        let q = a[0] * x * x
            + 2.0 * a[1] * x * y
            + 2.0 * a[2] * x * z
            + a[3] * y * y
            + 2.0 * a[4] * y * z
            + a[5] * z * z
            + 2.0 * (self.b[0] * x + self.b[1] * y + self.b[2] * z)
            + self.c;
        // Rounding can make a sum of squares slightly negative.
        q.max(0.0)
    }

    /// `A x`.
    #[inline]
    pub fn mul(&self, x: [f64; 3]) -> [f64; 3] {
        let a = &self.a;
        [
            a[0] * x[0] + a[1] * x[1] + a[2] * x[2],
            a[1] * x[0] + a[3] * x[1] + a[4] * x[2],
            a[2] * x[0] + a[4] * x[1] + a[5] * x[2],
        ]
    }

    /// The minimiser of `Q`, if `A` is well conditioned. `scale` is the
    /// largest diagonal entry expected (for the relative determinant test).
    pub fn optimum(&self) -> Option<[f64; 3]> {
        let a = &self.a;
        let (m00, m01, m02, m11, m12, m22) = (a[0], a[1], a[2], a[3], a[4], a[5]);
        let c00 = m11 * m22 - m12 * m12;
        let c01 = m02 * m12 - m01 * m22;
        let c02 = m01 * m12 - m02 * m11;
        let det = m00 * c00 + m01 * c01 + m02 * c02;
        let tr = m00 + m11 + m22;
        // Relative test: det against trace³ (all three eigenvalues must be
        // non-negligible compared with the largest).
        if !det.is_finite() || !tr.is_finite() || det <= 1e-9 * tr * tr * tr {
            return None;
        }
        let c11 = m00 * m22 - m02 * m02;
        let c12 = m01 * m02 - m00 * m12;
        let c22 = m00 * m11 - m01 * m01;
        let inv = 1.0 / det;
        let b = self.b;
        // p = -A⁻¹ b (A⁻¹ = adj(A)/det, symmetric).
        let p = [
            -(c00 * b[0] + c01 * b[1] + c02 * b[2]) * inv,
            -(c01 * b[0] + c11 * b[1] + c12 * b[2]) * inv,
            -(c02 * b[0] + c12 * b[1] + c22 * b[2]) * inv,
        ];
        p.iter().all(|x| x.is_finite()).then_some(p)
    }

    /// Minimiser of `Q(p0 + t (p1 - p0))` over `t` in `[0, 1]`.
    pub fn line_optimum(&self, p0: [f64; 3], p1: [f64; 3]) -> f64 {
        let d = sub(p1, p0);
        let ad = self.mul(d);
        let a = dot(d, ad);
        if a <= 1e-300 {
            return 0.5;
        }
        let ap0 = self.mul(p0);
        let b = dot(d, ap0) + dot(d, self.b);
        (-b / a).clamp(0.0, 1.0)
    }
}

#[inline]
pub(super) fn sub(a: [f64; 3], b: [f64; 3]) -> [f64; 3] {
    [a[0] - b[0], a[1] - b[1], a[2] - b[2]]
}
#[inline]
pub(super) fn add(a: [f64; 3], b: [f64; 3]) -> [f64; 3] {
    [a[0] + b[0], a[1] + b[1], a[2] + b[2]]
}
#[inline]
pub(super) fn scale(a: [f64; 3], s: f64) -> [f64; 3] {
    [a[0] * s, a[1] * s, a[2] * s]
}
#[inline]
pub(super) fn dot(a: [f64; 3], b: [f64; 3]) -> f64 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}
#[inline]
pub(super) fn cross(a: [f64; 3], b: [f64; 3]) -> [f64; 3] {
    [
        a[1] * b[2] - a[2] * b[1],
        a[2] * b[0] - a[0] * b[2],
        a[0] * b[1] - a[1] * b[0],
    ]
}
#[inline]
pub(super) fn lerp(a: [f64; 3], b: [f64; 3], t: f64) -> [f64; 3] {
    [
        a[0] + (b[0] - a[0]) * t,
        a[1] + (b[1] - a[1]) * t,
        a[2] + (b[2] - a[2]) * t,
    ]
}

/// Gradient `g` (in the triangle plane) and offset `d` of the linear field
/// with values `s` at `p0, p1, p2`: `g·p_i + d = s_i`, `g·n = 0`
/// (Garland & Heckbert 1998; Hoppe 1999). `None` for degenerate triangles.
pub(super) struct Gradient {
    /// `e2 × n / det` and `n × e1 / det`.
    r1: [f64; 3],
    r2: [f64; 3],
    p0: [f64; 3],
}

impl Gradient {
    pub fn new(p0: [f64; 3], p1: [f64; 3], p2: [f64; 3], n: [f64; 3]) -> Option<Gradient> {
        let e1 = sub(p1, p0);
        let e2 = sub(p2, p0);
        let c = cross(e2, n);
        let det = dot(e1, c);
        if det.abs() < 1e-300 || !det.is_finite() {
            return None;
        }
        let inv = 1.0 / det;
        Some(Gradient {
            r1: scale(c, inv),
            r2: scale(cross(n, e1), inv),
            p0,
        })
    }
    /// `(g, d)` for corner values `s0, s1, s2`.
    #[inline]
    pub fn field(&self, s0: f64, s1: f64, s2: f64) -> ([f64; 3], f64) {
        let g = add(scale(self.r1, s1 - s0), scale(self.r2, s2 - s0));
        let d = s0 - dot(g, self.p0);
        (g, d)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn plane_quadrics_meet_at_corner() {
        let mut q = Quadric::default();
        q.add_plane([1.0, 0.0, 0.0], -1.0, 1.0);
        q.add_plane([0.0, 1.0, 0.0], -2.0, 1.0);
        q.add_plane([0.0, 0.0, 1.0], -3.0, 1.0);
        let p = q.optimum().unwrap();
        assert!((p[0] - 1.0).abs() < 1e-12 && (p[1] - 2.0).abs() < 1e-12);
        assert!((p[2] - 3.0).abs() < 1e-12);
        assert!(q.eval(p) < 1e-12);
        assert!((q.eval([0.0, 2.0, 3.0]) - 1.0).abs() < 1e-12);
    }

    #[test]
    fn singular_has_no_optimum_and_line_search_works() {
        let mut q = Quadric::default();
        q.add_plane([0.0, 0.0, 1.0], 0.0, 1.0);
        assert!(q.optimum().is_none());
        let t = q.line_optimum([0.0, 0.0, -1.0], [0.0, 0.0, 3.0]);
        assert!((t - 0.25).abs() < 1e-12);
    }

    #[test]
    fn gradient_reproduces_linear_field() {
        let (p0, p1, p2) = ([0.0, 0.0, 0.0], [2.0, 0.0, 0.0], [0.0, 1.0, 0.0]);
        let g = Gradient::new(p0, p1, p2, [0.0, 0.0, 1.0]).unwrap();
        // s = 3x - y + 5
        let (gr, d) = g.field(5.0, 11.0, 4.0);
        assert!((gr[0] - 3.0).abs() < 1e-12 && (gr[1] + 1.0).abs() < 1e-12);
        assert!(gr[2].abs() < 1e-12 && (d - 5.0).abs() < 1e-12);
    }

    #[test]
    fn schur_reduction_matches_minimum_over_attribute() {
        // One face, one attribute: the reduced quadric at any p equals the
        // full error minimised over s.
        let n = [0.0, 0.0, 1.0];
        let (g, d) = ([0.5, 0.25, 0.0], 0.1);
        let a = 2.0;
        let mut q = Quadric::default();
        q.add_plane(n, 0.0, a);
        q.add_outer(g, d, a);
        let wq = [a * g[0], a * g[1], a * g[2], a * d, a];
        let mut r = q;
        r.reduce_by(&wq, 1);
        let p = [0.3, -0.2, 0.05];
        let s = (dot(g, p) + d) * a / a;
        let full = a * (dot(n, p).powi(2) + (dot(g, p) + d - s).powi(2));
        assert!((r.eval(p) - full).abs() < 1e-12);
    }
}
