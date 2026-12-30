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
use crate::mesh::{triangles::Rule, BuildError, Mesh, MeshView};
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
    /// Export: a mesh cannot be written as triangles (a face with fewer
    /// than 3 corners, or a triangle count that does not match the header).
    InvalidMesh {
        /// What is wrong.
        message: String,
    },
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
            StlError::InvalidMesh { message } => write!(f, "cannot write STL: {message}"),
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

/// Open-addressing table from exact point keys (coordinate bits, with
/// -0 = 0) to a `u32` value: `[x, y, z, value]` slots, so a lookup touches
/// one cache line. Load stays at or below 1/2.
struct KeyTable {
    slots: Vec<[u32; 4]>,
    shift: u32,
    /// High hash bits to skip (already used to pick this table).
    skip: u32,
    len: usize,
}

impl KeyTable {
    const EMPTY: u32 = u32::MAX;

    /// A table for about `distinct` keys (it grows when needed), homed on
    /// the hash bits below the top `skip`.
    fn new(distinct: usize, skip: u32) -> Self {
        let len = (2 * distinct).max(64).next_power_of_two();
        KeyTable {
            slots: vec![[0, 0, 0, Self::EMPTY]; len],
            shift: 64 - len.trailing_zeros(),
            skip,
            len: 0,
        }
    }

    #[inline]
    fn key(b: [u32; 3]) -> [u32; 3] {
        b.map(|x| if x & 0x7fff_ffff == 0 { 0 } else { x })
    }

    #[inline]
    fn hash(k: [u32; 3]) -> u64 {
        let a = ((k[0] as u64) << 32) | k[1] as u64;
        let mut h = (a ^ (k[2] as u64).rotate_left(29)).wrapping_mul(0x9E37_79B9_7F4A_7C15);
        h ^= h >> 31;
        h.wrapping_mul(0xBF58_476D_1CE4_E5B9)
    }

    /// Home slot of hash `h` (its high bits after `skip`).
    #[inline]
    fn home(&self, h: u64) -> usize {
        ((h << self.skip) >> self.shift) as usize
    }

    /// Loads the home slot (a read that warms the cache; see
    /// [`ExactWeld::insert_batch`]).
    #[inline]
    fn touch(&self, h: u64) -> u32 {
        self.slots[self.home(h)][3]
    }

    /// The value stored for key `k` (hash `h`), or `None` after storing
    /// `v` for it.
    #[inline]
    fn get_or_insert(&mut self, k: [u32; 3], h: u64, v: u32) -> Option<u32> {
        let mask = self.slots.len() - 1;
        let mut i = self.home(h);
        loop {
            let s = self.slots[i];
            if s[3] == Self::EMPTY {
                break;
            }
            if s[0] == k[0] && s[1] == k[1] && s[2] == k[2] {
                return Some(s[3]);
            }
            i = (i + 1) & mask;
        }
        self.slots[i] = [k[0], k[1], k[2], v];
        self.len += 1;
        if 2 * self.len > self.slots.len() {
            self.grow();
        }
        None
    }

    fn grow(&mut self) {
        let len = self.slots.len() * 2;
        let old = std::mem::replace(&mut self.slots, vec![[0, 0, 0, Self::EMPTY]; len]);
        self.shift = 64 - len.trailing_zeros();
        let mask = len - 1;
        for s in old.into_iter().filter(|s| s[3] != Self::EMPTY) {
            let mut i = self.home(Self::hash([s[0], s[1], s[2]]));
            while self.slots[i][3] != Self::EMPTY {
                i = (i + 1) & mask;
            }
            self.slots[i] = s;
        }
    }
}

/// Exact weld (bit-equal positions, with -0 = 0) of points that arrive in
/// order: a point gets the index of its first occurrence, so the numbering
/// does not depend on the table.
struct ExactWeld {
    table: KeyTable,
}

impl ExactWeld {
    /// Points per [`ExactWeld::insert_batch`] (a multiple of 3).
    const BATCH: usize = 48;

    /// `n`: the number of points to come; sized for a closed triangle mesh
    /// (about n / 6 distinct).
    fn new(n: usize) -> Self {
        ExactWeld {
            table: KeyTable::new(n / 6, 0),
        }
    }

    /// Pushes the index of each point (coordinate bits `b`) to `idx`, and
    /// each new point to `out`. The home slots of the whole batch are
    /// loaded first, independently, so their cache misses overlap; the
    /// inserts then find them in cache.
    fn insert_batch(&mut self, b: &[[u32; 3]], out: &mut Vec<Point3>, idx: &mut Vec<u32>) {
        let mut touch = 0u32;
        for &p in b {
            touch ^= self.table.touch(KeyTable::hash(KeyTable::key(p)));
        }
        std::hint::black_box(touch);
        for &p in b {
            let k = KeyTable::key(p);
            let id = out.len() as u32;
            idx.push(match self.table.get_or_insert(k, KeyTable::hash(k), id) {
                Some(i) => i,
                None => {
                    out.push(p.map(f32::from_bits));
                    id
                }
            });
        }
    }
}

/// Reads the corner coordinate bits of binary STL triangle records `recs`
/// into `dst` (3 per record), turned Y-up if `z_up`. Returns the index (in
/// `recs`) of the first record with a non-finite coordinate.
fn read_records(recs: &[u8], dst: &mut [[u32; 3]], z_up: bool) -> Option<usize> {
    let word = |r: &[u8], o: usize| u32::from_le_bytes([r[o], r[o + 1], r[o + 2], r[o + 3]]);
    for (t, (r, d)) in recs
        .chunks_exact(50)
        .zip(dst.chunks_exact_mut(3))
        .enumerate()
    {
        for c in 0..3 {
            let o = 12 + 12 * c;
            let b = [word(r, o), word(r, o + 4), word(r, o + 8)];
            if b.iter().any(|&x| x & 0x7f80_0000 == 0x7f80_0000) {
                return Some(t);
            }
            // Z-up to Y-up: (x, y, z) -> (x, z, -y); negation flips the sign bit.
            d[c] = if z_up {
                [b[0], b[2], b[1] ^ 0x8000_0000]
            } else {
                b
            };
        }
    }
    None
}

/// Points from which [`read_binary_welded`] welds on all threads.
#[cfg(all(feature = "rayon", not(test)))]
const PAR_WELD_MIN: usize = 1 << 16;
#[cfg(all(feature = "rayon", test))]
const PAR_WELD_MIN: usize = 1;

/// Binary STL with exact weld, straight from the triangle records: the
/// welded positions and each corner's index (same result as
/// [`read_polygons`] then [`weld`] with `eps == 0`).
fn read_binary_welded(
    bytes: &[u8],
    n: usize,
    z_up: bool,
) -> Result<(Vec<Point3>, Vec<u32>), StlError> {
    let recs = &bytes[84..84 + 50 * n];
    #[cfg(feature = "rayon")]
    if 3 * n >= PAR_WELD_MIN {
        return weld_records_parallel(recs, n, z_up);
    }
    weld_records_serial(recs, n, z_up)
}

/// [`read_binary_welded`] on one thread.
fn weld_records_serial(
    recs: &[u8],
    n: usize,
    z_up: bool,
) -> Result<(Vec<Point3>, Vec<u32>), StlError> {
    let mut out: Vec<Point3> = Vec::with_capacity(n / 2 + 16);
    let mut idx: Vec<u32> = Vec::with_capacity(3 * n);
    let mut t = ExactWeld::new(3 * n);
    let mut batch = [[0u32; 3]; ExactWeld::BATCH];
    const TRIS: usize = ExactWeld::BATCH / 3;
    for (k, chunk) in recs.chunks(50 * TRIS).enumerate() {
        let b = &mut batch[..chunk.len() / 50 * 3];
        if let Some(bad) = read_records(chunk, b, z_up) {
            return Err(StlError::NonFinite {
                triangle: k * TRIS + bad,
            });
        }
        t.insert_batch(b, &mut out, &mut idx);
    }
    Ok((out, idx))
}

/// Coordinate bits of point `i` (corner `i % 3` of record `i / 3`) of
/// binary STL records `recs`, as [`read_records`] gives it (finiteness is
/// checked there).
#[cfg(feature = "rayon")]
#[inline]
fn record_point(recs: &[u8], i: usize, z_up: bool) -> [u32; 3] {
    let o = 50 * (i / 3) + 12 + 12 * (i % 3);
    let r = &recs[o..o + 12];
    let w = |k: usize| u32::from_le_bytes([r[k], r[k + 1], r[k + 2], r[k + 3]]);
    let b = [w(0), w(4), w(8)];
    if z_up {
        [b[0], b[2], b[1] ^ 0x8000_0000]
    } else {
        b
    }
}

/// [`read_binary_welded`] on all threads, same result. Points are split by
/// the high bits of their key hash into parts that each weld in a small
/// (cache-sized) table, in increasing point order, so each point learns
/// its first occurrence; one ordered pass then numbers the first
/// occurrences as the serial weld does. The parts take 16 bytes per corner
/// (exact-size, freed before the result is numbered), and positions are read
/// back from the records, not copied.
#[cfg(feature = "rayon")]
fn weld_records_parallel(
    recs: &[u8],
    n: usize,
    z_up: bool,
) -> Result<(Vec<Point3>, Vec<u32>), StlError> {
    use rayon::prelude::*;
    use std::sync::atomic::{AtomicU32, Ordering::Relaxed};
    const PART_BITS: u32 = 6;
    const PARTS: usize = 1 << PART_BITS;
    let tris = n.div_ceil(4 * rayon::current_num_threads()).max(1024);
    // Every point as `[key x, key y, key z, point id]`, one exact-size
    // buffer per chunk: chunk `ci` holds the points of its records grouped
    // by part (in point order within a part), `starts[p]..starts[p + 1]`
    // being part `p`.
    type Starts = [u32; PARTS + 1];
    type Chunk = (Starts, Vec<[u32; 4]>);
    type Scratch = (Vec<[u32; 3]>, Vec<u8>);
    let chunks: Vec<Result<Chunk, usize>> = recs
        .par_chunks(50 * tris)
        .enumerate()
        .map_init(
            || -> Scratch { (Vec::new(), Vec::new()) },
            |(d, part), (ci, r)| {
                d.clear();
                d.resize(r.len() / 50 * 3, [0; 3]);
                if let Some(t) = read_records(r, d, z_up) {
                    return Err(ci * tris + t);
                }
                part.clear();
                let mut starts: Starts = [0; PARTS + 1];
                for b in d.iter_mut() {
                    *b = KeyTable::key(*b);
                    let p = (KeyTable::hash(*b) >> (64 - PART_BITS)) as u8;
                    part.push(p);
                    starts[p as usize + 1] += 1;
                }
                for p in 0..PARTS {
                    starts[p + 1] += starts[p];
                }
                let mut at = starts;
                let mut dst = vec![[0u32; 4]; d.len()];
                let base = (3 * ci * tris) as u32;
                for (j, (k, &p)) in d.iter().zip(part.iter()).enumerate() {
                    let s = &mut at[p as usize];
                    dst[*s as usize] = [k[0], k[1], k[2], base + j as u32];
                    *s += 1;
                }
                Ok((starts, dst))
            },
        )
        .collect();
    if let Some(t) = chunks
        .iter()
        .filter_map(|c| c.as_ref().err())
        .copied()
        .min()
    {
        return Err(StlError::NonFinite { triangle: t });
    }
    let chunks: Vec<Chunk> = chunks.into_iter().flatten().collect();
    // first[i]: the first point with point i's key.
    let first: Vec<AtomicU32> = (0..3 * n).map(|_| AtomicU32::new(0)).collect();
    (0..PARTS).into_par_iter().for_each(|p| {
        fn part(c: &Chunk, p: usize) -> &[[u32; 4]] {
            &c.1[c.0[p] as usize..c.0[p + 1] as usize]
        }
        let count: usize = chunks.iter().map(|c| part(c, p).len()).sum();
        let mut t = KeyTable::new(count / 4, PART_BITS);
        for &[x, y, z, i] in chunks.iter().flat_map(|c| part(c, p)) {
            let k = [x, y, z];
            let f = t.get_or_insert(k, KeyTable::hash(k), i).unwrap_or(i);
            first[i as usize].store(f, Relaxed);
        }
    });
    drop(chunks);
    // Number the first occurrences in order (first[i] <= i is already
    // numbered when i is reached).
    let mut idx: Vec<u32> = first.into_iter().map(AtomicU32::into_inner).collect();
    let mut out: Vec<Point3> = Vec::with_capacity(n / 2 + 16);
    for i in 0..idx.len() {
        let f = idx[i] as usize;
        idx[i] = if f == i {
            out.push(record_point(recs, i, z_up).map(f32::from_bits));
            out.len() as u32 - 1
        } else {
            idx[f]
        };
    }
    Ok((out, idx))
}

/// Welds `pts` within `eps` (0: exact bit match, with -0 = 0). Returns the
/// distinct positions and the index of each input point. Deterministic: a
/// point joins the lowest-index earlier vertex within `eps`.
pub(crate) fn weld(pts: &[Point3], eps: f32) -> (Vec<Point3>, Vec<u32>) {
    let mut out: Vec<Point3> = Vec::new();
    let mut idx = Vec::with_capacity(pts.len());
    if eps <= 0.0 {
        let mut t = ExactWeld::new(pts.len());
        let mut batch = Vec::with_capacity(ExactWeld::BATCH);
        for c in pts.chunks(ExactWeld::BATCH) {
            batch.clear();
            batch.extend(c.iter().map(|p| p.map(f32::to_bits)));
            t.insert_batch(&batch, &mut out, &mut idx);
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
    let w = weld_file(bytes, opts)?;
    build_welded(w)
}

/// [`import_stl`] taking the file by value: the file's bytes are freed as
/// soon as the corners are welded, before the half-edge mesh is built, which
/// lowers peak memory by the file's size. Same result.
pub fn import_stl_owned(bytes: Vec<u8>, opts: &StlOptions) -> Result<(Mesh, StlReport), StlError> {
    let w = weld_file(&bytes, opts)?;
    drop(bytes);
    build_welded(w)
}

/// The welded soup of a file: everything [`build_welded`] needs, none of it
/// borrowing the file.
struct Welded {
    format: StlFormat,
    pos: Vec<Point3>,
    idx: Vec<u32>,
    offsets: Vec<u32>,
    short_loops: usize,
}

fn weld_file(bytes: &[u8], opts: &StlOptions) -> Result<Welded, StlError> {
    if !(opts.weld_distance.is_finite() && opts.weld_distance >= 0.0) {
        return Err(StlError::BadWeldDistance);
    }
    let (format, n) = stl_triangle_count(bytes)?;
    let (pos, idx, offsets, short_loops) = if format == StlFormat::Binary
        && opts.weld_distance == 0.0
        && n <= opts.max_triangles as u64
    {
        if n == 0 {
            return Err(StlError::Empty);
        }
        let n = n as usize;
        let (pos, idx) = read_binary_welded(bytes, n, opts.z_up)?;
        let offsets: Vec<u32> = (0..=n as u32).map(|i| 3 * i).collect();
        (pos, idx, offsets, 0)
    } else {
        let (_, mut pts, offsets, short_loops) = read_polygons(bytes, opts)?;
        if offsets.len() < 2 {
            return Err(StlError::Empty);
        }
        if opts.z_up {
            for p in &mut pts {
                *p = [p[0], p[2], -p[1]];
            }
        }
        let (pos, idx) = weld(&pts, opts.weld_distance);
        (pos, idx, offsets, short_loops)
    };
    Ok(Welded {
        format,
        pos,
        idx,
        offsets,
        short_loops,
    })
}

fn build_welded(w: Welded) -> Result<(Mesh, StlReport), StlError> {
    let Welded {
        format,
        pos,
        idx,
        offsets,
        short_loops,
    } = w;
    let vertices = pos.len();
    let (mesh, counts) =
        Mesh::from_flat_polygons_counted(pos, &idx, &offsets).map_err(StlError::Build)?;
    let report = StlReport {
        format: format.as_str(),
        triangles: offsets.len() - 1 + short_loops,
        vertices,
        degenerate: counts.dropped_faces + short_loops,
        nonmanifold_edges: counts.nonmanifold_edges,
        split_vertices: counts.split_vertices,
        // Every boundary half-edge is on exactly one boundary loop.
        boundary_edges: counts.boundary_half_edges,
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

/// Triangles [`export_stl`] writes for `meshes`: every face of degree `d`
/// gives `d - 2` (see [`Mesh::triangulate`]).
/// (Faces with fewer than 3 corners, which a valid mesh never has, count 0;
/// [`stl_triangles_checked`] refuses them.)
pub fn stl_triangles(meshes: &[&Mesh]) -> usize {
    meshes
        .iter()
        .map(|m| m.faces().map(|f| m.face_degree(f).saturating_sub(2)).sum::<usize>())
        .sum()
}

/// [`stl_triangles`], refusing what [`export_stl`] would refuse: a face with
/// fewer than 3 corners ([`StlError::InvalidMesh`]) or more triangles than
/// a binary STL holds ([`StlError::TooLarge`]). Callers that write to a file
/// can check this before creating it.
pub fn stl_triangles_checked(meshes: &[&Mesh]) -> Result<usize, StlError> {
    for (k, m) in meshes.iter().enumerate() {
        if let Some((f, d)) = m.faces().map(|f| (f, m.face_degree(f))).find(|&(_, d)| d < 3) {
            return Err(StlError::InvalidMesh {
                message: format!(
                    "mesh {k}, face {} has {d} corners (a face needs at least 3); validate or rebuild the mesh",
                    f.0
                ),
            });
        }
    }
    let n = stl_triangles(meshes);
    if n > u32::MAX as usize {
        return Err(StlError::TooLarge {
            triangles: n as u64,
            max: u32::MAX as usize,
        });
    }
    Ok(n)
}

/// Writes meshes as one binary STL (every face triangulated, facet normals
/// from the triangles; zero-area triangles get a zero normal). With `z_up`
/// the Y-up meshes are turned to Z-up (`(x, y, z) -> (x, -z, y)`).
///
/// Same bytes as [`export_stl_to`], collected in memory.
pub fn export_stl(meshes: &[&Mesh], z_up: bool) -> Result<Vec<u8>, StlError> {
    let _rule = Rule::Today.enter();
    let n = stl_triangles_checked(meshes)?;
    let mut out = Vec::with_capacity(stl_size(n));
    // Writing to a Vec fails only on a triangle count mismatch.
    write_stl(meshes, z_up, n, &mut out).map_err(|e| {
        e.get_ref()
            .and_then(|x| x.downcast_ref::<StlError>())
            .cloned()
            .unwrap_or_else(|| StlError::InvalidMesh {
                message: e.to_string(),
            })
    })?;
    Ok(out)
}

/// [`export_stl`] of mesh views (e.g. an evaluated modifier stack's
/// `EvaluationView::mesh_view`): the same bytes as `export_stl` of the
/// meshes the views stand for ([`MeshView::to_mesh`]).
pub fn export_stl_views(meshes: &[MeshView], z_up: bool) -> Result<Vec<u8>, StlError> {
    let _rule = Rule::Today.enter();
    stl_views(meshes, z_up)
}

/// [`export_stl_views`] with triangles by this thread's [`Rule`]: for
/// commands.
pub(crate) fn stl_views(meshes: &[MeshView], z_up: bool) -> Result<Vec<u8>, StlError> {
    let tops: Vec<&Mesh> = meshes.iter().map(|v| v.topology()).collect();
    let n = stl_triangles_checked(&tops)?;
    let mut out = Vec::with_capacity(stl_size(n));
    // Writing to a Vec fails only on a triangle count mismatch.
    write_stl_views(meshes, z_up, n, &mut out).map_err(|e| {
        e.get_ref()
            .and_then(|x| x.downcast_ref::<StlError>())
            .cloned()
            .unwrap_or_else(|| StlError::InvalidMesh {
                message: e.to_string(),
            })
    })?;
    Ok(out)
}

/// [`export_stl`] streamed to `w`: faces are triangulated one at a time and
/// records are written in 1 MiB chunks, so memory stays small and constant
/// whatever the mesh size (`w` need not be buffered). Returns the bytes
/// written. What [`stl_triangles_checked`] refuses (too many triangles, a
/// face with fewer than 3 corners) is refused before anything is written, as
/// an [`std::io::ErrorKind::InvalidInput`] error wrapping the [`StlError`];
/// a record count that disagrees with the header is an
/// [`std::io::ErrorKind::InvalidData`] error.
pub fn export_stl_to<W: std::io::Write>(
    meshes: &[&Mesh],
    z_up: bool,
    mut w: W,
) -> std::io::Result<usize> {
    let _rule = Rule::Today.enter();
    let n = stl_triangles_checked(meshes)
        .map_err(|e| std::io::Error::new(std::io::ErrorKind::InvalidInput, e))?;
    write_stl(meshes, z_up, n, &mut w)?;
    w.flush()?;
    Ok(stl_size(n))
}

/// [`export_stl_to`] of mesh views: the same bytes as [`export_stl_views`].
pub fn export_stl_views_to<W: std::io::Write>(
    meshes: &[MeshView],
    z_up: bool,
    mut w: W,
) -> std::io::Result<usize> {
    let _rule = Rule::Today.enter();
    let tops: Vec<&Mesh> = meshes.iter().map(|v| v.topology()).collect();
    let n = stl_triangles_checked(&tops)
        .map_err(|e| std::io::Error::new(std::io::ErrorKind::InvalidInput, e))?;
    write_stl_views(meshes, z_up, n, &mut w)?;
    w.flush()?;
    Ok(stl_size(n))
}

/// Writes the header for `n` triangles and every face's triangles, in face
/// slot order (the order of [`Mesh::to_triangles`]).
fn write_stl<W: std::io::Write>(
    meshes: &[&Mesh],
    z_up: bool,
    n: usize,
    w: &mut W,
) -> std::io::Result<()> {
    // Just under 1 MiB of records: few write calls (each costs a system
    // call; expensive in sandboxed VMs), small fixed memory.
    const CHUNK: usize = 50 * 20971;
    let mut header = [b' '; 84];
    let h = b"meshforge binary STL";
    header[..h.len()].copy_from_slice(h);
    header[80..].copy_from_slice(&(n as u32).to_le_bytes());
    w.write_all(&header)?;
    let mut buf: Vec<u8> = Vec::with_capacity(CHUNK.min(50 * n));
    let mut tris = Vec::new();
    let mut scratch = Vec::new();
    let conv = |p: Point3| if z_up { [p[0], -p[2], p[1]] } else { p };
    let mut written = 0usize;
    for m in meshes {
        let pos = &m.pos;
        for f in m.faces() {
            tris.clear();
            m.triangulate_face_into(f, &mut tris, &mut scratch);
            for t in &tris {
                let [a, b, c] = t.map(|h| conv(pos[m.he[h.index()].from as usize]));
                let nrm = cross(sub(b, a), sub(c, a));
                let l2 = nrm[0] * nrm[0] + nrm[1] * nrm[1] + nrm[2] * nrm[2];
                let nrm = if l2 > 0.0 && l2.is_finite() {
                    normalize(nrm)
                } else {
                    [0.0; 3]
                };
                let mut rec = [0u8; 50];
                for (k, x) in [nrm, a, b, c].iter().flatten().enumerate() {
                    rec[4 * k..4 * k + 4].copy_from_slice(&x.to_le_bytes());
                }
                buf.extend_from_slice(&rec);
                if buf.len() + 50 > CHUNK {
                    w.write_all(&buf)?;
                    written += buf.len();
                    buf.clear();
                }
            }
        }
    }
    w.write_all(&buf)?;
    written += buf.len();
    if written != 50 * n {
        // Never leave a file whose header disagrees with its records
        // unreported (cannot happen after `stl_triangles_checked`).
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidData,
            StlError::InvalidMesh {
                message: format!(
                    "wrote {} triangles but the header says {n}",
                    written / 50
                ),
            },
        ));
    }
    Ok(())
}

/// [`write_stl`] of mesh views (the same records, read through the views).
fn write_stl_views<W: std::io::Write>(
    meshes: &[MeshView],
    z_up: bool,
    n: usize,
    w: &mut W,
) -> std::io::Result<()> {
    // Just under 1 MiB of records: few write calls (each costs a system
    // call; expensive in sandboxed VMs), small fixed memory.
    const CHUNK: usize = 50 * 20971;
    let mut header = [b' '; 84];
    let h = b"meshforge binary STL";
    header[..h.len()].copy_from_slice(h);
    header[80..].copy_from_slice(&(n as u32).to_le_bytes());
    w.write_all(&header)?;
    let mut buf: Vec<u8> = Vec::with_capacity(CHUNK.min(50 * n));
    let mut tris = Vec::new();
    let mut scratch = Vec::new();
    let conv = |p: Point3| if z_up { [p[0], -p[2], p[1]] } else { p };
    let mut written = 0usize;
    for v in meshes {
        let (m, pos) = (v.topology(), v.positions());
        for f in m.faces() {
            tris.clear();
            m.triangulate_face_into_at(f, pos, &mut tris, &mut scratch);
            for t in &tris {
                let [a, b, c] = t.map(|h| conv(pos[m.he[h.index()].from as usize]));
                let nrm = cross(sub(b, a), sub(c, a));
                let l2 = nrm[0] * nrm[0] + nrm[1] * nrm[1] + nrm[2] * nrm[2];
                let nrm = if l2 > 0.0 && l2.is_finite() {
                    normalize(nrm)
                } else {
                    [0.0; 3]
                };
                let mut rec = [0u8; 50];
                for (k, x) in [nrm, a, b, c].iter().flatten().enumerate() {
                    rec[4 * k..4 * k + 4].copy_from_slice(&x.to_le_bytes());
                }
                buf.extend_from_slice(&rec);
                if buf.len() + 50 > CHUNK {
                    w.write_all(&buf)?;
                    written += buf.len();
                    buf.clear();
                }
            }
        }
    }
    w.write_all(&buf)?;
    written += buf.len();
    if written != 50 * n {
        // Never leave a file whose header disagrees with its records
        // unreported (cannot happen after `stl_triangles_checked`).
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidData,
            StlError::InvalidMesh {
                message: format!(
                    "wrote {} triangles but the header says {n}",
                    written / 50
                ),
            },
        ));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::handles::FaceId;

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

    /// The exporter before streaming (whole-mesh `to_triangles`), frozen:
    /// the streamed one must write the same bytes.
    fn old_export_stl(meshes: &[&Mesh], z_up: bool) -> Vec<u8> {
        let tris: Vec<Vec<[u32; 3]>> = meshes.iter().map(|m| m.to_triangles()).collect();
        let n: usize = tris.iter().map(Vec::len).sum();
        let mut out = Vec::new();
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
        out
    }

    #[test]
    fn triangle_count_mismatch_is_an_error() {
        let cube = Mesh::cube(1.0);
        let mut out = Vec::new();
        let e = write_stl(&[&cube], false, 13, &mut out).unwrap_err();
        assert_eq!(e.kind(), std::io::ErrorKind::InvalidData);
        let inner = e.get_ref().and_then(|x| x.downcast_ref::<StlError>()).unwrap();
        assert!(matches!(inner, StlError::InvalidMesh { .. }), "{inner}");
        assert!(e.to_string().contains("wrote 12 triangles but the header says 13"), "{e}");
        assert_eq!(stl_triangles_checked(&[&cube]), Ok(12));
    }

    #[test]
    fn streamed_export_matches_the_frozen_exporter() {
        // Concave n-gon (ear clipping), quads, triangles, convex n-gon caps,
        // a deleted face (dead slot) and a mesh big enough for several chunks.
        let l = Mesh::from_polygons(
            &[
                [0.0, 0.0, 0.0],
                [2.0, 0.0, 0.0],
                [2.0, 1.0, 0.0],
                [1.0, 1.0, 0.0],
                [1.0, 2.0, 0.0],
                [0.0, 2.0, 0.0],
            ],
            &[[0u32, 1, 2, 3, 4, 5]],
        )
        .unwrap();
        let mut holed = Mesh::uv_sphere(1.0, 16, 8);
        holed.delete_face(FaceId(3), false).unwrap();
        let big = Mesh::uv_sphere(1.0, 256, 128); // ~3 MiB: several write chunks
        let cyl = Mesh::cylinder(0.5, 3.0, 9, true);
        let cube = Mesh::cube(1.0);
        let sets: [&[&Mesh]; 4] = [&[&l], &[&holed, &cyl], &[&big], &[&cube, &l, &big, &holed]];
        for meshes in sets {
            for z_up in [false, true] {
                let want = old_export_stl(meshes, z_up);
                assert_eq!(stl_triangles(meshes), (want.len() - 84) / 50);
                assert_eq!(export_stl_ok(meshes, z_up), want);
                let mut got = Vec::new();
                let n = export_stl_to(meshes, z_up, &mut got).unwrap();
                assert_eq!(n, want.len());
                assert!(got == want, "streamed bytes differ");
            }
        }
    }

    #[test]
    fn owned_import_matches_borrowed() {
        let sphere = Mesh::uv_sphere(1.0, 64, 32);
        let ascii = ascii_tetra();
        for bytes in [export_stl_ok(&[&sphere], false), ascii.into_bytes()] {
            for weld_distance in [0.0, DEFAULT_WELD_DISTANCE] {
                for z_up in [false, true] {
                    let o = StlOptions { weld_distance, z_up, ..Default::default() };
                    let (a, ra) = import_stl(&bytes, &o).unwrap();
                    let (b, rb) = import_stl_owned(bytes.clone(), &o).unwrap();
                    assert_eq!(ra, rb);
                    assert_eq!(a.positions(), b.positions());
                    assert_eq!(a.to_triangles(), b.to_triangles());
                }
            }
        }
        assert_eq!(import_stl_owned(Vec::new(), &StlOptions::default()).err(), import_stl(&[], &StlOptions::default()).err());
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

    /// The direct binary weld (serial and, with rayon, parallel) gives the
    /// same positions (bit for bit), indices and errors as reading the
    /// points and welding them with `weld(.., 0.0)`.
    #[test]
    fn binary_weld_matches_read_then_weld() {
        let mut seed = 0x2545_f491_4f6c_dd1du64;
        let mut rnd = || {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            seed
        };
        let vals = [0.0f32, -0.0, 1.0, -1.0, 0.5, 1e-40, -1e-40, 3.25];
        for case in 0..40 {
            let n = [0, 1, 7, 1500, 5000][case % 5] + (rnd() % 50) as usize;
            let mut b = vec![0u8; 84];
            b[80..84].copy_from_slice(&(n as u32).to_le_bytes());
            for _ in 0..n {
                b.extend_from_slice(&[0u8; 12]);
                for _ in 0..9 {
                    let mut x = vals[(rnd() % vals.len() as u64) as usize];
                    if case % 7 == 6 && rnd() % 4000 == 0 {
                        x = if rnd() % 2 == 0 {
                            f32::NAN
                        } else {
                            f32::INFINITY
                        };
                    }
                    b.extend_from_slice(&x.to_le_bytes());
                }
                b.extend_from_slice(&[0u8; 2]);
            }
            for z_up in [false, true] {
                let o = StlOptions {
                    weld_distance: 0.0,
                    z_up,
                    ..Default::default()
                };
                let want = read_polygons(&b, &o).map(|(_, mut pts, _, _)| {
                    if z_up {
                        for p in &mut pts {
                            *p = [p[0], p[2], -p[1]];
                        }
                    }
                    weld(&pts, 0.0)
                });
                let bits = |r: &Result<(Vec<Point3>, Vec<u32>), StlError>| {
                    r.as_ref()
                        .map(|(p, i)| {
                            (
                                p.iter().map(|q| q.map(f32::to_bits)).collect::<Vec<_>>(),
                                i.clone(),
                            )
                        })
                        .map_err(|e| e.to_string())
                };
                let recs = &b[84..];
                let serial = weld_records_serial(recs, n, z_up);
                assert_eq!(bits(&serial), bits(&want), "serial, case {case}");
                #[cfg(feature = "rayon")]
                {
                    let par = weld_records_parallel(recs, n, z_up);
                    assert_eq!(bits(&par), bits(&want), "parallel, case {case}");
                }
            }
        }
    }

    /// The exact weld (`weld(.., 0.0)`) against a frozen copy of the weld
    /// before the open-addressing table (std `HashMap` on the key bits):
    /// same positions bit for bit and same indices, with +-0, subnormals
    /// and heavy duplication.
    #[test]
    fn exact_weld_matches_the_frozen_hashmap_weld() {
        fn old_exact_weld(pts: &[Point3]) -> (Vec<Point3>, Vec<u32>) {
            let mut out: Vec<Point3> = Vec::new();
            let mut idx = Vec::with_capacity(pts.len());
            let mut map: HashMap<[u32; 3], u32> = HashMap::new();
            for p in pts {
                let key = p.map(|c| if c == 0.0 { 0 } else { c.to_bits() });
                let i = *map.entry(key).or_insert_with(|| {
                    out.push(*p);
                    out.len() as u32 - 1
                });
                idx.push(i);
            }
            (out, idx)
        }
        let mut seed = 0x1234_5678_9abc_def1u64;
        let mut rnd = || {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            seed
        };
        let vals = [0.0f32, -0.0, 1.0, -1.0, 1e-40, -1e-40, f32::MIN_POSITIVE, 7.5];
        for case in 0..200 {
            let n = (rnd() % 20_000) as usize;
            // Few distinct values per coordinate: heavy duplication.
            let k = 1 + rnd() % 64;
            let pts: Vec<Point3> = (0..n)
                .map(|_| {
                    let mut p = [0f32; 3];
                    for c in &mut p {
                        let r = rnd();
                        *c = if r % 2 == 0 {
                            vals[(r >> 8) as usize % vals.len()]
                        } else {
                            ((r >> 8) % k) as f32 * 0.25
                        };
                    }
                    p
                })
                .collect();
            let (want_p, want_i) = old_exact_weld(&pts);
            let (got_p, got_i) = weld(&pts, 0.0);
            assert_eq!(got_i, want_i, "indices, case {case}");
            let bits = |v: &[Point3]| v.iter().map(|q| q.map(f32::to_bits)).collect::<Vec<_>>();
            assert_eq!(bits(&got_p), bits(&want_p), "positions, case {case}");
        }
    }
}
