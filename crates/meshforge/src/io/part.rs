//! What the polygon file writers ([`super::obj`], [`super::ply`],
//! [`super::threemf`]) take: meshes with the normals, groups and materials
//! to write.

use crate::attr::{AttrData, AttrDomain, MATERIAL};
use crate::math::Vec3;
use crate::mesh::Mesh;

/// One object to write.
#[derive(Clone, Debug)]
pub struct Part<'a> {
    /// Object name.
    pub name: &'a str,
    /// Geometry in scene space.
    pub mesh: &'a Mesh,
    /// Normals per half-edge slot (`None`: write none).
    pub normals: Option<Vec<Vec3>>,
    /// Group names, and for each face slot the groups it is in (indices
    /// into the names).
    pub groups: Option<(Vec<String>, Vec<Vec<u32>>)>,
}

impl<'a> Part<'a> {
    /// A mesh without normals or groups.
    pub fn new(name: &'a str, mesh: &'a Mesh) -> Part<'a> {
        Part { name, mesh, normals: None, groups: None }
    }

    /// Material index of face slot `f` (`None`: no material).
    pub(crate) fn material(&self, f: usize) -> Option<usize> {
        let l = self.mesh.attr(AttrDomain::Face, MATERIAL)?.as_i32()?;
        usize::try_from(l[f]).ok()
    }

    /// A corner or vertex layer.
    pub(crate) fn layer(&self, name: &str) -> Option<(AttrDomain, &'a AttrData)> {
        [AttrDomain::Corner, AttrDomain::Vertex]
            .into_iter()
            .find_map(|d| self.mesh.attr(d, name).map(|a| (d, a)))
    }
}

/// `p` as written: Y-up as is, or turned to Z-up (`(x, -z, y)`).
#[inline]
pub(crate) fn axes(p: [f32; 3], z_up: bool) -> [f32; 3] {
    if z_up {
        [p[0], if p[2] == 0.0 { 0.0 } else { -p[2] }, p[1]]
    } else {
        p
    }
}

/// Appends what `f(i, out)` writes for `i` in `0..n`, in order; blocks run in
/// parallel with the `rayon` feature (the same bytes either way).
pub(crate) fn lines<F: Fn(usize, &mut Vec<u8>) + Sync + Send>(out: &mut Vec<u8>, n: usize, f: F) {
    #[cfg(feature = "rayon")]
    {
        use rayon::prelude::*;
        // Blocks a thread writes at once; the blocks of one round are held
        // in memory together.
        const BLOCK: usize = 2048;
        const ROUND: usize = 32 * BLOCK;
        if n > BLOCK {
            let mut at = 0;
            while at < n {
                let end = (at + ROUND).min(n);
                let parts: Vec<Vec<u8>> = (0..(end - at).div_ceil(BLOCK))
                    .into_par_iter()
                    .map(|b| {
                        let from = at + b * BLOCK;
                        let mut v = Vec::with_capacity(BLOCK * 40);
                        for i in from..(from + BLOCK).min(end) {
                            f(i, &mut v);
                        }
                        v
                    })
                    .collect();
                out.reserve(parts.iter().map(Vec::len).sum());
                for p in &parts {
                    out.extend_from_slice(p);
                }
                at = end;
            }
            return;
        }
    }
    for i in 0..n {
        f(i, out);
    }
}

/// For each half-edge slot in a face, which distinct value of `l` its corner
/// has (`corner(h)`: index into `l`), and the distinct values in the order
/// the faces first use them. Bitwise: `-0.0` and `0.0` differ.
pub(crate) fn distinct<const N: usize>(
    m: &Mesh,
    l: &[[f32; N]],
    corner: impl Fn(crate::HalfEdgeId) -> usize,
) -> (Vec<u32>, Vec<[f32; N]>) {
    let mut id = vec![0u32; m.halfedge_slots()];
    let mut vals: Vec<[f32; N]> = Vec::new();
    let mut map: crate::hash::FxHashMap<[u32; N], u32> = Default::default();
    // A corner mostly has the value of the last corner seen at its vertex.
    let mut last: Vec<Option<([u32; N], u32)>> = vec![None; m.vertex_slots()];
    for f in m.faces() {
        for h in m.face_halfedges(f) {
            let v = l[corner(h)];
            let bits = v.map(f32::to_bits);
            let at = &mut last[m.from_vertex(h).index()];
            let k = match *at {
                Some((b, k)) if b == bits => k,
                _ => *map.entry(bits).or_insert_with(|| {
                    vals.push(v);
                    vals.len() as u32 - 1
                }),
            };
            *at = Some((bits, k));
            id[h.index()] = k;
        }
    }
    (id, vals)
}

/// `v` written as the shortest text that reads back to the same `f32`.
pub(crate) fn push_f32(out: &mut Vec<u8>, v: f32) {
    use std::io::Write;
    // Whole numbers are common in modelled parts and much cheaper.
    if v.abs() < 1e6 && v == v.trunc() {
        push_int(out, v as i64);
    } else {
        write!(out, "{v}").expect("writes to memory");
    }
}

/// `v` in decimal.
pub(crate) fn push_int(out: &mut Vec<u8>, v: i64) {
    let mut buf = [0u8; 20];
    let mut n = v.unsigned_abs();
    let mut at = buf.len();
    loop {
        at -= 1;
        buf[at] = b'0' + (n % 10) as u8;
        n /= 10;
        if n == 0 {
            break;
        }
    }
    if v < 0 {
        out.push(b'-');
    }
    out.extend_from_slice(&buf[at..]);
}

/// Linear to 8-bit sRGB.
pub(crate) fn to_srgb8(x: f32) -> u8 {
    let x = if x.is_finite() { x.clamp(0.0, 1.0) } else { 0.0 };
    let y = if x <= 0.003_130_8 {
        x * 12.92
    } else {
        1.055 * libm::powf(x, 1.0 / 2.4) - 0.055
    };
    (y * 255.0 + 0.5) as u8
}

/// 8-bit sRGB to linear.
pub(crate) fn from_srgb8(b: u8) -> f32 {
    let x = b as f32 / 255.0;
    if x <= 0.040_45 {
        x / 12.92
    } else {
        libm::powf((x + 0.055) / 1.055, 2.4)
    }
}

/// Linear 0..1 to 8 bits (alpha).
pub(crate) fn to_unorm8(x: f32) -> u8 {
    let x = if x.is_finite() { x.clamp(0.0, 1.0) } else { 1.0 };
    (x * 255.0 + 0.5) as u8
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn blocks_keep_the_order() {
        for n in [0usize, 1, 2048, 2049, 70_000] {
            let (mut a, mut b) = (b"x".to_vec(), b"x".to_vec());
            lines(&mut a, n, |i, o| push_int(o, i as i64));
            (0..n).for_each(|i| push_int(&mut b, i as i64));
            assert!(a == b, "{n}");
        }
    }

    #[test]
    fn distinct_values_in_first_use_order() {
        let m = Mesh::cube(1.0);
        let l: Vec<[f32; 1]> = (0..m.halfedge_slots()).map(|h| [(h % 3) as f32]).collect();
        let (id, vals) = distinct(&m, &l, |h| h.index());
        assert_eq!(vals.len(), 3);
        let mut seen = 0;
        for h in m.faces().flat_map(|f| m.face_halfedges(f).collect::<Vec<_>>()) {
            assert_eq!(vals[id[h.index()] as usize], l[h.index()]);
            assert!(id[h.index()] <= seen);
            seen = seen.max(id[h.index()] + 1);
        }
    }

    #[test]
    fn numbers_and_colours() {
        let mut o = Vec::new();
        for v in [0.0, -0.0, -12.0, 0.1, 1e-7, 123456.0, 1.5e9] {
            push_f32(&mut o, v);
            o.push(b' ');
        }
        let s = String::from_utf8(o).unwrap();
        let back: Vec<f32> = s.split_whitespace().map(|x| x.parse().unwrap()).collect();
        assert_eq!(back, [0.0, 0.0, -12.0, 0.1, 1e-7, 123456.0, 1.5e9]);
        assert!((0..=255u8).all(|b| to_srgb8(from_srgb8(b)) == b));
    }
}
