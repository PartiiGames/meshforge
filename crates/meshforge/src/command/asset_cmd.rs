//! `asset`: a whole game prop from a few parameters (see [`crate::ops::asset`]).
//! The kernel's part tags become user face tags, its materials session
//! materials (an existing material of the same name is reused as it is, so
//! an agent can restyle `wood` once for every asset).

use super::types::{
    AssetKindArg, Command, CommandError, CommandResult, MaterialInfo, RoofArg, ShapeArg,
};
use super::{tags, Saved, Session};
use crate::attr::{AttrData, AttrDomain, MATERIAL};
use crate::ops::{self, AssetKind, AssetParams, AssetShape, RoofStyle};

/// The kernel kind and parameters of an `asset` command (`None` for any
/// other command).
pub(super) fn params_of(cmd: &Command) -> Option<(AssetKind, AssetParams)> {
    let Command::Asset {
        kind,
        size,
        center,
        rotate_deg,
        segments,
        seat_height,
        back,
        arms,
        shape,
        apron,
        hoops,
        bulge,
        braces,
        floors,
        roof,
        door,
        windows,
        chimney,
        panels,
        pickets,
        fill,
        double,
        legs,
        rungs,
        steps,
        rails,
        arch,
        crowns,
        pieces,
        seed,
        open,
        textures,
        ..
    } = cmd
    else {
        return None;
    };
    let kind = match kind {
        AssetKindArg::Chair => AssetKind::Chair,
        AssetKindArg::Table => AssetKind::Table,
        AssetKindArg::Barrel => AssetKind::Barrel,
        AssetKindArg::Crate => AssetKind::Crate,
        AssetKindArg::House => AssetKind::House,
        AssetKindArg::Fence => AssetKind::Fence,
        AssetKindArg::LampPost => AssetKind::LampPost,
        AssetKindArg::PotionBottle => AssetKind::PotionBottle,
        AssetKindArg::Sword => AssetKind::Sword,
        AssetKindArg::Axe => AssetKind::Axe,
        AssetKindArg::Shield => AssetKind::Shield,
        AssetKindArg::Stool => AssetKind::Stool,
        AssetKindArg::Staircase => AssetKind::Staircase,
        AssetKindArg::Bridge => AssetKind::Bridge,
        AssetKindArg::Tree => AssetKind::Tree,
        AssetKindArg::Rock => AssetKind::Rock,
        AssetKindArg::TreasureChest => AssetKind::TreasureChest,
        AssetKindArg::Lantern => AssetKind::Lantern,
        AssetKindArg::Boat => AssetKind::Boat,
        AssetKindArg::MarketStall => AssetKind::MarketStall,
        AssetKindArg::Well => AssetKind::Well,
    };
    Some((
        kind,
        AssetParams {
            size: *size,
            center: center.unwrap_or([0.0; 3]),
            rotate_deg: rotate_deg.unwrap_or(0.0),
            segments: *segments,
            seat_height: *seat_height,
            back: *back,
            arms: *arms,
            shape: shape.map(|s| match s {
                ShapeArg::Rect => AssetShape::Rect,
                ShapeArg::Round => AssetShape::Round,
                ShapeArg::Heater => AssetShape::Heater,
                ShapeArg::Cone => AssetShape::Cone,
                ShapeArg::Palm => AssetShape::Palm,
            }),
            apron: *apron,
            hoops: *hoops,
            bulge: *bulge,
            braces: *braces,
            floors: *floors,
            roof: roof.map(|r| match r {
                RoofArg::Gable => RoofStyle::Gable,
                RoofArg::Hip => RoofStyle::Hip,
                RoofArg::Flat => RoofStyle::Flat,
            }),
            door: *door,
            windows: *windows,
            chimney: *chimney,
            panels: *panels,
            pickets: *pickets,
            fill: *fill,
            double: *double,
            legs: *legs,
            rungs: *rungs,
            steps: *steps,
            rails: *rails,
            arch: *arch,
            crowns: *crowns,
            pieces: *pieces,
            seed: *seed,
            open: *open,
            textured: cfg!(feature = "texgen") && textures.unwrap_or(true),
        },
    ))
}

impl Session {
    pub(super) fn asset_cmd(
        &mut self,
        tx: &mut Vec<Saved>,
        op: &str,
        cmd: &Command,
    ) -> Result<CommandResult, CommandError> {
        let Command::Asset { name, .. } = cmd else {
            unreachable!("asset_cmd takes an asset command")
        };
        let (kind, params) = params_of(cmd).expect("asset command");
        let out = ops::asset(kind, &params)?;
        let name = match name {
            Some(n) => {
                self.check_new_name(n)?;
                n.clone()
            }
            None => self.unique_name(kind.name()),
        };
        // Session materials: reuse by name, else add the asset's.
        self.materials_snapshot(tx);
        let mut warnings: Vec<String> = Vec::new();
        let mat_ids: Vec<i32> = out
            .materials
            .iter()
            .map(
                |m| match self.materials.iter().position(|x| x.name == m.name) {
                    Some(i) => i as i32,
                    None => {
                        #[cfg_attr(not(feature = "texgen"), allow(unused_mut))]
                        let mut info = MaterialInfo {
                            name: m.name.to_string(),
                            index: self.materials.len(),
                            color: m.color,
                            metallic: m.metallic,
                            roughness: m.roughness,
                            emissive: m.emissive,
                            ..Default::default()
                        };
                        #[cfg(feature = "texgen")]
                        if params.textured {
                            warnings.extend(self.asset_textures(&mut info));
                        }
                        self.materials.push(info);
                        (self.materials.len() - 1) as i32
                    }
                },
            )
            .collect();
        let mut mesh = out.mesh;
        let layer: Vec<i32> = out
            .face_material
            .iter()
            .map(|&k| mat_ids[k as usize])
            .collect();
        let _ = mesh.set_attr(AttrDomain::Face, MATERIAL, AttrData::I32(layer));
        for (i, t) in out.tags.iter().enumerate() {
            let faces: Vec<u32> = (0..out.face_tags.len() as u32)
                .filter(|&f| out.face_tags[f as usize] >> i & 1 == 1)
                .collect();
            tags::set(&mut mesh, &faces, t, true);
        }
        self.insert_object(tx, name.clone(), mesh, None);
        let new = self.objects.len() - 1;
        self.obj_mut(new).uv0_generated = true;
        let mut res = self.base_result(op, new);
        res.created_objects = vec![name.clone()];
        res.changed_objects = vec![name];
        res.new_tags = out.tags.iter().map(|t| t.to_string()).collect();
        res.warnings = out.warnings;
        res.warnings.append(&mut warnings);
        Ok(res)
    }
}

/// The texture of an asset material: which preset at which size, how many
/// metres one tile covers (`u` along the grain of wood and bark), which maps
/// beside the base colour, and the bump strength.
#[cfg(feature = "texgen")]
struct Look {
    /// Preset, or `foliage` for the leaf atlas.
    preset: &'static str,
    tile: [f32; 2],
    normal: Option<f32>,
    orm: bool,
    /// Factor on the material's colour (a lit texture reads paler than a
    /// flat colour).
    tint: f32,
}

#[cfg(feature = "texgen")]
fn look(material: &str) -> Option<Look> {
    let l = |preset, tile, normal, orm, tint| {
        Some(Look {
            preset,
            tile,
            normal,
            orm,
            tint,
        })
    };
    match material {
        "wood" | "wood_dark" => l("wood_grain", [1.2, 0.6], None, false, 0.85),
        "metal" => l("iron", [0.5, 0.5], None, true, 1.0),
        "steel" => l("iron", [1.4, 0.7], None, true, 1.0),
        "stone" => l("rock", [0.9, 0.9], Some(0.6), false, 1.0),
        "brick" => l("masonry", [0.75, 0.6], Some(1.0), false, 0.9),
        "roof" => l("roof_tiles", [1.8, 1.8], Some(1.0), false, 0.62),
        "wall" => l("plaster", [2.0, 2.0], None, false, 1.0),
        "glass" => l("glass", [1.0, 1.0], None, false, 0.7),
        "leather" => l("leather", [0.12, 0.12], Some(0.4), false, 0.6),
        "cork" => l("rock", [0.12, 0.12], None, false, 0.8),
        "canvas" | "canvas_red" => l("plaster", [0.6, 0.6], None, false, 0.9),
        "rope" => l("wood_grain", [0.1, 0.05], None, false, 0.8),
        "bark" => l("bark", [1.5, 0.34], Some(1.0), false, 0.6),
        "leaves" => l("foliage", [1.0, 1.0], None, false, 0.9),
        _ => None,
    }
}

#[cfg(feature = "texgen")]
impl Session {
    /// Gives a new asset material its texture maps. The base colour maps
    /// are neutral (their mean is [`crate::texture::NEUTRAL`] grey), so the
    /// material's colour still says what colour it is, two materials share
    /// one picture, and `set_material` recolours a textured prop. Images are
    /// named `asset_<preset>_<map>`; one that is there already is used as it
    /// is. Materials without a texture stay flat, and so do all when the
    /// images would not fit the session (a warning says so).
    fn asset_textures(&mut self, m: &mut MaterialInfo) -> Option<String> {
        use super::texture_cmd::{SessionImage, TextureSlot, MAX_IMAGES, MAX_TOTAL_IMAGE_BYTES};
        use crate::io::gltf;
        use crate::texture;
        let look = look(&m.name)?;
        let name = |map: &str| format!("asset_{}_{map}", look.preset);
        let mut maps = vec!["base_color"];
        if look.normal.is_some() {
            maps.push("normal");
        }
        if look.orm {
            maps.push("orm");
        }
        if maps.iter().any(|x| self.image_index(&name(x)).is_none()) {
            let made = match texture::prop_maps(look.preset, &maps) {
                Ok(x) => x,
                Err(e) => return Some(format!("asset: material '{}' stays flat: {}", m.name, e.0)),
            };
            let new: Vec<_> = made
                .into_iter()
                .filter(|(map, ..)| maps.contains(map) && self.image_index(&name(map)).is_none())
                .collect();
            let bytes: usize = new.iter().map(|(.., png)| png.len()).sum();
            if self.images.len() + new.len() > MAX_IMAGES
                || self.total_image_bytes() + bytes > MAX_TOTAL_IMAGE_BYTES
            {
                return Some(format!(
                    "asset: material '{}' stays flat: the session's image limits are reached",
                    m.name
                ));
            }
            for (map, width, height, png) in new {
                self.images.push(SessionImage {
                    name: name(map),
                    image: gltf::Image {
                        name: name(map),
                        mime_type: "image/png".into(),
                        data: Some(png.into()),
                        uri: None,
                    },
                    width,
                    height,
                });
            }
        }
        let atlas = look.preset == "foliage";
        let slot = |map: &str, strength: Option<f32>| {
            Some(TextureSlot {
                image: name(map),
                scale: (!atlas).then(|| look.tile.map(|t| 1.0 / t)),
                strength,
                ..Default::default()
            })
        };
        m.base_color_texture = slot("base_color", None);
        for c in &mut m.color[..3] {
            *c = (*c * look.tint / texture::NEUTRAL).min(1.0);
        }
        if let Some(s) = look.normal {
            m.normal_texture = slot("normal", (s != 1.0).then_some(s));
        }
        if look.orm {
            m.metallic_roughness_texture = slot("orm", None);
            // The map carries both, relative to these.
            m.metallic = 1.0;
            m.roughness = (m.roughness / 0.5).min(1.0);
        }
        if atlas {
            m.alpha_mode = Some(super::texture_cmd::AlphaModeArg::Mask);
            m.alpha_cutoff = Some(0.4);
        }
        None
    }
}
