//! 3MF export (the 3D printing package format): a zip holding one XML model.
//!
//! Each part becomes one 3MF object and one build item: triangles over
//! shared vertices, Z-up millimetres, with the parts' base colours as a
//! `basematerials` group. Written from the 3MF Core Specification; it can
//! be read by slicers and print services.

use super::part::{axes, push_f32, push_int, to_srgb8, to_unorm8, Part};
use super::png_encode::crc32;

/// A base colour.
#[derive(Clone, Debug, PartialEq)]
pub struct ThreemfMaterial {
    /// Name.
    pub name: String,
    /// Linear RGBA.
    pub color: [f32; 4],
}

/// Why a 3MF file could not be written.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ThreemfError {
    /// Every part is empty.
    Empty,
    /// The model is over 4 GiB (3MF needs zip64 beyond that).
    TooLarge,
}

impl std::fmt::Display for ThreemfError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            ThreemfError::Empty => "3MF: no faces to write",
            ThreemfError::TooLarge => "3MF: the model is over 4 GiB",
        })
    }
}
impl std::error::Error for ThreemfError {}

const TYPES: &str = r#"<?xml version="1.0" encoding="UTF-8"?>
<Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types"><Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/><Default Extension="model" ContentType="application/vnd.ms-package.3dmanufacturing-3dmodel+xml"/></Types>"#;
const RELS: &str = r#"<?xml version="1.0" encoding="UTF-8"?>
<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Target="/3D/3dmodel.model" Id="rel0" Type="http://schemas.microsoft.com/3dmanufacturing/2013/01/3dmodel"/></Relationships>"#;

/// XML attribute text (control characters are not allowed in XML).
fn escape(s: &str) -> String {
    let mut o = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '&' => o.push_str("&amp;"),
            '<' => o.push_str("&lt;"),
            '>' => o.push_str("&gt;"),
            '"' => o.push_str("&quot;"),
            c if c.is_control() || matches!(c, '\u{fffe}' | '\u{ffff}') => o.push(' '),
            c => o.push(c),
        }
    }
    o
}

/// Writes `parts` as a 3MF package, coordinates times `mm_per_unit`.
/// `material` face indices pick from `materials`.
pub fn export_3mf(
    parts: &[Part],
    materials: &[ThreemfMaterial],
    mm_per_unit: f32,
) -> Result<Vec<u8>, ThreemfError> {
    let _rule = crate::mesh::triangles::Rule::Today.enter();
    write_3mf(parts, materials, mm_per_unit)
}

/// [`export_3mf`] with triangles by this thread's
/// [`Rule`](crate::mesh::triangles::Rule): for commands.
pub(crate) fn write_3mf(
    parts: &[Part],
    materials: &[ThreemfMaterial],
    mm_per_unit: f32,
) -> Result<Vec<u8>, ThreemfError> {
    let tris: usize = parts.iter().map(|p| p.mesh.num_halfedges() / 3).sum();
    let mut o: Vec<u8> = Vec::with_capacity(tris * 72 + 1024);
    o.extend_from_slice(b"<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<model unit=\"millimeter\" xml:lang=\"en-US\" xmlns=\"http://schemas.microsoft.com/3dmanufacturing/core/2015/02\">\n<metadata name=\"Application\">meshforge</metadata>\n<resources>\n");
    if !materials.is_empty() {
        o.extend_from_slice(b"<basematerials id=\"1\">\n");
        for m in materials {
            let c = m.color;
            let hex = format!(
                "#{:02X}{:02X}{:02X}{:02X}",
                to_srgb8(c[0]),
                to_srgb8(c[1]),
                to_srgb8(c[2]),
                to_unorm8(c[3])
            );
            o.extend_from_slice(
                format!("<base name=\"{}\" displaycolor=\"{hex}\"/>\n", escape(&m.name)).as_bytes(),
            );
        }
        o.extend_from_slice(b"</basematerials>\n");
    }
    let mut ids = Vec::new();
    for (k, p) in parts.iter().enumerate() {
        let m = p.mesh;
        if m.num_faces() == 0 {
            continue;
        }
        let id = k + 2;
        ids.push(id);
        let of = |f: usize| p.material(f).filter(|&k| k < materials.len());
        // The object's default: the first material any face has. Faces
        // without one then take it too, as 3MF asks for one per object.
        let first = m.faces().find_map(|f| of(f.index()));
        let default = first.map_or(String::new(), |k| format!(" pid=\"1\" pindex=\"{k}\""));
        o.extend_from_slice(
            format!("<object id=\"{id}\" type=\"model\" name=\"{}\"{default}>\n<mesh>\n<vertices>\n", escape(p.name))
                .as_bytes(),
        );
        // Only vertices faces use.
        let mut vid = vec![-1i64; m.vertex_slots()];
        let mut n = 0i64;
        for v in m.vertices() {
            if m.vertex_faces(v).next().is_none() {
                continue;
            }
            vid[v.index()] = n;
            n += 1;
            let q = axes(m.position(v), true);
            for (tag, x) in [&b"<vertex x=\""[..], b"\" y=\"", b"\" z=\""].into_iter().zip(q) {
                o.extend_from_slice(tag);
                push_f32(&mut o, (x as f64 * mm_per_unit as f64) as f32);
            }
            o.extend_from_slice(b"\"/>\n");
        }
        o.extend_from_slice(b"</vertices>\n<triangles>\n");
        for t in m.triangulate() {
            let v = t.map(|h| vid[m.from_vertex(h).index()]);
            for (tag, x) in [&b"<triangle v1=\""[..], b"\" v2=\"", b"\" v3=\""].into_iter().zip(v) {
                o.extend_from_slice(tag);
                push_int(&mut o, x);
            }
            let k = m.face(t[0]).and_then(|f| of(f.index()));
            if let Some(k) = k.filter(|_| k != first) {
                o.extend_from_slice(b"\" pid=\"1\" p1=\"");
                push_int(&mut o, k as i64);
            }
            o.extend_from_slice(b"\"/>\n");
        }
        o.extend_from_slice(b"</triangles>\n</mesh>\n</object>\n");
    }
    if ids.is_empty() {
        return Err(ThreemfError::Empty);
    }
    o.extend_from_slice(b"</resources>\n<build>\n");
    for id in ids {
        o.extend_from_slice(format!("<item objectid=\"{id}\"/>\n").as_bytes());
    }
    o.extend_from_slice(b"</build>\n</model>\n");
    zip(&[
        ("[Content_Types].xml", TYPES.as_bytes()),
        ("_rels/.rels", RELS.as_bytes()),
        ("3D/3dmodel.model", &o),
    ])
}

/// A zip archive of `files` (deflated with the `png` feature's zlib, else
/// stored), dated 1980-01-01 so equal input gives equal bytes.
fn zip(files: &[(&str, &[u8])]) -> Result<Vec<u8>, ThreemfError> {
    let mut out: Vec<u8> = Vec::new();
    let mut dir: Vec<u8> = Vec::new();
    for (name, data) in files {
        #[cfg(feature = "png")]
        let packed = miniz_oxide::deflate::compress_to_vec(data, 1);
        #[cfg(not(feature = "png"))]
        let packed: Vec<u8> = Vec::new();
        let deflate = !packed.is_empty() && packed.len() < data.len();
        let body: &[u8] = if deflate { &packed } else { data };
        let at = u32::try_from(out.len()).map_err(|_| ThreemfError::TooLarge)?;
        let size = u32::try_from(data.len()).map_err(|_| ThreemfError::TooLarge)?;
        let mut h: Vec<u8> = Vec::new();
        h.extend_from_slice(&20u16.to_le_bytes()); // version needed
        h.extend_from_slice(&0u16.to_le_bytes()); // flags
        h.extend_from_slice(&(if deflate { 8u16 } else { 0 }).to_le_bytes());
        h.extend_from_slice(&0u16.to_le_bytes()); // time
        h.extend_from_slice(&0x21u16.to_le_bytes()); // date
        h.extend_from_slice(&crc32(&[data]).to_le_bytes());
        h.extend_from_slice(&(body.len() as u32).to_le_bytes());
        h.extend_from_slice(&size.to_le_bytes());
        h.extend_from_slice(&(name.len() as u16).to_le_bytes());
        h.extend_from_slice(&0u16.to_le_bytes()); // extra
        out.extend_from_slice(b"PK\x03\x04");
        out.extend_from_slice(&h);
        out.extend_from_slice(name.as_bytes());
        out.extend_from_slice(body);
        dir.extend_from_slice(b"PK\x01\x02");
        dir.extend_from_slice(&20u16.to_le_bytes()); // version made by
        dir.extend_from_slice(&h);
        dir.extend_from_slice(&[0; 10]); // comment, disk, attributes
        dir.extend_from_slice(&at.to_le_bytes());
        dir.extend_from_slice(name.as_bytes());
    }
    let at = u32::try_from(out.len()).map_err(|_| ThreemfError::TooLarge)?;
    out.extend_from_slice(&dir);
    out.extend_from_slice(b"PK\x05\x06\0\0\0\0");
    out.extend_from_slice(&(files.len() as u16).to_le_bytes());
    out.extend_from_slice(&(files.len() as u16).to_le_bytes());
    out.extend_from_slice(&(dir.len() as u32).to_le_bytes());
    out.extend_from_slice(&at.to_le_bytes());
    out.extend_from_slice(&0u16.to_le_bytes());
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::attr::{AttrData, AttrDomain, MATERIAL};
    use crate::Mesh;

    /// The files of an archive, read through its central directory.
    fn unzip(b: &[u8]) -> Vec<(String, Vec<u8>)> {
        let u16_ = |i: usize| u16::from_le_bytes([b[i], b[i + 1]]) as usize;
        let u32_ = |i: usize| u32::from_le_bytes([b[i], b[i + 1], b[i + 2], b[i + 3]]) as usize;
        let end = b.len() - 22;
        assert_eq!(&b[end..end + 4], b"PK\x05\x06");
        let mut at = u32_(end + 16);
        assert_eq!(at + u32_(end + 12), end);
        let mut out = Vec::new();
        for _ in 0..u16_(end + 10) {
            assert_eq!(&b[at..at + 4], b"PK\x01\x02");
            let (method, crc, packed, size) = (u16_(at + 10), u32_(at + 16), u32_(at + 20), u32_(at + 24));
            let name = String::from_utf8(b[at + 46..at + 46 + u16_(at + 28)].to_vec()).unwrap();
            let l = u32_(at + 42);
            assert_eq!(&b[l..l + 4], b"PK\x03\x04");
            let from = l + 30 + u16_(l + 26) + u16_(l + 28);
            let raw = &b[from..from + packed];
            let data = match method {
                0 => raw.to_vec(),
                #[cfg(feature = "png")]
                8 => miniz_oxide::inflate::decompress_to_vec(raw).unwrap(),
                m => panic!("method {m}"),
            };
            assert_eq!((data.len(), crc32(&[&data]) as usize), (size, crc));
            out.push((name, data));
            at += 46 + u16_(at + 28);
        }
        out
    }

    #[test]
    fn package_reads_back() {
        let mut m = Mesh::cube(0.02);
        m.set_attr(AttrDomain::Face, MATERIAL, AttrData::I32(vec![1, 1, 0, -1, 1, 1])).unwrap();
        let mats = [
            ThreemfMaterial { name: "a<b".into(), color: [1.0, 0.0, 0.0, 1.0] },
            ThreemfMaterial { name: "blue".into(), color: [0.0, 0.0, 1.0, 1.0] },
        ];
        let none = Mesh::new();
        let parts = [Part::new("cube & co", &m), Part::new("none", &none), Part::new("b", &m)];
        let b = export_3mf(&parts, &mats, 1000.0).unwrap();
        assert_eq!(b, export_3mf(&parts, &mats, 1000.0).unwrap());
        let files = unzip(&b);
        let names: Vec<&str> = files.iter().map(|f| f.0.as_str()).collect();
        assert_eq!(names, ["[Content_Types].xml", "_rels/.rels", "3D/3dmodel.model"]);
        let x = String::from_utf8(files[2].1.clone()).unwrap();
        assert_eq!(x.matches("<vertex ").count(), 16);
        assert_eq!(x.matches("<triangle ").count(), 24);
        assert_eq!(x.matches("<object ").count(), 2);
        assert_eq!(x.matches("<item ").count(), 2);
        assert!(x.contains("name=\"cube &amp; co\" pid=\"1\" pindex=\"1\""));
        assert!(x.contains("displaycolor=\"#FF0000FF\"") && x.contains("a&lt;b"));
        // 20 mm across, and the winding still faces out after the turn.
        let num = |l: &str, k: &str| -> f64 {
            let s = &l[l.find(&format!(" {k}=\"")).unwrap() + k.len() + 3..];
            s[..s.find('"').unwrap()].parse().unwrap()
        };
        let one = &x[..x.find("</object>").unwrap()];
        let v: Vec<[f64; 3]> = one.lines().filter(|l| l.starts_with("<vertex ")).map(|l| ["x", "y", "z"].map(|k| num(l, k))).collect();
        assert!(v.iter().flatten().all(|c| (c.abs() - 10.0).abs() < 1e-4));
        let vol: f64 = one
            .lines()
            .filter(|l| l.starts_with("<triangle "))
            .map(|l| {
                let [a, b, c] = ["v1", "v2", "v3"].map(|k| v[num(l, k) as usize]);
                (a[0] * (b[1] * c[2] - b[2] * c[1]) + a[1] * (b[2] * c[0] - b[0] * c[2]) + a[2] * (b[0] * c[1] - b[1] * c[0])) / 6.0
            })
            .sum();
        assert!((vol - 8000.0).abs() < 1e-2, "{vol}");
        assert_eq!(export_3mf(&[Part::new("none", &none)], &[], 1.0), Err(ThreemfError::Empty));
    }
}
