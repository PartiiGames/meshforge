//! Shape keys (morph targets): named offsets of a mesh's vertices, blended
//! on top of its basis shape by weight.
//!
//! The mesh's own positions are the **basis**. Each key keeps one offset
//! per vertex slot from the basis in a vertex attribute layer named
//! [`LAYER_PREFIX`]`<name>` (`Vec3`), so the offsets follow the vertices
//! through every edit that keeps vertex attributes, and moving the basis
//! moves every key with it. Vertices an edit adds take the offsets its
//! attribute rule gives them: `subdivide` (and other ops that interpolate
//! vertex layers) interpolates the keys with the vertices, so a subdivided
//! key keeps its shape; ops that copy or zero-fill layers copy or zero
//! them. Edits that rotate or scale vertices (`transform`) turn and scale
//! the offsets of those vertices, and `mirror` reflects them on the
//! mirrored half. The key's settings ([`ShapeKey`]: value,
//! slider range, mute, the key it is relative to) are kept next to the mesh
//! (on [`crate::scene::Object::shape_keys`] or a session object).
//!
//! Blending is Blender's relative blend: each unmuted key adds
//! `value · (key − relative key)`, where the relative key is the basis
//! unless [`ShapeKey::relative_to`] names another key. glTF morph targets
//! are the same thing with every key relative to the basis.

use crate::attr::{AttrData, AttrDomain};
use crate::hash::FxHashMap;
use crate::math::Point3;
use crate::Mesh;

/// Prefix of the vertex layers that hold shape-key offsets.
pub const LAYER_PREFIX: &str = "shape_key:";

/// Largest number of shape keys on one object.
pub const MAX_SHAPE_KEYS: usize = 256;

/// Most shape-key offsets (vertex slots x keys) on one object, 12 bytes
/// each (768 MiB): checked before `shape_key_add`, `shape_key_mirror`,
/// `join` and glTF import.
pub const MAX_SHAPE_KEY_OFFSETS: u64 = 1 << 26;

/// The vertex layer holding key `name`'s offsets.
pub fn layer_name(name: &str) -> String {
    format!("{LAYER_PREFIX}{name}")
}

/// One shape key's settings (its offsets live in the mesh, see the module
/// docs).
#[derive(Clone, Debug, PartialEq)]
pub struct ShapeKey {
    /// Unique name on its object.
    pub name: String,
    /// Weight in the blend, clamped to `slider_min..=slider_max`.
    pub value: f32,
    /// The key this one is relative to (`None`: the basis).
    pub relative_to: Option<String>,
    /// Smallest value (default 0).
    pub slider_min: f32,
    /// Largest value (default 1).
    pub slider_max: f32,
    /// Left out of the blend.
    pub mute: bool,
}

impl ShapeKey {
    /// A key at value 0, relative to the basis, slider 0..=1.
    pub fn new(name: &str) -> Self {
        ShapeKey {
            name: name.to_string(),
            value: 0.0,
            relative_to: None,
            slider_min: 0.0,
            slider_max: 1.0,
            mute: false,
        }
    }
}

/// Key `name`'s offsets from the basis, one per vertex slot (`None` if the
/// mesh has no such layer, e.g. an edit dropped it).
pub fn offsets<'a>(mesh: &'a Mesh, name: &str) -> Option<&'a [[f32; 3]]> {
    mesh.attr(AttrDomain::Vertex, &layer_name(name))?
        .as_vec3()
}

/// Stores key `name`'s offsets (one per vertex slot). Returns false (and
/// changes nothing) when the length differs from the vertex slot count.
pub fn set_offsets(mesh: &mut Mesh, name: &str, d: Vec<[f32; 3]>) -> bool {
    mesh.set_attr(AttrDomain::Vertex, &layer_name(name), AttrData::Vec3(d))
        .is_ok()
}

/// Removes key `name`'s offsets layer.
pub fn remove_offsets(mesh: &mut Mesh, name: &str) {
    mesh.discard_attr(AttrDomain::Vertex, &layer_name(name));
}

/// Renames key `from`'s layer to `to` (the layer moves to the end of the
/// layer list). False if `from` has no layer.
pub fn rename_offsets(mesh: &mut Mesh, from: &str, to: &str) -> bool {
    match mesh.remove_attr(AttrDomain::Vertex, &layer_name(from)) {
        Some(d) => mesh.set_attr(AttrDomain::Vertex, &layer_name(to), d).is_ok(),
        None => false,
    }
}

/// Offsets that make `target` (positions per vertex slot) from the basis.
pub fn offsets_to(mesh: &Mesh, target: &[Point3]) -> Vec<[f32; 3]> {
    mesh.positions()
        .iter()
        .zip(target)
        .map(|(p, q)| [q[0] - p[0], q[1] - p[1], q[2] - p[2]])
        .collect()
}

/// Key `i`'s contribution per unit value: its offsets minus its relative
/// key's (`None` if its layer is missing; a missing or unknown relative key
/// counts as the basis).
pub fn effective_offsets(mesh: &Mesh, keys: &[ShapeKey], i: usize) -> Option<Vec<[f32; 3]>> {
    let k = keys.get(i)?;
    let d = offsets(mesh, &k.name)?;
    let rel = k
        .relative_to
        .as_deref()
        .filter(|r| *r != k.name)
        .and_then(|r| offsets(mesh, r));
    Some(match rel {
        Some(r) => d
            .iter()
            .zip(r)
            .map(|(a, b)| [a[0] - b[0], a[1] - b[1], a[2] - b[2]])
            .collect(),
        None => d.to_vec(),
    })
}

/// One key's part of the blend: `(weight, offsets, relative offsets)`.
type Contribution<'a> = (f32, &'a [[f32; 3]], Option<&'a [[f32; 3]]>);

/// The keys that move the blend: unmuted, a non-zero clamped value and an
/// offsets layer.
fn contributions<'a>(mesh: &'a Mesh, keys: &[ShapeKey]) -> Vec<Contribution<'a>> {
    keys.iter()
        .filter(|k| !k.mute)
        .filter_map(|k| {
            let w = clamp_value(k, k.value);
            if w == 0.0 {
                return None;
            }
            let d = offsets(mesh, &k.name)?;
            let rel = k
                .relative_to
                .as_deref()
                .filter(|r| *r != k.name)
                .and_then(|r| offsets(mesh, r));
            Some((w, d, rel))
        })
        .collect()
}

/// `v` clamped to `k`'s slider range (a non-finite value counts as 0).
pub fn clamp_value(k: &ShapeKey, v: f32) -> f32 {
    if !v.is_finite() {
        return 0.0;
    }
    let (lo, hi) = (k.slider_min.min(k.slider_max), k.slider_max.max(k.slider_min));
    v.clamp(lo, hi)
}

/// Whether the blend differs from the basis (some unmuted key with a
/// non-zero value and offsets).
pub fn is_active(mesh: &Mesh, keys: &[ShapeKey]) -> bool {
    !contributions(mesh, keys).is_empty()
}

/// Vertices per block of the blend (cache-sized: a block's positions and
/// one key's offsets stay in L1/L2 across the keys).
const BLOCK: usize = 2048;

/// The blended positions, one per vertex slot: the basis plus, for every
/// unmuted key, `value · (offsets − relative offsets)`. Keys are added in
/// their order, per vertex, so the result does not depend on threading.
pub fn blend(mesh: &Mesh, keys: &[ShapeKey]) -> Vec<Point3> {
    let mut out = mesh.positions().to_vec();
    blend_into(mesh, keys, &mut out);
    out
}

/// [`blend`] into `out`, which holds the basis positions on entry.
pub fn blend_into(mesh: &Mesh, keys: &[ShapeKey], out: &mut [Point3]) {
    let c = contributions(mesh, keys);
    if c.is_empty() {
        return;
    }
    let run = |start: usize, block: &mut [Point3]| {
        let end = start + block.len();
        for (w, d, rel) in &c {
            let d = &d[start..end.min(d.len())];
            match rel {
                Some(r) => {
                    let r = &r[start..end.min(r.len())];
                    for ((p, a), b) in block.iter_mut().zip(d).zip(r) {
                        p[0] += w * (a[0] - b[0]);
                        p[1] += w * (a[1] - b[1]);
                        p[2] += w * (a[2] - b[2]);
                    }
                }
                None => {
                    for (p, a) in block.iter_mut().zip(d) {
                        p[0] += w * a[0];
                        p[1] += w * a[1];
                        p[2] += w * a[2];
                    }
                }
            }
        }
    };
    #[cfg(feature = "rayon")]
    {
        use rayon::prelude::*;
        if out.len() >= 4 * BLOCK {
            out.par_chunks_mut(BLOCK)
                .enumerate()
                .for_each(|(i, b)| run(i * BLOCK, b));
            return;
        }
    }
    for (i, b) in out.chunks_mut(BLOCK).enumerate() {
        run(i * BLOCK, b);
    }
}

/// For every vertex slot, the live vertex whose basis position mirrors it
/// across the plane `axis = 0` (0 = X, 1 = Y, 2 = Z) within `tolerance`
/// (`u32::MAX` when none does, and for dead slots); vertices on the plane
/// map to themselves. Returns the map and how many live vertices found no
/// partner.
pub fn mirror_map(mesh: &Mesh, axis: usize, tolerance: f32) -> (Vec<u32>, usize) {
    let p = mesh.positions();
    let tol = tolerance.max(1e-12);
    let cell = |q: [f32; 3]| q.map(|x| libm::floorf(x / tol) as i64);
    let mut grid: FxHashMap<[i64; 3], Vec<u32>> = FxHashMap::default();
    for v in mesh.vertices() {
        grid.entry(cell(p[v.index()])).or_default().push(v.raw());
    }
    let mut map = vec![u32::MAX; p.len()];
    let mut unmatched = 0;
    for v in mesh.vertices() {
        let mut q = p[v.index()];
        q[axis] = -q[axis];
        let c = cell(q);
        let mut best: Option<(f32, u32)> = None;
        for dx in -1..=1 {
            for dy in -1..=1 {
                for dz in -1..=1 {
                    let Some(list) = grid.get(&[c[0] + dx, c[1] + dy, c[2] + dz]) else {
                        continue;
                    };
                    for &u in list {
                        let r = p[u as usize];
                        let d2 = (r[0] - q[0]).powi(2) + (r[1] - q[1]).powi(2) + (r[2] - q[2]).powi(2);
                        if d2 <= tol * tol && best.is_none_or(|(b, bu)| d2 < b || (d2 == b && u < bu)) {
                            best = Some((d2, u));
                        }
                    }
                }
            }
        }
        match best {
            Some((_, u)) => map[v.index()] = u,
            None => unmatched += 1,
        }
    }
    (map, unmatched)
}

/// Applies the linear map `lin` (rows; a rotation and scale, no
/// translation) to every shape-key offset of `mesh`, for the vertex slots
/// `verts` (`None`: all). Edits that turn or scale vertices call this so
/// the keys turn and scale with them. Returns whether the mesh has keys.
pub fn transform_offsets(mesh: &mut Mesh, lin: &[[f32; 3]; 3], verts: Option<&[u32]>) -> bool {
    let mut any = false;
    for (n, d) in &mut mesh.vattrs.layers {
        if !n.starts_with(LAYER_PREFIX) {
            continue;
        }
        let AttrData::Vec3(o) = &mut **d else { continue };
        any = true;
        let f = |x: [f32; 3]| -> [f32; 3] {
            core::array::from_fn(|i| lin[i][0] * x[0] + lin[i][1] * x[1] + lin[i][2] * x[2])
        };
        match verts {
            Some(vs) => {
                for &v in vs {
                    if let Some(x) = o.get_mut(v as usize) {
                        *x = f(*x);
                    }
                }
            }
            None => o.iter_mut().for_each(|x| *x = f(*x)),
        }
    }
    any
}

/// Whether `mesh` holds any shape-key offset layer.
pub fn has_offsets(mesh: &Mesh) -> bool {
    mesh.vattrs.layers.iter().any(|(n, _)| n.starts_with(LAYER_PREFIX))
}

/// Offsets mirrored across `axis`: each vertex takes its mirror partner's
/// offset with the `axis` component negated; a vertex without a partner
/// keeps its own offset.
pub fn mirror_offsets(d: &[[f32; 3]], map: &[u32], axis: usize) -> Vec<[f32; 3]> {
    (0..d.len())
        .map(|v| match map.get(v).copied() {
            Some(u) if u != u32::MAX && (u as usize) < d.len() => {
                let mut o = d[u as usize];
                o[axis] = -o[axis];
                o
            }
            _ => d[v],
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn grid() -> Mesh {
        // 3 x 2 quads across x = 0: x in {-1, 0, 1, ...}.
        let pos: Vec<[f32; 3]> = (0..3)
            .flat_map(|j| (0..4).map(move |i| [i as f32 - 1.5, j as f32, 0.0]))
            .collect();
        let mut quads = Vec::new();
        for j in 0..2u32 {
            for i in 0..3u32 {
                let a = j * 4 + i;
                quads.push(vec![a, a + 1, a + 5, a + 4]);
            }
        }
        let faces: Vec<&[u32]> = quads.iter().map(|q| q.as_slice()).collect();
        Mesh::from_polygons(&pos, &faces).unwrap()
    }

    #[test]
    fn blend_relative_and_mute() {
        let mut m = grid();
        let n = m.vertex_slots();
        assert!(set_offsets(&mut m, "up", vec![[0.0, 0.0, 1.0]; n]));
        assert!(set_offsets(&mut m, "up2", vec![[0.0, 0.0, 3.0]; n]));
        assert!(!set_offsets(&mut m, "bad", vec![[0.0; 3]; n + 1]));
        let mut keys = vec![ShapeKey::new("up"), ShapeKey::new("up2")];
        assert!(!is_active(&m, &keys));
        assert_eq!(blend(&m, &keys), m.positions());
        keys[0].value = 0.5;
        let b = blend(&m, &keys);
        assert!(b.iter().all(|p| p[2] == 0.5));
        // up2 relative to up: adds value * (3 - 1).
        keys[1].value = 1.0;
        keys[1].relative_to = Some("up".into());
        let b = blend(&m, &keys);
        assert!(b.iter().all(|p| p[2] == 2.5), "{:?}", b[0]);
        assert_eq!(effective_offsets(&m, &keys, 1).unwrap()[0], [0.0, 0.0, 2.0]);
        keys[1].mute = true;
        assert!(blend(&m, &keys).iter().all(|p| p[2] == 0.5));
        // Values clamp to the slider range.
        keys[0].value = 4.0;
        assert!(blend(&m, &keys).iter().all(|p| p[2] == 1.0));
        keys[0].slider_max = 10.0;
        assert!(blend(&m, &keys).iter().all(|p| p[2] == 4.0));
        // A key whose layer is gone counts as nothing.
        remove_offsets(&mut m, "up");
        assert!(!is_active(&m, &keys));
    }

    #[test]
    fn blend_blocks_match_a_plain_sum() {
        // More vertices than one block, odd count.
        let n = 3 * BLOCK + 17;
        let pos: Vec<[f32; 3]> = (0..n).map(|i| [(i / 2) as f32 * 0.01, (i % 2) as f32, 0.0]).collect();
        let tris: Vec<u32> = (0..(n as u32 - 2))
            .flat_map(|i| if i % 2 == 0 { [i, i + 2, i + 1] } else { [i, i + 1, i + 2] })
            .collect();
        let mut m = Mesh::from_triangles(&pos, &tris).unwrap();
        let nv = m.vertex_slots();
        let mut keys = Vec::new();
        for k in 0..5 {
            let d: Vec<[f32; 3]> = (0..nv).map(|i| [((i * 7 + k) % 13) as f32 * 0.01, k as f32, 0.5]).collect();
            set_offsets(&mut m, &format!("k{k}"), d);
            let mut s = ShapeKey::new(&format!("k{k}"));
            s.value = 0.1 + k as f32 * 0.2;
            keys.push(s);
        }
        let b = blend(&m, &keys);
        for (v, q) in b.iter().enumerate() {
            let mut p = m.positions()[v];
            for (k, s) in keys.iter().enumerate() {
                let d = offsets(&m, &format!("k{k}")).unwrap()[v];
                for c in 0..3 {
                    p[c] += s.value * d[c];
                }
            }
            assert_eq!(p, *q, "vertex {v}");
        }
    }

    #[test]
    fn mirror_by_position() {
        let mut m = grid();
        let (map, unmatched) = mirror_map(&m, 0, 1e-4);
        assert_eq!(unmatched, 0);
        // x = -1.5 <-> x = 1.5 on the same row.
        assert_eq!(map[0], 3);
        assert_eq!(map[3], 0);
        assert_eq!(map[1], 2);
        // A vertex nudged off its mirror spot loses its partner.
        let p = m.positions()[0];
        m.positions_mut()[0] = [p[0] - 0.01, p[1], p[2]];
        let (map, unmatched) = mirror_map(&m, 0, 1e-4);
        assert_eq!(unmatched, 2);
        assert_eq!(map[3], u32::MAX);
        // Offsets: partner's, with x negated.
        let n = m.vertex_slots();
        let mut d = vec![[0.0; 3]; n];
        d[1] = [0.2, 0.0, 1.0];
        let md = mirror_offsets(&d, &map, 0);
        assert_eq!(md[2], [-0.2, 0.0, 1.0]);
        assert_eq!(md[1], [0.0; 3]);
        // Unmatched vertices keep their own.
        d[0] = [0.0, 0.5, 0.0];
        assert_eq!(mirror_offsets(&d, &map, 0)[0], [0.0, 0.5, 0.0]);
    }

    #[test]
    fn rename_and_offsets_to() {
        let mut m = grid();
        let target: Vec<[f32; 3]> = m.positions().iter().map(|p| [p[0], p[1], p[2] + 2.0]).collect();
        let d = offsets_to(&m, &target);
        assert!(set_offsets(&mut m, "a", d));
        assert!(rename_offsets(&mut m, "a", "b"));
        assert!(offsets(&m, "a").is_none());
        assert_eq!(offsets(&m, "b").unwrap()[0], [0.0, 0.0, 2.0]);
        assert!(!rename_offsets(&mut m, "zz", "y"));
    }
}
