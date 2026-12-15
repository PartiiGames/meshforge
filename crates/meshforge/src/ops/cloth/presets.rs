//! Fabric presets for [`ClothOptions`]: Blender's cloth presets (Cotton,
//! Silk, Denim, Leather, Rubber) and a wool between Cotton and Denim, each
//! the measured equivalent of the Blender material in our units.
//!
//! Blender was used only as a black box (public Python API, Blender 5.0.1):
//! `bench-blender/cloth_presets.py` applies each preset and reads its
//! settings back, `cantilever.py` measures its bending, `membrane.py` its
//! stretch, shear and air damping. The calibration and the tables proving
//! it are in bench-blender/README.md, "Cloth presets".
//!
//! Blender's stiffness and damping act per vertex: its cloth's shape and
//! motion depend on stiffness over vertex mass, at its mesh's edge length.
//! The presets are therefore stated at a reference edge length of 1 cm,
//! and our mass per area is Blender's vertex mass x 0.5 kg/m² per kg (the
//! conversion the benchmark already uses: Blender's default 0.3 kg vertex
//! against our cotton's 0.15 kg/m²), so heavier Blender presets are heavier
//! here too. Stiffness over weight is then Blender's:
//!
//! - `bend`: from Blender's cantilever (bending length `c`) at light test
//!   masses, `B = ρ·|g|·c³` divided by our strip's measured bending factor
//!   (about 4.2: our quad strip bends that much stiffer than its nominal
//!   `bend` under Peirce's formula), then matched to within 3° of tip angle.
//! - `shear`, `stretch`: matched to Blender's in-plane shear drop and
//!   hanging-strip strain at the default 32 substeps (both stiffen with
//!   more substeps). At the defaults our strain on the 30 cm test strip
//!   stops falling once `stretch` passes about 20000: 0.259 % for cotton,
//!   0.263 % for wool, 0.226 % for leather (its floor is lower: 0.231 %
//!   even at `shear` 766, 0.226 % at its 5000). Their Blender strains are
//!   lower still (0.215 %, 0.236 %, 0.054 %), so they stay at that floor.
//! - `damping`: Blender's free-fall speed decays at `0.24·air/m` per second
//!   (air damping 1 in every preset), which is ours exactly.

use super::ClothOptions;

/// A fabric: mass per area and stiffness in the units of [`ClothOptions`].
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct FabricPreset {
    /// The preset's name (`cotton`, ...).
    pub name: &'static str,
    /// Mass per area (kg/m²).
    pub density: f32,
    /// Membrane stretch stiffness (N/m).
    pub stretch: f32,
    /// Shear stiffness (N/m).
    pub shear: f32,
    /// Bending stiffness (N·m).
    pub bend: f32,
    /// Velocity damping (1/s).
    pub damping: f32,
}

impl FabricPreset {
    /// Sets density, stretch, shear, bend and damping on `o`.
    pub fn apply(&self, o: &mut ClothOptions) {
        o.density = self.density;
        o.stretch = self.stretch;
        o.shear = self.shear;
        o.bend = self.bend;
        o.damping = self.damping;
    }

    /// [`ClothOptions::default`] with this fabric.
    pub fn options(&self) -> ClothOptions {
        let mut o = ClothOptions::default();
        self.apply(&mut o);
        o
    }
}

/// Blender's Cotton (mass 0.3, tension 15, shear 15, bending 0.5, quality 5).
pub const COTTON: FabricPreset = FabricPreset {
    name: "cotton",
    density: 0.15,
    stretch: 20000.0,
    shear: 86.9,
    bend: 1.22e-08,
    damping: 0.804,
};

/// Blender's Silk (mass 0.15, tension 5, shear 5, bending 0.05, no spring
/// damping). Its bending is from the bending law of the other presets
/// (Blender's silk strip never comes to rest in the cantilever).
pub const SILK: FabricPreset = FabricPreset {
    name: "silk",
    density: 0.075,
    stretch: 170.0,
    shear: 27.5,
    bend: 1.22e-09,
    damping: 1.604,
};

/// Blender's Denim (mass 1, tension 40, shear 40, bending 10, quality 12).
pub const DENIM: FabricPreset = FabricPreset {
    name: "denim",
    density: 0.5,
    stretch: 20000.0,
    shear: 223.5,
    bend: 3.09e-07,
    damping: 0.262,
};

/// Blender's Leather (mass 0.4, tension 80, shear 80, bending 150, quality
/// 15). Stiffer in stretch and shear than the default 32 substeps resolve:
/// at them it stretches and shears more than Blender's (README).
pub const LEATHER: FabricPreset = FabricPreset {
    name: "leather",
    density: 0.2,
    stretch: 20000.0,
    shear: 5000.0,
    bend: 4.73e-06,
    damping: 0.602,
};

/// Blender's Rubber (mass 3, tension 15, shear 15, bending 25, quality 7).
pub const RUBBER: FabricPreset = FabricPreset {
    name: "rubber",
    density: 1.5,
    stretch: 177.0,
    shear: 78.8,
    bend: 7.43e-07,
    damping: 0.082,
};

/// Wool: Blender has no wool preset; this is the Blender material with
/// each setting the geometric mean of Cotton's and Denim's (mass 0.55,
/// tension 25, shear 25, bending 2.2, spring damping 11, quality 8;
/// `bench-blender/cloth_presets.py`), a medium fabric between the two, not
/// a measured wool cloth.
pub const WOOL: FabricPreset = FabricPreset {
    name: "wool",
    density: 0.275,
    stretch: 20000.0,
    shear: 143.8,
    bend: 6.66e-08,
    damping: 0.439,
};

/// Every calibrated preset.
pub const FABRIC_PRESETS: [FabricPreset; 6] = [COTTON, SILK, DENIM, LEATHER, RUBBER, WOOL];

/// Cotton twill of a cap crown (about 250 g/m²): not a Blender preset but
/// published fabric data (Kawabata KES-F ranges for medium cotton twills:
/// bending rigidity 0.1-0.3 gf·cm²/cm, about 1-3e-5 N·m; shear rigidity
/// 1-3 gf/cm/°, about 60-170 N/m), with shape matching
/// ([`shape_stiffness_of`]) so a crown does not ripple.
pub const TWILL: FabricPreset = FabricPreset {
    name: "twill",
    density: 0.25,
    stretch: 20000.0,
    shear: 150.0,
    bend: 2e-5,
    damping: 1.0,
};

/// Twill fused to an interfacing or buckram (a structured cap's front
/// panels): about 20x the bending and 10x the shear of [`TWILL`], 3x its
/// stretch stiffness, heavier.
pub const TWILL_STRUCTURED: FabricPreset = FabricPreset {
    name: "twill_structured",
    density: 0.4,
    stretch: 60000.0,
    shear: 1500.0,
    bend: 4e-4,
    damping: 1.0,
};

/// Stiffened wool hat felt, as a thin isotropic plate (a non-woven):
/// thickness `t` = 1.1 mm, Young's modulus `E` = 27 MPa, Poisson's ratio
/// 0.3, about 400 kg/m³ (0.45 kg/m²). Stretch `E·t` = 30000 N/m, shear
/// `E·t / (2 (1 + ν))` = 11500 N/m, bending `E·t³ / 12` = 3e-3 N·m.
pub const FELT: FabricPreset = FabricPreset {
    name: "felt",
    density: 0.45,
    stretch: 30000.0,
    shear: 11500.0,
    bend: 3e-3,
    damping: 1.0,
};

/// The stiff fabrics for hats and caps (not Blender presets; see each).
pub const SHAPE_PRESETS: [FabricPreset; 3] = [TWILL, TWILL_STRUCTURED, FELT];

/// The shape-matching stiffness (1/s², `ClothOptions::shape_stiffness`)
/// a stiff fabric is meant to be simulated with, if `name` is one.
pub fn shape_stiffness_of(name: &str) -> Option<f32> {
    match name {
        "twill" => Some(3e4),
        "twill_structured" => Some(1e5),
        "felt" => Some(1e5),
        _ => None,
    }
}

/// The preset called `name` (calibrated or stiff), if any.
pub fn fabric_preset(name: &str) -> Option<FabricPreset> {
    FABRIC_PRESETS.iter().chain(&SHAPE_PRESETS).copied().find(|p| p.name == name)
}

#[cfg(test)]
#[path = "presets_tests.rs"]
mod tests;
