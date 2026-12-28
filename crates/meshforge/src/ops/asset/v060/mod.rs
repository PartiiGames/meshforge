//! The `asset` generators as they were in meshforge 0.6.0, for replaying the
//! session files it wrote: their later commands name faces, tags, parts and
//! face budgets of these meshes. Frozen: change nothing here.
//!
//! Kinds and parameters newer than 0.6.0 cannot be in such a file and are
//! refused or ignored.

mod build;
mod buildings;
mod containers;
mod furniture;
mod items;
mod nature;
mod outdoor;

use super::{
    check_common, err, AssetKind, AssetMaterial, AssetOutput, AssetParams, AssetShape, RoofStyle,
};
use crate::ops::ShapeError;
use build::Builder;

/// Default steps around round parts.
const DEF_SEGMENTS: u32 = 32;

/// The size to build: the given one, else the kind's default then.
fn size_of(kind: AssetKind, p: &AssetParams) -> [f32; 3] {
    p.size.unwrap_or(match kind {
        AssetKind::Chair => [0.45, 0.9, 0.5],
        AssetKind::Table => [1.6, 0.75, 0.9],
        AssetKind::Barrel => [0.6, 0.9, 0.6],
        AssetKind::Crate => [0.6, 0.6, 0.6],
        AssetKind::Fence => [3.0, 1.0, 0.08],
        AssetKind::LampPost => [0.5, 3.0, 0.5],
        AssetKind::PotionBottle => [0.1, 0.18, 0.1],
        AssetKind::Sword => [0.24, 1.0, 0.05],
        AssetKind::Axe => [0.3, 0.75, 0.05],
        AssetKind::Shield => [0.6, 0.6, 0.08],
        AssetKind::Stool => [0.36, 0.45, 0.36],
        AssetKind::Staircase => [1.0, 3.0, 3.6],
        AssetKind::Bridge => [4.0, 1.6, 1.4],
        AssetKind::Tree => [2.0, 4.0, 2.0],
        AssetKind::Rock => [1.0, 0.6, 0.8],
        // (The house has its own default.)
        _ => kind.default_size(),
    })
}

/// Builds an asset as meshforge 0.6.0 did.
pub(crate) fn asset(kind: AssetKind, p: &AssetParams) -> Result<AssetOutput, ShapeError> {
    check_common(kind, p)?;
    let mut b = Builder::default();
    match kind {
        AssetKind::Chair => furniture::chair(&mut b, p)?,
        AssetKind::Table => furniture::table(&mut b, p)?,
        AssetKind::Barrel => containers::barrel(&mut b, p)?,
        AssetKind::Crate => containers::crate_box(&mut b, p)?,
        AssetKind::House => buildings::house(&mut b, p)?,
        AssetKind::Fence => outdoor::fence(&mut b, p)?,
        AssetKind::LampPost => outdoor::lamp_post(&mut b, p)?,
        AssetKind::Staircase => outdoor::staircase(&mut b, p)?,
        AssetKind::Bridge => outdoor::bridge(&mut b, p)?,
        AssetKind::PotionBottle => items::potion_bottle(&mut b, p)?,
        AssetKind::Sword => items::sword(&mut b, p)?,
        AssetKind::Axe => items::axe(&mut b, p)?,
        AssetKind::Shield => items::shield(&mut b, p)?,
        AssetKind::Stool => furniture::stool(&mut b, p)?,
        AssetKind::Tree => nature::tree(&mut b, p)?,
        AssetKind::Rock => nature::rock(&mut b, p)?,
        _ => {
            return Err(err(
                "kind",
                format!("meshforge 0.6.0 had no {}", kind.name()),
                "a kind of meshforge 0.6.0",
                "",
            ))
        }
    }
    Ok(b.finish(p.rotate_deg, p.center))
}
