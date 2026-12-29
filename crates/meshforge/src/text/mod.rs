//! 3D text: strings to closed, manifold solids for signs, labels and titles.
//!
//! The text lies in the XY plane reading along +X with Y up, and is extruded
//! along Z: the front faces +Z at `z = depth / 2`, the back faces -Z at
//! `z = -depth / 2`. Every face carries a semantic tag in the face layer
//! [`TAG_LAYER`] (`"tags"`, the command API's built-in tag bits):
//! `front`, `back`, `side` or `bevel`.
//!
//! Fonts ([`Font`]): the [built-in font](builtin), a blocky geometric face
//! drawn for meshforge (A-Z, a-z, 0-9 and basic punctuation), or a
//! TrueType font (`glyf` outlines) the caller supplies as bytes (feature
//! `ttf`).
//!
//! Without a bevel, built-in glyphs are built from their cells directly
//! (caps of quads and half-cell triangles). Otherwise each glyph's contours
//! are flattened, unioned under the nonzero rule on an integer grid (so
//! overlapping contours and holes come out right), optionally inset in
//! rings for a round or chamfered bevel, and the caps are ear-clipped with
//! holes ([`geom`]).

pub mod builtin;
#[cfg(feature = "ttf")]
#[doc(hidden)]
pub mod fixture;
pub mod font;
pub(crate) mod geom;
mod on_curve;

pub use font::{Font, MAX_GLYPH_POINTS};
pub use on_curve::{build_text_on_curve, CurveText};
#[cfg(feature = "ttf")]
pub use font::{FontError, TtfFont};

use crate::attr::{AttrData, AttrDomain, UV0};
use crate::math::Point3;
use crate::Mesh;
use geom::IP;
use std::collections::hash_map::Entry;
use std::collections::{HashMap, HashSet};

/// Face layer (`I32`) holding the built-in face tags as bits: the command
/// API's tag layer (`command::tags`), so `{"tag":"front"}` selects the
/// letter faces and edits carry the tags on.
pub const TAG_LAYER: &str = "tags";
/// Tag bit of the front cap (`front`, bit 4 of the built-in tags).
pub const TAG_FRONT: i32 = 1 << 4;
/// Tag bit of the back cap (`back`, bit 5).
pub const TAG_BACK: i32 = 1 << 5;
/// Tag bit of the side walls (`side`, bit 2).
pub const TAG_SIDE: i32 = 1 << 2;
/// Tag bit of the bevel rings (`bevel`, bit 12: the same tag the `bevel`
/// op writes).
pub const TAG_BEVEL: i32 = 1 << 12;

/// Longest text [`build_text`] accepts, in characters.
pub const MAX_CHARS: usize = 10_000;

/// Outline work [`build_text`] and [`predict_faces`] may do per call, in
/// inner-loop steps of the union, nesting, inset and triangulation
/// algorithms (about a second of CPU). Past it they fail with
/// [`TextError::TooMuchWork`].
pub const MAX_WORK: u64 = 200_000_000;

/// Outline points [`build_text`] and [`predict_faces`] may load per call,
/// all distinct glyphs together (each glyph is also capped at
/// [`MAX_GLYPH_POINTS`]); bounds memory. Past it they fail with
/// [`TextError::TooMuchWork`].
pub const MAX_TEXT_POINTS: usize = 1_000_000;

/// Reads glyph `c`'s outline and charges its points to `loaded` (at most
/// [`MAX_TEXT_POINTS`]) and to `work`.
fn load_glyph(
    font: &Font,
    c: char,
    o: &TextOptions,
    loaded: &mut usize,
    work: &mut geom::Work,
) -> Result<Option<font::GlyphSrc>, TextError> {
    let g = font.glyph(c, o.curve_segments)?;
    if let Some(src) = &g {
        let n: usize = src.polys.iter().map(Vec::len).sum();
        *loaded = loaded.saturating_add(n);
        if *loaded > MAX_TEXT_POINTS || !work.spend(n as u64) {
            return Err(TextError::TooMuchWork { ch: c });
        }
    }
    Ok(g)
}

/// Why a text could not be built (all from a loaded font's outlines; the
/// built-in font never fails).
#[derive(Clone, Debug, PartialEq)]
pub enum TextError {
    /// A glyph has more than [`MAX_GLYPH_POINTS`] points once its curves
    /// are flattened.
    GlyphTooComplex {
        /// The character.
        ch: char,
        /// Its point count (at least).
        points: usize,
    },
    /// The outlines took more than [`MAX_WORK`] steps to process.
    TooMuchWork {
        /// The character being processed when the allowance ran out.
        ch: char,
    },
    /// A glyph's outline is unusable (a damaged or hostile font).
    BadOutline {
        /// The character.
        ch: char,
        /// What is wrong.
        reason: String,
    },
    /// The outlines did not make a valid mesh.
    BadMesh {
        /// What the mesh builder reported.
        reason: String,
    },
}

impl std::fmt::Display for TextError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            TextError::GlyphTooComplex { ch, points } => write!(
                f,
                "glyph {ch:?} is too complex: {points} points (after flattening curves) or drawing steps; at most {MAX_GLYPH_POINTS} points"
            ),
            TextError::TooMuchWork { ch } => write!(
                f,
                "the font's outlines are too complex to process (ran out of work at glyph {ch:?})"
            ),
            TextError::BadOutline { ch, reason } => {
                write!(f, "the font's outline for {ch:?} is unusable: {reason}")
            }
            TextError::BadMesh { reason } => {
                write!(f, "the font's outlines did not make a valid mesh: {reason}")
            }
        }
    }
}

impl std::error::Error for TextError {}

/// Horizontal alignment of each line.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Align {
    /// Lines start at x = 0.
    Left,
    /// Lines are centred on x = 0.
    #[default]
    Center,
    /// Lines end at x = 0.
    Right,
}

/// Vertical placement of the text block.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum VAlign {
    /// The first line's baseline is at y = 0.
    Baseline,
    /// The first line's cap top is at y = 0.
    Top,
    /// The block from the first cap top to the last baseline is centred on y = 0.
    #[default]
    Center,
    /// The last line's baseline is at y = 0.
    Bottom,
}

/// Options for [`build_text`].
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct TextOptions {
    /// Height of a capital letter (> 0).
    pub size: f32,
    /// Extrusion depth along Z (> 0).
    pub depth: f32,
    /// Horizontal alignment.
    pub align: Align,
    /// Vertical placement.
    pub valign: VAlign,
    /// Extra space between letters, as a fraction of `size` (0 = the font's
    /// own spacing; negative tightens).
    pub letter_spacing: f32,
    /// Baseline-to-baseline distance as a multiple of the font's line height.
    pub line_spacing: f32,
    /// One mesh per drawn glyph instead of one mesh for the whole text.
    pub per_glyph: bool,
    /// Bevel width (and depth) on the front and back edges, in world units
    /// (0 = sharp edges). Reduced per glyph where strokes are too thin.
    pub bevel: f32,
    /// Rings across the bevel: 1 = a flat chamfer, more = rounder.
    pub bevel_segments: u32,
    /// Straight pieces per curve of a TrueType / OpenType outline.
    pub curve_segments: u32,
}

impl Default for TextOptions {
    fn default() -> Self {
        TextOptions {
            size: 1.0,
            depth: 0.2,
            align: Align::Center,
            valign: VAlign::Center,
            letter_spacing: 0.0,
            line_spacing: 1.0,
            per_glyph: false,
            bevel: 0.0,
            bevel_segments: 2,
            curve_segments: 8,
        }
    }
}

/// One drawn glyph.
#[derive(Clone, Debug, PartialEq)]
pub struct GlyphInfo {
    /// The character.
    pub ch: char,
    /// Line index (0 = first).
    pub line: usize,
}

/// Output of [`build_text`].
#[derive(Clone, Debug)]
pub struct TextBuild {
    /// One mesh (whole text), or one per drawn glyph with `per_glyph`. Empty
    /// when nothing is drawable (only spaces or missing characters).
    pub meshes: Vec<Mesh>,
    /// The drawn glyphs in order (whitespace and missing characters left out).
    pub glyphs: Vec<GlyphInfo>,
    /// Characters the font does not have (each once, in order of appearance);
    /// they are left out and advance like a space.
    pub missing: Vec<char>,
    /// Number of lines.
    pub lines: usize,
    /// Width of the widest line (advance-based).
    pub width: f32,
    /// Height from the first cap top to the last baseline.
    pub height: f32,
    /// Glyphs whose bevel was made narrower (or dropped) to keep their
    /// outline valid, each once.
    pub bevel_reduced: Vec<char>,
    /// Glyphs whose bevel was left out because it is narrower than one grid
    /// step (see [`MIN_BEVEL_STEP`]), each once.
    pub bevel_dropped: Vec<char>,
    /// Bevel rings actually used: the lowest over the bevelled glyphs, below
    /// `bevel_segments` where a narrow bevel needed fewer rings to keep each
    /// ring step on the grid. `None` when no glyph has a bevel.
    pub bevel_segments_used: Option<u32>,
    /// Cap triangles taken without the ear test (0 for clean outlines; more
    /// means a self-touching outline the triangulator had to force).
    pub forced_triangles: usize,
}

/// Faces of the solid for one glyph: two caps of one face per piece, plus
/// one side quad per boundary edge.
fn glyph_faces(rows: &[&str]) -> u64 {
    let pieces = builtin::pieces(rows);
    let edges = boundary_edges(&pieces).len();
    2 * pieces.len() as u64 + edges as u64
}

type P = (i32, i32);

/// Directed piece edges with no reverse twin: the outline, filled on the left.
fn boundary_edges(pieces: &[Vec<P>]) -> Vec<(P, P)> {
    let mut all: HashSet<(P, P)> = HashSet::new();
    for p in pieces {
        for k in 0..p.len() {
            all.insert((p[k], p[(k + 1) % p.len()]));
        }
    }
    let mut out = Vec::new();
    for p in pieces {
        for k in 0..p.len() {
            let (a, b) = (p[k], p[(k + 1) % p.len()]);
            if !all.contains(&(b, a)) {
                out.push((a, b));
            }
        }
    }
    out
}

/// Whether `build_text` takes the cell path (built-in font, no bevel).
fn cell_path(font: &Font, o: &TextOptions) -> bool {
    matches!(font, Font::Builtin) && o.bevel <= 0.0
}

/// Rings of the side walls: 2, or 2 + 2 x bevel_segments with a bevel.
fn ring_count(o: &TextOptions) -> usize {
    if o.bevel > 0.0 {
        2 + 2 * o.bevel_segments.max(1) as usize
    } else {
        2
    }
}

/// Face count [`build_text`] will produce for `text` (all meshes together),
/// without building any mesh: exact, or an upper bound where a bevel will be
/// reduced. Outline work is done once per distinct character, within
/// [`MAX_WORK`]; errors are those of [`build_text`].
pub fn predict_faces(text: &str, font: &Font, o: &TextOptions) -> Result<u64, TextError> {
    let mut cache: HashMap<char, u64> = HashMap::new();
    let cells = cell_path(font, o);
    let rings = ring_count(o) as u64;
    let mut work = geom::Work::new(MAX_WORK);
    let mut loaded = 0usize;
    let mut n = 0u64;
    for c in text.chars() {
        if c.is_whitespace() {
            continue;
        }
        let f = match cache.get(&c) {
            Some(&f) => f,
            None => {
                let f = if cells {
                    builtin::glyph(c).map_or(0, glyph_faces)
                } else if let Some(src) = load_glyph(font, c, o, &mut loaded, &mut work)? {
                    let shapes = geom::union_nonzero(&src.polys, &mut work);
                    if work.over() {
                        return Err(TextError::TooMuchWork { ch: c });
                    }
                    shapes
                        .iter()
                        .map(|sh| {
                            let v = sh.vertices() as u64;
                            let tris = v + 2 * sh.holes.len() as u64 - 2;
                            2 * tris + v * (rings - 1)
                        })
                        .sum()
                } else {
                    0
                };
                cache.insert(c, f);
                f
            }
        };
        n = n.saturating_add(f);
    }
    Ok(n)
}

/// One glyph made ready for meshing (grid units, before placement).
struct ShapeGeom {
    /// Outer loop then holes, filled side on the left.
    loops: Vec<Vec<[f64; 2]>>,
    /// Per-vertex inset directions (same layout as `loops`).
    miters: Vec<Vec<[f64; 2]>>,
    /// Cap triangles, indices into the loops' vertices in order.
    tris: Vec<[u32; 3]>,
}

struct GlyphGeom {
    shapes: Vec<ShapeGeom>,
    /// Bevel inset in grid units actually used.
    inset: f64,
    reduced: bool,
    /// A bevel was asked for but is narrower than [`MIN_BEVEL_STEP`].
    dropped: bool,
    forced: usize,
}

const MITER_LIMIT: f64 = 3.0;
/// Smallest step, in grid units, between two bevel rings. Ring points are
/// rounded to the grid, so a smaller step can round to no step at all: the
/// rings coincide in x and y and a bevel face stands vertical. Bevels
/// narrower than one grid unit (under 1/7168 of the cap height in the
/// built-in font) are
/// dropped, and the ring count drops until every step is a grid unit.
const MIN_BEVEL_STEP: f64 = 1.0;

/// Bevel segments that keep every ring step at least [`MIN_BEVEL_STEP`]
/// wide: at most `wanted`, at least 1 (with `inset >= MIN_BEVEL_STEP`). The
/// narrowest step is the one next to the side wall, `inset * (1 - cos(90deg / segs))`.
fn bevel_segments_for(inset: f64, wanted: u32) -> usize {
    let mut segs = wanted.max(1) as usize;
    while segs > 1 {
        let a = std::f64::consts::FRAC_PI_2 / segs as f64;
        let step = inset * (1.0 - geom::sin_q(std::f64::consts::FRAC_PI_2 - a));
        if step >= MIN_BEVEL_STEP {
            break;
        }
        segs -= 1;
    }
    segs
}

/// Where an outline point goes at inset `w`: a grid point again.
#[inline]
fn inset_point(p: &[f64; 2], miter: &[f64; 2], w: f64) -> [f64; 2] {
    [(p[0] + miter[0] * w).round(), (p[1] + miter[1] * w).round()]
}

/// The bevel's inset in grid units of `scale`, before it is narrowed to fit.
fn grid_inset(o: &TextOptions, scale: f64) -> f64 {
    (o.bevel as f64).min(0.45 * o.depth as f64).max(0.0) / scale
}

/// The glyph's caps, loops and bevel insets; stops early (with a partial
/// result) once `work` is spent.
fn glyph_geom(src: &font::GlyphSrc, inset: f64, work: &mut geom::Work) -> GlyphGeom {
    let shapes = geom::union_nonzero(&src.polys, work);
    // An inset wider than the glyph is never valid; clamping keeps the
    // inset points on the grid's safe range.
    let extent = shapes
        .iter()
        .flat_map(|s| s.outer.iter())
        .flat_map(|p| [p[0], p[1]])
        .fold((i64::MAX, i64::MIN), |(lo, hi), v| (lo.min(v), hi.max(v)));
    let inset = inset.min((extent.1.saturating_sub(extent.0)).max(0) as f64);
    let mut sg: Vec<ShapeGeom> = shapes
        .iter()
        .map(|sh| {
            let loops: Vec<Vec<[f64; 2]>> = sh
                .loops()
                .map(|l| l.iter().map(|p| [p[0] as f64, p[1] as f64]).collect())
                .collect();
            // Without an inset the directions are never used (an inset of
            // 0 moves no point), so they are left at zero.
            let miters = if inset > 0.0 {
                loops.iter().map(|l| geom::miters(l, MITER_LIMIT)).collect()
            } else {
                loops.iter().map(|l| vec![[0.0; 2]; l.len()]).collect()
            };
            ShapeGeom {
                loops,
                miters,
                tris: Vec::new(),
            }
        })
        .collect();
    let orig: Vec<Vec<IP>> = shapes.iter().flat_map(|s| s.loops().cloned()).collect();
    let inner = |w: f64| -> Vec<Vec<IP>> {
        sg.iter()
            .flat_map(|s| {
                s.loops.iter().zip(&s.miters).map(move |(l, m)| {
                    l.iter()
                        .zip(m)
                        .map(|(p, d)| inset_point(p, d, w).map(|x| x as i64))
                        .collect::<Vec<IP>>()
                })
            })
            .collect()
    };
    // Loops per shape, to check that insets keep holes inside their outer
    // loop and outside each other (insets that swallow a loop cross nothing).
    let counts: Vec<usize> = sg.iter().map(|s| s.loops.len()).collect();
    let nested = |rings: &[Vec<IP>], work: &mut geom::Work| -> bool {
        let mut i = 0;
        for &n in &counts {
            let (outer, holes) = (&rings[i], &rings[i + 1..i + n]);
            let len: usize = rings[i..i + n].iter().map(|l| l.len()).sum();
            if !work.spend((len as u64).saturating_mul(n as u64)) {
                return false;
            }
            for (k, h) in holes.iter().enumerate() {
                if !geom::inside(outer, h[0]) {
                    return false;
                }
                if holes
                    .iter()
                    .enumerate()
                    .any(|(j, o)| j != k && geom::inside(o, h[0]))
                {
                    return false;
                }
            }
            i += n;
        }
        true
    };
    let mut w = inset;
    let mut reduced = false;
    if w > 0.0 {
        let mut ok = false;
        for _ in 0..6 {
            let r = inner(w);
            if geom::loops_valid(&r, &orig, work) && nested(&r, work) {
                ok = true;
                break;
            }
            w *= 0.5;
            reduced = true;
        }
        if !ok {
            w = 0.0;
        }
    }
    let dropped = w > 0.0 && w < MIN_BEVEL_STEP;
    if w < MIN_BEVEL_STEP {
        w = 0.0;
    }
    // An inset of 0 leaves the grid points as they are.
    let rings = if w > 0.0 { inner(w) } else { orig };
    let mut forced = 0;
    let mut li = 0;
    for s in &mut sg {
        let mut id = 0u32;
        let mut tag = |l: &Vec<IP>| -> Vec<(IP, u32)> {
            l.iter()
                .map(|&p| {
                    id += 1;
                    (p, id - 1)
                })
                .collect()
        };
        let outer = tag(&rings[li]);
        let holes: Vec<Vec<(IP, u32)>> = (1..s.loops.len()).map(|k| tag(&rings[li + k])).collect();
        li += s.loops.len();
        let (t, f) = geom::triangulate(&outer, &holes, work);
        s.tris = t;
        forced += f;
    }
    GlyphGeom {
        shapes: sg,
        inset: w,
        reduced,
        dropped,
        forced,
    }
}

/// Polygon soup with per-corner UVs and per-face tags; faces as flat
/// corner lists (`offsets[f]..offsets[f + 1]`).
struct Soup {
    pos: Vec<Point3>,
    corners: Vec<u32>,
    offsets: Vec<u32>,
    uvs: Vec<[f32; 2]>,
    tags: Vec<i32>,
}

impl Default for Soup {
    fn default() -> Self {
        Soup {
            pos: Vec::new(),
            corners: Vec::new(),
            offsets: vec![0],
            uvs: Vec::new(),
            tags: Vec::new(),
        }
    }
}

impl Soup {
    fn push(
        &mut self,
        face: impl IntoIterator<Item = u32>,
        uv: impl IntoIterator<Item = [f32; 2]>,
        tag: i32,
    ) {
        self.corners.extend(face);
        self.uvs.extend(uv);
        debug_assert_eq!(self.corners.len(), self.uvs.len());
        self.offsets.push(self.corners.len() as u32);
        self.tags.push(tag);
    }

    /// [`Soup::push`] from slices.
    #[inline]
    fn push_slices(&mut self, face: &[u32], uv: &[[f32; 2]], tag: i32) {
        self.corners.extend_from_slice(face);
        self.uvs.extend_from_slice(uv);
        self.offsets.push(self.corners.len() as u32);
        self.tags.push(tag);
    }

    /// Room for `faces` more faces with `corners` corners in all.
    fn reserve(&mut self, faces: usize, corners: usize) {
        self.corners.reserve(corners);
        self.uvs.reserve(corners);
        self.offsets.reserve(faces);
        self.tags.reserve(faces);
    }

    /// Number of faces.
    fn faces(&self) -> usize {
        self.tags.len()
    }

    fn into_mesh(self) -> Result<Mesh, TextError> {
        // Built-in glyphs always build (tested); a hostile font's outlines
        // may not.
        let mut m = Mesh::from_flat_polygons_no_report(&self.pos, &self.corners, &self.offsets)
            .map_err(|e| TextError::BadMesh {
                reason: e.to_string(),
            })?;
        // Clean builder output keeps input face order and starts each loop
        // at the face's first input corner (as the primitives rely on).
        let mut uv = vec![[0.0f32; 2]; m.halfedge_slots()];
        let mut tags = vec![0i32; m.face_slots()];
        let mut k = 0;
        for (i, f) in m.faces().enumerate() {
            tags[f.index()] = self.tags[i];
            for h in m.face_halfedges(f) {
                uv[h.index()] = self.uvs[k];
                k += 1;
            }
        }
        m.set_attr(AttrDomain::Corner, UV0, AttrData::Vec2(uv))
            .expect("one uv per half-edge slot");
        m.set_attr(AttrDomain::Face, TAG_LAYER, AttrData::I32(tags))
            .expect("one tag per face slot");
        Ok(m)
    }
}

/// Appends the solid of one glyph with its lattice origin at `(ox, oy)`
/// (world units), `cell` world units per cell.
fn add_glyph(s: &mut Soup, rows: &[&str], ox: f64, oy: f64, cell: f64, depth: f64, size: f64) {
    let pieces = builtin::pieces(rows);
    let zf = (depth * 0.5) as f32;
    let zb = -zf;
    let mut ids: HashMap<P, u32> = HashMap::new();
    let mut vid = |p: P, s: &mut Soup| -> u32 {
        *ids.entry(p).or_insert_with(|| {
            let x = ox + p.0 as f64 * cell;
            let y = oy + p.1 as f64 * cell;
            let base = s.pos.len() as u32;
            s.pos.push([x as f32, y as f32, zf]);
            s.pos.push([x as f32, y as f32, zb]);
            base
        })
    };
    let inv = 1.0 / size;
    let cap_uv = |x: f64, y: f64| [(x * inv) as f32, (-y * inv) as f32];
    for p in &pieces {
        let f: Vec<u32> = p.iter().map(|&q| vid(q, s)).collect();
        let uv: Vec<[f32; 2]> = f
            .iter()
            .map(|&v| {
                let q = s.pos[v as usize];
                cap_uv(q[0] as f64, q[1] as f64)
            })
            .collect();
        let back: Vec<u32> = f.iter().rev().map(|v| v + 1).collect();
        let buv: Vec<[f32; 2]> = uv.iter().rev().copied().collect();
        s.push(f, uv, TAG_FRONT);
        s.push(back, buv, TAG_BACK);
    }
    let (vf, vb) = ((-zf as f64 * inv) as f32, (-zb as f64 * inv) as f32);
    for (a, b) in boundary_edges(&pieces) {
        let (ia, ib) = (vid(a, s), vid(b, s));
        let len = (((b.0 - a.0).pow(2) + (b.1 - a.1).pow(2)) as f64).sqrt() * cell * inv;
        let u = len as f32;
        s.push(
            [ia + 1, ib + 1, ib, ia],
            [[0.0, vb], [u, vb], [u, vf], [0.0, vf]],
            TAG_SIDE,
        );
    }
}

/// One laid-out line: `(char, pen x)` of its drawn glyphs, and its width.
type LineLayout = (Vec<(char, f64)>, f64);

/// Appends one glyph built from its [`GlyphGeom`], grid origin at
/// `(ox, oy)` world units, `scale` world units per grid unit.
fn add_glyph_geom(s: &mut Soup, g: &GlyphGeom, ox: f64, oy: f64, scale: f64, o: &TextOptions) {
    use std::f64::consts::FRAC_PI_2;
    let size = o.size as f64;
    let inv = 1.0 / size;
    let hd = o.depth as f64 * 0.5;
    let segs = if g.inset > 0.0 {
        bevel_segments_for(g.inset, o.bevel_segments)
    } else {
        0
    };
    let ww = g.inset * scale;
    // (inset in grid units, z), back cap ring first.
    let mut rings: Vec<(f64, f64)> = Vec::new();
    if segs == 0 {
        rings.push((0.0, -hd));
        rings.push((0.0, hd));
    } else {
        for r in 0..=segs {
            let th = (segs - r) as f64 / segs as f64 * FRAC_PI_2;
            let (sn, cs) = (geom::sin_q(th), geom::sin_q(FRAC_PI_2 - th));
            rings.push((g.inset * (1.0 - cs), -hd + ww - ww * sn));
        }
        for k in 0..=segs {
            let th = k as f64 / segs as f64 * FRAC_PI_2;
            let (sn, cs) = (geom::sin_q(th), geom::sin_q(FRAC_PI_2 - th));
            rings.push((g.inset * (1.0 - cs), hd - ww + ww * sn));
        }
    }
    let nr = rings.len();
    for sh in &g.shapes {
        let nv: usize = sh.loops.iter().map(|l| l.len()).sum();
        let base = s.pos.len() as u32;
        let mut xy: Vec<[f64; 2]> = Vec::with_capacity(nv * nr);
        s.pos.reserve(nv * nr);
        for (r, &(ins, z)) in rings.iter().enumerate() {
            if r > 0 && ins.to_bits() == rings[r - 1].0.to_bits() {
                // Same inset as the ring before (the two caps without a
                // bevel): the same points at another z.
                let from = (r - 1) * nv;
                xy.extend_from_within(from..from + nv);
                for q in &xy[r * nv..] {
                    s.pos.push([q[0] as f32, q[1] as f32, z as f32]);
                }
                continue;
            }
            for (l, m) in sh.loops.iter().zip(&sh.miters) {
                for (p, d) in l.iter().zip(m) {
                    // On the grid, as triangulated: unrounded points could
                    // flip a sliver cap triangle.
                    let q = inset_point(p, d, ins);
                    let x = ox + q[0] * scale;
                    let y = oy + q[1] * scale;
                    s.pos.push([x as f32, y as f32, z as f32]);
                    xy.push([x, y]);
                }
            }
        }
        let side_faces = nv * (nr - 1);
        s.reserve(
            2 * sh.tris.len() + side_faces,
            6 * sh.tris.len() + 4 * side_faces,
        );
        let vid = |r: usize, v: usize| base + (r * nv + v) as u32;
        // Cap UVs of the first and last ring, one per point.
        let top = nr - 1;
        let uv_of = |r: usize| -> Vec<[f32; 2]> {
            xy[r * nv..(r + 1) * nv]
                .iter()
                .map(|q| [(q[0] * inv) as f32, (-q[1] * inv) as f32])
                .collect()
        };
        let (uv_top, uv_bot) = (uv_of(top), uv_of(0));
        for t in &sh.tris {
            let [i, j, k] = t.map(|x| x as usize);
            s.push_slices(
                &[vid(top, i), vid(top, j), vid(top, k)],
                &[uv_top[i], uv_top[j], uv_top[k]],
                TAG_FRONT,
            );
            s.push_slices(
                &[vid(0, k), vid(0, j), vid(0, i)],
                &[uv_bot[k], uv_bot[j], uv_bot[i]],
                TAG_BACK,
            );
        }
        let mut off = 0;
        for l in &sh.loops {
            let n = l.len();
            for k in 0..n {
                let (a, b) = (off + k, off + (k + 1) % n);
                for r in 0..nr - 1 {
                    let (pa, pb) = (xy[r * nv + a], xy[r * nv + b]);
                    let u =
                        (((pb[0] - pa[0]).powi(2) + (pb[1] - pa[1]).powi(2)).sqrt() * inv) as f32;
                    let (v0, v1) = ((-rings[r].1 * inv) as f32, (-rings[r + 1].1 * inv) as f32);
                    let tag = if segs == 0 || r == segs {
                        TAG_SIDE
                    } else {
                        TAG_BEVEL
                    };
                    s.push_slices(
                        &[vid(r, a), vid(r, b), vid(r + 1, b), vid(r + 1, a)],
                        &[[0.0, v0], [u, v0], [u, v1], [0.0, v1]],
                        tag,
                    );
                }
            }
            off += n;
        }
    }
}

/// Builds the solid(s) for `text` in `font`. Lines are split at `\n`; a
/// tab advances like 4 spaces. Callers check `size` and `depth` (the
/// command layer allows 1e-4 ..= 1e4: far outside it positions or UVs
/// overflow f32), `line_spacing` (> 0, finite), `letter_spacing` (finite;
/// the command layer allows -1 ..= 10), `bevel` (>= 0) and the length
/// ([`MAX_CHARS`]) first. A bevel wider than 0.45 x depth is narrowed to it.
///
/// Fails only on a loaded font's outlines ([`TextError`]): too many points,
/// too much work, or an outline that makes no valid mesh.
pub fn build_text(text: &str, font: &Font, o: &TextOptions) -> Result<TextBuild, TextError> {
    build_placed(text, font, o, None)
}

/// Moves one glyph's vertices from the flat layout to their place; the
/// number is the middle of the glyph's advance along the line.
type Place<'a> = dyn Fn(&mut [Point3], f64) + 'a;

/// [`build_text`]; `place` moves each glyph: called with the glyph's points
/// and the x of its middle (half its advance, without the letter gap).
fn build_placed(
    text: &str,
    font: &Font,
    o: &TextOptions,
    place: Option<&Place<'_>>,
) -> Result<TextBuild, TextError> {
    let size = o.size as f64;
    let scale = size / font.grid_per_cap();
    let ls = o.letter_spacing as f64 * size;
    let line_h = font.grid_line() * scale * o.line_spacing as f64;
    let space = font.grid_space() * scale;
    let cells = cell_path(font, o);
    let builtin = matches!(font, Font::Builtin);
    let gap = if builtin {
        builtin::GAP_CELLS as f64 * size / builtin::CAP_CELLS as f64
    } else {
        0.0
    };
    let inset = grid_inset(o, scale);
    let mut missing: Vec<char> = Vec::new();
    // Each distinct character's outline, read once (None = not drawable),
    // its points charged to the call's allowance.
    let mut srcs: HashMap<char, Option<font::GlyphSrc>> = HashMap::new();
    let mut work = geom::Work::new(MAX_WORK);
    let mut loaded = 0usize;
    // Per line: (char, pen x) of the drawn glyphs, and the line width.
    let mut lines: Vec<LineLayout> = Vec::new();
    for line in text.split('\n') {
        let mut items = Vec::new();
        let mut pen = 0.0f64;
        let mut any = false;
        let mut prev: Option<char> = None;
        for c in line.chars() {
            if c == '\r' {
                continue;
            }
            any = true;
            let adv = match c {
                ' ' => space,
                '\t' => 4.0 * space,
                _ => {
                    let src = match srcs.entry(c) {
                        Entry::Occupied(e) => e.into_mut(),
                        Entry::Vacant(e) => e.insert(if font.has(c) {
                            load_glyph(font, c, o, &mut loaded, &mut work)?
                        } else {
                            None
                        }),
                    };
                    let a = src.as_ref().map(|g| g.advance * scale);
                    match a {
                        Some(a) => {
                            if let Some(p) = prev {
                                pen += font.kerning(p, c) * scale;
                            }
                            items.push((c, pen));
                            a
                        }
                        None => {
                            if !c.is_whitespace() && !missing.contains(&c) {
                                missing.push(c);
                            }
                            space
                        }
                    }
                }
            };
            prev = Some(c);
            pen += adv + ls;
        }
        let width = if any { (pen - gap - ls).max(0.0) } else { 0.0 };
        lines.push((items, width));
    }
    let n_lines = lines.len();
    let cap = font.grid_per_cap() * scale;
    let height = cap + (n_lines.saturating_sub(1)) as f64 * line_h;
    let top = match o.valign {
        VAlign::Baseline => cap,
        VAlign::Top => 0.0,
        VAlign::Center => height * 0.5,
        VAlign::Bottom => height,
    };
    let mut geoms: HashMap<char, GlyphGeom> = HashMap::new();
    let mut glyphs = Vec::new();
    let mut soups: Vec<Soup> = Vec::new();
    let mut one = Soup::default();
    let mut max_w = 0.0f64;
    let mut reduced: Vec<char> = Vec::new();
    let mut dropped: Vec<char> = Vec::new();
    let mut segs_used: Option<u32> = None;
    let mut forced = 0;
    for (li, (items, width)) in lines.iter().enumerate() {
        max_w = max_w.max(*width);
        let x0 = match o.align {
            Align::Left => 0.0,
            Align::Center => -width * 0.5,
            Align::Right => -width,
        };
        let baseline = top - cap - li as f64 * line_h;
        for &(c, pen) in items {
            let mut fresh = Soup::default();
            let target = if o.per_glyph { &mut fresh } else { &mut one };
            let before = target.faces();
            let first = target.pos.len();
            if cells {
                let Some(rows) = builtin::glyph(c) else {
                    continue; // never laid out (has() checked)
                };
                let cell = size / builtin::CAP_CELLS as f64;
                add_glyph(target, rows, x0 + pen, baseline, cell, o.depth as f64, size);
            } else {
                let g = match geoms.entry(c) {
                    Entry::Occupied(e) => e.into_mut(),
                    Entry::Vacant(e) => {
                        let Some(src) = srcs.get(&c).and_then(|s| s.as_ref()) else {
                            continue; // not drawable (never laid out)
                        };
                        let g = glyph_geom(src, inset, &mut work);
                        if work.over() {
                            return Err(TextError::TooMuchWork { ch: c });
                        }
                        forced += g.forced;
                        e.insert(g)
                    }
                };
                if g.reduced && !reduced.contains(&c) {
                    reduced.push(c);
                }
                if g.dropped && !dropped.contains(&c) {
                    dropped.push(c);
                }
                if g.inset > 0.0 {
                    let n = bevel_segments_for(g.inset, o.bevel_segments) as u32;
                    segs_used = Some(segs_used.map_or(n, |m| m.min(n)));
                }
                add_glyph_geom(target, g, x0 + pen, baseline, scale, o);
            }
            if target.faces() == before {
                continue; // a blank glyph (no outline)
            }
            if let Some(place) = place {
                let adv = srcs
                    .get(&c)
                    .and_then(|s| s.as_ref())
                    .map_or(0.0, |s| s.advance * scale - gap);
                place(&mut target.pos[first..], x0 + pen + 0.5 * adv);
            }
            glyphs.push(GlyphInfo { ch: c, line: li });
            if o.per_glyph {
                soups.push(fresh);
            }
        }
    }
    if !o.per_glyph && one.faces() > 0 {
        soups.push(one);
    }
    Ok(TextBuild {
        meshes: soups
            .into_iter()
            .map(Soup::into_mesh)
            .collect::<Result<_, _>>()?,
        glyphs,
        missing,
        lines: n_lines,
        width: max_w as f32,
        height: height as f32,
        bevel_reduced: reduced,
        bevel_dropped: dropped,
        bevel_segments_used: segs_used,
        forced_triangles: forced,
    })
}

#[cfg(test)]
mod tests;
