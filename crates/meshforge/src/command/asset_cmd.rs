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
        let mat_ids: Vec<i32> = out
            .materials
            .iter()
            .map(
                |m| match self.materials.iter().position(|x| x.name == m.name) {
                    Some(i) => i as i32,
                    None => {
                        self.materials.push(MaterialInfo {
                            name: m.name.to_string(),
                            index: self.materials.len(),
                            color: m.color,
                            metallic: m.metallic,
                            roughness: m.roughness,
                            emissive: m.emissive,
                            ..Default::default()
                        });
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
        Ok(res)
    }
}
