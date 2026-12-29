//! What the exporter writes for a mesh's surface besides positions and
//! normals, and for its materials, for renderers that draw a mesh without a
//! glb round trip (the browser runtime's `meshData`). The exporter uses the
//! same functions, so both show the same model.

use super::{material_json, AttrData, AttrDomain, GltfError, Image, Material, Mesh, TexWriter};
use crate::attr;
use crate::HalfEdgeId;
use serde_json::{json, Value};

/// Attribute source: corner layer or vertex layer.
#[derive(Clone, Copy, Debug)]
pub enum Src<'a> {
    /// One value per half-edge slot.
    Corner(&'a AttrData),
    /// One value per vertex slot.
    Vertex(&'a AttrData),
}

impl Src<'_> {
    /// The layer's index for the corner `h` at vertex slot `v`.
    pub fn index(&self, h: HalfEdgeId, v: usize) -> usize {
        match self {
            Src::Corner(_) => h.index(),
            Src::Vertex(_) => v,
        }
    }

    /// The layer's values.
    pub fn data(&self) -> &AttrData {
        let (Src::Corner(a) | Src::Vertex(a)) = self;
        a
    }

    /// True if the layer has the same bits at `a` and `b`.
    pub fn same(&self, a: usize, b: usize) -> bool {
        a == b || self.data().values_equal(a, b)
    }
}

pub(super) fn find_layer<'a>(m: &'a Mesh, name: &str) -> Option<Src<'a>> {
    if let Some(a) = m.attr(AttrDomain::Corner, name) {
        return Some(Src::Corner(a));
    }
    m.attr(AttrDomain::Vertex, name).map(Src::Vertex)
}

/// The UV sets, colours and tangents the exporter writes.
#[derive(Clone, Debug, Default)]
pub struct SurfaceLayers<'a> {
    /// `TEXCOORD_0..`: `uv0`, `uv1`, ... up to the first missing one (all `Vec2`).
    pub uvs: Vec<Src<'a>>,
    /// `COLOR_0` (`Vec4` or `Vec3`; read it with [`color_at`]).
    pub color: Option<Src<'a>>,
    /// `TANGENT` (`Vec4`; read it with [`tangent_at`]).
    pub tangent: Option<Src<'a>>,
}

/// The layers of `m` the exporter writes besides positions and normals;
/// `has_normals`: whether normals come from a layer or are computed per
/// corner (tangents are written only then).
pub fn surface_layers(m: &Mesh, has_normals: bool) -> SurfaceLayers<'_> {
    let mut uvs: Vec<Src> = Vec::new();
    for n in 0..8 {
        match find_layer(m, &attr::uv_name(n)) {
            Some(s) if matches!(s.data(), AttrData::Vec2(_)) => uvs.push(s),
            _ => break,
        }
    }
    let color = find_layer(m, attr::COLOR0)
        .filter(|s| matches!(s.data(), AttrData::Vec4(_) | AttrData::Vec3(_)));
    // Tangents (`xyz` along +u, `w` = ±1) only with normals and UVs, as
    // glTF requires, and only when every one is a unit vector with w ±1
    // (an edit that added corners without tangents leaves zeros: the
    // layer is then left out rather than written wrong).
    let unit = |t: &[f32; 4]| {
        let l = t[0] * t[0] + t[1] * t[1] + t[2] * t[2];
        (0.98..=1.02).contains(&l) && t[3].abs() == 1.0
    };
    let tangent = find_layer(m, attr::TANGENT)
        .filter(|_| has_normals && !uvs.is_empty())
        .filter(|s| match s {
            Src::Corner(AttrData::Vec4(t)) => m
                .faces()
                .flat_map(|f| m.face_halfedges(f))
                .all(|h| t.get(h.index()).is_some_and(unit)),
            Src::Vertex(AttrData::Vec4(t)) => {
                m.vertices().all(|v| t.get(v.index()).is_some_and(unit))
            }
            _ => false,
        });
    SurfaceLayers {
        uvs,
        color,
        tangent,
    }
}

/// `COLOR_0` value `i` of a colour layer (alpha 1 for a `Vec3` one).
pub fn color_at(layer: &AttrData, i: usize) -> [f32; 4] {
    match layer {
        AttrData::Vec4(v) => v[i],
        AttrData::Vec3(v) => [v[i][0], v[i][1], v[i][2], 1.0],
        _ => [1.0; 4],
    }
}

/// The stored tangent `t` as written beside the unit normal `n`: made
/// orthogonal to it, or any unit vector across `n` if it is (nearly)
/// parallel.
pub fn tangent_at(t: [f32; 4], n: [f32; 3]) -> [f32; 4] {
    super::orthogonal_tangent(t, n).unwrap_or_else(|| super::any_perpendicular(n))
}

/// `materials` as the exporter writes them, without the binary buffer:
/// `{"materials": [...], "images": [...], "samplers": [...], "textures":
/// [...]}`, each a glTF array (the last three absent without textures). An
/// embedded image's `bufferView` is its index in the argument `images`
/// (the first one with the same bytes in memory).
pub fn material_tables(materials: &[Material], images: &[Image]) -> Result<Value, GltfError> {
    let mut tw = TexWriter::new(images.len());
    let mut mats = Vec::with_capacity(materials.len());
    for m in materials {
        // `bin` gets an image's own bytes: find it by address.
        let mut put = |b: &[u8]| {
            let at = |i: &Image| i.data.as_deref().is_some_and(|d| std::ptr::eq(d, b));
            images.iter().position(at).unwrap_or(0)
        };
        mats.push(material_json(m, &mut tw, images, &mut put)?);
    }
    let mut doc = json!({ "materials": mats });
    tw.finish(&mut doc, images);
    Ok(doc)
}
