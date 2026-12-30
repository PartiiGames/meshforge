//! `create_text` and `load_font`: 3D text (see [`crate::text`]).

use super::types::*;
use super::{finite3, positive, Saved, Session};
use crate::math::add;
use crate::text::{self, Align, Font, TextOptions, VAlign};

/// The `create_text` arguments, as parsed.
pub(super) struct TextArgs {
    pub text: String,
    pub name: Option<String>,
    pub size: Option<f32>,
    pub depth: Option<f32>,
    pub align: Option<TextAlign>,
    pub valign: Option<TextVAlign>,
    pub letter_spacing: Option<f32>,
    pub line_spacing: Option<f32>,
    pub per_glyph: Option<bool>,
    pub center: Option<[f32; 3]>,
    pub font: Option<String>,
    pub bevel: Option<f32>,
    pub bevel_segments: Option<u32>,
    pub curve_segments: Option<u32>,
    pub curve: Option<String>,
    pub curve_offset: Option<f32>,
}

impl TextArgs {
    /// From a `create_text` command (`None` for any other command).
    pub(super) fn of(cmd: &Command) -> Option<TextArgs> {
        let Command::CreateText {
            text,
            name,
            size,
            depth,
            align,
            valign,
            letter_spacing,
            line_spacing,
            per_glyph,
            center,
            font,
            bevel,
            bevel_segments,
            curve_segments,
            curve,
            curve_offset,
        } = cmd
        else {
            return None;
        };
        Some(TextArgs {
            text: text.clone(),
            name: name.clone(),
            size: *size,
            depth: *depth,
            align: *align,
            valign: *valign,
            letter_spacing: *letter_spacing,
            line_spacing: *line_spacing,
            per_glyph: *per_glyph,
            center: *center,
            font: font.clone(),
            bevel: *bevel,
            bevel_segments: *bevel_segments,
            curve_segments: *curve_segments,
            curve: curve.clone(),
            curve_offset: *curve_offset,
        })
    }
}

fn int_in(
    field: &str,
    v: Option<u32>,
    default: u32,
    lo: u32,
    hi: u32,
) -> Result<u32, CommandError> {
    let x = v.unwrap_or(default);
    if (lo..=hi).contains(&x) {
        Ok(x)
    } else {
        Err(CommandError::invalid_with(
            field,
            format!("must be in {lo}..={hi}, got {x}"),
            format!("{lo}..={hi}"),
            "",
        ))
    }
}

/// Smallest and largest `size` / `depth`: beyond them the layout overflows
/// f32 (UVs are positions / size; a 1e-42 size gave infinite UVs).
pub(super) const MIN_EXTENT: f32 = 1e-4;
pub(super) const MAX_EXTENT: f32 = 1e4;

fn extent(field: &str, v: Option<f32>, default: f32) -> Result<f32, CommandError> {
    let x = v.unwrap_or(default);
    if (MIN_EXTENT..=MAX_EXTENT).contains(&x) {
        Ok(x)
    } else {
        Err(CommandError::invalid_with(
            field,
            format!("must be in 0.0001..=10000, got {x}"),
            "0.0001..=10000",
            "sizes are in scene units (metres): a sign is about 0.3, a title 1; scale the object afterwards for anything bigger",
        ))
    }
}

/// Checked options (everything but the text, name, center and font).
pub(super) fn text_options(a: &TextArgs) -> Result<TextOptions, CommandError> {
    let size = extent("size", a.size, 1.0)?;
    let depth = extent("depth", a.depth, 0.2)?;
    let line_spacing = positive("line_spacing", a.line_spacing, 1.0)?;
    let letter_spacing = a.letter_spacing.unwrap_or(0.0);
    if !(-1.0..=10.0).contains(&letter_spacing) {
        return Err(CommandError::invalid_with(
            "letter_spacing",
            format!("must be in -1..=10, got {letter_spacing}"),
            "-1..=10",
            "0 keeps the font's spacing; 0.1 spreads letters by a tenth of size",
        ));
    }
    let bevel = a.bevel.unwrap_or(0.0);
    if !bevel.is_finite() || bevel < 0.0 {
        return Err(CommandError::invalid_with(
            "bevel",
            format!("must be >= 0, got {bevel}"),
            ">= 0",
            "0 gives sharp edges; try about size / 30 for a soft edge",
        ));
    }
    Ok(TextOptions {
        size,
        depth,
        align: match a.align.unwrap_or(TextAlign::Center) {
            TextAlign::Left => Align::Left,
            TextAlign::Center => Align::Center,
            TextAlign::Right => Align::Right,
        },
        valign: match a.valign.unwrap_or(if a.curve.is_some() {
            TextVAlign::Baseline
        } else {
            TextVAlign::Center
        }) {
            TextVAlign::Baseline => VAlign::Baseline,
            TextVAlign::Top => VAlign::Top,
            TextVAlign::Center => VAlign::Center,
            TextVAlign::Bottom => VAlign::Bottom,
        },
        letter_spacing,
        line_spacing,
        per_glyph: a.per_glyph.unwrap_or(false),
        bevel,
        bevel_segments: int_in("bevel_segments", a.bevel_segments, 2, 1, 16)?,
        curve_segments: int_in("curve_segments", a.curve_segments, 8, 1, 64)?,
    })
}

/// Largest font `load_font` accepts, in decoded bytes.
#[cfg(feature = "ttf")]
pub(super) const MAX_FONT_BYTES: usize = 32 << 20;
/// Fonts one session holds at once.
#[cfg(feature = "ttf")]
pub(super) const MAX_FONTS: usize = 8;

/// A [`text::TextError`] as a command error with a way out.
pub(super) fn text_error(e: text::TextError) -> CommandError {
    use text::TextError as E;
    let (field, hint) = match &e {
        E::GlyphTooComplex { .. } | E::TooMuchWork { .. } => (
            "curve_segments",
            "lower curve_segments, leave the character out, or use a simpler font",
        ),
        E::BadOutline { .. } | E::BadMesh { .. } => (
            "font",
            "the font file looks damaged: leave the character out or use another font",
        ),
    };
    CommandError::invalid_with(field, e.to_string(), "a font with ordinary outlines", hint)
}

const BUILTIN_SET: &str = "A-Z a-z 0-9 . , ! ? - + = : ; ' \" / ( ) _";

impl Session {
    /// The font `name` refers to (`None`/`builtin` = the built-in font).
    pub(super) fn text_font(&self, name: Option<&str>) -> Result<&Font, CommandError> {
        static BUILTIN: Font = Font::Builtin;
        match name {
            None | Some("builtin") => Ok(&BUILTIN),
            Some(n) => self
                .fonts
                .iter()
                .find(|(k, _)| k == n)
                .map(|(_, f)| f)
                .ok_or_else(|| {
                    let loaded: Vec<&str> = self.fonts.iter().map(|(k, _)| k.as_str()).collect();
                    CommandError::invalid_with(
                        "font",
                        format!("no font named '{n}' is loaded"),
                        format!("builtin{}", loaded.iter().map(|k| format!(", {k}")).collect::<String>()),
                        "load it first with {\"op\":\"load_font\",\"name\":\"...\",\"data\":\"<base64 .ttf/.otf>\"} (the CLI also takes \"path\"), or leave font out for the built-in font",
                    )
                }),
        }
    }

    #[inline(never)]
    pub(super) fn create_text(
        &mut self,
        a: TextArgs,
        tx: &mut Vec<Saved>,
    ) -> Result<CommandResult, CommandError> {
        let n_chars = a.text.chars().count();
        if n_chars > text::MAX_CHARS {
            return Err(CommandError::invalid_with(
                "text",
                format!("has {n_chars} characters"),
                format!("at most {}", text::MAX_CHARS),
                "split the text over several create_text commands",
            ));
        }
        let o = text_options(&a)?;
        let center = finite3("center", a.center.unwrap_or([0.0; 3]))?;
        let font_name = a.font.clone().unwrap_or_else(|| "builtin".into());
        let font = self.text_font(a.font.as_deref())?.clone();
        let base = match a.name {
            Some(n) => {
                self.check_new_name(&n)?;
                n
            }
            None => self.unique_name("text"),
        };
        let mut warnings = Vec::new();
        let built = match &a.curve {
            None if a.curve_offset.is_some() => {
                return Err(CommandError::invalid("curve_offset", "only applies with curve"));
            }
            None => text::build_text(&a.text, &font, &o).map_err(text_error)?,
            Some(n) => {
                let c = self.curve_named("curve", n)?;
                let off = a.curve_offset.unwrap_or(0.0);
                if !(off.is_finite() && super::in_coord_range(off)) {
                    return Err(CommandError::invalid_with(
                        "curve_offset",
                        format!("must be a number up to 1e9, got {off}"),
                        "-1e9..=1e9",
                        "how far to move the text along the curve, in scene units",
                    ));
                }
                let r = text::build_text_on_curve(&a.text, &font, &o, &c, off)
                    .ok_or_else(|| {
                        CommandError::invalid(
                            "curve",
                            format!("{n} has no first spline with two distinct points"),
                        )
                    })?
                    .map_err(text_error)?;
                if r.overhang > 0.0 {
                    warnings.push(format!(
                        "the text is {:.3} wide and reaches {:.3} past the curve '{n}' (length {:.3}); lower size or letter_spacing, or make the curve longer",
                        r.build.width, r.overhang, r.curve_length
                    ));
                }
                if c.splines.len() > 1 {
                    warnings.push(format!(
                        "'{n}' has {} splines; only the first is followed",
                        c.splines.len()
                    ));
                }
                r.build
            }
        };
        let missing: String = built.missing.iter().collect();
        let set = match font {
            Font::Builtin => BUILTIN_SET.to_string(),
            #[cfg(feature = "ttf")]
            Font::Ttf(_) => format!("the characters of font '{font_name}'"),
        };
        if built.meshes.is_empty() {
            let why = if missing.is_empty() {
                "it has no visible characters".to_string()
            } else {
                format!("the font has none of its visible characters (missing: {missing:?})")
            };
            return Err(CommandError::invalid_with(
                "text",
                format!("nothing to draw: {why}"),
                format!("at least one of {set}"),
                "use characters the font has (the built-in font: letters, digits, basic punctuation)",
            ));
        }
        let per_glyph = o.per_glyph;
        let names: Vec<String> = if per_glyph {
            (0..built.meshes.len())
                .map(|i| format!("{base}/{i}"))
                .collect()
        } else {
            vec![base.clone()]
        };
        for n in &names {
            if self.find(n).is_some() {
                return Err(CommandError::ObjectExists { name: n.clone() });
            }
        }
        let first = self.objects.len();
        for (n, mut mesh) in names.iter().zip(built.meshes) {
            if center != [0.0; 3] {
                for p in mesh.positions_mut() {
                    *p = add(*p, center);
                }
            }
            self.insert_object(tx, n.clone(), mesh, None);
            let i = self.objects.len() - 1;
            self.obj_mut(i).uv0_generated = true;
        }
        let mut res = self.base_result("create_text", first);
        // Clients redraw created objects too, so per-glyph names are sent
        // once (created_objects only).
        if !per_glyph {
            res.changed_objects = names.clone();
        }
        res.created_objects = names;
        if !missing.is_empty() {
            warnings.push(format!(
                "the font has no {missing:?}; left out (they advance like a space). It has {set}"
            ));
        }
        if matches!(font, Font::Builtin) && o.letter_spacing < -1.0 / 7.0 {
            warnings.push(format!(
                "letter_spacing {} is below -1/7 (the built-in gap), so neighbouring letters can overlap; raise it to -0.14 or more",
                o.letter_spacing
            ));
        }
        let max_bevel = 0.45 * o.depth;
        let bevel = o.bevel.min(max_bevel);
        if o.bevel > max_bevel {
            warnings.push(format!(
                "bevel {} is more than 0.45 x depth; used {bevel}. Raise depth for a wider bevel",
                o.bevel
            ));
        }
        let reduced: String = built.bevel_reduced.iter().collect();
        if !reduced.is_empty() {
            warnings.push(format!(
                "bevel narrowed (or dropped) on {reduced:?}: their strokes are too thin for it; lower bevel or raise size (only the full-width bevel ring is checked; the rings between are not validated)"
            ));
        }
        let dropped: String = built.bevel_dropped.iter().collect();
        if !dropped.is_empty() {
            warnings.push(format!(
                "bevel {bevel} left out on {dropped:?}: narrower than the text grid (1/7168 of the cap height in the built-in font); raise bevel or leave it at 0"
            ));
        }
        if let Some(used) = built.bevel_segments_used {
            if used < o.bevel_segments.max(1) {
                warnings.push(format!(
                    "bevel_segments {} lowered to {used}: bevel too narrow for the grid (raise bevel or lower bevel_segments)",
                    o.bevel_segments
                ));
            }
        }
        if built.forced_triangles > 0 {
            warnings.push(format!(
                "{} cap triangles had to be forced (the outline touches itself); query validate and check the caps",
                built.forced_triangles
            ));
        }
        res.warnings = warnings;
        res.text = Some(TextInfo {
            glyphs: built.glyphs.len(),
            lines: built.lines,
            width: built.width,
            height: built.height,
            drawn: {
                // Only when it differs from the text without whitespace.
                let drawn: String = built.glyphs.iter().map(|g| g.ch).collect();
                let visible: String = a.text.chars().filter(|c| !c.is_whitespace()).collect();
                if drawn == visible {
                    String::new()
                } else {
                    drawn
                }
            },
            missing,
            font: font_name,
            bevel,
            bevel_reduced: reduced,
        });
        Ok(res)
    }

    #[cfg(feature = "ttf")]
    #[inline(never)]
    pub(super) fn load_font(
        &mut self,
        name: Option<String>,
        data: Option<String>,
        path: Option<String>,
    ) -> Result<CommandResult, CommandError> {
        let name = name.unwrap_or_else(|| "font".into());
        if name.trim().is_empty() || name == "builtin" {
            return Err(CommandError::invalid_with(
                "name",
                format!("'{name}' cannot name a loaded font"),
                "a non-empty name other than builtin",
                "e.g. \"name\":\"sign\"",
            ));
        }
        let data = match (data, path) {
            (Some(d), None) => d,
            (None, Some(_)) => {
                return Err(CommandError::invalid_with(
                    "path",
                    "the library does not read files",
                    "data (base64 font bytes)",
                    "pass the .ttf/.otf bytes as \"data\" (base64); the meshforge CLI reads \"path\" for you",
                ))
            }
            (Some(_), Some(_)) => {
                return Err(CommandError::invalid("path", "give data or path, not both"))
            }
            (None, None) => {
                return Err(CommandError::invalid_with(
                    "data",
                    "missing",
                    "base64 font bytes",
                    "pass the .ttf/.otf file as \"data\" (base64), or \"path\" with the CLI",
                ))
            }
        };
        if data.len() / 4 * 3 > MAX_FONT_BYTES + 3 {
            return Err(CommandError::invalid_with(
                "data",
                format!("decodes to about {} MB", (data.len() / 4 * 3) >> 20),
                format!("at most {} MB", MAX_FONT_BYTES >> 20),
                "subset the font to the characters you need (e.g. with a font subsetter)",
            ));
        }
        if self.fonts.len() >= MAX_FONTS && !self.fonts.iter().any(|(k, _)| *k == name) {
            let loaded: Vec<&str> = self.fonts.iter().map(|(k, _)| k.as_str()).collect();
            return Err(CommandError::invalid_with(
                "name",
                format!(
                    "{MAX_FONTS} fonts are loaded already ({})",
                    loaded.join(", ")
                ),
                format!("one of the loaded names, to replace it (at most {MAX_FONTS} fonts)"),
                "reuse a name to replace that font",
            ));
        }
        let bytes = super::decode_b64("data", &data)?;
        let f = text::TtfFont::parse(bytes).map_err(|e| match e {
            text::FontError::Unsupported(m) => CommandError::invalid_with(
                "font",
                m,
                "a TrueType (glyf) font",
                "CFF/OpenType-PostScript fonts aren't supported yet; use a TrueType (glyf) font, e.g. convert with fonttools",
            ),
            text::FontError::NotAFont(m) => CommandError::invalid_with(
                "data",
                m,
                "a TrueType (.ttf) font, or an .otf with TrueType outlines",
                "check the file is a font; WOFF/WOFF2 must be decompressed to .ttf/.otf first",
            ),
        })?;
        let mut warnings = Vec::new();
        let info = FontInfo {
            name: name.clone(),
            family: f.family().to_string(),
            glyphs: f.glyph_count() as u32,
            units_per_em: f.units_per_em() as f32,
            cap_height_em: (f.cap_height() / f.units_per_em()) as f32,
            bytes: f.bytes(),
            loaded: Vec::new(),
        };
        match self.fonts.iter_mut().find(|(k, _)| *k == name) {
            Some(slot) => {
                warnings.push(format!("replaced the font loaded earlier as '{name}'"));
                slot.1 = Font::Ttf(f);
            }
            None => self.fonts.push((name.clone(), Font::Ttf(f))),
        }
        let mut info = info;
        info.loaded = self.fonts.iter().map(|(k, _)| k.clone()).collect();
        Ok(CommandResult {
            op: "load_font".into(),
            font: Some(info),
            warnings,
            ..Default::default()
        })
    }
}
