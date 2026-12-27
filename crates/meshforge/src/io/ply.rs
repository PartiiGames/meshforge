//! PLY (Stanford polygon file) export and import: ASCII and binary, with
//! normals, UVs and vertex colours.
//!
//! PLY stores attributes per vertex, so [`export_ply`] splits vertices
//! where UVs, normals or colours differ between faces, and [`import_ply`]
//! joins vertices at exactly the same position again, keeping the values
//! per face corner. 8-bit colours are sRGB in the file and linear in the
//! mesh (like Blender's default); UVs flip to the glTF convention.
//!
//! The importer checks every count in the header against the bytes that
//! follow it before it allocates anything.

use super::part::{axes, from_srgb8, lines, push_f32, push_int, to_srgb8, to_unorm8, Part};
use crate::attr::{AttrData, AttrDomain, COLOR0, NORMAL, UV0};
use crate::hash::FxHashMap;
use crate::mesh::{BuildError, BuildReport, Mesh, NONE};
use std::fmt;

/// Why a PLY file could not be read or written.
#[derive(Clone, Debug, PartialEq)]
pub enum PlyError {
    /// The header is not a valid PLY header.
    Header(String),
    /// The data does not match the header.
    Data(String),
    /// Valid PLY this importer does not read.
    Unsupported(String),
    /// More vertices than a file can index.
    TooLarge,
    /// The faces were rejected by the mesh builder.
    Build(BuildError),
}

impl fmt::Display for PlyError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            PlyError::Header(m) => write!(f, "PLY header: {m}"),
            PlyError::Data(m) => write!(f, "PLY data: {m}"),
            PlyError::Unsupported(m) => write!(f, "PLY: {m}"),
            PlyError::TooLarge => write!(f, "PLY: more than 2^31 vertices"),
            PlyError::Build(e) => write!(f, "PLY build: {e}"),
        }
    }
}
impl std::error::Error for PlyError {}

/// PLY writer options.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct PlyOptions {
    /// Text instead of little-endian binary.
    pub ascii: bool,
    /// Write Z-up instead of Y-up.
    pub z_up: bool,
}

/// Writes `parts` as one PLY: normals when any part has them, UVs and
/// colours when any part has the layer (others get zeros and white).
pub fn export_ply(parts: &[Part], opts: &PlyOptions) -> Result<Vec<u8>, PlyError> {
    let any_n = parts.iter().any(|p| p.normals.is_some());
    let any_uv = parts.iter().any(|p| matches!(p.layer(UV0), Some((_, AttrData::Vec2(_)))));
    let any_c = parts
        .iter()
        .any(|p| matches!(p.layer(COLOR0), Some((_, AttrData::Vec4(_) | AttrData::Vec3(_)))));
    let normals: Vec<Option<AttrData>> =
        parts.iter().map(|p| p.normals.clone().map(AttrData::Vec3)).collect();
    let flats: Vec<_> = parts
        .iter()
        .zip(&normals)
        .map(|(p, n)| {
            let mut layers: Vec<&AttrData> = n.iter().collect();
            for name in [UV0, COLOR0] {
                if let Some((AttrDomain::Corner, l)) = p.layer(name) {
                    layers.push(l);
                }
            }
            crate::mesh::flatten::flatten_with(p.mesh, &layers, Vec::new())
        })
        .collect();
    let nv: usize = flats.iter().map(|f| f.vert_src.len()).sum();
    let nf: usize = parts.iter().map(|p| p.mesh.num_faces()).sum();
    if nv > i32::MAX as usize {
        return Err(PlyError::TooLarge);
    }
    let mut h = String::from("ply\n");
    h.push_str(if opts.ascii { "format ascii 1.0\n" } else { "format binary_little_endian 1.0\n" });
    h.push_str(&format!("comment meshforge\nelement vertex {nv}\n"));
    let mut props = |t: &str, names: &str| {
        for n in names.split(' ') {
            h.push_str(&format!("property {t} {n}\n"));
        }
    };
    props("float", "x y z");
    if any_n {
        props("float", "nx ny nz");
    }
    if any_uv {
        props("float", "s t");
    }
    if any_c {
        props("uchar", "red green blue alpha");
    }
    let wide = parts
        .iter()
        .any(|p| p.mesh.faces().any(|f| p.mesh.face_degree(f) > 255));
    h.push_str(&format!(
        "element face {nf}\nproperty list {} int vertex_indices\nend_header\n",
        if wide { "int" } else { "uchar" }
    ));
    let row = 12 + 12 * any_n as usize + 8 * any_uv as usize + 4 * any_c as usize;
    let mut out = Vec::with_capacity(h.len() + nv * row + nf * 17);
    out.extend_from_slice(h.as_bytes());
    let ascii = opts.ascii;
    for ((p, flat), n) in parts.iter().zip(&flats).zip(&normals) {
        let m = p.mesh;
        let uv = p.layer(UV0).and_then(|(d, l)| l.as_vec2().map(|l| (d, l)));
        let col = p.layer(COLOR0);
        let n = n.as_ref().and_then(|n| n.as_vec3());
        lines(&mut out, flat.vert_src.len(), |i, out| {
            let (v, c) = (flat.vert_src[i], flat.corner_src[i]);
            let at = |d: AttrDomain| match d {
                AttrDomain::Vertex => Some(v as usize),
                _ => (c != NONE).then_some(c as usize),
            };
            let start = out.len();
            let mut put = |xs: &[f32]| {
                for &x in xs {
                    if ascii {
                        if out.len() > start {
                            out.push(b' ');
                        }
                        push_f32(out, x);
                    } else {
                        out.extend_from_slice(&x.to_le_bytes());
                    }
                }
            };
            put(&axes(m.pos[v as usize], opts.z_up));
            if any_n {
                let x = n.and_then(|n| at(AttrDomain::Corner).map(|k| n[k])).unwrap_or([0.0; 3]);
                put(&axes(x, opts.z_up));
            }
            if any_uv {
                let x = uv.and_then(|(d, l)| at(d).map(|k| l[k])).map_or([0.0; 2], |t| [t[0], 1.0 - t[1]]);
                put(&x);
            }
            if any_c {
                let x = match col {
                    Some((d, AttrData::Vec4(l))) => at(d).map(|k| l[k]),
                    Some((d, AttrData::Vec3(l))) => at(d).map(|k| [l[k][0], l[k][1], l[k][2], 1.0]),
                    _ => None,
                }
                .unwrap_or([1.0; 4]);
                let b = [to_srgb8(x[0]), to_srgb8(x[1]), to_srgb8(x[2]), to_unorm8(x[3])];
                if ascii {
                    for x in b {
                        out.push(b' ');
                        push_int(out, x as i64);
                    }
                } else {
                    out.extend_from_slice(&b);
                }
            }
            if ascii {
                out.push(b'\n');
            }
        });
    }
    let mut base = 0u32;
    for (p, flat) in parts.iter().zip(&flats) {
        let m = p.mesh;
        let faces: Vec<crate::FaceId> = m.faces().collect();
        lines(&mut out, faces.len(), |i, out| {
            let k = m.face_degree(faces[i]);
            if ascii {
                push_int(out, k as i64);
            } else if wide {
                out.extend_from_slice(&(k as i32).to_le_bytes());
            } else {
                out.push(k as u8);
            }
            for h in m.face_halfedges(faces[i]) {
                let x = base + flat.corner_out[h.index()];
                if ascii {
                    out.push(b' ');
                    push_int(out, x as i64);
                } else {
                    out.extend_from_slice(&x.to_le_bytes());
                }
            }
            if ascii {
                out.push(b'\n');
            }
        });
        base += flat.vert_src.len() as u32;
    }
    Ok(out)
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Num {
    I8,
    U8,
    I16,
    U16,
    I32,
    U32,
    F32,
    F64,
}

impl Num {
    fn parse(s: &str) -> Option<Num> {
        Some(match s {
            "char" | "int8" => Num::I8,
            "uchar" | "uint8" => Num::U8,
            "short" | "int16" => Num::I16,
            "ushort" | "uint16" => Num::U16,
            "int" | "int32" => Num::I32,
            "uint" | "uint32" => Num::U32,
            "float" | "float32" => Num::F32,
            "double" | "float64" => Num::F64,
            _ => return None,
        })
    }
    fn size(self) -> usize {
        match self {
            Num::I8 | Num::U8 => 1,
            Num::I16 | Num::U16 => 2,
            Num::I32 | Num::U32 | Num::F32 => 4,
            Num::F64 => 8,
        }
    }
    fn is_float(self) -> bool {
        matches!(self, Num::F32 | Num::F64)
    }
    /// The value in the first [`Num::size`] bytes of `b`.
    fn read(self, b: &[u8], big: bool) -> f64 {
        macro_rules! rd {
            ($t:ty, $n:expr) => {{
                let a: [u8; $n] = b[..$n].try_into().expect("sized");
                (if big { <$t>::from_be_bytes(a) } else { <$t>::from_le_bytes(a) }) as f64
            }};
        }
        match self {
            Num::I8 => b[0] as i8 as f64,
            Num::U8 => b[0] as f64,
            Num::I16 => rd!(i16, 2),
            Num::U16 => rd!(u16, 2),
            Num::I32 => rd!(i32, 4),
            Num::U32 => rd!(u32, 4),
            Num::F32 => rd!(f32, 4),
            Num::F64 => rd!(f64, 8),
        }
    }
}

#[derive(Clone, Debug)]
struct Prop {
    name: String,
    /// Type of a list's length.
    list: Option<Num>,
    ty: Num,
}

#[derive(Clone, Debug)]
struct Element {
    name: String,
    count: u64,
    props: Vec<Prop>,
}

#[derive(Clone, Copy, PartialEq)]
enum Format {
    Ascii,
    Little,
    Big,
}

/// Longest header read: larger ones are not PLY.
const MAX_HEADER: usize = 1 << 16;

fn header(bytes: &[u8]) -> Result<(Format, Vec<Element>, &[u8]), PlyError> {
    let bad = |m: &str| PlyError::Header(m.to_string());
    let mut at = 0usize;
    let mut lines = 0;
    let mut format = None;
    let mut els: Vec<Element> = Vec::new();
    loop {
        let rest = &bytes[at..];
        let window = &rest[..rest.len().min(MAX_HEADER.saturating_sub(at) + 1)];
        let n = window
            .iter()
            .position(|&b| b == b'\n')
            .ok_or_else(|| bad("no end_header"))?;
        let line = std::str::from_utf8(&rest[..n]).unwrap_or("comment").trim();
        at += n + 1;
        lines += 1;
        if lines == 1 {
            if line != "ply" {
                return Err(bad("the file does not start with \"ply\""));
            }
            continue;
        }
        let mut it = line.split_whitespace();
        let num = |s: Option<&str>| -> Result<Num, PlyError> {
            let s = s.ok_or_else(|| bad("a property without a type"))?;
            Num::parse(s).ok_or_else(|| PlyError::Header(format!("unknown type {s:?}")))
        };
        match it.next() {
            Some("format") => {
                format = Some(match it.next() {
                    Some("ascii") => Format::Ascii,
                    Some("binary_little_endian") => Format::Little,
                    Some("binary_big_endian") => Format::Big,
                    f => return Err(PlyError::Header(format!("unknown format {f:?}"))),
                });
            }
            Some("element") => {
                let name = it.next().ok_or_else(|| bad("an element without a name"))?;
                let count = it
                    .next()
                    .and_then(|c| c.parse::<u64>().ok())
                    .ok_or_else(|| PlyError::Header(format!("element {name} has no valid count")))?;
                els.push(Element { name: name.into(), count, props: Vec::new() });
            }
            Some("property") => {
                let e = els.last_mut().ok_or_else(|| bad("a property before any element"))?;
                let first = it.next();
                let (list, ty) = if first == Some("list") {
                    let l = num(it.next())?;
                    if l.is_float() {
                        return Err(bad("a list length cannot be a float"));
                    }
                    (Some(l), num(it.next())?)
                } else {
                    (None, num(first)?)
                };
                let name = it.next().ok_or_else(|| bad("a property without a name"))?;
                e.props.push(Prop { name: name.into(), list, ty });
            }
            Some("end_header") => break,
            // comment, obj_info, blank
            _ => {}
        }
    }
    let format = format.ok_or_else(|| bad("no format line"))?;
    let body = &bytes[at..];
    // Every row takes at least its fixed bytes (ASCII: two per value, but
    // the last line's end may be missing), so counts are bounded by data.
    let mut need = 0u128;
    for e in &els {
        if e.props.is_empty() && e.count > 0 {
            return Err(PlyError::Header(format!("element {} has no properties", e.name)));
        }
        let row: usize = match format {
            Format::Ascii => 2 * e.props.len(),
            _ => e.props.iter().map(|p| p.list.unwrap_or(p.ty).size()).sum(),
        };
        need += e.count as u128 * row as u128;
    }
    if need > body.len() as u128 + 1 {
        return Err(PlyError::Data(format!(
            "the header promises at least {need} bytes of data, the file has {}",
            body.len()
        )));
    }
    Ok((format, els, body))
}

/// Faces the header announces (checked against the size of the file):
/// what [`import_ply`] would build, without reading the data.
pub fn ply_face_count(bytes: &[u8]) -> Result<u64, PlyError> {
    let (_, els, _) = header(bytes)?;
    Ok(els.iter().filter(|e| e.name == "face").map(|e| e.count).sum())
}

/// Reads values one after another.
struct Reader<'a> {
    b: &'a [u8],
    at: usize,
    format: Format,
}

impl Reader<'_> {
    fn next(&mut self, ty: Num) -> Result<f64, PlyError> {
        let end = || PlyError::Data("the file ends early".into());
        if self.format != Format::Ascii {
            let n = ty.size();
            let s = self.b.get(self.at..self.at + n).ok_or_else(end)?;
            self.at += n;
            return Ok(ty.read(s, self.format == Format::Big));
        }
        while self.b.get(self.at).is_some_and(|c| c.is_ascii_whitespace()) {
            self.at += 1;
        }
        let from = self.at;
        while self.b.get(self.at).is_some_and(|c| !c.is_ascii_whitespace()) {
            self.at += 1;
        }
        let t = &self.b[from..self.at];
        if t.is_empty() {
            return Err(end());
        }
        std::str::from_utf8(t)
            .ok()
            .and_then(|t| if ty == Num::F32 { t.parse::<f32>().ok().map(f64::from) } else { t.parse::<f64>().ok() })
            .ok_or_else(|| PlyError::Data(format!("bad number {:?}", String::from_utf8_lossy(&t[..t.len().min(32)]))))
    }

    /// A list length, checked against the bytes left.
    fn len(&mut self, ty: Num, item: Num) -> Result<usize, PlyError> {
        let n = self.next(ty)?;
        let least = if self.format == Format::Ascii { 2 } else { item.size() };
        let left = (self.b.len() - self.at + 1) / least;
        if n.is_nan() || n < 0.0 || n.fract() != 0.0 || n > left as f64 {
            return Err(PlyError::Data(format!("a list of {n} values does not fit the file")));
        }
        Ok(n as usize)
    }
}

/// Imports a PLY file as one mesh. `z_up`: turn the file's Z-up to Y-up.
pub fn import_ply(bytes: &[u8], z_up: bool) -> Result<(Mesh, BuildReport), PlyError> {
    let (format, els, body) = header(bytes)?;
    if els.iter().any(|e| e.name == "tristrips" && e.count > 0) {
        return Err(PlyError::Unsupported("triangle strips are not supported; save it with faces".into()));
    }
    for n in ["vertex", "face"] {
        if els.iter().filter(|e| e.name == n).count() != 1 {
            return Err(PlyError::Unsupported(format!(
                "one {n} element is needed (a point cloud has no faces to import)"
            )));
        }
    }
    let mut r = Reader { b: body, at: 0, format };
    let mut pos: Vec<[f32; 3]> = Vec::new();
    let mut nrm: Vec<[f32; 3]> = Vec::new();
    let mut uv: Vec<[f32; 2]> = Vec::new();
    let mut col: Vec<[f32; 4]> = Vec::new();
    let mut corners: Vec<u32> = Vec::new();
    let mut offsets: Vec<u32> = vec![0];
    let mut wedge_uv: Vec<[f32; 2]> = Vec::new();
    let mut any_wedge = false;
    let turn = |p: [f32; 3]| if z_up { [p[0], p[2], -p[1]] } else { p };
    for e in &els {
        if e.name == "vertex" {
            // Where each property goes: 0-2 position, 3-5 normal, 6-7 UV,
            // 8-11 colour.
            let slot = |p: &Prop| -> Option<usize> {
                if p.list.is_some() {
                    return None;
                }
                Some(match p.name.as_str() {
                    "x" => 0,
                    "y" => 1,
                    "z" => 2,
                    "nx" => 3,
                    "ny" => 4,
                    "nz" => 5,
                    "s" | "u" | "texture_u" => 6,
                    "t" | "v" | "texture_v" => 7,
                    "red" | "r" | "diffuse_red" => 8,
                    "green" | "g" | "diffuse_green" => 9,
                    "blue" | "b" | "diffuse_blue" => 10,
                    "alpha" | "a" | "diffuse_alpha" => 11,
                    _ => return None,
                })
            };
            let slots: Vec<Option<usize>> = e.props.iter().map(slot).collect();
            let has = |a: std::ops::Range<usize>| a.clone().all(|k| slots.contains(&Some(k)));
            if !has(0..3) {
                return Err(PlyError::Header("the vertex element has no x, y and z".into()));
            }
            let (hn, hu, hc) = (has(3..6), has(6..8), has(8..11));
            let n = e.count as usize; // checked against the data by `header`
            pos.reserve_exact(n);
            if hn {
                nrm.reserve_exact(n);
            }
            if hu {
                uv.reserve_exact(n);
            }
            if hc {
                col.reserve_exact(n);
            }
            for i in 0..n {
                let mut v = [0.0f32; 12];
                v[11] = 1.0;
                for (p, s) in e.props.iter().zip(&slots) {
                    if let Some(l) = p.list {
                        for _ in 0..r.len(l, p.ty)? {
                            r.next(p.ty)?;
                        }
                        continue;
                    }
                    let x = r.next(p.ty)?;
                    let Some(s) = *s else { continue };
                    v[s] = if s < 8 {
                        x as f32
                    } else {
                        match p.ty {
                            Num::F32 | Num::F64 => x as f32,
                            Num::U8 if s < 11 => from_srgb8(x.clamp(0.0, 255.0) as u8),
                            Num::U16 => (x / 65535.0) as f32,
                            _ => (x / 255.0) as f32,
                        }
                    };
                }
                if v[..3].iter().any(|x| !x.is_finite()) {
                    return Err(PlyError::Data(format!("vertex {i} has a non-finite coordinate")));
                }
                let clean = |x: f32| if x.is_finite() { x } else { 0.0 };
                pos.push(turn([v[0], v[1], v[2]]));
                if hn {
                    nrm.push(turn([clean(v[3]), clean(v[4]), clean(v[5])]));
                }
                if hu {
                    uv.push([clean(v[6]), 1.0 - clean(v[7])]);
                }
                if hc {
                    col.push([v[8], v[9], v[10], v[11]].map(clean));
                }
            }
        } else if e.name == "face" {
            let is_idx = |p: &Prop| p.list.is_some() && matches!(p.name.as_str(), "vertex_indices" | "vertex_index");
            if !e.props.iter().any(is_idx) {
                return Err(PlyError::Header("the face element has no vertex_indices list".into()));
            }
            offsets.reserve_exact(e.count as usize);
            for f in 0..e.count {
                let start = corners.len();
                let mut tex: Vec<f32> = Vec::new();
                for p in &e.props {
                    let Some(l) = p.list else {
                        r.next(p.ty)?;
                        continue;
                    };
                    let n = r.len(l, p.ty)?;
                    let (idx, wedge) = (is_idx(p), p.name == "texcoord");
                    for _ in 0..n {
                        let x = r.next(p.ty)?;
                        if idx {
                            if !(x >= 0.0 && x <= u32::MAX as f64 && x.fract() == 0.0) {
                                return Err(PlyError::Data(format!("face {f} has vertex index {x}")));
                            }
                            corners.push(x as u32);
                        } else if wedge {
                            tex.push(x as f32);
                        }
                    }
                }
                if corners.len() > (u32::MAX - 2) as usize {
                    return Err(PlyError::TooLarge);
                }
                let k = corners.len() - start;
                if tex.len() == 2 * k && k > 0 {
                    any_wedge = true;
                    wedge_uv.resize(start, [0.0; 2]);
                    wedge_uv.extend(tex.chunks_exact(2).map(|t| [t[0], 1.0 - t[1]].map(|x| if x.is_finite() { x } else { 0.0 })));
                }
                offsets.push(corners.len() as u32);
            }
        } else {
            for _ in 0..e.count {
                for p in &e.props {
                    let n = match p.list {
                        Some(l) => r.len(l, p.ty)?,
                        None => 1,
                    };
                    for _ in 0..n {
                        r.next(p.ty)?;
                    }
                }
            }
        }
    }
    if let Some(&c) = corners.iter().find(|&&c| c as usize >= pos.len()) {
        return Err(PlyError::Data(format!("a face uses vertex {c}, the file has {}", pos.len())));
    }
    wedge_uv.resize(corners.len(), [0.0; 2]);
    // Join vertices split for their attributes.
    let split = !(nrm.is_empty() && uv.is_empty() && col.is_empty());
    let mut src: Vec<u32> = Vec::new();
    let mut welded = corners.clone();
    if split {
        let mut first: FxHashMap<[u32; 3], u32> = FxHashMap::default();
        first.reserve(pos.len());
        let mut map = Vec::with_capacity(pos.len());
        for (i, p) in pos.iter().enumerate() {
            // -0 and 0 are one place.
            let key = p.map(|x| if x == 0.0 { 0 } else { x.to_bits() });
            let id = *first.entry(key).or_insert_with(|| {
                src.push(i as u32);
                src.len() as u32 - 1
            });
            map.push(id);
        }
        if src.len() < pos.len() {
            welded.iter_mut().for_each(|c| *c = map[*c as usize]);
        } else {
            src.clear();
        }
    }
    let joined: Vec<[f32; 3]>;
    let points = if src.is_empty() {
        &pos
    } else {
        joined = src.iter().map(|&i| pos[i as usize]).collect();
        &joined
    };
    let (mut mesh, rep) = Mesh::from_flat_polygons(points, &welded, &offsets).map_err(PlyError::Build)?;
    let origin = &rep.corner_origin;
    fn gather<T: Copy + Default>(origin: &[u32], from: impl Fn(usize) -> T) -> Vec<T> {
        origin
            .iter()
            .map(|&c| if c == u32::MAX { T::default() } else { from(c as usize) })
            .collect()
    }
    let mut set = |name: &str, d: AttrData| {
        mesh.set_attr(AttrDomain::Corner, name, d).expect("one value per half-edge");
    };
    if any_wedge {
        set(UV0, AttrData::Vec2(gather(origin, |c| wedge_uv[c])));
    } else if !uv.is_empty() {
        set(UV0, AttrData::Vec2(gather(origin, |c| uv[corners[c] as usize])));
    }
    if !nrm.is_empty() {
        set(NORMAL, AttrData::Vec3(gather(origin, |c| nrm[corners[c] as usize])));
    }
    if !col.is_empty() {
        set(COLOR0, AttrData::Vec4(gather(origin, |c| col[corners[c] as usize])));
    }
    Ok((mesh, rep))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample() -> Mesh {
        let mut m = Mesh::cube(1.0);
        let n = m.halfedge_slots();
        let mut uv = vec![[0.0; 2]; n];
        let mut col = vec![[1.0f32; 4]; n];
        for f in m.faces() {
            for (k, h) in m.face_halfedges(f).enumerate() {
                uv[h.index()] = [k as f32 * 0.25, f.index() as f32 * 0.125];
                col[h.index()] = [from_srgb8(f.index() as u8 * 40), 0.0, 1.0, 1.0];
            }
        }
        m.set_attr(AttrDomain::Corner, UV0, AttrData::Vec2(uv)).unwrap();
        m.set_attr(AttrDomain::Corner, COLOR0, AttrData::Vec4(col)).unwrap();
        m
    }

    #[test]
    fn round_trips() {
        let m = sample();
        let n = crate::ops::corner_normals(&m, crate::ops::NormalMode::Flat);
        let p = Part { normals: Some(n), ..Part::new("a", &m) };
        for ascii in [false, true] {
            for z_up in [false, true] {
                let b = export_ply(std::slice::from_ref(&p), &PlyOptions { ascii, z_up }).unwrap();
                assert_eq!(ply_face_count(&b).unwrap(), 6);
                let (r, rep) = import_ply(&b, z_up).unwrap();
                r.validate().unwrap();
                assert!(rep.is_clean());
                assert_eq!((r.num_vertices(), r.num_faces()), (8, 6));
                for (fa, fb) in m.faces().zip(r.faces()) {
                    for (a, b) in m.face_halfedges(fa).zip(r.face_halfedges(fb)) {
                        assert_eq!(m.position(m.from_vertex(a)), r.position(r.from_vertex(b)));
                        for l in [UV0, COLOR0] {
                            let v = |m: &Mesh, h: crate::HalfEdgeId| match m.attr(AttrDomain::Corner, l).unwrap() {
                                AttrData::Vec2(x) => x[h.index()].to_vec(),
                                AttrData::Vec4(x) => x[h.index()].to_vec(),
                                _ => unreachable!(),
                            };
                            assert_eq!(v(&m, a), v(&r, b), "{l}");
                        }
                    }
                }
            }
        }
    }

    #[test]
    fn reads_big_endian_and_extra_elements() {
        let mut b = b"ply\r\nformat binary_big_endian 1.0\r\ncomment x\r\nelement junk 2\r\nproperty list uchar short a\r\nelement vertex 3\r\nproperty double x\r\nproperty float y\r\nproperty float z\r\nelement face 1\r\nproperty uchar flag\r\nproperty list uchar uint vertex_index\r\nend_header\r\n".to_vec();
        b.extend([1, 0, 7, 0]);
        for p in [[0.0, 0.0], [1.0, 0.0], [0.0, 1.0f32]] {
            b.extend((p[0] as f64).to_be_bytes());
            b.extend(p[1].to_be_bytes());
            b.extend(0f32.to_be_bytes());
        }
        b.extend([9, 3, 0, 0, 0, 0, 0, 0, 0, 1, 0, 0, 0, 2]);
        let (m, _) = import_ply(&b, false).unwrap();
        assert_eq!((m.num_vertices(), m.num_faces()), (3, 1));
        // Every truncation is an error, never a panic.
        for k in 0..b.len() {
            assert!(import_ply(&b[..k], false).is_err(), "{k}");
        }
    }

    #[test]
    fn face_uvs_are_finite() {
        let t = "ply\nformat ascii 1.0\nelement vertex 3\nproperty float x\nproperty float y\nproperty float z\nelement face 1\nproperty list uchar int vertex_indices\nproperty list uchar float texcoord\nend_header\n0 0 0\n1 0 0\n0 1 0\n3 0 1 2 6 nan 0 inf 0.25 0.5 -inf\n";
        let (m, _) = import_ply(t.as_bytes(), false).unwrap();
        let uv = m.attr(AttrDomain::Corner, UV0).unwrap().as_vec2().unwrap();
        assert!(uv.iter().flatten().all(|x| x.is_finite()), "{uv:?}");
    }

    #[test]
    fn hostile_files_are_refused() {
        let h = |v: &str, f: &str, body: &str| {
            format!("ply\nformat ascii 1.0\nelement vertex {v}\nproperty float x\nproperty float y\nproperty float z\nelement face {f}\nproperty list uchar int vertex_indices\nend_header\n{body}")
        };
        let ok = h("3", "1", "0 0 0\n1 0 0\n0 1 0\n3 0 1 2");
        assert!(import_ply(ok.as_bytes(), false).is_ok());
        let verts = "0 0 0\n1 0 0\n0 1 0\n";
        for bad in [
            h("18446744073709551615", "1", verts),
            h("99999999999999999999999", "1", verts),
            h("-1", "1", verts),
            h("3", "4000000000", verts),
            h("3", "1", &format!("{verts}200 0 1 2")),
            h("3", "1", &format!("{verts}-3 0 1 2")),
            h("3", "1", &format!("{verts}3 0 1 9")),
            h("3", "1", &format!("{verts}3 0 1 -2")),
            h("3", "1", &format!("{verts}3 0 1 1.5")),
            h("3", "1", "0 0 nan\n1 0 0\n0 1 0\n3 0 1 2"),
            h("3", "1", "0 0 zzz\n1 0 0\n0 1 0\n3 0 1 2"),
            "ply\nformat ascii 1.0\nelement vertex 9999999999\nend_header\n".into(),
            "ply\nformat ascii 1.0\nproperty float x\nend_header\n".into(),
            "ply\nelement vertex 0\nend_header\n".into(),
            "plyformat".into(),
            String::new(),
        ] {
            assert!(import_ply(bad.as_bytes(), false).is_err(), "{bad}");
        }
        // Random damage: any result, no panic.
        let good = export_ply(&[Part::new("a", &sample())], &PlyOptions::default()).unwrap();
        for i in 0..good.len() * 4 {
            let mut b = good.clone();
            b[i / 4] ^= [1, 0x80, 0xff, 0x55][i % 4];
            let _ = import_ply(&b, false);
        }
    }
}
