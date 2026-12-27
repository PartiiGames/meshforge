//! Generic attribute layers.
//!
//! A mesh has three attribute domains. Each domain holds any number of named
//! layers, and every layer in a domain has exactly one value per *slot* of that
//! domain (including deleted slots, which hold stale values until
//! [`Mesh::compact`](crate::Mesh::compact)):
//!
//! | domain | indexed by | slot count |
//! |---|---|---|
//! | [`AttrDomain::Vertex`] | [`VertId`](crate::VertId) | `vertex_slots()` |
//! | [`AttrDomain::Corner`] | [`HalfEdgeId`](crate::HalfEdgeId) | `halfedge_slots()` |
//! | [`AttrDomain::Face`]   | [`FaceId`](crate::FaceId) | `face_slots()` |
//!
//! A face corner is identified by the half-edge that *leaves* the corner's
//! vertex inside that face, so corner values live on half-edges; boundary
//! half-edges carry unused values.
//!
//! Positions are not a layer (they are always present); skin weights are not a
//! layer either (they are sparse, see [`SkinWeights`](crate::SkinWeights)).

/// Conventional layer name for normals (corner or vertex domain).
pub const NORMAL: &str = "normal";
/// Conventional layer name for the first UV set (corner domain). Further sets: `uv1`, `uv2`, ...
pub const UV0: &str = "uv0";
/// Conventional layer name for the first colour set (corner or vertex domain, `Vec4` RGBA linear).
pub const COLOR0: &str = "color0";
/// Conventional face layer holding a material/primitive index (`I32`, -1 = none).
pub const MATERIAL: &str = "material";
/// Conventional layer name for tangents (corner or vertex domain, `Vec4`:
/// `xyz` along `+u`, `w` the bitangent sign), exported as glTF `TANGENT`.
pub const TANGENT: &str = "tangent";
/// Conventional face layer holding flat shading (`I32`, non-zero = the face
/// is flat-shaded; Blender's `sharp_face`). Its presence marks a mesh that
/// carries shading state (see [`crate::ops::has_shading`]).
pub const SHARP_FACE: &str = "sharp_face";

/// Name of UV set `n` (`uv0`, `uv1`, ...).
pub fn uv_name(n: usize) -> String {
    format!("uv{n}")
}

/// Name of colour set `n` (`color0`, `color1`, ...).
pub fn color_name(n: usize) -> String {
    format!("color{n}")
}

/// Which mesh element an attribute layer is attached to.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum AttrDomain {
    /// One value per vertex.
    Vertex,
    /// One value per face corner (stored per half-edge).
    Corner,
    /// One value per face.
    Face,
}

/// Element type of a layer.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum AttrKind {
    /// `f32`
    F32,
    /// `[f32; 2]`
    Vec2,
    /// `[f32; 3]`
    Vec3,
    /// `[f32; 4]`
    Vec4,
    /// `i32`
    I32,
}

/// Storage of one attribute layer: a flat vector of values.
#[derive(Clone, Debug, PartialEq)]
pub enum AttrData {
    /// `f32` values.
    F32(Vec<f32>),
    /// `[f32; 2]` values (e.g. UVs).
    Vec2(Vec<[f32; 2]>),
    /// `[f32; 3]` values (e.g. normals).
    Vec3(Vec<[f32; 3]>),
    /// `[f32; 4]` values (e.g. colours, tangents).
    Vec4(Vec<[f32; 4]>),
    /// `i32` values (e.g. material index).
    I32(Vec<i32>),
}

macro_rules! each {
    ($s:expr, $v:ident => $e:expr) => {
        match $s {
            AttrData::F32($v) => $e,
            AttrData::Vec2($v) => $e,
            AttrData::Vec3($v) => $e,
            AttrData::Vec4($v) => $e,
            AttrData::I32($v) => $e,
        }
    };
}

macro_rules! map_each {
    ($s:expr, $v:ident => $e:expr) => {
        match $s {
            AttrData::F32($v) => AttrData::F32($e),
            AttrData::Vec2($v) => AttrData::Vec2($e),
            AttrData::Vec3($v) => AttrData::Vec3($e),
            AttrData::Vec4($v) => AttrData::Vec4($e),
            AttrData::I32($v) => AttrData::I32($e),
        }
    };
}

impl AttrData {
    /// A layer of `len` default (zero) values.
    pub fn new(kind: AttrKind, len: usize) -> Self {
        match kind {
            AttrKind::F32 => AttrData::F32(vec![0.0; len]),
            AttrKind::Vec2 => AttrData::Vec2(vec![[0.0; 2]; len]),
            AttrKind::Vec3 => AttrData::Vec3(vec![[0.0; 3]; len]),
            AttrKind::Vec4 => AttrData::Vec4(vec![[0.0; 4]; len]),
            AttrKind::I32 => AttrData::I32(vec![0; len]),
        }
    }

    /// Element type.
    pub fn kind(&self) -> AttrKind {
        match self {
            AttrData::F32(_) => AttrKind::F32,
            AttrData::Vec2(_) => AttrKind::Vec2,
            AttrData::Vec3(_) => AttrKind::Vec3,
            AttrData::Vec4(_) => AttrKind::Vec4,
            AttrData::I32(_) => AttrKind::I32,
        }
    }

    /// Number of values.
    pub fn len(&self) -> usize {
        each!(self, v => v.len())
    }

    /// True if there are no values.
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// Resizes to `len`, filling new slots with zero.
    pub fn resize(&mut self, len: usize) {
        each!(self, v => v.resize(len, Default::default()))
    }

    /// Room for `extra` more values, grown as `mesh::edit::grow` does.
    pub(crate) fn reserve_grow(&mut self, extra: usize) {
        each!(self, v => crate::mesh::edit::grow(v, extra))
    }

    /// Appends a copy of value `src` (used by ops that split an element).
    pub fn push_copy(&mut self, src: usize) {
        each!(self, v => { let x = v[src]; v.push(x) })
    }

    /// Writes `values[i]` to slot `to[i]` (what [`gather`](Self::gather)
    /// with `to` read, back in place).
    pub(crate) fn scatter(&mut self, to: &[u32], values: &AttrData) {
        macro_rules! put {
            ($($kind:ident),*) => {
                match (self, values) {
                    $((AttrData::$kind(d), AttrData::$kind(s)) => {
                        for (&i, &x) in to.iter().zip(s) {
                            d[i as usize] = x;
                        }
                    })*
                    _ => unreachable!("values of the same layer"),
                }
            };
        }
        put!(F32, Vec2, Vec3, Vec4, I32)
    }

    /// Copies value `src` into slot `dst`.
    pub fn copy_value(&mut self, src: usize, dst: usize) {
        each!(self, v => v[dst] = v[src])
    }

    /// True if values `a` and `b` are bitwise equal.
    pub fn values_equal(&self, a: usize, b: usize) -> bool {
        match self {
            AttrData::F32(v) => v[a].to_bits() == v[b].to_bits(),
            AttrData::Vec2(v) => bits(&v[a]) == bits(&v[b]),
            AttrData::Vec3(v) => bits(&v[a]) == bits(&v[b]),
            AttrData::Vec4(v) => bits(&v[a]) == bits(&v[b]),
            AttrData::I32(v) => v[a] == v[b],
        }
    }

    /// New layer whose value `i` is `self[src[i]]` (`src[i] == u32::MAX` yields zero).
    pub fn gather(&self, src: &[u32]) -> AttrData {
        map_each!(self, v => src
            .iter()
            .map(|&s| if s == u32::MAX { Default::default() } else { v[s as usize] })
            .collect())
    }

    /// `f32` view, if this is an `F32` layer.
    pub fn as_f32(&self) -> Option<&[f32]> {
        if let AttrData::F32(v) = self {
            Some(v)
        } else {
            None
        }
    }
    /// `[f32; 2]` view, if this is a `Vec2` layer.
    pub fn as_vec2(&self) -> Option<&[[f32; 2]]> {
        if let AttrData::Vec2(v) = self {
            Some(v)
        } else {
            None
        }
    }
    /// `[f32; 3]` view, if this is a `Vec3` layer.
    pub fn as_vec3(&self) -> Option<&[[f32; 3]]> {
        if let AttrData::Vec3(v) = self {
            Some(v)
        } else {
            None
        }
    }
    /// `[f32; 4]` view, if this is a `Vec4` layer.
    pub fn as_vec4(&self) -> Option<&[[f32; 4]]> {
        if let AttrData::Vec4(v) = self {
            Some(v)
        } else {
            None
        }
    }
    /// `i32` view, if this is an `I32` layer.
    pub fn as_i32(&self) -> Option<&[i32]> {
        if let AttrData::I32(v) = self {
            Some(v)
        } else {
            None
        }
    }
    /// Mutable `f32` view.
    pub fn as_f32_mut(&mut self) -> Option<&mut [f32]> {
        if let AttrData::F32(v) = self {
            Some(v)
        } else {
            None
        }
    }
    /// Mutable `[f32; 2]` view.
    pub fn as_vec2_mut(&mut self) -> Option<&mut [[f32; 2]]> {
        if let AttrData::Vec2(v) = self {
            Some(v)
        } else {
            None
        }
    }
    /// Mutable `[f32; 3]` view.
    pub fn as_vec3_mut(&mut self) -> Option<&mut [[f32; 3]]> {
        if let AttrData::Vec3(v) = self {
            Some(v)
        } else {
            None
        }
    }
    /// Mutable `[f32; 4]` view.
    pub fn as_vec4_mut(&mut self) -> Option<&mut [[f32; 4]]> {
        if let AttrData::Vec4(v) = self {
            Some(v)
        } else {
            None
        }
    }
    /// Mutable `i32` view.
    pub fn as_i32_mut(&mut self) -> Option<&mut [i32]> {
        if let AttrData::I32(v) = self {
            Some(v)
        } else {
            None
        }
    }
}

#[inline]
fn bits<const N: usize>(a: &[f32; N]) -> [u32; N] {
    a.map(f32::to_bits)
}

/// The named layers of one domain.
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct AttrLayers {
    pub(crate) layers: Vec<(String, AttrData)>,
}

impl AttrLayers {
    pub(crate) fn get(&self, name: &str) -> Option<&AttrData> {
        self.layers.iter().find(|(n, _)| n == name).map(|(_, d)| d)
    }
    pub(crate) fn get_mut(&mut self, name: &str) -> Option<&mut AttrData> {
        self.layers
            .iter_mut()
            .find(|(n, _)| n == name)
            .map(|(_, d)| d)
    }
    pub(crate) fn insert(&mut self, name: &str, data: AttrData) {
        if let Some(d) = self.get_mut(name) {
            *d = data;
        } else {
            self.layers.push((name.to_string(), data));
        }
    }
    pub(crate) fn remove(&mut self, name: &str) -> Option<AttrData> {
        let i = self.layers.iter().position(|(n, _)| n == name)?;
        Some(self.layers.remove(i).1)
    }
    pub(crate) fn push_default(&mut self) {
        for (_, d) in &mut self.layers {
            let n = d.len();
            d.resize(n + 1);
        }
    }
    /// Appends a copy of slot `src` to every layer (for ops that split elements).
    #[allow(dead_code)]
    pub(crate) fn push_copy(&mut self, src: usize) {
        for (_, d) in &mut self.layers {
            d.push_copy(src);
        }
    }
    /// Room for `extra` more values in every layer (see `AttrData::reserve_grow`).
    pub(crate) fn reserve_grow(&mut self, extra: usize) {
        for (_, d) in &mut self.layers {
            d.reserve_grow(extra);
        }
    }
    pub(crate) fn gather(&mut self, src: &[u32]) {
        for (_, d) in &mut self.layers {
            *d = d.gather(src);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn layer_basics() {
        let mut a = AttrData::new(AttrKind::Vec2, 3);
        a.as_vec2_mut().unwrap()[1] = [1.0, 2.0];
        a.push_copy(1);
        assert_eq!(a.len(), 4);
        assert!(a.values_equal(1, 3));
        assert!(!a.values_equal(0, 1));
        let g = a.gather(&[3, u32::MAX]);
        assert_eq!(g.as_vec2().unwrap(), &[[1.0, 2.0], [0.0, 0.0]]);
        assert_eq!(g.kind(), AttrKind::Vec2);
    }
}
