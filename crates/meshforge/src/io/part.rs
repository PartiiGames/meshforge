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
