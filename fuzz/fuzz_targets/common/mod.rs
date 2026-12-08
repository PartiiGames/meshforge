//! Shared input decoding and invariant checks for the fuzz targets.
#![allow(dead_code)]

use meshforge::attr::{AttrData, AttrDomain};
use meshforge::command::Session;
use meshforge::Mesh;

/// Reads structured values from fuzzer bytes; zeros once exhausted.
pub struct Bytes<'a> {
    it: std::slice::Iter<'a, u8>,
}

impl<'a> Bytes<'a> {
    pub fn new(data: &'a [u8]) -> Self {
        Bytes { it: data.iter() }
    }
    pub fn u8(&mut self) -> u8 {
        self.it.next().copied().unwrap_or(0)
    }
    pub fn u16(&mut self) -> u16 {
        u16::from_le_bytes([self.u8(), self.u8()])
    }
    pub fn bool(&mut self) -> bool {
        self.u8() & 1 == 1
    }
    /// `n` in `0..m`.
    pub fn below(&mut self, m: usize) -> usize {
        if m == 0 {
            0
        } else {
            self.u16() as usize % m
        }
    }
    /// A value on a coarse grid in `[lo, hi]` (17 steps, so exact repeats,
    /// coplanar faces and endpoints are common), or with tag 0xff the raw
    /// f32 bits (NaN, inf, huge, tiny).
    pub fn f32_in(&mut self, lo: f32, hi: f32) -> f32 {
        let t = self.u8();
        if t == 0xff {
            f32::from_le_bytes([self.u8(), self.u8(), self.u8(), self.u8()])
        } else {
            lo + (hi - lo) * (t % 17) as f32 / 16.0
        }
    }
    /// Like [`Bytes::f32_in`], never non-finite.
    pub fn finite_in(&mut self, lo: f32, hi: f32) -> f32 {
        let t = self.u8();
        lo + (hi - lo) * (t % 17) as f32 / 16.0
    }
    pub fn rest(&mut self) -> &'a [u8] {
        self.it.as_slice()
    }
    pub fn is_empty(&self) -> bool {
        self.it.len() == 0
    }
}

/// A small closed primitive picked by the input (all closed 2-manifolds).
pub fn closed_primitive(b: &mut Bytes) -> Mesh {
    let seg = 3 + b.below(14) as u32;
    let rings = 2 + b.below(8) as u32;
    match b.u8() % 6 {
        0 => Mesh::cube(b.finite_in(0.25, 2.0)),
        1 => Mesh::uv_sphere(b.finite_in(0.25, 1.5), seg, rings),
        2 => Mesh::cylinder(b.finite_in(0.1, 1.0), b.finite_in(0.25, 2.0), seg, true),
        3 => Mesh::cone(b.finite_in(0.1, 1.0), b.finite_in(0.25, 2.0), seg, true),
        4 => Mesh::torus(
            b.finite_in(0.5, 1.0),
            b.finite_in(0.05, 0.4),
            seg,
            rings + 1,
        ),
        _ => Mesh::capsule(b.finite_in(0.1, 0.6), b.finite_in(0.0, 1.5), seg, rings),
    }
}

/// Any small primitive, including open ones (grid, uncapped tube).
pub fn any_primitive(b: &mut Bytes) -> Mesh {
    match b.u8() % 4 {
        0 => Mesh::grid(
            1 + b.below(8) as u32,
            1 + b.below(8) as u32,
            b.finite_in(0.1, 2.0),
            b.finite_in(0.1, 2.0),
        ),
        1 => Mesh::cylinder(
            b.finite_in(0.1, 1.0),
            b.finite_in(0.25, 2.0),
            3 + b.below(14) as u32,
            false,
        ),
        _ => closed_primitive(b),
    }
}

/// Rotation (XYZ Euler, coarse angles), positive non-uniform scale and
/// translation applied to every vertex. Orientation is preserved.
pub fn transform(m: &mut Mesh, b: &mut Bytes) {
    let ang = |b: &mut Bytes| (b.u8() % 24) as f32 * 15f32.to_radians();
    let (rx, ry, rz) = (ang(b), ang(b), ang(b));
    let s = [
        b.finite_in(0.25, 2.0),
        b.finite_in(0.25, 2.0),
        b.finite_in(0.25, 2.0),
    ];
    let t = [
        b.finite_in(-1.0, 1.0),
        b.finite_in(-1.0, 1.0),
        b.finite_in(-1.0, 1.0),
    ];
    for p in m.positions_mut() {
        let mut q = [p[0] * s[0], p[1] * s[1], p[2] * s[2]];
        let (sn, cs) = rx.sin_cos();
        q = [q[0], cs * q[1] - sn * q[2], sn * q[1] + cs * q[2]];
        let (sn, cs) = ry.sin_cos();
        q = [cs * q[0] + sn * q[2], q[1], -sn * q[0] + cs * q[2]];
        let (sn, cs) = rz.sin_cos();
        q = [cs * q[0] - sn * q[1], sn * q[0] + cs * q[1], q[2]];
        *p = [q[0] + t[0], q[1] + t[1], q[2] + t[2]];
    }
}

/// Structural validity, finite positions and finite float attributes.
pub fn check_mesh(m: &Mesh, what: &str) {
    if let Err(e) = m.validate() {
        panic!("{what}: invalid mesh: {e:?}");
    }
    for d in [AttrDomain::Vertex, AttrDomain::Face, AttrDomain::Corner] {
        for name in m.attr_names(d) {
            let Some(a) = m.attr(d, name) else { continue };
            let finite = match a {
                AttrData::F32(v) => v.iter().all(|x| x.is_finite()),
                AttrData::Vec2(v) => v.iter().flatten().all(|x| x.is_finite()),
                AttrData::Vec3(v) => v.iter().flatten().all(|x| x.is_finite()),
                AttrData::Vec4(v) => v.iter().flatten().all(|x| x.is_finite()),
                AttrData::I32(_) => true,
            };
            assert!(finite, "{what}: non-finite value in {d:?} layer {name}");
        }
    }
}

/// No boundary edges.
pub fn is_closed(m: &Mesh) -> bool {
    m.edges().all(|e| !m.is_boundary_edge(e))
}

pub fn tris(m: &Mesh) -> usize {
    m.faces().map(|f| m.face_degree(f).saturating_sub(2)).sum()
}

/// Signed volume (divergence theorem over the fan triangulation).
pub fn volume(m: &Mesh) -> f64 {
    let p = m.positions();
    m.to_triangles()
        .iter()
        .map(|t| {
            let [a, b, c] = t.map(|i| p[i as usize].map(|x| x as f64));
            (a[0] * (b[1] * c[2] - b[2] * c[1]) - a[1] * (b[0] * c[2] - b[2] * c[0])
                + a[2] * (b[0] * c[1] - b[1] * c[0]))
                / 6.0
        })
        .sum()
}

/// Session invariants: every object (cage and evaluated) is valid and within
/// the per-object face budget, and all objects together within the total.
pub fn check_session(s: &Session, what: &str) {
    let mut total = 0u64;
    for o in s.objects() {
        check_mesh(&o.mesh, &format!("{what}: object {}", o.name));
        let ev = o.evaluated();
        check_mesh(&ev, &format!("{what}: object {} (evaluated)", o.name));
        let (cage, evf) = (o.mesh.num_faces() as u64, ev.num_faces() as u64);
        assert!(
            cage <= s.max_faces() && evf <= s.max_faces(),
            "{what}: object {} has {cage} faces ({evf} evaluated), over max_faces {}",
            o.name,
            s.max_faces()
        );
        total += evf;
        if let Some(h) = &o.hair {
            h.curves
                .validate()
                .unwrap_or_else(|e| panic!("{what}: hair object {}: {e}", o.name));
            assert!(
                h.curves.num_points() as u64 <= meshforge::strands::MAX_POINTS,
                "{what}: hair object {} over the point cap",
                o.name
            );
        }
    }
    assert!(
        total <= s.max_total_faces(),
        "{what}: {total} faces in all, over max_total_faces {}",
        s.max_total_faces()
    );
}

/// Comparable state of a session: per object name, mesh, modifier stack and
/// hair strands (selection excluded: it is not part of every undo step).
pub fn snapshot(s: &Session) -> Vec<(String, Mesh, String)> {
    s.objects()
        .iter()
        .map(|o| {
            (
                o.name.clone(),
                o.mesh.clone(),
                format!(
                    "{:?} {:?}",
                    o.modifiers.entries(),
                    o.hair.as_ref().map(|h| &h.curves)
                ),
            )
        })
        .collect()
}

/// Standard base64 (the library's encoder is crate-private).
pub fn base64(data: &[u8]) -> String {
    const A: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut s = String::with_capacity(data.len().div_ceil(3) * 4);
    for c in data.chunks(3) {
        let n = (c[0] as u32) << 16
            | (*c.get(1).unwrap_or(&0) as u32) << 8
            | *c.get(2).unwrap_or(&0) as u32;
        for i in 0..4 {
            if i <= c.len() {
                s.push(A[(n >> (18 - 6 * i)) as usize & 63] as char);
            } else {
                s.push('=');
            }
        }
    }
    s
}

/// A pseudo-random subset of `0..n` picked by two input bytes (density and
/// seed), so selections of any size cost two bytes.
pub fn subset(b: &mut Bytes, n: usize) -> Vec<usize> {
    let density = b.u8() as u32;
    let mut x = 0x9e37_79b9u32 ^ (b.u8() as u32).wrapping_mul(0x85eb_ca6b);
    (0..n)
        .filter(|_| {
            x ^= x << 13;
            x ^= x >> 17;
            x ^= x << 5;
            (x & 255) < density
        })
        .collect()
}
