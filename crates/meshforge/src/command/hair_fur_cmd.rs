//! `hair_fur`: fur on a mesh as shells and fins
//! ([`crate::hair_cards::fur`]), with generated fur textures and one
//! alpha-tested material per shell layer.

use super::texture_cmd::{
    AlphaModeArg, SessionImage, TextureSlot, MAX_IMAGES, MAX_IMAGE_BYTES, MAX_TOTAL_IMAGE_BYTES,
};
use super::types::*;
use super::{Saved, Session};
use crate::attr::{AttrData, AttrDomain, MATERIAL};
use crate::hair_cards::fur::{self, FurOptions};
use crate::io::{gltf, png_encode};
use crate::Mesh;

/// Most shell layers.
pub(super) const MAX_LAYERS: u32 = 64;
/// Shell texture side limits (pixels).
const TEX_MIN: u32 = 16;
const TEX_MAX: u32 = 2048;

/// Upper bound on the faces `hair_fur` makes on `m`: every layer is the
/// triangulated surface; fins at most two triangles per edge of the
/// triangulation (the mesh's edges plus one diagonal per extra triangle).
pub(super) fn predict_faces(m: &Mesh, layers: Option<u32>, fins: Option<bool>) -> u64 {
    let faces = m.num_faces() as u64;
    let tris: u64 = m
        .faces()
        .map(|f| (m.face_degree(f) as u64).saturating_sub(2))
        .sum();
    let layers = layers.unwrap_or(16).clamp(1, MAX_LAYERS) as u64;
    let fin_tris = if fins.unwrap_or(true) {
        2 * (m.num_edges() as u64 + tris.saturating_sub(faces))
    } else {
        0
    };
    layers.saturating_mul(tris).saturating_add(fin_tris)
}

fn unit(field: &'static str, v: Option<f32>, def: f32) -> Result<f32, CommandError> {
    let v = v.unwrap_or(def);
    if v.is_finite() && (0.0..=1.0).contains(&v) {
        Ok(v)
    } else {
        Err(CommandError::invalid(field, format!("must be 0..=1, got {v}")))
    }
}

fn png(w: u32, h: u32, px: &[[u8; 4]]) -> Result<Vec<u8>, CommandError> {
    png_encode::encode(w, h, png_encode::PngColor::Rgba, px.as_flattened()).map_err(|e| {
        CommandError::OpFailed {
            op: "hair_fur".into(),
            reason: format!("PNG encoding failed: {}", e.0),
        }
    })
}

impl Session {
    #[inline(never)]
    pub(super) fn hair_fur_cmd(
        &mut self,
        tx: &mut Vec<Saved>,
        op: &str,
        cmd: Command,
    ) -> Result<CommandResult, CommandError> {
        let Command::HairFur {
            object,
            name,
            layers,
            length,
            gravity,
            uv_scale,
            fins,
            fin_min_angle_deg,
            texture,
        } = cmd
        else {
            unreachable!("hair_fur_cmd takes hair_fur");
        };
        let oi = self.require(&object)?;
        let mut o = FurOptions::default();
        if let Some(l) = layers {
            if !(1..=MAX_LAYERS).contains(&l) {
                return Err(CommandError::invalid_with(
                    "layers",
                    format!("must be 1..={MAX_LAYERS}, got {l}"),
                    "16",
                    "",
                ));
            }
            o.layers = l;
        }
        if let Some(v) = length {
            if !(v.is_finite() && v > 0.0 && super::in_coord_range(v)) {
                return Err(CommandError::invalid_with("length", format!("must be > 0, got {v}"), "0.02", ""));
            }
            o.length = v;
        }
        o.gravity = unit("gravity", gravity, o.gravity)?;
        if let Some(v) = uv_scale {
            if !(v.is_finite() && v > 0.0 && super::in_coord_range(v)) {
                return Err(CommandError::invalid("uv_scale", format!("must be > 0, got {v}")));
            }
            o.uv_scale = v;
        }
        if let Some(v) = fin_min_angle_deg {
            if !(v.is_finite() && (0.0..=180.0).contains(&v)) {
                return Err(CommandError::invalid("fin_min_angle_deg", format!("must be 0..=180, got {v}")));
            }
            o.fin_min_angle_deg = v;
        }
        let make_fins = fins.unwrap_or(true);
        let t = texture.unwrap_or_default();
        let size = t.size.unwrap_or(256);
        if !(TEX_MIN..=TEX_MAX).contains(&size) {
            return Err(CommandError::invalid_with(
                "texture.size",
                format!("must be {TEX_MIN}..={TEX_MAX}, got {size}"),
                "256",
                "",
            ));
        }
        let density = unit("texture.density", t.density, 0.5)?;
        let length_random = unit("texture.length_random", t.length_random, 0.3)?;
        let color = t.color.unwrap_or([0.35, 0.25, 0.15]);
        if !color.iter().all(|c| c.is_finite() && (0.0..=1.0).contains(c)) {
            return Err(CommandError::invalid("texture.color", format!("each channel must be 0..=1, got {color:?}")));
        }
        let seed = t.seed.unwrap_or(0);
        // Image limits before any work (uncompressed size bounds).
        let (fw, fh) = (size, (size / 2).max(TEX_MIN));
        let bound = |w: u32, h: u32| w as usize * h as usize * 4 + h as usize * 6 + 4096;
        let n_images = 1 + usize::from(make_fins);
        let total = bound(size, size) + if make_fins { bound(fw, fh) } else { 0 };
        if self.images.len() + n_images > MAX_IMAGES
            || bound(size, size) > MAX_IMAGE_BYTES
            || self.total_image_bytes() + total > MAX_TOTAL_IMAGE_BYTES
        {
            return Err(CommandError::OpFailed {
                op: op.into(),
                reason: format!(
                    "the fur textures would exceed the session's image limits ({MAX_IMAGES} images, {} MB each, {} MB in all); use a smaller texture.size",
                    MAX_IMAGE_BYTES >> 20,
                    MAX_TOTAL_IMAGE_BYTES >> 20
                ),
            });
        }
        let base = match name {
            Some(n) => {
                if n.trim().is_empty() {
                    return Err(CommandError::invalid("name", "must not be empty"));
                }
                n
            }
            None => format!("{object}_fur"),
        };
        let fail = |e: fur::FurError| CommandError::OpFailed {
            op: op.into(),
            reason: e.0,
        };
        let src = &self.objects[oi].mesh;
        let shells = fur::shells(src, &o).map_err(fail)?;
        let fin_set = if make_fins {
            Some(fur::fins(src, &o).map_err(fail)?)
        } else {
            None
        };
        // Shells: every layer in one mesh; fins: one mesh. Checked before
        // anything is added to the session.
        let mut mesh = shells.mesh();
        let want = shells.triangles.len() * shells.positions.len();
        let fin_mesh = fin_set.as_ref().map(|f| f.to_mesh());
        let fins_ok = match (&fin_set, &fin_mesh) {
            (Some(f), Some(m)) => m.num_faces() == f.triangles.len(),
            _ => true,
        };
        if mesh.num_faces() != want || !fins_ok {
            // The surface's triangles could not be made into a mesh (they
            // repeat or are degenerate): fail rather than leave empty or
            // partial objects.
            return Err(CommandError::OpFailed {
                op: op.into(),
                reason: format!(
                    "{object}'s faces could not be turned into fur geometry ({} of {want} shell triangles); clean the mesh (merge_by_distance, delete loose or degenerate faces) and retry",
                    mesh.num_faces()
                ),
            });
        }
        // Names: `<base>` and `<base>_fins`, made unique together.
        let (shell_name, fin_name) = {
            let mut k = 0usize;
            loop {
                let stem = if k == 0 { base.clone() } else { format!("{base}.{k}") };
                let f = format!("{stem}_fins");
                if self.find(&stem).is_none() && self.find(&f).is_none() {
                    break (stem, f);
                }
                k += 1;
            }
        };
        // Textures.
        let shell_png = png(size, size, &fur::shell_texture(size, density, length_random, color, seed))?;
        let fin_png = if make_fins {
            Some(png(fw, fh, &fur::fin_texture(fw, fh, (fw / 2).max(8), color, seed))?)
        } else {
            None
        };
        let mut image_names = Vec::new();
        for (suffix, bytes, w, h) in [
            ("shell", Some(shell_png), size, size),
            ("fin", fin_png, fw, fh),
        ] {
            let Some(bytes) = bytes else { continue };
            let n = self.unique_image_name(&format!("{shell_name}_{suffix}"));
            self.images.push(SessionImage {
                name: n.clone(),
                image: gltf::Image::embedded(&n, bytes),
                width: w,
                height: h,
            });
            image_names.push(n);
        }
        // Materials: one per layer (its own alpha cutoff), then the fins'.
        let slot = |image: &String| TextureSlot {
            image: image.clone(),
            ..Default::default()
        };
        self.materials_snapshot(tx);
        let mut layer_mats = Vec::with_capacity(shells.cutoffs.len());
        for (k, &c) in shells.cutoffs.iter().enumerate() {
            layer_mats.push(self.intern_material(MaterialInfo {
                name: format!("{shell_name}_layer{k}"),
                index: self.materials.len(),
                color: [1.0; 4],
                metallic: 0.0,
                roughness: 0.8,
                base_color_texture: Some(slot(&image_names[0])),
                alpha_mode: Some(AlphaModeArg::Mask),
                alpha_cutoff: Some(c),
                ..Default::default()
            }));
        }
        let fin_mat = fin_set.as_ref().map(|_| {
            self.intern_material(MaterialInfo {
                name: format!("{shell_name}_fins"),
                index: self.materials.len(),
                color: [1.0; 4],
                metallic: 0.0,
                roughness: 0.8,
                base_color_texture: Some(slot(&image_names[1])),
                alpha_mode: Some(AlphaModeArg::Mask),
                alpha_cutoff: Some(0.3),
                double_sided: true,
                ..Default::default()
            })
        });
        // Shells: each face on its layer's material.
        let mats: Vec<i32> = (0..mesh.face_slots())
            .map(|f| {
                let fid = crate::FaceId::new(f as u32);
                if !mesh.is_face_alive(fid) {
                    return 0;
                }
                let h = mesh.face_halfedges(fid).next().expect("a face has corners");
                layer_mats[shells.layer_of_vertex(mesh.from_vertex(h).index())] as i32
            })
            .collect();
        let _ = mesh.set_attr(AttrDomain::Face, MATERIAL, AttrData::I32(mats));
        let shell_tris = mesh.num_faces() as u32;
        let mut names = vec![shell_name.clone()];
        self.insert_object(tx, shell_name, mesh, None);
        let mut fin_tris = 0;
        if let (Some(mut m), Some(mi)) = (fin_mesh, fin_mat) {
            fin_tris = m.num_faces() as u32;
            let nf = m.face_slots();
            let _ = m.set_attr(AttrDomain::Face, MATERIAL, AttrData::I32(vec![mi as i32; nf]));
            self.insert_object(tx, fin_name.clone(), m, None);
            names.push(fin_name);
        }
        let first = self.objects.len() - names.len();
        let mut res = self.base_result(op, first);
        res.created_objects = names.clone();
        res.changed_objects = names.clone();
        if make_fins && fin_tris == 0 {
            res.warnings.push("no edge is sharper than fin_min_angle_deg: the fins object is empty".into());
        }
        let mut materials: Vec<String> = layer_mats.iter().map(|&i| self.materials[i].name.clone()).collect();
        if let Some(mi) = fin_mat {
            materials.push(self.materials[mi].name.clone());
        }
        res.hair_fur = Some(HairFurInfo {
            objects: names,
            layers: o.layers,
            cutoffs: shells.cutoffs,
            triangles: [shell_tris, fin_tris],
            materials,
            images: image_names,
        });
        Ok(res)
    }
}
