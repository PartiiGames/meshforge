//! Wavefront OBJ export ([`export_obj`]) and import (positions, UVs, normals, polygon faces).
//!
//! Supports `v`, `vt`, `vn`, `f` (with `v`, `v/vt`, `v//vn`, `v/vt/vn` and
//! negative relative indices), `o`/`g` (recorded as a face `I32` layer
//! named `group`, numbered in order of appearance) and `\` line continuation.
//! Other statements (`usemtl`, `s`, `l`, `p`, ...) are ignored. Faces go
//! through the standard builder, so non-manifold shells are repaired per its
//! policy instead of rejected.
//!
//! UVs become corner layer `uv0` with v flipped to the glTF convention;
//! normals become corner layer `normal`.

use crate::attr::{AttrData, AttrDomain, NORMAL, UV0};
use crate::mesh::{BuildError, BuildReport, Mesh};
use std::fmt;

#[cfg(feature = "command")]
pub(crate) use super::obj_write::token;
pub use super::obj_write::{export_obj, ObjMaterial, ObjOptions};

/// Why an OBJ file could not be imported.
#[derive(Clone, Debug, PartialEq)]
pub enum ObjError {
    /// A statement could not be parsed.
    Parse {
        /// 1-based line number.
        line: usize,
        /// What went wrong.
        message: String,
    },
    /// The faces were rejected by the mesh builder.
    Build(BuildError),
}

impl fmt::Display for ObjError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            ObjError::Parse { line, message } => write!(f, "OBJ line {line}: {message}"),
            ObjError::Build(e) => write!(f, "OBJ build: {e}"),
        }
    }
}
impl std::error::Error for ObjError {}

/// Name of the face layer holding OBJ `o`/`g` group numbers.
pub const GROUP: &str = "group";

/// Imports an OBJ file from bytes (UTF-8 or Latin-1 tolerant: invalid UTF-8
/// bytes only matter inside numbers, which then fail to parse).
pub fn import_obj(bytes: &[u8]) -> Result<Mesh, ObjError> {
    import_obj_with_report(bytes).map(|(m, _)| m)
}

/// Like [`import_obj`], also returning the builder report.
pub fn import_obj_with_report(bytes: &[u8]) -> Result<(Mesh, BuildReport), ObjError> {
    let text = String::from_utf8_lossy(bytes);
    let mut v: Vec<[f32; 3]> = Vec::new();
    let mut vt: Vec<[f32; 2]> = Vec::new();
    let mut vn: Vec<[f32; 3]> = Vec::new();
    let mut corners: Vec<u32> = Vec::new();
    let mut c_uv: Vec<u32> = Vec::new();
    let mut c_n: Vec<u32> = Vec::new();
    let mut offsets: Vec<u32> = vec![0];
    let mut groups: Vec<i32> = Vec::new();
    let mut group = 0i32;
    let mut any_group = false;
    let mut any_uv = false;
    let mut any_n = false;
    let mut pending = String::new();
    for (ln, raw) in text.lines().enumerate() {
        let line_no = ln + 1;
        let raw = raw.trim_end();
        if let Some(stripped) = raw.strip_suffix('\\') {
            pending.push_str(stripped);
            pending.push(' ');
            continue;
        }
        let owned;
        let line = if pending.is_empty() {
            raw
        } else {
            pending.push_str(raw);
            owned = std::mem::take(&mut pending);
            owned.as_str()
        };
        let line = line.split('#').next().unwrap_or("").trim();
        let mut it = line.split_whitespace();
        let Some(tag) = it.next() else { continue };
        let perr = |m: &str| ObjError::Parse {
            line: line_no,
            message: m.to_string(),
        };
        let num = |s: Option<&str>| -> Result<f32, ObjError> {
            let s = s.ok_or_else(|| perr("missing number"))?;
            let x: f32 = s.parse().map_err(|_| perr(&format!("bad number {s:?}")))?;
            if x.is_finite() {
                Ok(x)
            } else {
                Err(perr("non-finite number"))
            }
        };
        match tag {
            "v" => v.push([num(it.next())?, num(it.next())?, num(it.next())?]),
            "vt" => {
                let u = num(it.next())?;
                let t = match it.next() {
                    Some(s) => num(Some(s))?,
                    None => 0.0,
                };
                vt.push([u, 1.0 - t]);
            }
            "vn" => vn.push([num(it.next())?, num(it.next())?, num(it.next())?]),
            "o" | "g" => {
                if any_group || !corners.is_empty() {
                    group += 1;
                }
                any_group = true;
            }
            "f" => {
                let start = corners.len();
                for tok in it {
                    let mut parts = tok.split('/');
                    let resolve = |s: &str, n: usize, what: &str| -> Result<u32, ObjError> {
                        let i: i64 = s
                            .parse()
                            .map_err(|_| perr(&format!("bad {what} index {s:?}")))?;
                        let idx = if i > 0 {
                            i - 1
                        } else if i < 0 {
                            n as i64 + i
                        } else {
                            -1
                        };
                        if idx < 0 || idx >= n as i64 {
                            return Err(perr(&format!("{what} index {i} out of range")));
                        }
                        Ok(idx as u32)
                    };
                    let pv = parts.next().unwrap_or("");
                    corners.push(resolve(pv, v.len(), "vertex")?);
                    let ptv = parts.next().unwrap_or("");
                    let pn = parts.next().unwrap_or("");
                    c_uv.push(if ptv.is_empty() {
                        u32::MAX
                    } else {
                        any_uv = true;
                        resolve(ptv, vt.len(), "uv")?
                    });
                    c_n.push(if pn.is_empty() {
                        u32::MAX
                    } else {
                        any_n = true;
                        resolve(pn, vn.len(), "normal")?
                    });
                }
                if corners.len() - start < 3 {
                    // Degenerate statement: keep it so the builder reports it as dropped.
                }
                offsets.push(corners.len() as u32);
                groups.push(group);
            }
            _ => {}
        }
    }
    let (mut mesh, rep) =
        Mesh::from_flat_polygons(&v, &corners, &offsets).map_err(ObjError::Build)?;
    if any_uv {
        let layer: Vec<[f32; 2]> = rep
            .corner_origin
            .iter()
            .map(|&c| {
                if c == u32::MAX || c_uv[c as usize] == u32::MAX {
                    [0.0; 2]
                } else {
                    vt[c_uv[c as usize] as usize]
                }
            })
            .collect();
        mesh.set_attr(AttrDomain::Corner, UV0, AttrData::Vec2(layer))
            .expect("len");
    }
    if any_n {
        let layer: Vec<[f32; 3]> = rep
            .corner_origin
            .iter()
            .map(|&c| {
                if c == u32::MAX || c_n[c as usize] == u32::MAX {
                    [0.0; 3]
                } else {
                    vn[c_n[c as usize] as usize]
                }
            })
            .collect();
        mesh.set_attr(AttrDomain::Corner, NORMAL, AttrData::Vec3(layer))
            .expect("len");
    }
    if any_group {
        let layer: Vec<i32> = rep
            .face_origin
            .iter()
            .map(|&f| groups[f as usize])
            .collect();
        mesh.set_attr(AttrDomain::Face, GROUP, AttrData::I32(layer))
            .expect("len");
    }
    Ok((mesh, rep))
}

#[cfg(test)]
mod tests {
    use super::*;

    const QUADS: &str = "\
# two quads
o shirt
v 0 0 0
v 1 0 0
v 1 1 0
v 0 1 0
v 2 0 0
v 2 1 0
vt 0 0
vt 1 0
vt 1 1
vt 0 1
vn 0 0 1
f 1/1/1 2/2/1 3/3/1 4/4/1
g sleeve
f -5/2/1 -2/1/1 -1/4/1 \\
  -4/3/1
";

    #[test]
    fn parses_quads() {
        let (m, r) = import_obj_with_report(QUADS.as_bytes()).unwrap();
        m.validate().unwrap();
        assert!(r.is_clean());
        assert_eq!((m.num_vertices(), m.num_faces(), m.num_edges()), (6, 2, 7));
        let uv = m.attr(AttrDomain::Corner, UV0).unwrap().as_vec2().unwrap();
        let h = m.face_halfedge(crate::FaceId(0));
        assert_eq!(uv[h.index()], [0.0, 1.0]);
        let g = m.attr(AttrDomain::Face, GROUP).unwrap().as_i32().unwrap();
        assert_eq!(g, &[0, 1]);
        assert!(m.attr(AttrDomain::Corner, NORMAL).is_some());
    }

    #[test]
    fn errors() {
        assert!(matches!(
            import_obj(b"v 0 0 0\nf 1 2 3\n"),
            Err(ObjError::Parse { line: 2, .. })
        ));
        assert!(matches!(
            import_obj(b"v 0 0 x\n"),
            Err(ObjError::Parse { line: 1, .. })
        ));
        // Non-manifold fin: three triangles on one edge, accepted and repaired.
        let fin = "v 0 0 0\nv 1 0 0\nv 0 1 0\nv 0 -1 0\nv 0 0 1\nf 1 2 3\nf 2 1 4\nf 1 2 5\n";
        let (m, r) = import_obj_with_report(fin.as_bytes()).unwrap();
        m.validate().unwrap();
        assert_eq!(m.num_faces(), 3);
        assert_eq!(r.nonmanifold_edges, 1);
    }
}
