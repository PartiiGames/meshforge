//! Moves a mesh's layers onto a new surface: vertex and corner values and
//! skin weights by interpolation at a source point per vertex, face values
//! from a source face per face. UVs, stored normals and tangents stay
//! behind; they belong to the old topology.

use crate::attr::{AttrData, AttrDomain, AttrKind, NORMAL, TANGENT};
use crate::mesh::NONE;
use crate::ops::util::{blend_weights, collect, fill, Lin};
use crate::skin::SkinWeights;
use crate::{HalfEdgeId, Mesh};

/// Where a new vertex lies: corners of one source face, with weights.
pub(crate) type Source = [(HalfEdgeId, f32); 3];

/// No source: zeros.
pub(crate) const NOTHING: Source = [(HalfEdgeId(NONE), 0.0); 3];

/// Whether a corner layer moves to the new surface.
fn carried_corner(name: &str) -> bool {
    !name.starts_with("uv") && name != NORMAL && name != TANGENT
}

fn carried_vertex(name: &str) -> bool {
    name != NORMAL && name != TANGENT
}

/// UV layers left behind.
pub(crate) fn uv_layers(m: &Mesh) -> usize {
    m.attr_names(AttrDomain::Corner)
        .filter(|n| n.starts_with("uv"))
        .count()
}

/// Whether [`layers`] asks for vertex sources.
pub(crate) fn needed(m: &Mesh) -> bool {
    m.skin_weights().is_some()
        || m.attr_names(AttrDomain::Vertex).any(carried_vertex)
        || m.attr_names(AttrDomain::Corner).any(carried_corner)
}

/// Bytes [`layers`] needs per face of an even quad surface, where vertices
/// and faces are about as many.
pub(crate) fn bytes_per_face(m: &Mesh) -> usize {
    let sum = |d, keep: fn(&str) -> bool| -> usize {
        m.attr_names(d)
            .filter(|n| keep(n))
            .filter_map(|n| m.attr(d, n))
            .map(|a| match a.kind() {
                AttrKind::F32 | AttrKind::I32 => 4,
                AttrKind::Vec2 => 8,
                AttrKind::Vec3 => 12,
                AttrKind::Vec4 => 16,
            })
            .sum()
    };
    sum(AttrDomain::Vertex, carried_vertex)
        // One value per corner, and per vertex on the way.
        + 5 * sum(AttrDomain::Corner, carried_corner)
        + sum(AttrDomain::Face, |_| true)
        + if m.skin_weights().is_some() { 200 } else { 0 }
}

/// Fills `out`'s layers from `m`: `vertex(v)` is where vertex `v` lies on
/// it, `face(f)` the face that face `f` stands for (`NONE`: unknown).
pub(crate) fn layers(
    m: &Mesh,
    out: &mut Mesh,
    vertex: impl Fn(usize) -> Source + Sync + Send,
    face: impl Fn(usize) -> u32 + Sync + Send,
) {
    let nv = out.vertex_slots();
    let verts = |i: usize| {
        vertex(i).map(|(h, w)| {
            if h.0 == NONE {
                (NONE, 0.0)
            } else {
                (m.from_vertex(h).0, w)
            }
        })
    };
    let corners = |i: usize| vertex(i).map(|(h, w)| (h.0, w));
    let names = |d: AttrDomain, keep: fn(&str) -> bool| -> Vec<String> {
        m.attr_names(d)
            .filter(|n| keep(n))
            .map(String::from)
            .collect()
    };
    for n in names(AttrDomain::Vertex, carried_vertex) {
        if let Some(d) = m.attr(AttrDomain::Vertex, &n) {
            let _ = out.set_attr(AttrDomain::Vertex, &n, blend_layer(d, nv, verts));
        }
    }
    let corner_layers = names(AttrDomain::Corner, carried_corner);
    if !corner_layers.is_empty() {
        let from: Vec<u32> = (0..out.halfedge_slots())
            .map(|h| out.from_vertex(HalfEdgeId(h as u32)).0)
            .collect();
        for n in corner_layers {
            if let Some(d) = m.attr(AttrDomain::Corner, &n) {
                let per_vertex = blend_layer(d, nv, corners);
                let _ = out.set_attr(AttrDomain::Corner, &n, per_vertex.gather(&from));
            }
        }
    }
    if m.attr_names(AttrDomain::Face).next().is_some() {
        let mut src: Vec<u32> = collect(out.face_slots(), face);
        // A face with no known source takes its neighbour's in order.
        for i in 1..src.len() {
            if src[i] == NONE {
                src[i] = src[i - 1];
            }
        }
        for i in (0..src.len().saturating_sub(1)).rev() {
            if src[i] == NONE {
                src[i] = src[i + 1];
            }
        }
        if src.first().is_some_and(|&f| f != NONE) {
            for n in names(AttrDomain::Face, |_| true) {
                if let Some(d) = m.attr(AttrDomain::Face, &n) {
                    let _ = out.set_attr(AttrDomain::Face, &n, d.gather(&src));
                }
            }
        }
    }
    if let Some(w) = m.skin_weights() {
        let rows = collect(nv, |i| {
            let v = verts(i);
            let k = v.iter().filter(|x| x.0 != NONE).count();
            blend_weights(w, &v[..k])
        });
        let mut sw = SkinWeights::with_capacity(nv, nv * 4);
        for (inf, n) in &rows {
            let _ = sw.push(&inf[..*n as usize]);
        }
        let _ = out.set_skin_weights(sw);
    }
}

/// `n` values of layer `d`, each the blend `src(i)`; integer layers take
/// the heaviest source.
fn blend_layer(
    d: &AttrData,
    n: usize,
    src: impl Fn(usize) -> [(u32, f32); 3] + Sync + Send,
) -> AttrData {
    fn mix<T: Lin>(
        v: &[T],
        n: usize,
        src: impl Fn(usize) -> [(u32, f32); 3] + Sync + Send,
    ) -> Vec<T> {
        let mut out = vec![T::default(); n];
        fill(&mut out, |i| {
            let mut x = T::default();
            for (s, w) in src(i) {
                if s != NONE {
                    T::axpy(&mut x, w, v[s as usize]);
                }
            }
            x
        });
        out
    }
    match d {
        AttrData::F32(v) => AttrData::F32(mix(v, n, src)),
        AttrData::Vec2(v) => AttrData::Vec2(mix(v, n, src)),
        AttrData::Vec3(v) => AttrData::Vec3(mix(v, n, src)),
        AttrData::Vec4(v) => AttrData::Vec4(mix(v, n, src)),
        AttrData::I32(v) => AttrData::I32(collect(n, |i| {
            let mut best = (NONE, -1.0f32);
            for (s, w) in src(i) {
                if s != NONE && w > best.1 {
                    best = (s, w);
                }
            }
            if best.0 == NONE {
                0
            } else {
                v[best.0 as usize]
            }
        })),
    }
}
