//! Parametric game-asset generators: one call builds a whole prop (chair,
//! table, barrel, crate, house) from a few validated parameters.
//!
//! Every asset:
//!
//! * fills its `size` box exactly (`[width x, height y, depth z]`, metres)
//!   with its base centre at the origin, so it stands on `y = 0`, then is
//!   turned by `rotate_deg` about +Y and moved by `center`;
//! * is made of separate closed, outward-facing shells (one per part; parts
//!   may touch or overlap, they are never welded);
//! * carries a corner `uv0` layer in metres (box projection for flat parts,
//!   cylindrical for round ones: one UV unit = one metre, for tiling
//!   textures), computed before the final turn and move;
//! * names its parts with tags (`seat`, `legs`, `roof`, ...) and its
//!   materials (`wood`, `metal`, ...), which the command layer turns into
//!   face tags and session materials;
//! * is deterministic: plain `f32` arithmetic in a fixed order, no threads.

mod build;
mod buildings;
mod containers;
mod furniture;

use crate::mesh::Mesh;
use crate::ops::ShapeError;
pub(crate) use build::Builder;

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
}

impl AssetKind {
    /// Every kind, in documentation order.
    pub const ALL: [AssetKind; 5] = [
        AssetKind::Chair,
        AssetKind::Table,
        AssetKind::Barrel,
        AssetKind::Crate,
        AssetKind::House,
    ];

    /// The wire name.
    pub fn name(self) -> &'static str {
        match self {
            AssetKind::Chair => "chair",
            AssetKind::Table => "table",
            AssetKind::Barrel => "barrel",
            AssetKind::Crate => "crate",
            AssetKind::House => "house",
        }
    }

    /// The kind-specific parameters it takes (besides `size`, `center`,
    /// `rotate_deg`, `name`).
    pub fn fields(self) -> &'static [&'static str] {
        match self {
            AssetKind::Chair => &["seat_height", "back", "arms"],
            AssetKind::Table => &["shape", "apron", "segments"],
            AssetKind::Barrel => &["hoops", "bulge", "segments"],
            AssetKind::Crate => &["braces"],
            AssetKind::House => &["floors", "roof", "door", "windows", "chimney"],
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
        }
    }
}

/// Table top outline.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum TableShape {
    /// Rectangular (default).
    #[default]
    Rect,
    /// Round, or oval when width and depth differ.
    Round,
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
    /// Steps around round parts (barrel, round table; default 32).
    pub segments: Option<u32>,
    /// Chair: top of the seat above the ground (default 0.5 x height).
    pub seat_height: Option<f32>,
    /// Chair: backrest (default true).
    pub back: Option<bool>,
    /// Chair: armrests (default false; needs the backrest).
    pub arms: Option<bool>,
    /// Table: top outline (default rect).
    pub shape: Option<TableShape>,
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
    p.size.unwrap_or(kind.default_size())
}

/// Builds an asset.
pub fn asset(kind: AssetKind, p: &AssetParams) -> Result<AssetOutput, ShapeError> {
    check_common(kind, p)?;
    let mut b = Builder::default();
    match kind {
        AssetKind::Chair => furniture::chair(&mut b, p)?,
        AssetKind::Table => furniture::table(&mut b, p)?,
        AssetKind::Barrel => containers::barrel(&mut b, p)?,
        AssetKind::Crate => containers::crate_box(&mut b, p)?,
        AssetKind::House => buildings::house(&mut b, p)?,
    }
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
