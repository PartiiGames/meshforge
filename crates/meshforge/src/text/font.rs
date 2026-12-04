//! Fonts for [`build_text`](super::build_text): the built-in font, or a
//! user-supplied TrueType font (`glyf` outlines) parsed with `ttf-parser`
//! (MIT OR Apache-2.0). No font files ship with meshforge.

use super::builtin;
use super::geom::IP;
use super::TextError;
#[cfg(feature = "ttf")]
use std::sync::Arc;

/// A parsed TrueType font (`glyf` outlines), from its bytes.
#[cfg(feature = "ttf")]
#[derive(Clone)]
pub struct TtfFont {
    data: Arc<Vec<u8>>,
    units_per_em: f64,
    cap: f64,
    line: f64,
    family: String,
    glyphs: u16,
    /// False if the `kern` table is damaged: kerning is then skipped.
    kern_ok: bool,
}

#[cfg(feature = "ttf")]
/// Grid points per font unit (TrueType coordinates are whole units; the
/// grid keeps flattened curves to 1/16 unit).
const TTF_GRID: f64 = 16.0;
/// Grid points per cell of the built-in font.
const BUILTIN_GRID: f64 = 1024.0;

#[cfg(feature = "ttf")]
impl std::fmt::Debug for TtfFont {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("TtfFont")
            .field("family", &self.family)
            .field("glyphs", &self.glyphs)
            .field("bytes", &self.data.len())
            .finish()
    }
}

/// Why [`TtfFont::parse`] refused a font.
#[cfg(feature = "ttf")]
#[derive(Clone, Debug, PartialEq)]
pub enum FontError {
    /// Not a usable TrueType / OpenType font (or no outlines).
    NotAFont(String),
    /// A real font of a kind not supported yet (CFF / CFF2 outlines).
    Unsupported(String),
}

#[cfg(feature = "ttf")]
impl std::fmt::Display for FontError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            FontError::NotAFont(m) | FontError::Unsupported(m) => f.write_str(m),
        }
    }
}

#[cfg(feature = "ttf")]
impl std::error::Error for FontError {}

#[cfg(feature = "ttf")]
impl TtfFont {
    /// Parses font bytes (a `.ttf` / `.otf`, or the first face of a
    /// collection). Fails with a readable reason.
    pub fn parse(data: Vec<u8>) -> Result<TtfFont, FontError> {
        let kern_ok = check_counts(&data)?;
        let face = ttf_parser::Face::parse(&data, 0)
            .map_err(|e| FontError::NotAFont(format!("not a TrueType/OpenType font ({e})")))?;
        let upm = face.units_per_em() as f64;
        if upm <= 0.0 {
            return Err(FontError::NotAFont(
                "the font's head table has units_per_em 0".into(),
            ));
        }
        // TrueType outlines only (no glyph is outlined here: a hostile
        // glyph costs its time in create_text, which caps it). CFF / CFF2
        // (PostScript) outlines are refused: their subroutine calls have no
        // bound that can be checked before drawing.
        let raw = face.raw_face();
        if raw.table(ttf_parser::Tag::from_bytes(b"glyf")).is_none() {
            let cff = [b"CFF ", b"CFF2"]
                .iter()
                .any(|t| raw.table(ttf_parser::Tag::from_bytes(t)).is_some());
            return Err(if cff {
                FontError::Unsupported(
                    "the font has CFF (PostScript) outlines; only TrueType (glyf) outlines are supported".into(),
                )
            } else {
                FontError::NotAFont(
                    "the font has no glyph outlines (bitmap-only or empty fonts are not supported)"
                        .into(),
                )
            });
        }
        // Cap height: OS/2, else the top of 'H', else 0.7 em.
        let cap = face
            .capital_height()
            .filter(|&h| h > 0)
            .map(|h| h as f64)
            .or_else(|| {
                let g = face.glyph_index('H')?;
                let b = face.glyph_bounding_box(g)?;
                (b.y_max > 0).then_some(b.y_max as f64)
            })
            .unwrap_or(0.7 * upm);
        let line = (face.ascender() as f64 - face.descender() as f64 + face.line_gap() as f64)
            .max(0.5 * upm);
        let family = face
            .names()
            .into_iter()
            .find(|n| n.name_id == ttf_parser::name_id::FAMILY && n.is_unicode())
            .and_then(|n| n.to_string())
            .unwrap_or_default();
        let glyphs = face.number_of_glyphs();
        Ok(TtfFont {
            data: Arc::new(data),
            units_per_em: upm,
            cap,
            line,
            family,
            glyphs,
            kern_ok,
        })
    }

    fn face(&self) -> ttf_parser::Face<'_> {
        ttf_parser::Face::parse(&self.data, 0).expect("checked in parse")
    }

    /// Family name from the `name` table (may be empty).
    pub fn family(&self) -> &str {
        &self.family
    }
    /// Number of glyphs.
    pub fn glyph_count(&self) -> u16 {
        self.glyphs
    }
    /// Units per em.
    pub fn units_per_em(&self) -> f64 {
        self.units_per_em
    }
    /// Cap height in font units.
    pub fn cap_height(&self) -> f64 {
        self.cap
    }
    /// File size in bytes.
    pub fn bytes(&self) -> usize {
        self.data.len()
    }
}

/// Most points one glyph may have after its curves are flattened (all
/// contours, composite parts included). Past it the glyph is reported as
/// too complex ([`TextError::GlyphTooComplex`]).
pub const MAX_GLYPH_POINTS: usize = 50_000;

/// Collects flattened contours from `ttf-parser`, at most
/// [`MAX_GLYPH_POINTS`] points (it keeps counting past that, storing none).
#[cfg(feature = "ttf")]
#[derive(Default)]
struct Sink {
    contours: Vec<Vec<[f64; 2]>>,
    cur: Vec<[f64; 2]>,
    segments: u32,
    /// Points seen (stored or not).
    points: usize,
    /// A coordinate was not finite.
    bad: bool,
}

#[cfg(feature = "ttf")]
impl Sink {
    fn last(&self) -> [f64; 2] {
        *self.cur.last().unwrap_or(&[0.0, 0.0])
    }
    fn add(&mut self, p: [f64; 2]) {
        self.points += 1;
        if !(p[0].is_finite() && p[1].is_finite()) {
            self.bad = true;
        }
        if self.points <= MAX_GLYPH_POINTS && !self.bad {
            self.cur.push(p);
        }
    }
    fn flush(&mut self) {
        let mut c = std::mem::take(&mut self.cur);
        if c.len() > 1 && c.first() == c.last() {
            c.pop();
        }
        if c.len() >= 3 {
            self.contours.push(c);
        }
    }
    /// Pieces for a curve whose control polygon is `ctrl_len` long and
    /// strays `dev` from its chord: one for a flat curve.
    fn pieces(&self, dev: f64) -> u32 {
        if dev < 0.05 {
            1
        } else {
            self.segments.max(1)
        }
    }
}

#[cfg(feature = "ttf")]
fn chord_dev(a: [f64; 2], b: [f64; 2], c: [f64; 2]) -> f64 {
    let d = [b[0] - a[0], b[1] - a[1]];
    let len = (d[0] * d[0] + d[1] * d[1]).sqrt();
    let v = [c[0] - a[0], c[1] - a[1]];
    if len < 1e-12 {
        (v[0] * v[0] + v[1] * v[1]).sqrt()
    } else {
        (d[0] * v[1] - d[1] * v[0]).abs() / len
    }
}

#[cfg(feature = "ttf")]
impl ttf_parser::OutlineBuilder for Sink {
    fn move_to(&mut self, x: f32, y: f32) {
        self.flush();
        self.add([x as f64, y as f64]);
    }
    fn line_to(&mut self, x: f32, y: f32) {
        self.add([x as f64, y as f64]);
    }
    fn quad_to(&mut self, x1: f32, y1: f32, x: f32, y: f32) {
        let p0 = self.last();
        let (p1, p2) = ([x1 as f64, y1 as f64], [x as f64, y as f64]);
        let n = self.pieces(chord_dev(p0, p2, p1));
        for k in 1..=n {
            let t = k as f64 / n as f64;
            let u = 1.0 - t;
            self.add([
                u * u * p0[0] + 2.0 * u * t * p1[0] + t * t * p2[0],
                u * u * p0[1] + 2.0 * u * t * p1[1] + t * t * p2[1],
            ]);
        }
    }
    fn curve_to(&mut self, x1: f32, y1: f32, x2: f32, y2: f32, x: f32, y: f32) {
        let p0 = self.last();
        let (p1, p2, p3) = (
            [x1 as f64, y1 as f64],
            [x2 as f64, y2 as f64],
            [x as f64, y as f64],
        );
        let n = self.pieces(chord_dev(p0, p3, p1).max(chord_dev(p0, p3, p2)));
        for k in 1..=n {
            let t = k as f64 / n as f64;
            let u = 1.0 - t;
            let (a, b, c, d) = (u * u * u, 3.0 * u * u * t, 3.0 * u * t * t, t * t * t);
            self.add([
                a * p0[0] + b * p1[0] + c * p2[0] + d * p3[0],
                a * p0[1] + b * p1[1] + c * p2[1] + d * p3[1],
            ]);
        }
    }
    fn close(&mut self) {
        self.flush();
    }
}

/// The font a text is set in.
#[derive(Clone, Debug, Default)]
pub enum Font {
    /// The built-in blocky font ([`builtin`]).
    #[default]
    Builtin,
    /// A parsed TrueType font.
    #[cfg(feature = "ttf")]
    Ttf(TtfFont),
}

/// One glyph's outline and metrics in the font's grid units.
pub(crate) struct GlyphSrc {
    /// Closed polygons on the grid (nonzero fill; any orientation).
    pub polys: Vec<Vec<IP>>,
    /// Advance in grid units.
    pub advance: f64,
}

impl Font {
    /// Grid units per cap height.
    pub(crate) fn grid_per_cap(&self) -> f64 {
        match self {
            Font::Builtin => builtin::CAP_CELLS as f64 * BUILTIN_GRID,
            #[cfg(feature = "ttf")]
            Font::Ttf(f) => f.cap * TTF_GRID,
        }
    }
    /// Baseline-to-baseline distance in grid units.
    pub(crate) fn grid_line(&self) -> f64 {
        match self {
            Font::Builtin => builtin::LINE_CELLS as f64 * BUILTIN_GRID,
            #[cfg(feature = "ttf")]
            Font::Ttf(f) => f.line * TTF_GRID,
        }
    }
    /// Advance of a space in grid units.
    pub(crate) fn grid_space(&self) -> f64 {
        match self {
            Font::Builtin => builtin::SPACE_CELLS as f64 * BUILTIN_GRID,
            #[cfg(feature = "ttf")]
            Font::Ttf(f) => {
                let face = f.face();
                face.glyph_index(' ')
                    .and_then(|g| face.glyph_hor_advance(g))
                    .map(|a| a as f64)
                    .unwrap_or(0.25 * f.units_per_em)
                    * TTF_GRID
            }
        }
    }
    /// Has a drawable glyph (or is a known blank) for `c`?
    pub(crate) fn has(&self, c: char) -> bool {
        match self {
            Font::Builtin => builtin::glyph(c).is_some(),
            #[cfg(feature = "ttf")]
            Font::Ttf(f) => f.face().glyph_index(c).is_some_and(|g| g.0 != 0),
        }
    }
    /// The outline of `c`: `None` if the font lacks it (or has no outline
    /// for it), an error if the outline is too complex or out of range.
    pub(crate) fn glyph(
        &self,
        c: char,
        curve_segments: u32,
    ) -> Result<Option<GlyphSrc>, TextError> {
        let _ = curve_segments; // used by TrueType outlines only
        match self {
            Font::Builtin => {
                let Some(rows) = builtin::glyph(c) else {
                    return Ok(None);
                };
                let g = BUILTIN_GRID as i64;
                let polys = builtin::pieces(rows)
                    .into_iter()
                    .map(|p| {
                        p.into_iter()
                            .map(|(x, y)| [x as i64 * g, y as i64 * g])
                            .collect()
                    })
                    .collect();
                Ok(Some(GlyphSrc {
                    polys,
                    advance: (builtin::width(rows) + builtin::GAP_CELLS) as f64 * BUILTIN_GRID,
                }))
            }
            #[cfg(feature = "ttf")]
            Font::Ttf(f) => {
                let face = f.face();
                let Some(gid) = face.glyph_index(c).filter(|g| g.0 != 0) else {
                    return Ok(None);
                };
                // A composite glyph can repeat its parts (nested up to 32
                // deep), so count its points from the glyf table before
                // outlining it.
                if let Some(n) = glyf_points(&face, gid.0) {
                    if n > MAX_GLYPH_POINTS as u64 {
                        return Err(TextError::GlyphTooComplex {
                            ch: c,
                            points: n.min(usize::MAX as u64) as usize,
                        });
                    }
                }
                let mut sink = Sink {
                    segments: curve_segments,
                    ..Sink::default()
                };
                if face.outline_glyph(gid, &mut sink).is_none() {
                    return Ok(None); // no outline (or an unreadable one)
                }
                sink.flush();
                if sink.points > MAX_GLYPH_POINTS {
                    return Err(TextError::GlyphTooComplex {
                        ch: c,
                        points: sink.points,
                    });
                }
                let limit = super::geom::GRID_LIMIT as f64;
                let out_of_range = sink.contours.iter().flatten().any(|p| {
                    !((p[0] * TTF_GRID).abs() <= limit && (p[1] * TTF_GRID).abs() <= limit)
                });
                if sink.bad || out_of_range {
                    return Err(TextError::BadOutline {
                        ch: c,
                        reason: "coordinates out of range".into(),
                    });
                }
                let polys = sink
                    .contours
                    .into_iter()
                    .map(|c| {
                        let mut v: Vec<IP> = c
                            .into_iter()
                            .map(|p| {
                                [
                                    (p[0] * TTF_GRID).round() as i64,
                                    (p[1] * TTF_GRID).round() as i64,
                                ]
                            })
                            .collect();
                        v.dedup();
                        v
                    })
                    .filter(|v| v.len() >= 3)
                    .collect();
                let adv = face.glyph_hor_advance(gid).unwrap_or(0) as f64 * TTF_GRID;
                Ok(Some(GlyphSrc {
                    polys,
                    advance: adv,
                }))
            }
        }
    }
    /// Kerning between two characters in grid units (0 without a `kern` table).
    pub(crate) fn kerning(&self, a: char, b: char) -> f64 {
        #[cfg(feature = "ttf")]
        if let Font::Ttf(f) = self {
            return ttf_kerning(f, a, b);
        }
        let _ = (a, b);
        0.0
    }
}

/// Outline points of glyph `gid` in a `glyf` font, composite parts counted
/// as often as they are used (`None` without a `glyf` table). Stops
/// counting past [`MAX_GLYPH_POINTS`].
#[cfg(feature = "ttf")]
fn glyf_points(face: &ttf_parser::Face<'_>, gid: u16) -> Option<u64> {
    use ttf_parser::Tag;
    let raw = face.raw_face();
    let glyf = raw.table(Tag::from_bytes(b"glyf"))?;
    let loca = raw.table(Tag::from_bytes(b"loca"))?;
    let head = raw.table(Tag::from_bytes(b"head"))?;
    let u16_at = |d: &[u8], i: usize| {
        d.get(i..i.checked_add(2)?)
            .map(|b| u16::from_be_bytes([b[0], b[1]]))
    };
    let long = u16_at(head, 50)? == 1;
    let offset = |g: u16| -> Option<usize> {
        let g = g as usize;
        if long {
            let at = g.checked_mul(4)?;
            loca.get(at..at.checked_add(4)?)
                .map(|b| u32::from_be_bytes([b[0], b[1], b[2], b[3]]) as usize)
        } else {
            u16_at(loca, g.checked_mul(2)?).map(|x| 2 * x as usize)
        }
    };
    let data = |g: u16| -> Option<&[u8]> {
        let (a, b) = (offset(g)?, offset(g.checked_add(1)?)?);
        glyf.get(a..b)
    };
    fn count<'d>(
        data: &dyn Fn(u16) -> Option<&'d [u8]>,
        g: u16,
        depth: u8,
        memo: &mut std::collections::HashMap<(u16, u8), u64>,
    ) -> u64 {
        // Keyed by depth too: a part's count depends on how deep it sits
        // (parts past depth 32 count 0, as ttf-parser draws none).
        if let Some(&n) = memo.get(&(g, depth)) {
            return n;
        }
        let be = |d: &[u8], i: usize| {
            i.checked_add(2)
                .and_then(|j| d.get(i..j))
                .map_or(0, |b| u16::from_be_bytes([b[0], b[1]]))
        };
        let Some(d) = data(g).filter(|d| d.len() >= 10) else {
            return 0;
        };
        let contours = be(d, 0) as i16;
        let n = if contours >= 0 {
            if contours == 0 {
                0
            } else {
                be(d, 10 + 2 * (contours as usize - 1)) as u64 + 1 // endPts[last] + 1
            }
        } else if depth >= 32 {
            0
        } else {
            let mut total = 0u64;
            let mut i = 10usize;
            while let Some(end) = i.checked_add(4).filter(|&e| e <= d.len()) {
                let (flags, child) = (be(d, i), be(d, i + 2));
                // Every part costs at least 1, so a fan-out of empty parts
                // still counts (ttf-parser visits each one).
                total = total.saturating_add(1 + count(data, child, depth + 1, memo));
                if total > MAX_GLYPH_POINTS as u64 {
                    break;
                }
                i = end + if flags & 1 != 0 { 4 } else { 2 };
                i += if flags & 8 != 0 {
                    2
                } else if flags & 0x40 != 0 {
                    4
                } else if flags & 0x80 != 0 {
                    8
                } else {
                    0
                };
                if flags & 0x20 == 0 {
                    break;
                }
            }
            total
        };
        memo.insert((g, depth), n);
        n
    }
    let mut memo = std::collections::HashMap::new();
    Some(count(&data, gid, 0, &mut memo))
}

#[cfg(feature = "ttf")]
fn ttf_kerning(f: &TtfFont, a: char, b: char) -> f64 {
    if !f.kern_ok {
        return 0.0;
    }
    {
        let face = f.face();
        let (Some(l), Some(r)) = (face.glyph_index(a), face.glyph_index(b)) else {
            return 0.0;
        };
        let Some(kern) = face.tables().kern else {
            return 0.0;
        };
        kern.subtables
            .into_iter()
            .filter(|s| s.horizontal && !s.variable && !s.has_cross_stream)
            .find_map(|s| s.glyphs_kerning(l, r))
            .map_or(0.0, |k| k as f64 * TTF_GRID)
    }
}

/// Big-endian reads that fail softly.
#[cfg(feature = "ttf")]
fn be16(d: &[u8], at: usize) -> Option<u64> {
    d.get(at..at + 2)
        .map(|b| u16::from_be_bytes([b[0], b[1]]) as u64)
}
#[cfg(feature = "ttf")]
fn be32(d: &[u8], at: usize) -> Option<u64> {
    d.get(at..at + 4)
        .map(|b| u32::from_be_bytes([b[0], b[1], b[2], b[3]]) as u64)
}

/// Checks the 32-bit counts ttf-parser 0.25 turns into array sizes before
/// bounds-checking them (`Stream::read_array32` / `read_bytes`, which have a
/// `debug_assert!` that a huge count trips in debug builds of crates that
/// depend on meshforge; found by fuzzing). Every count must fit the data
/// it describes: the font collection header (refused if not), every `cmap`
/// subtable of format 10, 12, 13 or 14 (refused if not: glyph lookup reads
/// them), and the subtable lengths of an Apple `kern` table (returns false:
/// kerning is skipped).
#[cfg(feature = "ttf")]
fn check_counts(data: &[u8]) -> Result<bool, FontError> {
    let bad = |what: &str| {
        Err(FontError::NotAFont(format!(
            "the font is damaged: {what} lists more entries than the data holds"
        )))
    };
    if data.starts_with(b"ttcf") {
        let n = be32(data, 8);
        if !n.is_some_and(|n| n >= 1 && 12 + 4 * n <= data.len() as u64) {
            return bad("the font collection header");
        }
    }
    let Ok(raw) = ttf_parser::RawFace::parse(data, 0) else {
        return Ok(true); // Face::parse reports it
    };
    if let Some(cmap) = raw.table(ttf_parser::Tag::from_bytes(b"cmap")) {
        let n = be16(cmap, 2).unwrap_or(0) as usize;
        for i in 0..n {
            let Some(off) = be32(cmap, 4 + 8 * i + 4) else {
                break;
            };
            let Some(sub) = cmap.get(off as usize..) else {
                continue;
            };
            let len = sub.len() as u64;
            let fits = match be16(sub, 0) {
                Some(10) => be32(sub, 16).is_none_or(|c| 20 + 2 * c <= len),
                Some(12) | Some(13) => be32(sub, 12).is_none_or(|c| 16 + 12 * c <= len),
                Some(14) => be32(sub, 6).is_none_or(|c| 10 + 11 * c <= len),
                _ => true,
            };
            if !fits {
                return bad(&format!("cmap subtable {i}"));
            }
        }
    }
    if let Some(kern) = raw.table(ttf_parser::Tag::from_bytes(b"kern")) {
        if be32(kern, 0) == Some(0x0001_0000) {
            let n = be32(kern, 4).unwrap_or(0);
            let mut at = 8u64;
            let len = kern.len() as u64;
            for _ in 0..n {
                if at >= len {
                    break;
                }
                match be32(kern, at as usize) {
                    Some(l) if l >= 8 && at + l <= len => at += l,
                    _ => return Ok(false),
                }
            }
        }
    }
    Ok(true)
}
