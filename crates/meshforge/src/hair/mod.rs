//! Hair cards from guide strands (feature `hair`, off by default).
//!
//! [`cards_from_guides`] turns guide curves (per strand: root on a scalp
//! triangle, points, width, clump id) into game-ready card strips: one
//! tapered, twisted ribbon per clump or sub-clump, facing out from the scalp
//! near the root and blending to the view-independent outward direction
//! towards the tip, with atlas UVs (an alpha-strip layout inside a given
//! rectangle), re-rooted on the scalp, reduced to a per-tier triangle
//! budget (clump merging plus point cutting, deterministic), cleaned up
//! (groom-shell clamp, head push-out, scalp-gap fill cards) and bound to a
//! head bone plus optional `hair_{k}_{i}` chain bones.
//!
//! [`metrics`] judges any card mesh, ours or another tool's bake: scalp
//! coverage gaps, stray cards, card-card and card-head intersections, alpha
//! overdraw and physics stability (verlet chains with gravity and collision
//! over a scripted head clip). [`synth`] builds synthetic test grooms.
//!
//! Units are metres (glTF), Y up, the face towards +Z. Lengths in the
//! options are metres too; the reports state millimetres where they say so.

pub mod alpha;
mod band;
mod build;
mod cleanup;
pub mod fit;
pub(crate) mod geom;
pub mod json;
mod lod;
mod place;
pub mod metrics;
pub mod motion;
pub mod physics;
pub(crate) mod raster;
mod rig;
pub mod synth;

pub use build::cards_from_guides;
pub use metrics::{measure, HairMetrics, MetricsInput, MetricsOptions};
pub use raster::{clay_render, Frame, Layer, View};

use crate::attr::{AttrDomain, AttrKind, NORMAL, UV0};
use crate::math::Point3;
use crate::mesh::Mesh;
use crate::scene::Scene;
use crate::skin::{Influence, Skeleton, SkinWeights};

/// Where a strand starts: a scalp triangle and barycentric weights.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct StrandRoot {
    /// Triangle index into [`Scalp::triangles`].
    pub tri: u32,
    /// Barycentric weights of the triangle's corners (sum 1).
    pub bary: [f32; 3],
}

/// One guide strand.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Strand {
    /// Root on the scalp. `None`: the nearest scalp point to `points[0]`.
    pub root: Option<StrandRoot>,
    /// Points from root to tip (at least 2), metres.
    pub points: Vec<Point3>,
    /// Card width hint: one value for the whole strand or one per point.
    pub width: Vec<f32>,
    /// Clump id: strands of one clump share a card (or a few).
    pub clump: u32,
    /// Strand kind as the groom names it (`scalp`, `brow`, ...).
    pub kind: String,
}

impl Strand {
    /// Width at point `i` (the single value, or the per-point one).
    pub fn width_at(&self, i: usize) -> f32 {
        match self.width.len() {
            0 => 0.008,
            1 => self.width[0],
            n => self.width[i.min(n - 1)],
        }
    }

    /// Arc length.
    pub fn length(&self) -> f32 {
        self.points.windows(2).map(|w| geom::dist(w[0], w[1])).sum()
    }
}

/// Guide curves of one groom.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Guides {
    /// The strands.
    pub strands: Vec<Strand>,
}

/// The scalp: head skin triangles with the coverage hair should give each
/// vertex (1 = must be covered, 0 = bare skin such as the face).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Scalp {
    /// Vertex positions, metres.
    pub positions: Vec<Point3>,
    /// Triangles (counter-clockwise seen from outside).
    pub triangles: Vec<[u32; 3]>,
    /// Wanted coverage per vertex in [0, 1]; empty = all 1.
    pub coverage: Vec<f32>,
    /// Optional parting-band mask per vertex (1 = in the band), used by the
    /// coverage metric to report the parting separately.
    pub parting: Option<Vec<f32>>,
    /// Optional parting side per vertex (+1 or -1): strands and cards keep
    /// to their own side of the parting.
    pub side: Option<Vec<f32>>,
    /// Optional parting plane (the groom combs each side away from it).
    pub plane: Option<PartingPlane>,
}

/// A parting as a plane `x = x` (metres), applying in front of `from_z`
/// (towards the face, +Z).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PartingPlane {
    /// The plane's x.
    pub x: f32,
    /// The plane applies where z > `from_z`.
    pub from_z: f32,
}

impl Scalp {
    /// Coverage of vertex `v` (1 when no coverage was given).
    pub fn coverage_at(&self, v: usize) -> f32 {
        self.coverage.get(v).copied().unwrap_or(1.0)
    }
}

/// A plain triangle surface (the head used for push-out and intersections).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct TriSurface {
    /// Vertex positions.
    pub positions: Vec<Point3>,
    /// Triangles.
    pub triangles: Vec<[u32; 3]>,
}

/// Triangle budget tier.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Tier {
    /// About 2,000 cards and 25,000 triangles.
    Hero,
    /// Scalp share 0.13 of the 20,500-triangle game tier (2,665 triangles).
    Game,
    /// Scalp share 0.13 of the 10,000-triangle phone tier (1,300 triangles).
    Phone,
    /// Any budget.
    Custom {
        /// Triangle budget.
        triangles: u32,
        /// Card cap.
        max_cards: u32,
    },
}

impl Tier {
    /// Triangle budget of the tier.
    pub fn triangle_budget(self) -> u32 {
        match self {
            Tier::Hero => 25_000,
            Tier::Game => 2_665,
            Tier::Phone => 1_300,
            Tier::Custom { triangles, .. } => triangles,
        }
    }

    /// Card cap of the tier.
    pub fn max_cards(self) -> u32 {
        match self {
            Tier::Hero => 2_000,
            Tier::Game | Tier::Phone => u32::MAX,
            Tier::Custom { max_cards, .. } => max_cards,
        }
    }

    /// Widest card allowed (metres): low tiers merge more, so cards widen.
    pub fn max_card_width(self, base: f32) -> f32 {
        match self {
            Tier::Hero => base,
            Tier::Game => base * 1.8,
            Tier::Phone => base * 2.4,
            Tier::Custom { .. } => base * 1.8,
        }
    }

    /// Parses `hero`, `game`, `phone` or a number (custom triangle budget).
    pub fn parse(s: &str) -> Option<Tier> {
        match s.trim().to_ascii_lowercase().as_str() {
            "hero" => Some(Tier::Hero),
            "game" => Some(Tier::Game),
            "phone" => Some(Tier::Phone),
            n => n.parse::<u32>().ok().map(|t| Tier::Custom {
                triangles: t,
                max_cards: u32::MAX,
            }),
        }
    }

    /// Name for reports.
    pub fn name(self) -> String {
        match self {
            Tier::Hero => "hero".into(),
            Tier::Game => "game".into(),
            Tier::Phone => "phone".into(),
            Tier::Custom { triangles, .. } => format!("custom-{triangles}"),
        }
    }
}

/// Rigging of the cards.
#[derive(Clone, Debug, PartialEq)]
pub struct RigOptions {
    /// Head bone name (created when `skeleton` lacks it).
    pub head_bone: String,
    /// Cards no longer than this (metres) stay rigid to the head.
    pub rigid_length: f32,
    /// Chain count for long cards; 0 picks one from the card count (4..=12).
    pub chains: u32,
    /// Bones per chain (`hair_{k}_0` .. `hair_{k}_{joints-1}`).
    pub joints: u32,
    /// An existing skeleton (for example hlab's head rig). Its head bone and
    /// any `hair_{k}_{i}` chains are used as they are; otherwise a skeleton
    /// with `Root`, the head bone and generated chains is made.
    pub skeleton: Option<Skeleton>,
    /// Blend each vertex over its two nearest chains (by distance to the
    /// chain polylines) and linearly between joints, instead of one chain
    /// per card, then smoothed over nearby vertices of other cards:
    /// neighbouring cards then move together.
    pub blend_chains: bool,
    /// Radius (metres) of that smoothing over other cards' vertices.
    pub smooth_radius: f32,
    /// Smoothing passes (0: none).
    pub smooth_passes: u32,
    /// Smooth band and fill cards too (every row but the root), not only
    /// guide cards: cards lying on the scalp among moving ones then move
    /// with them instead of holding still under them.
    pub smooth_all_cards: bool,
    /// Average only over neighbours that are smoothed themselves (not over
    /// root rows and head-bound cards): hair lying over another lock's
    /// pinned roots then keeps moving with the hair around it.
    pub smooth_movers_only: bool,
    /// Blended binding: the arc length from the card root (metres) over
    /// which a vertex fades from the head to its chains (smoothstep), so
    /// roots stay on the scalp. 0: the chains take the root as well.
    pub root_pin: f32,
    /// Baby and fill cards follow the nearest guide card's weights.
    pub follow_lying: bool,
    /// Blended binding: chains mixed per vertex (the nearest k, less the
    /// next one's share, so weights stay continuous). 0 means 2.
    pub chain_k: u32,
    /// Blended binding: softening distance of the inverse-square chain
    /// weights (metres); larger is smoother across the groom. 0 means 0.01.
    pub chain_soft: f32,
    /// Blended binding: hair lying on the head holds to it. `[d0, d1,
    /// strength]`: within d0 (metres) of the head surface the chains' share
    /// is cut by `strength`, easing back to full by d1. Zero strength: off.
    pub skull_hold: [f32; 3],
    /// Blended binding: the head's share below each chain root is moved
    /// this many segments up the chain (0: the head holds half at the root).
    pub head_shift: f32,
    /// Blended binding: up to `[a0]` metres of arc from the root, a card
    /// takes its chains from its root (one mixture for the whole card),
    /// easing to each vertex's nearest chains by `[a1]`. `a1 = 0`: off.
    pub root_bind: [f32; 2],
    /// Crown hold `[full, free, strength]`, metres below the highest guide
    /// root: above `full` the head takes `strength` of the weight (1: the
    /// hair follows the head only), easing to free motion by `free`.
    /// `free <= full`: off.
    pub crown_hold: [f32; 3],
    /// Chain field width (metres): > 0 mixes the 8 nearest chains by
    /// exp(-(d/sigma)^2) instead of the k-nearest blend.
    pub chain_sigma: f32,
    /// With no hair chains in the skeleton, add chain bones of our own
    /// (else the cards stay on the head: a rig delivered into someone
    /// else's skeleton must not use bones that skeleton lacks).
    pub add_chains: bool,
}

impl Default for RigOptions {
    fn default() -> Self {
        RigOptions {
            head_bone: "mixamorig:Head".into(),
            rigid_length: 0.12,
            chains: 0,
            joints: 4,
            skeleton: None,
            blend_chains: false,
            smooth_radius: 0.02,
            smooth_passes: 3,
            smooth_all_cards: false,
            smooth_movers_only: false,
            root_pin: 0.0,
            follow_lying: false,
            chain_k: 0,
            chain_soft: 0.0,
            skull_hold: [0.0; 3],
            head_shift: 0.0,
            root_bind: [0.0; 2],
            crown_hold: [0.0; 3],
            chain_sigma: 0.0,
            add_chains: true,
        }
    }
}

/// What an atlas tile is drawn for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TileKind {
    /// Wide inner-layer cards.
    Dense,
    /// One clump.
    Clump,
    /// Thin clumps at the hairline.
    Edge,
    /// Flyaways.
    Fly,
    /// Short hairline cards.
    Hairline,
}

impl TileKind {
    /// Parses `dense`, `clump`, `edge`, `fly`, `baby`/`hairline`.
    pub fn parse(s: &str) -> Option<TileKind> {
        match s {
            "dense" => Some(TileKind::Dense),
            "clump" => Some(TileKind::Clump),
            "edge" => Some(TileKind::Edge),
            "fly" => Some(TileKind::Fly),
            "baby" | "hairline" => Some(TileKind::Hairline),
            _ => None,
        }
    }
}

/// One alpha tile of the hair atlas: cards of its kind map their width
/// across `rect` (u) and their length down it (v from the root edge).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct AtlasTile {
    /// What the tile is drawn for.
    pub kind: TileKind,
    /// `[u0, v0, u1, v1]`, glTF UVs (v down); v0 is the root edge.
    pub rect: [f32; 4],
    /// Card width the tile is drawn for (metres).
    pub width: f32,
    /// Card length the tile's full height stands for (metres).
    pub length: f32,
}

/// Re-authored scalp bands: the hairline and the parting.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct BandOptions {
    /// Overlapping short cards along the hairline (the scalp coverage's 0.5
    /// contour), combed with the local hair flow.
    pub hairline: bool,
    /// Overlapping short cards on both sides of the parting line, combed
    /// away from it (needs [`Scalp::plane`]).
    pub parting: bool,
    /// Keep every guide card on its own side of the parting.
    pub parting_guard: bool,
    /// Card spacing along the band (metres); 0 picks one from the tier.
    pub spacing: f32,
    /// Card length (metres); 0 picks one from the tier.
    pub length: f32,
    /// Rows per band card (at least 2); 0 picks them from the tier.
    pub rows: u32,
    /// Where band cards start on their atlas tile, as a share of the
    /// tile's length: a tile's root end is sparse (alpha), so short band
    /// cards drawn from it leave scalp showing through.
    pub uv_start: f32,
    /// Hairline card width as a multiple of the spacing; 0 means 2.
    pub width_factor: f32,
    /// Baby hair as about this many flat clumped cards lying on the scalp
    /// (the baby/hairline tile), rooted where the baby strands grow; the
    /// baby strands then get no cards of their own. 0: off.
    pub baby_cards: u32,
    /// Baby card width and length (metres).
    pub baby_size: [f32; 2],
}

impl Default for BandOptions {
    fn default() -> Self {
        BandOptions {
            hairline: false,
            parting: false,
            parting_guard: false,
            spacing: 0.0,
            length: 0.0,
            rows: 0,
            uv_start: 0.0,
            width_factor: 0.0,
            baby_cards: 0,
            baby_size: [0.015, 0.020],
        }
    }
}

/// Options of [`cards_from_guides`].
#[derive(Clone, Debug, PartialEq)]
pub struct CardOptions {
    /// Budget tier.
    pub tier: Tier,
    /// Atlas rectangle for the hair texture, `[u0, v0, u1, v1]` (glTF UVs, v down).
    pub atlas: [f32; 4],
    /// Alpha strips across the atlas rectangle (cards pick one by width).
    pub atlas_strips: u32,
    /// Widest card at hero tier (metres); lower tiers allow wider.
    pub max_card_width: f32,
    /// Narrowest card (metres).
    pub min_card_width: f32,
    /// Tip width as a fraction of the root width.
    pub tip_taper: f32,
    /// Twist from root to tip, degrees (sign alternates between cards).
    pub twist_deg: f32,
    /// How far the facing blends from the scalp normal towards the outward
    /// (view-independent) direction by the tip, 0..1.
    pub facing_blend: f32,
    /// Geometric tolerance for point cutting at full budget (metres).
    pub point_tolerance: f32,
    /// Groom shell: no card vertex more than this outside the guide
    /// envelope (metres).
    pub shell_offset: f32,
    /// Clearance kept above the head surface by the push-out (metres).
    pub head_clearance: f32,
    /// Add fill cards where wanted coverage is not met.
    pub fill_gaps: bool,
    /// Spacing of fill cards (metres).
    pub fill_spacing: f32,
    /// Most of the budget fill cards may take, 0..1.
    pub fill_budget: f32,
    /// Overrides the tier's triangle budget (keeping the tier's other
    /// choices, such as card widths and band spacing).
    pub triangles: Option<u32>,
    /// Overrides the tier's card cap.
    pub cards: Option<u32>,
    /// Tucks guide-card rows lying farther than this (metres) from every
    /// other card back towards the mass (0 = off; flyaway cards stay).
    pub tuck: f32,
    /// Head mesh for push-out (default: the scalp).
    pub head: Option<TriSurface>,
    /// Head centre for the outward facing (default: the head's box centre).
    pub head_center: Option<Point3>,
    /// Only strands of these kinds (empty: all).
    pub kinds: Vec<String>,
    /// Rigging.
    pub rig: RigOptions,
    /// Atlas tiles by kind (empty: `atlas_strips` equal strips of `atlas`).
    pub tiles: Vec<AtlasTile>,
    /// Widest `dense` (inner layer) card at hero tier (metres).
    pub dense_max_width: f32,
    /// Share of `fly` strands that get a card (0..1).
    pub fly_share: f32,
    /// Hairline and parting bands.
    pub band: BandOptions,
    /// Guide and fill cards start this share of their tile's length down
    /// it: a tile's root end is sparse (alpha), so card roots drawn from it
    /// leave scalp showing through. 0: from the tile's root.
    pub uv_root_skip: f32,
    /// Fill gaps seen along the view axes (front, back, sides, top) too,
    /// not only along the scalp normal.
    pub fill_views: bool,
    /// Gap sample spacing on the scalp (metres); 0: 4 samples per triangle.
    pub fill_sample: f32,
    /// Sinks the root row of every guide card this deep into the head
    /// (metres, from..to: each card gets a depth in the range), so no root
    /// line shows where the cards leave the scalp. 0: roots on the scalp.
    pub root_sink: [f32; 2],
    /// With `root_sink`: the root also moves back along the card's start
    /// by this many times its depth, so a sunk card keeps its angle off
    /// the scalp instead of standing up.
    pub root_sink_back: f32,
    /// Clump and dense strands shorter than this (metres) get no card.
    pub min_strand_length: f32,
    /// Card width as a multiple of the strand width for clump, edge and
    /// other non-dense, non-fly cards (the guides' width is the hair
    /// bundle's, the card spans the clump around it). Short strands get
    /// less: the scale times `clamp(0.45 + length / clump_width_length, 0.45, 1)`
    /// (the bake's short-hair clumps are ~2.8x, long ones ~4x).
    pub clump_width_scale: f32,
    /// See `clump_width_scale` (metres; 0: no length term).
    pub clump_width_length: f32,
    /// Budget merges never mix dense (inner layer) and outer cards, so the
    /// dense layer survives at low tiers.
    pub merge_by_layer: bool,
    /// Fill and baby cards take their direction from the clump and dense
    /// strands around them (the main flow), not from baby or fly strands.
    pub main_flow: bool,
    /// Preferred segments per card when the budget is short (0: from the
    /// budget). The bake's game cards have 3-4.
    pub seg_pref: u32,
    /// Most segments the head clearance may ask of one card (0: no cap):
    /// over it the card may cross the head near its root, as the bake's do.
    pub max_clear_segments: u32,
    /// Budget merges weigh direction too: merging units whose root-to-tip
    /// directions differ costs `1 + merge_turn * (1 - cos)` times more.
    pub merge_turn: f32,
    /// Share of `dense` strands that get a card (0..1; the bake keeps
    /// about half).
    pub dense_share: f32,
    /// Budget cuts keep an even spread of whole cards (widened a little)
    /// instead of merging neighbours into averaged ones.
    pub lod_subsample: bool,
    /// Keep every unit (one card per guide strand) while each can have at
    /// least `keep_units` segments, spreading the budget over them, instead
    /// of fewer cards with more segments (the bake's long hero cards have
    /// ~6). 0: off.
    pub keep_units: u32,
    /// Game builder by placement (see `place.rs`) instead of merging.
    pub place: bool,
    /// Placed card widths, metres: [clump, dense] (the bake's medians).
    pub place_width: [f32; 2],
    /// Width jitter, +- fraction.
    pub place_jitter: f32,
    /// Share of a card's length (from the root) that covers the scalp.
    pub place_cover: f32,
    /// Card samples farther than this from the scalp cover nothing.
    pub place_lift: f32,
    /// Scalp counts as groomed where a main strand roots within this.
    pub place_reach: f32,
    /// Spacing of the scalp sample points the placement covers, metres.
    pub place_step: f32,
    /// Scalp covered around a card's root part: this times its width.
    pub place_radius: f32,
    /// Combing radius: a card takes the mean shape of the strands rooted
    /// this near (0: the nearest strand's shape).
    pub place_comb: f32,
    /// Cards in the flat inner layer (0: none).
    pub place_inner_cards: u32,
    /// Inner layer lift off the scalp, metres.
    pub place_inner_off: f32,
    /// Inner layer combed by clump strands only.
    pub place_inner_by_clump: bool,
    /// Cards rooted this near the parting point away from it, metres.
    pub place_part_zone: f32,
    /// Cut cards where they leave the groomed scalp at the front.
    pub place_trim_front: bool,
    /// No card roots within this of the parting plane (a clean parting).
    pub place_part_gap: f32,
    /// Clump cards rooted on the inner layer start on top of it.
    pub place_rest_on_inner: bool,
    /// The parting gap starts this far behind the front of the scalp.
    pub place_gap_front: f32,
    /// Clearance of the last push-out (placed cards), metres.
    pub place_final_clear: f32,
    /// Narrow root rows that reach below the front hairline.
    pub place_narrow_roots: bool,
    /// Rig the inner layer as lying (fill) cards.
    pub place_inner_lying: bool,
    /// Merging builder plus this many flat inner cards (0: off).
    pub place_hybrid_inner: u32,
}

impl Default for CardOptions {
    fn default() -> Self {
        CardOptions {
            tier: Tier::Game,
            atlas: [0.0, 0.0, 1.0, 1.0],
            atlas_strips: 8,
            max_card_width: 0.022,
            min_card_width: 0.004,
            tip_taper: 0.35,
            twist_deg: 12.0,
            facing_blend: 0.8,
            uv_root_skip: 0.0,
            fill_views: false,
            fill_sample: 0.0,
            root_sink: [0.0; 2],
            root_sink_back: 0.0,
            min_strand_length: 0.0,
            clump_width_scale: 1.0,
            clump_width_length: 0.0,
            merge_by_layer: false,
            main_flow: false,
            seg_pref: 0,
            max_clear_segments: 0,
            merge_turn: 0.0,
            dense_share: 1.0,
            lod_subsample: false,
            keep_units: 0,
            place: false,
            place_width: [0.023, 0.045],
            place_jitter: 0.15,
            place_cover: 0.6,
            place_lift: 0.04,
            place_reach: 0.015,
            place_step: 0.004,
            place_radius: 0.35,
            place_comb: 0.0,
            place_inner_cards: 0,
            place_inner_off: 0.004,
            place_inner_by_clump: false,
            place_part_zone: 0.0,
            place_trim_front: false,
            place_part_gap: 0.0,
            place_rest_on_inner: false,
            place_gap_front: 0.0,
            place_final_clear: 0.0,
            place_narrow_roots: false,
            place_inner_lying: false,
            place_hybrid_inner: 0,
            point_tolerance: 0.0008,
            shell_offset: 0.008,
            head_clearance: 0.0015,
            fill_gaps: true,
            fill_spacing: 0.012,
            fill_budget: 0.15,
            triangles: None,
            cards: None,
            tuck: 0.0,
            head: None,
            head_center: None,
            kinds: Vec::new(),
            rig: RigOptions::default(),
            tiles: Vec::new(),
            dense_max_width: 0.03,
            fly_share: 1.0,
            band: BandOptions::default(),
        }
    }
}

/// What a card was made from.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CardKind {
    /// A clump or sub-clump (or a merge of several).
    Guide,
    /// A coverage fill card.
    Fill,
    /// A hairline or parting band card.
    Band,
    /// A flat clumped baby hair card lying on the scalp.
    Baby,
}

/// One card strip: rows of two vertices from root to tip.
#[derive(Clone, Debug, PartialEq)]
pub struct Card {
    /// Guide card or fill card.
    pub kind: CardKind,
    /// Smallest clump id merged into it (fill cards: `u32::MAX`).
    pub clump: u32,
    /// Strands it stands for.
    pub strands: u32,
    /// Root on the scalp.
    pub root: StrandRoot,
    /// First vertex in [`HairCards::positions`].
    pub first_vertex: u32,
    /// Rows (segments + 1); vertices `first_vertex .. first_vertex + 2 * rows`.
    pub rows: u32,
    /// Atlas strip (the tile index when [`CardOptions::tiles`] is given).
    pub strip: u32,
    /// Arc length, metres.
    pub length: f32,
    /// Chain it is bound to (`None`: rigid to the head).
    pub chain: Option<u32>,
}

/// Timings and counts of one run.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct CardsReport {
    /// Tier name.
    pub tier: String,
    /// Triangle budget.
    pub budget: u32,
    /// Triangles made (<= budget).
    pub triangles: u32,
    /// Cards made (guide + fill).
    pub cards: u32,
    /// Fill cards among them.
    pub fill_cards: u32,
    /// Hairline and parting band cards among them.
    pub band_cards: u32,
    /// Baby hair cards among them.
    pub baby_cards: u32,
    /// Placement (game builder): [cards placed, scalp vertices covered,
    /// target vertices]; zeros when merging.
    pub placed: [u32; 3],
    /// Strands used.
    pub strands: u32,
    /// Clumps in the input.
    pub clumps: u32,
    /// Cards before budget merging (clumps after sub-clump splits).
    pub units: u32,
    /// Card vertices pulled back into the groom shell.
    pub clamped_vertices: u32,
    /// Card vertices pushed out of the head.
    pub pushed_vertices: u32,
    /// Strands whose root was re-found on the scalp (no root given, or a
    /// root that pointed outside the scalp).
    pub rerooted: u32,
    /// Chains made or used.
    pub chains: u32,
    /// Stage timings in ms (empty on wasm32-unknown-unknown).
    pub timings_ms: Vec<(&'static str, f32)>,
}

/// Result of [`cards_from_guides`].
#[derive(Clone, Debug, Default, PartialEq)]
pub struct HairCards {
    /// Vertex positions.
    pub positions: Vec<Point3>,
    /// Vertex normals (card facing).
    pub normals: Vec<[f32; 3]>,
    /// Atlas UVs per vertex (v = 0 at the root edge of the strip).
    pub uvs: Vec<[f32; 2]>,
    /// Triangles.
    pub triangles: Vec<[u32; 3]>,
    /// Cards.
    pub cards: Vec<Card>,
    /// Skeleton the weights refer to.
    pub skeleton: Skeleton,
    /// Up to 4 influences per vertex (bone indices into `skeleton`).
    pub weights: Vec<([u16; 4], [f32; 4])>,
    /// Bind-pose polyline of each chain (joint positions then the tip), for
    /// physics.
    pub chains: Vec<Vec<Point3>>,
    /// Counts and timings.
    pub report: CardsReport,
}

impl HairCards {
    /// The cards as one mesh with `uv0`, corner normals and skin weights.
    pub fn to_mesh(&self) -> Mesh {
        let idx: Vec<u32> = self.triangles.iter().flatten().copied().collect();
        let mut m = Mesh::from_triangles(&self.positions, &idx).unwrap_or_default();
        // Cards are separate strips with their own vertices, so the builder
        // keeps the vertex order; corner layers come from the vertex values.
        let order: Vec<(usize, usize)> = m
            .faces()
            .flat_map(|f| m.face_halfedges(f).map(|h| (h.index(), m.from_vertex(h).index())).collect::<Vec<_>>())
            .collect();
        {
            let layer = m.add_attr(AttrDomain::Corner, UV0, AttrKind::Vec2).as_vec2_mut().expect("vec2");
            for &(h, v) in &order {
                if let Some(uv) = self.uvs.get(v) {
                    layer[h] = *uv;
                }
            }
        }
        {
            let layer = m.add_attr(AttrDomain::Corner, NORMAL, AttrKind::Vec3).as_vec3_mut().expect("vec3");
            for &(h, v) in &order {
                if let Some(n) = self.normals.get(v) {
                    layer[h] = *n;
                }
            }
        }
        let mut w = SkinWeights::new(m.vertex_slots());
        for v in 0..m.vertex_slots().min(self.weights.len()) {
            let (j, wt) = self.weights[v];
            let infl: Vec<Influence> = (0..4)
                .filter(|&k| wt[k] > 0.0)
                .map(|k| Influence {
                    bone: j[k],
                    weight: wt[k],
                })
                .collect();
            let _ = w.set(v, &infl);
        }
        let _ = m.set_skin_weights(w);
        m
    }

    /// A scene with the skeleton and one skinned object `name` (export it
    /// with `io::gltf::export_glb`).
    pub fn to_scene(&self, name: &str) -> Scene {
        let mut s = Scene::new();
        let sk = s.add_skeleton(self.skeleton.clone());
        s.add_object(name, self.to_mesh(), Some(sk));
        s
    }
}
