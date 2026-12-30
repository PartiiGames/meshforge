//! Textured materials for the preview: decodes the images the drawn faces
//! use (PNG, JPEG, WebP), builds their mipmaps, and samples them per pixel
//! the way a game engine does: glTF UV transform, wrap modes, trilinear and
//! anisotropic filtering (a tiling texture seen small or at a grazing angle
//! averages instead of shimmering). A texture that cannot be drawn is a
//! warning, never silence.

use super::raster::{Rgb, Sv};
use meshforge::attr::{color_name, uv_name, AttrDomain};
use meshforge::command::{AlphaModeArg, FilterArg, MaterialInfo, Session, TextureSlot, WrapArg};
use meshforge::io::image::{sniff, ImageFormat};
use meshforge::texture::{linear_to_srgb, srgb_to_linear};
use meshforge::Mesh;
use std::sync::OnceLock;

/// Most samples along the stretched direction of a pixel's footprint.
const MAX_TAPS: f32 = 8.0;
/// The same for maps that hold no colour: a little shimmer in them is not
/// seen.
const MAX_TAPS_DATA: f32 = 2.0;
/// Most texels of one image (8192 x 8192).
const MAX_TEXELS: u64 = 1 << 26;
/// Most texels of all the textures one picture draws: each keeps its
/// decoded copies in memory (6 bytes a texel).
const MAX_ALL_TEXELS: usize = 1 << 26;

/// sRGB byte -> linear.
fn from_srgb() -> &'static [f32; 256] {
    static T: OnceLock<[f32; 256]> = OnceLock::new();
    T.get_or_init(|| std::array::from_fn(|i| srgb_to_linear(i as f32 / 255.0)))
}

const ENC: usize = 4096;

/// Linear -> sRGB, by a table over the square root (even error in the
/// darks): under 1/2000 off the exact curve.
pub fn to_srgb(c: f32) -> f32 {
    static T: OnceLock<Vec<f32>> = OnceLock::new();
    let t = T.get_or_init(|| {
        (0..=ENC + 1)
            .map(|i| linear_to_srgb((i as f32 / ENC as f32).powi(2)))
            .collect()
    });
    let x = c.clamp(0.0, 1.0).sqrt() * ENC as f32;
    let i = x as usize;
    t[i] + (t[i + 1] - t[i]) * (x - i as f32)
}

type Texels = Vec<[u8; 4]>;

/// Decodes an image file to RGBA bytes (as stored).
pub fn decode_image(b: &[u8]) -> Result<(usize, usize, Texels), String> {
    let head = sniff(b);
    if let Some(h) = &head {
        if u64::from(h.width) * u64::from(h.height) > MAX_TEXELS {
            return Err(format!(
                "{} x {} pixels is too large to draw",
                h.width, h.height
            ));
        }
    }
    let rgb = |v: Vec<u8>| v.chunks_exact(3).map(|c| [c[0], c[1], c[2], 255]).collect();
    match head.map(|h| h.format) {
        Some(ImageFormat::Png) => {
            let r =
                meshforge::io::png::decode_with_limit(b, MAX_TEXELS).map_err(|e| e.to_string())?;
            let q = |x: f32| (x * 255.0 + 0.5) as u8;
            let px = r
                .data
                .chunks_exact(r.channels as usize)
                .map(|c| match *c {
                    [g] => [q(g), q(g), q(g), 255],
                    [g, a] => [q(g), q(g), q(g), q(a)],
                    [r, g, b] => [q(r), q(g), q(b), 255],
                    [r, g, b, a] => [q(r), q(g), q(b), q(a)],
                    _ => [0, 0, 0, 255],
                })
                .collect();
            Ok((r.width as usize, r.height as usize, px))
        }
        Some(ImageFormat::Jpeg) => {
            use zune_jpeg::zune_core::{
                bytestream::ZCursor, colorspace::ColorSpace, options::DecoderOptions,
            };
            let o = DecoderOptions::default().jpeg_set_out_colorspace(ColorSpace::RGB);
            let mut d = zune_jpeg::JpegDecoder::new_with_options(ZCursor::new(b), o);
            let v = d.decode().map_err(|e| format!("JPEG: {e:?}"))?;
            let i = d.info().ok_or("JPEG: no size")?;
            let px: Texels = rgb(v);
            Ok((usize::from(i.width), usize::from(i.height), px))
        }
        Some(ImageFormat::Webp) => {
            let bad = |e: image_webp::DecodingError| format!("WebP: {e}");
            let mut d = image_webp::WebPDecoder::new(std::io::Cursor::new(b)).map_err(bad)?;
            let (w, h) = d.dimensions();
            let mut v = vec![0u8; d.output_buffer_size().ok_or("WebP: too large")?];
            d.read_image(&mut v).map_err(bad)?;
            let px = if d.has_alpha() {
                v.chunks_exact(4)
                    .map(|c| [c[0], c[1], c[2], c[3]])
                    .collect()
            } else {
                rgb(v)
            };
            Ok((w as usize, h as usize, px))
        }
        Some(ImageFormat::Ktx2) => {
            Err("the preview does not decode KTX2 (it draws PNG, JPEG and WebP)".into())
        }
        None => Err("not a PNG, JPEG or WebP file".into()),
    }
    .and_then(|(w, h, px): (usize, usize, Texels)| {
        if w > 0 && h > 0 && px.len() == w * h {
            Ok((w, h, px))
        } else {
            Err("the image has no or missing pixels".into())
        }
    })
}

struct Level {
    w: usize,
    h: usize,
    px: Texels,
}

/// A decoded image with its mipmaps.
struct Tex {
    image: String,
    srgb: bool,
    levels: Vec<Level>,
    /// Least and greatest alpha.
    alpha: (u8, u8),
}

/// Source texels and weights that texel `i` of a level `d` wide averages
/// from one `s` wide.
fn covers(i: usize, d: usize, s: usize) -> ([(usize, f32); 3], usize) {
    let r = s as f32 / d as f32;
    let (a, b) = (i as f32 * r, (i + 1) as f32 * r);
    let mut out = [(0, 0.0); 3];
    let mut n = 0;
    let mut k = a as usize;
    while k < s && n < 3 {
        let w = (b.min((k + 1) as f32) - a.max(k as f32)) / r;
        if w <= 1e-4 {
            break;
        }
        out[n] = (k, w);
        n += 1;
        k += 1;
    }
    (out, n)
}

impl Tex {
    fn new(image: &str, srgb: bool, w: usize, h: usize, px: Texels) -> Tex {
        let alpha = px
            .iter()
            .fold((255, 0), |(lo, hi), p| (p[3].min(lo), p[3].max(hi)));
        let mut levels = vec![Level { w, h, px }];
        while let Some(l) = levels.last().filter(|l| l.w > 1 || l.h > 1) {
            let next = Self::half(l, srgb, alpha.0 < 255);
            levels.push(next);
        }
        Tex {
            image: image.into(),
            srgb,
            levels,
            alpha,
        }
    }

    /// The next mipmap: averaged in linear light, colours weighted by
    /// alpha (cut-out texels do not bleed into a leaf's edge).
    fn half(l: &Level, srgb: bool, has_alpha: bool) -> Level {
        let (w, h) = ((l.w / 2).max(1), (l.h / 2).max(1));
        let lut = from_srgb();
        let xs: Vec<_> = (0..w).map(|x| covers(x, w, l.w)).collect();
        let mut px = Vec::with_capacity(w * h);
        for y in 0..h {
            let (ys, ny) = covers(y, h, l.h);
            for (cx, nx) in &xs {
                let (mut c, mut plain) = ([0.0f32; 4], [0.0f32; 3]);
                for &(sy, wy) in &ys[..ny] {
                    for &(sx, wx) in &cx[..*nx] {
                        let p = l.px[sy * l.w + sx];
                        let a = f32::from(p[3]) / 255.0;
                        let k = wx * wy;
                        for i in 0..3 {
                            let v = if srgb {
                                lut[p[i] as usize]
                            } else {
                                f32::from(p[i]) / 255.0
                            };
                            plain[i] += v * k;
                            c[i] += v * k * a;
                        }
                        c[3] += a * k;
                    }
                }
                let rgb = if has_alpha && c[3] > 1e-3 {
                    [c[0] / c[3], c[1] / c[3], c[2] / c[3]]
                } else {
                    plain
                };
                let q = |x: f32| (x * 255.0 + 0.5) as u8;
                let e = |x: f32| q(if srgb { to_srgb(x) } else { x.min(1.0) });
                px.push([e(rgb[0]), e(rgb[1]), e(rgb[2]), q(c[3].min(1.0))]);
            }
        }
        Level { w, h, px }
    }

    fn bilinear(&self, level: usize, uv: [f32; 2], wrap: [WrapArg; 2], nearest: bool) -> [f32; 4] {
        let l = &self.levels[level];
        let axis = |t: f32, n: usize, wrap: WrapArg| -> (usize, usize, f32) {
            let t = if t.is_finite() { t } else { 0.0 };
            let t = match wrap {
                WrapArg::Repeat => t - t.floor(),
                WrapArg::Clamp => t.clamp(0.0, 1.0),
                WrapArg::Mirror => {
                    let m = t - 2.0 * (t * 0.5).floor();
                    if m > 1.0 {
                        2.0 - m
                    } else {
                        m
                    }
                }
            } * n as f32;
            if nearest {
                let i = (t as usize).min(n - 1);
                return (i, i, 0.0);
            }
            let x = t - 0.5;
            let f = x.floor();
            let (i, frac) = (f as i64, x - f);
            let last = n as i64 - 1;
            let fix = |i: i64| -> usize {
                (if wrap == WrapArg::Repeat {
                    if i < 0 {
                        last
                    } else if i > last {
                        0
                    } else {
                        i
                    }
                } else {
                    i.clamp(0, last)
                }) as usize
            };
            (fix(i), fix(i + 1), frac)
        };
        let (x0, x1, tx) = axis(uv[0], l.w, wrap[0]);
        let (y0, y1, ty) = axis(uv[1], l.h, wrap[1]);
        let lut = from_srgb();
        let mut out = [0.0f32; 4];
        for (y, wy) in [(y0, 1.0 - ty), (y1, ty)] {
            for (x, wx) in [(x0, 1.0 - tx), (x1, tx)] {
                let k = wx * wy;
                if k == 0.0 {
                    continue;
                }
                let p = l.px[y * l.w + x];
                for i in 0..3 {
                    out[i] += k * if self.srgb {
                        lut[p[i] as usize]
                    } else {
                        f32::from(p[i]) / 255.0
                    };
                }
                out[3] += k * f32::from(p[3]) / 255.0;
            }
        }
        out
    }
}

/// A material's use of a texture, ready to sample.
struct Slot {
    tex: usize,
    /// Index into [`Materials::sets`].
    set: usize,
    /// UV transform: `u' = m0 u + m1 v + m2`, `v' = m3 u + m4 v + m5`.
    m: [f32; 6],
    wrap: [WrapArg; 2],
    nearest: bool,
    strength: f32,
}

impl Slot {
    /// Whether `o` reads the same texels at every point.
    fn same_texels(&self, o: &Slot) -> bool {
        (self.tex, self.set, self.nearest) == (o.tex, o.set, o.nearest)
            && self.m == o.m
            && self.wrap == o.wrap
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mode {
    Opaque,
    Mask,
    Blend,
}

/// Base colour, metallic-roughness, normal, occlusion, emissive.
const SLOTS: usize = 5;

/// A material ready to shade with.
pub struct Mat {
    color: [f32; 4],
    metallic: f32,
    roughness: f32,
    emissive: [f32; 3],
    pub mode: Mode,
    cutoff: f32,
    /// Mask: the cutoff per mipmap level that keeps the share of the
    /// texture that shows (averaging alone would thin leaves away).
    cut: Vec<f32>,
    pub double_sided: bool,
    slots: [Option<Slot>; SLOTS],
}

impl Mat {
    /// White, for vertex colours on faces without a material.
    fn plain() -> Mat {
        Mat {
            color: [1.0; 4],
            metallic: 0.0,
            roughness: 0.8,
            emissive: [0.0; 3],
            mode: Mode::Opaque,
            cutoff: 0.5,
            cut: Vec::new(),
            double_sided: false,
            slots: [None, None, None, None, None],
        }
    }
}

/// The session's materials that the drawn faces use, with their textures.
pub struct Materials {
    mats: Vec<Option<Mat>>,
    plain: Mat,
    texs: Vec<Tex>,
    /// UV sets the textures read.
    sets: Vec<u32>,
    pub warnings: Vec<String>,
}

fn slot_transform(s: &TextureSlot) -> [f32; 6] {
    let [sx, sy] = s.scale.unwrap_or([1.0; 2]);
    let [ox, oy] = s.offset.unwrap_or([0.0; 2]);
    let r = s
        .rotation
        .or(s.rotation_deg.map(f32::to_radians))
        .unwrap_or(0.0);
    let (sn, c) = if r == 0.0 { (0.0, 1.0) } else { r.sin_cos() };
    // KHR_texture_transform: scale, then rotate, then offset.
    [c * sx, sn * sy, ox, -sn * sx, c * sy, oy]
}

impl Materials {
    /// Prepares the materials marked in `used`. `all_maps`: every map of
    /// the material (beauty), not only its base colour.
    pub fn build(session: &Session, used: &[bool], all_maps: bool) -> Materials {
        let mut out = Materials {
            mats: Vec::new(),
            plain: Mat::plain(),
            texs: Vec::new(),
            sets: Vec::new(),
            warnings: Vec::new(),
        };
        let mut failed: Vec<(String, bool)> = Vec::new();
        for (k, mi) in session.materials().iter().enumerate() {
            let m = used
                .get(k)
                .copied()
                .unwrap_or(false)
                .then(|| out.material(session, mi, all_maps, &mut failed));
            out.mats.push(m);
        }
        out
    }

    fn material(
        &mut self,
        session: &Session,
        mi: &MaterialInfo,
        all_maps: bool,
        failed: &mut Vec<(String, bool)>,
    ) -> Mat {
        let maps: [(&Option<TextureSlot>, &str, bool); SLOTS] = [
            (&mi.base_color_texture, "base colour", true),
            (&mi.metallic_roughness_texture, "metallic-roughness", false),
            (&mi.normal_texture, "normal", false),
            (&mi.occlusion_texture, "occlusion", false),
            (&mi.emissive_texture, "emissive", true),
        ];
        let mut i = 0;
        let slots = maps.map(|(s, what, srgb)| {
            i += 1;
            let s = s.as_ref().filter(|_| all_maps || i == 1)?;
            let tex = self.texture(session, &s.image, srgb, &mi.name, what, failed)?;
            let uv = s.transform_uv.unwrap_or(s.uv);
            let set = self.sets.iter().position(|&x| x == uv).unwrap_or_else(|| {
                self.sets.push(uv);
                self.sets.len() - 1
            });
            Some(Slot {
                tex,
                set,
                m: slot_transform(s),
                wrap: [s.wrap_u.unwrap_or_default(), s.wrap_v.unwrap_or_default()],
                nearest: s.filter == Some(FilterArg::Nearest),
                strength: s.strength.unwrap_or(1.0),
            })
        });
        let c = mi.color.map(|x| {
            if x.is_finite() {
                x.clamp(0.0, 1.0)
            } else {
                1.0
            }
        });
        let mode = match mi.alpha_mode {
            Some(AlphaModeArg::Opaque) => Mode::Opaque,
            Some(AlphaModeArg::Mask) => Mode::Mask,
            Some(AlphaModeArg::Blend) => Mode::Blend,
            None if c[3] < 1.0 => Mode::Blend,
            None => Mode::Opaque,
        };
        let cutoff = mi.alpha_cutoff.unwrap_or(0.5);
        let cut = match (&slots[0], mode) {
            (Some(s), Mode::Mask) => cutoffs(&self.texs[s.tex], cutoff / c[3].max(1e-3)),
            _ => Vec::new(),
        };
        let glow = mi.emissive_strength.unwrap_or(1.0);
        Mat {
            color: c,
            metallic: mi.metallic,
            roughness: mi.roughness,
            emissive: mi.emissive.unwrap_or([0.0; 3]).map(|x| x * glow),
            mode,
            cutoff,
            cut,
            double_sided: mi.double_sided,
            slots,
        }
    }

    /// The decoded texture `name`, or `None` with a warning.
    fn texture(
        &mut self,
        session: &Session,
        name: &str,
        srgb: bool,
        material: &str,
        what: &str,
        failed: &mut Vec<(String, bool)>,
    ) -> Option<usize> {
        if let Some(i) = self
            .texs
            .iter()
            .position(|t| t.image == name && t.srgb == srgb)
        {
            return Some(i);
        }
        if failed.iter().any(|f| f.0 == name && f.1 == srgb) {
            return None;
        }
        let r = match session.image(name) {
            None => Err("no such image is loaded".to_string()),
            Some(i) => match (&i.data, &i.uri) {
                (Some(d), _) => {
                    let held: usize = self
                        .texs
                        .iter()
                        .map(|t| t.levels[0].px.len())
                        .sum();
                    let new = sniff(d).map_or(0, |h| h.width as usize * h.height as usize);
                    if held + new > MAX_ALL_TEXELS {
                        Err(format!(
                            "this picture's textures have more than {} million pixels in all",
                            MAX_ALL_TEXELS / 1_000_000
                        ))
                    } else {
                        decode_image(d)
                    }
                }
                (None, Some(u)) => Err(format!("it is outside the file ({u}); embed it")),
                (None, None) => Err("it has no data".into()),
            },
        };
        match r {
            Ok((w, h, px)) => {
                self.texs.push(Tex::new(name, srgb, w, h, px));
                Some(self.texs.len() - 1)
            }
            Err(e) => {
                self.warnings.push(format!(
                    "texture '{name}' ({what} of material '{material}') is not drawn: {e}"
                ));
                failed.push((name.to_string(), srgb));
                None
            }
        }
    }

    /// Material `k` (`None`: no material).
    pub fn get(&self, k: Option<u32>) -> Option<&Mat> {
        self.mats.get(k? as usize)?.as_ref()
    }

    /// The see-through materials blend; the rest draw solid.
    fn sees_through(&self, m: &Mat, vertex_alpha: bool) -> bool {
        m.mode == Mode::Blend
            && (m.color[3] < 1.0
                || vertex_alpha
                || m.slots[0]
                    .as_ref()
                    .is_some_and(|s| self.texs[s.tex].alpha.0 < 255))
    }
}

/// See [`Mat::cut`].
fn cutoffs(t: &Tex, cutoff: f32) -> Vec<f32> {
    let share = |l: &Level| {
        let mut h = [0usize; 256];
        l.px.iter().for_each(|p| h[p[3] as usize] += 1);
        (h, l.px.len() as f32)
    };
    let (h0, n0) = share(&t.levels[0]);
    let from = (cutoff * 255.0).ceil().clamp(0.0, 256.0) as usize;
    let shown = h0[from.min(256)..].iter().sum::<usize>() as f32 / n0;
    t.levels
        .iter()
        .enumerate()
        .map(|(i, l)| {
            if i == 0 || shown <= 0.0 || shown >= 1.0 {
                return cutoff;
            }
            let (h, n) = share(l);
            let mut sum = 0usize;
            let mut a = 256;
            while a > 1 && (sum as f32) < shown * n {
                a -= 1;
                sum += h[a];
            }
            a as f32 / 255.0
        })
        .collect()
}

/// UV sets and colours of a mesh's triangles, as its materials need them.
#[derive(Default)]
pub struct Corners {
    /// Per [`Materials::sets`]: the UVs of each triangle's corners
    /// (`None`: the mesh has no such set).
    uv: Vec<Option<Vec<[[f32; 2]; 3]>>>,
    color: Option<Vec<[[f32; 4]; 3]>>,
}

/// UV set `n` per half-edge (corner layer, or a vertex layer spread out).
pub fn corner_uvs(m: &Mesh, n: u32) -> Option<Vec<[f32; 2]>> {
    let name = uv_name(n as usize);
    if let Some(c) = m.attr(AttrDomain::Corner, &name).and_then(|a| a.as_vec2()) {
        return Some(c.to_vec());
    }
    let v = m.attr(AttrDomain::Vertex, &name)?.as_vec2()?;
    let mut out = vec![[0.0; 2]; m.halfedge_slots()];
    for h in m.halfedges() {
        out[h.index()] = v[m.from_vertex(h).index()];
    }
    Some(out)
}

impl Corners {
    /// `tris`: the corners (half-edges) of each drawn triangle; `mat`: its
    /// material. Warns when a texture needs a UV set the mesh lacks.
    pub fn new(
        m: &Mesh,
        object: &str,
        tris: &[[meshforge::HalfEdgeId; 3]],
        mat: &[Option<u32>],
        mats: &mut Materials,
    ) -> Corners {
        let uv: Vec<Option<Vec<[[f32; 2]; 3]>>> = mats
            .sets
            .iter()
            .map(|&n| {
                let c = corner_uvs(m, n)?;
                Some(tris.iter().map(|t| t.map(|h| c[h.index()])).collect())
            })
            .collect();
        for (i, set) in mats
            .sets
            .iter()
            .enumerate()
            .filter(|(i, _)| uv[*i].is_none())
        {
            let hit = mat.iter().find_map(|&k| {
                let s = mats.get(k)?.slots.iter().flatten().find(|s| s.set == i)?;
                Some(&mats.texs[s.tex].image)
            });
            if let Some(image) = hit {
                let w = format!(
                    "'{object}' has no UV set uv{set}, so texture '{image}' is not drawn on it; add UVs with {{\"op\":\"uv_unwrap\",\"object\":{}}}",
                    serde_json::json!(object)
                );
                mats.warnings.push(w);
            }
        }
        let name = color_name(0);
        let color = if let Some(c) = m.attr(AttrDomain::Corner, &name).and_then(|a| a.as_vec4()) {
            Some(tris.iter().map(|t| t.map(|h| c[h.index()])).collect())
        } else {
            m.attr(AttrDomain::Vertex, &name)
                .and_then(|a| a.as_vec4())
                .map(|c| {
                    tris.iter()
                        .map(|t| t.map(|h| c[m.from_vertex(h).index()]))
                        .collect()
                })
        };
        Corners { uv, color }
    }
}

/// How one map is sampled over one triangle (the view is orthographic, so
/// the UV-per-pixel gradient is constant on it).
struct Lookup<'a> {
    slot: &'a Slot,
    tex: &'a Tex,
    uv: [[f32; 2]; 3],
    lod: f32,
    taps: u32,
    step: [f32; 2],
}

impl Lookup<'_> {
    fn sample(&self, w: [f32; 3]) -> [f32; 4] {
        let uv: [f32; 2] = std::array::from_fn(|i| {
            w[0] * self.uv[0][i] + w[1] * self.uv[1][i] + w[2] * self.uv[2][i]
        });
        let s = self.slot;
        if self.lod <= 0.0 && self.taps == 1 {
            return self.tex.bilinear(0, uv, s.wrap, s.nearest);
        }
        let top = self.tex.levels.len() - 1;
        let lod = self.lod.clamp(0.0, top as f32);
        let l0 = lod as usize;
        let f = lod - l0 as f32;
        let mut out = [0.0f32; 4];
        for k in 0..self.taps {
            let t = (k as f32 + 0.5) / self.taps as f32 - 0.5;
            let p = [uv[0] + self.step[0] * t, uv[1] + self.step[1] * t];
            for (l, wl) in [(l0, 1.0 - f), ((l0 + 1).min(top), f)] {
                if wl > 0.0 {
                    let c = self.tex.bilinear(l, p, s.wrap, false);
                    for i in 0..4 {
                        out[i] += c[i] * wl;
                    }
                }
            }
        }
        out.map(|x| x / self.taps as f32)
    }
}

/// `(d/dx, d/dy)` per pixel of a value with corners `v` over triangle `t`.
fn slope(t: &[Sv; 3], v: [f32; 3]) -> [f32; 2] {
    let (bx, by, cx, cy) = (
        t[1].x - t[0].x,
        t[1].y - t[0].y,
        t[2].x - t[0].x,
        t[2].y - t[0].y,
    );
    let area = bx * cy - by * cx;
    if area.abs() < 1e-6 {
        return [0.0; 2];
    }
    let (b, c) = (v[1] - v[0], v[2] - v[0]);
    [(b * cy - c * by) / area, (c * bx - b * cx) / area]
}

/// Everything constant over one triangle.
pub struct Tri<'a> {
    mat: &'a Mat,
    maps: [Option<Lookup<'a>>; SLOTS],
    color: Option<&'a [[f32; 4]; 3]>,
    /// Unit `dP/du` and `-dP/dv` of the normal map.
    frame: Option<([f32; 3], [f32; 3])>,
    pub see_through: bool,
    /// Debug: the alpha under which a blended texture's pixel is cut out.
    solid_cut: f32,
}

/// One shaded point, before lighting.
pub struct Point {
    /// Display-space base colour.
    pub albedo: Rgb,
    pub alpha: f32,
    pub metallic: f32,
    pub roughness: f32,
    pub occlusion: f32,
    /// Display-space emitted colour.
    pub emissive: Rgb,
}

impl Materials {
    /// Triangle `t` of a mesh with corners `c`, projected to `sv`, world
    /// corners `pos`. `None`: nothing here needs per-pixel materials.
    pub fn triangle<'a>(
        &'a self,
        k: Option<u32>,
        c: &'a Corners,
        t: usize,
        sv: &[Sv; 3],
        pos: [[f32; 3]; 3],
    ) -> Option<Tri<'a>> {
        let color = c.color.as_ref().map(|c| &c[t]);
        let mat = match self.get(k) {
            Some(m) => m,
            None if color.is_some() => &self.plain,
            None => return None,
        };
        let maps = std::array::from_fn(|i| {
            let slot = mat.slots[i].as_ref()?;
            let raw = c.uv.get(slot.set)?.as_ref()?[t];
            let m = &slot.m;
            let uv = raw.map(|[u, v]| [m[0] * u + m[1] * v + m[2], m[3] * u + m[4] * v + m[5]]);
            let tex = &self.texs[slot.tex];
            let (w, h) = (tex.levels[0].w as f32, tex.levels[0].h as f32);
            let du = slope(sv, uv.map(|x| x[0] * w));
            let dv = slope(sv, uv.map(|x| x[1] * h));
            // The pixel's footprint in the texture is an ellipse: its axes
            // from the 2x2 gradient's J J^T.
            let p = du[0] * du[0] + du[1] * du[1];
            let q = dv[0] * dv[0] + dv[1] * dv[1];
            let r = du[0] * dv[0] + du[1] * dv[1];
            let (mid, d) = (0.5 * (p + q), (0.25 * (p - q) * (p - q) + r * r).sqrt());
            let (major, minor) = ((mid + d).sqrt(), (mid - d).max(0.0).sqrt());
            if !major.is_finite() || major <= 1.0 {
                return Some(Lookup {
                    slot,
                    tex,
                    uv,
                    lod: 0.0,
                    taps: 1,
                    step: [0.0; 2],
                });
            }
            let taps = (major / minor.max(1.0))
                .ceil()
                .clamp(1.0, if i == 0 { MAX_TAPS } else { MAX_TAPS_DATA });
            let dir = if r.abs() > 1e-6 * mid {
                [mid + d - q, r]
            } else if p >= q {
                [1.0, 0.0]
            } else {
                [0.0, 1.0]
            };
            let l = (dir[0] * dir[0] + dir[1] * dir[1]).sqrt().max(1e-20);
            Some(Lookup {
                slot,
                tex,
                uv,
                lod: minor.max(major / taps).max(1.0).log2(),
                taps: taps as u32,
                step: [dir[0] / l * major / w, dir[1] / l * major / h],
            })
        });
        let maps: [Option<Lookup>; SLOTS] = maps;
        let frame = maps[2].as_ref().and_then(|l| {
            let e = |i: usize| -> [f32; 3] { std::array::from_fn(|k| pos[i][k] - pos[0][k]) };
            let (e1, e2) = (e(1), e(2));
            let d = |i: usize, k: usize| l.uv[i][k] - l.uv[0][k];
            let det = d(1, 0) * d(2, 1) - d(2, 0) * d(1, 1);
            if det == 0.0 || !det.is_finite() {
                return None;
            }
            let s = det.signum();
            // Up in the image is -v (glTF's v grows downwards).
            let u = std::array::from_fn(|k| (e1[k] * d(2, 1) - e2[k] * d(1, 1)) * s);
            let v = std::array::from_fn(|k| (e1[k] * d(2, 0) - e2[k] * d(1, 0)) * s);
            Some((super::norm(u), super::norm(v)))
        });
        let vertex_alpha = color.is_some_and(|c| c.iter().any(|c| c[3] < 1.0));
        let solid_cut = match &maps[0] {
            Some(l) if mat.mode == Mode::Blend => f32::from(l.tex.alpha.1) / 510.0,
            _ => 0.0,
        };
        Some(Tri {
            see_through: self.sees_through(mat, vertex_alpha),
            mat,
            maps,
            color,
            frame,
            solid_cut,
        })
    }
}

impl Tri<'_> {
    /// Whether the debug style (base colour only) needs the pixels, or the
    /// triangle's flat colour says it all.
    pub fn varies(&self) -> bool {
        self.maps[0].is_some() || self.color.is_some() || self.mat.mode == Mode::Mask
    }

    pub fn double_sided(&self) -> bool {
        self.mat.double_sided
    }

    /// Whether [`Tri::base`] with `solid` can cut pixels out.
    pub fn cuts(&self, solid: bool) -> bool {
        let m = self.mat.mode;
        m == Mode::Mask || (solid && m == Mode::Blend && self.maps[0].is_some())
    }

    /// The colour (linear) and alpha at barycentric weights `w`; `None` where
    /// it is cut out. `solid`: blended textures are drawn as cut-outs (the
    /// debug style).
    pub fn base(&self, w: [f32; 3], solid: bool) -> Option<[f32; 4]> {
        let m = self.mat;
        let mut c = m.color;
        let mut cutoff = m.cutoff;
        if let Some(l) = &self.maps[0] {
            let t = l.sample(w);
            if m.mode == Mode::Blend && solid && t[3] < self.solid_cut {
                return None;
            }
            for i in 0..4 {
                c[i] *= t[i];
            }
            if m.mode == Mode::Mask && l.lod > 0.0 {
                let x = l.lod.min((m.cut.len() - 1) as f32);
                let i = x as usize;
                let hi = m.cut[(i + 1).min(m.cut.len() - 1)];
                cutoff = (m.cut[i] + (hi - m.cut[i]) * (x - i as f32)) * m.color[3];
            }
        }
        if let Some(v) = self.color {
            for i in 0..4 {
                let x = w[0] * v[0][i] + w[1] * v[1][i] + w[2] * v[2][i];
                c[i] *= if x.is_finite() { x.max(0.0) } else { 1.0 };
            }
        }
        // Not `>=`: a cutoff that is not a number cuts nothing.
        if m.mode == Mode::Mask && c[3] < cutoff {
            return None;
        }
        Some(c)
    }

    /// The material at barycentric weights `w`; `None` as [`Tri::base`].
    pub fn at(&self, w: [f32; 3], solid: bool) -> Option<Point> {
        let c = self.base(w, solid)?;
        let m = self.mat;
        let mr = self.maps[1].as_ref().map_or([1.0; 4], |l| l.sample(w));
        let occlusion = self.maps[3].as_ref().map_or(1.0, |l| {
            // One image often holds both (red: occlusion).
            let same = self.maps[1]
                .as_ref()
                .is_some_and(|m| m.slot.same_texels(l.slot));
            let o = if same { mr[0] } else { l.sample(w)[0] };
            1.0 + l.slot.strength * (o - 1.0)
        });
        let mut e = m.emissive;
        if e != [0.0; 3] {
            if let Some(l) = &self.maps[4] {
                let t = l.sample(w);
                e = std::array::from_fn(|i| e[i] * t[i]);
            }
        }
        Some(Point {
            albedo: [to_srgb(c[0]), to_srgb(c[1]), to_srgb(c[2])],
            alpha: if m.mode == Mode::Blend {
                c[3].min(1.0)
            } else {
                1.0
            },
            metallic: (m.metallic * mr[2]).clamp(0.0, 1.0),
            roughness: (m.roughness * mr[1]).clamp(0.0, 1.0),
            occlusion: occlusion.clamp(0.0, 1.0),
            emissive: if e == [0.0; 3] { e } else { e.map(to_srgb) },
        })
    }

    /// Unit normal `n` bent by the normal map.
    pub fn bend(&self, n: [f32; 3], w: [f32; 3]) -> [f32; 3] {
        let (Some(l), Some((u, v))) = (&self.maps[2], &self.frame) else {
            return n;
        };
        let t = l.sample(w);
        let k = l.slot.strength;
        let [x, y, z] = [
            (2.0 * t[0] - 1.0) * k,
            (2.0 * t[1] - 1.0) * k,
            2.0 * t[2] - 1.0,
        ];
        // The frame made square to the shading normal.
        let flat = |a: &[f32; 3]| {
            let d = super::dot(*a, n);
            super::norm(std::array::from_fn(|i| a[i] - d * n[i]))
        };
        let (u, v) = (flat(u), flat(v));
        let out = super::norm(std::array::from_fn(|i| {
            u[i] * x + v[i] * y + n[i] * z.max(0.05)
        }));
        if out == [0.0; 3] {
            n
        } else {
            out
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tex(w: usize, h: usize, f: impl Fn(usize, usize) -> [u8; 4]) -> Tex {
        let px = (0..w * h).map(|i| f(i % w, i / w)).collect();
        Tex::new("t", true, w, h, px)
    }

    #[test]
    fn mipmaps_average_light_and_keep_leaf_colours() {
        // Black and white average to half the light, not half the byte.
        let t = tex(4, 4, |x, y| {
            if (x + y) % 2 == 0 {
                [255; 4]
            } else {
                [0, 0, 0, 255]
            }
        });
        assert_eq!(t.levels.len(), 3);
        assert_eq!(t.levels[2].px, [[188, 188, 188, 255]]);
        // Odd sizes keep every texel's share.
        let t = tex(3, 1, |x, _| if x == 1 { [255; 4] } else { [0, 0, 0, 255] });
        let c = from_srgb()[t.levels[1].px[0][0] as usize];
        assert!((c - 1.0 / 3.0).abs() < 0.01, "{c}");
        // Clear texels do not darken the opaque ones beside them.
        let t = tex(2, 1, |x, _| if x == 0 { [0, 200, 0, 255] } else { [0; 4] });
        assert_eq!(t.levels[1].px[0], [0, 200, 0, 128]);
    }

    #[test]
    fn wrap_modes_and_filters() {
        use WrapArg::{Clamp, Mirror, Repeat};
        // Texel x holds x * 80.
        let t = tex(4, 1, |x, _| [x as u8 * 80, 0, 0, 255]);
        let at = |u: f32, w: WrapArg| {
            (to_srgb(t.bilinear(0, [u, 0.5], [w, Repeat], true)[0]) * 255.0).round() as i32 / 80
        };
        assert_eq!([at(1.1, Repeat), at(-0.1, Repeat)], [0, 3]);
        assert_eq!([at(1.1, Clamp), at(-0.1, Clamp)], [3, 0]);
        assert_eq!(
            [at(1.1, Mirror), at(-0.1, Mirror), at(2.1, Mirror)],
            [3, 0, 0]
        );
        // Bilinear at a texel's centre is the texel; across the seam repeat
        // blends the last and first ones.
        let c = t.bilinear(0, [0.375, 0.5], [Repeat; 2], false)[0];
        assert!((c - from_srgb()[80]).abs() < 1e-5);
        let c = t.bilinear(0, [0.0, 0.5], [Repeat; 2], false)[0];
        assert!((c - 0.5 * from_srgb()[240]).abs() < 1e-5);
        assert!(t.bilinear(0, [f32::NAN, 0.5], [Repeat; 2], false)[0].is_finite());
    }

    #[test]
    fn uv_transform_follows_the_gltf_extension() {
        let s = TextureSlot {
            offset: Some([0.1, 0.2]),
            scale: Some([2.0, 3.0]),
            rotation: Some(std::f32::consts::FRAC_PI_2),
            ..Default::default()
        };
        let m = slot_transform(&s);
        let (u, v) = (1.0, 1.0);
        let r = [m[0] * u + m[1] * v + m[2], m[3] * u + m[4] * v + m[5]];
        // KHR_texture_transform at 90 degrees: (u, v) -> (v, -u) after scaling.
        assert!(
            (r[0] - 3.1).abs() < 1e-5 && (r[1] + 1.8).abs() < 1e-5,
            "{r:?}"
        );
    }

    #[test]
    fn cut_outs_keep_their_share_in_small_mipmaps() {
        // A quarter of the texels show.
        let t = tex(64, 64, |x, y| {
            [0, 200, 0, if x % 2 == 0 && y % 2 == 0 { 255 } else { 0 }]
        });
        let c = cutoffs(&t, 0.5);
        // Averaged alpha is a quarter: a fixed 0.5 would cut everything.
        assert!(c[1..].iter().all(|&c| c <= 0.26), "{c:?}");
        // Opaque textures cut nothing at any size.
        let t = tex(8, 8, |_, _| [255; 4]);
        assert!(cutoffs(&t, 0.5).iter().all(|&c| c == 0.5));
    }

    /// The preview's first pass asks `cuts` and `base`, its second `at`: they
    /// must agree on every pixel, cutoffs that are no usable number included.
    #[test]
    fn both_passes_cut_the_same_pixels() {
        let mut s = 7u64;
        let mut r = move || {
            s = s.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
            (s >> 40) as f32 / (1u64 << 24) as f32
        };
        let odd = [f32::NAN, f32::INFINITY, f32::NEG_INFINITY, 0.0, 1.0, -1.0];
        let (mut cut, mut kept, mut nan_kept) = (0, 0, 0);
        for i in 0..4000 {
            let mode = [Mode::Opaque, Mode::Mask, Mode::Mask, Mode::Blend][i % 4];
            let cutoff = if i % 3 == 0 { odd[(r() * 6.0) as usize] } else { r() };
            let alpha: Vec<u8> = (0..64).map(|_| (r() * 256.0) as u8).collect();
            let t = tex(8, 8, |x, y| [200, 90, 30, alpha[y * 8 + x]]);
            let mut mat = Mat::plain();
            (mat.mode, mat.cutoff, mat.color[3]) = (mode, cutoff, r());
            let mut texs = Vec::new();
            if r() < 0.7 {
                if mode == Mode::Mask {
                    mat.cut = cutoffs(&t, cutoff / mat.color[3].max(1e-3));
                }
                let scale = 6.0 * r();
                mat.slots[0] = Some(Slot {
                    tex: 0,
                    set: 0,
                    m: [scale, 0.0, 0.0, 0.0, scale, 0.0],
                    wrap: [WrapArg::Repeat; 2],
                    nearest: r() < 0.3,
                    strength: 1.0,
                });
                texs.push(t);
            }
            let mats = Materials {
                mats: vec![Some(mat)],
                plain: Mat::plain(),
                texs,
                sets: vec![0],
                warnings: Vec::new(),
            };
            let corners = Corners {
                uv: vec![Some(vec![[[0.0, 0.0], [1.0, 0.0], [0.0, 1.0]]])],
                color: (r() < 0.4).then(|| vec![[[1.0, 1.0, 1.0, r()], [0.5, 1.0, 1.0, r()], [f32::NAN; 4]]]),
            };
            let sv = [[0.0, 0.0], [16.0, 0.0], [0.0, 16.0]].map(|[x, y]| Sv { x, y, z: 0.0 });
            let tri = mats.triangle(Some(0), &corners, 0, &sv, [[0.0; 3]; 3]).unwrap();
            for solid in [false, true] {
                for _ in 0..8 {
                    let (a, b) = (r(), r());
                    let w = [a, (1.0 - a) * b, (1.0 - a) * (1.0 - b)];
                    let base = tri.base(w, solid).is_some();
                    assert_eq!(base, tri.at(w, solid).is_some(), "{mode:?} {cutoff}");
                    assert!(base || tri.cuts(solid), "{mode:?} {cutoff}");
                    if mode == Mode::Mask && cutoff.is_nan() {
                        nan_kept += usize::from(base);
                    }
                    if mode == Mode::Mask && cutoff == f32::INFINITY {
                        // Between mipmap levels infinity becomes NaN: drawn.
                        let between = tri.maps[0].as_ref().is_some_and(|l| l.lod > 0.0);
                        assert_eq!(base, between);
                    }
                    cut += usize::from(!base);
                    kept += usize::from(base);
                }
            }
        }
        assert!(cut > 5000 && kept > 5000 && nan_kept > 100, "{cut} {kept} {nan_kept}");
    }

    #[test]
    fn the_colour_table_matches_the_curve() {
        for i in 0..=1000 {
            let x = i as f32 / 1000.0;
            assert!((to_srgb(x) - linear_to_srgb(x)).abs() < 1e-3, "{x}");
        }
        for i in 0..256 {
            assert_eq!((to_srgb(from_srgb()[i]) * 255.0 + 0.5) as usize, i);
        }
    }

    #[test]
    fn unreadable_images_say_why() {
        assert!(decode_image(b"hello").unwrap_err().contains("not a PNG"));
        assert!(decode_image(b"\x89PNG\r\n\x1a\n").is_err());
        assert!(decode_image(&[0xFF, 0xD8, 0xFF, 0xE0, 0, 4]).is_err());
    }
}
