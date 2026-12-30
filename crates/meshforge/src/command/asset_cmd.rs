//! `asset`: a whole game prop from a few parameters (see [`crate::ops::asset`]).
//! The kernel's part tags become user face tags, its materials session
//! materials (an existing material of the same name is reused as it is, so
//! an agent can restyle `wood` once for every asset).

use super::types::{
    AssetKindArg, Command, CommandError, CommandResult, MaterialInfo, RoofArg, ShapeArg,
};
use super::texture_cmd::SessionImage;
#[cfg(feature = "texgen")]
use super::texture_cmd::{AlphaModeArg, TextureSlot};
use super::{tags, Saved, Session};
use crate::attr::{AttrData, AttrDomain, MATERIAL};
use crate::ops::{self, AssetKind, AssetMaterial, AssetParams, AssetShape, RoofStyle};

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
        far,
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
            solid_leaves: false,
            far: far.unwrap_or(false),
        },
    ))
}

impl Session {
    #[inline(never)]
    pub(super) fn asset_cmd(
        &mut self,
        tx: &mut Vec<Saved>,
        op: &str,
        cmd: &Command,
    ) -> Result<CommandResult, CommandError> {
        let Command::Asset { name, .. } = cmd else {
            unreachable!("asset_cmd takes an asset command")
        };
        let (kind, mut params) = params_of(cmd).expect("asset command");
        if self.as_060() {
            params.textured = false;
        }
        let mut warnings: Vec<String> = Vec::new();
        // Materials (and their images) this call adds; nothing is stored
        // before the asset is built.
        let mut new = NewMaterials::default();
        #[cfg(feature = "texgen")]
        if kind == AssetKind::Tree && !self.as_060() {
            // The crown's shape must suit the material it really gets: leaf
            // cards for the cut-out atlas, solid clumps for anything else.
            let wanted = params.textured;
            let i = self.asset_material(&ops::ASSET_LEAVES, wanted, &mut new);
            let cut = match i.checked_sub(self.materials.len()) {
                Some(k) => new.materials[k].alpha_mode.is_some(),
                None => self.is_leaf_atlas(&self.materials[i]),
            };
            params.textured = wanted || cut;
            params.solid_leaves = !cut;
            if i < self.materials.len() && cut != wanted {
                warnings.push(format!(
                    "asset: the session's material 'leaves' is reused, so the crown is {}; for the other look build the tree in a session without that material",
                    if cut {
                        "made of cut-out leaf cards"
                    } else {
                        "solid"
                    }
                ));
            }
        }
        let textured = params.textured && !matches!(cmd, Command::Asset { textures: Some(false), .. });
        let out = self.build_asset(kind, &params)?;
        let name = match name {
            Some(n) => {
                self.check_new_name(n)?;
                n.clone()
            }
            None => self.unique_name(kind.name()),
        };
        // Session materials: reuse by name, else add the asset's, in its
        // parts' order (a tree's `leaves` was looked up first).
        self.materials_snapshot(tx);
        for m in &out.materials {
            self.asset_material(m, textured, &mut new);
        }
        let order = |x: &MaterialInfo| out.materials.iter().position(|m| m.name == x.name);
        new.materials.sort_by_key(order);
        for (i, m) in new.materials.iter_mut().enumerate() {
            m.index = self.materials.len() + i;
        }
        let mat_ids: Vec<i32> = out
            .materials
            .iter()
            .map(|m| self.asset_material(m, textured, &mut new) as i32)
            .collect();
        self.materials.append(&mut new.materials);
        self.images.append(&mut new.images);
        warnings.append(&mut new.warnings);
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
        let at = self.objects.len() - 1;
        self.obj_mut(at).uv0_generated = true;
        let mut res = self.base_result(op, at);
        res.created_objects = vec![name.clone()];
        res.changed_objects = vec![name];
        res.new_tags = out.tags.iter().map(|t| t.to_string()).collect();
        res.warnings = out.warnings;
        res.warnings.append(&mut warnings);
        Ok(res)
    }
}

impl Session {
    /// The asset, as 0.6.0 or 0.7.0 built it while [`Session::as_060`] or
    /// [`Session::as_070`].
    pub(super) fn build_asset(
        &self,
        kind: AssetKind,
        p: &AssetParams,
    ) -> Result<ops::AssetOutput, ops::ShapeError> {
        #[cfg(feature = "replay-060")]
        if self.as_060() {
            return ops::asset::v060::asset(kind, p);
        }
        #[cfg(feature = "replay-060")]
        if self.as_070() {
            return ops::asset::asset_070(kind, p);
        }
        ops::asset(kind, p)
    }

    /// Whether a tree built now gets leaf cards: the session's `leaves`
    /// decides, else `textured`, which is what the call asks for (a session
    /// with no room for the atlas gets solid leaves all the same: fewer
    /// faces).
    pub(super) fn tree_gets_cards(&self, textured: bool) -> bool {
        #[cfg(feature = "texgen")]
        if let Some(m) = self.materials.iter().find(|m| m.name == ops::ASSET_LEAVES.name) {
            return self.is_leaf_atlas(m);
        }
        textured
    }
}

/// What an `asset` call adds to the session.
#[derive(Default)]
struct NewMaterials {
    materials: Vec<MaterialInfo>,
    images: Vec<SessionImage>,
    warnings: Vec<String>,
}

impl Session {
    /// Index of the material for `m`: the session's of that name, one of
    /// `new`, or one it adds to `new` (indexed after the session's).
    fn asset_material(&self, m: &AssetMaterial, textured: bool, new: &mut NewMaterials) -> usize {
        let mut all = self.materials.iter().chain(&new.materials);
        if let Some(i) = all.position(|x| x.name == m.name) {
            return i;
        }
        let index = self.materials.len() + new.materials.len();
        #[cfg_attr(not(feature = "texgen"), allow(unused_mut))]
        let mut info = MaterialInfo {
            name: m.name.to_string(),
            index,
            color: m.color,
            metallic: m.metallic,
            roughness: m.roughness,
            emissive: m.emissive,
            ..Default::default()
        };
        #[cfg(feature = "texgen")]
        if textured {
            if let Some(w) = self.asset_textures(&mut info, &mut new.images) {
                new.warnings.push(w);
            }
        }
        #[cfg(not(feature = "texgen"))]
        let _ = textured;
        new.materials.push(info);
        index
    }
}

/// The texture of an asset material: which preset at which size, how many
/// metres one tile covers (`u` along the grain of wood and bark), which maps
/// beside the base colour, and the bump strength.
#[cfg(feature = "texgen")]
struct Look {
    /// Preset, `foliage` for the leaf atlas, or `strata` for bedded rock.
    preset: &'static str,
    tile: [f32; 2],
    normal: Option<f32>,
    orm: bool,
    /// Factor on the material's colour (a lit texture reads paler than a
    /// flat colour).
    tint: f32,
}

#[cfg(feature = "texgen")]
fn look(material: &str, as_070: bool) -> Option<Look> {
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
        // (Since 0.8.0 steel is plain: its vertex colours show the grinding.)
        "steel" if as_070 => l("iron", [1.4, 0.7], None, true, 1.0),
        "stone" => l("rock", [0.9, 0.9], Some(0.6), false, 1.0),
        "rock" => l("strata", [0.8, 0.8], Some(0.8), false, 1.0),
        "brick" => l("masonry", [0.75, 0.6], Some(1.0), false, 0.9),
        "roof" => l("roof_tiles", [1.8, 1.8], Some(1.0), false, 0.62),
        "wall" => l("plaster", [2.0, 2.0], None, false, 1.0),
        "glass" => l("glass", [1.0, 1.0], None, false, 0.7),
        "leather" => l("leather", [0.12, 0.12], Some(0.4), false, 0.6),
        "cork" => l("plaster", [0.09, 0.09], None, false, 0.85),
        "canvas" | "canvas_red" => l("plaster", [0.6, 0.6], None, false, 0.9),
        "rope" => l("wood_grain", [0.1, 0.05], None, false, 0.8),
        "bark" => l("bark", [1.5, 0.34], Some(1.0), false, 0.6),
        "leaves" => l("foliage", [1.0, 1.0], None, false, 0.9),
        _ => None,
    }
}

/// Whether image `i` is the asset map `map` of `preset`.
#[cfg(feature = "texgen")]
fn is_map(i: &SessionImage, preset: &str, map: &str) -> bool {
    let png = i.image.data.as_ref();
    png.is_some_and(|d| crate::texture::is_prop_map(d, preset, map))
}

#[cfg(feature = "texgen")]
impl Session {
    /// Whether `m` still shows the leaf atlas, cut out: leaf cards suit it.
    fn is_leaf_atlas(&self, m: &MaterialInfo) -> bool {
        let Some(slot) = &m.base_color_texture else {
            return false;
        };
        let plain = TextureSlot {
            image: slot.image.clone(),
            ..Default::default()
        };
        m.alpha_mode == Some(AlphaModeArg::Mask)
            && *slot == plain
            && self
                .images
                .iter()
                .any(|i| i.name == slot.image && is_map(i, "foliage", "base_color"))
    }

    /// Gives a new asset material its texture maps, adding the images it
    /// needs to `added`. The base colour maps are neutral (their mean is
    /// [`crate::texture::NEUTRAL`] grey), so the material's colour still
    /// says what colour it is, two materials share one picture, and
    /// `set_material` recolours a textured prop. Images are named
    /// `asset_<preset>_<map>`; one that is there already is shared, unless
    /// it shows something else: then the new one is `asset_..._2` and so
    /// on. Materials without a texture stay flat, and so do all when the
    /// images would not fit the session (a warning says so).
    fn asset_textures(
        &self,
        m: &mut MaterialInfo,
        added: &mut Vec<SessionImage>,
    ) -> Option<String> {
        use super::texture_cmd::{MAX_IMAGES, MAX_TOTAL_IMAGE_BYTES};
        use crate::io::gltf;
        use crate::texture;
        let look = look(&m.name, self.as_070())?;
        let mut maps = vec!["base_color"];
        if look.normal.is_some() {
            maps.push("normal");
        }
        if look.orm {
            maps.push("orm");
        }
        // Per map: its image's name, and whether the image is there.
        let names: Vec<(String, bool)> = maps
            .iter()
            .map(|map| {
                let mut name = format!("asset_{}_{map}", look.preset);
                for k in 2.. {
                    let mut all = self.images.iter().chain(added.iter());
                    match all.find(|i| i.name == name) {
                        None => return (name, false),
                        Some(i) if is_map(i, look.preset, map) => return (name, true),
                        Some(_) => name = format!("asset_{}_{map}_{k}", look.preset),
                    }
                }
                unreachable!("the session's images are finite")
            })
            .collect();
        let name = |map: &str| {
            let k = maps.iter().position(|x| *x == map).expect("a map it has");
            names[k].0.clone()
        };
        if names.iter().any(|n| !n.1) {
            let made = match self.painted(
                || format!("asset {} {maps:?}", look.preset),
                || Ok(texture::prop_maps(look.preset, &maps)?.into_iter().map(|(m, w, h, png)| (m, w, h, png.into())).collect()),
            ) {
                Ok(x) => x,
                Err(texture::TexError(e)) => return Some(format!("asset: material '{}' stays flat: {}", m.name, e)),
            };
            let new: Vec<_> = made
                .into_iter()
                .filter(|(map, ..)| {
                    maps.iter().zip(&names).any(|(x, n)| x == map && !n.1)
                })
                .collect();
            let bytes: usize = new.iter().map(|(.., png)| png.len()).sum::<usize>()
                + added.iter().map(SessionImage::bytes).sum::<usize>();
            if self.images.len() + added.len() + new.len() > MAX_IMAGES
                || self.total_image_bytes() + bytes > MAX_TOTAL_IMAGE_BYTES
            {
                return Some(format!(
                    "asset: material '{}' stays flat: the session's image limits are reached",
                    m.name
                ));
            }
            for (map, width, height, png) in new {
                added.push(SessionImage {
                    name: name(map),
                    image: gltf::Image {
                        name: name(map),
                        mime_type: "image/png".into(),
                        data: Some(png),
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
            m.alpha_mode = Some(AlphaModeArg::Mask);
            m.alpha_cutoff = Some(0.4);
        }
        None
    }
}
