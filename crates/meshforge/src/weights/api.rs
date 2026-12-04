//! Public types shared by `auto_weights` (W2) and `transfer_weights` (W3):
//! options, joint roles, shell selectors, the output and its report
//! (design §7). Kept small and stable; both entry points build on it.

use super::post::{Influences4, Influences8};
use super::TriMeshRef;
use crate::skin::Skeleton;
use std::ops::Range;

/// A mesh with weights: the source of `transfer_weights`.
#[derive(Clone, Copy, Debug)]
pub struct SkinnedMeshRef<'a> {
    /// The mesh.
    pub mesh: TriMeshRef<'a>,
    /// One row per vertex of `mesh` (same length as `mesh.positions`).
    pub weights: &'a [Influences4],
}

/// How `auto_weights` weights the body.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Method {
    /// Bone heat, then inpainting of the vertices heat could not attach
    /// (design §4.1, §4.5). The default.
    #[default]
    Auto,
    /// Bone heat only: unattached vertices keep whatever the heat solve gives
    /// them (they are still never left empty).
    Heat,
}

/// What a joint does for weighting (design §4.1, §10).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum JointRole {
    /// An ordinary deforming joint (spine, limbs, head, `Jaw`, ...).
    Deform,
    /// A roll-only in-chain twist joint (`LeftForeArmTwist`, ...). It gets
    /// weight from the twist ramp, not from heat (design §4.3).
    Twist,
    /// A finger joint (`LeftHandIndex2`, ...): heat, then the finger pass.
    Finger,
    /// A hair chain joint (`hair_*`): never on the body, only on hair shells.
    Hair,
    /// An eye joint: rigid on its eyeball shell, never on the body.
    Eye,
    /// A tongue joint: chain projection on the tongue shell, never on the body.
    Tongue,
    /// Never receives weight: `Root`, `ik_*`, `socket_*`, weapon joints,
    /// end joints that only mark a tip.
    NonDeform,
}

/// Picks a shell of the input mesh.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ShellSelector {
    /// Shell number, in order of the shell's first triangle in the input.
    Index(u32),
    /// Every shell that has a triangle in this range of input triangles.
    TriangleRange(Range<u32>),
    /// The shell that contains this input vertex.
    ContainsVertex(u32),
}

/// What a shell was taken to be.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum ShellRole {
    /// A body shell: weighted by heat.
    Body,
    /// An eyeball.
    Eye,
    /// Teeth.
    Teeth,
    /// The tongue.
    Tongue,
    /// A hair shell (cards or strands).
    Hair,
    /// Anything else attached to or around the body (garment, lashes,
    /// accessory): weighted by transfer from the body.
    Other,
}

/// How a shell's weights were made.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum ShellMethod {
    /// Bone heat diffusion.
    Heat,
    /// Inpainted from neighbouring weighted vertices.
    Inpaint,
    /// Transferred from a weighted source surface.
    Transfer,
    /// One weight set for the whole shell.
    Rigid,
    /// Projection onto a joint chain (tongue, hair).
    Chain,
    /// Plain closest point (no thresholds).
    ClosestPoint,
}

/// Per-shell line of a [`WeightsReport`].
#[derive(Clone, Debug, PartialEq)]
pub struct ShellReport {
    /// Role the shell was given.
    pub role: ShellRole,
    /// How its weights were made.
    pub method: ShellMethod,
    /// Welded vertex count.
    pub vertices: usize,
    /// Triangle count.
    pub triangles: usize,
}

/// Diagnostics of one call.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct WeightsReport {
    /// One line per shell of the welded input, in shell order.
    pub shells: Vec<ShellReport>,
    /// Welded vertices the heat step could not attach to any bone.
    pub unattached_vertices: usize,
    /// True if the whole input went through the fallback (inpainting or
    /// closest point) instead of the main method.
    pub fallback_used: bool,
    /// Negative solver values clamped to zero (expected 0 with the robust
    /// Laplacian).
    pub negative_clamped: usize,
    /// Wall time per stage in milliseconds, in pipeline order. Empty on
    /// targets without a clock (`wasm32-unknown-unknown`).
    pub timings_ms: Vec<(&'static str, f32)>,
    /// Human-readable notes about anything unusual.
    pub warnings: Vec<String>,
}

impl WeightsReport {
    /// Sum of all stage timings.
    pub fn total_ms(&self) -> f32 {
        self.timings_ms.iter().map(|t| t.1).sum()
    }
}

/// Result of the `_with` entry points.
#[derive(Clone, Debug, PartialEq)]
pub struct WeightsOutput {
    /// One row per input vertex: 4 influences, descending, summing to 1.
    pub weights: Vec<Influences4>,
    /// The 8-wide rows, when `max_influences` is 8.
    pub weights8: Option<Vec<Influences8>>,
    /// Diagnostics.
    pub report: WeightsReport,
}

/// Explicit smoothing after the solve (design §3.5).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Smoothing {
    /// Jacobi iterations (0 = off).
    pub iterations: u32,
    /// Step size in `[0, 1]`.
    pub lambda: f32,
}

impl Default for Smoothing {
    fn default() -> Self {
        Smoothing {
            iterations: 0,
            lambda: 0.5,
        }
    }
}

/// Smoothness energy used to inpaint unmatched vertices.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum InpaintEnergy {
    /// `K M⁻¹ K`: smoother, the [ARMH23] default.
    #[default]
    Biharmonic,
    /// `K`: cheaper and more diffuse.
    Laplacian,
}

/// Options of `transfer_weights` (design §4.6, §7).
#[derive(Clone, Debug, PartialEq)]
pub struct TransferOptions {
    /// Matches farther than this fraction of the source bbox diagonal are
    /// rejected. Default 0.05.
    pub max_distance_rel: f32,
    /// Matches whose normals differ by more than this are rejected. Default 35°.
    pub max_normal_angle_deg: f32,
    /// Also accept matches with opposite normals. Default true.
    pub allow_flipped_normals: bool,
    /// Vertices closer than this (model units) copy the source weights
    /// exactly and are never smoothed. `None` = automatic (≤ 5 mm).
    pub exact_distance: Option<f32>,
    /// Inpainting energy.
    pub energy: InpaintEnergy,
    /// Smoothing iterations near the matched/unmatched boundary. Default 10.
    pub boundary_smoothing_iters: u32,
    /// Shells that get one weight set each.
    pub rigid_shells: Vec<ShellSelector>,
    /// Joints that must not appear in the result (e.g. hair on a shirt).
    pub exclude_joints: Vec<u16>,
    /// 4 or 8. Default 4.
    pub max_influences: u8,
    /// Influences below this are dropped. Default 0.01.
    pub min_weight: f32,
    /// Per-part handling, applied in order after the transfer (hlab answer 5:
    /// bracers rigid to a joint, chains keep skin weights, mantles capped,
    /// helmets blended into the head). Empty by default.
    pub parts: Vec<PartRule>,
    /// Weld tolerance relative to the destination bbox diagonal. Default 1e-5.
    pub weld_epsilon_rel: f32,
    /// Smoothing iterations over shells that had no match (closest-point
    /// fallback). Default 10.
    pub fallback_smoothing_iters: u32,
    /// Loose cloth (design §13): a matched vertex at distance `d` beyond the
    /// exact band takes the body's weights averaged over a ball of radius
    /// `loose_blend · (d − exact)` (capped at 3 % of the source diagonal)
    /// around its closest point, not the closest point's weights alone, so
    /// cloth standing off the body (a sleeve cuff) does not fold where the
    /// skin under it changes joint quickly. 0 = closest point only (the
    /// default here; [`AutoWeightsOptions`] uses 1.0 for garment shells).
    pub loose_blend: f32,
    /// Garment smoothing (design §21.3): rounds of half-self /
    /// half-neighbour-mean smoothing of the transferred rows over the
    /// destination's own mesh, after the match, the inpainting and the part
    /// rules. Vertices in the exact band (on the skin) are held, so cloth on
    /// the skin still moves with it. 0 (the default) = off.
    pub garment_smoothing: u32,
    /// Collar rule (design §21.3), derived from the skeleton of
    /// [`Self::cuff_cap`] (no-op without it): the weight on joints above the
    /// neck joint (the neck joint's descendants) is folded into the neck
    /// joint; the rows within `0.15·k` of the neck joint (`k` = the source's
    /// height / 1.75) are blended toward the zone's mean (fully inside 0.6
    /// of that), and cloth 8–22 mm·k off the skin within `0.19·k` of the
    /// neck takes the skin's row back (the glue). Default off.
    pub neck_collar: bool,
    /// Garment rules v2 (design §21.4): the collar zone is a band measured
    /// along the garment from the neck opening (the boundary loop nearest
    /// the neck joint, within `0.15·k`; no opening there = no collar rule)
    /// instead of a sphere round the joint, and the smoothing rounds (the
    /// garment's and the collar's) are scaled by the mean edge length so a
    /// coarse and a fine mesh smooth over the same distance (the given
    /// rounds are for 16 mm·k edges). Needs [`Self::cuff_cap`]. Default off.
    pub garment_band: bool,
    /// Hold arm-dominant rows near the skin (design §21.4): rows with half
    /// or more of their weight on an arm (the upper arm and below) within
    /// 15 mm·k of the skin are not smoothed. Needs [`Self::cuff_cap`].
    /// Default off.
    pub hold_arm_rows: bool,
    /// Sleeves and armpits (design §21.4): garment vertices whose closest
    /// body row is half or more on an arm take that row outright (and are
    /// held), and the band between them and the trunk within `0.12·k` of a
    /// point `0.07·k` under each upper arm joint gets 80 more rounds of
    /// smoothing (scaled as for [`Self::garment_band`]). Needs
    /// [`Self::cuff_cap`]. Default off.
    pub sleeve_rule: bool,
    /// Collar rules v5 (design §21.6), with [`Self::neck_collar`] and
    /// [`Self::garment_band`]: the band is also cut to a sphere of `0.15·k`
    /// round the neck joint (wide openings stop at the shoulders); only the
    /// head and the joints above it are folded into the joint under the
    /// head (the neck chain's own joints stay on the collar); the glue acts
    /// in its whole sphere, blends toward the skin's trunk share only (the
    /// collar keeps its own neck share), and its share is evened over the
    /// mesh (6 rounds). Default off.
    pub collar_v5: bool,
    /// With [`Self::collar_v5`]: where the cloth stands off the skin (more
    /// than 20 mm·k: hood roots, stand collars) the band reaches `0.15·k`
    /// from the opening instead of `0.10·k`. Default off.
    pub collar_standoff: bool,
    /// Rule 1 of [`Self::collar_v5`] alone (design §21.7): the collar band
    /// is also cut to a sphere of `0.15·k` round the neck joint, so wide
    /// openings (capes, strap tops, boat necks) stop at the shoulders.
    /// Default off.
    pub collar_sphere: bool,
    /// The glue of [`Self::collar_v5`] alone (design §21.7): the glue acts in
    /// its whole sphere, blends toward the skin's trunk share (the collar
    /// keeps its own neck share) and its share is evened over the mesh.
    /// Default off.
    pub glue_trunk: bool,
    /// With [`Self::neck_collar`] (design §21.9): the joints above the neck
    /// joint (its descendants) leave the garment and each row is
    /// renormalised over the joints it keeps, instead of their share going
    /// to the neck joint. Default off.
    pub neck_drop: bool,
    /// With [`Self::neck_collar`] (design §21.12): in the collar zone, after
    /// the smoothing and the glue, no row carries more of the neck joint than
    /// the skin under it (its joints above the neck dropped, renormalised);
    /// the excess goes to the row's other joints. Default off.
    pub collar_skin_cap: bool,
    /// With [`Self::neck_collar`] (design §21.14): where the collar's first
    /// step folds the share of the joints above the neck, it goes to the neck
    /// joint's parent instead of the neck: 0 off (default), 1 everywhere,
    /// 2 only in front of the neck joint (the front read off the feet).
    pub neck_fold_parent: u8,
    /// Diagnostics only: input vertices whose row is recorded after each
    /// step in `TransferStats::trace`. Empty by default.
    #[doc(hidden)]
    pub trace_vertices: Vec<u32>,
    /// Sleeve cuffs on the transfer path (design §15): caps the hand and
    /// finger weight around each wrist, as [`AutoWeightsOptions::sleeve_hand_cap`]
    /// does for garment shells in the combined body + garment call. It
    /// needs the skeleton the source weights index. `None` (the default)
    /// leaves the transfer as it was. [`TransferOptions::for_garments`]
    /// sets it. Ignored inside `auto_weights_with`, which caps its garment
    /// shells with `sleeve_hand_cap` itself.
    pub cuff_cap: Option<CuffCap>,
}

/// The sleeve-cuff cap of [`TransferOptions::cuff_cap`] (design §12, §15).
///
/// On every destination vertex up to 10 % of the forearm length past a
/// wrist joint (fading out over the next 20 %, so a glove's hand still
/// follows the hand), the total weight of the hand and its finger joints is
/// capped at `max_hand_share`; the excess goes to the hand's parent joint
/// (the forearm twist or the forearm). Vertices of rigid part rules are
/// left alone. A skeleton without finger chains makes it a no-op.
#[derive(Clone, Debug, PartialEq)]
pub struct CuffCap {
    /// The skeleton the source weights index (the body's).
    pub skeleton: Skeleton,
    /// Role per joint; `None` = the built-in Mixamo/hlab name table (as for
    /// [`AutoWeightsOptions::joint_roles`]).
    pub joint_roles: Option<Vec<JointRole>>,
    /// Largest total hand + finger share at the cuff, in [0, 1]; 1 turns
    /// the cap off. [`TransferOptions::for_garments`] uses 0.45, the
    /// default of [`AutoWeightsOptions::sleeve_hand_cap`].
    pub max_hand_share: f32,
}

impl TransferOptions {
    /// Options for transferring a body's weights onto a garment (a shirt,
    /// a sweater, trousers, a dress), matching what `auto_weights_with`
    /// does for garment shells weighted in the same call as the body: the
    /// sleeve-cuff cap ([`CuffCap`], 0.45), loose-cloth blending
    /// ([`Self::loose_blend`] 1.0), and hair, eye and tongue joints
    /// excluded (by `skel`'s built-in roles). `skel` is the skeleton the
    /// source weights index. Everything else is [`Self::default`].
    ///
    /// Use it when the body and the garment are weighted in separate
    /// calls (one body, many library garments). On hlab's baseline
    /// (design §15) the plain default gave the hero woman's sweater cuff up
    /// to 0.89 hand weight, and its hem stretched 1.98× under a forearm
    /// twist (1.01× with this preset, as in the combined call).
    pub fn for_garments(skel: &Skeleton) -> Self {
        let roles = super::skeleton_roles::default_roles(skel);
        let exclude_joints = roles
            .iter()
            .enumerate()
            .filter(|(_, r)| matches!(r, JointRole::Hair | JointRole::Eye | JointRole::Tongue))
            .map(|(j, _)| j as u16)
            .collect();
        TransferOptions {
            exclude_joints,
            loose_blend: 1.0,
            cuff_cap: Some(CuffCap {
                skeleton: skel.clone(),
                joint_roles: None,
                max_hand_share: SLEEVE_HAND_CAP,
            }),
            ..Self::default()
        }
    }
}

impl TransferOptions {
    /// The garment preset with the garment rules of design §21.4 ("W2"):
    /// [`Self::for_garments`] plus 8 rounds of garment smoothing (scaled by
    /// the mesh's edge length), the collar rule as a band from the neck
    /// opening, and arm-dominant rows held near the skin. Every rule is
    /// derived from the skeleton and the garment's geometry, so it suits
    /// any garment, generated ones included. On hlab's 96 library tops
    /// (35 poses each, against hlab's own weights) it halves the folds over
    /// 80° compared with [`Self::for_garments`] and keeps skin-through at
    /// about half of hlab's.
    pub fn for_garments_v2(skel: &Skeleton) -> Self {
        TransferOptions {
            garment_smoothing: 8,
            neck_collar: true,
            garment_band: true,
            hold_arm_rows: true,
            ..Self::for_garments(skel)
        }
    }
}

/// Default of [`AutoWeightsOptions::sleeve_hand_cap`] and of the cap in
/// [`TransferOptions::for_garments`].
const SLEEVE_HAND_CAP: f32 = 0.45;

/// Vertices a [`PartRule`] applies to.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PartSelector {
    /// Whole shells, as for `rigid_shells`.
    Shell(ShellSelector),
    /// These input vertices (hlab's `extras.hlab_parts` `[first, count]`).
    VertexRange(Range<u32>),
    /// Every vertex (a part passed on its own).
    All,
}

/// How a part is weighted after the transfer.
#[derive(Clone, Debug, PartialEq)]
pub enum PartMode {
    /// Keep the transferred weights (chains, pendants: nearby skin weights).
    Transfer,
    /// Each selected shell gets the area-weighted mean of its transferred
    /// weights (one rigid piece that follows the blend under it).
    Rigid,
    /// Every selected vertex is bound fully to this joint (bracers, armour:
    /// the socket's parent joint).
    RigidTo(u16),
    /// Smooth the part, then cap the total share of `joints` per vertex at
    /// `max_share`; the excess goes to the vertex's other joints in
    /// proportion, or to `fallback` when it has none (mantles: arm joints
    /// capped, fallback `Spine2` or the shoulder).
    CapJoints {
        /// Joints whose share is capped.
        joints: Vec<u16>,
        /// Largest total share of `joints`, in [0, 1].
        max_share: f32,
        /// Receives the excess when the vertex has no other joint.
        fallback: u16,
        /// Smoothing iterations over the part before capping.
        smoothing_iters: u32,
    },
    /// `w ← (1 − amount)·w + amount·joint` (helmets: blend into `Head`).
    BlendTo {
        /// Target joint.
        joint: u16,
        /// Blend amount in [0, 1]; 1 is rigid to `joint`.
        amount: f32,
    },
}

/// A part of the destination and how to weight it.
#[derive(Clone, Debug, PartialEq)]
pub struct PartRule {
    /// Which vertices.
    pub select: PartSelector,
    /// What to do with them.
    pub mode: PartMode,
}

impl Default for TransferOptions {
    fn default() -> Self {
        TransferOptions {
            max_distance_rel: 0.05,
            max_normal_angle_deg: 35.0,
            allow_flipped_normals: true,
            exact_distance: None,
            energy: InpaintEnergy::Biharmonic,
            boundary_smoothing_iters: 10,
            rigid_shells: Vec::new(),
            exclude_joints: Vec::new(),
            max_influences: 4,
            min_weight: 0.01,
            parts: Vec::new(),
            weld_epsilon_rel: 1e-5,
            fallback_smoothing_iters: 10,
            loose_blend: 0.0,
            cuff_cap: None,
            garment_smoothing: 0,
            neck_collar: false,
            garment_band: false,
            hold_arm_rows: false,
            sleeve_rule: false,
            collar_v5: false,
            collar_standoff: false,
            collar_sphere: false,
            glue_trunk: false,
            neck_drop: false,
            collar_skin_cap: false,
            neck_fold_parent: 0,
            trace_vertices: Vec::new(),
        }
    }
}

/// Shoulder weighting (design §12.2).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ShoulderStyle {
    /// The heat result: the clavicle takes the top of the shoulder, the
    /// upper-arm twist ramps over (0.15, 0.85) of the upper arm.
    #[default]
    Heat,
    /// hlab's falloff, for bodies that ship hlab's shoulder correctives:
    /// the clavicle keeps about half its heat share, the rest goes to the
    /// upper arm (top and front, near the joint), the clavicle's parent
    /// (back, armpit) and the neck (far behind the joint); the armpit and
    /// the front of the arm near the joint share the upper arm with the
    /// spine; the upper-arm twist ramps over (−0.05, 0.5) of the upper arm.
    Hlab,
}

/// Options of `auto_weights_with` (design §4, §7).
#[derive(Clone, Debug, PartialEq)]
pub struct AutoWeightsOptions {
    /// Heat with inpainting (default) or heat only.
    pub method: Method,
    /// 4 or 8. Default 4.
    pub max_influences: u8,
    /// Influences below this are dropped. Default 0.01.
    pub min_weight: f32,
    /// Heat constant `c` in `H = c / d²`. Default 1.0.
    pub heat_c: f32,
    /// Above this fraction of unattached body vertices the report warns and
    /// the result is marked as fallback. Default 0.02.
    pub unattached_fallback_ratio: f32,
    /// Weld tolerance relative to the bbox diagonal. Default 1e-5.
    pub weld_epsilon_rel: f32,
    /// Role per skeleton joint; `None` = the built-in Mixamo/hlab name table.
    pub joint_roles: Option<Vec<JointRole>>,
    /// Shells weighted by heat; `None` = auto-detect.
    pub body_shells: Option<Vec<ShellSelector>>,
    /// Shells that get one weight set each.
    pub rigid_shells: Vec<ShellSelector>,
    /// Finger knuckle blend half-width as a fraction of the shorter phalanx
    /// (β, design §4.2, §12), at most 0.5. Default 0.5: each phalanx's
    /// weight is a hat peaking at its middle (W5's 0.15 left the phalanges
    /// nearly rigid, which crumpled and interpenetrated the fist under
    /// LBS). 0 disables the finger pass.
    pub finger_blend: f32,
    /// Dorsal knuckle shift, in units of the finger radius at that knuckle
    /// (or of 0.8 × the blend half-width, if larger: low-poly hands).
    /// Default 0.75. On the back of the finger (away from the palm, which
    /// is found from the rig: [`super::skeleton_roles::finger_palm_dirs`])
    /// the knuckle blend is centred this far towards the fingertip, so the
    /// knuckle ring leans to the proximal phalanx there; the palm side stays
    /// centred. Under linear blending a dorsal vertex split 50/50 across a
    /// 90° knuckle keeps only cos 45° ≈ 0.71 of its radius, whatever the
    /// ring count; with the shift the joint plane is not 50/50 on the back
    /// and the knuckle stays round. 0 gives the symmetric blend.
    pub finger_dorsal_shift: f32,
    /// Jacobi smoothing steps (cotan, λ = 0.5) over the finger vertices
    /// and their one-ring after the finger pass (design §12). Default 4.
    pub finger_smoothing: u32,
    /// Share of the distal phalanx's weight that stays on the middle
    /// phalanx out to the fingertip (design §12), so a curled tip trails
    /// its joint instead of driving into the palm. Default 0.3; 0 makes
    /// the distal phalanx rigid. Clamped to [0, 0.5].
    pub finger_tip_lag: f32,
    /// Palm-side knuckle shift, in finger radii towards the base (grip
    /// work): the mirror of [`Self::finger_dorsal_shift`] on the palm side
    /// of the knuckles past the base (not the thumb). Default 0.
    pub finger_palm_shift: f32,
    /// Extra masked smoothing steps (cotan, λ = 0.5) on the palm side of
    /// each finger root: the first 0.6 of the proximal phalanx and the palm
    /// skin up to 0.6 phalanx behind the knuckle (not the thumb), where a
    /// closed grip folds rows of creases. Dense finger chains only (3+
    /// rings per phalanx: game and full hands). Default 0 (as before the
    /// grip work); [`Self::for_correctives_runtime`] uses 32.
    pub finger_root_smoothing: u32,
    /// Which side of the finger roots [`Self::finger_root_smoothing`]
    /// covers: vertices whose cosine to the palm direction is above this.
    /// Default −0.4 (all but the back of the finger); below −1 covers the
    /// dorsal knuckle row too.
    pub finger_root_cos: f32,
    /// Palm-side knuckle blend widening (grip work): past the base, each
    /// knuckle blend is up to (1 + this) as wide on the palm side, at most
    /// the shorter phalanx (not the thumb). Dense finger chains only.
    /// Default 0: council 7 judged the side-dependent widening flattening
    /// and crowding the fingers in plain skinning.
    pub finger_palm_widen: f32,
    /// Knuckle blend widening along the finger axis only (grip work):
    /// past the base, each knuckle blend is (1 + this) as wide on every side
    /// of the finger, at most the shorter phalanx. Dense chains only.
    /// Default 0; [`Self::for_correctives_runtime`] uses 1.
    pub finger_axial_widen: f32,
    /// [`Self::finger_axial_widen`] for the knuckles past the first one
    /// past the base (the distal ones); below 0 uses `finger_axial_widen`.
    /// Default −1.
    pub finger_axial_widen_distal: f32,
    /// [`Self::finger_tip_lag`] for sparse finger chains (1-2 rings per
    /// phalanx: phone hands); below 0 uses `finger_tip_lag`. Default −1.
    pub finger_sparse_tip_lag: f32,
    /// Sparse chains (not the thumb): the hand → finger blend moves this
    /// share of the first phalanx towards the tip (at most 0.5), so the
    /// palm ring behind the knuckle stays with the hand instead of being
    /// dragged into spikes by a curled finger. Default 0.
    pub finger_sparse_base_shift: f32,
    /// [`Self::finger_root_smoothing`] steps for sparse chains. Default 0.
    pub finger_sparse_root_smoothing: u32,
    /// Centre of the thumb's hand → metacarpal blend, as a fraction of the
    /// metacarpal from its root joint (the CMC); the half-width stays half
    /// the metacarpal. Dense thumb chains only (game, hero and full hands).
    /// Clamped to [0, 0.5]. Default 0.5: the blend starts
    /// at the root joint, so the skin across the thumb's base keeps the
    /// hand (hlab's band gate: Thumb1 ≥ 0.1 within 6 mm of the joint on 1-2
    /// vertices, MakeHuman 3-5). [`Self::for_correctives_runtime`] uses
    /// 0.25: the blend starts a quarter metacarpal behind the joint, and
    /// the thumb's base carries 0.12-0.30 metacarpal there, as MakeHuman's
    /// weights do (design §17).
    pub finger_thumb_base: f32,
    /// How the shoulder is weighted (design §12.2). Default
    /// [`ShoulderStyle::Heat`].
    pub shoulder_style: ShoulderStyle,
    /// Masked smoothing steps (cotan, λ = 0.5) over each shoulder after the
    /// shoulder and twist passes (design §13): rows within 0.6 upper-arm
    /// lengths of the arm axis, from 0.6 lengths behind the shoulder joint
    /// to 0.45 down the arm, with the rest held fixed. It widens the
    /// clavicle → upper-arm and spine → upper-arm blends, which under a
    /// raised arm fold into ridges at the deltoid and the armpit. Tapered:
    /// step i of n covers the region shrunk by (1 − i/n). Default 0: at 8 it
    /// cut ridges (man game 36 → 24) and armpit show-through (woman game
    /// 21 → 14 vertices) and helped with correctives, but plain skinning
    /// grew a pinch at the arm–torso junction and a ledge across the deltoid
    /// that council 5 marked down.
    pub shoulder_smoothing: u32,
    /// Largest total hand + finger weight on transferred garment shells
    /// around the wrist (sleeve cuffs, design §12): the cuff follows the
    /// forearm twist instead of rolling with the hand. Default 0.45 (design
    /// §13, council 5: with 1.0 the cuff lip took hand 0.65 and flared into
    /// a fin under a forearm roll; at 0.45 hlab's woman cuff folds on 2
    /// edges vs 10, and pokes 6 vertices / 2.4 mm through the wrist skin vs
    /// hlab's 10 / 7.3 mm). 1 turns it off.
    pub sleeve_hand_cap: f32,
    /// Twist ramp `(t0, t1)` along the limb (design §4.3). Default (0.15, 0.85).
    pub twist_ramp: (f32, f32),
    /// Hip crease pass (design §16): caps the upper legs' weight above the
    /// groin crease so the lower belly stays with the torso when the thigh
    /// flexes. Default on: heat alone leaves 0.65–0.75 leg weight on the
    /// lower belly of hlab's bodies (MakeHuman's: 0.02–0.06), which then
    /// follows the thighs in a squat (hlab's hero-man game, belly skin
    /// 129 mm vs 5.5 mm). Rigs without a `Hips`/`Pelvis` joint with two
    /// downward deforming children are left as they are.
    pub hip_crease: bool,
    /// Clavicle sternum pass (design §18): caps the shoulder girdle's
    /// weight (the clavicle and every joint below it) on the front of the
    /// chest and moves the excess to the clavicles' parent (`Spine2` /
    /// `UpperChest`), so the sternum and the pectorals stay with the spine
    /// when the shoulders move. Faded out towards the shoulder cap, the arm
    /// and the back, which keep their weights; the neck keeps its own.
    /// Default on: heat alone gives the clavicles 0.8–1.0 of the sternum
    /// and 0.4–0.6 of the pectorals on hlab's bodies (MakeHuman's: 0.1–0.2
    /// and 0), and the chest folds over when the shoulders roll forward
    /// (hlab's baseline hero man: 104° against MakeHuman's 23°). Rigs
    /// without the shoulder joints (see
    /// [`super::skeleton_roles::Shoulder`]) are left as they are.
    pub clavicle_sternum: bool,
    /// Face pass (design §19): the jaw takes the lower lip, the chin and
    /// the jaw line (0.9 of the head's share, rising from the mouth corners
    /// down the cheek) and nothing above the lip seam; the neck's share is
    /// taken off the lips and everything above them, and wherever the head
    /// already holds most of a row; under the jaw the spine's share moves to
    /// the neck where the head holds part of the row. Default on: heat alone gives hlab's
    /// `Jaw` (a stub in the middle of the head) 0.1–0.3 of the nose, the
    /// upper lip and the cheeks and 0–0.3 of the chin (MakeHuman's: 0 and
    /// 0.7–0.9), and leaves 0.2–0.3 neck weight up to the eyes, which folds
    /// the face when the head bends (hlab's athlete, head down forward: the
    /// eye corner, 107° re-solved on the cut game mesh, 65° with the pass).
    /// Rigs without `Head`, `Jaw` under it and two eye joints are left as
    /// they are.
    pub face_jaw: bool,
    /// Spine spread (design §20): the trunk's share that the hip crease
    /// and clavicle passes take off the legs and the girdle goes to the
    /// spine chain by height (each spine joint from its own height to the
    /// next one's, blended over ±0.15 of the chain's height), not to `Hips`
    /// and the clavicles' parent alone; and the clavicle pass also caps
    /// the girdle beside the neck's base, where that share goes to the
    /// neck. Default on: with it off, `Hips` holds 0.5–0.7 of the belly up
    /// to 20 cm over the hip joint and `UpperChest` 0.6–0.9 of the chest
    /// down to the ribs on hlab's bodies (MakeHuman's: the spine joints by
    /// height), and hlab's tee folds over in a bow (107–175° against
    /// MakeHuman's 15–60°) and on the chest in a reach. Needs the hip
    /// crease or the clavicle pass on, and a rig whose clavicles' parent
    /// hangs from a `Hips`/`Pelvis` joint.
    pub spine_spread: bool,
    /// Hair chain blend half-width as a fraction of the segment length.
    /// Default 0.25.
    pub hair_blend: f32,
    /// Optional smoothing after the solve.
    pub smoothing: Smoothing,
    /// Options for shells weighted by transfer from the body.
    pub transfer: TransferOptions,
    /// Above this Cholesky peak (bytes) the solver switches to PCG.
    /// Default 48 MiB.
    pub max_factor_bytes: usize,
    /// Bone segments tested for visibility per vertex, nearest first.
    /// Default 6.
    pub visibility_candidates: u8,
}

impl AutoWeightsOptions {
    /// The finger profile for runtimes that apply hlab's corrective shapes
    /// (three.js / Partii, Godot, Blender): the default plus
    /// [`Self::finger_root_smoothing`] 32, [`Self::finger_axial_widen`] 1 and
    /// [`Self::finger_thumb_base`] 0.25 (design §17: hlab's thumb band gate).
    /// All three act on dense finger chains only (3+ rings per phalanx: game,
    /// hero and full hands), so phone hands come out identical to the
    /// default when the weights are solved on the phone mesh itself. A
    /// phone tier reduced from a full-density body weighted with this
    /// preset inherits its changes (hlab's pipeline). Build the plain glTF export for engines without the
    /// correctives (Unity, Unreal, raw glTF) with [`Self::default`]: hlab
    /// solves weights once per generate run, so each correctives tier uses
    /// this preset and the plain export (and `hlab new --lods`, all levels
    /// from one run) uses the default, at no extra cost.
    ///
    /// Council 8 (blind, hlab grip_fist and the bend tests, rebuilt
    /// correctives): game ours 23, hlab 1; hero tier ours 20, hlab 3, tie 1.
    /// In plain skinning it loses the grip fist (0-9-3), hence not the
    /// default (design §14).
    pub fn for_correctives_runtime() -> Self {
        AutoWeightsOptions {
            finger_root_smoothing: 32,
            finger_axial_widen: 1.0,
            finger_thumb_base: 0.25,
            ..Self::default()
        }
    }
}

impl Default for AutoWeightsOptions {
    fn default() -> Self {
        AutoWeightsOptions {
            method: Method::Auto,
            max_influences: 4,
            min_weight: 0.01,
            heat_c: 1.0,
            unattached_fallback_ratio: 0.02,
            weld_epsilon_rel: 1e-5,
            joint_roles: None,
            body_shells: None,
            rigid_shells: Vec::new(),
            finger_blend: 0.5,
            finger_dorsal_shift: 0.75,
            finger_smoothing: 4,
            finger_tip_lag: 0.3,
            finger_palm_shift: 0.0,
            finger_root_smoothing: 0,
            finger_root_cos: -0.4,
            finger_palm_widen: 0.0,
            finger_axial_widen: 0.0,
            finger_axial_widen_distal: -1.0,
            finger_sparse_tip_lag: -1.0,
            finger_sparse_base_shift: 0.0,
            finger_sparse_root_smoothing: 0,
            finger_thumb_base: 0.5,
            shoulder_style: ShoulderStyle::Heat,
            shoulder_smoothing: 0,
            sleeve_hand_cap: SLEEVE_HAND_CAP,
            twist_ramp: (0.15, 0.85),
            hip_crease: true,
            clavicle_sternum: true,
            face_jaw: true,
            spine_spread: true,
            hair_blend: 0.25,
            smoothing: Smoothing::default(),
            // Garment shells stand off the body: blend the body's weights
            // under loose cloth (design §13, the cuff fold).
            transfer: TransferOptions {
                loose_blend: 1.0,
                ..TransferOptions::default()
            },
            max_factor_bytes: 48 << 20,
            visibility_candidates: 6,
        }
    }
}
