//! Wavefront OBJ and MTL writer.

use super::part::{axes, distinct, lines, push_f32, push_int, Part};
use crate::attr::{AttrData, AttrDomain, UV0};

/// A material for the `.mtl` file.
#[derive(Clone, Debug, PartialEq)]
pub struct ObjMaterial {
    /// Name.
    pub name: String,
    /// Linear RGBA, written as `Kd` and `d`.
    pub color: [f32; 4],
    /// Metallic (`Pm`).
    pub metallic: f32,
    /// Roughness (`Pr`).
    pub roughness: f32,
    /// Emissive colour times strength (`Ke`).
    pub emissive: [f32; 3],
}

/// OBJ writer options.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ObjOptions {
    /// Write Z-up instead of Y-up.
    pub z_up: bool,
    /// File name for the `mtllib` line (`None`: no materials).
    pub mtllib: Option<String>,
}

/// `s` as one OBJ token: whitespace, control characters and `#` (which
/// starts a comment in some readers) become `_`.
pub(crate) fn token(s: &str) -> String {
    let t: String = s
        .chars()
        .map(|c| if c.is_whitespace() || c.is_control() || c == '#' { '_' } else { c })
        .collect();
    // A trailing backslash would join the next line.
    let t = t.trim_end_matches('\\');
    if t.is_empty() { "unnamed".into() } else { t.into() }
}

/// Distinct tokens for `names`, in order: `a`, `a.1`, ...
fn distinct_tokens<'a>(names: impl Iterator<Item = &'a str>) -> Vec<String> {
    let mut seen = std::collections::HashSet::new();
    // Next suffix to try per name, so many equal names stay linear.
    let mut next: std::collections::HashMap<String, usize> = std::collections::HashMap::new();
    names
        .map(|s| {
            let base = token(s);
            let k = next.entry(base.clone()).or_insert(0);
            loop {
                let n = if *k == 0 { base.clone() } else { format!("{base}.{k}") };
                *k += 1;
                if seen.insert(n.clone()) {
                    return n;
                }
            }
        })
        .collect()
}

/// Writes `parts` as OBJ text and, when any face has a material, a MTL
/// library. Polygons stay polygons; equal UVs and normals of an object are
/// written once; `material` face indices pick from `materials`.
pub fn export_obj(parts: &[Part], materials: &[ObjMaterial], opts: &ObjOptions) -> (Vec<u8>, Vec<u8>) {
    let names = distinct_tokens(materials.iter().map(|m| m.name.as_str()));
    // Names that become equal as tokens ("a b", "a_b") stay apart.
    let objects = distinct_tokens(parts.iter().map(|p| p.name));
    let corners: usize = parts.iter().map(|p| p.mesh.num_halfedges()).sum();
    let mut out: Vec<u8> = Vec::with_capacity(corners * 32 + 256);
    let mut used = vec![false; materials.len()];
    out.extend_from_slice(b"# meshforge\n");
    if let (Some(lib), false) = (&opts.mtllib, materials.is_empty()) {
        out.extend_from_slice(format!("mtllib {}\n", token(lib)).as_bytes());
    }
    let (mut v0, mut t0, mut n0) = (1i64, 1i64, 1i64);
    for (p, name) in parts.iter().zip(&objects) {
        let m = p.mesh;
        out.extend_from_slice(format!("o {name}\n").as_bytes());
        let gnames = p.groups.as_ref().map(|(g, _)| distinct_tokens(g.iter().map(String::as_str)));
        let verts: Vec<crate::VertId> = m.vertices().collect();
        let mut vid = vec![0i64; m.vertex_slots()];
        for (k, v) in verts.iter().enumerate() {
            vid[v.index()] = v0 + k as i64;
        }
        v0 += verts.len() as i64;
        let vec3 = |out: &mut Vec<u8>, key: &[u8], v: [f32; 3]| {
            out.extend_from_slice(key);
            for x in axes(v, opts.z_up) {
                out.push(b' ');
                push_f32(out, x);
            }
            out.push(b'\n');
        };
        lines(&mut out, verts.len(), |k, out| vec3(out, b"v", m.position(verts[k])));
        // UVs and normals: one line per distinct value.
        let uv = match p.layer(UV0) {
            Some((d, AttrData::Vec2(l))) => Some(distinct(m, l, |h| match d {
                AttrDomain::Vertex => m.from_vertex(h).index(),
                _ => h.index(),
            })),
            _ => None,
        };
        if let Some((_, vals)) = &uv {
            lines(&mut out, vals.len(), |k, out| {
                out.extend_from_slice(b"vt ");
                push_f32(out, vals[k][0]);
                out.push(b' ');
                push_f32(out, 1.0 - vals[k][1]);
                out.push(b'\n');
            });
        }
        let nor = p.normals.as_ref().map(|l| distinct(m, l, |h| h.index()));
        if let Some((_, vals)) = &nor {
            lines(&mut out, vals.len(), |k, out| vec3(out, b"vn", vals[k]));
        }
        let faces: Vec<crate::FaceId> = m.faces().collect();
        let group = |k: usize| p.groups.as_ref().map(|(_, of)| of[faces[k].index()].as_slice());
        let material = |k: usize| p.material(faces[k].index()).filter(|&x| x < materials.len());
        if !materials.is_empty() {
            for k in (0..faces.len()).filter_map(material) {
                used[k] = true;
            }
        }
        lines(&mut out, faces.len(), |k, out| {
            // `g` and `usemtl` lines where they change from the face before.
            if let (Some(gn), Some(g)) = (&gnames, group(k)) {
                let before = if k == 0 { &[] } else { group(k - 1).unwrap_or(&[]) };
                if before != g {
                    out.extend_from_slice(b"g");
                    for &x in g {
                        out.push(b' ');
                        out.extend_from_slice(gn[x as usize].as_bytes());
                    }
                    if g.is_empty() {
                        out.extend_from_slice(b" default");
                    }
                    out.push(b'\n');
                }
            }
            if !materials.is_empty() {
                let x = material(k);
                if x != k.checked_sub(1).and_then(material) {
                    out.extend_from_slice(b"usemtl ");
                    out.extend_from_slice(x.map_or("None", |x| names[x].as_str()).as_bytes());
                    out.push(b'\n');
                }
            }
            out.push(b'f');
            for h in m.face_halfedges(faces[k]) {
                out.push(b' ');
                push_int(out, vid[m.from_vertex(h).index()]);
                if uv.is_some() || nor.is_some() {
                    out.push(b'/');
                }
                if let Some((id, _)) = &uv {
                    push_int(out, t0 + id[h.index()] as i64);
                }
                if let Some((id, _)) = &nor {
                    out.push(b'/');
                    push_int(out, n0 + id[h.index()] as i64);
                }
            }
            out.push(b'\n');
        });
        t0 += uv.map_or(0, |u| u.1.len() as i64);
        n0 += nor.map_or(0, |n| n.1.len() as i64);
    }
    let mut mtl = Vec::new();
    if used.iter().any(|&u| u) {
        mtl.extend_from_slice(b"# meshforge\n");
        for ((m, n), _) in materials.iter().zip(&names).zip(&used).filter(|x| *x.1) {
            mtl.extend_from_slice(format!("\nnewmtl {n}\n").as_bytes());
            let mut line = |key: &str, v: &[f32]| {
                mtl.extend_from_slice(key.as_bytes());
                for &x in v {
                    mtl.push(b' ');
                    push_f32(&mut mtl, x);
                }
                mtl.push(b'\n');
            };
            line("Kd", &m.color[..3]);
            line("Ks", &[0.5, 0.5, 0.5]);
            line("Ke", &m.emissive);
            line("d", &m.color[3..]);
            line("illum", &[2.0]);
            line("Pr", &[m.roughness]);
            line("Pm", &[m.metallic]);
        }
    }
    (out, mtl)
}

#[cfg(test)]
mod tests {
    use super::super::obj::{import_obj, GROUP};
    use super::*;
    use crate::attr::{MATERIAL, NORMAL};
    use crate::Mesh;

    #[test]
    fn round_trip() {
        let mut m = Mesh::cube(1.0);
        m.set_attr(AttrDomain::Face, MATERIAL, AttrData::I32(vec![-1, 0, 0, 1, 1, 1])).unwrap();
        let n = crate::ops::corner_normals(&m, crate::ops::NormalMode::Flat);
        let of: Vec<Vec<u32>> = (0..6).map(|f| if f < 3 { vec![0] } else { vec![0, 1] }).collect();
        let part = Part {
            name: "my box",
            mesh: &m,
            normals: Some(n),
            groups: Some((vec!["lid".into(), "side".into()], of)),
        };
        let mat = |n: &str| ObjMaterial {
            name: n.into(),
            color: [0.5, 0.25, 1.0, 1.0],
            metallic: 0.0,
            roughness: 0.5,
            emissive: [0.0; 3],
        };
        let parts = [part.clone(), Part { name: "b\\", ..part }];
        let opts = ObjOptions { mtllib: Some("a b.mtl".into()), ..Default::default() };
        let (o, mtl) = export_obj(&parts, &[mat("red"), mat("red"), mat("spare")], &opts);
        let text = String::from_utf8(o.clone()).unwrap();
        assert!(text.contains("mtllib a_b.mtl\n") && text.contains("o my_box\n") && text.contains("\no b\n"));
        assert!(text.contains("usemtl red.1\n") && text.contains("g lid side\n"));
        // A cube has 6 distinct normals.
        assert_eq!(text.matches("\nvn ").count(), 12);
        let lib = String::from_utf8(mtl).unwrap();
        assert!(lib.contains("newmtl red\n") && lib.contains("newmtl red.1\n") && !lib.contains("spare"));
        let back = import_obj(&o).unwrap();
        assert_eq!((back.num_vertices(), back.num_faces()), (16, 12));
        assert_eq!(back.positions()[..8], *m.positions());
        assert!(back.attr(AttrDomain::Corner, NORMAL).is_some());
        assert!(back.attr(AttrDomain::Face, GROUP).is_some());
        for (a, b) in m.faces().zip(back.faces()) {
            let v = |m: &Mesh, f| m.face_vertices(f).map(|v| m.position(v)).collect::<Vec<_>>();
            assert_eq!(v(&m, a), v(&back, b));
        }
    }
}
