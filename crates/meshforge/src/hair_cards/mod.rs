//! Hair cards from strands (always built; no dependencies).
//!
//! Game engines draw hair mostly as textured cards: alpha-tested or blended
//! strips that each stand for a clump of strands. [`cards_from_strands`]
//! turns any set of strands (polylines, root first, as
//! `strands::Curves` stores them) into card strips at several levels of
//! detail:
//!
//! 1. **Clustering.** Each strand is resampled to [`FEATURE_SAMPLES`]
//!    points uniform in arc length; the strands are split top-down into a
//!    binary tree (always splitting the cluster with the largest squared
//!    error: 2-means seeded by its farthest pair, on at most 256 members,
//!    then every member assigned by the bisecting hyperplane). Big sets
//!    (over 8192 strands) grow the tree on an even stride of the strands and send the rest
//!    down its hyperplanes. Cutting the tree at `k` leaves gives `k`
//!    clumps; the levels of detail
//!    are cuts of the *same* tree, so a coarse card covers exactly the
//!    strands of the fine cards it replaces.
//! 2. **Strips.** A clump becomes one strip following its centreline (the
//!    mean of its strands at matching arc lengths, out to a high length
//!    percentile so long strands stay covered). Rows are placed where the
//!    centreline bends (Douglas-Peucker up to a per-level segment cap). The
//!    width axis starts flat on the surface at the root (across the strand
//!    and the root normal), is carried along the strand by parallel
//!    transport and leans towards the clump's own spread direction where
//!    the clump is clearly flat; the width at each row covers the clump's
//!    5..95 % spread plus the strand radius.
//! 3. **Atlas and shading.** Each card gets an atlas cell (`u` across the
//!    card, `v` from the root at the cell's top to the tip at its bottom),
//!    chosen by its width-to-length class so similar cards share a texture.
//!    Normals face away from the surface; tangents (glTF `TANGENT`, along
//!    `+u`) and the bitangent sign follow the glTF / MikkTSpace convention
//!    (bitangent toward decreasing `v`, image up), so the bitangent runs
//!    along the strand, tip to root: the axis anisotropic hair shaders use
//!    for the highlight.
//!
//! [`silhouette`] measures how well cards cover the strands they replace
//! (silhouette IoU over orthographic views), for the parity benchmark.
//!
//! Cards suit hair that clumps (scalp hair, manes, tails). Short fur that
//! does not clump is better served by [`fur`] (shells and fins): on the
//! bench's fur groom (70,000 strands 0.014-0.026 long on a creature) the
//! default cards reach silhouette IoU 0.854 with 30,426 triangles, shells
//! and fins at the `hair_fur` defaults 0.943 with 197,904; explicit
//! [`CardOptions::cards`] (one card per 12 strands) give 0.934 with 85,980
//! (bench-blender/README.md "Hair-card alpha"). Silhouette only: shells use
//! a tiling texture, not the groom's strands.
//!
//! Output depends only on the input and options, never on the thread
//! count. Units are scene units (metres for glTF), Y up.

pub mod bake;
mod build;
mod cluster;
pub mod fur;
pub mod silhouette;
pub mod synth;
#[cfg(test)]
mod tests;

pub use build::cards_from_strands;

use crate::attr::{AttrDomain, AttrKind, NORMAL, TANGENT, UV0};
use crate::math::{Point3, Vec3};
use crate::mesh::Mesh;
use std::fmt;

/// Points per strand used for clustering.
pub const FEATURE_SAMPLES: usize = 6;

/// Most levels of detail one call may build.
pub const MAX_LODS: usize = 8;

/// Most cards per level.
pub const MAX_CARDS: u32 = 1 << 20;

/// Most segments per card.
pub const MAX_SEGMENTS: u32 = 64;

/// Strand radius used when none is given (scene units).
pub const DEFAULT_RADIUS: f32 = crate::strands::DEFAULT_WIDTH[0];

/// Strands to make cards from, borrowed in the flat layout of
/// `strands::Curves`.
#[derive(Clone, Copy, Debug)]
pub struct StrandsRef<'a> {
    /// Strand `i` is `positions[offsets[i] .. offsets[i + 1]]`, root first.
    pub offsets: &'a [u32],
    /// Every point of every strand.
    pub positions: &'a [Point3],
    /// Per strand `[root, tip]` radius; empty: [`DEFAULT_RADIUS`] at the
    /// root tapering to 0 at the tip.
    pub radius: &'a [[f32; 2]],
    /// Per strand surface normal at the root; empty: estimated (pointing
    /// away from the centre of all roots).
    pub root_normals: &'a [Vec3],
}

impl<'a> StrandsRef<'a> {
    /// Number of strands.
    pub fn len(&self) -> usize {
        self.offsets.len().saturating_sub(1)
    }

    /// True when there are no strands.
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    fn radius_of(&self, i: usize) -> [f32; 2] {
        match self.radius.get(i) {
            // Radii past MAX_COORDINATE are clamped (a card width built from
            // them must stay finite).
            Some(r) if r[0].is_finite() && r[1].is_finite() => [
                r[0].clamp(0.0, crate::MAX_COORDINATE),
                r[1].clamp(0.0, crate::MAX_COORDINATE),
            ],
            _ => [DEFAULT_RADIUS, 0.0],
        }
    }
}

/// Options of [`cards_from_strands`].
#[derive(Clone, Debug, PartialEq)]
pub struct CardOptions {
    /// Cards per level of detail, finest first (each at most the previous).
    /// Empty: automatic, three levels (`n / 25` capped at 2000, then a
    /// third and a ninth of that).
    pub cards: Vec<u32>,
    /// Most segments per card, per level (the last value repeats). Rows go
    /// where the clump bends; straight clumps use fewer.
    pub max_segments: Vec<u32>,
    /// Bend tolerance for row placement, as a fraction of card length, per
    /// level (the last value repeats).
    pub bend_tolerance: Vec<f32>,
    /// Atlas grid `[columns, rows]`: one cell per texture variant.
    pub atlas_grid: [u32; 2],
    /// Atlas rectangle `[u0, v0, u1, v1]` the grid fills (glTF UVs, v down).
    pub atlas_rect: [f32; 4],
    /// Narrowest card (scene units).
    pub min_width: f32,
    /// Widest card (scene units); 0: no limit.
    pub max_width: f32,
    /// Length percentile of a clump's strands its card reaches, 0..=1.
    pub length_percentile: f32,
}

impl Default for CardOptions {
    fn default() -> Self {
        CardOptions {
            cards: Vec::new(),
            max_segments: vec![10, 6, 4],
            bend_tolerance: vec![0.01, 0.025, 0.05],
            atlas_grid: [8, 2],
            atlas_rect: [0.0, 0.0, 1.0, 1.0],
            min_width: 0.002,
            max_width: 0.0,
            length_percentile: 0.9,
        }
    }
}

/// Why cards could not be made.
#[derive(Clone, Debug, PartialEq)]
pub enum CardsError {
    /// The strand layout is invalid (offsets, counts, non-finite points).
    BadInput(String),
    /// An option is out of range.
    BadOption(String),
}

impl fmt::Display for CardsError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            CardsError::BadInput(s) => write!(f, "bad strands: {s}"),
            CardsError::BadOption(s) => write!(f, "bad option: {s}"),
        }
    }
}

impl std::error::Error for CardsError {}

/// One card strip: rows of two vertices (left, right) from root to tip.
#[derive(Clone, Debug, PartialEq)]
pub struct CardInfo {
    /// Strands it stands for.
    pub strands: u32,
    /// First vertex; vertices `first_vertex .. first_vertex + 2 * rows`.
    pub first_vertex: u32,
    /// Rows (segments + 1).
    pub rows: u32,
    /// Atlas cell (`row * columns + column`).
    pub cell: u32,
    /// Arc length of the centreline.
    pub length: f32,
    /// Widest row.
    pub max_width: f32,
}

/// A mesh of `tris`, and the index into `pos` of each of its vertices. The
/// builder keeps their order, but where the triangles around a vertex are
/// not one fan (they meet there only, or are wound differently) it adds
/// copies of the vertex at the end: values per vertex are to be read
/// through the second part.
pub(crate) fn soup_mesh(pos: &[Point3], tris: &[[u32; 3]]) -> (Mesh, impl Fn(usize) -> usize) {
    let idx = tris.as_flattened();
    let mut m = Mesh::from_triangles(pos, idx).unwrap_or_default();
    let mut origin = Vec::new();
    if m.vertex_slots() > pos.len() {
        if let Ok((copied, r)) = Mesh::from_triangles_with_report(pos, idx) {
            (m, origin) = (copied, r.vertex_origin);
        }
    }
    (m, move |v| origin.get(v).map_or(v, |&o| o as usize))
}

/// One level of detail.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct CardLod {
    /// Vertex positions.
    pub positions: Vec<Point3>,
    /// Vertex normals (away from the surface).
    pub normals: Vec<Vec3>,
    /// glTF tangents: `xyz` along `+u` (across the card), `w` the
    /// bitangent sign so that `cross(n, t) * w` runs tip to root (toward
    /// decreasing `v`, the glTF / MikkTSpace convention).
    pub tangents: Vec<[f32; 4]>,
    /// Atlas UVs.
    pub uvs: Vec<[f32; 2]>,
    /// Triangles (counter-clockwise seen from the normal side).
    pub triangles: Vec<[u32; 3]>,
    /// Cards, in vertex order.
    pub cards: Vec<CardInfo>,
    /// Card index of each input strand (`u32::MAX`: strand skipped).
    pub strand_card: Vec<u32>,
}

impl CardLod {
    /// The level as one mesh with `uv0`, corner normals and corner tangents.
    pub fn to_mesh(&self) -> Mesh {
        let (mut m, origin) = soup_mesh(&self.positions, &self.triangles);
        let order: Vec<(usize, usize)> = m
            .faces()
            .flat_map(|f| {
                m.face_halfedges(f)
                    .map(|h| (h.index(), origin(m.from_vertex(h).index())))
                    .collect::<Vec<_>>()
            })
            .collect();
        if let Some(layer) = m
            .add_attr(AttrDomain::Corner, UV0, AttrKind::Vec2)
            .as_vec2_mut()
        {
            for &(h, v) in &order {
                layer[h] = self.uvs[v];
            }
        }
        if let Some(layer) = m
            .add_attr(AttrDomain::Corner, NORMAL, AttrKind::Vec3)
            .as_vec3_mut()
        {
            for &(h, v) in &order {
                layer[h] = self.normals[v];
            }
        }
        if let Some(layer) = m
            .add_attr(AttrDomain::Corner, TANGENT, AttrKind::Vec4)
            .as_vec4_mut()
        {
            for &(h, v) in &order {
                layer[h] = self.tangents[v];
            }
        }
        m
    }

    /// Triangle count.
    pub fn triangle_count(&self) -> usize {
        self.triangles.len()
    }
}

/// Counts of one run.
#[derive(Clone, Debug, Default)]
pub struct CardsReport {
    /// Strands given.
    pub strands: u32,
    /// Strands skipped (fewer than 2 points or zero length).
    pub skipped: u32,
    /// Cards per level.
    pub cards: Vec<u32>,
    /// Triangles per level.
    pub triangles: Vec<u32>,
    /// Stage timings in ms (empty on wasm32-unknown-unknown).
    pub timings_ms: Vec<(&'static str, f32)>,
}

/// Result of [`cards_from_strands`].
#[derive(Clone, Debug, Default)]
pub struct HairCards {
    /// Levels of detail, finest first.
    pub lods: Vec<CardLod>,
    /// Counts.
    pub report: CardsReport,
}

/// [`cards_from_strands`] on a `strands::Curves` set. With `surface` (the
/// mesh the roots are attached to), root normals are the surface's smooth
/// normals at the roots; without it they are estimated.
pub fn cards_from_curves(
    curves: &crate::strands::Curves,
    surface: Option<&crate::strands::Surface>,
    opts: &CardOptions,
) -> Result<HairCards, CardsError> {
    let normals: Vec<Vec3> = match surface {
        Some(sf)
            if curves.roots.len() == curves.len()
                && curves.roots.iter().all(|r| sf.root_valid(r)) =>
        {
            curves.roots.iter().map(|r| sf.normal(r)).collect()
        }
        _ => Vec::new(),
    };
    cards_from_strands(
        StrandsRef {
            offsets: &curves.offsets,
            positions: &curves.positions,
            radius: &curves.width,
            root_normals: &normals,
        },
        opts,
    )
}
