//! `hair_cards`: game hair cards from a hair object
//! ([`crate::hair_cards`]), one mesh object per level of detail.

use super::texture_cmd::{
    AlphaModeArg, SessionImage, TextureSlot, MAX_IMAGES, MAX_IMAGE_BYTES, MAX_TOTAL_IMAGE_BYTES,
};
use super::types::*;
use super::{Saved, Session};
use crate::attr::{AttrData, AttrDomain, MATERIAL};
use crate::hair_cards::{self, bake, CardOptions, CardsError, StrandsRef, MAX_CARDS, MAX_LODS, MAX_SEGMENTS};
use crate::io::{gltf, png_encode};
use crate::strands::Surface;

/// Checked `bake` options.
struct BakePlan {
    opts: bake::BakeOptions,
    /// `None`: alpha-blended (coverage alpha).
    cutoff: Option<f32>,
}

fn bake_plan(b: &HairCardsBake) -> Result<BakePlan, CommandError> {
    let mut opts = bake::BakeOptions::default();
    if let Some(sz) = b.size {
        if sz.iter().any(|&v| !(16..=4096).contains(&v)) || sz[0] as u64 * sz[1] as u64 > 1 << 23 {
            return Err(CommandError::invalid_with(
                "bake.size",
                format!("each side must be 16..=4096, at most 8 Mi pixels, got {sz:?}"),
                "[1024, 512]",
                "",
            ));
        }
        opts.size = sz;
    }
    if let Some(v) = b.color_variation {
        if !(v.is_finite() && (0.0..=1.0).contains(&v)) {
            return Err(CommandError::invalid("bake.color_variation", format!("must be 0..=1, got {v}")));
        }
        opts.color_variation = v;
    }
    if let Some(v) = b.seed {
        opts.seed = v;
    }
    let cutoff = b.alpha_cutoff.unwrap_or(0.3);
    if !(cutoff.is_finite() && (0.0..=1.0).contains(&cutoff)) {
        return Err(CommandError::invalid("bake.alpha_cutoff", format!("must be 0..=1, got {cutoff}")));
    }
    let cutoff = match b.alpha.unwrap_or(HairCardsAlpha::Union) {
        HairCardsAlpha::Union => Some(cutoff),
        HairCardsAlpha::Coverage => {
            if b.alpha_cutoff.is_some() {
                return Err(CommandError::invalid_with(
                    "bake.alpha_cutoff",
                    "applies to `alpha` `union` only (`coverage` makes a blended material)",
                    "not set",
                    "drop alpha_cutoff, or use \"alpha\": \"union\"",
                ));
            }
            opts.alpha = bake::CardAlpha::Coverage;
            None
        }
    };
    Ok(BakePlan { opts, cutoff })
}

/// Encodes 8-bit RGBA / RGB pixels as PNG.
fn png(w: u32, h: u32, color: png_encode::PngColor, data: &[u8]) -> Result<Vec<u8>, CommandError> {
    png_encode::encode(w, h, color, data).map_err(|e| CommandError::OpFailed {
        op: "hair_cards".into(),
        reason: format!("PNG encoding failed: {}", e.0),
    })
}

/// Default cards for `n` strands at the finest level (the library's
/// automatic count).
pub(super) fn default_cards(n: u64) -> u64 {
    n.div_ceil(25).clamp(1, 2000)
}

/// Upper bound on the triangles `hair_cards` makes over all levels.
pub(super) fn predict_triangles(
    strands: u64,
    cards: Option<&[u32]>,
    max_segments: Option<&[u32]>,
) -> u64 {
    let levels: Vec<u64> = match cards {
        Some(c) if !c.is_empty() => c.iter().map(|&x| x as u64).collect(),
        _ => {
            let c0 = default_cards(strands);
            vec![c0, (c0 / 3).max(1), (c0 / 9).max(1)]
        }
    };
    let seg = |k: usize| -> u64 {
        match max_segments {
            Some(m) if !m.is_empty() => m[k.min(m.len() - 1)].min(MAX_SEGMENTS) as u64,
            _ => [10u64, 6, 4][k.min(2)],
        }
    };
    levels
        .iter()
        .enumerate()
        .map(|(k, &c)| c.min(strands.max(1)) * seg(k) * 2)
        .fold(0, u64::saturating_add)
}

impl Session {
    #[inline(never)]
    pub(super) fn hair_cards_cmd(
        &mut self,
        tx: &mut Vec<Saved>,
        op: &str,
        cmd: Command,
    ) -> Result<CommandResult, CommandError> {
        let Command::HairCards {
            object,
            name,
            cards,
            max_segments,
            atlas_grid,
            min_width,
            max_width,
            bake,
        } = cmd
        else {
            unreachable!("hair_cards_cmd takes hair_cards");
        };
        let hi = self.require(&object)?;
        let Some(hair) = self.objects[hi].hair.clone() else {
            return Err(CommandError::invalid_with(
                "object",
                format!("{object} is a mesh; hair_cards needs a hair object"),
                "a hair object from hair_generate or hair_interpolate",
                "grow strands first: {\"op\":\"hair_generate\",\"object\":\"<mesh>\",\"count\":2000}",
            ));
        };
        let mut o = CardOptions::default();
        if let Some(c) = cards {
            if c.is_empty() || c.len() > MAX_LODS {
                return Err(CommandError::invalid_with(
                    "cards",
                    format!("must list 1..={MAX_LODS} levels, got {}", c.len()),
                    "[2000, 600, 200]",
                    "",
                ));
            }
            o.cards = c;
        }
        if let Some(m) = max_segments {
            if m.is_empty() || m.len() > MAX_LODS {
                return Err(CommandError::invalid(
                    "max_segments",
                    format!("must list 1..={MAX_LODS} values"),
                ));
            }
            o.max_segments = m;
        }
        if let Some(g) = atlas_grid {
            o.atlas_grid = g;
        }
        for (field, v, slot) in [
            ("min_width", min_width, &mut o.min_width),
            ("max_width", max_width, &mut o.max_width),
        ] {
            if let Some(v) = v {
                if !(v.is_finite() && v >= 0.0 && super::in_coord_range(v)) {
                    return Err(CommandError::invalid_with(
                        field,
                        format!("must be >= 0, got {v}"),
                        "0..=1e9",
                        "",
                    ));
                }
                *slot = v;
            }
        }
        let plan = bake.as_ref().map(bake_plan).transpose()?;
        // Bake limits before any work: the grid must fit the atlas, and the
        // three images (at most their uncompressed size) the session.
        if let Some(p) = &plan {
            let size = p.opts.size;
            if !bake::grid_fits(size, o.atlas_grid) {
                return Err(CommandError::invalid_with(
                    "bake.size",
                    format!(
                        "atlas_grid {:?} is too fine for {size:?} pixels (each cell needs at least {} pixels)",
                        o.atlas_grid,
                        bake::MIN_CELL_PIXELS
                    ),
                    "a bigger bake.size or a coarser atlas_grid",
                    "",
                ));
            }
            let px = size[0] as usize * size[1] as usize;
            let bound = |ch: usize| px * ch + size[1] as usize * (1 + 5) + 4096;
            let total = bound(4) + bound(3) + bound(4);
            if self.images.len() + 3 > MAX_IMAGES
                || bound(4) > MAX_IMAGE_BYTES
                || self.total_image_bytes() + total > MAX_TOTAL_IMAGE_BYTES
            {
                return Err(CommandError::OpFailed {
                    op: op.into(),
                    reason: format!(
                        "the baked images would exceed the session's image limits ({MAX_IMAGES} images, {} MB each, {} MB in all); use a smaller bake.size",
                        MAX_IMAGE_BYTES >> 20,
                        MAX_TOTAL_IMAGE_BYTES >> 20
                    ),
                });
            }
        }
        let base = match name {
            Some(n) => {
                if n.trim().is_empty() {
                    return Err(CommandError::invalid("name", "must not be empty"));
                }
                n
            }
            None => format!("{object}_cards"),
        };
        // Root normals from the surface the strands are attached to, when it
        // still exists; otherwise the library estimates them.
        let surface = hair
            .surface
            .as_ref()
            .and_then(|s| self.find(s))
            .filter(|&i| self.objects[i].hair.is_none() && self.objects[i].mesh.num_faces() > 0)
            .map(|i| Surface::new(&self.objects[i].mesh));
        let h = hair_cards::cards_from_curves(&hair.curves, surface.as_ref(), &o).map_err(|e| match e {
            CardsError::BadOption(m) => {
                let field = ["cards", "max_segments", "atlas_grid", "min_width", "max_width"]
                    .into_iter()
                    .find(|f| m.starts_with(f))
                    .unwrap_or("cards");
                CommandError::invalid_with(field, m, format!("cards 1..={MAX_CARDS}, not increasing; max_segments 1..={MAX_SEGMENTS}; atlas_grid 1..=4096"), "")
            }
            CardsError::BadInput(m) => CommandError::OpFailed { op: op.into(), reason: m },
        })?;
        // Names: `<base>_lod<k>`, made unique together.
        let names: Vec<String> = {
            let mut k = 0usize;
            loop {
                let stem = if k == 0 {
                    base.clone()
                } else {
                    format!("{base}.{k}")
                };
                let ns: Vec<String> = (0..h.lods.len())
                    .map(|l| format!("{stem}_lod{l}"))
                    .collect();
                if ns.iter().all(|n| self.find(n).is_none()) {
                    break ns;
                }
                k += 1;
            }
        };
        // Baked textures: three images and one material for every level.
        let mut material: Option<(usize, Vec<String>)> = None;
        if let Some(plan) = &plan {
            let curves = &hair.curves;
            let s = StrandsRef {
                offsets: &curves.offsets,
                positions: &curves.positions,
                radius: &curves.width,
                root_normals: &[],
            };
            let colors: Vec<[f32; 3]> = (0..curves.len()).map(|i| curves.color_of(i)).collect();
            let tex = bake::bake(s, &colors, &h, o.atlas_grid, &plan.opts);
            let (w, hh) = (tex.width, tex.height);
            let flow_rgb: Vec<u8> = tex.flow.iter().flat_map(|f| [f[0], f[1], 255]).collect();
            let files = [
                ("color", png(w, hh, png_encode::PngColor::Rgba, tex.base_color_rgba().as_flattened())?),
                ("flow", png(w, hh, png_encode::PngColor::Rgb, &flow_rgb)?),
                ("data", png(w, hh, png_encode::PngColor::Rgba, tex.data_rgba().as_flattened())?),
            ];
            let bytes: usize = files.iter().map(|f| f.1.len()).sum();
            if self.images.len() + files.len() > MAX_IMAGES
                || files.iter().any(|f| f.1.len() > MAX_IMAGE_BYTES)
                || self.total_image_bytes() + bytes > MAX_TOTAL_IMAGE_BYTES
            {
                return Err(CommandError::OpFailed {
                    op: op.into(),
                    reason: format!(
                        "the baked images would exceed the session's image limits ({MAX_IMAGES} images, {} MB in all); use a smaller bake.size",
                        MAX_TOTAL_IMAGE_BYTES >> 20
                    ),
                });
            }
            let mut image_names = Vec::new();
            for (suffix, bytes) in files {
                let n = self.unique_image_name(&format!("{base}_{suffix}"));
                self.images.push(SessionImage {
                    name: n.clone(),
                    image: gltf::Image::embedded(&n, bytes),
                    width: w,
                    height: hh,
                });
                image_names.push(n);
            }
            let slot = |image: &String| TextureSlot {
                image: image.clone(),
                ..Default::default()
            };
            self.materials_snapshot(tx);
            let mi = self.intern_material(MaterialInfo {
                name: base.clone(),
                index: self.materials.len(),
                color: [1.0; 4],
                metallic: 0.0,
                roughness: 0.6,
                base_color_texture: Some(slot(&image_names[0])),
                anisotropy_texture: Some(slot(&image_names[1])),
                alpha_mode: Some(if plan.cutoff.is_some() { AlphaModeArg::Mask } else { AlphaModeArg::Blend }),
                alpha_cutoff: plan.cutoff,
                double_sided: true,
                ..Default::default()
            });
            material = Some((mi, image_names));
        }
        for (lod, n) in h.lods.iter().zip(&names) {
            let mut mesh = lod.to_mesh();
            if let Some((mi, _)) = &material {
                let nf = mesh.face_slots();
                let _ = mesh.set_attr(AttrDomain::Face, MATERIAL, AttrData::I32(vec![*mi as i32; nf]));
            }
            self.insert_object(tx, n.clone(), mesh, None);
        }
        let first = self.objects.len() - h.lods.len();
        let mut res = self.base_result(op, first);
        res.created_objects = names.clone();
        res.changed_objects = names.clone();
        res.hair_cards = Some(HairCardsInfo {
            strands: h.report.strands - h.report.skipped,
            skipped: h.report.skipped,
            objects: names,
            cards: h.report.cards.clone(),
            triangles: h.report.triangles.clone(),
            atlas_grid: o.atlas_grid,
            material: material.as_ref().map(|(mi, _)| self.materials[*mi].name.clone()),
            images: material.map(|m| m.1).unwrap_or_default(),
        });
        if h.report.skipped == h.report.strands {
            res.warnings.push(
                "no usable strands (all have fewer than 2 points or zero length): the card objects are empty".into(),
            );
        } else if h.report.skipped > 0 {
            res.warnings.push(format!(
                "{} strands skipped (fewer than 2 points or zero length)",
                h.report.skipped
            ));
        }
        Ok(res)
    }
}
