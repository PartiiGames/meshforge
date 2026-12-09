//! Vertex smoothing and moving along normals, written from the Blender
//! manual (Smooth Vertices, Laplacian Smooth's "preserve volume", Shrink /
//! Fatten with Offset Even) and measured against headless Blender as a
//! black box.
//!
//! [`smooth_vertices`] is uniform ("umbrella") Laplacian smoothing: every
//! chosen vertex moves `factor` of the way to the mean of its edge
//! neighbours, all at once from the previous positions (Jacobi), `repeat`
//! times. Boundary vertices take their neighbours like any other (Blender
//! does the same) unless `pin_boundary` holds them. With `preserve_volume`
//! the moved vertices are scaled about their centroid after every pass so
//! the mesh's signed volume stays what it was: the volume is a cubic in the
//! scale (only the moved vertices scale), solved by Newton from 1. The
//! volume is [`signed_volume`]'s: each face fanned from its centre, so a
//! bent quad counts the mean of its two diagonal splits.
//!
//! [`shrink_fatten`] moves vertices along their angle-weighted normals.
//! With `even` the distance is scaled by the corner-angle-weighted mean of
//! `1 / cos` of the angle between the vertex normal and each face normal
//! around it, so offset faces stay `distance` away from the originals
//! (measured to match Blender's Offset Even to 1e-5).

use super::util::fill;
use crate::handles::VertId;
use crate::math::{add, cross, dot, length, scale, sub, Point3, Scalar};
use crate::mesh::{Mesh, DEAD, NONE};

/// Most passes [`smooth_vertices`] accepts.
pub const MAX_SMOOTH_REPEAT: u32 = 1000;

/// Options of [`smooth_vertices`].
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SmoothOptions {
    /// How far towards the neighbour mean each pass moves, 0..=1.
    pub factor: Scalar,
    /// Passes.
    pub repeat: u32,
    /// Axes that may change (x, y, z).
    pub axes: [bool; 3],
    /// Keep the mesh's signed volume (see the module docs).
    pub preserve_volume: bool,
    /// Leave boundary vertices where they are.
    pub pin_boundary: bool,
}

impl Default for SmoothOptions {
    fn default() -> Self {
        SmoothOptions {
            factor: 0.5,
            repeat: 1,
            axes: [true; 3],
            preserve_volume: false,
            pin_boundary: false,
        }
    }
}

/// What [`smooth_vertices`] did.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct SmoothResult {
    /// Vertices that moved (chosen, alive, with neighbours, not pinned).
    pub moved: usize,
    /// Signed volume before (with `preserve_volume`).
    pub volume_before: f64,
    /// Signed volume after (with `preserve_volume`).
    pub volume_after: f64,
    /// Passes whose volume could not be restored (no scale in 0.5..=2 gives
    /// it back, e.g. a flat open sheet with no volume).
    pub volume_unkept: u32,
}

/// Chosen vertices (all live when `None`), deduplicated, ascending.
fn chosen(mesh: &Mesh, vertices: Option<&[VertId]>) -> Vec<u32> {
    match vertices {
        None => mesh.vertices().map(|v| v.raw()).collect(),
        Some(vs) => {
            let mut mark = vec![false; mesh.vertex_slots()];
            for v in vs {
                if mesh.is_vertex_alive(*v) {
                    mark[v.index()] = true;
                }
            }
            (0..mark.len() as u32)
                .filter(|&i| mark[i as usize])
                .collect()
        }
    }
}

/// Smooths `vertices` (all when `None`); see the module docs.
pub fn smooth_vertices(
    mesh: &mut Mesh,
    vertices: Option<&[VertId]>,
    opts: &SmoothOptions,
) -> SmoothResult {
    let mut res = SmoothResult::default();
    let sel: Vec<u32> = chosen(mesh, vertices)
        .into_iter()
        .filter(|&v| {
            mesh.v_he[v as usize] < DEAD
                && !(opts.pin_boundary && mesh.is_boundary_vertex(VertId(v)))
        })
        .collect();
    res.moved = sel.len();
    if sel.is_empty() || opts.repeat == 0 || opts.factor == 0.0 || opts.axes == [false; 3] {
        if opts.preserve_volume {
            res.volume_before = signed_volume(mesh);
            res.volume_after = res.volume_before;
        }
        res.moved = 0;
        return res;
    }
    // Neighbour lists (CSR).
    let mut off = Vec::with_capacity(sel.len() + 1);
    off.push(0u32);
    let mut nb: Vec<u32> = Vec::with_capacity(sel.len() * 6);
    for &v in &sel {
        nb.extend(mesh.vertex_neighbors(VertId(v)).map(|w| w.0));
        off.push(nb.len() as u32);
    }
    let mut vol = opts.preserve_volume.then(|| VolumeSolver::new(mesh, &sel));
    if let Some(s) = &vol {
        res.volume_before = s.v0;
    }
    let f = opts.factor;
    let ax = opts.axes;
    let mut buf = vec![[0.0 as Scalar; 3]; sel.len()];
    for _ in 0..opts.repeat {
        let pos = &mesh.pos;
        fill(&mut buf, |i| {
            let p = pos[sel[i] as usize];
            let (a, b) = (off[i] as usize, off[i + 1] as usize);
            let mut s = [0.0 as Scalar; 3];
            for &w in &nb[a..b] {
                s = add(s, pos[w as usize]);
            }
            let m = scale(s, 1.0 / (b - a) as Scalar);
            let mut q = p;
            for k in 0..3 {
                if ax[k] {
                    q[k] = p[k] + f * (m[k] - p[k]);
                }
            }
            q
        });
        for (i, &v) in sel.iter().enumerate() {
            mesh.pos[v as usize] = buf[i];
        }
        if let Some(s) = &mut vol {
            if !s.restore(mesh, &sel, ax) {
                res.volume_unkept += 1;
            }
        }
    }
    if let Some(s) = &vol {
        res.volume_after = s.volume(mesh);
    }
    res
}

/// Signed volume of the whole mesh, each face fanned from the mean of its
/// corners. For a quad this is the mean of its two diagonal splits, so a
/// bent quad's volume does not depend on how it would be triangulated.
pub fn signed_volume(mesh: &Mesh) -> f64 {
    mesh.faces()
        .map(|f| face_det6(mesh, f.raw(), |v| (p64(mesh.pos[v as usize]), [0.0; 3]))[0])
        .sum::<f64>()
        / 6.0
}

/// 6 x the centre-fan volume of face `f` as a cubic in `s`, each corner
/// `v` given as `a + s b` by `ab(v)`.
fn face_det6(mesh: &Mesh, f: u32, ab: impl Fn(u32) -> ([f64; 3], [f64; 3])) -> [f64; 4] {
    let mut k = [0.0f64; 4];
    let h0 = mesh.f_he[f as usize];
    let (mut ca, mut cb, mut n) = ([0.0f64; 3], [0.0f64; 3], 0.0f64);
    let mut h = h0;
    loop {
        let (a, b) = ab(mesh.he[h as usize].from);
        for i in 0..3 {
            ca[i] += a[i];
            cb[i] += b[i];
        }
        n += 1.0;
        h = mesh.he[h as usize].next;
        if h == h0 {
            break;
        }
    }
    let c = (ca.map(|x| x / n), cb.map(|x| x / n));
    let mut h = h0;
    loop {
        let nx = mesh.he[h as usize].next;
        let (a, b) = (ab(mesh.he[h as usize].from), ab(mesh.he[nx as usize].from));
        k[0] += det(c.0, a.0, b.0);
        k[1] += det(c.1, a.0, b.0) + det(c.0, a.1, b.0) + det(c.0, a.0, b.1);
        k[2] += det(c.1, a.1, b.0) + det(c.1, a.0, b.1) + det(c.0, a.1, b.1);
        k[3] += det(c.1, a.1, b.1);
        h = nx;
        if h == h0 {
            break;
        }
    }
    k
}

fn p64(p: Point3) -> [f64; 3] {
    [p[0] as f64, p[1] as f64, p[2] as f64]
}

fn det(a: [f64; 3], b: [f64; 3], c: [f64; 3]) -> f64 {
    a[0] * (b[1] * c[2] - b[2] * c[1]) - a[1] * (b[0] * c[2] - b[2] * c[0])
        + a[2] * (b[0] * c[1] - b[1] * c[0])
}

/// Restores the start volume after each pass: scales the moved vertices
/// about their centroid. Faces without a moved vertex are a constant part
/// of the volume, summed once.
struct VolumeSolver {
    /// Faces touching a moved vertex.
    faces: Vec<u32>,
    /// Volume x 6 of the other faces.
    fixed6: f64,
    /// Start volume.
    v0: f64,
    /// Moved-vertex mask.
    mark: Vec<bool>,
}

impl VolumeSolver {
    fn new(mesh: &Mesh, sel: &[u32]) -> Self {
        let mut mark = vec![false; mesh.vertex_slots()];
        for &v in sel {
            mark[v as usize] = true;
        }
        let mut faces = Vec::new();
        let mut fixed6 = 0.0;
        let mut all6 = 0.0;
        for f in mesh.faces() {
            let s = face_det6(mesh, f.raw(), |v| (p64(mesh.pos[v as usize]), [0.0; 3]))[0];
            all6 += s;
            if mesh.face_vertices(f).any(|v| mark[v.index()]) {
                faces.push(f.raw());
            } else {
                fixed6 += s;
            }
        }
        VolumeSolver {
            faces,
            fixed6,
            v0: all6 / 6.0,
            mark,
        }
    }

    fn volume(&self, mesh: &Mesh) -> f64 {
        let c = self.cubic(mesh, [0.0; 3], [true; 3]);
        (self.fixed6 + c[0] + c[1] + c[2] + c[3]) / 6.0
    }

    /// Coefficients (x 6) of the touched faces' volume as a cubic in the
    /// scale `s` of the moved vertices about `c`: q = c + s (p - c).
    /// Axes off in `ax` keep their coordinate.
    fn cubic(&self, mesh: &Mesh, c: [f64; 3], ax: [bool; 3]) -> [f64; 4] {
        let mut k = [0.0f64; 4];
        let ab = |v: u32| -> ([f64; 3], [f64; 3]) {
            let p = p64(mesh.pos[v as usize]);
            if self.mark[v as usize] {
                let (mut a, mut b) = (p, [0.0; 3]);
                for i in 0..3 {
                    if ax[i] {
                        (a[i], b[i]) = (c[i], p[i] - c[i]);
                    }
                }
                (a, b)
            } else {
                (p, [0.0; 3])
            }
        };
        for &f in &self.faces {
            let d = face_det6(mesh, f, ab);
            for i in 0..4 {
                k[i] += d[i];
            }
        }
        k
    }

    fn restore(&mut self, mesh: &mut Mesh, sel: &[u32], ax: [bool; 3]) -> bool {
        let mut c = [0.0f64; 3];
        for &v in sel {
            let p = p64(mesh.pos[v as usize]);
            for i in 0..3 {
                c[i] += p[i];
            }
        }
        for x in &mut c {
            *x /= sel.len() as f64;
        }
        let k = self.cubic(mesh, c, ax);
        let target = 6.0 * self.v0 - self.fixed6;
        let g = |s: f64| ((k[3] * s + k[2]) * s + k[1]) * s + k[0] - target;
        let dg = |s: f64| (3.0 * k[3] * s + 2.0 * k[2]) * s + k[1];
        let tol = 1e-12 * (6.0 * self.v0).abs().max(1e-300);
        let mut s = 1.0f64;
        for _ in 0..30 {
            let (y, d) = (g(s), dg(s));
            if y.abs() <= tol || d == 0.0 || !d.is_finite() {
                break;
            }
            s -= y / d;
        }
        if !(0.5..=2.0).contains(&s) || g(s).abs() > 1e-6 * (6.0 * self.v0).abs().max(1e-30) {
            return false;
        }
        for &v in sel {
            let p = &mut mesh.pos[v as usize];
            for i in 0..3 {
                if ax[i] {
                    p[i] = (c[i] + s * (p[i] as f64 - c[i])) as Scalar;
                }
            }
        }
        true
    }
}

/// Moves `vertices` (all when `None`) `distance` along their angle-weighted
/// vertex normals (negative: inwards); `even` keeps offset faces
/// `distance` away (see the module docs). Normals come from the mesh
/// before the move. Returns the number of vertices moved.
pub fn shrink_fatten(
    mesh: &mut Mesh,
    vertices: Option<&[VertId]>,
    distance: Scalar,
    even: bool,
) -> usize {
    let sel: Vec<u32> = chosen(mesh, vertices)
        .into_iter()
        .filter(|&v| mesh.v_he[v as usize] < DEAD)
        .collect();
    if sel.is_empty() || distance == 0.0 {
        return 0;
    }
    let vn = mesh.vertex_normals();
    let fnorm = if even {
        super::normals::face_normals(mesh)
    } else {
        Vec::new()
    };
    let mut d = vec![[0.0 as Scalar; 3]; sel.len()];
    let m = &*mesh;
    fill(&mut d, |i| {
        let v = sel[i];
        let n = vn[v as usize];
        let mut k = distance;
        if even {
            let (mut sw, mut swi) = (0.0f64, 0.0f64);
            for h in m.vertex_outgoing(VertId(v)) {
                let f = m.he[h.index()].face;
                if f == NONE {
                    continue;
                }
                // Corner angle at v in face f: between v->next and v->prev.
                let p = m.pos[v as usize];
                let a = sub(m.pos[m.to_vertex(h).index()], p);
                let pr = m.he[h.index()].prev;
                let b = sub(m.pos[m.he[pr as usize].from as usize], p);
                let ang = (length(cross(a, b)) as f64).atan2(dot(a, b) as f64);
                let c = dot(n, fnorm[f as usize]) as f64;
                if ang > 0.0 && c > 1e-4 {
                    sw += ang;
                    swi += ang / c;
                }
            }
            if sw > 0.0 {
                k = (distance as f64 * swi / sw) as Scalar;
            }
        }
        scale(n, k)
    });
    for (i, &v) in sel.iter().enumerate() {
        let p = &mut mesh.pos[v as usize];
        *p = add(*p, d[i]);
    }
    sel.len()
}

#[cfg(test)]
mod tests;
