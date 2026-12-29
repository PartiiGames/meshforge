//! Parametric game-asset generators: one call builds a whole prop (chair,
//! table, stool, barrel, crate, house, fence, lamp post, staircase, bridge,
//! potion bottle, sword, axe, shield, tree, rock, treasure chest, lantern,
//! boat, market stall, well) from a few validated
//! parameters.
//!
//! Every asset:
//!
//! * fills its `size` box exactly (`[width x, height y, depth z]`, metres)
//!   with its base centre at the origin, so it stands on `y = 0`, then is
//!   turned by `rotate_deg` about +Y and moved by `center`;
//! * is made of separate closed, outward-facing shells (one per part; parts
//!   may touch or overlap, they are never welded);
//! * carries a corner `uv0` layer in metres (box projection for flat parts,
//!   along the grain for wood, cylindrical for round ones: one UV unit =
//!   one metre, for tiling textures), computed before the final turn and
//!   move (the foliage of a `textured` tree maps to its own atlas);
//! * names its parts with tags (`seat`, `legs`, `roof`, ...) and its
//!   materials (`wood`, `metal`, ...), which the command layer turns into
//!   face tags and session materials;
//! * is deterministic: plain `f32` arithmetic in a fixed order and `libm`
//!   sines, no threads: the same bits on every platform.

mod build;
mod buildings;
mod containers;
mod furniture;
mod items;
mod nature;
mod outdoor;
mod props;
mod remade;
#[cfg(feature = "replay-060")]
pub(crate) mod v060;

use crate::mesh::Mesh;
use crate::ops::ShapeError;
pub(crate) use build::Builder;
#[cfg(all(feature = "command", feature = "texgen"))]
pub(crate) use nature::LEAVES;

/// What to build.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AssetKind {
    /// Dining chair: seat, four legs, optional backrest and arms.
    Chair,
    /// Dining table: top, four legs, optional apron rails.
    Table,
    /// Upright wooden barrel with a bulge and metal hoops.
    Barrel,
    /// Wooden crate: core box, edge frame, optional diagonal braces.
    Crate,
    /// House: walls, roof, door, windows, chimney.
    House,
    /// Fence: posts, two rails and pickets per panel.
    Fence,
    /// Street lamp: base, pole, glowing lamp, cap.
    LampPost,
    /// Potion bottle: glass bottle, liquid, cork.
    PotionBottle,
    /// Sword: blade, guard, grip, pommel.
    Sword,
    /// Axe: handle and a single or double head.
    Axe,
    /// Shield: board, boss, rim (round).
    Shield,
    /// Stool: seat, legs, rungs.
    Stool,
    /// Staircase: treads, stringers, posts and handrails.
    Staircase,
    /// Footbridge: planks, beams, posts, handrails, optional arch.
    Bridge,
    /// Seeded tree: leafy, pine or palm.
    Tree,
    /// Seeded rock or rock pile.
    Rock,
    /// Treasure chest with a hinged lid.
    TreasureChest,
    /// Hand lantern with a candle.
    Lantern,
    /// Clinker rowing boat with oars.
    Boat,
    /// Market stall with a striped awning.
    MarketStall,
    /// Stone well with a windlass and a roof.
    Well,
}

impl AssetKind {
    /// Every kind, in documentation order.
    pub const ALL: [AssetKind; 21] = [
        AssetKind::Chair,
        AssetKind::Table,
        AssetKind::Barrel,
        AssetKind::Crate,
        AssetKind::House,
        AssetKind::Fence,
        AssetKind::LampPost,
        AssetKind::PotionBottle,
        AssetKind::Sword,
        AssetKind::Axe,
        AssetKind::Shield,
        AssetKind::Stool,
        AssetKind::Staircase,
        AssetKind::Bridge,
        AssetKind::Tree,
        AssetKind::Rock,
        AssetKind::TreasureChest,
        AssetKind::Lantern,
        AssetKind::Boat,
        AssetKind::MarketStall,
        AssetKind::Well,
    ];

    /// The wire name.
    pub fn name(self) -> &'static str {
        match self {
            AssetKind::Chair => "chair",
            AssetKind::Table => "table",
            AssetKind::Barrel => "barrel",
            AssetKind::Crate => "crate",
            AssetKind::House => "house",
            AssetKind::Fence => "fence",
            AssetKind::LampPost => "lamp_post",
            AssetKind::PotionBottle => "potion_bottle",
            AssetKind::Sword => "sword",
            AssetKind::Axe => "axe",
            AssetKind::Shield => "shield",
            AssetKind::Stool => "stool",
            AssetKind::Staircase => "staircase",
            AssetKind::Bridge => "bridge",
            AssetKind::Tree => "tree",
            AssetKind::Rock => "rock",
            AssetKind::TreasureChest => "treasure_chest",
            AssetKind::Lantern => "lantern",
            AssetKind::Boat => "boat",
            AssetKind::MarketStall => "market_stall",
            AssetKind::Well => "well",
        }
    }

    /// The kind-specific parameters it takes (besides `size`, `center`,
    /// `rotate_deg`, `name`).
    pub fn fields(self) -> &'static [&'static str] {
        match self {
            AssetKind::Chair => &["seat_height", "back", "arms", "far"],
            AssetKind::Table => &["shape", "apron", "segments", "far"],
            AssetKind::Barrel => &["hoops", "bulge", "segments", "far"],
            AssetKind::Crate => &["braces", "far"],
            AssetKind::House => &["floors", "roof", "door", "windows", "chimney", "far"],
            AssetKind::Fence => &["panels", "pickets", "far"],
            AssetKind::LampPost => &["segments", "far"],
            AssetKind::Sword => &["segments"],
            AssetKind::PotionBottle => &["fill", "segments"],
            AssetKind::Axe => &["double"],
            AssetKind::Shield => &["shape", "segments", "far"],
            AssetKind::Stool => &["shape", "legs", "rungs", "segments", "far"],
            AssetKind::Staircase => &["steps", "rails", "far"],
            AssetKind::Bridge => &["rails", "arch", "far"],
            AssetKind::Tree => &["shape", "crowns", "seed", "far"],
            AssetKind::Rock => &["pieces", "seed"],
            AssetKind::TreasureChest => &["open", "far"],
            AssetKind::Lantern => &["far"],
            AssetKind::Boat => &[],
            AssetKind::MarketStall => &["seed", "far"],
            AssetKind::Well => &["segments", "seed", "far"],
        }
    }

    /// The default `size`; the house's height (`NAN`) follows from its
    /// floors and roof.
    pub fn default_size(self) -> [f32; 3] {
        match self {
            AssetKind::Chair => [0.45, 0.9, 0.5],
            AssetKind::Table => [1.6, 0.75, 0.9],
            AssetKind::Barrel => [0.6, 0.9, 0.6],
            AssetKind::Crate => [0.6, 0.6, 0.6],
            AssetKind::House => [6.0, f32::NAN, 5.0],
            AssetKind::Fence => [3.0, 1.0, 0.08],
            AssetKind::LampPost => [0.5, 3.0, 0.5],
            AssetKind::PotionBottle => [0.1, 0.18, 0.1],
            AssetKind::Sword => [0.24, 1.0, 0.05],
            AssetKind::Axe => [0.3, 0.75, 0.05],
            AssetKind::Shield => [0.6, 0.6, 0.08],
            AssetKind::Stool => [0.36, 0.45, 0.36],
            AssetKind::Staircase => [1.0, 3.0, 3.6],
            AssetKind::Bridge => [4.0, 1.6, 1.4],
            AssetKind::Tree => [3.4, 4.0, 3.4],
            AssetKind::Rock => [1.0, 0.6, 0.8],
            AssetKind::TreasureChest => [0.8, 0.55, 0.5],
            AssetKind::Lantern => [0.2, 0.36, 0.2],
            AssetKind::Boat => [1.3, 0.65, 3.2],
            AssetKind::MarketStall => [2.2, 2.3, 1.7],
            AssetKind::Well => [1.6, 2.2, 1.5],
        }
    }
}

/// Outline of a table top, a stool seat or a shield.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AssetShape {
    /// Rectangular (table default).
    Rect,
    /// Round, or oval when the two sizes differ (stool and shield default).
    Round,
    /// Shield only: flat top, sides curving to a point at the bottom.
    Heater,
    /// Tree only: a pine.
    Cone,
    /// Tree only: a palm.
    Palm,
}

/// House roof style.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum RoofStyle {
    /// Two slopes, ridge along x, gable walls on the sides (default).
    #[default]
    Gable,
    /// Four slopes.
    Hip,
    /// A flat slab.
    Flat,
}

/// Parameters of [`asset`]. `None` means the kind's default; giving a field
/// the kind does not take is an error.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct AssetParams {
    /// Overall size `[x, y, z]` in metres (default per kind).
    pub size: Option<[f32; 3]>,
    /// Where the base centre goes (default origin).
    pub center: [f32; 3],
    /// Turn about +Y in degrees (default 0).
    pub rotate_deg: f32,
    /// Steps around round parts (barrel, round table, stool, lamp post,
    /// potion bottle, sword, shield; default 32).
    pub segments: Option<u32>,
    /// Chair: top of the seat above the ground (default 0.5 x height).
    pub seat_height: Option<f32>,
    /// Chair: backrest (default true).
    pub back: Option<bool>,
    /// Chair: armrests (default false; needs the backrest).
    pub arms: Option<bool>,
    /// Table (rect, round; default rect), stool (rect, round; default
    /// round), shield (round, heater, rect; default round): outline; tree
    /// (round, cone, palm; default round): leafy, pine or palm.
    pub shape: Option<AssetShape>,
    /// Table: rails under a rectangular top (default true).
    pub apron: Option<bool>,
    /// Barrel: metal hoops, 0..=8 (default 4).
    pub hoops: Option<u32>,
    /// Barrel: middle radius over end radius minus 1, 0..=0.5 (default 0.15).
    pub bulge: Option<f32>,
    /// Crate: diagonal braces on the four sides (default true).
    pub braces: Option<bool>,
    /// House: storeys, 1..=4 (default 1).
    pub floors: Option<u32>,
    /// House: roof style (default gable).
    pub roof: Option<RoofStyle>,
    /// House: front door (default true).
    pub door: Option<bool>,
    /// House: windows per floor on the front and on the back, 0..=8
    /// (default 2).
    pub windows: Option<u32>,
    /// House: chimney (default true).
    pub chimney: Option<bool>,
    /// Fence: panels between posts, 1..=32 (default 3).
    pub panels: Option<u32>,
    /// Fence: pickets per panel, 0..=16 (default 4; 0: rails only).
    pub pickets: Option<u32>,
    /// Potion bottle: liquid level, 0 (empty) or 0.05..=1 of the body
    /// (default 0.7).
    pub fill: Option<f32>,
    /// Axe: a blade on both sides (default false).
    pub double: Option<bool>,
    /// Stool: legs, 3..=6 (default 3).
    pub legs: Option<u32>,
    /// Stool: rungs between the legs (default true).
    pub rungs: Option<bool>,
    /// Staircase: steps, 2..=64 (default: about 18 cm each).
    pub steps: Option<u32>,
    /// Staircase, bridge: handrails on both sides (default true).
    pub rails: Option<bool>,
    /// Bridge: how much the deck rises to the middle, 0..=0.8 of the deck
    /// height (default 0.4; 0 is flat).
    pub arch: Option<f32>,
    /// Tree: leaf clusters (round) or tiers (cone), 1..=8 (default 4); a
    /// palm has `3 + 2 crowns` fronds.
    pub crowns: Option<u32>,
    /// Rock: stones, 1..=6 (default 1).
    pub pieces: Option<u32>,
    /// Tree, rock, market stall, well: picks the variation (default 0);
    /// the same seed always builds the same mesh.
    pub seed: Option<u32>,
    /// Treasure chest: degrees the lid is turned open, 0..=110 (default 0;
    /// `size` is the closed chest's).
    pub open: Option<f32>,
    /// Build the version for a distance (default false): the same outline,
    /// size and colours from about a quarter of the triangles.
    /// The kinds that take it are built simply (flat boards, fewer steps
    /// around; small parts, and a material only they have, left out; of the
    /// trees only the palm); the others
    /// look right decimated.
    pub far: bool,
    /// Build for the textured look (default false): board tones and painted
    /// shading as vertex colours (`color0`), and tree foliage as leaf cards
    /// for the alpha-tested atlas of [`crate::texture::foliage`]. The
    /// `asset` command sets it unless `textures` is false.
    pub textured: bool,
    /// Tree, with `textured`: solid crowns and fronds instead of cut-out
    /// leaf cards, for a `leaves` material without that atlas (default
    /// false).
    pub solid_leaves: bool,
}

impl AssetParams {
    /// Names of the kind-specific fields that are set.
    fn given(&self) -> Vec<&'static str> {
        let mut v = Vec::new();
        let mut put = |set: bool, n: &'static str| {
            if set {
                v.push(n)
            }
        };
        put(self.segments.is_some(), "segments");
        put(self.seat_height.is_some(), "seat_height");
        put(self.back.is_some(), "back");
        put(self.arms.is_some(), "arms");
        put(self.shape.is_some(), "shape");
        put(self.apron.is_some(), "apron");
        put(self.hoops.is_some(), "hoops");
        put(self.bulge.is_some(), "bulge");
        put(self.braces.is_some(), "braces");
        put(self.floors.is_some(), "floors");
        put(self.roof.is_some(), "roof");
        put(self.door.is_some(), "door");
        put(self.windows.is_some(), "windows");
        put(self.chimney.is_some(), "chimney");
        put(self.panels.is_some(), "panels");
        put(self.pickets.is_some(), "pickets");
        put(self.fill.is_some(), "fill");
        put(self.double.is_some(), "double");
        put(self.legs.is_some(), "legs");
        put(self.rungs.is_some(), "rungs");
        put(self.steps.is_some(), "steps");
        put(self.rails.is_some(), "rails");
        put(self.arch.is_some(), "arch");
        put(self.crowns.is_some(), "crowns");
        put(self.pieces.is_some(), "pieces");
        put(self.seed.is_some(), "seed");
        put(self.open.is_some(), "open");
        put(self.far, "far");
        v
    }
}

/// A material an asset asks for (the command layer reuses a session
/// material of the same name, or makes this one).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct AssetMaterial {
    /// Name, e.g. `wood`.
    pub name: &'static str,
    /// Linear RGBA.
    pub color: [f32; 4],
    /// 0..=1.
    pub metallic: f32,
    /// 0..=1.
    pub roughness: f32,
    /// Linear emissive colour (a lamp's glow), if any.
    pub emissive: Option<[f32; 3]>,
}

/// A built asset.
#[derive(Clone, Debug)]
pub struct AssetOutput {
    /// The mesh: separate closed shells, `uv0` set, placed.
    pub mesh: Mesh,
    /// Part tag names; bit `i` of a [`AssetOutput::face_tags`] entry is
    /// `tags[i]`.
    pub tags: Vec<&'static str>,
    /// Per face (in face id order): its tags as bits.
    pub face_tags: Vec<u64>,
    /// Materials used.
    pub materials: Vec<AssetMaterial>,
    /// Per face: index into [`AssetOutput::materials`].
    pub face_material: Vec<u8>,
    /// Closed shells (parts).
    pub shells: usize,
    /// Notes (e.g. a window made narrower to fit).
    pub warnings: Vec<String>,
}

/// Default steps around round parts.
pub const DEF_SEGMENTS: u32 = 32;
/// Largest size component in metres.
pub const MAX_SIZE: f32 = 10_000.0;
/// Smallest size component in metres.
pub const MIN_SIZE: f32 = 0.01;
/// Largest ratio of the largest to the smallest size component (beyond it
/// thin features would round to zero-area faces).
pub const MAX_ASPECT: f32 = 1000.0;

pub(crate) fn err(
    field: &str,
    reason: impl Into<String>,
    expected: impl Into<String>,
    hint: impl Into<String>,
) -> ShapeError {
    ShapeError::new(field, reason, expected, hint)
}

/// Checks the kind-independent parameters and that only fields the kind
/// takes are set.
fn check_common(kind: AssetKind, p: &AssetParams) -> Result<(), ShapeError> {
    let takes = kind.fields();
    if let Some(f) = p.given().into_iter().find(|f| !takes.contains(f)) {
        return Err(err(
            f,
            format!("does not apply to kind {}", kind.name()),
            format!(
                "{} takes: size, center, rotate_deg, name{}{}",
                kind.name(),
                if takes.is_empty() { "" } else { ", " },
                takes.join(", ")
            ),
            format!("drop \"{f}\""),
        ));
    }
    if let Some(s) = p.size {
        for (i, &x) in s.iter().enumerate() {
            if !x.is_finite() || !(MIN_SIZE..=MAX_SIZE).contains(&x) {
                return Err(err(
                    &format!("size[{i}]"),
                    format!("must be {MIN_SIZE}..={MAX_SIZE} m, got {x}"),
                    "[width x, height y, depth z] in metres",
                    format!(
                        "e.g. \"size\":{}",
                        fmt3(
                            kind.default_size()
                                .map(|v| if v.is_nan() { 5.0 } else { v })
                        )
                    ),
                ));
            }
        }
        let (lo, hi) = (s[0].min(s[1]).min(s[2]), s[0].max(s[1]).max(s[2]));
        if hi > MAX_ASPECT * lo {
            return Err(err(
                "size",
                format!("largest / smallest is {:.0}, more than {MAX_ASPECT}", hi / lo),
                format!("sizes within a factor of {MAX_ASPECT} of each other"),
                "parts are proportional to the smallest size: make it larger, or build a long thin piece with create_primitive",
            ));
        }
    }
    for (i, &c) in p.center.iter().enumerate() {
        if !c.is_finite() || c.abs() > crate::MAX_COORDINATE * 0.5 {
            return Err(err(
                &format!("center[{i}]"),
                format!(
                    "must be finite and within ±{:e}, got {c}",
                    crate::MAX_COORDINATE * 0.5
                ),
                "[x, y, z] in metres",
                "where the base centre goes, e.g. [2,0,0]",
            ));
        }
    }
    if !p.rotate_deg.is_finite() || p.rotate_deg.abs() > 36_000.0 {
        return Err(err(
            "rotate_deg",
            format!("must be finite, |x| <= 36000, got {}", p.rotate_deg),
            "degrees about +Y",
            "e.g. 90",
        ));
    }
    if let Some(s) = p.segments {
        if !(6..=128).contains(&s) {
            return Err(err(
                "segments",
                format!("must be 6..=128, got {s}"),
                "int, 6 <= segments <= 128",
                "32 (the default) is smooth enough for a prop",
            ));
        }
    }
    Ok(())
}

pub(crate) fn fmt3(v: [f32; 3]) -> String {
    format!("[{},{},{}]", v[0], v[1], v[2])
}

/// The size to build: the given one, else the kind's default.
pub(crate) fn size_of(kind: AssetKind, p: &AssetParams) -> [f32; 3] {
    p.size.unwrap_or(match (kind, p.shape) {
        // A palm's crown is as wide as three quarters of its height.
        (AssetKind::Tree, Some(AssetShape::Palm)) => [3.0, 4.0, 3.0],
        (AssetKind::Tree, Some(AssetShape::Cone)) => [2.0, 4.0, 2.0],
        _ => kind.default_size(),
    })
}

/// Builds an asset.
pub fn asset(kind: AssetKind, p: &AssetParams) -> Result<AssetOutput, ShapeError> {
    build(kind, p, |b| {
        Some(match kind {
            AssetKind::Staircase => remade::staircase(b, p),
            AssetKind::Bridge => remade::bridge(b, p),
            AssetKind::PotionBottle => remade::potion_bottle(b, p),
            AssetKind::Sword => remade::sword(b, p),
            AssetKind::Axe => remade::axe(b, p),
            AssetKind::Rock => remade::rock(b, p),
            AssetKind::Lantern => remade::lantern(b, p),
            _ => return None,
        })
    })
}

/// [`asset`] with the looks of meshforge 0.7.0, for commands that 0.7.0 ran
/// (session files). Not part of the API.
#[doc(hidden)]
pub fn asset_070(kind: AssetKind, p: &AssetParams) -> Result<AssetOutput, ShapeError> {
    build(kind, p, |b| {
        Some(match kind {
            AssetKind::Staircase => outdoor::staircase(b, p),
            AssetKind::Bridge => outdoor::bridge(b, p),
            AssetKind::PotionBottle => items::potion_bottle(b, p),
            AssetKind::Sword => items::sword(b, p),
            AssetKind::Axe => items::axe(b, p),
            AssetKind::Rock => nature::rock(b, p),
            AssetKind::Lantern => props::lantern(b, p),
            _ => return None,
        })
    })
}

/// Builds `kind`: with `look`, if it has that kind, else the one look the kind
/// has always had.
fn build(
    kind: AssetKind,
    p: &AssetParams,
    look: impl Fn(&mut Builder) -> Option<Result<(), ShapeError>>,
) -> Result<AssetOutput, ShapeError> {
    check_common(kind, p)?;
    let mut b = Builder::default();
    let size = size_of(kind, p);
    // (`max` skips the house's open height.)
    let big = size[0].max(size[1]).max(size[2]);
    let far = p.center.iter().fold(0.0f32, |a, c| a.max(c.abs()));
    b.min_feature = 4e-6 * (big + far);
    // Three steps of f32 at the asset's place.
    b.min_half = 1.8e-7 * far;
    b.weld = 2.5e-6 * big + 6e-8 * far;
    b.bevel = 0.02 * size[0].min(size[2]).min(big / 4.0).max(0.02 * big);
    b.textured = p.textured;
    b.far = p.far;
    b.cards = p.textured && !p.solid_leaves;
    if let Some(r) = look(&mut b) {
        r?;
    } else {
        match kind {
            AssetKind::Chair => furniture::chair(&mut b, p)?,
            AssetKind::Table => furniture::table(&mut b, p)?,
            AssetKind::Barrel => containers::barrel(&mut b, p)?,
            AssetKind::Crate => containers::crate_box(&mut b, p)?,
            AssetKind::House => buildings::house(&mut b, p)?,
            AssetKind::Fence => outdoor::fence(&mut b, p)?,
            AssetKind::LampPost => outdoor::lamp_post(&mut b, p)?,
            AssetKind::Shield => items::shield(&mut b, p)?,
            AssetKind::Stool => furniture::stool(&mut b, p)?,
            AssetKind::Tree => nature::tree(&mut b, p)?,
            AssetKind::TreasureChest => containers::treasure_chest(&mut b, p)?,
            AssetKind::Boat => props::boat(&mut b, p)?,
            AssetKind::MarketStall => props::market_stall(&mut b, p)?,
            AssetKind::Well => props::well(&mut b, p)?,
            _ => unreachable!("both looks have the others"),
        }
    }
    // An open lid swings out of the closed chest's box.
    if p.open.unwrap_or(0.0) == 0.0 {
        b.keep_inside(size);
    }
    b.separate();
    Ok(b.finish(p.rotate_deg, p.center))
}

/// Faces [`asset`] would make (it builds the asset: every parameter is
/// bounded, so an asset has at most a few thousand faces). `None` when
/// the parameters are invalid.
pub fn predict_asset_faces(kind: AssetKind, p: &AssetParams) -> Option<u64> {
    asset(kind, p).ok().map(|o| o.mesh.num_faces() as u64)
}

#[cfg(test)]
mod tests;
#[cfg(test)]
mod tests_kinds;
