//! Cloth simulation on the CPU: extended position-based dynamics (XPBD).
//!
//! A [`ClothSim`] turns a mesh into a cloth: every vertex gets a mass from
//! its share of the surface (`density`, kg/m²), every edge a stretch
//! constraint, every quad's two diagonals a shear constraint and every pair
//! of triangles sharing an edge a bending (dihedral angle) constraint. Each
//! frame is split into small substeps, each with a single constraint pass:
//! "Small Steps in Physics Simulation" (Macklin, Storey, Lu, Terdiman,
//! Chentanez, Jeschke, Müller; SCA 2019) on top of XPBD (Macklin, Müller,
//! Chentanez, "XPBD: Position-Based Simulation of Compliant Constrained
//! Dynamics", MIG 2016). Stiffness is given in physical units and turned
//! into per-constraint compliance, so a finer mesh of the same cloth hangs
//! the same way:
//!
//! - stretch and shear: membrane stiffness in N/m (`k = Y·A_e / L²` per
//!   edge, with `A_e` the edge's share of the surface);
//! - bending: bending stiffness in N·m, per hinge `k = 6·B·|e|² / (A₁+A₂)`
//!   (the discrete-shells hinge weight of Grinspun, Hirani, Desbrun,
//!   Schröder, SCA 2003), on the dihedral angle with the gradients of
//!   Bridson, Marino, Fedkiw (SCA 2003).
//!
//! Pinned vertices stay where they are. Each free vertex also gets a
//! long-range attachment to its nearest pin (Kim, Chentanez, Müller, "Long
//! Range Attachments", SCA 2012): it may not get further from the pin than
//! its rest distance along the cloth plus a slack (10 % by default), which
//! keeps a hanging sheet from stretching away under its own weight however
//! many vertices it has, while it still stretches where it must (the top
//! edge of a sheet hung from two corners, sagging between them).
//!
//! Collisions are against static [`ClothCollider`]s: after the constraint
//! pass, a point closer than `thickness` to a collider is pushed out along
//! the surface's pseudo-normal, with Coulomb friction on the tangential
//! motion of that substep (Macklin, Müller, Chentanez, Kim, "Unified
//! Particle Physics for Real-Time Applications", SIGGRAPH 2014).
//!
//! **Moving colliders** ([`ClothSim::step_frame_moving`]): a collider can
//! take a new pose every frame (a skinned body walking); within the frame
//! it moves linearly, its contact planes move with it and friction acts on
//! the cloth's speed *relative* to the surface, so the cloth is carried
//! along instead of left behind or passed through. Pinned vertices can be
//! bound to a moving collider's surface ([`ClothSim::bind_pins`]: a
//! waistband or a collar), at their barycentric point and offset in the
//! triangle's frame at binding, and follow it exactly every substep.
//!
//! **Checking the result.** [`ClothSim::report`] gives the strain (the
//! largest and 95th-percentile `|length / rest - 1|`, the most stretched
//! and most compressed edge, and the [`WORST_EDGES`] worst edges with
//! their vertices, so a caller can see where), speeds, rest and
//! penetrations; [`crossings`] lists the face pairs of a mesh that pass
//! through each other (BVH broad phase, sign tests with an error bound).
//!
//! **Determinism.** Constraints are coloured once (greedy, in index order)
//! so no two constraints of one colour share a vertex, and solved colour by
//! colour in a fixed order; collision is per vertex. The result is the same
//! bit for bit for any thread count, and on wasm32 (`f32` arithmetic only,
//! angles through `libm`).

pub mod budget;
mod collide;
mod crossings;
mod feature;
pub mod presets;
#[cfg(feature = "modifiers")]
mod look;
mod rest;
mod selfcol;
mod target;
mod shape;
mod untangle;
pub mod shape_metrics;
mod state;
#[cfg(feature = "gpu")]
pub mod gpu;

pub use collide::{ClothCollider, ColliderHit, UnionError, MAX_UNION_SHELLS};
pub use crossings::{
    crossings, crossings_capped, crossings_triangles, crossings_triangles_capped, Crossings, CROSSING_MAX_TESTS,
    CROSSING_VISITS_PER_TEST,
};
pub use state::{strain_report, ClothState, StrainReport};
pub use presets::{fabric_preset, FabricPreset, FABRIC_PRESETS};
pub use rest::{BendModel, ClothRest, RestBend, RestMeasures, RestMetric, RestPanels, SeamLength};
pub use target::{ClothTarget, TargetDistance};
pub use untangle::{untangle, UntangleOptions, UntangleReport};
#[cfg(all(feature = "modifiers", feature = "gltf", feature = "face"))]
pub use look::look_frames_glb;
#[cfg(feature = "modifiers")]
pub use look::{apply_look, look_frames, ClothLook, LookError, LookNormals, MAX_LOOK_LEVELS};
/// Most vertices self-collision excludes around one vertex beyond its
/// direct neighbours (the deeper rings).
pub const SELF_RING_CAP: usize = selfcol::RING_CAP;
/// Most candidate triangles one vertex keeps with
/// [`SelfExclusion::Rest`] (the nearest at each list build).
pub const SELF_REST_CANDIDATES: usize = selfcol::REST_CAND_CAP;
use collide::SurfaceBinding;

use std::borrow::Borrow;
use std::cmp::Ordering;
use std::collections::{BinaryHeap, HashMap};

use crate::math::{add, cross, dot, length, scale, sub, Point3, Vec3};
use crate::mesh::Mesh;
use crate::MAX_COORDINATE;

/// Most substeps per frame.
pub const MAX_SUBSTEPS: u32 = 256;
/// Most frames one simulation runs.
pub const MAX_FRAMES: u32 = 100_000;
/// Most colours the greedy colouring opens; constraints that would need
/// more are solved one by one after the coloured ones (still deterministic).
const MAX_COLORS: usize = 128;

/// Physical setup and solver settings of a cloth simulation. Units: metres,
/// kilograms, seconds.
#[derive(Clone, Debug, PartialEq)]
#[non_exhaustive]
pub struct ClothOptions {
    /// Gravity (m/s²). Default `[0, -9.81, 0]` (Y up).
    pub gravity: Vec3,
    /// Mass per area (kg/m²). Default 0.15 (a cotton shirting).
    pub density: f32,
    /// Membrane stretch stiffness (N/m). Default 5000.
    pub stretch: f32,
    /// Shear stiffness of quad diagonals (N/m). Default 500.
    pub shear: f32,
    /// Bending stiffness (N·m). Default 1e-5 (cotton: a bending length of
    /// about 2 cm).
    pub bend: f32,
    /// Velocity damping (1/s): speeds fall by `exp(-damping·t)` with no
    /// other force. Default 1.
    pub damping: f32,
    /// Collision distance kept from colliders (m). Default 0.005. Stiff
    /// cloth with shape matching (and no self-collision) rests between half
    /// and the whole of it from a collider (see `shape_stiffness`).
    pub thickness: f32,
    /// Coulomb friction coefficient against colliders. Default 0.5.
    pub friction: f32,
    /// Frames per second. Default 24.
    pub fps: f32,
    /// Substeps per frame. Default 32.
    pub substeps: u32,
    /// Stretch and shear sweeps per substep, alternating direction (default
    /// 8). The benchmark's 1 m sheet hanging at rest from two corners
    /// stretches 2.5 % (p95) with 4, 1.9 % with 6 and 1.5 % with 8, against
    /// Blender's 1.9 %.
    pub stretch_iterations: u32,
    /// Long-range attachments to the nearest pin (default on).
    pub attachments: bool,
    /// Replace surface attachments with taut one-sided tethers to the
    /// nearest pin in the start pose (Euclidean distance, no slack).
    /// Independent of `attachments`, off by default. Setup costs O(free × pins).
    pub euclidean_tethers: bool,
    /// How far past its rest distance from the pin an attachment lets a
    /// vertex go (0.1 = 10 %, the default). Attachments stop runaway
    /// stretch; at 0 they make the cloth inextensible away from its pins,
    /// so a sheet hung from two corners cannot sag between them.
    pub attachment_slack: f32,
    /// The cloth counts as at rest once the root-mean-square speed of its
    /// free vertices stays below this (m/s) for three frames in a row.
    /// Default 0.01.
    pub rest_speed: f32,
    /// Self-collision (default off, opt-in): every vertex stays
    /// `min(thickness, 0.4 x mean edge)` from the triangles not within four
    /// links of it, with `friction` against them; where the cloth has
    /// already passed through itself it lets go. Up to about 3x the time
    /// where the cloth moves unevenly. On the benchmark's table cloth and
    /// sphere drape it leaves fewer crossing face pairs than without it,
    /// but more than Blender's self-collision (bench-blender/README.md,
    /// "Self-collision after selfcol-skip").
    pub self_collision: bool,
    /// Which vertex-triangle pairs self-collision leaves out (default
    /// [`SelfExclusion::Rings`], as before). [`SelfExclusion::Rest`] tests
    /// the near neighbours too, so a crease folding one to three edges
    /// over itself is held apart. No effect without `self_collision`.
    pub self_exclusion: SelfExclusion,
    /// Per-vertex bending stiffness multipliers, indexed by vertex slot
    /// (empty, the default: 1 everywhere). A hinge's stiffness is `bend`
    /// times the mean of its four vertices' scales, so a stiffened region
    /// (a cap's interfaced front panels) and a soft one meet with the mean
    /// on the seam between them. Values in `[0, 1e6]`.
    pub bend_scale: Vec<f32>,
    /// Per-vertex stretch and shear stiffness multipliers, indexed by
    /// vertex slot (empty, the default: 1 everywhere). An edge's or
    /// diagonal's stiffness is `stretch` (`shear`) times the mean of its two
    /// vertices' scales. Values in `[0, 1e6]`. The long-range attachments
    /// to pins ([`ClothOptions::attachments`]) are not scaled.
    pub stretch_scale: Vec<f32>,
    /// Constraint iterations per substep (default 1): each runs shape
    /// matching, the `stretch_iterations` stretch sweeps, the bending pass
    /// and the bend links, with every constraint's XPBD multiplier
    /// kept over the substep, so more iterations converge further without
    /// stiffening. 1 is the solver as before, bit for bit. For stiff cloth
    /// (hats, structured crowns), more iterations at fewer substeps.
    pub solver_iterations: u32,
    /// Per-vertex shape-matching stiffness (1/s², per unit mass; empty,
    /// the default: off): vertices with a value above 0 are covered by
    /// overlapping clusters of radius `shape_radius` that each pull their
    /// vertices towards the cluster's best rigid fit of its rest shape
    /// (Müller et al., "Meshless Deformations Based on Shape Matching",
    /// SIGGRAPH 2005), so a brim or a structured crown holds its modelled
    /// shape with few substeps. Measured at 8 substeps (tests_stiff.rs): a
    /// 10 cm strip clamped at one end (bend 1e-3) drops 3.6 mm at 1e5 and
    /// 2.6 mm at 1e7, against 98 mm without; a cap
    /// (examples/cloth_cap.rs) holds its back panels without ripples (no
    /// curvature sign changes), its front within 0.3 mm of its modelled
    /// shape and its strain under 2 % from 3e4 up, the same at 2.2k, 5.1k
    /// and 10.6k vertices (tests/cloth_stiff_res.rs). The sag does not
    /// fall as `1 / s`: past about 1e5 it is set by the stretch and
    /// bending passes, not the clusters. With shape matching, a stretch
    /// sweep and a contact pass to half the `thickness` follow each
    /// substep's contact pass, so touching cloth rests between half and the
    /// whole thickness from a collider. With `self_collision` they do not
    /// run, and the strain where the cloth touches a collider grows on
    /// finer meshes (about as 1 / edge). Values in `[0, 1e9]`.
    pub shape_stiffness: Vec<f32>,
    /// Radius of the smallest shape-matching clusters (m; 0, the default:
    /// a tenth of the square root of the stiff vertices' rest area, so the
    /// same clusters at any mesh resolution: 23 mm on a cap's crown, the
    /// third level spanning it; a radius below one mean rest edge is
    /// raised to it). Larger clusters hold bigger regions rigid. Set it to
    /// 4 mean edges for the cluster sizes of earlier releases. The same
    /// result at any resolution holds without `self_collision` only (see
    /// `shape_stiffness`).
    pub shape_radius: f32,
    /// Shape-matching cluster sizes (default 3): `shape_radius`, then 3x,
    /// 9x, ... larger, solved coarsest first, so a whole stiff region is
    /// held as well as its local shape. Values 1..=4.
    pub shape_levels: u32,
    /// Chebyshev acceleration of the constraint iterations (Wang, "A
    /// Chebyshev Semi-Iterative Approach for Accelerating Projective and
    /// Position-based Dynamics", SIGGRAPH Asia 2015): the estimated
    /// spectral radius in `[0, 1)`; 0 (the default) is off. Needs
    /// `solver_iterations` of 3 or more (refused otherwise). It extrapolates positions only,
    /// not the XPBD multipliers.
    pub chebyshev_rho: f32,
    /// Bend links (N/m; 0, the default: none): distance constraints
    /// between the two vertices opposite each bending hinge and between
    /// the ends of straight two-edge paths, which resist folding of a
    /// curved rest shape at first order (Provot's flexion springs; Choi
    /// and Ko 2002). Scaled per vertex by `bend_scale`. Their rest
    /// lengths follow the start shape (with [`ClothSim::with_rest`], the
    /// rest's `shape` if given), not a pattern rest.
    pub bend_links: f32,
    /// A weak pull towards a target surface (`None`, the default: off):
    /// each substep every free vertex within the target's `max_dist` of
    /// it is drawn towards its closest point by a critically damped
    /// spring along that direction (rate `strength · weight`, 1/s), before
    /// the contact pass, so a garment settles inside a given outside shape
    /// while its own lengths and bending make its folds (see
    /// [`ClothTarget`]). [`ClothReport::target_distance`] says how close
    /// it came. CPU only.
    pub target: Option<ClothTarget>,
    /// Collider feature contact (default off, opt-in): sharp collider
    /// edges (faces meeting at more than 30°), open borders and
    /// non-manifold edges are sampled into points (at most half the
    /// cloth's mean rest edge apart), and each is kept `thickness` off the
    /// cloth's triangles on the side it is on, so a table's rim, a box's
    /// corner or a thin layer's hem cannot pass between the cloth's
    /// vertices. Static colliders only (a moving collider's features are
    /// not contacts); no friction of its own; CPU only. With it off the
    /// simulation is the same, bit for bit.
    pub edge_contact: bool,
}

/// Which vertex-triangle pairs self-collision leaves out
/// ([`ClothOptions::self_exclusion`]).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
#[non_exhaustive]
pub enum SelfExclusion {
    /// Every triangle touching a vertex within four stretch or shear links
    /// (the default, as before): the cloth's own shape is never a contact,
    /// but a fold tighter than about four edges is left to bending, and a
    /// crease can pass through itself there.
    #[default]
    Rings,
    /// Only the triangles holding the vertex, or a vertex closer to it
    /// than the contact distance at rest, measured along the mesh edges at
    /// their rest lengths (the rest-state exclusion of Bridson, Fedkiw,
    /// Anderson, "Robust Treatment of Collisions, Contact and Friction for
    /// Cloth Animation", SIGGRAPH 2002, by corner): near neighbours one to
    /// three edges away are contacts, so a crease folding onto itself is
    /// held a contact distance apart. Measured along the cloth, so it
    /// works with a pattern rest and a start already folded. On an even
    /// mesh (edges longer than the contact distance) only a vertex's own
    /// triangles are left out. More candidate pairs (each vertex has its
    /// nearby triangles in its list), so self-collision costs more (on
    /// the crease benchmark 1.15 to 1.5x the ring exclusion's time per
    /// frame while draping). A vertex keeps at most
    /// [`SELF_REST_CANDIDATES`] candidates, the nearest when its list is
    /// built, which bounds memory and work on any mesh. Where more
    /// triangles than that are within reach (a vertex where many layers
    /// meet, or a mesh far finer along one direction than its contact
    /// edge, like a fan of long slivers), the farther ones are not
    /// contacts until the next build, and a layer can pass through there.
    /// A pair the cap leaves out also loses its side history (which side
    /// of the triangle the vertex was on), so if the vertex crosses the
    /// triangle while the pair is out, the next build that takes the pair
    /// back records the crossed side as its own and holds it there.
    Rest,
}

impl Default for ClothOptions {
    fn default() -> Self {
        ClothOptions {
            gravity: [0.0, -9.81, 0.0],
            density: 0.15,
            stretch: 5000.0,
            shear: 500.0,
            bend: 1e-5,
            damping: 1.0,
            thickness: 0.005,
            friction: 0.5,
            fps: 24.0,
            substeps: 32,
            stretch_iterations: 8,
            attachments: true,
            euclidean_tethers: false,
            attachment_slack: 0.1,
            rest_speed: 0.01,
            self_collision: false,
            self_exclusion: SelfExclusion::Rings,
            bend_scale: Vec::new(),
            stretch_scale: Vec::new(),
            solver_iterations: 1,
            shape_stiffness: Vec::new(),
            shape_radius: 0.0,
            shape_levels: 3,
            chebyshev_rho: 0.0,
            bend_links: 0.0,
            target: None,
            edge_contact: false,
        }
    }
}

/// Why a cloth simulation could not run.
#[derive(Clone, Debug, PartialEq)]
#[non_exhaustive]
pub enum ClothError {
    /// The mesh has no faces.
    NoFaces,
    /// An option is out of range: its name and what is wrong.
    BadOption(&'static str, String),
    /// A pinned vertex id is not a live vertex.
    BadPin(u32),
    /// Positions became non-finite or left the coordinate limit at this
    /// frame (stiffness too high for the substeps, or a bad collider).
    Unstable {
        /// The frame (1-based) where it happened.
        frame: u32,
    },
}

impl std::fmt::Display for ClothError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            ClothError::NoFaces => write!(f, "the mesh has no faces"),
            ClothError::BadOption(k, why) => write!(f, "{k}: {why}"),
            ClothError::BadPin(v) => write!(f, "pinned vertex {v} is not a live vertex"),
            ClothError::Unstable { frame } => write!(
                f,
                "the simulation blew up at frame {frame}; use more substeps or lower stiffness"
            ),
        }
    }
}

impl std::error::Error for ClothError {}

impl ClothOptions {
    /// Checks every option's range.
    pub fn validate(&self) -> Result<(), ClothError> {
        if let Some(t) = &self.target {
            t.validate()?;
        }
        let bad = |k: &'static str, why: String| Err(ClothError::BadOption(k, why));
        let nonneg = |k: &'static str, x: f32, max: f32| -> Result<(), ClothError> {
            if !(x.is_finite() && (0.0..=max).contains(&x)) {
                return bad(k, format!("must be in [0, {max}], got {x}"));
            }
            Ok(())
        };
        if self.gravity.iter().any(|g| !g.is_finite() || g.abs() > 1e4) {
            return bad(
                "gravity",
                "each component must be finite, |g| <= 10000".into(),
            );
        }
        if !(self.density >= 1e-6 && self.density <= 1e4) {
            return bad(
                "density",
                format!("must be in [1e-6, 10000], got {}", self.density),
            );
        }
        nonneg("stretch", self.stretch, 1e12)?;
        nonneg("shear", self.shear, 1e12)?;
        nonneg("bend", self.bend, 1e6)?;
        nonneg("damping", self.damping, 1e4)?;
        nonneg("thickness", self.thickness, 1e3)?;
        nonneg("friction", self.friction, 100.0)?;
        if !(self.fps >= 1e-3 && self.fps <= 1e4) {
            return bad(
                "fps",
                format!("must be in [0.001, 10000], got {}", self.fps),
            );
        }
        if self.substeps == 0 || self.substeps > MAX_SUBSTEPS {
            return bad(
                "substeps",
                format!("must be in 1..={MAX_SUBSTEPS}, got {}", self.substeps),
            );
        }
        if self.stretch_iterations == 0 || self.stretch_iterations > 64 {
            return bad(
                "stretch_iterations",
                format!("must be in 1..=64, got {}", self.stretch_iterations),
            );
        }
        nonneg("rest_speed", self.rest_speed, 1e3)?;
        nonneg("attachment_slack", self.attachment_slack, 10.0)?;
        for (k, v) in [("bend_scale", &self.bend_scale), ("stretch_scale", &self.stretch_scale)] {
            if let Some(x) = v.iter().find(|x| !(x.is_finite() && (0.0..=1e6).contains(*x))) {
                return bad(k, format!("each scale must be in [0, 1e6], got {x}"));
            }
        }
        if let Some(x) = self.shape_stiffness.iter().find(|x| !(x.is_finite() && (0.0..=1e9).contains(*x))) {
            return bad("shape_stiffness", format!("each value must be in [0, 1e9], got {x}"));
        }
        if self.solver_iterations == 0 || self.solver_iterations > 64 {
            return bad(
                "solver_iterations",
                format!("must be in 1..=64, got {}", self.solver_iterations),
            );
        }
        nonneg("shape_radius", self.shape_radius, 1e3)?;
        if self.shape_levels == 0 || self.shape_levels > 4 {
            return bad("shape_levels", format!("must be in 1..=4, got {}", self.shape_levels));
        }
        nonneg("bend_links", self.bend_links, 1e12)?;
        if !(self.chebyshev_rho.is_finite() && (0.0..1.0).contains(&self.chebyshev_rho)) {
            return bad("chebyshev_rho", format!("must be in [0, 1), got {}", self.chebyshev_rho));
        }
        if self.chebyshev_rho > 0.0 && self.solver_iterations < 3 {
            return bad(
                "chebyshev_rho",
                format!("needs solver_iterations of 3 or more, got {}", self.solver_iterations),
            );
        }
        Ok(())
    }
}

#[derive(Clone, Copy, Debug, Default)]
struct Stretch {
    i: u32,
    j: u32,
    rest: f32,
    /// `1 / (w_i + w_j + α / h²)` with the compliance `α` (1/stiffness):
    /// constant for a simulation, so worked out once.
    inv_denom: f32,
    /// `α / h²`: the XPBD compliance term, with the impulse accumulated
    /// over the substep's iterations, so the stiffness does not grow with
    /// the iteration count.
    at: f32,
}

#[derive(Clone, Copy, Debug)]
struct Bend {
    /// Opposite vertices `x1`, `x2`, then the hinge edge `x3`, `x4`.
    v: [u32; 4],
    rest: f32,
    alpha: f32,
}

/// Bending of a hinge that is flat at rest: the isometric bending model
/// (Bergou, Wardetzky, Harmon, Zorin, Grinspun, "A Quadratic Bending Model
/// for Inextensible Surfaces", SGP 2006). `K = Σ c_k x_k` with cotangent
/// weights fixed at rest is zero while the hinge is flat and `|K| = |e| θ`
/// for a small fold, so the vector constraint `K = 0` with `k = 6B/(A₁+A₂)`
/// bends like the dihedral one at a fraction of its cost (no square roots
/// or angles).
#[derive(Clone, Copy, Debug)]
struct Iso {
    /// Same vertex order as [`Bend::v`].
    v: [u32; 4],
    c: [f32; 4],
    /// `-1 / (Σ c_m² w_m + α / h²)`, worked out once.
    neg_inv_denom: f32,
    /// `α / h²` (for the XPBD multiplier of `solver_iterations` above 1).
    at: f32,
}

/// Hinges whose rest angle is below this (radians) use [`Iso`].
const FLAT_REST: f32 = 1e-3;

#[derive(Clone, Copy, Debug)]
struct Attach {
    v: u32,
    pin: u32,
    dist: f32,
}

/// Constraints sorted by colour, with each colour's range.
#[derive(Clone, Debug, Default)]
struct Colored<T> {
    items: Vec<T>,
    ranges: Vec<(usize, usize)>,
    /// Start of the overflow range (items past [`MAX_COLORS`] colours,
    /// which may share vertices): always solved one by one.
    #[cfg_attr(not(feature = "rayon"), allow(dead_code))]
    serial_from: usize,
}

fn color<T>(mut items: Vec<T>, verts: impl Fn(&T) -> [u32; 4], n: usize) -> Colored<T> {
    let mut mask = vec![0u128; n];
    let mut col = vec![0u8; items.len()];
    let mut count = vec![0usize; MAX_COLORS + 1];
    for (k, it) in items.iter().enumerate() {
        let vs = verts(it);
        let used = vs
            .iter()
            .filter(|&&v| v != u32::MAX)
            .fold(0u128, |m, &v| m | mask[v as usize]);
        let c = (!used).trailing_zeros() as usize; // MAX_COLORS when full
        col[k] = c as u8;
        count[c] += 1;
        if c < MAX_COLORS {
            for &v in vs.iter().filter(|&&v| v != u32::MAX) {
                mask[v as usize] |= 1u128 << c;
            }
        }
    }
    let mut start = vec![0usize; MAX_COLORS + 2];
    for c in 0..=MAX_COLORS {
        start[c + 1] = start[c] + count[c];
    }
    let ranges = (0..=MAX_COLORS)
        .filter(|&c| count[c] > 0)
        .map(|c| (start[c], start[c + 1]))
        .collect();
    let serial_from = start[MAX_COLORS];
    let mut fill = start;
    // Assign destinations in input order to preserve the solver's stable
    // ordering. Permute in place with one index per constraint instead of
    // allocating another full set of bend/iso constraints.
    drop(mask);
    let mut dest: Vec<usize> = col
        .into_iter()
        .map(|c| {
            let next = &mut fill[c as usize];
            *next += 1;
            *next - 1
        })
        .collect();
    for i in 0..items.len() {
        while dest[i] != i {
            let j = dest[i];
            items.swap(i, j);
            dest.swap(i, j);
        }
    }
    Colored {
        items,
        ranges,
        serial_from,
    }
}

/// Summary of a simulation so far.
#[derive(Clone, Debug, Default, PartialEq)]
#[non_exhaustive]
pub struct ClothReport {
    /// Frames simulated.
    pub frames: u32,
    /// Simulated time (s).
    pub seconds: f32,
    /// The first frame of the three-frame run below `rest_speed`, if the
    /// cloth came to rest.
    pub rest_frame: Option<u32>,
    /// True when p95 absolute edge strain exceeds 10% at base stretch
    /// stiffness ≥ 10,000 N/m. A convergence heuristic, not a load model.
    pub high_strain: bool,
    /// RMS free vertex displacement between frame endpoints divided by
    /// frame duration (m/s). Rest ignores within-frame contact oscillation.
    pub rms_speed: f32,
    /// Fastest free vertex at the last frame (m/s).
    pub max_speed: f32,
    /// Largest distance a vertex moved in one substep over the whole run
    /// (from the fastest speed seen at a frame's end). Beyond half the
    /// collider `thickness` a vertex may pass through a thin collider.
    pub max_substep_move: f32,
    /// Largest stretch of a mesh edge against its rest length (0.01 = 1 %).
    pub max_strain: f32,
    /// 95th percentile of the edges' stretch.
    pub p95_strain: f32,
    /// Largest positive strain of a mesh edge (`length / rest - 1`; 0.01 =
    /// 1 % longer than at rest; 0 if no edge is longer).
    pub max_stretch: f32,
    /// Most negative strain of a mesh edge (-0.01 = 1 % shorter than at
    /// rest; 0 if no edge is shorter). `max_strain` is the larger of
    /// `max_stretch` and `-max_compression`.
    pub max_compression: f32,
    /// The edges furthest from their rest length, stretched or compressed
    /// ([`WORST_EDGES`] from [`ClothSim::report`], any number from
    /// [`ClothSim::report_worst`]): largest `|strain|` first, ties in
    /// vertex order.
    pub worst_edges: Vec<EdgeStrain>,
    /// Vertices inside a collider (behind its surface).
    pub penetrations: usize,
    /// Deepest of them (m).
    pub max_penetration: f32,
    /// Pinned vertices.
    pub pinned: usize,
    /// Pinned vertices that moved (always 0: pins are exact).
    pub pins_moved: usize,
    /// With a target ([`ClothOptions::target`], strength above 0): how far
    /// the free vertices are from its surface.
    pub target_distance: Option<TargetDistance>,
}

/// One mesh edge of a cloth against its rest length (see
/// [`ClothReport::worst_edges`]).
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct EdgeStrain {
    /// The edge's vertices (mesh vertex ids, in mesh edge order).
    pub a: u32,
    /// The other vertex.
    pub b: u32,
    /// Rest length (m): the edge's length in the mesh the simulation was
    /// built from.
    pub rest: f32,
    /// Length now (m).
    pub length: f32,
    /// `length / rest - 1`: positive stretched, negative compressed.
    pub strain: f32,
}

/// Worst edges [`ClothSim::report`] lists.
pub const WORST_EDGES: usize = 8;

/// A cloth being simulated. Build it from a mesh, step it frame by frame
/// (or [`ClothSim::run`]), then [`ClothSim::write_back`] the positions.
#[derive(Clone, Debug)]
pub struct ClothSim {
    opts: ClothOptions,
    /// Current, start-of-substep and pin positions, by vertex slot.
    x: Vec<Point3>,
    prev: Vec<Point3>,
    frame_start: Vec<Point3>,
    pin_pos: Vec<Point3>,
    /// Moving colliders and surface-bound pins (`None` until used).
    motion: Option<Box<SimMotion>>,
    v: Vec<Vec3>,
    /// Inverse mass; 0 for pinned and dead slots.
    w: Vec<f32>,
    free: Vec<u32>,
    pinned: Vec<u32>,
    /// Stretch and shear constraints in mesh order (swept, not coloured).
    stretch: Vec<Stretch>,
    /// Stretch blocks by colour (see [`stretch_blocks`]).
    blocks: Vec<Vec<Block>>,
    /// The blocks are the small-cloth ones, swept interleaved.
    small_blocks: bool,
    /// Impulse each stretch constraint has applied in this substep (XPBD's
    /// λ), so the stiffness does not grow with the iteration count.
    lam: Vec<f32>,
    /// Direction of the next stretch sweep.
    sweep_back: bool,
    bend: Colored<Bend>,
    iso: Colored<Iso>,
    attach: Vec<Attach>,
    /// Mesh edges (not shear diagonals) with their rest lengths, for strain.
    edges: Vec<(u32, u32, f32)>,
    frame: u32,
    slow_frames: u32,
    slow_substep_frames: u32,
    rest_frame: Option<u32>,
    rms_speed: f32,
    max_speed: f32,
    /// Fastest speed seen at any frame's end (m/s).
    peak_speed: f32,
    scratch: Scratch,
    /// Contact planes, refreshed every [`PLANE_REFRESH`] substeps: for
    /// free vertex `k` and collider `c`, entry `k * colliders + c` is the
    /// closest surface point and the direction leaving the surface there,
    /// if the collider was within `plane_reach[k]` of `plane_from[k]`. A
    /// vertex that moves further than that falls back to a full query.
    planes: Vec<Option<(Point3, Vec3)>>,
    /// Second contact planes, beside `planes`: the closest surface facing
    /// away from the first plane (a concave crease; see
    /// `collide::SECOND_PLANE_COS`), only where the first exists.
    planes2: Vec<Option<(Point3, Vec3)>>,
    plane_from: Vec<Point3>,
    plane_reach: Vec<f32>,
    /// Self-collision, when on (see `selfcol`).
    selfc: Option<selfcol::SelfCollision>,
    /// The opt-in stiff-cloth solver parts (`None`: off).
    stiff: Option<Box<Stiff>>,
    /// Collider feature contact, when on (see `feature`).
    feat: Option<Box<feature::FeatureContact>>,
    /// Fingerprint of the cloth's build (slots, masses, pins, edges and
    /// constraints with their rest values), so [`ClothSim::restore`] refuses
    /// a state of another cloth with the same counts.
    topo: u64,
    /// The pull towards a target surface (`None`: off).
    target: Option<Box<target::TargetPull>>,
}

/// State of the opt-in stiff-cloth options (`solver_iterations` above 1,
/// shape matching, bend links, Chebyshev acceleration).
#[derive(Clone, Debug, Default)]
struct Stiff {
    /// Bending and flat-hinge multipliers this substep (iterations > 1).
    lam_bend: Vec<f32>,
    lam_iso: Vec<Vec3>,
    /// Bend links, coloured, and their multipliers.
    links: Colored<Stretch>,
    lam_links: Vec<f32>,
    shape: Option<shape::ShapeMatch>,
    /// Chebyshev: the two previous iterates of the free vertices.
    cheb: [Vec<Point3>; 2],
    /// Contact pushes of the in-loop contact passes this substep, per
    /// free vertex (depth-weighted normal, depth, depth-weighted surface
    /// velocity), added to the last pass's for friction.
    contact: Vec<(Vec3, f32, Vec3)>,
    /// Per vertex slot: its weight multiplier in the shape-matching fit,
    /// [`SHAPE_CONTACT_WEIGHT`] while in contact (at the last contact
    /// pass), else 1; empty without shape matching.
    boost: Vec<f32>,
}

/// Mass scaling for contact in shape matching: a vertex in contact weighs
/// this much more in its clusters' fits, so a collider's push moves the
/// whole stiff region (a hat's band lifts the hat) instead of being undone
/// by the fit (the push of one ring of a hat's vertices would otherwise
/// lift it by that ring's share of the mass). After the mass scaling of
/// Müller, Macklin, Chentanez, Jeschke, Kim, "Unified Particle Physics for
/// Real-Time Applications" (SIGGRAPH 2014), and the shock propagation of
/// Guendelman, Bridson, Fedkiw (SIGGRAPH 2003).
pub(crate) const SHAPE_CONTACT_WEIGHT: f32 = 100.0;

/// The stretch sweep that follows the substep's contact pass (shape
/// matching only) draws a vertex that pass pushed back along its push by at
/// most `1 - SWEEP_SKIN` of `thickness`, and the contact pass after it
/// pushes vertices out to this fraction of the thickness: a touching vertex
/// may settle into the contact skin, and the pass does not undo it (a pass to the full thickness puts the 1 / edge strain back:
/// 2.4 % against 0.9 % on the 2.2k-vertex cap's band).
pub(crate) const SWEEP_SKIN: f32 = 0.5;

/// The default smallest shape-matching radius over the square root of the
/// stiff vertices' area ([`ClothOptions::shape_radius`] 0): a tenth, so on a
/// cap's crown (0.053 m²) it is 23 mm, the 4 mean edges of its 2.2k-vertex
/// mesh, at any resolution; the third level (9x) then spans the crown.
pub(crate) const SHAPE_RADIUS_OF_REGION: f64 = 0.1;

impl Stiff {
    /// Marks the free vertices the last contact pass pushed.
    fn mark_contacts(&mut self, free: &[u32], collide: &[(Point3, Vec3, f32, Vec3)]) {
        if self.boost.is_empty() {
            return;
        }
        for (&i, c) in free.iter().zip(collide) {
            self.boost[i as usize] = if c.2 > 0.0 { SHAPE_CONTACT_WEIGHT } else { 1.0 };
        }
    }

    /// Also marks the free vertices a second contact pass pushed (keeps
    /// the marks of the first).
    fn mark_more_contacts(&mut self, free: &[u32], collide: &[(Point3, Vec3, f32, Vec3)]) {
        if self.boost.is_empty() {
            return;
        }
        for (&i, c) in free.iter().zip(collide) {
            if c.2 > 0.0 {
                self.boost[i as usize] = SHAPE_CONTACT_WEIGHT;
            }
        }
    }

    fn memory_bytes(&self) -> usize {
        self.lam_bend.capacity() * 4
            + self.lam_iso.capacity() * 12
            + self.links.items.capacity() * std::mem::size_of::<Stretch>()
            + self.links.ranges.capacity() * std::mem::size_of::<(usize, usize)>()
            + self.lam_links.capacity() * 4
            + self.shape.as_ref().map_or(0, |s| s.memory_bytes())
            + (self.cheb[0].capacity() + self.cheb[1].capacity()) * 12
            + self.contact.capacity() * 28
            + self.boost.capacity() * 4
    }
}

#[derive(Clone, Copy, PartialEq)]
struct HeapItem(f32, u32);
impl Eq for HeapItem {}
impl PartialOrd for HeapItem {
    fn partial_cmp(&self, o: &Self) -> Option<Ordering> {
        Some(self.cmp(o))
    }
}
impl Ord for HeapItem {
    fn cmp(&self, o: &Self) -> Ordering {
        // Min-heap on distance, then vertex id.
        o.0.total_cmp(&self.0).then(o.1.cmp(&self.1))
    }
}


/// The start of a moving frame: `ClothSim::step_frame_moving`'s first
/// half, binding `$s` (substeps), `$h` (substep length) and `$win` (plane
/// window). A macro rather than a function so the build without `gpu`
/// compiles `step_frame_moving` exactly as one body, as before the GPU
/// backend; the GPU backend uses the halves through `begin_moving_frame`
/// and `run_moving_substeps`.
macro_rules! moving_frame_begin {
    ($sf:ident, $colliders:ident, $poses:ident, $s:ident, $h:ident, $win:ident) => {
        let fdt = 1.0 / $sf.opts.fps;
        if let Some(m) = $sf.motion.as_deref() {
            // Bound pins name a collider by index: it must be in this call.
            if let Some((v, ci, _)) = m.binds.iter().find(|(_, ci, _)| *ci as usize >= $colliders.len()) {
                return Err(ClothError::BadOption(
                    "colliders",
                    format!("pin {v} is bound to collider {ci}, but only {} were given", $colliders.len()),
                ));
            }
        }
        let $s = $sf.opts.substeps;
        let $h = 1.0 / ($sf.opts.fps * $s as f32);
        let mut um = 0.0f32;
        // Plane window length (substeps): each collider moves at most an
        // eighth of its size per window (its thickness, at least twice the
        // cloth's: a flat collider counts as that thick), so contact is
        // never taken against a surface that has jumped past the cloth.
        let th = $sf.opts.thickness;
        let mut $win = PLANE_REFRESH;
        let mut fast = false;
        for (ci, c) in $colliders.iter_mut().enumerate() {
            match $poses.get(ci).copied().flatten() {
                Some(p) => {
                    if !c.begin_motion(p, fdt) {
                        return Err(ClothError::BadOption(
                            "colliders",
                            format!("collider {ci} cannot take this pose (not built to move, wrong vertex count or non-finite)"),
                        ));
                    }
                }
                None => c.hold(),
            }
            let (u, half) = (c.max_speed(), c.half_size().max(th));
            um = um.max(u);
            if u > 0.0 {
                let per = u * $h;
                $win = $win.min(((0.25 * half / per) as u32).max(1));
                fast |= per > 0.25 * half;
            }
        }
        let m = $sf.motion.get_or_insert_with(Default::default);
        m.active = true;
        m.max_speed = um;
        m.fast_frames += fast as u32;
    };
}

/// The substeps and end of a moving frame (the second half; see
/// `moving_frame_begin`). Evaluates to the frame's `Result`.
macro_rules! moving_frame_substeps {
    ($sf:ident, $colliders:ident, $s:ident, $h:ident, $win:ident) => {{
        // [moving colliders] Each plane window starts with the colliders at
        // their pose at that moment; the planes then move with the surface
        // velocity through the window (`shift`).
        let mut step = 0;
        while step < $s {
            let start = step;
            let t0 = start as f32 / $s as f32;
            for c in $colliders.iter_mut() {
                c.set_time(t0);
            }
            $sf.refresh_planes(&*$colliders, $h);
            let end = (start + $win).min($s);
            while step < end {
                let t = (step + 1) as f32 / $s as f32;
                if let Some(m) = $sf.motion.as_deref_mut() {
                    m.shift = (step + 1 - start) as f32 * $h;
                    for (v, ci, b) in &m.binds {
                        if let Some(p) = $colliders[*ci as usize].bound_point(b, t) {
                            $sf.x[*v as usize] = p;
                            $sf.pin_pos[*v as usize] = p;
                        }
                    }
                }
                $sf.substep($h, &*$colliders);
                step += 1;
            }
        }
        for c in $colliders.iter_mut() {
            c.set_time(1.0);
        }
        if let Some(m) = $sf.motion.as_deref_mut() {
            m.active = false;
            m.shift = 0.0;
        }
        $sf.end_frame()
    }};
}

impl ClothSim {
    /// Prepares `mesh` as cloth with the vertices `pinned` held in place,
    /// at rest in the shape it starts in.
    pub fn new(mesh: &Mesh, pinned: &[u32], opts: &ClothOptions) -> Result<ClothSim, ClothError> {
        Self::build(mesh, pinned, opts, None)
    }

    /// Prepares `start` as cloth starting in its shape but at rest in
    /// `rest`: its rest lengths and areas, rest angles and shape-matching
    /// shape (see [`ClothRest`]; a cut garment rests at its pattern's
    /// lengths, flat inside its panels). A rest that does not fit the mesh
    /// (another topology or vertex count) is refused with
    /// `BadOption(field, why)`, `field` naming the [`ClothRest`] field at
    /// fault: `"rest.metric"`, `"rest.edge_lengths"` (a
    /// [`RestMetric::EdgeLengths`] table), `"rest.bend"`,
    /// `"rest.seam_bend"`, `"rest.shape"` or `"rest.length_scale"`. `ClothRest::default()` is the start shape:
    /// the same simulation as [`ClothSim::new`], bit for bit.
    pub fn with_rest(start: &Mesh, rest: &ClothRest, pinned: &[u32], opts: &ClothOptions) -> Result<ClothSim, ClothError> {
        Self::build(start, pinned, opts, Some(rest))
    }

    fn build(mesh: &Mesh, pinned: &[u32], opts: &ClothOptions, rest: Option<&ClothRest>) -> Result<ClothSim, ClothError> {
        opts.validate()?;
        if mesh.num_faces() == 0 {
            return Err(ClothError::NoFaces);
        }
        let n = mesh.vertex_slots();
        for (k, v) in [
            ("bend_scale", &opts.bend_scale),
            ("stretch_scale", &opts.stretch_scale),
            ("shape_stiffness", &opts.shape_stiffness),
        ] {
            if !v.is_empty() && v.len() != n {
                return Err(ClothError::BadOption(
                    k,
                    format!("has {} values; the mesh has {n} vertex slots (or leave it empty)", v.len()),
                ));
            }
        }
        // Mean scale of a constraint's vertices (1 without scales).
        let mean_scale = |sc: &[f32], vs: &[u32]| -> f32 {
            vs.iter().map(|&v| sc[v as usize]).sum::<f32>() / vs.len() as f32
        };
        let x: Vec<Point3> = mesh.positions().to_vec();
        // A non-finite rest position has no shape to keep and no length to
        // hold (and would key every such vertex to one cluster cell).
        if let Some(v) = mesh.vertices().find(|v| !x[v.raw() as usize].iter().all(|c| c.is_finite())) {
            return Err(ClothError::BadOption(
                "mesh",
                format!("vertex {} has a non-finite rest position", v.raw()),
            ));
        }
        let mut is_pin = vec![false; n];
        for &p in pinned {
            if p as usize >= n || !mesh.is_vertex_alive(crate::VertId::new(p)) {
                return Err(ClothError::BadPin(p));
            }
            is_pin[p as usize] = true;
        }
        // The rest, checked against the mesh (`None`: the start shape, the
        // build as without a rest).
        let geo = match rest {
            Some(r) => Some(rest::RestGeo::new(r, mesh, &x)?),
            None => None,
        };
        // The rest's areas, masses, hinge weights and isometric corners:
        // `None` where they are the start's (no rest, or lengths only).
        let gm = geo.as_ref().filter(|g| !g.lengths_only);
        // Faces: vertex loops, fan triangles, areas.
        let mut tris: Vec<[u32; 3]> = Vec::with_capacity(mesh.num_faces() * 2);
        let mut area_v = vec![0.0f32; n];
        let mut edge_area: HashMap<(u32, u32), f32> = HashMap::with_capacity(mesh.num_edges());
        let mut shear: Vec<(u32, u32, f32)> = Vec::new();
        // Each shear diagonal's face slot (for the rest's length scale).
        let mut shear_face: Vec<u32> = Vec::new();
        let key = |a: u32, b: u32| (a.min(b), a.max(b));
        let mut loop_v: Vec<u32> = Vec::new();
        for f in mesh.faces() {
            loop_v.clear();
            loop_v.extend(mesh.face_vertices(f).map(|v| v.raw()));
            let d = loop_v.len();
            let mut fa = 0.0f32;
            for k in 1..d - 1 {
                let t = [loop_v[0], loop_v[k], loop_v[k + 1]];
                let a = match gm {
                    None => tri_area(x[t[0] as usize], x[t[1] as usize], x[t[2] as usize]),
                    Some(g) => {
                        let c = g.tri[tris.len()];
                        tri_area(c[0], c[1], c[2])
                    }
                };
                fa += a;
                for &v in &t {
                    area_v[v as usize] += a / 3.0;
                }
                tris.push(t);
            }
            for k in 0..d {
                *edge_area
                    .entry(key(loop_v[k], loop_v[(k + 1) % d]))
                    .or_insert(0.0) += fa / d as f32;
            }
            if d == 4 {
                shear.push((loop_v[0], loop_v[2], fa / 2.0));
                shear.push((loop_v[1], loop_v[3], fa / 2.0));
            } else if d > 4 {
                for k in 2..d - 1 {
                    shear.push((loop_v[0], loop_v[k], fa / (d - 3) as f32));
                }
            }
            shear_face.resize(shear.len(), f.raw());
        }
        let alive: Vec<bool> = (0..n)
            .map(|i| mesh.is_vertex_alive(crate::VertId::new(i as u32)))
            .collect();
        // A vertex whose faces all have zero area still gets a mass (the
        // smallest one in the cloth), so it moves instead of acting as a
        // pin. Vertices in no face are not cloth and stay where they are.
        let mut in_face = vec![false; n];
        for t in &tris {
            for &v in t {
                in_face[v as usize] = true;
            }
        }
        let min_mass = area_v
            .iter()
            .map(|a| a * opts.density)
            .filter(|&m| m > 0.0 && m.is_finite())
            .fold(f32::INFINITY, f32::min);
        let min_mass = if min_mass.is_finite() {
            min_mass
        } else {
            opts.density
        };
        let w: Vec<f32> = (0..n)
            .map(|i| {
                let m = area_v[i] * opts.density;
                if !alive[i] || is_pin[i] || !in_face[i] {
                    0.0
                } else if !(m > 0.0 && m.is_finite()) {
                    1.0 / min_mass
                } else {
                    1.0 / m
                }
            })
            .collect();
        let free: Vec<u32> = (0..n as u32).filter(|&i| w[i as usize] > 0.0).collect();
        let pinned_v: Vec<u32> = (0..n as u32).filter(|&i| is_pin[i as usize]).collect();

        // Stretch (mesh edges, in mesh edge order) and shear.
        let mut edges = Vec::with_capacity(mesh.num_edges());
        let mut stretch = Vec::with_capacity(mesh.num_edges() + shear.len());
        let compliance = |len: f32, area: f32, k: f32| -> f32 {
            if k <= 0.0 || area <= 0.0 {
                f32::INFINITY
            } else {
                len * len / (k * area)
            }
        };
        let h = 1.0 / (opts.fps * opts.substeps as f32);
        let inv_h2 = 1.0 / (h * h);
        let stretch_of = |a: u32, b: u32, l: f32, alpha: f32| Stretch {
            i: a,
            j: b,
            rest: l,
            inv_denom: 1.0 / (w[a as usize] + w[b as usize] + alpha * inv_h2),
            at: alpha * inv_h2,
        };
        for e in mesh.edges() {
            let (a, b) = mesh.edge_vertices(e);
            let (a, b) = (a.raw(), b.raw());
            let l = match &geo {
                None => length(sub(x[b as usize], x[a as usize])),
                Some(g) => g.len(a, b),
            };
            edges.push((a, b, l));
            let area = edge_area.get(&key(a, b)).copied().unwrap_or(0.0);
            let ks = if opts.stretch_scale.is_empty() {
                opts.stretch
            } else {
                opts.stretch * mean_scale(&opts.stretch_scale, &[a, b])
            };
            let alpha = compliance(l, area, ks);
            // Too soft to matter (alpha / h² overflows): no constraint,
            // rather than a NaN impulse.
            if l > 0.0 && (alpha * inv_h2).is_finite() && (w[a as usize] > 0.0 || w[b as usize] > 0.0) {
                stretch.push(stretch_of(a, b, l, alpha));
            }
        }
        drop(edge_area);
        for (&(a, b, area), &f) in shear.iter().zip(&shear_face) {
            let l = match &geo {
                None => length(sub(x[b as usize], x[a as usize])),
                Some(g) => g.diag_len(a, b, f),
            };
            let ks = if opts.stretch_scale.is_empty() {
                opts.shear
            } else {
                opts.shear * mean_scale(&opts.stretch_scale, &[a, b])
            };
            let alpha = compliance(l, area, ks);
            if l > 0.0 && (alpha * inv_h2).is_finite() && (w[a as usize] > 0.0 || w[b as usize] > 0.0) {
                stretch.push(stretch_of(a, b, l, alpha));
            }
        }

        // Bending hinges: triangle pairs sharing an edge (manifold edges only).
        let mut bend = Vec::new();
        let mut iso = Vec::new();
        if opts.bend > 0.0 {
            // Sort a single flat incidence list. Triangle id breaks ties
            // in input order, so both hinge order and orientation match
            // sorted edge pairs without a hash table beside the pairs.
            let mut incidence = Vec::with_capacity(3 * tris.len());
            for (ti, t) in tris.iter().enumerate() {
                for k in 0..3 {
                    incidence.push((key(t[k], t[(k + 1) % 3]), ti as u32));
                }
            }
            incidence.sort_unstable();
            for group in incidence.chunk_by(|a, b| a.0 == b.0) {
                let &[((e0, e1), t1), (_, t2)] = group else {
                    continue;
                };
                let opp = |t: u32| {
                    tris[t as usize]
                        .iter()
                        .copied()
                        .find(|&v| v != e0 && v != e1)
                };
                let (Some(x1), Some(x2)) = (opp(t1), opp(t2)) else {
                    continue;
                };
                let v = [x1, x2, e0, e1];
                if v.iter().all(|&i| w[i as usize] == 0.0) {
                    continue;
                }
                let (a1, a2, el) = match gm {
                    None => (
                        tri_area(x[x1 as usize], x[e0 as usize], x[e1 as usize]),
                        tri_area(x[x2 as usize], x[e0 as usize], x[e1 as usize]),
                        length(sub(x[e1 as usize], x[e0 as usize])),
                    ),
                    Some(g) => {
                        // In the same corner order as without a rest (so a
                        // rest equal to the start gives the same bits).
                        let c = |t: u32, i: u32| g.corner(&tris, t, i);
                        // The hinge weight takes the unscaled length.
                        (
                            tri_area(c(t1, x1), c(t1, e0), c(t1, e1)),
                            tri_area(c(t2, x2), c(t2, e0), c(t2, e1)),
                            g.metric_len(e0, e1),
                        )
                    }
                };
                if a1 + a2 <= 0.0 || el <= 0.0 {
                    continue;
                }
                let b = if opts.bend_scale.is_empty() {
                    opts.bend
                } else {
                    opts.bend * mean_scale(&opts.bend_scale, &v)
                };
                let k = 6.0 * b * el * el / (a1 + a2);
                // Too soft to matter (compliance / h² overflows): skipped,
                // like a zero bend, rather than a NaN correction.
                if !(k > 0.0 && (inv_h2 / k).is_finite()) {
                    continue;
                }
                let theta = match &geo {
                    None => dihedral(&x, v).map(|d| d.0),
                    Some(g) => g.angle(&x, &tris, v, t1),
                };
                let Some(theta) = theta else {
                    continue;
                };
                if theta.abs() < FLAT_REST && geo.as_ref().is_none_or(|g| g.iso_allowed(&x, v, FLAT_REST)) {
                    // The hinge's ends and opposite vertex at rest in each
                    // triangle (one shape without a rest; a pattern's two
                    // triangles across a seam lie in different panels).
                    let ([pa, p0, p1], [pb, q0, q1]) = match gm {
                        None => {
                            let p = v.map(|i| x[i as usize]);
                            ([p[0], p[2], p[3]], [p[1], p[2], p[3]])
                        }
                        Some(g) => {
                            let c = |t: u32, i: u32| g.corner(&tris, t, i);
                            ([c(t1, x1), c(t1, e0), c(t1, e1)], [c(t2, x2), c(t2, e0), c(t2, e1)])
                        }
                    };
                    let cot = |a: Vec3, b: Vec3| {
                        let s = length(cross(a, b));
                        if s > 0.0 {
                            dot(a, b) / s
                        } else {
                            0.0
                        }
                    };
                    // Angles at the edge's ends in the triangles with x1, x2.
                    let at0 = [cot(sub(p1, p0), sub(pa, p0)), cot(sub(q1, q0), sub(pb, q0))];
                    let at1 = [cot(sub(p0, p1), sub(pa, p1)), cot(sub(q0, q1), sub(pb, q1))];
                    let c = [
                        -(at0[0] + at1[0]),
                        -(at0[1] + at1[1]),
                        at1[0] + at1[1],
                        at0[0] + at0[1],
                    ];
                    let at = el * el / k * inv_h2;
                    let denom = at + (0..4).map(|m| c[m] * c[m] * w[v[m] as usize]).sum::<f32>();
                    if c.iter().all(|x| x.is_finite()) && denom > 0.0 && denom.is_finite() {
                        iso.push(Iso {
                            v,
                            c,
                            neg_inv_denom: -1.0 / denom,
                            at,
                        });
                        continue;
                    }
                }
                // `RestBend::Zero`: picked by the start angle, resting flat.
                let rest = if geo.as_ref().is_some_and(|g| g.zero_rest(v)) { 0.0 } else { theta };
                bend.push(Bend {
                    v,
                    rest,
                    alpha: 1.0 / k,
                });
            }
        }

        // Long-range attachments: rest distance from the nearest pin along
        // the mesh edges and the quad diagonals (on a grid, edges alone give
        // the Manhattan distance, up to 41% loose on a diagonal; with the
        // diagonals it is within 8%). Pins at the same distance (relative
        // 1e-4) are ties, and a vertex is attached to both: taking the lower
        // id would pull a symmetric sheet's middle towards one pin.
        let mut attach = Vec::new();
        if opts.euclidean_tethers && !pinned_v.is_empty() {
            for &v in &free {
                let distance = |p: u32| {
                    let d = sub(x[v as usize], x[p as usize]);
                    dot(d, d)
                };
                let pin = *pinned_v.iter().min_by(|&&a, &&b| {
                    distance(a).total_cmp(&distance(b)).then(a.cmp(&b))
                }).unwrap();
                attach.push(Attach { v, pin, dist: distance(pin).sqrt() });
            }
        } else if opts.attachments && !pinned_v.is_empty() {
            let mut links: Vec<(u32, u32, f32)> = edges.clone();
            links.extend(shear.iter().zip(&shear_face).map(|(&(a, b, _), &f)| {
                let l = match &geo {
                    None => length(sub(x[b as usize], x[a as usize])),
                    Some(g) => g.diag_len(a, b, f),
                };
                (a, b, l)
            }));
            let mut adj_start = vec![0u32; n + 1];
            for &(a, b, _) in &links {
                adj_start[a as usize + 1] += 1;
                adj_start[b as usize + 1] += 1;
            }
            for i in 0..n {
                adj_start[i + 1] += adj_start[i];
            }
            let mut adj = vec![(0u32, 0f32); adj_start[n] as usize];
            let mut fill = adj_start.clone();
            for &(a, b, l) in &links {
                adj[fill[a as usize] as usize] = (b, l);
                fill[a as usize] += 1;
                adj[fill[b as usize] as usize] = (a, l);
                fill[b as usize] += 1;
            }
            const TIE: f32 = 1e-4;
            let mut dist = vec![f32::INFINITY; n];
            let mut src = vec![[u32::MAX; 2]; n];
            let mut done = vec![false; n];
            let mut heap = BinaryHeap::new();
            for &p in &pinned_v {
                dist[p as usize] = 0.0;
                src[p as usize] = [p, u32::MAX];
                heap.push(HeapItem(0.0, p));
            }
            while let Some(HeapItem(d, u)) = heap.pop() {
                let ui = u as usize;
                if done[ui] || d > dist[ui] {
                    continue;
                }
                done[ui] = true;
                let su = src[ui];
                for &(nb, l) in &adj[adj_start[ui] as usize..adj_start[ui + 1] as usize] {
                    let b = nb as usize;
                    if done[b] {
                        continue;
                    }
                    let nd = d + l;
                    if nd < dist[b] * (1.0 - TIE) {
                        dist[b] = nd;
                        src[b] = su;
                        heap.push(HeapItem(nd, nb));
                    } else if nd <= dist[b] * (1.0 + TIE) {
                        // A tie: keep the two lowest pin ids of both sets.
                        let mut all = [src[b][0], src[b][1], su[0], su[1]];
                        all.sort_unstable();
                        let mut k = 0;
                        let mut out = [u32::MAX; 2];
                        for v in all {
                            if v != u32::MAX && (k == 0 || out[k - 1] != v) && k < 2 {
                                out[k] = v;
                                k += 1;
                            }
                        }
                        src[b] = out;
                        if nd < dist[b] {
                            dist[b] = nd;
                            heap.push(HeapItem(nd, nb));
                        }
                    }
                }
            }
            for &i in &free {
                let i = i as usize;
                if dist[i].is_finite() {
                    for &p in src[i].iter().filter(|&&p| p != u32::MAX) {
                        attach.push(Attach {
                            v: i as u32,
                            pin: p,
                            dist: dist[i] * (1.0 + opts.attachment_slack),
                        });
                    }
                }
            }
        }

        let bend = color(bend, |b| b.v, n);
        let iso = color(iso, |b| b.v, n);
        // Shape matching and bend links keep the start shape, or the rest's.
        let shape_x = geo.as_ref().and_then(|g| g.shape).unwrap_or(&x);
        let stiff = Self::build_stiff(opts, shape_x, &w, &area_v, &tris, &bend, &iso, h);
        // Feature contact: margin and spacing from the mean rest edge.
        let feat = opts.edge_contact.then(|| {
            let mean = edges.iter().map(|e| e.2).filter(|&l| l > 0.0).sum::<f32>()
                / edges.iter().filter(|e| e.2 > 0.0).count().max(1) as f32;
            Box::new(feature::FeatureContact::new(&tris, mean, opts.thickness))
        });
        let selfc = if opts.self_collision {
            // The contact size follows the unscaled lengths: a length scale
            // on one region must not resize contacts across the cloth (and
            // without a scale `metric_len` is the edge's rest, bit for bit).
            let mut lens: Vec<f32> = edges
                .iter()
                .map(|&(a, b, l)| match &geo {
                    Some(g) if g.scaled() => g.metric_len(a, b),
                    _ => l,
                })
                .filter(|&l| l > 0.0)
                .collect();
            let mean_edge = lens.iter().sum::<f32>() / lens.len().max(1) as f32;
            let median = |v: &mut Vec<f32>| {
                if v.is_empty() {
                    0.0
                } else {
                    let q = v.len() / 2;
                    *v.select_nth_unstable_by(q, f32::total_cmp).1
                }
            };
            let median_edge = median(&mut lens);
            let mut areas: Vec<f32> = match gm {
                None => tris
                    .iter()
                    .map(|t| {
                        let (a, b, c) = (x[t[0] as usize], x[t[1] as usize], x[t[2] as usize]);
                        0.5 * length(cross(sub(b, a), sub(c, a)))
                    })
                    .collect(),
                Some(g) => g.tri.iter().map(|c| tri_area(c[0], c[1], c[2])).collect(),
            };
            let median_area = median(&mut areas);
            drop(areas);
            let edge = selfcol::contact_edge(mean_edge, median_edge, median_area);
            let links: Vec<(u32, u32)> = edges
                .iter()
                .map(|&(a, b, _)| (a, b))
                .chain(shear.iter().map(|&(a, b, _)| (a, b)))
                .collect();
            // Rest exclusion: the mesh edges at their rest lengths
            // (unscaled, as the contact size).
            let rest_lens: Vec<(u32, u32, f32)> = match opts.self_exclusion {
                SelfExclusion::Rings => Vec::new(),
                SelfExclusion::Rest => edges
                    .iter()
                    .map(|&(a, b, l)| match &geo {
                        Some(g) if g.scaled() => (a, b, g.metric_len(a, b)),
                        _ => (a, b, l),
                    })
                    .collect(),
            };
            let exclusion = match opts.self_exclusion {
                SelfExclusion::Rings => selfcol::Exclusion::Rings,
                SelfExclusion::Rest => selfcol::Exclusion::Rest(&rest_lens),
            };
            selfcol::SelfCollision::new(n, tris, &links, opts.thickness, edge, exclusion)
        } else {
            None
        };
        drop(geo);
        let (blocks, small_blocks) = stretch_blocks(&stretch, n);
        // The fingerprint is taken over mesh order, before any scheduling,
        // so it is the same with or without the `gpu` feature.
        let topo = state::fingerprint(
            n,
            &w,
            &pinned_v,
            &edges,
            stretch.iter().map(|c| (c.i, c.j, c.rest)),
            bend.items.iter().map(|c| (c.v, c.rest)),
        );
        // Interleave independent constraints inside long blocks; the output
        // stays bit-identical. Not with `gpu`: its greedy graph colouring
        // consumes constraints in order, so the colours (and the GPU bits)
        // depend on that order, and reordering here would change them.
        #[cfg(not(feature = "gpu"))]
        if !small_blocks && !mesh_order_stretch() {
            schedule_stretch(&mut stretch, n);
        }
        let target = match &opts.target {
            Some(t) => target::TargetPull::new(t, &free, n)?.map(Box::new),
            None => None,
        };
        // The stored options drop the target, so its build goes into the
        // fingerprint: `restore` refuses a state from another target.
        let topo = state::with_target(topo, opts.target.as_ref());
        Ok(ClothSim {
            // The scales are baked into the constraints above; the stored
            // options don't keep the per-vertex vectors.
            opts: ClothOptions {
                bend_scale: Vec::new(),
                stretch_scale: Vec::new(),
                target: None,
                ..opts.clone()
            },
            prev: x.clone(),
            frame_start: x.clone(),
            pin_pos: x.clone(),
            motion: None,
            v: vec![[0.0; 3]; n],
            x,
            w,
            free,
            pinned: pinned_v,
            blocks,
            small_blocks,
            lam: vec![0.0; stretch.len()],
            stretch,
            sweep_back: false,
            bend,
            iso,
            attach,
            edges,
            frame: 0,
            slow_frames: 0,
            slow_substep_frames: 0,
            rest_frame: None,
            rms_speed: 0.0,
            max_speed: 0.0,
            peak_speed: 0.0,
            scratch: Scratch::default(),
            planes: Vec::new(),
            planes2: Vec::new(),
            plane_from: Vec::new(),
            plane_reach: Vec::new(),
            selfc,
            stiff,
            feat,
            topo,
            target,
        })
    }

    /// The opt-in stiff-cloth parts, or `None` when every one is off.
    #[allow(clippy::too_many_arguments)]
    fn build_stiff(
        opts: &ClothOptions,
        x: &[Point3],
        w: &[f32],
        area_v: &[f32],
        tris: &[[u32; 3]],
        bend: &Colored<Bend>,
        iso: &Colored<Iso>,
        h: f32,
    ) -> Option<Box<Stiff>> {
        let n = x.len();
        let shape_on = opts.shape_stiffness.iter().any(|&s| s > 0.0);
        if opts.solver_iterations <= 1 && !shape_on && opts.bend_links <= 0.0 && opts.chebyshev_rho <= 0.0 {
            return None;
        }
        let inv_h2 = 1.0 / (h * h);
        let mut st = Stiff::default();
        if opts.solver_iterations > 1 {
            st.lam_bend = vec![0.0; bend.items.len()];
            st.lam_iso = vec![[0.0; 3]; iso.items.len()];
        }
        let mass: Vec<f32> = area_v.iter().map(|a| a * opts.density).collect();
        // Mean rest edge (for the default cluster radius).
        let mut esum = 0.0f64;
        let mut ecount = 0usize;
        for t in tris {
            for k in 0..3 {
                esum += length(sub(x[t[(k + 1) % 3] as usize], x[t[k] as usize])) as f64;
                ecount += 1;
            }
        }
        let mean_edge = (esum / ecount.max(1) as f64) as f32;
        if opts.bend_links > 0.0 {
            let key = |a: u32, b: u32| (a.min(b), a.max(b));
            let mut adj: Vec<Vec<u32>> = vec![Vec::new(); n];
            let mut pairs: Vec<(u32, u32)> = Vec::new();
            let mut by_edge: HashMap<(u32, u32), Vec<u32>> = HashMap::new();
            for t in tris {
                for k in 0..3 {
                    let (a, b, c) = (t[k], t[(k + 1) % 3], t[(k + 2) % 3]);
                    by_edge.entry(key(a, b)).or_default().push(c);
                    if !adj[a as usize].contains(&b) {
                        adj[a as usize].push(b);
                        adj[b as usize].push(a);
                    }
                }
            }
            let mut hinge: Vec<_> = by_edge.into_iter().filter(|(_, o)| o.len() == 2).collect();
            hinge.sort_unstable();
            for (_, o) in hinge {
                pairs.push(key(o[0], o[1]));
            }
            // Straight two-edge paths: neighbours a, b of v more than 150° apart.
            for (v, nb) in adj.iter().enumerate() {
                let mut nb = nb.clone();
                nb.sort_unstable();
                for (i, &a) in nb.iter().enumerate() {
                    for &b in &nb[i + 1..] {
                        let (da, db) = (sub(x[a as usize], x[v]), sub(x[b as usize], x[v]));
                        let (la, lb) = (length(da), length(db));
                        if la > 0.0 && lb > 0.0 && dot(da, db) / (la * lb) < -0.866 {
                            pairs.push(key(a, b));
                        }
                    }
                }
            }
            pairs.sort_unstable();
            pairs.dedup();
            let mut links = Vec::new();
            for (a, b) in pairs {
                let (ai, bi) = (a as usize, b as usize);
                if w[ai] <= 0.0 && w[bi] <= 0.0 {
                    continue;
                }
                let l = length(sub(x[bi], x[ai]));
                let area = 0.5 * (area_v[ai] + area_v[bi]);
                let sc = if opts.bend_scale.is_empty() {
                    1.0
                } else {
                    0.5 * (opts.bend_scale[ai] + opts.bend_scale[bi])
                };
                let k = opts.bend_links * sc;
                if !(l > 0.0 && area > 0.0 && k > 0.0) {
                    continue;
                }
                let at = l * l / (k * area) * inv_h2;
                if !at.is_finite() {
                    continue;
                }
                links.push(Stretch { i: a, j: b, rest: l, inv_denom: 1.0 / (w[ai] + w[bi] + at), at });
            }
            st.lam_links = vec![0.0; links.len()];
            st.links = color(links, |k| [k.i, k.j, u32::MAX, u32::MAX], n);
        }
        if shape_on {
            // The default is in metres, from the stiff region's size, so the
            // clusters are the same at any mesh resolution (4 mean edges,
            // before, made them shrink with the mesh: the cap's coarsest
            // clusters no longer spanned its crown at 8k vertices).
            // At least one mean rest edge: smaller clusters hold fewer than
            // three vertices (none would form), and the cluster grid's cells
            // are the radius (a tiny one would put the cloth in one cell).
            let r = if opts.shape_radius > 0.0 {
                opts.shape_radius
            } else {
                let area: f64 = (0..n)
                    .filter(|&v| opts.shape_stiffness.get(v).is_some_and(|&s| s > 0.0))
                    .map(|v| area_v[v] as f64)
                    .sum();
                (SHAPE_RADIUS_OF_REGION * area.sqrt()) as f32
            }
            .max(mean_edge);
            st.shape = shape::ShapeMatch::new(x, &mass, w, &opts.shape_stiffness, r, opts.shape_levels, h, mean_edge);
            if st.shape.is_some() {
                st.boost = vec![1.0; n];
            }
        }
        if opts.chebyshev_rho > 0.0 {
            st.cheb = [vec![[0.0; 3]; n], vec![[0.0; 3]; n]];
        }
        Some(Box::new(st))
    }

    /// Shape-matching clusters and the mean clusters per stiff vertex
    /// (`(0, 0)` without shape matching).
    pub fn shape_clusters(&self) -> (usize, f32) {
        self.stiff
            .as_ref()
            .and_then(|s| s.shape.as_ref())
            .map_or((0, 0.0), |s| s.stats())
    }

    /// Shape-matching cluster memberships left out because a vertex was
    /// already in 32 clusters of that size (including those of a cluster
    /// then dropped for keeping fewer than 3 members). A bound rather than
    /// a common case: 0 in every mesh measured, the densest stacks and
    /// random clouds included.
    pub fn shape_capped(&self) -> usize {
        self.stiff.as_ref().and_then(|s| s.shape.as_ref()).map_or(0, |s| s.capped())
    }

    /// Current positions, by vertex slot.
    pub fn positions(&self) -> &[Point3] {
        &self.x
    }

    /// Free (simulated, not pinned) vertices: the size the backend choice
    /// (`meshforge::gpu::decide`) compares with its threshold.
    pub fn free_count(&self) -> usize {
        self.free.len()
    }

    /// True if vertex `v` is pinned (held, or carried by a collider).
    pub fn is_pinned(&self, v: u32) -> bool {
        self.pinned.binary_search(&v).is_ok()
    }

    /// Frames simulated so far.
    pub fn frame(&self) -> u32 {
        self.frame
    }

    /// The frame the cloth came to rest at, if it has.
    pub fn rest_frame(&self) -> Option<u32> {
        self.rest_frame
    }

    /// The RMS speed of the free vertices over the last frame (m/s), as
    /// [`ClothReport::rms_speed`] gives it.
    pub fn rms_speed(&self) -> f32 {
        self.rms_speed
    }

    /// Numbers of stretch/shear, bending and attachment constraints, and of
    /// colours used.
    pub fn constraint_counts(&self) -> (usize, usize, usize, usize) {
        (
            self.stretch.len(),
            self.bend.items.len() + self.iso.items.len(),
            self.attach.len(),
            self.bend.ranges.len() + self.iso.ranges.len(),
        )
    }

    /// The self-collision contact distance (m), or `None` without
    /// self-collision.
    pub fn self_collision_radius(&self) -> Option<f32> {
        self.selfc.as_ref().map(|c| c.radius)
    }

    /// Heap bytes held by the simulation (constraints, blocks, contact
    /// planes and scratch included).
    pub fn memory_bytes(&self) -> usize {
        self.x.len() * (12 * 5 + 4)
            + self.free.len() * 4
            + self.pinned.len() * 4
            // stretch constraints and their impulses (lam)
            + self.stretch.len() * std::mem::size_of::<Stretch>()
            + self.lam.capacity() * 4
            + self.bend.items.len() * std::mem::size_of::<Bend>()
            + self.iso.items.len() * std::mem::size_of::<Iso>()
            + self.attach.len() * std::mem::size_of::<Attach>()
            + self.edges.len() * 12
            + self.blocks.iter().map(|b| b.capacity()).sum::<usize>() * std::mem::size_of::<Block>()
            + (self.bend.ranges.capacity() + self.iso.ranges.capacity()) * 16
            + (self.planes.capacity() + self.planes2.capacity()) * std::mem::size_of::<Option<(Point3, Vec3)>>()
            + self.plane_from.capacity() * 12
            + self.plane_reach.capacity() * 4
            + self.scratch.bend.capacity() * std::mem::size_of::<Option<(f32, [Vec3; 4])>>()
            + self.scratch.iso.capacity() * 12
            + self.scratch.collide.capacity() * std::mem::size_of::<(Point3, Vec3, f32, Vec3)>()
            + self.selfc.as_ref().map_or(0, |c| c.memory_bytes())
            + self.motion.as_ref().map_or(0, |m| m.memory_bytes())
            + self.stiff.as_ref().map_or(0, |s| s.memory_bytes())
            + self.target.as_ref().map_or(0, |t| t.memory_bytes())
            + self.feat.as_ref().map_or(0, |f| f.memory_bytes())
    }

    /// Simulates one frame against `colliders`.
    pub fn step_frame(&mut self, colliders: &[&ClothCollider]) -> Result<(), ClothError> {
        let h = 1.0 / (self.opts.fps * self.opts.substeps as f32);
        for step in 0..self.opts.substeps {
            if !colliders.is_empty() && step % PLANE_REFRESH == 0 {
                self.refresh_planes(colliders, h);
            }
            self.substep(h, colliders);
        }
        self.end_frame()
    }

    /// Counts the frame, checks stability and updates speeds and rest.
    fn end_frame(&mut self) -> Result<(), ClothError> {
        self.frame += 1;
        // Speeds and stability.
        let mut sum = 0.0f64;
        let mut substep_sum = 0.0f64;
        let mut max = 0.0f32;
        for &i in &self.free {
            let p = self.x[i as usize];
            if p.iter().any(|c| !c.is_finite() || c.abs() > MAX_COORDINATE) {
                return Err(ClothError::Unstable { frame: self.frame });
            }
            let s2 = dot(self.v[i as usize], self.v[i as usize]);
            substep_sum += s2 as f64;
            let start = &mut self.frame_start[i as usize];
            let delta = sub(p, *start);
            *start = p;
            sum += dot(delta, delta) as f64;
            max = max.max(s2);
        }
        self.rms_speed = if self.free.is_empty() {
            0.0
        } else {
            (sum / self.free.len() as f64).sqrt() as f32 * self.opts.fps
        };
        // Keep the batch stopping criterion across calls to run().
        let speed = (substep_sum / self.free.len().max(1) as f64).sqrt() as f32;
        if speed < self.opts.rest_speed {
            self.slow_substep_frames += 1;
        } else {
            self.slow_substep_frames = 0;
        }
        self.max_speed = max.sqrt();
        self.peak_speed = self.peak_speed.max(self.max_speed);
        if self.rms_speed < self.opts.rest_speed {
            self.slow_frames += 1;
            if self.slow_frames >= 3 && self.rest_frame.is_none() {
                self.rest_frame = Some(self.frame - 2);
            }
        } else {
            self.slow_frames = 0;
            self.rest_frame = None;
        }
        Ok(())
    }

    /// Simulates up to `frames` frames and returns the number run.
    /// For reproducible garment generation, `until_rest` keeps the original
    /// three-frame test on final substep velocities. Contact corrections
    /// can keep those velocities high even at rest. For the frame endpoint
    /// test used by [`Self::rest_frame`], use [`Self::run_until_rest`].
    pub fn run(
        &mut self,
        frames: u32,
        until_rest: bool,
        colliders: &[&ClothCollider],
    ) -> Result<u32, ClothError> {
        self.run_while(frames, colliders, |sim| !until_rest || sim.slow_substep_frames < 3)
    }

    /// Advances at most `frames` frames, stopping when [`Self::rest_frame`]
    /// indicates rest across frame endpoints. Returns the number run.
    pub fn run_until_rest(
        &mut self,
        frames: u32,
        colliders: &[&ClothCollider],
    ) -> Result<u32, ClothError> {
        self.run_while(frames, colliders, |sim| sim.rest_frame.is_none())
    }

    fn run_while(
        &mut self,
        frames: u32,
        colliders: &[&ClothCollider],
        mut keep_going: impl FnMut(&Self) -> bool,
    ) -> Result<u32, ClothError> {
        let start = self.frame;
        for _ in 0..frames.min(MAX_FRAMES) {
            self.step_frame(colliders)?;
            if !keep_going(self) {
                break;
            }
        }
        Ok(self.frame - start)
    }

    /// Binds pinned vertices `verts` to the surface of `collider` (a
    /// collider built with [`ClothCollider::new_moving`], at index `index`
    /// of the list later given to [`ClothSim::step_frame_moving`]): each is
    /// fixed to its closest surface point now, as barycentric coordinates
    /// plus its offset in that triangle's frame, and from then on follows
    /// the collider exactly. A vertex bound again moves to the new binding.
    /// Returns the number bound.
    pub fn bind_pins(
        &mut self,
        collider: &ClothCollider,
        index: usize,
        verts: &[u32],
    ) -> Result<usize, ClothError> {
        if !collider.can_move() {
            return Err(ClothError::BadOption(
                "colliders",
                "pins can only be bound to a collider built with ClothCollider::new_moving".into(),
            ));
        }
        if index > u32::MAX as usize {
            return Err(ClothError::BadOption("colliders", format!("collider index {index} is out of range")));
        }
        let mut verts = verts.to_vec();
        verts.sort_unstable();
        verts.dedup();
        let mut new = Vec::with_capacity(verts.len());
        let (mut max_off, mut slivers) = (0.0f32, 0u32);
        for &v in &verts {
            if v as usize >= self.w.len() || self.pinned.binary_search(&v).is_err() {
                return Err(ClothError::BadPin(v));
            }
            let b = collider.bind(self.x[v as usize]).ok_or(ClothError::BadPin(v))?;
            max_off = max_off.max(length(b.offset));
            slivers += (collider.shape_quality(b.tri) < SLIVER_QUALITY) as u32;
            new.push((v, index as u32, b));
        }
        let m = self.motion.get_or_insert_with(Default::default);
        m.bind_max_offset = m.bind_max_offset.max(max_off);
        m.bind_slivers += slivers;
        m.binds.retain(|(v, _, _)| verts.binary_search(v).is_err());
        m.binds.extend(new);
        m.binds.sort_unstable_by_key(|b| b.0);
        Ok(verts.len())
    }

    /// Simulates one frame while the colliders move: `poses[c]` is collider
    /// `c`'s pose at the end of the frame (one position per collider
    /// vertex, see [`ClothCollider::begin_motion`]), `None` to hold it
    /// still. Within the frame each collider goes linearly to its pose; its
    /// BVH is refitted (not rebuilt) every few substeps, contact follows the
    /// surface's velocity and bound pins follow the surface. Static
    /// colliders can be in the list too (with `None`).
    pub fn step_frame_moving(
        &mut self,
        colliders: &mut [ClothCollider],
        poses: &[Option<&[Point3]>],
    ) -> Result<(), ClothError> {
        moving_frame_begin!(self, colliders, poses, s, h, win);
        moving_frame_substeps!(self, colliders, s, h, win)
    }

    /// The rest of a moving frame after [`ClothSim::begin_moving_frame`]:
    /// the substeps, plane window by plane window, then the end of the
    /// frame. How the GPU backend hands a begun frame to the CPU.
    #[cfg(feature = "gpu")]
    pub(crate) fn run_moving_substeps(&mut self, colliders: &mut [ClothCollider], win: u32) -> Result<(), ClothError> {
        let s = self.opts.substeps;
        let h = 1.0 / (self.opts.fps * s as f32);
        moving_frame_substeps!(self, colliders, s, h, win)
    }

    /// The start of a moving frame (shared with the GPU backend): checks the
    /// bindings, starts each collider's motion to its pose and returns the
    /// plane window length (substeps).
    #[cfg(feature = "gpu")]
    pub(crate) fn begin_moving_frame(
        &mut self,
        colliders: &mut [ClothCollider],
        poses: &[Option<&[Point3]>],
    ) -> Result<u32, ClothError> {
        moving_frame_begin!(self, colliders, poses, s, h, win);
        let _ = h;
        Ok(win)
    }

    /// Frames so far in which a collider moved more than an eighth of its
    /// size in one substep (its thickness, [`ClothCollider::half_size`] x
    /// 2, at least twice the cloth's thickness). Contact is only safe below
    /// that: in such frames cloth may pass through a fast or thin collider
    /// (more substeps help).
    pub fn fast_collider_frames(&self) -> u32 {
        self.motion.as_deref().map_or(0, |m| m.fast_frames)
    }

    /// How well the bound pins sit: the largest distance of a pin from its
    /// surface point at binding, and how many pins are bound to sliver
    /// triangles (their frame turns sharply as the surface deforms).
    pub fn pin_binding_report(&self) -> (f32, u32) {
        self.motion.as_deref().map_or((0.0, 0), |m| (m.bind_max_offset, m.bind_slivers))
    }

    /// Largest distance of a surface-bound pin from where its binding puts
    /// it on `colliders` now (0 unless a bound triangle degenerated).
    pub fn pin_drift(&self, colliders: &[&ClothCollider]) -> f32 {
        let Some(m) = self.motion.as_deref() else {
            return 0.0;
        };
        m.binds
            .iter()
            .filter_map(|(v, ci, b)| {
                let p = colliders.get(*ci as usize)?.bound_point(b, 1.0)?;
                Some(length(sub(self.x[*v as usize], p)))
            })
            .fold(0.0, f32::max)
    }

    fn substep<C: Borrow<ClothCollider> + Sync>(&mut self, h: f32, colliders: &[C]) {
        let g = self.opts.gravity;
        let damp = libm::expf(-self.opts.damping * h);
        for &i in &self.free {
            let i = i as usize;
            let v = scale(add(self.v[i], scale(g, h)), damp);
            self.v[i] = v;
            self.prev[i] = self.x[i];
            self.x[i] = add(self.x[i], scale(v, h));
        }
        // The target pull is a force: it goes into the prediction, before
        // the constraints, so they see it within the substep (applied after
        // them, as a correction, it rang at strength x h above about 0.2).
        if let Some(t) = &mut self.target {
            t.pull(&mut self.x, &self.prev, &self.free, h);
        }
        let inv_h2 = 1.0 / (h * h);
        // Stretch is swept in mesh order, alternating direction, block by
        // block (`stretch_blocks`): within a block a sweep carries a
        // correction along the block's whole chain of constraints (a
        // coloured pass would move it one edge), so a draped sheet does
        // not sag under its own weight. Blocks are 2048 constraints, or
        // 256 on a small cloth (under `SMALL_STRETCH`, unless its order is
        // scattered; see `stretch_blocks`), where one forward
        // sweep carries a correction only about two blocks (about 512
        // constraints) rather than across the cloth; the alternating
        // sweeps of each substep carry it on. Thread-count independent.
        self.lam.fill(0.0);
        if self.stiff.is_some() {
            self.stiff_constraints(inv_h2, colliders);
        } else {
            for _ in 0..self.opts.stretch_iterations {
                sweep_stretch(
                    &mut self.x,
                    &self.w,
                    &self.stretch,
                    &mut self.lam,
                    &self.blocks,
                    self.small_blocks,
                    self.sweep_back,
                );
                self.sweep_back = !self.sweep_back;
            }
            solve_iso(&mut self.x, &self.w, &self.iso, &mut self.scratch.iso);
            solve_bend(
                &mut self.x,
                &self.w,
                &self.bend,
                inv_h2,
                &mut self.scratch.bend,
            );
        }
        self.limit_attachments();
        // Collider feature contact first, so self-collision and the vertex
        // contact pass have the last word (a feature's push cannot leave a
        // vertex inside a collider or two layers crossed).
        if let Some(f) = self.feat.as_deref_mut() {
            if !colliders.is_empty() {
                let refs: Vec<&ClothCollider> = colliders.iter().map(Borrow::borrow).collect();
                f.solve(&mut self.x, &self.prev, &self.w, &self.free, &refs);
            }
        }
        if let Some(sc) = &mut self.selfc {
            sc.solve(&mut self.x, &self.prev, &self.w, &self.free, self.opts.friction);
        }
        let inv_h = 1.0 / h;
        if colliders.is_empty() {
            for &i in &self.free {
                let i = i as usize;
                self.v[i] = scale(sub(self.x[i], self.prev[i]), inv_h);
            }
            return;
        }
        self.collide(colliders);
        // [shape matching] One more stretch sweep after the contact pass,
        // then the attachment limits and a contact pass to the collider's
        // surface: contact pushes the touching vertices out by a fixed
        // distance (tenths of a mm on a cap's band resting on a head) after
        // every constraint pass, so without the sweep the edge from a
        // touching vertex to its free neighbour takes the whole push as
        // strain, in proportion to 1 / edge (2.3 % at 2.2k vertices, 4.5 %
        // at 8.4k on the cap's back band; 0.9 % and 1.1 % with it). The
        // sweep may pull a touching vertex back into the contact skin
        // (`thickness`), by at most `1 - SWEEP_SKIN` of it along its push
        // (below), so for a vertex pushed by one collider and not attached
        // it cannot reach that collider; the attachment limits apply again,
        // then the second pass, at `SWEEP_SKIN` of the thickness, pushes
        // out any vertex the sweep or the limits moved nearer than that.
        // As in the main order, contact has the last word: a
        // vertex the second pass pushes may end past its attachment's
        // limit. Touching stiff cloth so rests between half and the whole
        // thickness from a collider. Not with self-collision (whose pushes
        // the sweep would not keep), so self-colliding stiff cloth keeps
        // the 1 / edge strain. The sweep's multipliers carry on from the
        // constraint pass. Friction counts the second pass's pushes and
        // the share of the first's the sweep left; the contact weight
        // marks vertices either pass pushed.
        let swept = self.selfc.is_none() && self.stiff.as_deref().is_some_and(|st| st.shape.is_some());
        if swept {
            sweep_stretch(
                &mut self.x,
                &self.w,
                &self.stretch,
                &mut self.lam,
                &self.blocks,
                self.small_blocks,
                self.sweep_back,
            );
            self.sweep_back = !self.sweep_back;
            // A vertex the contact pass pushed sinks back along its push by
            // at most `1 - SWEEP_SKIN` of the thickness (`bound_sweep`), so
            // the sweep cannot draw it into or through that collider; the
            // rest of the sweep is left as it is (no bound away from
            // colliders, nor at thickness 0 beyond the push direction).
            bound_sweep(&mut self.x, &self.free, &self.scratch.collide, self.opts.thickness * (1.0 - SWEEP_SKIN));
            // The first pass's pushes count for friction as far as they
            // still hold after the sweep: the part of each push the sweep
            // took back was no normal impulse.
            let st = self.stiff.as_deref_mut().expect("shape matching");
            st.mark_contacts(&self.free, &self.scratch.collide);
            st.contact.resize(self.free.len(), ([0.0; 3], 0.0, [0.0; 3]));
            for ((a, c), &i) in st.contact.iter_mut().zip(&self.scratch.collide).zip(&self.free) {
                if c.2 <= 0.0 {
                    continue;
                }
                // c.0 is the position the pass left, c.1 the sum of its
                // pushes (normal times depth): the share of them kept.
                let n2 = dot(c.1, c.1);
                let kept = if n2 > 0.0 {
                    (dot(sub(self.x[i as usize], sub(c.0, c.1)), c.1) / n2).clamp(0.0, 1.0)
                } else {
                    0.0
                };
                *a = (add(a.0, scale(c.1, kept)), a.1 + c.2 * kept, add(a.2, scale(c.3, kept)));
            }
            self.limit_attachments();
            self.collide_at(colliders, self.opts.thickness * SWEEP_SKIN);
        }
        if let Some(st) = self.stiff.as_deref_mut() {
            if swept {
                st.mark_more_contacts(&self.free, &self.scratch.collide);
            } else {
                st.mark_contacts(&self.free, &self.scratch.collide);
            }
            for (c, a) in self.scratch.collide.iter_mut().zip(&st.contact) {
                c.1 = add(c.1, a.0);
                c.2 += a.1;
                c.3 = add(c.3, a.2);
            }
        }
        // Coulomb friction on the velocity: a contact pushed out by `depth`
        // this substep took a normal impulse of `depth / h` (per unit mass),
        // so its tangential speed drops by up to `friction * depth / h`.
        // Applied to velocities only, so it never undoes this substep's
        // constraint corrections (doing so at the positions keeps a cloth
        // resting on a support from ever satisfying its stretch constraints).
        let mu = self.opts.friction;
        // [moving colliders] Friction acts on the speed relative to the
        // surface, so a moving body carries the cloth it touches.
        let moving = self.motion.as_ref().is_some_and(|m| m.active);
        for (k, &i) in self.free.iter().enumerate() {
            let i = i as usize;
            let mut v = scale(sub(self.x[i], self.prev[i]), inv_h);
            let (_, nsum, depth, usum) = self.scratch.collide[k];
            if moving && depth > 0.0 {
                let u = scale(usum, 1.0 / depth);
                let n = scale(nsum, 1.0 / length(nsum).max(1e-30));
                let r = sub(v, u);
                let vt = sub(r, scale(n, dot(r, n)));
                let lt = length(vt);
                if lt > 0.0 {
                    let f = (mu * depth * inv_h / lt).min(1.0);
                    v = sub(v, scale(vt, f));
                }
            } else if depth > 0.0 {
                let n = scale(nsum, 1.0 / length(nsum).max(1e-30));
                let vn = dot(v, n);
                let vt = sub(v, scale(n, vn));
                let lt = length(vt);
                if lt > 0.0 {
                    let f = (mu * depth * inv_h / lt).min(1.0);
                    v = sub(v, scale(vt, f));
                }
            }
            self.v[i] = v;
        }
    }

    /// The constraint pass with the stiff-cloth options: `solver_iterations`
    /// rounds of shape matching, stretch, bending (with multipliers) and
    /// bend links, Chebyshev-accelerated when asked.
    fn stiff_constraints<C: Borrow<ClothCollider> + Sync>(&mut self, inv_h2: f32, colliders: &[C]) {
        let Some(mut st) = self.stiff.take() else {
            return;
        };
        let iters = self.opts.solver_iterations;
        st.lam_bend.fill(0.0);
        st.lam_iso.fill([0.0; 3]);
        st.lam_links.fill(0.0);
        st.contact.clear();
        if let Some(sm) = &mut st.shape {
            sm.begin();
        }
        let rho = self.opts.chebyshev_rho;
        let cheb = !st.cheb[0].is_empty();
        let mut omega = 1.0f32;
        for it in 0..iters {
            if cheb {
                // cheb[1] = x^(k-1), cheb[0] = x^k (this iteration's start).
                let [c0, c1] = &mut st.cheb;
                std::mem::swap(c0, c1);
                for &i in &self.free {
                    c0[i as usize] = self.x[i as usize];
                }
            }
            // Shape matching first, then the stretch and bending passes:
            // the soft, long-range pull, then the (nearly hard) local
            // constraints, so they and not the pull have the last word on
            // edge lengths. With shape matching last, a cap's band ends
            // took the pull as strain (bench-runs HANDOFF-stiff-res).
            if let Some(sm) = &mut st.shape {
                sm.solve(&mut self.x, &self.w, &st.boost);
            }
            for _ in 0..self.opts.stretch_iterations {
                sweep_stretch(
                    &mut self.x,
                    &self.w,
                    &self.stretch,
                    &mut self.lam,
                    &self.blocks,
                    self.small_blocks,
                    self.sweep_back,
                );
                self.sweep_back = !self.sweep_back;
            }
            if iters > 1 {
                solve_iso_lam(&mut self.x, &self.w, &self.iso, &mut st.lam_iso);
                solve_bend_lam(&mut self.x, &self.w, &self.bend, inv_h2, &mut st.lam_bend);
            } else {
                solve_iso(&mut self.x, &self.w, &self.iso, &mut self.scratch.iso);
                solve_bend(&mut self.x, &self.w, &self.bend, inv_h2, &mut self.scratch.bend);
            }
            for &(s, e) in &st.links.ranges {
                for (k, lam) in st.links.items[s..e].iter().zip(&mut st.lam_links[s..e]) {
                    stretch_one(&mut self.x, 0, &self.w, k, lam);
                }
            }
            // Contact inside the loop (all but the last iteration; the
            // substep's own contact pass follows): the constraints then
            // see the pushes, so a stiff ring held by contact (a hat's
            // band) holds instead of being pushed open every substep.
            // Each pass's pushes add up for friction.
            if !colliders.is_empty() && it + 1 < iters {
                self.collide(colliders);
                st.contact.resize(self.free.len(), ([0.0; 3], 0.0, [0.0; 3]));
                for (a, c) in st.contact.iter_mut().zip(&self.scratch.collide) {
                    *a = (add(a.0, c.1), a.1 + c.2, add(a.2, c.3));
                }
                st.mark_contacts(&self.free, &self.scratch.collide);
            }
            if cheb && it >= 1 {
                // Wang 2015: ω_1 = 1 (k = 0), ω_2 = 2 / (2 - ρ²), then
                // ω_{k+1} = 4 / (4 - ρ² ω_k).
                omega = if it == 1 { 2.0 / (2.0 - rho * rho) } else { 4.0 / (4.0 - rho * rho * omega) };
                let prev2 = &st.cheb[1];
                for &i in &self.free {
                    let i = i as usize;
                    self.x[i] = add(prev2[i], scale(sub(self.x[i], prev2[i]), omega));
                }
            }
        }
        self.stiff = Some(st);
    }

    /// Finds, per free vertex and collider, the closest surface point
    /// within reach of the next [`PLANE_REFRESH`] substeps: `reach =
    /// 2·thickness + 2·|v|·t + |g|·t²` with `t` their duration.
    fn refresh_planes<C: Borrow<ClothCollider> + Sync>(&mut self, colliders: &[C], h: f32) {
        let t = h * PLANE_REFRESH as f32;
        let th = self.opts.thickness;
        let g = length(self.opts.gravity);
        let nc = colliders.len();
        let (x, v, free) = (&self.x, &self.v, &self.free);
        self.plane_reach.resize(free.len(), 0.0);
        // [moving colliders] The surface may come up to `2·u·t` closer.
        let um = self.motion.as_ref().filter(|m| m.active).map_or(0.0, |m| m.max_speed);
        crate::ops::util::fill(&mut self.plane_reach, |k| {
            let r = 2.0 * th + 2.0 * length(v[free[k] as usize]) * t + g * t * t;
            if um > 0.0 {
                r + 2.0 * um * t
            } else {
                r
            }
        });
        let reach = &self.plane_reach;
        if let Some(m) = self.motion.as_deref_mut().filter(|m| m.active) {
            m.planes.resize(free.len() * nc, None);
            crate::ops::util::fill(&mut m.planes, |e| {
                let (k, c) = (e / nc, e % nc);
                colliders[c]
                    .borrow()
                    .query(x[free[k] as usize], reach[k])
                    .map(|h| (h.point, h.normal, h.velocity))
            });
            m.planes2.resize(free.len() * nc, None);
            let first = &m.planes;
            crate::ops::util::fill(&mut m.planes2, |e| {
                let (k, c) = (e / nc, e % nc);
                let (_, n, _) = first[e]?;
                colliders[c]
                    .borrow()
                    .query_second(x[free[k] as usize], reach[k], n)
                    .map(|h| (h.point, h.normal, h.velocity))
            });
            self.plane_from.clear();
            self.plane_from.extend(free.iter().map(|&i| x[i as usize]));
            return;
        }
        self.planes.resize(free.len() * nc, None);
        crate::ops::util::fill(&mut self.planes, |e| {
            let (k, c) = (e / nc, e % nc);
            colliders[c]
                .borrow()
                .query(x[free[k] as usize], reach[k])
                .map(|h| (h.point, h.normal))
        });
        self.planes2.resize(free.len() * nc, None);
        let first = &self.planes;
        crate::ops::util::fill(&mut self.planes2, |e| {
            let (k, c) = (e / nc, e % nc);
            let (_, n) = first[e]?;
            colliders[c]
                .borrow()
                .query_second(x[free[k] as usize], reach[k], n)
                .map(|h| (h.point, h.normal))
        });
        self.plane_from.clear();
        self.plane_from.extend(free.iter().map(|&i| x[i as usize]));
    }

    /// Holds each attached vertex within its attachment's distance of its
    /// pin.
    fn limit_attachments(&mut self) {
        for a in &self.attach {
            let p = self.pin_pos[a.pin as usize];
            let d = sub(self.x[a.v as usize], p);
            let l2 = dot(d, d);
            if l2 > a.dist * a.dist {
                let l = l2.sqrt();
                self.x[a.v as usize] = add(p, scale(d, a.dist / l));
            }
        }
    }

    /// Pushes points closer than `thickness` to a collider out along the
    /// surface's pseudo-normal and records each contact (normal, depth) for
    /// friction in the velocity update.
    fn collide<C: Borrow<ClothCollider> + Sync>(&mut self, colliders: &[C]) {
        self.collide_at(colliders, self.opts.thickness);
    }

    /// [`Self::collide`] to `th` from the colliders instead of `thickness`.
    fn collide_at<C: Borrow<ClothCollider> + Sync>(&mut self, colliders: &[C], th: f32) {
        let ClothSim {
            x,
            prev,
            free,
            scratch,
            planes,
            planes2,
            plane_from,
            plane_reach,
            motion,
            ..
        } = self;
        let (planes, planes2, plane_from, plane_reach) = (&*planes, &*planes2, &*plane_from, &*plane_reach);
        // [moving colliders] This substep ends `shift` (>= 0) seconds after
        // the colliders' pose; a contact plane moves with its surface's
        // velocity, so it is `shift·(u·n)` further along `n`.
        let (shift, moving_planes, moving_planes2, um) = match motion.as_deref().filter(|m| m.active) {
            Some(m) => (m.shift, m.planes.as_slice(), m.planes2.as_slice(), m.max_speed),
            None => (0.0, &[][..], &[][..], 0.0),
        };
        let moving = !moving_planes.is_empty();
        let out = &mut scratch.collide;
        out.resize(free.len(), ([0.0; 3], [0.0; 3], 0.0, [0.0; 3]));
        let (xr, prev, free) = (&*x, &*prev, &*free);
        crate::ops::util::fill(out, |k| {
            let i = free[k] as usize;
            let mut p = xr[i];

            let mut n_sum = [0.0f32; 3];
            let mut depth_sum = 0.0f32;
            let mut u_sum = [0.0f32; 3];
            let fresh = length(sub(p, plane_from[k])) + th <= plane_reach[k];
            // Only an expired plane window needs a search radius.
            let radius = if fresh {
                0.0
            } else {
                let moved = length(sub(p, prev[i]));
                if moving { th + moved + shift * um + 1e-6 } else { th + moved + 1e-6 }
            };
            for (ci, c) in colliders.iter().map(Borrow::borrow).enumerate() {
                // Within reach: the contact plane found at the last refresh
                // (no plane: nothing within reach). Otherwise a full query.
                let e = k * colliders.len() + ci;
                let sd = if moving {
                    if fresh {
                        moving_planes[e].map(|(q, n, u)| (dot(sub(p, q), n), n, u))
                    } else {
                        c.query(p, radius)
                            .map(|h| (h.signed_distance, h.normal, h.velocity))
                    }
                    .map(|(d, n, u)| (d - shift * dot(u, n), n, u))
                } else if fresh {
                    planes[e].map(|(q, n)| (dot(sub(p, q), n), n, [0.0; 3]))
                } else {
                    c.query(p, radius)
                        .map(|h| (h.signed_distance, h.normal, [0.0; 3]))
                };
                let Some((signed_distance, normal, u)) = sd else {
                    continue;
                };
                // A second plane (a concave crease): both pushes at once.
                let sd2 = if fresh && moving {
                    moving_planes2[e].map(|(q, n, u)| (dot(sub(p, q), n), n, u))
                } else if fresh {
                    planes2[e].map(|(q, n)| (dot(sub(p, q), n), n, [0.0; 3]))
                } else {
                    c.query_second(p, radius, normal)
                        .map(|h| (h.signed_distance, h.normal, if moving { h.velocity } else { [0.0; 3] }))
                }
                .map(|(d, n, u)| (if moving { d - shift * dot(u, n) } else { d }, n, u));
                if let Some((sd2, n2, u2)) = sd2 {
                    let (a, b) = crease_push(th - signed_distance, th - sd2, dot(normal, n2));
                    if a + b <= 0.0 {
                        continue;
                    }
                    let push = add(scale(normal, a), scale(n2, b));
                    p = add(p, push);
                    n_sum = add(n_sum, push);
                    depth_sum += a + b;
                    if moving {
                        u_sum = add(u_sum, add(scale(u, a), scale(u2, b)));
                    }
                    continue;
                }
                let hit = ColliderHit {
                    signed_distance,
                    point: p,
                    normal,
                    velocity: u,
                };
                let depth = th - hit.signed_distance;
                if depth <= 0.0 {
                    continue;
                }
                p = add(p, scale(hit.normal, depth));
                n_sum = add(n_sum, scale(hit.normal, depth));
                depth_sum += depth;
                if moving {
                    u_sum = add(u_sum, scale(u, depth));
                }
            }
            (p, n_sum, depth_sum, u_sum)
        });
        for (k, &i) in free.iter().enumerate() {
            x[i as usize] = out[k].0;
        }
    }

    /// Writes the current positions into `mesh` (the one the simulation was
    /// built from).
    pub fn write_back(&self, mesh: &mut Mesh) {
        let n = mesh.vertex_slots().min(self.x.len());
        mesh.positions_mut()[..n].copy_from_slice(&self.x[..n]);
    }

    /// Free vertices that are no longer where they started.
    pub fn moved_vertices(&self) -> usize {
        self.free
            .iter()
            .filter(|&&i| self.x[i as usize] != self.pin_pos[i as usize])
            .count()
    }

    /// Strain, speeds, rest and (with `colliders`) penetrations right now,
    /// with the [`WORST_EDGES`] worst edges.
    pub fn report(&self, colliders: &[&ClothCollider]) -> ClothReport {
        self.report_worst(colliders, WORST_EDGES)
    }

    /// [`ClothSim::report`] listing the `worst` edges furthest from their
    /// rest length (0: none).
    pub fn report_worst(&self, colliders: &[&ClothCollider], worst: usize) -> ClothReport {
        let StrainReport { max_strain, p95_strain, max_stretch, max_compression, worst_edges, .. } =
            strain_of(&self.edges, &self.x, worst);
        let mut penetrations = 0;
        let mut max_pen = 0.0f32;
        for &i in &self.free {
            let p = self.x[i as usize];
            let mut inside = 0.0f32;
            for c in colliders {
                // Any depth inside a closed collider; near an open one.
                let reach = if c.is_closed() {
                    f32::INFINITY
                } else {
                    self.opts.thickness.max(1e-4) * 4.0
                };
                if let Some(h) = c.query(p, reach) {
                    if h.signed_distance < 0.0 {
                        inside = inside.max(-h.signed_distance);
                    }
                }
            }
            if inside > 0.0 {
                penetrations += 1;
                max_pen = max_pen.max(inside);
            }
        }
        let pins_moved = self
            .pinned
            .iter()
            .filter(|&&p| self.x[p as usize] != self.pin_pos[p as usize])
            .count();
        ClothReport {
            frames: self.frame,
            seconds: self.frame as f32 / self.opts.fps,
            rest_frame: self.rest_frame,
            high_strain: self.opts.stretch >= 1e4 && p95_strain > 0.1,
            rms_speed: self.rms_speed,
            max_speed: self.max_speed,
            max_substep_move: self.peak_speed / (self.opts.fps * self.opts.substeps as f32),
            max_strain,
            p95_strain,
            max_stretch,
            max_compression,
            worst_edges,
            penetrations,
            max_penetration: max_pen,
            pinned: self.pinned.len(),
            pins_moved,
            target_distance: self.target.as_ref().map(|t| t.distance(&self.x, &self.free)),
        }
    }
}

/// Strain of shape `x` against the rest lengths of `edges` (mesh edges;
/// zero-length rests skipped), with the `worst` worst edges: what
/// [`ClothSim::report_worst`] and [`strain_report`] give.
fn strain_of(edges: &[(u32, u32, f32)], x: &[Point3], worst: usize) -> StrainReport {
    let signed: Vec<EdgeStrain> = edges
        .iter()
        .filter(|e| e.2 > 0.0)
        .map(|&(a, b, l)| {
            let length = length(sub(x[b as usize], x[a as usize]));
            EdgeStrain { a, b, rest: l, length, strain: length / l - 1.0 }
        })
        .collect();
    let max_stretch = signed.iter().map(|e| e.strain).fold(0.0f32, f32::max);
    let max_compression = signed.iter().map(|e| e.strain).fold(0.0f32, f32::min);
    let mut strain: Vec<f32> = signed.iter().map(|e| e.strain.abs()).collect();
    let worst_edges = worst_edges(signed, worst);
    strain.sort_unstable_by(f32::total_cmp);
    let max_strain = strain.last().copied().unwrap_or(0.0);
    let p95_strain = if strain.is_empty() {
        0.0
    } else {
        strain[((strain.len() - 1) as f32 * 0.95).round() as usize]
    };
    StrainReport { edges: strain.len(), max_strain, p95_strain, max_stretch, max_compression, worst_edges }
}

/// The `n` edges of `edges` with the largest `|strain|`, largest first;
/// ties (and NaN, ordered by `f32::total_cmp`) in `(a, b)` order, so the
/// list is the same however the edges are ordered.
fn worst_edges(mut v: Vec<EdgeStrain>, n: usize) -> Vec<EdgeStrain> {
    let order = |x: &EdgeStrain, y: &EdgeStrain| {
        y.strain
            .abs()
            .total_cmp(&x.strain.abs())
            .then((x.a, x.b).cmp(&(y.a, y.b)))
    };
    if n < v.len() {
        if n == 0 {
            return Vec::new();
        }
        v.select_nth_unstable_by(n - 1, order);
        v.truncate(n);
    }
    v.sort_unstable_by(order);
    v
}

fn tri_area(a: Point3, b: Point3, c: Point3) -> f32 {
    0.5 * length(cross(sub(b, a), sub(c, a)))
}

/// Dihedral angle of the hinge `v = [x1, x2, x3, x4]` (edge `x3`-`x4`) and
/// the gradients `∂θ/∂x_k`. `None` if degenerate.
#[inline(always)]
fn dihedral(x: &[Point3], v: [u32; 4]) -> Option<(f32, [Vec3; 4])> {
    let [x1, x2, x3, x4] = v.map(|i| x[i as usize]);
    let e = sub(x4, x3);
    let el2 = dot(e, e);
    let n1 = cross(sub(x1, x3), sub(x1, x4));
    let n2 = cross(sub(x2, x4), sub(x2, x3));
    let l1 = dot(n1, n1);
    let l2 = dot(n2, n2);
    if el2 <= 1e-20 || l1 <= 1e-24 || l2 <= 1e-24 {
        return None;
    }
    let el = el2.sqrt();
    let q1 = scale(n1, 1.0 / l1);
    let q2 = scale(n2, 1.0 / l2);
    let a = scale(n1, 1.0 / l1.sqrt());
    let b = scale(n2, 1.0 / l2.sqrt());
    let theta = libm::atan2f(dot(cross(a, b), e) / el, dot(a, b));
    // With this sign of θ, ∂θ/∂x_k = -u_k for Bridson et al.'s u_k, so the
    // vectors returned (their u_k negated) are g_k = +∂θ/∂x_k.
    let u1 = scale(q1, -el);
    let u2 = scale(q2, -el);
    let u3 = scale(
        add(
            scale(q1, dot(sub(x1, x4), e) / el),
            scale(q2, dot(sub(x2, x4), e) / el),
        ),
        -1.0,
    );
    let u4 = add(
        scale(q1, dot(sub(x1, x3), e) / el),
        scale(q2, dot(sub(x2, x3), e) / el),
    );
    Some((theta, [u1, u2, u3, u4]))
}

/// Colours at least this long are solved in parallel (with the `rayon`
/// feature): every constraint's correction is computed from the same
/// positions, then the corrections are applied in order. No two constraints
/// of a colour share a vertex, so this is bit for bit the sequential result.
#[cfg(feature = "rayon")]
const PAR_COLOR: usize = 1024;

/// Below this `1 - c²` (`c` the cosine between a crease's two contact
/// normals: faces closer than 30° to facing each other) the two contacts
/// are not solved jointly (the push to meet both grows as `1/sqrt`) but
/// shared: see [`crease_push`].
const CREASE_DET_MIN: f32 = 0.25;

/// Pushes `(a, b)` (>= 0) along two contact normals with cosine `c` that
/// leave a point at least the contact distance from both planes, given
/// how far short it is of each (`d1`, `d2`; > 0 is too close): one plane
/// alone where that meets the other too, otherwise both exactly. Where
/// the planes nearly face each other (a slot narrower than twice the
/// contact distance, see [`CREASE_DET_MIN`]) both cannot be met; each gets
/// half its shortfall, so the point settles in the middle. The point moves
/// at most `sqrt(2 / (1 + c))` <= 3.9x the deeper shortfall (meeting both
/// in the narrowest crease solved jointly, 30° between the faces).
fn crease_push(d1: f32, d2: f32, c: f32) -> (f32, f32) {
    if d1 <= 0.0 && d2 <= 0.0 {
        return (0.0, 0.0);
    }
    let a = d1.max(0.0);
    if d2 - c * a <= 0.0 {
        return (a, 0.0);
    }
    let b = d2.max(0.0);
    if d1 - c * b <= 0.0 {
        return (0.0, b);
    }
    let det = 1.0 - c * c;
    if det >= CREASE_DET_MIN {
        (((d1 - c * d2) / det).max(0.0), ((d2 - c * d1) / det).max(0.0))
    } else {
        (0.5 * a, 0.5 * b)
    }
}

/// Substeps between contact-plane refreshes.
const PLANE_REFRESH: u32 = 4;

/// Shape quality (twice the area over the longest edge squared) below
/// which a bound pin's triangle counts as a sliver.
const SLIVER_QUALITY: f32 = 0.02;

/// [moving colliders] State of a simulation with moving colliders.
#[derive(Clone, Debug, Default)]
struct SimMotion {
    /// Pins bound to a collider surface: vertex, collider index, binding.
    binds: Vec<(u32, u32, SurfaceBinding)>,
    /// True while [`ClothSim::step_frame_moving`] steps a frame.
    active: bool,
    /// Fastest collider vertex this frame (m/s).
    max_speed: f32,
    /// Seconds from the colliders' current pose (the start of the plane
    /// window) to the end of the substep being solved (>= 0).
    shift: f32,
    /// Frames in which a collider moved more than an eighth of its size
    /// (thickness, [`ClothCollider::half_size`] x 2, at least twice the
    /// cloth's thickness) in one substep: contact could not keep up, so
    /// cloth may pass through ([`ClothSim::fast_collider_frames`]).
    fast_frames: u32,
    /// Largest distance of a bound pin from its surface point at binding.
    bind_max_offset: f32,
    /// Bound pins on sliver triangles (shape quality below
    /// [`SLIVER_QUALITY`]): their frame turns a lot with small moves.
    bind_slivers: u32,
    /// Contact planes with their surface velocity, at the last refresh.
    planes: Vec<Option<(Point3, Vec3, Vec3)>>,
    /// The same for the second planes ([`ClothSim::planes2`]).
    planes2: Vec<Option<(Point3, Vec3, Vec3)>>,
}

impl SimMotion {
    fn memory_bytes(&self) -> usize {
        self.binds.capacity() * std::mem::size_of::<(u32, u32, SurfaceBinding)>()
            + (self.planes.capacity() + self.planes2.capacity()) * std::mem::size_of::<Option<(Point3, Vec3, Vec3)>>()
    }
}

/// Scratch space for the parallel colour passes.
#[derive(Clone, Debug, Default)]
struct Scratch {
    bend: Vec<Option<(f32, [Vec3; 4])>>,
    iso: Vec<Vec3>,
    /// Per free vertex: new position, depth-weighted contact normal, depth,
    /// depth-weighted surface velocity (moving colliders).
    collide: Vec<(Point3, Vec3, f32, Vec3)>,
}

/// The correction of one bending constraint: `x_m += g_m w_m dl`.
#[inline]
fn bend_delta(x: &[Point3], w: &[f32], k: &Bend, inv_h2: f32) -> Option<(f32, [Vec3; 4])> {
    const PI: f32 = std::f32::consts::PI;
    let (theta, g) = dihedral(x, k.v)?;
    let mut cval = theta - k.rest;
    if cval > PI {
        cval -= 2.0 * PI;
    } else if cval < -PI {
        cval += 2.0 * PI;
    }
    let mut denom = k.alpha * inv_h2;
    for m in 0..4 {
        denom += w[k.v[m] as usize] * dot(g[m], g[m]);
    }
    if denom <= 0.0 {
        return None;
    }
    Some((-cval / denom, g))
}

#[inline]
fn bend_apply(x: &mut [Point3], w: &[f32], k: &Bend, dl: f32, g: &[Vec3; 4]) {
    for m in 0..4 {
        let vi = k.v[m] as usize;
        x[vi] = add(x[vi], scale(g[m], w[vi] * dl));
    }
}

/// A run of consecutive stretch constraints and the vertex range
/// `lo..hi` they touch.
#[derive(Clone, Copy, Debug)]
struct Block {
    start: usize,
    end: usize,
    lo: usize,
    hi: usize,
}

/// Stretch constraints per block.
const BLOCK: usize = 2048;

/// Below this many stretch constraints a cloth is cut into blocks of
/// [`SMALL_BLOCK`] instead, swept round-robin on one thread: on a small
/// cloth the 2048-blocks give one to three blocks per colour, so the sweep
/// is a few serial chains; many short chains interleaved keep the CPU
/// busy. Measured on 4 threads (bench-blender/README.md, "Stretch
/// blocks"): faster up to about 15,000 constraints (a 60 x 60 grid), slower
/// from about 20,000 (70 x 70), so the line sits below that with margin
/// (a 55 x 55 grid). Output changes with the block size.
const SMALL_STRETCH: usize = 12288;

/// Stretch constraints per block below [`SMALL_STRETCH`].
const SMALL_BLOCK: usize = 256;

/// Splits the stretch constraints (in mesh order) into blocks and colours
/// the blocks so the vertex ranges of one colour do not overlap (greedy, in
/// order; usually two colours on a grid). Blocks of a colour can then be
/// swept at the same time, each over its own slice of the positions.
fn stretch_blocks(items: &[Stretch], n: usize) -> (Vec<Vec<Block>>, bool) {
    if items.len() < SMALL_STRETCH {
        let c = colour_blocks(items, n, SMALL_BLOCK);
        // Interleaving needs a colour with two or more blocks. Where the
        // vertex order is scattered (a shuffled or imported garment, or
        // a fan whose constraints all meet at one vertex), every short
        // block overlaps every earlier one and gets a colour of its own:
        // the sweep is then serial in mesh order, and so is the one over
        // long blocks (unions of short blocks that all overlap), which
        // does it with less bookkeeping per colour. Same order, so the
        // same bits; measured 6 % slower on the short blocks for a
        // shuffled 64 x 40 skirt (bench-blender/README.md, "Stretch
        // blocks"). Partly scattered orders keep the short blocks.
        let blocks: usize = c.iter().map(Vec::len).sum();
        if blocks > c.len() {
            return (c, true);
        }
    }
    (colour_blocks(items, n, BLOCK), false)
}

/// Cuts `items` into blocks of `bs` and colours them greedily, in order.
fn colour_blocks(items: &[Stretch], n: usize, bs: usize) -> Vec<Vec<Block>> {
    let mut colours: Vec<Vec<Block>> = Vec::new();
    for start in (0..items.len()).step_by(bs) {
        let end = (start + bs).min(items.len());
        let (lo, hi) = items[start..end].iter().fold((n, 0), |(lo, hi), k| {
            (
                lo.min(k.i.min(k.j) as usize),
                hi.max(k.i.max(k.j) as usize + 1),
            )
        });
        let b = Block { start, end, lo, hi };
        let free = colours
            .iter()
            .position(|c| c.iter().all(|o| o.hi <= b.lo || b.hi <= o.lo));
        match free {
            Some(c) => colours[c].push(b),
            None => colours.push(vec![b]),
        }
    }
    for c in &mut colours {
        c.sort_unstable_by_key(|b| b.lo);
    }
    colours
}

#[cfg(all(test, not(feature = "gpu")))]
std::thread_local! {
    /// Tests only: `ClothSim::new` leaves the stretch constraints in mesh
    /// order (no [`schedule_stretch`]), to compare against the schedule.
    static MESH_ORDER_STRETCH: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// Whether `ClothSim::new` skips [`schedule_stretch`] (tests only).
#[cfg(not(feature = "gpu"))]
#[inline]
fn mesh_order_stretch() -> bool {
    #[cfg(test)]
    {
        MESH_ORDER_STRETCH.with(std::cell::Cell::get)
    }
    #[cfg(not(test))]
    {
        false
    }
}

/// Overlap independent sqrt/div chains in a serial stretch block. A
/// constraint goes one level after the latest use of either endpoint,
/// so even in reverse every vertex sees exactly the same updates. Bound
/// the window to retain locality and never move across a block boundary.
#[cfg(not(feature = "gpu"))]
fn schedule_stretch(items: &mut [Stretch], n: usize) {
    const WINDOW: usize = 128;
    const { assert!(BLOCK % WINDOW == 0) };
    let mut next = vec![0u8; n];
    let mut tmp = [Stretch::default(); WINDOW];
    for chunk in items.chunks_mut(WINDOW) {
        let mut levels = [0u8; WINDOW];
        let mut offsets = [0u8; WINDOW];
        for (k, level) in chunk.iter().zip(&mut levels) {
            let (i, j) = (k.i as usize, k.j as usize);
            *level = next[i].max(next[j]);
            next[i] = *level + 1;
            next[j] = *level + 1;
            offsets[*level as usize] += 1;
        }
        let mut total = 0;
        for count in &mut offsets {
            let len = *count;
            *count = total;
            total += len;
        }
        for (&k, &level) in chunk.iter().zip(&levels) {
            next[k.i as usize] = 0;
            next[k.j as usize] = 0;
            let slot = &mut offsets[level as usize];
            tmp[*slot as usize] = k;
            *slot += 1;
        }
        chunk.copy_from_slice(&tmp[..chunk.len()]);
    }
}

/// One Gauss-Seidel sweep over a block, on its own slice of the positions
/// (`xs[0]` is vertex `off`). `lam` holds each constraint's impulse so far
/// in this substep (XPBD's λ).
fn sweep_block(
    xs: &mut [Point3],
    off: usize,
    w: &[f32],
    items: &[Stretch],
    lam: &mut [f32],
    back: bool,
) {
    let mut one = |(k, lam): (&Stretch, &mut f32)| stretch_one(xs, off, w, k, lam);
    if back {
        items.iter().zip(lam.iter_mut()).rev().for_each(&mut one);
    } else {
        items.iter().zip(lam.iter_mut()).for_each(&mut one);
    }
}

/// Holds each vertex the contact pass pushed (`collide[k]`, for free vertex
/// `free[k]`: the position it left and the sum of its pushes) within `sink`
/// of where the pass left it along the push's direction, so the stretch
/// sweep after that pass may draw it back into the contact skin by at most
/// `sink` (and never through a collider); its other motion is free.
fn bound_sweep(x: &mut [Point3], free: &[u32], collide: &[(Point3, Vec3, f32, Vec3)], sink: f32) {
    for (c, &i) in collide.iter().zip(free) {
        let n2 = dot(c.1, c.1);
        if c.2 <= 0.0 || n2 <= 0.0 {
            continue;
        }
        let n = scale(c.1, 1.0 / n2.sqrt());
        let i = i as usize;
        let dn = dot(sub(x[i], c.0), n);
        if dn < -sink {
            x[i] = add(x[i], scale(n, -sink - dn));
        }
    }
}

/// One XPBD stretch update of constraint `k` on a block's slice of the
/// positions (`xs[0]` is vertex `off`); `lam` is its impulse so far.
#[inline(always)]
fn stretch_one(xs: &mut [Point3], off: usize, w: &[f32], k: &Stretch, lam: &mut f32) {
    let (i, j) = (k.i as usize - off, k.j as usize - off);
    let d = sub(xs[j], xs[i]);
    let l = length(d);
    if l <= 1e-12 {
        return;
    }
    // XPBD: Δλ = (-C - α̃ λ) / (w_i + w_j + α̃); positive pushes the
    // ends apart.
    let dl = (-(l - k.rest) - k.at * *lam) * k.inv_denom;
    *lam += dl;
    let n = scale(d, dl / l);
    xs[i] = sub(xs[i], scale(n, w[k.i as usize]));
    xs[j] = add(xs[j], scale(n, w[k.j as usize]));
}

/// One stretch job: a block's slice of the positions, its impulses and
/// the block.
type SweepJob<'a> = (&'a mut [Point3], &'a mut [f32], &'a Block);

/// Sweeps vertex-disjoint blocks round-robin, one constraint of each in
/// turn: each block's chain in its own order, so the result is the same
/// as sweeping them one by one ([`sweep_block`]), with the chains
/// overlapping in the CPU.
fn sweep_interleaved(jobs: &mut [SweepJob], w: &[f32], items: &[Stretch], back: bool) {
    let n = jobs.iter().map(|j| j.2.end - j.2.start).max().unwrap_or(0);
    for t in 0..n {
        for (xs, lam, b) in jobs.iter_mut() {
            let len = b.end - b.start;
            if t >= len {
                continue;
            }
            let q = if back { len - 1 - t } else { t };
            stretch_one(xs, b.lo, w, &items[b.start + q], &mut lam[q]);
        }
    }
}

/// A stretch sweep: colour by colour (reversed when `back`), the blocks
/// of a colour in parallel (on a small cloth, interleaved on this thread),
/// each swept in mesh order (or reversed). No two blocks of a colour share
/// a vertex, so the result does not depend on the thread count or on the
/// interleaving.
fn sweep_stretch(
    x: &mut [Point3],
    w: &[f32],
    items: &[Stretch],
    lam: &mut [f32],
    blocks: &[Vec<Block>],
    small: bool,
    back: bool,
) {
    for index in 0..blocks.len() {
        let colour = &blocks[if back { blocks.len() - 1 - index } else { index }];
        // Only concurrent or interleaved blocks need disjoint job slices.
        // A scattered mesh often has just one block per colour.
        if colour.len() == 1 || (!small && !cfg!(feature = "rayon")) {
            for b in colour {
                sweep_block(x, 0, w, &items[b.start..b.end], &mut lam[b.start..b.end], back);
            }
            continue;
        }
        // Impulse slices, in constraint order (blocks of a colour hold
        // disjoint constraint ranges).
        let mut by_start: Vec<usize> = (0..colour.len()).collect();
        by_start.sort_unstable_by_key(|&k| colour[k].start);
        let mut lams: Vec<Option<&mut [f32]>> = (0..colour.len()).map(|_| None).collect();
        let mut rest_l: &mut [f32] = &mut *lam;
        let mut base = 0usize;
        for k in by_start {
            let b = &colour[k];
            let (_, r) = std::mem::take(&mut rest_l).split_at_mut(b.start - base);
            let (mine, r) = r.split_at_mut(b.end - b.start);
            lams[k] = Some(mine);
            rest_l = r;
            base = b.end;
        }
        let mut jobs: Vec<SweepJob> = Vec::with_capacity(colour.len());
        let mut rest: &mut [Point3] = &mut *x;
        let mut base = 0usize;
        for (b, l) in colour.iter().zip(lams) {
            let (_, r) = std::mem::take(&mut rest).split_at_mut(b.lo - base);
            let (mine, r) = r.split_at_mut(b.hi - b.lo);
            jobs.push((mine, l.unwrap_or_default(), b));
            rest = r;
            base = b.hi;
        }
        // Small blocks overlap their chains on this thread.
        if small {
            sweep_interleaved(&mut jobs, w, items, back);
            continue;
        }
        #[cfg(feature = "rayon")]
        {
            use rayon::prelude::*;
            jobs.into_par_iter()
                .for_each(|(xs, l, b)| sweep_block(xs, b.lo, w, &items[b.start..b.end], l, back));
        }
    }
}

#[cfg_attr(not(feature = "rayon"), allow(unused_variables, clippy::ptr_arg))]
fn solve_bend(
    x: &mut [Point3],
    w: &[f32],
    c: &Colored<Bend>,
    inv_h2: f32,
    scratch: &mut Vec<Option<(f32, [Vec3; 4])>>,
) {
    for &(s, e) in &c.ranges {
        let items = &c.items[s..e];
        #[cfg(feature = "rayon")]
        if items.len() >= PAR_COLOR && s < c.serial_from {
            if scratch.len() < items.len() {
                scratch.resize(items.len(), None);
            }
            let xr: &[Point3] = x;
            crate::ops::util::fill(&mut scratch[..items.len()], |k| {
                bend_delta(xr, w, &items[k], inv_h2)
            });
            for (k, d) in items.iter().zip(scratch.iter()) {
                if let Some((dl, g)) = d {
                    bend_apply(x, w, k, *dl, g);
                }
            }
            continue;
        }
        for k in items {
            if let Some((dl, g)) = bend_delta(x, w, k, inv_h2) {
                bend_apply(x, w, k, dl, &g);
            }
        }
    }
}

/// The correction of one flat-rest hinge: `x_m += c_m w_m Δλ` with the
/// vector `Δλ = -K / (Σ c_m² w_m + α̃)`.
#[inline]
fn iso_delta(x: &[Point3], k: &Iso) -> Vec3 {
    let mut kv = [0.0f32; 3];
    for m in 0..4 {
        kv = add(kv, scale(x[k.v[m] as usize], k.c[m]));
    }
    scale(kv, k.neg_inv_denom)
}

#[inline]
fn iso_apply(x: &mut [Point3], w: &[f32], k: &Iso, dl: Vec3) {
    for m in 0..4 {
        let vi = k.v[m] as usize;
        x[vi] = add(x[vi], scale(dl, k.c[m] * w[vi]));
    }
}

#[cfg_attr(not(feature = "rayon"), allow(unused_variables, clippy::ptr_arg))]
fn solve_iso(x: &mut [Point3], w: &[f32], c: &Colored<Iso>, scratch: &mut Vec<Vec3>) {
    for &(s, e) in &c.ranges {
        let items = &c.items[s..e];
        #[cfg(feature = "rayon")]
        if items.len() >= PAR_COLOR && s < c.serial_from {
            if scratch.len() < items.len() {
                scratch.resize(items.len(), [0.0; 3]);
            }
            let xr: &[Point3] = x;
            crate::ops::util::fill(&mut scratch[..items.len()], |k| iso_delta(xr, &items[k]));
            for (k, d) in items.iter().zip(scratch.iter()) {
                iso_apply(x, w, k, *d);
            }
            continue;
        }
        for k in items {
            let d = iso_delta(x, k);
            iso_apply(x, w, k, d);
        }
    }
}

/// Bending pass with XPBD multipliers kept over the substep's iterations
/// (`solver_iterations` above 1), colour by colour as [`solve_bend`].
fn solve_bend_lam(x: &mut [Point3], w: &[f32], c: &Colored<Bend>, inv_h2: f32, lam: &mut [f32]) {
    const PI: f32 = std::f32::consts::PI;
    for &(s, e) in &c.ranges {
        for (k, l) in c.items[s..e].iter().zip(&mut lam[s..e]) {
            let Some((theta, g)) = dihedral(x, k.v) else {
                continue;
            };
            let mut cval = theta - k.rest;
            if cval > PI {
                cval -= 2.0 * PI;
            } else if cval < -PI {
                cval += 2.0 * PI;
            }
            let at = k.alpha * inv_h2;
            let mut denom = at;
            for m in 0..4 {
                denom += w[k.v[m] as usize] * dot(g[m], g[m]);
            }
            if denom <= 0.0 {
                continue;
            }
            let dl = (-cval - at * *l) / denom;
            *l += dl;
            bend_apply(x, w, k, dl, &g);
        }
    }
}

/// Flat-hinge pass with XPBD multipliers (see [`solve_bend_lam`]).
fn solve_iso_lam(x: &mut [Point3], w: &[f32], c: &Colored<Iso>, lam: &mut [Vec3]) {
    for &(s, e) in &c.ranges {
        for (k, l) in c.items[s..e].iter().zip(&mut lam[s..e]) {
            let a = k.at;
            let mut kv = [0.0f32; 3];
            for m in 0..4 {
                kv = add(kv, scale(x[k.v[m] as usize], k.c[m]));
            }
            // Δλ = -(K + α̃ λ) / (Σ c² w + α̃); neg_inv_denom = -1 / (Σ c² w + α̃).
            let dl = scale(add(kv, scale(*l, a)), k.neg_inv_denom);
            *l = add(*l, dl);
            iso_apply(x, w, k, dl);
        }
    }
}

#[cfg(test)]
mod tests;
#[cfg(test)]
mod tests_feature;
#[cfg(test)]
mod tests_moving;
#[cfg(test)]
mod tests_rest;
#[cfg(test)]
mod tests_rest_scale;
#[cfg(test)]
mod tests_stiff;
#[cfg(test)]
mod tests_report;
#[cfg(test)]
mod tests_state;
#[cfg(test)]
mod tests_target;
