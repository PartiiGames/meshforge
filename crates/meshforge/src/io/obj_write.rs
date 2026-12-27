//! Wavefront OBJ and MTL writer.

use super::part::{axes, push_f32, push_int, Part};
use crate::attr::{AttrData, AttrDomain, UV0};
use crate::hash::FxHashMap;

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
fn token(s: &str) -> String {
    let t: String = s
        .chars()
        .map(|c| if c.is_whitespace() || c.is_control() || c == '#' { '_' } else { c })
        .collect();
    // A trailing backslash would join the next line.
    let t = t.trim_end_matches('\\');
    if t.is_empty() { "unnamed".into() } else { t.into() }
}

/// Distinct names for `materials`, in order.
fn material_names(materials: &[ObjMaterial]) -> Vec<String> {
    let mut seen = std::collections::HashSet::new();
    materials
        .iter()
        .map(|m| {
            let base = token(&m.name);
            let mut n = base.clone();
            let mut k = 1;
            while !seen.insert(n.clone()) {
                n = format!("{base}.{k}");
                k += 1;
            }
            n
        })
        .collect()
}

/// Writes `parts` as OBJ text and, when any face has a material, a MTL
/// library. Polygons stay polygons; equal UVs and normals of an object are
/// written once; `material` face indices pick from `materials`.
pub fn export_obj(parts: &[Part], materials: &[ObjMaterial], opts: &ObjOptions) -> (Vec<u8>, Vec<u8>) {
    let names = material_names(materials);
    let corners: usize = parts.iter().map(|p| p.mesh.num_halfedges()).sum();
    let mut out: Vec<u8> = Vec::with_capacity(corners * 32 + 256);
    let mut used = vec![false; materials.len()];
    out.extend_from_slice(b"# meshforge\n");
    if let (Some(lib), false) = (&opts.mtllib, materials.is_empty()) {
        out.extend_from_slice(format!("mtllib {}\n", token(lib)).as_bytes());
    }
    let (mut v0, mut t0, mut n0) = (1i64, 1i64, 1i64);
    for p in parts {
        let m = p.mesh;
        out.extend_from_slice(format!("o {}\n", token(p.name)).as_bytes());
        let mut vid = vec![0i64; m.vertex_slots()];
        for v in m.vertices() {
            vid[v.index()] = v0;
            v0 += 1;
            out.extend_from_slice(b"v");
            for x in axes(m.position(v), opts.z_up) {
                out.push(b' ');
                push_f32(&mut out, x);
            }
            out.push(b'\n');
        }
        let corner_index = |d: AttrDomain, h: crate::HalfEdgeId| match d {
            AttrDomain::Vertex => m.from_vertex(h).index(),
            _ => h.index(),
        };
        // UVs: one line per distinct value.
        let uv = match p.layer(UV0) {
            Some((d, AttrData::Vec2(l))) => Some((d, l)),
            _ => None,
        };
        let mut tid: Vec<i64> = Vec::new();
        if let Some((d, l)) = uv {
            tid = vec![0; m.halfedge_slots()];
            let mut map: FxHashMap<(u32, u32), i64> = FxHashMap::default();
            for f in m.faces() {
                for h in m.face_halfedges(f) {
                    let [u, v] = l[corner_index(d, h)];
                    let id = *map.entry((u.to_bits(), v.to_bits())).or_insert_with(|| {
                        out.extend_from_slice(b"vt ");
                        push_f32(&mut out, u);
                        out.push(b' ');
                        push_f32(&mut out, 1.0 - v);
                        out.push(b'\n');
                        t0 += 1;
                        t0 - 1
                    });
                    tid[h.index()] = id;
                }
            }
        }
        let mut nid: Vec<i64> = Vec::new();
        if let Some(l) = &p.normals {
            nid = vec![0; m.halfedge_slots()];
            let mut map: FxHashMap<(u32, u32, u32), i64> = FxHashMap::default();
            for f in m.faces() {
                for h in m.face_halfedges(f) {
                    let n = l[h.index()];
                    let id = *map
                        .entry((n[0].to_bits(), n[1].to_bits(), n[2].to_bits()))
                        .or_insert_with(|| {
                            out.extend_from_slice(b"vn");
                            for x in axes(n, opts.z_up) {
                                out.push(b' ');
                                push_f32(&mut out, x);
                            }
                            out.push(b'\n');
                            n0 += 1;
                            n0 - 1
                        });
                    nid[h.index()] = id;
                }
            }
        }
        let mut cur_mat: Option<Option<usize>> = None;
        let mut cur_group: Option<&[u32]> = None;
        for f in m.faces() {
            if let Some((gn, of)) = &p.groups {
                let g = of[f.index()].as_slice();
                if cur_group != Some(g) && !(cur_group.is_none() && g.is_empty()) {
                    out.extend_from_slice(b"g");
                    for &k in g {
                        out.push(b' ');
                        out.extend_from_slice(token(&gn[k as usize]).as_bytes());
                    }
                    if g.is_empty() {
                        out.extend_from_slice(b" default");
                    }
                    out.push(b'\n');
                }
                cur_group = Some(g);
            }
            if !materials.is_empty() {
                let k = p.material(f.index()).filter(|&k| k < materials.len());
                if cur_mat != Some(k) && !(cur_mat.is_none() && k.is_none()) {
                    out.extend_from_slice(b"usemtl ");
                    out.extend_from_slice(k.map_or("None", |k| names[k].as_str()).as_bytes());
                    out.push(b'\n');
                }
                if let Some(k) = k {
                    used[k] = true;
                }
                cur_mat = Some(k);
            }
            out.push(b'f');
            for h in m.face_halfedges(f) {
                out.push(b' ');
                push_int(&mut out, vid[m.from_vertex(h).index()]);
                if uv.is_some() || p.normals.is_some() {
                    out.push(b'/');
                }
                if uv.is_some() {
                    push_int(&mut out, tid[h.index()]);
                }
                if p.normals.is_some() {
                    out.push(b'/');
                    push_int(&mut out, nid[h.index()]);
                }
            }
            out.push(b'\n');
        }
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
