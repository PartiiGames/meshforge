//! Joining meshes into one (disconnected shells, no welding).

use crate::attr::{AttrData, AttrKind, AttrLayers, MATERIAL};
use crate::mesh::{Mesh, DEAD, NONE};
use crate::skin::SkinWeights;
use std::fmt;

/// Why [`join_meshes`] refused.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum JoinError {
    /// Two parts have a layer of the same name with different element types.
    LayerKindMismatch {
        /// Layer name.
        name: String,
    },
}

impl fmt::Display for JoinError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            JoinError::LayerKindMismatch { name } => write!(
                f,
                "attribute layer '{name}' has different types in the parts"
            ),
        }
    }
}
impl std::error::Error for JoinError {}

fn union_layers(parts: &[&AttrLayers]) -> Result<Vec<(String, AttrKind)>, JoinError> {
    let mut out: Vec<(String, AttrKind)> = Vec::new();
    for l in parts {
        for (n, d) in &l.layers {
            match out.iter().find(|(m, _)| m == n) {
                Some((_, k)) if *k != d.kind() => {
                    return Err(JoinError::LayerKindMismatch { name: n.clone() })
                }
                Some(_) => {}
                None => out.push((n.clone(), d.kind())),
            }
        }
    }
    Ok(out)
}

/// A layer without values, with room for `n`.
fn empty_layer(kind: AttrKind, n: usize) -> AttrData {
    match kind {
        AttrKind::F32 => AttrData::F32(Vec::with_capacity(n)),
        AttrKind::Vec2 => AttrData::Vec2(Vec::with_capacity(n)),
        AttrKind::Vec3 => AttrData::Vec3(Vec::with_capacity(n)),
        AttrKind::Vec4 => AttrData::Vec4(Vec::with_capacity(n)),
        AttrKind::I32 => AttrData::I32(Vec::with_capacity(n)),
    }
}

/// Appends `len` values of layer `name` from `part` (or a default fill) to `dst`.
fn append_layer(dst: &mut AttrData, name: &str, part: Option<&AttrData>, len: usize) {
    match (dst, part) {
        (AttrData::F32(d), Some(AttrData::F32(s))) => d.extend_from_slice(s),
        (AttrData::Vec2(d), Some(AttrData::Vec2(s))) => d.extend_from_slice(s),
        (AttrData::Vec3(d), Some(AttrData::Vec3(s))) => d.extend_from_slice(s),
        (AttrData::Vec4(d), Some(AttrData::Vec4(s))) => d.extend_from_slice(s),
        (AttrData::I32(d), Some(AttrData::I32(s))) => d.extend_from_slice(s),
        // Missing layer: material -1 (none), white colours, zero elsewhere.
        (AttrData::I32(d), _) if name == MATERIAL => d.extend(std::iter::repeat_n(-1, len)),
        (AttrData::Vec4(d), _) if name.starts_with("color") => {
            d.extend(std::iter::repeat_n([1.0; 4], len))
        }
        (d, _) => {
            let n = d.len();
            d.resize(n + len);
        }
    }
}

/// Concatenates `parts` into one mesh: shells stay separate (nothing is
/// welded), element ids of part `k` follow those of parts `0..k` (each part
/// compacted first). Attribute layers are the union of the parts' layers;
/// a part without a layer gets defaults (`material` -1, colours white, zero
/// otherwise). Skin weights are concatenated if any part has them (parts
/// without get empty influences); bone indices are kept as they are, so
/// skinned parts must share one skeleton. Marked UV seams are kept.
pub fn join_meshes(parts: &[&Mesh]) -> Result<Mesh, JoinError> {
    let owned: Vec<std::borrow::Cow<Mesh>> = parts
        .iter()
        .map(|m| {
            if m.has_garbage() {
                let mut c = (*m).clone();
                c.compact();
                std::borrow::Cow::Owned(c)
            } else {
                std::borrow::Cow::Borrowed(*m)
            }
        })
        .collect();
    let ms: Vec<&Mesh> = owned.iter().map(|c| c.as_ref()).collect();
    let vl = union_layers(&ms.iter().map(|m| &m.vattrs).collect::<Vec<_>>())?;
    let cl = union_layers(&ms.iter().map(|m| &m.cattrs).collect::<Vec<_>>())?;
    let fl = union_layers(&ms.iter().map(|m| &m.fattrs).collect::<Vec<_>>())?;
    let mut out = Mesh::new();
    let new_layers = |l: &[(String, AttrKind)], room: usize| AttrLayers {
        layers: l
            .iter()
            .map(|(n, k)| (n.clone(), empty_layer(*k, room)))
            .collect(),
    };
    // Room for exactly what there will be: growing would leave up to as
    // much again unused in the result.
    let sum = |n: fn(&Mesh) -> usize| ms.iter().map(|m| n(m)).sum::<usize>();
    let (nv, nh, nf) = (sum(|m| m.v_he.len()), sum(|m| m.he.len()), sum(|m| m.f_he.len()));
    out.v_he.reserve_exact(nv);
    out.pos.reserve_exact(nv);
    out.he.reserve_exact(nh);
    out.f_he.reserve_exact(nf);
    out.vattrs = new_layers(&vl, nv);
    out.cattrs = new_layers(&cl, nh);
    out.fattrs = new_layers(&fl, nf);
    let skinned = ms.iter().any(|m| m.weights.is_some());
    let mut weights = skinned.then(|| SkinWeights::new(0));
    let off = |x: u32, o: u32| if x == NONE || x == DEAD { x } else { x + o };
    for m in &ms {
        let (vo, ho, fo) = (
            out.v_he.len() as u32,
            out.he.len() as u32,
            out.f_he.len() as u32,
        );
        out.v_he.extend(m.v_he.iter().map(|&h| off(h, ho)));
        out.pos.extend_from_slice(&m.pos);
        out.he.extend(m.he.iter().map(|x| {
            let mut y = *x;
            y.from = off(x.from, vo);
            y.next = off(x.next, ho);
            y.prev = off(x.prev, ho);
            y.face = off(x.face, fo);
            y
        }));
        out.f_he.extend(m.f_he.iter().map(|&h| off(h, ho)));
        // Marked UV seams: edge e of this part is edge ho/2 + e.
        for (e, &seam) in m.seams.iter().enumerate() {
            if seam {
                out.set_seam_raw(ho as usize / 2 + e, true);
            }
        }
        // Sharp edges likewise.
        for (e, &sharp) in m.sharp.iter().enumerate() {
            if sharp {
                out.set_sharp_raw(ho as usize / 2 + e, true);
            }
        }
        out.dead_v += m.dead_v;
        out.dead_e += m.dead_e;
        out.dead_f += m.dead_f;
        for (dst, src, len) in [
            (&mut out.vattrs, &m.vattrs, m.v_he.len()),
            (&mut out.cattrs, &m.cattrs, m.he.len()),
            (&mut out.fattrs, &m.fattrs, m.f_he.len()),
        ] {
            for (n, d) in &mut dst.layers {
                append_layer(d, n, src.get(n), len);
            }
        }
        if let Some(w) = &mut weights {
            for v in 0..m.v_he.len() {
                let infl = m.weights.as_ref().map_or(&[][..], |mw| mw.get(v));
                w.push(infl).expect("influences come from valid weights");
            }
        }
    }
    out.weights = weights;
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::attr::AttrDomain;

    #[test]
    fn join_keeps_layers_and_materials() {
        let mut a = Mesh::cube(1.0);
        a.add_attr(AttrDomain::Face, MATERIAL, AttrKind::I32)
            .as_i32_mut()
            .unwrap()
            .fill(2);
        let mut b = Mesh::cylinder(0.5, 1.0, 8, true);
        b.delete_face(crate::FaceId(0), true).unwrap();
        let j = join_meshes(&[&a, &b]).unwrap();
        j.validate().unwrap();
        assert_eq!(j.num_faces(), a.num_faces() + b.num_faces());
        assert_eq!(j.shell_ids().1, 2);
        let mat = j
            .attr(AttrDomain::Face, MATERIAL)
            .unwrap()
            .as_i32()
            .unwrap();
        assert_eq!(&mat[..6], &[2; 6]);
        assert!(mat[6..].iter().all(|&m| m == -1));
        assert!(j.attr(AttrDomain::Corner, crate::attr::UV0).is_some());
    }
}
