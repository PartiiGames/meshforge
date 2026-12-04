//! STL import (binary and ASCII) and binary STL export.
//!
//! STL stores a triangle soup: every triangle repeats its three corner
//! positions. [`import_stl`] welds corners that lie within
//! [`StlOptions::weld_distance`] of each other (exact matches with 0) and
//! builds a half-edge mesh through the standard builder, so non-manifold
//! input is repaired per its policy (edges used by 3+ triangles or with
//! inconsistent winding are cut, extra vertex fans split) and reported in
//! [`StlReport`] instead of rejected. Facet normals in the file are ignored:
//! the winding defines the orientation.
//!
//! Format detection: a file whose size is exactly `84 + 50 * n` (with `n`
//! the triangle count at byte 80) is binary, even when its header starts
//! with `solid` (many binary writers do that). Otherwise a file starting
//! with `solid` is ASCII, and anything else is a binary file whose size does
//! not match its triangle count (an error).
//!
//! Memory is bounded by the input: a binary file's triangle count is checked
//! against its size before anything is allocated, and the ASCII parser only
//! stores what it has read.
//!
//! Axes: STL has no fixed up axis; with [`StlOptions::z_up`] the importer
//! turns Z-up data into meshforge's Y-up (`(x, y, z) -> (x, z, -y)`) and
//! [`export_stl`] does the inverse.

use crate::hash::FxBuild;
use crate::math::{cross, normalize, sub, Point3};
use crate::mesh::{BuildError, Mesh, NONE};
use std::collections::HashMap;
use std::fmt;

/// Default [`StlOptions::weld_distance`].
pub const DEFAULT_WELD_DISTANCE: f32 = 1e-5;

/// Import options.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct StlOptions {
    /// Corners closer than this become one vertex (0 = exact matches only).
    pub weld_distance: f32,
    /// The file is Z-up: rotate it to Y-up.
    pub z_up: bool,
    /// Refuse files with more triangles than this (checked before parsing
    /// a binary file, and while parsing an ASCII one).
    pub max_triangles: usize,
}

impl Default for StlOptions {
    fn default() -> Self {
        StlOptions {
            weld_distance: DEFAULT_WELD_DISTANCE,
            z_up: false,
            max_triangles: 1 << 26,
        }
    }
}

/// Binary or ASCII.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StlFormat {
    /// 80-byte header, u32 count, 50 bytes per triangle.
    Binary,
    /// `solid ... facet normal ... outer loop vertex ... endloop endfacet ... endsolid`.
    Ascii,
}

impl StlFormat {
    /// `"binary"` or `"ascii"`.
    pub fn as_str(self) -> &'static str {
        match self {
            StlFormat::Binary => "binary",
            StlFormat::Ascii => "ascii",
        }
    }
}

/// What [`import_stl`] read and repaired.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct StlReport {
    /// `"binary"` or `"ascii"`.
    pub format: &'static str,
    /// Triangles (ASCII: facets) in the file.
    pub triangles: usize,
    /// Distinct vertices after welding.
    pub vertices: usize,
    /// Faces dropped because welding collapsed them (zero area or repeated
    /// corners).
    pub degenerate: usize,
    /// Edges used by more than two triangles or twice in the same direction
    /// (inconsistent winding); cut into boundary edges.
    pub nonmanifold_edges: usize,
    /// Vertices duplicated so that every vertex has one fan of faces
    /// (bow-tie / touching-corner input).
    pub split_vertices: usize,
    /// Boundary (open) edges of the result: 0 for a closed, watertight shell.
    pub boundary_edges: usize,
}

impl StlReport {
    /// True when the input was a closed 2-manifold that needed no repair.
    pub fn is_watertight(&self) -> bool {
        self.degenerate == 0
            && self.nonmanifold_edges == 0
            && self.split_vertices == 0
            && self.boundary_edges == 0
    }

    /// One line for a warning, or `None` when the input was watertight.
    pub fn problems(&self) -> Option<String> {
        if self.is_watertight() {
            return None;
        }
        let mut p = Vec::new();
        if self.nonmanifold_edges > 0 {
            p.push(format!(
                "{} non-manifold edges cut (used by 3+ triangles or with flipped winding)",
                self.nonmanifold_edges
            ));
        }
        if self.split_vertices > 0 {
            p.push(format!(
                "{} vertices split where shells touch at a point",
                self.split_vertices
            ));
        }
        if self.degenerate > 0 {
            p.push(format!("{} degenerate triangles dropped", self.degenerate));
        }
        if self.boundary_edges > 0 {
            p.push(format!(
                "{} open boundary edges (not watertight)",
                self.boundary_edges
            ));
        }
        Some(p.join(", "))
    }
}

/// Why an STL file could not be imported.
#[derive(Clone, Debug, PartialEq)]
pub enum StlError {
    /// No triangles.
    Empty,
    /// A binary file shorter than its triangle count says.
    Truncated {
        /// Triangles in the header.
        triangles: u64,
        /// Bytes needed (`84 + 50 * triangles`).
        expected: u64,
        /// Bytes given.
        got: u64,
    },
    /// An ASCII file could not be parsed.
    Parse {
        /// 1-based line.
        line: usize,
        /// What went wrong.
        message: String,
    },
    /// More triangles than allowed.
    TooLarge {
        /// Triangles in the file (ASCII: read so far).
        triangles: u64,
        /// The limit.
        max: usize,
    },
    /// A coordinate is NaN or infinite.
    NonFinite {
        /// 0-based triangle.
        triangle: usize,
    },
    /// The weld distance is negative or not finite.
    BadWeldDistance,
    /// The mesh builder refused the triangles.
    Build(BuildError),
}

impl fmt::Display for StlError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            StlError::Empty => write!(f, "STL file has no triangles"),
            StlError::Truncated {
                triangles,
                expected,
                got,
            } => write!(
                f,
                "binary STL header says {triangles} triangles ({expected} bytes) but the file has {got} bytes (truncated, or not an STL file)"
            ),
            StlError::Parse { line, message } => write!(f, "ASCII STL line {line}: {message}"),
            StlError::TooLarge { triangles, max } => {
                write!(f, "STL file has {triangles} triangles, over the limit {max}")
            }
            StlError::NonFinite { triangle } => {
                write!(f, "STL triangle {triangle} has a NaN or infinite coordinate")
            }
            StlError::BadWeldDistance => write!(f, "weld_distance must be a finite number >= 0"),
            StlError::Build(e) => write!(f, "STL build: {e}"),
        }
    }
}
impl std::error::Error for StlError {}

fn starts_with_solid(bytes: &[u8]) -> bool {
    let t = bytes
        .iter()
        .position(|b| !b.is_ascii_whitespace())
        .map_or(&[][..], |i| &bytes[i..]);
    t.len() >= 5 && t[..5].eq_ignore_ascii_case(b"solid")
}

fn binary_count(bytes: &[u8]) -> Option<u64> {
    (bytes.len() >= 84)
        .then(|| u32::from_le_bytes([bytes[80], bytes[81], bytes[82], bytes[83]]) as u64)
}

/// The format and triangle count of an STL file, cheaply (binary: from the
/// header; ASCII: by counting `facet` keywords), for budget checks before
/// [`import_stl`]. Errors as `import_stl` would for a truncated binary file.
pub fn stl_triangle_count(bytes: &[u8]) -> Result<(StlFormat, u64), StlError> {
    if let Some(n) = binary_count(bytes) {
        if 84 + 50 * n == bytes.len() as u64 {
            return Ok((StlFormat::Binary, n));
        }
    }
    // ASCII STL never contains a NUL byte; binary triangle data nearly
    // always does. A `solid` header with NULs and room for its triangles
    // (plus padding) is binary.
    if let Some(n) = binary_count(bytes) {
        if starts_with_solid(bytes) && 84 + 50 * n <= bytes.len() as u64 && bytes.contains(&0) {
            return Ok((StlFormat::Binary, n));
        }
    }
    if starts_with_solid(bytes) {
        let n = bytes
            .split(|b| b.is_ascii_whitespace())
            .filter(|t| t.eq_ignore_ascii_case(b"facet"))
            .count();
        return Ok((StlFormat::Ascii, n as u64));
    }
    match binary_count(bytes) {
        Some(n) if 84 + 50 * n > bytes.len() as u64 => Err(StlError::Truncated {
            triangles: n,
            expected: 84 + 50 * n,
            got: bytes.len() as u64,
        }),
        // Trailing bytes after the last triangle: accepted (some writers pad).
        Some(n) => Ok((StlFormat::Binary, n)),
        None => Err(StlError::Truncated {
            triangles: 0,
            expected: 84,
            got: bytes.len() as u64,
        }),
    }
}

fn f32_at(b: &[u8], o: usize) -> f32 {
    f32::from_le_bytes([b[o], b[o + 1], b[o + 2], b[o + 3]])
}

/// Reads the corner positions of every triangle (ASCII facets with more
/// than 3 vertices are kept as polygons): flat corners plus face offsets.
fn read_polygons(
    bytes: &[u8],
    opts: &StlOptions,
) -> Result<(StlFormat, Vec<Point3>, Vec<u32>, usize), StlError> {
    let (format, n) = stl_triangle_count(bytes)?;
    if n > opts.max_triangles as u64 {
        return Err(StlError::TooLarge {
            triangles: n,
            max: opts.max_triangles,
        });
    }
    match format {
        StlFormat::Binary => {
            let n = n as usize;
            let mut pts = Vec::with_capacity(3 * n);
            for t in 0..n {
                let o = 84 + 50 * t + 12;
                for c in 0..3 {
                    let p = [
                        f32_at(bytes, o + 12 * c),
                        f32_at(bytes, o + 12 * c + 4),
                        f32_at(bytes, o + 12 * c + 8),
                    ];
                    if !p.iter().all(|x| x.is_finite()) {
                        return Err(StlError::NonFinite { triangle: t });
                    }
                    pts.push(p);
                }
            }
            let offsets = (0..=n as u32).map(|i| 3 * i).collect();
            Ok((format, pts, offsets, 0))
        }
        StlFormat::Ascii => {
            let (p, o, d) = parse_ascii(bytes, opts.max_triangles)?;
            Ok((format, p, o, d))
        }
    }
}

/// Most vertices one ASCII facet loop may have (the budget counts facets).
pub const MAX_LOOP_VERTICES: usize = 64;

fn parse_ascii(bytes: &[u8], max: usize) -> Result<(Vec<Point3>, Vec<u32>, usize), StlError> {
    let mut degenerate = 0usize;
    let mut pts: Vec<Point3> = Vec::new();
    let mut offsets: Vec<u32> = vec![0];
    let mut in_loop = false;
    let mut loop_start = 0usize;
    for (i, raw) in bytes.split(|&b| b == b'\n').enumerate() {
        let line = i + 1;
        let err = |m: String| StlError::Parse { line, message: m };
        let mut toks = raw
            .split(|b| b.is_ascii_whitespace())
            .filter(|t| !t.is_empty());
        let Some(kw) = toks.next() else { continue };
        let kw = kw.to_ascii_lowercase();
        match kw.as_slice() {
            b"solid" | b"endsolid" | b"facet" | b"endfacet" => {}
            b"outer" => {
                if in_loop {
                    return Err(err("'outer loop' inside another loop".into()));
                }
                in_loop = true;
                loop_start = pts.len();
            }
            b"vertex" => {
                if !in_loop {
                    return Err(err("'vertex' outside 'outer loop' ... 'endloop'".into()));
                }
                let mut p = [0.0f32; 3];
                for c in &mut p {
                    let t = toks
                        .next()
                        .ok_or_else(|| err("'vertex' needs 3 numbers".into()))?;
                    *c = std::str::from_utf8(t)
                        .ok()
                        .and_then(|s| s.parse::<f32>().ok())
                        .ok_or_else(|| {
                            err(format!(
                                "'{}' is not a number",
                                String::from_utf8_lossy(&t[..t.len().min(32)])
                            ))
                        })?;
                }
                if !p.iter().all(|x| x.is_finite()) {
                    return Err(StlError::NonFinite {
                        triangle: offsets.len() - 1,
                    });
                }
                if pts.len() - loop_start >= MAX_LOOP_VERTICES {
                    return Err(err(format!(
                        "a facet loop has more than {MAX_LOOP_VERTICES} vertices; STL facets are triangles (split the polygon)"
                    )));
                }
                pts.push(p);
            }
            b"endloop" => {
                if !in_loop {
                    return Err(err("'endloop' without 'outer loop'".into()));
                }
                in_loop = false;
                if pts.len() - loop_start < 3 {
                    // Fewer than 3 vertices: a degenerate facet, dropped.
                    pts.truncate(loop_start);
                    degenerate += 1;
                    continue;
                }
                if offsets.len() > max {
                    return Err(StlError::TooLarge {
                        triangles: offsets.len() as u64,
                        max,
                    });
                }
                if pts.len() > u32::MAX as usize {
                    return Err(StlError::Build(BuildError::TooLarge));
                }
                offsets.push(pts.len() as u32);
            }
            other => {
                return Err(err(format!(
                    "unexpected '{}' (expected solid, facet, outer loop, vertex, endloop, endfacet or endsolid)",
                    String::from_utf8_lossy(&other[..other.len().min(32)])
                )))
            }
        }
    }
    if in_loop {
        return Err(StlError::Parse {
            line: bytes.split(|&b| b == b'\n').count(),
            message: "file ends inside 'outer loop' (missing 'endloop')".into(),
        });
    }
    pts.truncate(*offsets.last().unwrap() as usize);
    Ok((pts, offsets, degenerate))
}

/// Welds `pts` within `eps` (0: exact bit match, with -0 = 0). Returns the
/// distinct positions and the index of each input point. Deterministic: a
/// point joins the lowest-index earlier vertex within `eps`.
pub(crate) fn weld(pts: &[Point3], eps: f32) -> (Vec<Point3>, Vec<u32>) {
    let mut out: Vec<Point3> = Vec::new();
    let mut idx = Vec::with_capacity(pts.len());
    if eps <= 0.0 {
        // Fx over one u128 key: the map's order is never read, so the
        // numbering (first occurrence) is the same with any hasher.
        let mut map: HashMap<u128, u32, FxBuild> =
            HashMap::with_capacity_and_hasher(pts.len() / 4 + 16, FxBuild::default());
        for p in pts {
            let [x, y, z] = p.map(|c| if c == 0.0 { 0 } else { c.to_bits() });
            let key = ((x as u128) << 64) | ((y as u128) << 32) | z as u128;
            let i = *map.entry(key).or_insert_with(|| {
                out.push(*p);
                out.len() as u32 - 1
            });
            idx.push(i);
        }
        return (out, idx);
    }
    // Cells in f64. Beyond 2^52 cells from the origin the f32 spacing is
    // far above eps, so such points only weld with identical ones: they are
    // keyed on their exact bits instead (a saturating cell index would pile
    // them into a few cells and make the scan quadratic).
    const HUGE: f64 = (1u64 << 52) as f64;
    let e = eps as f64;
    let e2 = eps * eps;
    let mut map: HashMap<[i64; 3], Vec<u32>, FxBuild> = HashMap::default();
    let mut exact: HashMap<[u32; 3], u32, FxBuild> = HashMap::default();
    for p in pts {
        let q = p.map(|c| c as f64 / e);
        if q.iter().any(|x| x.abs() > HUGE) {
            let key = p.map(|c| if c == 0.0 { 0 } else { c.to_bits() });
            let i = *exact.entry(key).or_insert_with(|| {
                out.push(*p);
                out.len() as u32 - 1
            });
            idx.push(i);
            continue;
        }
        let k = q.map(|x| x.floor() as i64);
        let mut best: Option<u32> = None;
        for dx in -1..=1i64 {
            for dy in -1..=1i64 {
                for dz in -1..=1i64 {
                    let kk = [
                        k[0].saturating_add(dx),
                        k[1].saturating_add(dy),
                        k[2].saturating_add(dz),
                    ];
                    if let Some(list) = map.get(&kk) {
                        for &j in list {
                            let d = sub(out[j as usize], *p);
                            if d[0] * d[0] + d[1] * d[1] + d[2] * d[2] <= e2
                                && best.is_none_or(|b| j < b)
                            {
                                best = Some(j);
                            }
                        }
                    }
                }
            }
        }
        let i = match best {
            Some(j) => j,
            None => {
                out.push(*p);
                let j = out.len() as u32 - 1;
                map.entry(k).or_default().push(j);
                j
            }
        };
        idx.push(i);
    }
    (out, idx)
}

/// Imports an STL file (binary or ASCII) as one mesh, welding coincident
/// corners. See the module docs for detection, welding and repair.
pub fn import_stl(bytes: &[u8], opts: &StlOptions) -> Result<(Mesh, StlReport), StlError> {
    if !(opts.weld_distance.is_finite() && opts.weld_distance >= 0.0) {
        return Err(StlError::BadWeldDistance);
    }
    let (format, mut pts, offsets, short_loops) = read_polygons(bytes, opts)?;
    if offsets.len() < 2 {
        return Err(StlError::Empty);
    }
    if opts.z_up {
        for p in &mut pts {
            *p = [p[0], p[2], -p[1]];
        }
    }
    let (pos, idx) = weld(&pts, opts.weld_distance);
    let (mesh, rep) = Mesh::from_flat_polygons(&pos, &idx, &offsets).map_err(StlError::Build)?;
    // Every boundary half-edge is on exactly one boundary loop.
    let boundary_edges = mesh.he.iter().filter(|h| h.face == NONE).count();
    let report = StlReport {
        format: format.as_str(),
        triangles: offsets.len() - 1 + short_loops,
        vertices: pos.len(),
        degenerate: rep.dropped_faces.len() + short_loops,
        nonmanifold_edges: rep.nonmanifold_edges,
        split_vertices: rep.split_vertices,
        boundary_edges,
    };
    if mesh.num_faces() == 0 {
        return Err(StlError::Empty);
    }
    Ok((mesh, report))
}

/// Bytes of a binary STL with `triangles` triangles.
pub fn stl_size(triangles: usize) -> usize {
    84 + 50 * triangles
}

/// Writes meshes as one binary STL (every face triangulated, facet normals
/// from the triangles; zero-area triangles get a zero normal). With `z_up`
/// the Y-up meshes are turned to Z-up (`(x, y, z) -> (x, -z, y)`).
pub fn export_stl(meshes: &[&Mesh], z_up: bool) -> Result<Vec<u8>, StlError> {
    let tris: Vec<Vec<[u32; 3]>> = meshes.iter().map(|m| m.to_triangles()).collect();
    let n: usize = tris.iter().map(Vec::len).sum();
    if n > u32::MAX as usize {
        return Err(StlError::TooLarge {
            triangles: n as u64,
            max: u32::MAX as usize,
        });
    }
    let mut out = Vec::with_capacity(stl_size(n));
    let mut header = [b' '; 80];
    let h = b"meshforge binary STL";
    header[..h.len()].copy_from_slice(h);
    out.extend_from_slice(&header);
    out.extend_from_slice(&(n as u32).to_le_bytes());
    let conv = |p: Point3| if z_up { [p[0], -p[2], p[1]] } else { p };
    for (m, ts) in meshes.iter().zip(&tris) {
        let pos = m.positions();
        for t in ts {
            let [a, b, c] = t.map(|v| conv(pos[v as usize]));
            let nrm = cross(sub(b, a), sub(c, a));
            let l2 = nrm[0] * nrm[0] + nrm[1] * nrm[1] + nrm[2] * nrm[2];
            let nrm = if l2 > 0.0 && l2.is_finite() {
                normalize(nrm)
            } else {
                [0.0; 3]
            };
            for v in [nrm, a, b, c] {
                for x in v {
                    out.extend_from_slice(&x.to_le_bytes());
                }
            }
            out.extend_from_slice(&[0, 0]);
        }
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn export_stl_ok(m: &[&Mesh], z_up: bool) -> Vec<u8> {
        export_stl(m, z_up).unwrap()
    }

    fn ascii_tetra() -> String {
        let p = [
            [0.0, 0.0, 0.0],
            [1.0, 0.0, 0.0],
            [0.0, 1.0, 0.0],
            [0.0, 0.0, 1.0],
        ];
        let f = [[0, 2, 1], [0, 1, 3], [0, 3, 2], [1, 2, 3]];
        let mut s = String::from("solid tet\n");
        for t in f {
            s.push_str("  facet normal 0 0 0\n    outer loop\n");
            for v in t {
                let q: [f32; 3] = p[v];
                s.push_str(&format!("      vertex {} {} {}\n", q[0], q[1], q[2]));
            }
            s.push_str("    endloop\n  endfacet\n");
        }
        s.push_str("endsolid tet\n");
        s
    }

    #[test]
    fn binary_round_trip_cube_is_watertight() {
        let cube = Mesh::cube(2.0);
        let b = export_stl_ok(&[&cube], false);
        assert_eq!(b.len(), stl_size(12));
        assert_eq!(stl_triangle_count(&b).unwrap(), (StlFormat::Binary, 12));
        let (m, r) = import_stl(&b, &StlOptions::default()).unwrap();
        m.validate().unwrap();
        assert!(r.is_watertight(), "{r:?}");
        assert_eq!((m.num_vertices(), m.num_faces()), (8, 12));
        assert_eq!(r.format, "binary");
        assert_eq!(m.bounding_box(), cube.bounding_box());
        // Exact welding finds the same 8 corners.
        let (m0, _) = import_stl(
            &b,
            &StlOptions {
                weld_distance: 0.0,
                ..Default::default()
            },
        )
        .unwrap();
        assert_eq!(m0.num_vertices(), 8);
        // Z-up round trip is the identity, and the file itself is Z-up.
        let bz = export_stl_ok(&[&Mesh::cylinder(0.5, 3.0, 8, true)], true);
        let o = StlOptions {
            z_up: true,
            ..Default::default()
        };
        let (mz, rz) = import_stl(&bz, &o).unwrap();
        assert!(rz.is_watertight());
        let bb = mz.bounding_box().unwrap();
        assert!((bb.max[1] - bb.min[1] - 3.0).abs() < 1e-5, "{bb:?}");
        let (raw, _) = import_stl(&bz, &StlOptions::default()).unwrap();
        let bb = raw.bounding_box().unwrap();
        assert!((bb.max[2] - bb.min[2] - 3.0).abs() < 1e-5, "{bb:?}");
        // Binary with a header starting "solid" is still binary.
        let mut s = b.clone();
        s[..5].copy_from_slice(b"solid");
        assert_eq!(import_stl(&s, &o).unwrap().1.format, "binary");
    }

    #[test]
    fn ascii_tetra_and_weld_distance() {
        let s = ascii_tetra();
        let (m, r) = import_stl(s.as_bytes(), &StlOptions::default()).unwrap();
        m.validate().unwrap();
        assert_eq!(r.format, "ascii");
        assert_eq!((r.triangles, r.vertices), (4, 4));
        assert!(r.is_watertight(), "{r:?}");
        assert!(m.faces().all(|f| {
            let n = m.face_normal(f);
            let c = m.face_centroid(f);
            crate::math::dot(n, sub(c, [0.25; 3])) > 0.0
        }));
        // Corners off by 1e-4: open with exact welding, closed with 1e-3.
        let shaky = s.replacen("vertex 1 0 0", "vertex 1.0001 0 0", 1);
        let exact = StlOptions {
            weld_distance: 0.0,
            ..Default::default()
        };
        let (om, r) = import_stl(shaky.as_bytes(), &exact).unwrap();
        assert!(r.boundary_edges > 0 && !r.is_watertight());
        assert_eq!(
            r.boundary_edges,
            om.boundary_loops().iter().map(|l| l.len()).sum::<usize>()
        );
        assert!(r.problems().unwrap().contains("open boundary"));
        let loose = StlOptions {
            weld_distance: 1e-3,
            ..Default::default()
        };
        let (_, r) = import_stl(shaky.as_bytes(), &loose).unwrap();
        assert!(r.is_watertight(), "{r:?}");
    }

    #[test]
    fn non_manifold_input_is_reported() {
        // Three triangles on one edge (a fin), plus one flipped duplicate.
        let tri = |a: [f32; 3], b: [f32; 3], c: [f32; 3]| {
            format!(
                "facet normal 0 0 0\nouter loop\nvertex {} {} {}\nvertex {} {} {}\nvertex {} {} {}\nendloop\nendfacet\n",
                a[0], a[1], a[2], b[0], b[1], b[2], c[0], c[1], c[2]
            )
        };
        let (o, x) = ([0.0, 0.0, 0.0], [1.0, 0.0, 0.0]);
        let s = format!(
            "solid fin\n{}{}{}endsolid\n",
            tri(o, x, [0.0, 1.0, 0.0]),
            tri(x, o, [0.0, -1.0, 0.0]),
            tri(o, x, [0.0, 0.0, 1.0]),
        );
        let (m, r) = import_stl(s.as_bytes(), &StlOptions::default()).unwrap();
        m.validate().unwrap();
        assert_eq!(r.nonmanifold_edges, 1, "{r:?}");
        assert!(r.problems().unwrap().contains("non-manifold"));
        // A degenerate facet (two equal corners) is dropped and counted.
        let s = format!("solid d\n{}endsolid\n", tri(o, x, x));
        assert_eq!(
            import_stl(s.as_bytes(), &StlOptions::default()).unwrap_err(),
            StlError::Empty
        );
    }

    #[test]
    fn bad_input_errors() {
        let o = StlOptions::default();
        assert!(matches!(
            import_stl(b"", &o),
            Err(StlError::Truncated { .. })
        ));
        assert!(matches!(
            import_stl(b"solid x\nendsolid x\n", &o),
            Err(StlError::Empty)
        ));
        // Header claims a billion triangles: refused without allocating.
        let mut b = vec![0u8; 84 + 50];
        b[80..84].copy_from_slice(&1_000_000_000u32.to_le_bytes());
        assert!(matches!(
            import_stl(&b, &o),
            Err(StlError::Truncated {
                triangles: 1_000_000_000,
                ..
            })
        ));
        let e = import_stl(
            b"solid x\nfacet normal 0 0 1\nouter loop\nvertex 1 two 3\n",
            &o,
        )
        .unwrap_err();
        assert!(matches!(e, StlError::Parse { line: 4, .. }), "{e}");
        let e = import_stl(
            b"solid x\nfacet normal 0 0 1\nouter loop\nvertex 1 2 3\n",
            &o,
        )
        .unwrap_err();
        assert!(e.to_string().contains("endloop"), "{e}");
        let e = import_stl(b"solid x\nbanana\n", &o).unwrap_err();
        assert!(e.to_string().contains("unexpected 'banana'"), "{e}");
        let e = import_stl(
            b"solid x\nouter loop\nvertex nan 0 0\nvertex 1 0 0\nvertex 0 1 0\nendloop\n",
            &o,
        )
        .unwrap_err();
        assert!(matches!(e, StlError::NonFinite { .. }), "{e}");
        let small = StlOptions {
            max_triangles: 3,
            ..Default::default()
        };
        assert!(matches!(
            import_stl(ascii_tetra().as_bytes(), &small),
            Err(StlError::TooLarge { .. })
        ));
        assert!(matches!(
            import_stl(
                ascii_tetra().as_bytes(),
                &StlOptions {
                    weld_distance: -1.0,
                    ..Default::default()
                }
            ),
            Err(StlError::BadWeldDistance)
        ));
    }

    #[test]
    fn review_cases() {
        let o = StlOptions::default();
        // Binary with a `solid` header and trailing padding stays binary.
        let mut b = export_stl_ok(&[&Mesh::cube(1.0)], false);
        b[..5].copy_from_slice(b"solid");
        b.extend_from_slice(&[0u8; 7]);
        let (m, r) = import_stl(&b, &o).unwrap();
        assert_eq!((r.format, m.num_faces()), ("binary", 12));
        // A NaN in binary data is refused.
        let mut b = export_stl_ok(&[&Mesh::cube(1.0)], false);
        b[84 + 12..84 + 16].copy_from_slice(&f32::NAN.to_le_bytes());
        assert!(matches!(
            import_stl(&b, &o),
            Err(StlError::NonFinite { triangle: 0 })
        ));
        // An oversized ASCII loop is refused (the budget counts facets).
        let mut s = String::from("solid big\nfacet normal 0 0 1\nouter loop\n");
        for i in 0..65 {
            let a = i as f32 * 0.1;
            s.push_str(&format!("vertex {} {} 0\n", a.cos(), a.sin()));
        }
        s.push_str("endloop\nendfacet\nendsolid\n");
        let e = import_stl(s.as_bytes(), &o).unwrap_err();
        assert!(e.to_string().contains("more than 64"), "{e}");
        // A loop with 2 vertices counts as a degenerate facet.
        let s = format!(
            "{}facet normal 0 0 1\nouter loop\nvertex 0 0 0\nvertex 1 0 0\nendloop\nendfacet\nendsolid\n",
            ascii_tetra().trim_end_matches("endsolid tet\n")
        );
        let (_, r) = import_stl(s.as_bytes(), &o).unwrap();
        assert_eq!((r.triangles, r.degenerate), (5, 1), "{r:?}");
    }

    /// Hostile coordinates far beyond the weld grid's range (|c / eps| >
    /// 2^52) must not pile into a few cells: 100k distinct points near 1e35
    /// weld in well under 2 s.
    #[test]
    fn huge_coordinates_weld_fast() {
        let pts: Vec<Point3> = (0..100_000u32)
            .map(|i| {
                let x = f32::from_bits(1e35f32.to_bits() + i);
                [x, -x, 1.0]
            })
            .collect();
        let t = std::time::Instant::now();
        let (out, idx) = weld(&pts, 1e-5);
        let dt = t.elapsed().as_secs_f64();
        assert_eq!(out.len(), 100_000);
        assert_eq!(idx[99_999], 99_999);
        assert!(dt < 2.0, "weld took {dt} s");
        // Identical huge points still weld.
        let (out, _) = weld(&[pts[0], pts[0], pts[1]], 1e-5);
        assert_eq!(out.len(), 2);
    }

    /// Arbitrary bytes (and mutated valid files) never panic and give a
    /// valid mesh or an error. The fuzz target `import_bytes` covers the
    /// same on a nightly toolchain.
    #[test]
    fn arbitrary_bytes_never_panic() {
        let mut seed = 0x9e37_79b9_7f4a_7c15u64;
        let mut rnd = || {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            seed
        };
        let bin = export_stl_ok(&[&Mesh::uv_sphere(1.0, 6, 4)], false);
        let asc = ascii_tetra().into_bytes();
        for i in 0..3000 {
            let mut b: Vec<u8> = match i % 3 {
                0 => (0..(rnd() % 400) as usize).map(|_| rnd() as u8).collect(),
                1 => bin.clone(),
                _ => asc.clone(),
            };
            if !b.is_empty() {
                for _ in 0..(rnd() % 8) {
                    let k = (rnd() as usize) % b.len();
                    b[k] = rnd() as u8;
                }
                if rnd() % 4 == 0 {
                    b.truncate((rnd() as usize) % b.len());
                }
            }
            for eps in [0.0, 1e-5, 0.3] {
                let o = StlOptions {
                    weld_distance: eps,
                    ..Default::default()
                };
                if let Ok((m, _)) = import_stl(&b, &o) {
                    m.validate().unwrap();
                }
            }
        }
    }
}
