//! ===================================================================
//! FACE BUDGET INTEGRATION POINT: every op that creates geometry plugs in here.
//! ===================================================================
//!
//! A session has a `max_faces` limit (default [`DEFAULT_MAX_FACES`], set with
//! `{"op":"set_limits","max_faces":N}` or [`Session::set_max_faces`]). Before
//! a command runs, [`Session::predict`] estimates the face count of the
//! object it will produce **from the arguments and the current mesh only,
//! without allocating anything proportional to the output**. If the estimate
//! is over the limit (and above the object's current face count, so ops that
//! do not grow a mesh never fail), the command fails with
//! `budget_exceeded` before any work is done:
//!
//! ```json
//! {"code":"budget_exceeded","op":"create_primitive","estimated_faces":16777216,
//!  "limit":200000,"limit_kind":"object","field":"segments","hint":"lower segments/rings"}
//! ```
//!
//! A second limit, `max_total_faces` (default [`DEFAULT_MAX_TOTAL_FACES`]),
//! caps the faces of all objects together, so `duplicate`, `join` or many
//! small primitives cannot get past the per-object limit. The session total
//! after the command is the sum over objects with the affected object's
//! prediction substituted (a new object is added; `join` without
//! `keep_sources` removes its sources). An object with modifiers counts with
//! its evaluated size: a stack that reads no other object is built, stage by
//! stage and within [`build_cap`], when a command changes the object, and its
//! real faces decide ([`Session::check_bases`]); others are predicted. Over
//! the limit (and above the current total, so shrinking never fails) the same
//! error comes back with `"limit_kind":"total"`:
//!
//! ```json
//! {"code":"budget_exceeded","op":"duplicate","estimated_faces":1048576,
//!  "limit":1000000,"limit_kind":"total","hint":"..."}
//! ```
//!
//! All arithmetic is `u64` and saturating, so absurd arguments (a 2^32
//! segment count, 50 subdivision levels) predict `u64::MAX` instead of
//! overflowing.
//!
//! ## Adding an op (booleans, bevel, array, decimate, ...)
//!
//! [`Session::predict`] matches every [`Command`] variant with no wildcard
//! arm, so a new variant does not compile until it has a budget arm here:
//!
//! 1. Give the kernel op a cheap predictor next to it, e.g.
//!    `pub fn predict_bevel_faces(mesh: &Mesh, edges: usize, segments: u32) -> u64`
//!    (an upper bound is fine; it must not allocate per output face).
//! 2. Add the arm, returning a [`Prediction`] with the op's hint and the
//!    argument that drives the count:
//!
//!    ```ignore
//!    Command::Array { object, count, .. } => {
//!        let m = &self.object(object)?.mesh;
//!        Some(Prediction::grow(m, (m.num_faces() as u64).saturating_mul(*count as u64))
//!            .field("count").hint("lower count"))
//!    }
//!    ```
//!
//!    Return `None` for commands that never add faces (or when the
//!    arguments are invalid: dispatch reports those errors itself).
//! 3. If the prediction needs decoded input (like `import_gltf`, which must
//!    decode base64 first), call [`Session::check_budget_faces`] from the
//!    dispatch arm instead, still before building any geometry.
//!
//! Library callers can ask for an estimate without running anything with
//! [`Session::predict_faces`].

use super::types::{Command, CommandError, PrimitiveKind};
use super::{Saved, Session, SessionObject};
use crate::modifiers::{ModifierEntry, ModifierKind};
use std::sync::Arc;
use crate::{FaceId, Mesh, VertId};

/// Default `max_faces`.
pub const DEFAULT_MAX_FACES: u64 = 200_000;
/// Largest `max_faces` a session accepts.
pub const MAX_FACES_CEILING: u64 = 1 << 24;
/// Default `max_total_faces` (all objects of a session together).
pub const DEFAULT_MAX_TOTAL_FACES: u64 = 1_000_000;
/// Largest `max_total_faces` a session accepts.
pub const MAX_TOTAL_FACES_CEILING: u64 = 1 << 26;

pub(crate) const DEF_SEGMENTS: u32 = 16;
pub(crate) const DEF_SPHERE_RINGS: u32 = 8;
pub(crate) const DEF_TORUS_SEGMENTS: u32 = 24;
pub(crate) const DEF_TORUS_RINGS: u32 = 12;
pub(crate) const DEF_CAPSULE_RINGS: u32 = 4;
pub(crate) const DEF_ICO_SUBDIVISIONS: u32 = 2;
pub(crate) const DEF_CIRCLE_VERTICES: u32 = 32;

/// A predicted output face count.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Prediction {
    /// Faces of the object after the op.
    pub faces: u64,
    /// Faces of that object now (0 for a new object).
    pub current: u64,
    /// Faces of the smaller objects made beside it: they count for the
    /// session's total only, as the other limit is per object.
    pub beside: u64,
    /// Argument that drives the count.
    pub field: Option<&'static str>,
    /// What to change.
    pub hint: &'static str,
    /// It is a modifier stack that [`Session::check_bases`] counts.
    unlimited: bool,
}

impl Prediction {
    /// A new object with `faces` faces.
    pub(crate) fn new_object(faces: u64) -> Self {
        Prediction {
            faces,
            current: 0,
            beside: 0,
            field: None,
            hint: "make it smaller",
            unlimited: false,
        }
    }
    /// An edit of `m` leaving `faces` faces.
    pub(crate) fn grow(m: &Mesh, faces: u64) -> Self {
        Prediction {
            current: m.num_faces() as u64,
            ..Prediction::new_object(faces)
        }
    }
    pub(crate) fn field(mut self, f: &'static str) -> Self {
        self.field = Some(f);
        self
    }
    pub(crate) fn hint(mut self, h: &'static str) -> Self {
        self.hint = h;
        self
    }
}

/// What to do about one that was refused for its own arguments.
const LOWER: &str = "lower the modifier's segments/count/levels, or disable it";

/// What to do about a modifier stack that got too large, best first.
const LESS: &str = "use fewer array copies, then fewer levels or segments in its modifiers, or take them off with remove_modifier (apply_modifier keeps the faces but stops the next edits from multiplying them)";

/// What an object was before a command, by what the command recorded. Each
/// with what its stack was counted as ([`SessionObject::built`]).
enum Before<'a> {
    /// It was not there.
    None,
    Object(&'a SessionObject),
    /// Its mesh is the same, its stack was this one.
    Stack(&'a [ModifierEntry], Option<u64>),
    Both(&'a SessionObject, &'a [ModifierEntry], Option<u64>),
    /// Only its vertices moved, from here.
    Places(&'a [crate::Point3], Option<u64>),
}

/// The objects of `tx` as they were: of each, what was recorded first.
fn before(tx: &[Saved]) -> Vec<(&str, Before<'_>)> {
    let mut was: Vec<(&str, Before)> = Vec::new();
    let mut at = std::collections::HashMap::new();
    for item in tx {
        let (name, b) = match item {
            Saved::Object { name, state, .. } => (name, state.as_deref().map_or(Before::None, Before::Object)),
            Saved::Modifiers { name, entries, built } => (name, Before::Stack(entries, *built)),
            Saved::Positions { name, positions, built, .. } => (name, Before::Places(positions, *built)),
            _ => continue,
        };
        let k = *at.entry(name.as_str()).or_insert(was.len());
        if k == was.len() {
            was.push((name, b));
        } else if let Before::Object(o) = b {
            // (A mesh is recorded before it changes.)
            if let Before::Stack(st, n) = was[k].1 {
                was[k].1 = Before::Both(o, st, n);
            }
        }
    }
    was
}

/// The argument to change when command `op` makes a stack too large.
fn stack_field(op: &str) -> Option<String> {
    matches!(op, "add_modifier" | "set_modifier" | "set_modifiers").then(|| "modifier".into())
}

/// How large a stage may be predicted to get, from its real input, when the
/// stack is to end at `limit` faces or less: a stage is foreseen at least as
/// large as it gets, some larger (`no_stage_makes_more_than_foreseen` in
/// `tests_bases.rs` prints by how much), and a stage that merges can follow.
/// The 4 million (about 0.6 GB) keep what is built for nothing within bounds
/// where `limit` is large.
fn build_cap(limit: u64) -> u64 {
    limit.saturating_mul(4).min(limit.saturating_add(4_000_000))
}

/// Faces of a primitive, from its arguments (defaults as in dispatch).
#[allow(clippy::too_many_arguments)]
pub(crate) fn primitive_faces(
    kind: PrimitiveKind,
    segments: Option<u32>,
    rings: Option<u32>,
    capped: Option<bool>,
    nx: Option<u32>,
    ny: Option<u32>,
    capsule_has_cylinder: bool,
    subdivisions: Option<u32>,
    fill: Option<super::types::CircleFill>,
) -> u64 {
    let m = |a: u64, b: u64| a.saturating_mul(b);
    let seg = |d: u32| segments.unwrap_or(d) as u64;
    let caps = capped.unwrap_or(true) as u64;
    match kind {
        PrimitiveKind::Cube => 6,
        PrimitiveKind::Grid => m(nx.unwrap_or(1).max(1) as u64, ny.unwrap_or(1).max(1) as u64),
        PrimitiveKind::UvSphere => m(seg(DEF_SEGMENTS), rings.unwrap_or(DEF_SPHERE_RINGS) as u64),
        PrimitiveKind::Cylinder => seg(DEF_SEGMENTS).saturating_add(2 * caps),
        PrimitiveKind::Cone => seg(DEF_SEGMENTS).saturating_add(caps),
        PrimitiveKind::Torus => m(
            seg(DEF_TORUS_SEGMENTS),
            rings.unwrap_or(DEF_TORUS_RINGS) as u64,
        ),
        PrimitiveKind::Capsule => {
            let r = rings.unwrap_or(DEF_CAPSULE_RINGS) as u64;
            m(
                seg(DEF_SEGMENTS),
                m(2, r).saturating_add(capsule_has_cylinder as u64),
            )
        }
        PrimitiveKind::IcoSphere => {
            let s = subdivisions.unwrap_or(DEF_ICO_SUBDIVISIONS).clamp(1, 32) as u64;
            4u64.checked_pow((s - 1) as u32).map_or(u64::MAX, |k| k.saturating_mul(20))
        }
        PrimitiveKind::Circle => match fill.unwrap_or_default() {
            super::types::CircleFill::Ngon => 1,
            super::types::CircleFill::TriangleFan => seg(DEF_CIRCLE_VERTICES),
        },
    }
}

/// Region border edges of `faces` (edges of a listed face whose other side
/// is not listed). Dead or out-of-range ids are skipped.
pub(crate) fn region_border_edges(m: &Mesh, faces: &[u32]) -> u64 {
    let mut sel = vec![false; m.face_slots()];
    for &f in faces {
        if m.is_face_alive(FaceId::new(f)) {
            sel[f as usize] = true;
        }
    }
    let mut n = 0u64;
    for &f in faces {
        if !m.is_face_alive(FaceId::new(f)) {
            continue;
        }
        for h in m.face_halfedges(FaceId::new(f)) {
            match m.face(m.twin(h)) {
                Some(g) if sel[g.index()] => {}
                _ => n += 1,
            }
        }
    }
    n
}

/// `spin` / `screw` of `faces` (else the selection, else every face).
fn spin_prediction(
    s: &Session,
    m: &Mesh,
    object: &str,
    faces: &Option<Vec<u32>>,
    steps: u64,
) -> Prediction {
    let fs: Vec<u32> = s
        .predict_faces_arg(object, faces)
        .unwrap_or_else(|| m.faces().map(|f| f.raw()).collect());
    let region = fs
        .iter()
        .filter(|&&f| m.is_face_alive(FaceId::new(f)))
        .count() as u64;
    let border = region_border_edges(m, &fs);
    let others = (m.num_faces() as u64).saturating_sub(region);
    Prediction::grow(
        m,
        crate::ops::predict_spin_faces(others, region, border, steps),
    )
}

fn degree_sum(m: &Mesh, faces: impl Iterator<Item = FaceId>) -> u64 {
    faces.map(|f| m.face_degree(f) as u64).sum()
}

/// The live stacks before a command: those with a remesh, skin or decimate
/// stage, whose size only shows once they are evaluated.
#[derive(Debug, Default)]
pub(super) struct Live {
    /// Faces of the whole session.
    total: u64,
    /// Faces of its live stacks.
    faces: u64,
    /// The objects that have them; none for undo, redo and restore, which
    /// may take a live stage off whatever that leaves: it was accepted once.
    names: std::collections::HashSet<String>,
}

/// A running count of the session's faces, for the growth of live stacks.
pub(super) struct Tally {
    limit: u64,
    /// [`Live::total`] and [`Live::faces`].
    before: (u64, u64),
    pub total: u64,
    live: u64,
    seen: Vec<bool>,
}

impl Session {
    /// Face ids an edit would act on (explicit, else the face selection);
    /// `None` if there are none.
    pub(super) fn predict_faces_arg(&self, object: &str, explicit: &Option<Vec<u32>>) -> Option<Vec<u32>> {
        let o = self.object(object)?;
        match explicit {
            Some(ids) => Some(ids.clone()),
            None if o.selection.domain == super::Domain::Faces && !o.selection.is_empty() => {
                Some(o.selection.ids.clone())
            }
            None => None,
        }
    }

    /// Predicts the face count of the object `cmd` would produce, without
    /// running it. `None`: the command does not add faces, or its arguments
    /// are invalid (running it reports why).
    pub(crate) fn predict(&self, cmd: &Command) -> Option<Prediction> {
        let mesh = |o: &str| self.object(o).map(|o| &o.mesh);
        match cmd {
            Command::CreatePrimitive {
                kind,
                segments,
                rings,
                capped,
                nx,
                ny,
                radius,
                height,
                subdivisions,
                fill,
                ..
            } => {
                let cyl = match kind {
                    PrimitiveKind::Capsule => {
                        let r = radius.unwrap_or(0.25);
                        height.unwrap_or(1.0) * 0.5 - r > 0.0
                    }
                    _ => false,
                };
                let faces = primitive_faces(
                    *kind,
                    *segments,
                    *rings,
                    *capped,
                    *nx,
                    *ny,
                    cyl,
                    *subdivisions,
                    *fill,
                );
                let (field, hint) = match kind {
                    PrimitiveKind::Cube => ("size", "a cube has 6 faces"),
                    PrimitiveKind::Grid => ("nx", "lower nx/ny"),
                    PrimitiveKind::Cylinder | PrimitiveKind::Cone => ("segments", "lower segments"),
                    PrimitiveKind::UvSphere | PrimitiveKind::Torus | PrimitiveKind::Capsule => {
                        ("segments", "lower segments/rings")
                    }
                    PrimitiveKind::IcoSphere => (
                        "subdivisions",
                        "lower subdivisions (each one multiplies the faces by 4)",
                    ),
                    PrimitiveKind::Circle => ("segments", "lower segments"),
                };
                Some(Prediction::new_object(faces).field(field).hint(hint))
            }
            Command::Subdivide { object, levels } => {
                let m = mesh(object)?;
                let l = levels.unwrap_or(1);
                if !(1..=4).contains(&l) {
                    return None; // dispatch reports the valid range
                }
                let first = degree_sum(m, m.faces());
                let f = 4u64
                    .checked_pow(l - 1)
                    .map_or(u64::MAX, |k| first.saturating_mul(k));
                Some(
                    Prediction::grow(m, f)
                        .field("levels")
                        .hint("use fewer levels (each level multiplies the face count by about 4)"),
                )
            }
            Command::Extrude { object, faces, .. } => {
                let m = mesh(object)?;
                let fs = self.predict_faces_arg(object, faces)?;
                let f = (m.num_faces() as u64).saturating_add(region_border_edges(m, &fs));
                Some(
                    Prediction::grow(m, f)
                        .field("faces")
                        .hint("extrude fewer faces"),
                )
            }
            Command::Inset {
                object,
                faces,
                individual,
                ..
            } => {
                let m = mesh(object)?;
                let fs = self.predict_faces_arg(object, faces)?;
                let ring = if *individual {
                    degree_sum(
                        m,
                        fs.iter()
                            .map(|&f| FaceId::new(f))
                            .filter(|&f| m.is_face_alive(f)),
                    )
                } else {
                    region_border_edges(m, &fs)
                };
                let f = (m.num_faces() as u64).saturating_add(ring);
                Some(
                    Prediction::grow(m, f)
                        .field("faces")
                        .hint("inset fewer faces, or inset them as one region (individual: false)"),
                )
            }
            Command::LoopCut {
                object,
                edge: None,
                select: Some(sel),
                cuts,
            } => {
                let idx = self.find(object)?;
                let m = mesh(object)?;
                let reps = self.loop_cut_rings(idx, sel).ok()?.0;
                let f = predict_loop_cuts(m, &reps, cuts.unwrap_or(1));
                Some(
                    Prediction::grow(m, f)
                        .field("cuts")
                        .hint("use fewer cuts, or a narrower select (each ring it touches is cut)"),
                )
            }
            Command::LoopCut {
                object,
                edge: Some(edge),
                cuts,
                ..
            } => {
                let m = mesh(object)?;
                let alive = |v: u32| m.is_vertex_alive(VertId::new(v));
                if !alive(edge[0]) || !alive(edge[1]) {
                    return None;
                }
                let h = m.find_halfedge(VertId::new(edge[0]), VertId::new(edge[1]))?;
                let (ring, closed) = crate::ops::edge_ring(m, h.raw());
                let quads = if closed {
                    ring.len()
                } else {
                    ring.len().saturating_sub(1)
                } as u64;
                let f = (m.num_faces() as u64)
                    .saturating_add(quads.saturating_mul(cuts.unwrap_or(1) as u64));
                Some(Prediction::grow(m, f).field("cuts").hint("use fewer cuts"))
            }
            // Neither or both: an argument error when run.
            Command::LoopCut { .. } => None,
            Command::Tag { .. } | Command::Untag { .. } => None,
            Command::Mirror { object, .. } => {
                let m = mesh(object)?;
                Some(
                    Prediction::grow(m, (m.num_faces() as u64).saturating_mul(2))
                        .hint("reduce the mesh before mirroring"),
                )
            }
            Command::Sweep {
                profile,
                path,
                closed,
                smooth,
                caps,
                ..
            } => Some(
                Prediction::new_object(crate::ops::sweep::predict_sweep_faces(
                    profile.len(),
                    false,
                    path.len(),
                    *closed,
                    smooth.unwrap_or(0),
                    caps.unwrap_or(true),
                ))
                .field("smooth")
                .hint("use fewer path points, profile points or smooth samples"),
            ),
            Command::Pipe {
                path,
                inner_radius,
                segments,
                closed,
                smooth,
                caps,
                ..
            } => Some(
                Prediction::new_object(crate::ops::sweep::predict_sweep_faces(
                    segments.unwrap_or(DEF_SEGMENTS) as usize,
                    inner_radius.is_some(),
                    path.len(),
                    *closed,
                    smooth.unwrap_or(0),
                    caps.unwrap_or(true),
                ))
                .field("segments")
                .hint("lower segments or smooth, or use fewer path points"),
            ),
            // Without the feature, `apply` rejects it before the budget check.
            #[cfg(not(feature = "boolean"))]
            Command::Boolean { .. } => None,
            #[cfg(feature = "boolean")]
            Command::Boolean { object, with, .. } => {
                let a = mesh(object)?;
                let b = mesh(with)?;
                // An estimate (faces(A) + faces(B) + intersection allowance),
                // see `ops::boolean::predict_faces`; the op re-checks strictly.
                Some(
                    Prediction::grow(a, crate::ops::predict_faces(a, b) as u64)
                        .field("with")
                        .hint("use lower-resolution operands"),
                )
            }
            #[cfg(not(feature = "decimate"))]
            Command::Decimate { .. } => None,
            #[cfg(feature = "decimate")]
            Command::Decimate {
                object,
                ratio,
                triangles,
                ..
            } => {
                // Never adds geometry, but the result is all triangles: a quad
                // mesh at ratio 0.9 has more faces after than before. Predict
                // the target (an error target is bounded by the triangulation).
                let m = mesh(object)?;
                let tris = m
                    .faces()
                    .map(|f| m.face_degree(f).saturating_sub(2) as u64)
                    .sum::<u64>();
                let faces = match (ratio, triangles) {
                    (Some(r), _) => ((tris as f64) * f64::from(r.clamp(0.0, 1.0))).floor() as u64,
                    (None, Some(t)) => tris.min(u64::from(*t)),
                    _ => tris,
                };
                Some(
                    Prediction::grow(m, faces)
                        .field(if ratio.is_some() {
                            "ratio"
                        } else {
                            "triangles"
                        })
                        .hint("lower ratio / triangles"),
                )
            }
            Command::Revolve {
                profile,
                segments,
                angle_deg,
                axis,
                closed,
                caps,
                ..
            } => {
                let (mut profile, mut closed) = (profile.clone(), *closed);
                super::shapes::close_repeated_start(&mut profile, &mut closed, &mut None);
                let o = super::shapes::revolve_options(
                    *segments, *angle_deg, *axis, closed, *caps, None,
                );
                let f = crate::ops::predict_revolve_faces(&profile, &o)?;
                Some(
                    Prediction::new_object(f)
                        .field("segments")
                        .hint("lower segments or use fewer profile points"),
                )
            }
            Command::Loft { sections, caps, .. } => {
                let counts = super::shapes::loft_counts(sections)?;
                let f = crate::ops::predict_loft_faces(
                    &counts,
                    crate::ops::LoftOptions {
                        caps: caps.unwrap_or(true),
                    },
                )?;
                Some(
                    Prediction::new_object(f)
                        .field("sections")
                        .hint("use fewer sections or fewer points per section"),
                )
            }
            // Near and far version, always about the same size.
            Command::Animal { .. } => Some(
                Prediction::new_object(12_000)
                    .field("species")
                    .hint("raise max_faces with set_limits"),
            ),
            c @ Command::Asset { .. } => {
                let (kind, mut p) = super::asset_cmd::params_of(c)?;
                // The crown it will really get: leaf cards have more faces.
                if kind == crate::ops::AssetKind::Tree && !self.as_060() {
                    let cards = self.tree_gets_cards(p.textured);
                    p.textured |= cards;
                    p.solid_leaves = !cards;
                }
                let f = self.build_asset(kind, &p).ok()?.mesh.num_faces() as u64;
                let (field, hint) = match kind {
                    crate::ops::AssetKind::Barrel => ("segments", "lower segments or hoops"),
                    crate::ops::AssetKind::Table
                    | crate::ops::AssetKind::Stool
                    | crate::ops::AssetKind::LampPost
                    | crate::ops::AssetKind::PotionBottle
                    | crate::ops::AssetKind::Sword
                    | crate::ops::AssetKind::Shield
                    | crate::ops::AssetKind::Well => ("segments", "lower segments"),
                    crate::ops::AssetKind::House => ("windows", "lower windows or floors"),
                    crate::ops::AssetKind::Fence => ("pickets", "lower pickets or panels"),
                    crate::ops::AssetKind::Staircase => ("steps", "lower steps"),
                    crate::ops::AssetKind::Tree => ("crowns", "lower crowns"),
                    crate::ops::AssetKind::Rock => ("pieces", "lower pieces"),
                    _ => ("kind", "raise max_faces with set_limits"),
                };
                Some(Prediction::new_object(f).field(field).hint(hint))
            }
            c @ Command::Vehicle { .. } => {
                let f = crate::ops::predict_vehicle_faces(&super::vehicle_cmd::params_of(c)?)?;
                let hint = "leave out roof_rack, spoiler and spare_wheel, or set far to true";
                Some(Prediction::new_object(f).field("far").hint(hint))
            }
            Command::Garment {
                kind,
                target_vertices,
                arms,
                ..
            } => match kind {
                // A fixed small mesh.
                super::GarmentKindArg::DressForm => Some(Prediction::new_object(
                    if arms.unwrap_or(true) {
                        crate::ops::garment::dress_form_with_arms(48).1.len()
                    } else {
                        crate::ops::garment::dress_form(48).1.len()
                    } as u64,
                )),
                // About two triangles per vertex; counts land within 5 %.
                // Bad sizes are refused by the op itself (naming the
                // field), not as over budget.
                // A cap: the same, at its own default size.
                super::GarmentKindArg::Cap => {
                    super::garment_cmd::cap_params(cmd).ok()?;
                    let n = target_vertices.unwrap_or(3000) as u64;
                    Some(
                        Prediction::new_object(n * 21 / 10)
                            .field("target_vertices")
                            .hint("lower target_vertices"),
                    )
                }
                super::GarmentKindArg::Tshirt => {
                    super::garment_cmd::tshirt_params(cmd).ok()?;
                    let n = target_vertices.unwrap_or(6000) as u64;
                    Some(
                        Prediction::new_object(n * 21 / 10)
                            .field("target_vertices")
                            .hint("lower target_vertices"),
                    )
                }
            },
            Command::Duplicate { object, .. } => {
                let m = mesh(object)?;
                // An animal's far version is copied too.
                let far = self.find(object).and_then(|i| self.far_of(i));
                let far = far.map_or(0, |k| self.objects[k].mesh.num_faces());
                let (near, far) = (m.num_faces().max(far), m.num_faces().min(far));
                Some(Prediction {
                    beside: far as u64,
                    ..Prediction::new_object(near as u64)
                        .hint("the copy alone is over the limit; reduce the source first")
                })
            }
            Command::Join { objects, .. } => {
                let f = objects
                    .iter()
                    .filter_map(|n| mesh(n))
                    .map(|m| m.num_faces() as u64)
                    .fold(0u64, u64::saturating_add);
                Some(
                    Prediction::new_object(f)
                        .field("objects")
                        .hint("join fewer objects, or reduce them first"),
                )
            }
            Command::Bevel {
                object,
                edges,
                faces,
                vertices,
                select,
                affect,
                segments,
                ..
            } => {
                let idx = self.find(object)?;
                let m = mesh(object)?;
                let seg = segments.unwrap_or(1);
                let t = self
                    .bevel_target(
                        idx,
                        edges.clone(),
                        faces.clone(),
                        vertices.clone(),
                        select.clone(),
                        affect.unwrap_or_default(),
                    )
                    .ok()?;
                let f = match &t.kind {
                    super::edit_ops::BevelTarget::Edges(e) => {
                        crate::ops::predict_bevel_edge_faces(m.num_faces(), e.len(), seg)
                    }
                    super::edit_ops::BevelTarget::Vertices(v) => {
                        let inc: usize = v.iter().map(|&x| m.vertex_outgoing(x).count()).sum();
                        crate::ops::predict_bevel_vertex_faces(m.num_faces(), v.len(), inc, seg)
                    }
                };
                Some(
                    Prediction::grow(m, f as u64)
                        .field("segments")
                        .hint("lower segments or bevel fewer edges"),
                )
            }
            Command::Array {
                object,
                count,
                count2,
                count3,
                ..
            } => {
                let m = mesh(object)?;
                let grid = count2.is_some() || count3.is_some();
                let copies = (*count as u64)
                    .saturating_mul(count2.unwrap_or(1) as u64)
                    .saturating_mul(count3.unwrap_or(1) as u64);
                Some(
                    Prediction::grow(m, (m.num_faces() as u64).saturating_mul(copies))
                        .field(match (count2, count3) {
                            (_, Some(c3)) if *c3 > 1 && count2.unwrap_or(1) <= *c3 => "count3",
                            (Some(_), _) => "count2",
                            _ => "count",
                        })
                        .hint(if grid {
                            "lower count, count2 or count3"
                        } else {
                            "lower count"
                        }),
                )
            }
            Command::Solidify {
                object, fill_rim, ..
            } => {
                let m = mesh(object)?;
                let b: usize = m.boundary_loops().iter().map(|l| l.len()).sum();
                Some(
                    Prediction::grow(
                        m,
                        crate::modifiers::predict_solidify_faces(
                            m.num_faces(),
                            b,
                            fill_rim.unwrap_or(true),
                        ) as u64,
                    )
                    .field("thickness")
                    .hint("solidify a smaller mesh"),
                )
            }
            // Modifier commands leave the cage alone but set the size of the
            // evaluated mesh (preview and export): predict the whole stack.
            Command::AddModifier {
                object,
                modifier,
                index,
            } => {
                let o = self.object(object)?;
                let mut st = o.modifiers.entries().to_vec();
                st.insert(index.unwrap_or(st.len()).min(st.len()), modifier.clone());
                Some(self.stack_prediction(&o.mesh, &st, &o.modifiers))
            }
            Command::SetModifier {
                object,
                index,
                modifier,
                set,
                enabled,
            } => {
                let o = self.object(object)?;
                let mut st = o.modifiers.entries().to_vec();
                let e = st.get_mut(*index)?;
                if let Some(m) = modifier {
                    *e = m.clone();
                } else if let Some(keys) = set {
                    *e = super::merge_modifier(e, keys).ok()?;
                }
                if let Some(b) = enabled {
                    e.enabled = *b;
                }
                Some(self.stack_prediction(&o.mesh, &st, &o.modifiers))
            }
            Command::SetModifiers { object, modifiers } => {
                let o = self.object(object)?;
                Some(self.stack_prediction(&o.mesh, modifiers, &o.modifiers))
            }
            Command::ApplyModifier { object, index, all } => {
                let o = self.object(object)?;
                let st = o.modifiers.entries();
                let sel: Vec<_> = if *all {
                    st.to_vec()
                } else {
                    st.get(index.unwrap_or(0)).cloned().into_iter().collect()
                };
                Some(self.stack_prediction(&o.mesh, &sel, &o.modifiers))
            }
            Command::RemoveModifier { .. } | Command::MoveModifier { .. } => None,
            // Checked in dispatch after base64 decoding, before mesh decoding.
            Command::Helix {
                turns,
                segments_per_turn,
                tube_segments,
                capped,
                output,
                ..
            } => {
                if *output == Some(super::types::HelixOutput::Path) {
                    return None;
                }
                let o = crate::helix::HelixOptions {
                    turns: turns.unwrap_or(3.0),
                    segments_per_turn: segments_per_turn.unwrap_or(32),
                    ..Default::default()
                };
                Some(
                    Prediction::new_object(crate::helix::predict_helix_tube_faces(
                        &o,
                        tube_segments.unwrap_or(8),
                        capped.unwrap_or(true),
                    ))
                    .field("turns")
                    .hint("lower turns, segments_per_turn or tube_segments"),
                )
            }
            Command::Thread {
                length,
                pitch,
                segments,
                rows_per_pitch,
                ..
            } => {
                let o = crate::helix::ThreadOptions {
                    length: length.unwrap_or(1.0),
                    pitch: pitch.unwrap_or(0.1),
                    segments: segments.unwrap_or(32),
                    rows_per_pitch: rows_per_pitch.unwrap_or(12),
                    ..Default::default()
                };
                Some(
                    Prediction::new_object(crate::helix::predict_thread_faces(&o))
                        .field("rows_per_pitch")
                        .hint("lower rows_per_pitch or segments, or raise pitch"),
                )
            }
            Command::ImportGltf { .. } | Command::ImportObj { .. } | Command::ImportStl { .. } => {
                None
            }
            // Exact (an upper bound where a bevel gets narrowed): outlines
            // are worked out once per distinct character, nothing
            // proportional to the output. With per_glyph the whole text
            // counts against max_faces too.
            Command::CreateText { .. } => self.text_prediction(cmd).ok().flatten(),
            // Curve objects have no faces; their samples are capped
            // (`curve::MAX_SAMPLES`).
            Command::CurveCreate { .. } | Command::CurveEdit { .. } => None,
            Command::CurveToMesh { .. } => Some(
                Prediction::new_object(self.predict_curve_mesh(cmd)?)
                    .field("bevel_resolution")
                    .hint("lower bevel_resolution, or the curve's resolution with curve_edit"),
            ),
            Command::LoadFont { .. } => None,
            // Images and vertex colours never add faces.
            Command::LoadImage { .. } | Command::PaintVertexColors { .. } => None,
            // Images only (a material at most): no faces.
            Command::GenerateTexture { .. } => None,
            // A bake writes images, never faces; its work is bounded by
            // MAX_BAKE_RAYS (bake_cmd.rs).
            Command::BakeAo { .. }
            | Command::BakeNormal { .. }
            | Command::BakeCurvature { .. }
            | Command::BakeThickness { .. }
            | Command::BakeLightmap { .. } => None,
            // Skeletons and skin weights never add faces; their work is
            // bounded by `check_weights_work` (rig_cmd.rs) instead.
            Command::CreateSkeleton { .. }
            | Command::AutoWeights { .. }
            | Command::TransferWeights { .. } => None,
            // Fitting moves vertices or only reads; it never adds faces.
            Command::Shrinkwrap { .. }
            | Command::SnapToSurface { .. }
            | Command::CheckPokeThrough { .. } => None,
            // Placement moves whole objects; the contact lint only reads.
            Command::Place { .. } | Command::Align { .. } | Command::CheckContacts { .. } => None,
            // A pose moves vertices only (in the preview, never the mesh).
            Command::Pose { .. } => None,
            // Weight edits change skin weights or a weight layer, never
            // faces; their work is linear in the vertices (smooth: times
            // `repeat`, capped by `check_weight_edit_work`, weights_cmd.rs).
            Command::WeightsNormalize { .. }
            | Command::WeightsLimit { .. }
            | Command::WeightsClean { .. }
            | Command::WeightsAdjust { .. }
            | Command::WeightsMirror { .. }
            | Command::WeightsSmooth { .. }
            | Command::VertexGroupAdd { .. }
            | Command::VertexGroupRename { .. }
            | Command::VertexGroupRemove { .. }
            | Command::VertexGroupAssign { .. }
            | Command::VertexGroupRemoveFrom { .. } => None,
            // Shape keys add offset layers, never faces: their memory
            // (vertex slots x keys) is bounded by `check_shape_key_work`
            // (anim_cmd.rs) instead, like weights.
            Command::ShapeKeyAdd { .. } | Command::ShapeKeyMirror { .. } => None,
            // These move vertices or drop keys; actions hold keys (bounded
            // per channel and per session in anim_cmd.rs). No faces.
            Command::ShapeKeySet { .. }
            | Command::ShapeKeyApply { .. }
            | Command::ShapeKeyRemove { .. }
            | Command::Keyframe { .. }
            | Command::SampleAction { .. }
            | Command::DeleteAction { .. } => None,
            // Constraints move joints, never faces; a bake writes keys,
            // bounded by `check_bake_work` (constraint_cmd.rs).
            Command::ConstraintAdd { .. }
            | Command::ConstraintSet { .. }
            | Command::ConstraintRemove { .. }
            | Command::ConstraintBake { .. } => None,
            // A look adds subdivide and solidify modifiers: predicted like
            // `add_modifier`.
            Command::ClothSimulate {
                object,
                look: Some(l),
                ..
            } => {
                let o = self.object(object)?;
                let look = super::cloth_cmd::cloth_look(l).ok()?;
                let st = super::cloth_cmd::look_stack(o.modifiers.entries(), &look);
                Some(self.stack_prediction(&o.mesh, &st, &o.modifiers))
            }
            // Cloth moves vertices only; its work is bounded by
            // `check_cloth_work` (cloth_cmd.rs) instead.
            Command::ClothSimulate { .. } => None,
            // Hair objects carry strands, not faces: their point count is
            // checked by `check_hair_points` (from the same arguments).
            Command::HairGenerate { .. } | Command::HairInterpolate { .. } => None,
            // Grooming changes strands in place: same point count.
            Command::HairTrim { .. } | Command::HairSmooth { .. } | Command::HairStraighten { .. } | Command::HairClump { .. } | Command::HairFrizz { .. } | Command::HairCurl { .. } | Command::HairComb { .. } | Command::HairSetAttributes { .. } => None,
            // Brushes that add strands are checked by `check_hair_points`.
            Command::HairStroke { .. } => None,
            // Cards: an upper bound over all levels (each level is its own
            // object; the sum keeps the session total honest).
            Command::HairCards {
                object,
                cards,
                max_segments,
                ..
            } => {
                let n = self.object(object)?.hair.as_ref()?.curves.len() as u64;
                Some(
                    Prediction::new_object(super::hair_cards_cmd::predict_triangles(
                        n,
                        cards.as_deref(),
                        max_segments.as_deref(),
                    ))
                    .field("cards"),
                )
            }
            // Fur: every layer is the triangulated surface, plus fins.
            Command::HairFur {
                object,
                layers,
                fins,
                ..
            } => Some(
                Prediction::new_object(super::hair_fur_cmd::predict_faces(mesh(object)?, *layers, *fins))
                    .field("layers")
                    .hint("fewer layers, fins false, or a coarser mesh"),
            ),
            // Scene graph: transforms, links and cameras add no faces.
            // `make_single_user` and `scatter` with output mesh check the
            // exact count themselves, before building; `import_ply` its
            // header's.
            Command::Parent { .. }
            | Command::Unparent { .. }
            | Command::AddEmpty { .. }
            | Command::SetTransform { .. }
            | Command::SetOrigin { .. }
            | Command::Collection { .. }
            | Command::MakeSingleUser { .. }
            | Command::SetLinkedEdit { .. }
            | Command::Scatter { .. }
            | Command::SetCamera { .. }
            | Command::SetLight { .. }
            | Command::ExportObj { .. }
            | Command::ExportPly { .. }
            | Command::Export3mf { .. }
            | Command::ImportPly { .. } => None,
            // Seams and pins change flags only.
            Command::MarkSeam { .. } | Command::UvPin { .. } => None,
            // Shading: flags or normals only.
            Command::ShadeSmooth { .. }
            | Command::ShadeFlat { .. }
            | Command::ShadeAutoSmooth { .. }
            | Command::MarkSharp { .. }
            | Command::ClearSharp { .. }
            | Command::WeightedNormals { .. } => None,
            // Recalculate / flip keep the face count (a partial flip or a
            // fix rebuilds the mesh, about linear in it, and may only drop
            // degenerate faces): predicted as the current count, like the
            // UV edits, so they never fail the budget.
            Command::RecalculateNormals { object, .. } | Command::FlipNormals { object, .. } => {
                let m = mesh(object)?;
                Some(Prediction::grow(m, m.num_faces() as u64))
            }
            // A transfer builds a search tree over the source and queries
            // it once per corner: its work follows the larger of the two
            // meshes, so a source over the face budget (and larger than the
            // target) is refused.
            Command::SetNormals {
                object,
                from_object: Some(src),
                ..
            } => {
                let m = mesh(object)?;
                let s = mesh(src)?;
                Some(
                    Prediction::grow(m, m.num_faces().max(s.num_faces()) as u64)
                        .field("from_object")
                        .hint("decimate the source object first"),
                )
            }
            Command::SetNormals { .. } => None,
            // The UV edits write UVs only: the face count does not change,
            // and their work is about linear in it (like uv_unwrap), so an
            // object already over the face budget is refused.
            Command::UvRelax { object, .. }
            | Command::UvLightmap { object, .. }
            | Command::UvStitch { object, .. }
            | Command::UvAlign { object, .. }
            | Command::UvUdim { object, .. } => {
                let m = mesh(object)?;
                Some(Prediction::grow(m, m.num_faces() as u64))
            }
            // Several objects: the largest one.
            Command::UvTexel {
                object, objects, ..
            } => {
                let m = object
                    .iter()
                    .chain(objects.iter().flatten())
                    .filter_map(|o| mesh(o))
                    .max_by_key(|m| m.num_faces())?;
                Some(Prediction::grow(m, m.num_faces() as u64))
            }
            Command::Bisect {
                object,
                point,
                normal,
                fill,
                clear_inner,
                clear_outer,
                threshold,
            } => {
                let m = mesh(object)?;
                let o = crate::ops::BisectOptions {
                    fill: *fill,
                    clear_inner: *clear_inner,
                    clear_outer: *clear_outer,
                    threshold: threshold.unwrap_or(crate::ops::DEFAULT_BISECT_THRESHOLD),
                };
                let f = crate::ops::predict_bisect_faces(m, point.unwrap_or([0.0; 3]), *normal, &o);
                Some(
                    Prediction::grow(m, f)
                        .field("normal")
                        .hint("bisect a smaller mesh (decimate first), or clear one side"),
                )
            }
            Command::Knife {
                object,
                points,
                closed,
                direction: None,
                ends,
                threshold,
                ..
            } => {
                let m = mesh(object)?;
                let o = crate::ops::KnifeOptions {
                    closed: *closed,
                    ends: ends.unwrap_or_default().into(),
                    threshold: *threshold,
                };
                let f = crate::ops::predict_knife_surface_faces(m, points, &o)?;
                Some(
                    Prediction::grow(m, f)
                        .field("points")
                        .hint("use a simpler line, or decimate the object first"),
                )
            }
            Command::Knife {
                object,
                points,
                closed,
                direction: Some(d),
                through,
                ends,
                threshold,
                ..
            } => {
                let m = mesh(object)?;
                let o = crate::ops::KnifeProjectOptions {
                    direction: *d,
                    through: *through,
                    closed: *closed,
                    ends: ends.unwrap_or_default().into(),
                    threshold: *threshold,
                };
                let f = crate::ops::predict_knife_faces(m, Ok(points), &o)?;
                Some(
                    Prediction::grow(m, f)
                        .field("points")
                        .hint("cut a smaller mesh (decimate first)"),
                )
            }
            Command::KnifeProject {
                object,
                cutter,
                direction,
                through,
                threshold,
            } => {
                let m = mesh(object)?;
                let o = crate::ops::KnifeProjectOptions {
                    direction: *direction,
                    through: *through,
                    closed: true,
                    threshold: *threshold,
                    ..Default::default()
                };
                let f = crate::ops::predict_knife_faces(m, Err(mesh(cutter)?), &o)?;
                Some(
                    Prediction::grow(m, f)
                        .field("cutter")
                        .hint("use a simpler cutter, or decimate the object first"),
                )
            }
            // Dissolving only merges faces.
            Command::Dissolve { .. } | Command::LimitedDissolve { .. } => None,
            // Merging adds no faces.
            Command::Bridge { merge: true, .. } => None,
            Command::Bridge {
                object,
                chains: Some([a, b]),
                cuts,
                ..
            } => {
                let m = mesh(object)?;
                // (A chain the command will refuse needs no budget.)
                let len = |c: &[u32]| {
                    super::edit_fill::chain_through(m, object, c).ok().map(|c| c.len())
                };
                let add = crate::ops::predict_bridge_faces(len(a)?, len(b)?, cuts.unwrap_or(0));
                let f = (m.num_faces() as u64).saturating_add(add);
                Some(Prediction::grow(m, f).field("cuts").hint("use fewer cuts"))
            }
            Command::Bridge {
                object,
                faces: Some(fs),
                cuts,
                ..
            } => {
                let m = mesh(object)?;
                let fs: Vec<crate::FaceId> = fs.iter().map(|&f| crate::FaceId::new(f)).collect();
                let f = crate::ops::predict_bridge_faces_regions(m, &fs, cuts.unwrap_or(0));
                Some(Prediction::grow(m, f).field("cuts").hint("use fewer cuts"))
            }
            Command::Bridge {
                object,
                loops,
                cuts,
                ..
            } => {
                let m = mesh(object)?;
                let hs: Vec<crate::HalfEdgeId> = match loops {
                    Some(vs) => vs
                        .iter()
                        .map(|&v| {
                            m.is_vertex_alive(VertId::new(v))
                                .then(|| m.vertex_outgoing(VertId::new(v)).find(|&h| m.is_boundary_halfedge(h)))
                                .flatten()
                        })
                        .collect::<Option<_>>()?,
                    None => super::edit_fill::open_loops(m),
                };
                if hs.len() != 2 {
                    // No two loops: the face selection is bridged.
                    let o = self.object(object)?;
                    if loops.is_some() || o.selection.domain != super::Domain::Faces {
                        return None;
                    }
                    let fs: Vec<crate::FaceId> =
                        o.selection.ids.iter().map(|&f| crate::FaceId::new(f)).collect();
                    let f = crate::ops::predict_bridge_faces_regions(m, &fs, cuts.unwrap_or(0));
                    return Some(Prediction::grow(m, f).field("cuts").hint("use fewer cuts"));
                }
                let (na, nb) = (super::edit_fill::loop_len(m, hs[0]), super::edit_fill::loop_len(m, hs[1]));
                let f = (m.num_faces() as u64)
                    .saturating_add(crate::ops::predict_bridge_faces(na, nb, cuts.unwrap_or(0)));
                Some(Prediction::grow(m, f).field("cuts").hint("use fewer cuts"))
            }
            Command::Fill { object, .. } => {
                let m = mesh(object)?;
                // At most n + 2 per loop: a fan makes one triangle per loop
                // vertex, triangles n - 2 per outline plus 2 per hole.
                let ls = super::edit_fill::open_loops(m);
                let n: u64 = ls
                    .iter()
                    .map(|&h| super::edit_fill::loop_len(m, h) as u64)
                    .sum();
                let add = n.saturating_add(2 * ls.len() as u64);
                Some(Prediction::grow(m, (m.num_faces() as u64).saturating_add(add)).hint("fill fewer loops"))
            }
            Command::GridFill { object, span, .. } => {
                let m = mesh(object)?;
                let n = super::edit_fill::open_loops(m)
                    .iter()
                    .map(|&h| super::edit_fill::loop_len(m, h) as u64)
                    .max()
                    .unwrap_or(0);
                let a = span.map(|s| s as u64).unwrap_or(n / 4).max(1);
                let b = (n / 2).saturating_sub(a);
                Some(
                    Prediction::grow(m, (m.num_faces() as u64).saturating_add(a.saturating_mul(b)))
                        .field("span")
                        .hint("grid fill a smaller loop"),
                )
            }
            // These never add faces.
            Command::UvUnwrap { object, .. } => {
                // Writes UVs only: the face count does not change.
                let m = mesh(object)?;
                Some(Prediction::grow(m, m.num_faces() as u64))
            }
            // Moving vertices, splitting objects or joining faces: no
            // object grows. (separate's object count is checked in
            // check_edit_b_work.)
            Command::Smooth { .. } | Command::Separate { .. } | Command::TrisToQuads { .. } => None,
            Command::Triangulate { object, faces, .. } => {
                // Corner work is checked separately (check_triangulate_work).
                let m = mesh(object)?;
                let fs = self.predict_faces_arg(object, faces);
                let extra = |f: FaceId| (m.face_degree(f) as u64).saturating_sub(3);
                let add: u64 = match fs {
                    Some(ids) => ids
                        .iter()
                        .map(|&f| FaceId::new(f))
                        .filter(|&f| m.is_face_alive(f))
                        .map(extra)
                        .sum(),
                    None => m.faces().map(extra).sum(),
                };
                Some(
                    Prediction::grow(m, (m.num_faces() as u64).saturating_add(add))
                        .field("faces")
                        .hint("triangulate fewer faces, or decimate first"),
                )
            }
            // Each kept face is clipped to at most one face, then mirrored.
            Command::Symmetrize { object, .. } => {
                let m = mesh(object)?;
                Some(
                    Prediction::grow(m, (m.num_faces() as u64).saturating_mul(2))
                        .hint("decimate the object first"),
                )
            }
            // A hull of n points has at most 2n - 4 triangles.
            Command::ConvexHull {
                object,
                vertices,
                faces,
                name,
                ..
            } => {
                let m = mesh(object)?;
                let n = match (vertices, faces) {
                    (Some(v), _) => v.len() as u64,
                    (None, Some(f)) => degree_sum(
                        m,
                        f.iter()
                            .map(|&x| FaceId::new(x))
                            .filter(|&x| m.is_face_alive(x)),
                    ),
                    (None, None) => m.num_vertices() as u64,
                };
                let hull = n.saturating_mul(2);
                Some(if name.is_some() {
                    Prediction::new_object(hull).hint("hull fewer vertices")
                } else {
                    Prediction::grow(m, (m.num_faces() as u64).saturating_add(hull))
                        .hint("hull fewer vertices")
                })
            }
            // An estimate (the surface's projections in voxels, walls inside
            // overlapping parts included); the op also counts its real faces
            // against `max_faces` before making them.
            Command::Remesh {
                object, voxel_size, ..
            } => {
                let m = mesh(object)?;
                Some(
                    Prediction::grow(m, crate::ops::predict_voxel_faces(m, *voxel_size))
                        .field("voxel_size")
                        .hint("use a larger voxel_size (half the faces at 1.42 times the size)"),
                )
            }
            Command::SkinMesh {
                points,
                edges,
                radius,
                radii,
                even,
                ..
            } => Some(
                Prediction::new_object(crate::ops::predict_skin_faces(
                    &super::remesh_cmd::skin_params(points, edges, *radius, radii, *even),
                ))
                .field("points")
                .hint("use fewer points and edges"),
            ),
            Command::Spin {
                object,
                faces,
                steps,
                ..
            } => {
                let m = mesh(object)?;
                let steps = steps.unwrap_or(12) as u64;
                Some(
                    spin_prediction(self, m, object, faces, steps)
                        .field("steps")
                        .hint("lower steps, or spin fewer faces"),
                )
            }
            Command::Screw {
                object,
                faces,
                steps,
                turns,
                ..
            } => {
                let m = mesh(object)?;
                let t = turns.unwrap_or(1.0).abs();
                if !t.is_finite() {
                    return None;
                }
                let steps = ((steps.unwrap_or(12) as f64) * (t as f64)).ceil().max(1.0);
                let steps = if steps >= u64::MAX as f64 { u64::MAX } else { steps as u64 };
                Some(
                    spin_prediction(self, m, object, faces, steps)
                        .field("steps")
                        .hint("lower steps or turns, or screw fewer faces"),
                )
            }
            Command::DeleteObject { .. }
            | Command::RenameObject { .. }
            // Visibility only: no geometry, and operands read the same mesh.
            | Command::SetVisibility { .. }
            | Command::MergeByDistance { .. }
            | Command::DeleteFaces { .. }
            | Command::Transform { .. }
            | Command::EdgeSlide { .. }
            | Command::VertexSlide { .. }
            | Command::Select { .. }
            | Command::Query { .. }
            | Command::ExportGlb { .. }
            | Command::ExportStl { .. }
            | Command::Undo { .. }
            | Command::Redo { .. }
            | Command::SetLimits { .. }
            // Checkpoints never add faces (restore returns to a state that
            // was within the limits when it was saved).
            | Command::Checkpoint { .. }
            | Command::Restore { .. }
            | Command::ListCheckpoints {}
            | Command::DropCheckpoint { .. }
            | Command::Displace { .. }
            | Command::SetMaterial { .. } => None,
        }
    }

    /// Estimated face count of the object `cmd` would produce, without
    /// running it or allocating its output; `None` if the command adds no
    /// faces (or its arguments are invalid). Imports are not predicted here
    /// (they are checked when run, from the file header).
    pub fn predict_faces(&self, cmd: &Command) -> Option<u64> {
        self.predict(cmd).map(|p| p.faces)
    }

    /// Fails with `budget_exceeded` if `p` is over the per-object limit, or
    /// the session total would go over `max_total_faces` (`removed`: faces
    /// of the objects the command replaces or deletes, counted as now).
    pub(crate) fn check_prediction(
        &self,
        op: &str,
        p: Prediction,
        removed: u64,
    ) -> Result<(), CommandError> {
        let limit = self.max_faces();
        if p.faces > limit && p.faces > p.current {
            return Err(CommandError::BudgetExceeded {
                op: op.into(),
                estimated_faces: p.faces,
                limit,
                limit_kind: Some("object".into()),
                field: p.field.map(str::to_string),
                hint: p.hint.into(),
            });
        }
        let total_now = self.total_faces();
        let total = total_now
            .saturating_sub(removed)
            .saturating_add(p.faces)
            .saturating_add(p.beside);
        let tlimit = self.max_total_faces();
        if total > tlimit && total > total_now {
            return Err(CommandError::BudgetExceeded {
                op: op.into(),
                estimated_faces: total,
                limit: tlimit,
                limit_kind: Some("total".into()),
                field: p.field.map(str::to_string),
                hint:
                    "delete_object or decimate objects you no longer need, or make this one smaller"
                        .into(),
            });
        }
        Ok(())
    }

    /// Estimated faces after the enabled modifiers of `stack` run on `m`
    /// (see [`stack_faces`]), for an object whose current stack is
    /// `bound`. A boolean stage counts what its operand is now
    /// ([`Session::operand_now`]).
    pub(super) fn stack_prediction(
        &self,
        m: &Mesh,
        stack: &[crate::modifiers::ModifierEntry],
        bound: &crate::modifiers::ModifierStack,
    ) -> Prediction {
        self.stack_prediction_by(m, stack, bound, &|n| self.objects.iter().position(|o| o.name == n))
    }

    /// The same; `find` gives an object's index by name.
    fn stack_prediction_by(
        &self,
        m: &Mesh,
        stack: &[crate::modifiers::ModifierEntry],
        bound: &crate::modifiers::ModifierStack,
        find: &dyn Fn(&str) -> Option<usize>,
    ) -> Prediction {
        let f = stack_faces(m, stack, &|with| self.operand_now(bound, with, find(with)));
        let mut p = Prediction::grow(m, f)
            .field("modifier")
            .hint(LOWER);
        p.unlimited = Self::is_unlimited(stack);
        p
    }

    /// Faces of one object for the session total: its own faces; what its
    /// stack was counted as ([`SessionObject::built`], never built only to
    /// know it); the predicted size of the stack; the real size where
    /// no prediction from the base holds
    /// ([`needs_face_limit`](crate::modifiers::ModifierStack::needs_face_limit)).
    fn object_total_faces(&self, o: &super::SessionObject) -> u64 {
        self.object_total_faces_by(o, &|n| self.objects.iter().position(|o| o.name == n))
    }

    /// The same; `find` gives an object's index by name.
    fn object_total_faces_by(
        &self,
        o: &super::SessionObject,
        find: &dyn Fn(&str) -> Option<usize>,
    ) -> u64 {
        if let Some((s, _)) = o.shared() {
            // Stored once, however many copies show it.
            return s.mesh.num_faces() as u64;
        }
        if o.modifiers.is_empty() {
            o.mesh.num_faces() as u64
        } else if let Some(n) = o.built {
            n
        } else if o.modifiers.needs_face_limit() {
            o.modifiers.faces_at(Self::state_stamp(o), &o.mesh)
        } else {
            self.stack_prediction_by(&o.mesh, o.modifiers.entries(), &o.modifiers, find)
                .faces
        }
    }

    /// The live stacks before `cmd`; `None` when there are none and `cmd`
    /// makes none.
    pub(super) fn live_before(&self, cmd: &Command) -> Option<Live> {
        let makes = matches!(
            cmd,
            Command::AddModifier { .. }
                | Command::SetModifier { .. }
                | Command::SetModifiers { .. }
                | Command::Restore { .. }
                | Command::Undo { .. }
                | Command::Redo { .. }
        );
        let back = matches!(cmd, Command::Restore { .. } | Command::Undo { .. } | Command::Redo { .. });
        let mut live = self.objects.iter().filter(|o| o.modifiers.needs_face_limit()).peekable();
        if !makes && live.peek().is_none() {
            return None;
        }
        let mut before = Live::default();
        for o in live {
            before.faces = before.faces.saturating_add(self.object_total_faces(o));
            if !back {
                before.names.insert(o.name.clone());
            }
        }
        before.total = self.total_faces();
        Some(before)
    }

    /// A count of the session that starts with the objects `keep` accepts;
    /// `None` when the running command cannot make live stacks grow.
    pub(super) fn tally(&self, keep: impl Fn(&super::SessionObject) -> bool) -> Option<Tally> {
        let before = self.live.as_ref()?;
        let live = |o: &super::SessionObject| o.modifiers.needs_face_limit();
        self.objects.iter().any(|o| live(o)).then(|| Tally {
            limit: self.max_total_faces(),
            before: (before.total, before.faces),
            total: self.faces_where(|o| !live(o) && keep(o)),
            live: 0,
            seen: vec![false; self.objects.len()],
        })
    }

    /// Counts object `i` (once) if its stack is live, evaluating it. True
    /// when that is over the limit: what live stacks have cached is
    /// dropped then, and the command must be refused.
    pub(super) fn count_live(&self, t: &mut Tally, i: usize) -> bool {
        let o = &self.objects[i];
        if o.modifiers.needs_face_limit() && !std::mem::replace(&mut t.seen[i], true) {
            let f = self.object_total_faces(o);
            t.total = t.total.saturating_add(f);
            t.live = t.live.saturating_add(f);
        }
        let over = t.total > t.limit && t.total > t.before.0 && t.live > t.before.1;
        if over {
            for o in self.objects.iter().filter(|o| o.modifiers.needs_face_limit()) {
                o.modifiers.clear_cache();
            }
        }
        over
    }

    /// `o` had a live stack before the running command and has none now.
    pub(super) fn lost_live(&self, o: &super::SessionObject) -> bool {
        let was = self.live.as_ref().is_some_and(|l| l.names.contains(&o.name));
        was && !o.modifiers.needs_face_limit()
    }

    /// After the command and its binding (`stop`: what that found): refused
    /// if its live stacks grew and took the session over `max_total_faces`,
    /// or if a stack that is not live any more did, or is over `max_faces`
    /// itself (the caller rolls it back). Live stacks are evaluated one by
    /// one, up to the first that goes over. Other growth was checked by
    /// [`Session::check_budget`], or is only warned about
    /// ([`Session::total_after_operands`]).
    pub(super) fn check_live(&self, op: &str, stop: super::operands::Stop) -> Result<(), CommandError> {
        let refuse = |faces: u64, limit: u64, kind: &str| {
            let hint = match op {
                "undo" | "redo" | "restore" => {
                    format!("live remesh, skin and decimate stages would grow back that far: raise max_total_faces with set_limits, then {op} again")
                }
                _ if kind == "object" => "only a live remesh, skin or decimate stage kept the rest of the stack below the limit: lower the other modifiers' count/levels first, or disable them".into(),
                _ => "live remesh, skin and decimate stages would grow that far (counted up to the first object over the limit): use a larger voxel_size, or delete_object or decimate objects you no longer need".into(),
            };
            Err(CommandError::BudgetExceeded {
                op: op.into(),
                estimated_faces: faces,
                limit,
                limit_kind: Some(kind.into()),
                field: None,
                hint,
            })
        };
        if let Some(f) = stop.left {
            return refuse(f, self.max_faces(), "object");
        }
        let over = stop.over.or_else(|| {
            let mut t = self.tally(|_| true)?;
            (0..self.objects.len()).any(|i| self.count_live(&mut t, i)).then_some(t.total)
        });
        let limit = self.max_total_faces();
        if let Some(total) = over {
            return refuse(total, limit, "total");
        }
        if self.objects.iter().any(|o| self.lost_live(o)) {
            let total = self.total_faces();
            if total > limit && self.live.as_ref().is_some_and(|b| total > b.total) {
                return refuse(total, limit, "total");
            }
        }
        Ok(())
    }

    /// Whether nothing but [`Session::check_bases`] holds a stack to
    /// `max_faces`: it has no stage that reads an operand or makes its own
    /// number of faces, so its stages have no limit.
    fn is_unlimited(entries: &[ModifierEntry]) -> bool {
        use ModifierKind as K;
        !entries.is_empty()
            && !entries.iter().any(|e| {
                e.kind.operand_name().is_some()
                    || matches!(e.kind, K::Remesh(_) | K::Decimate(_) | K::Skin(_))
            })
    }

    /// The real faces of `o`'s unlimited stack, built stage by stage (and
    /// kept for whoever reads it next). `Err`: a stage would have passed
    /// `cap`, by this estimate; nothing of it is kept.
    fn build(o: &SessionObject, cap: u64) -> Result<u64, u64> {
        // (One is left when the last stage that needed it just went.)
        o.modifiers.set_face_limit(None);
        o.modifiers.faces_within(Self::state_stamp(o), &o.mesh, cap)
    }

    /// The mesh of object `idx` with entry `index` of its stack alone applied,
    /// for `apply_modifier`, refused by the faces it really has. `None`: the
    /// entry's stages have a limit or an old log runs, and
    /// [`Session::check_budget`] has checked the estimate.
    pub(super) fn one_entry(
        &self,
        op: &str,
        idx: usize,
        index: usize,
    ) -> Result<Option<(Mesh, crate::modifiers::ModifierOutput)>, CommandError> {
        let o = &self.objects[idx];
        let one = o.modifiers.entries().get(index..index + 1).unwrap_or_default();
        if self.as_070() || !Self::is_unlimited(one) {
            return Ok(None);
        }
        let cap = build_cap(self.max_faces().max(o.mesh.num_faces() as u64));
        let made = o
            .modifiers
            .entry_within(&o.mesh, index, cap)
            .map_err(|e| super::edit_ops::failed("apply_modifier", e))?;
        let n = made.as_ref().map_or_else(|&n| n, |(m, _)| m.num_faces() as u64);
        let p = Prediction::grow(&o.mesh, n).field("modifier").hint(LOWER);
        self.check_prediction(op, p, self.object_total_faces(o))?;
        // (Over the cap is over the limit and more than there was.)
        Ok(made.ok())
    }

    /// Whether `o` has an unlimited stack of more than `max_faces`.
    pub(super) fn is_over(&self, o: &SessionObject) -> bool {
        let limit = self.max_faces();
        !self.as_070()
            && Self::is_unlimited(o.modifiers.entries())
            && !matches!(Self::build(o, build_cap(limit)), Ok(n) if n <= limit)
    }

    /// The faces of `o`'s stack as it was: built again if it was not
    /// counted. A stack whose stages had a limit counts as its mesh alone:
    /// whatever it made was held back.
    fn faces_before(o: &SessionObject, b: &Before) -> u64 {
        let of = |m: &Mesh, st: &[ModifierEntry], built: Option<u64>| {
            if !Self::is_unlimited(st) {
                return m.num_faces() as u64;
            }
            built.unwrap_or_else(|| {
                let st = crate::modifiers::ModifierStack::from_entries(st.to_vec());
                st.evaluate_view(m).num_faces() as u64
            })
        };
        match b {
            Before::None => 0,
            Before::Object(w) if Self::is_unlimited(w.modifiers.entries()) => {
                w.built.unwrap_or_else(|| w.modifiers.evaluate_view(&w.mesh).num_faces() as u64)
            }
            Before::Object(w) => w.mesh.num_faces() as u64,
            Before::Both(w, st, n) => of(&w.mesh, st, *n),
            Before::Stack(st, n) => of(&o.mesh, st, *n),
            Before::Places(_, Some(n)) => *n,
            Before::Places(p, None) => {
                let mut m = o.mesh.clone();
                if m.pos.len() == p.len() {
                    m.pos.copy_from_slice(p);
                }
                of(&m, o.modifiers.entries(), None)
            }
        }
    }

    /// Whether the command is a `decimate` that left fewer triangles under
    /// its modifiers. It can count more faces all the same, as it makes
    /// triangles of quads; that is no growth.
    fn decimated(op: &str, o: &SessionObject, b: &Before) -> bool {
        let triangles = |o: &SessionObject| super::mesh_tris(o.evaluated_view().topology());
        matches!(b, Before::Object(w) if op == "decimate" && triangles(o) < triangles(w))
    }

    /// Builds the unlimited modifier stacks on the meshes that the command
    /// which recorded `tx` changed or made, counts their real faces
    /// ([`SessionObject::built`]), and refuses the command if one has more
    /// than `max_faces` and more than before. True if one grew: then
    /// [`Session::check_bases_total`] has to follow. Stacks whose stages have
    /// a limit are left to that and to [`Session::check_live`]. (Commands of
    /// 0.6.0 and 0.7.0 had no such check: they leave the stack uncounted.)
    #[inline(never)]
    pub(super) fn check_bases(&mut self, op: &str, tx: &[Saved]) -> Result<bool, CommandError> {
        let touched = before(tx);
        // Many items: a map built once, not a scan for each.
        let at: Vec<Option<usize>> = if touched.len() > 8 {
            let index = self.name_index();
            touched.iter().map(|(n, _)| index.get(n).copied()).collect()
        } else {
            let find = |n: &str| self.objects.iter().position(|o| o.name == n);
            touched.iter().map(|(n, _)| find(n)).collect()
        };
        // The parts of an object come from it, not from nothing.
        let whole = touched.iter().find_map(|(_, b)| match b {
            Before::Object(o) if op == "separate" => Some(Before::Object(o)),
            _ => None,
        });
        let limit = self.max_faces();
        let mut grew = false;
        for ((name, b), i) in touched.iter().zip(at) {
            let Some(i) = i else { continue };
            let o = &self.objects[i];
            if matches!(b, Before::Object(w) if std::ptr::eq(*w, &**o)) {
                continue;
            }
            if self.as_070() || !Self::is_unlimited(o.modifiers.entries()) {
                if o.built.is_some() {
                    Arc::make_mut(&mut self.objects[i]).built = None;
                }
                continue;
            }
            let b = match (b, &whole) {
                (Before::None, Some(w)) => w,
                _ => b,
            };
            let mut now = Self::build(o, build_cap(limit));
            if !matches!(now, Ok(n) if n <= limit) {
                let old = Self::faces_before(o, b);
                if now.is_err() && old > limit {
                    // As large as it was it may stay.
                    now = Self::build(o, build_cap(old));
                }
                if !matches!(now, Ok(n) if n <= old || Self::decimated(op, o, b)) {
                    let (Ok(n) | Err(n)) = now;
                    return Err(CommandError::BudgetExceeded {
                        op: op.into(),
                        estimated_faces: n,
                        limit,
                        limit_kind: Some("object".into()),
                        field: stack_field(op),
                        hint: format!(
                            "that is '{name}' with its modifiers ({} on the mesh itself): {LESS}",
                            o.mesh.num_faces()
                        ),
                    });
                }
            }
            let (Ok(n) | Err(n)) = now;
            let had = match b {
                Before::None => Some(0),
                Before::Object(w) if w.modifiers.is_empty() => Some(w.mesh.num_faces() as u64),
                Before::Object(w) => w.built,
                Before::Both(_, _, n) | Before::Stack(_, n) | Before::Places(_, n) => *n,
            };
            grew |= had.is_none_or(|had| n > had);
            if o.built != Some(n) {
                Arc::make_mut(&mut self.objects[i]).built = Some(n);
            }
        }
        Ok(grew)
    }

    /// When a stack grew ([`Session::check_bases`]): refused if that took the
    /// session over `max_total_faces`. After [`Session::check_live`], as the
    /// total reads every live stack.
    pub(super) fn check_bases_total(&self, op: &str, tx: &[Saved]) -> Result<(), CommandError> {
        let (total, limit) = (self.total_faces(), self.max_total_faces());
        if total <= limit || self.live.as_ref().is_some_and(|l| total <= l.total) {
            return Ok(());
        }
        // Real sizes on both sides: an object of an old file goes from its
        // estimate to its count without having grown.
        let (mut old, mut now) = (0u64, 0u64);
        for (name, b) in before(tx) {
            let o = self.objects.iter().find(|o| o.name == name);
            let had = match (&b, o) {
                (Before::Object(w), _) if !Self::is_unlimited(w.modifiers.entries()) => self.object_total_faces(w),
                (Before::Object(w), _) => Self::faces_before(w, &b),
                (_, Some(o)) => Self::faces_before(o, &b),
                (_, None) => 0,
            };
            old = old.saturating_add(had);
            now = now.saturating_add(match o {
                Some(o) if Self::decimated(op, o, &b) => had.min(self.object_total_faces(o)),
                Some(o) => self.object_total_faces(o),
                None => 0,
            });
        }
        if now <= old {
            return Ok(());
        }
        Err(CommandError::BudgetExceeded {
            op: op.into(),
            estimated_faces: total,
            limit,
            limit_kind: Some("total".into()),
            field: stack_field(op),
            hint: format!("objects count with their modifiers: {LESS}, or delete_object what you no longer need"),
        })
    }

    /// After a rebind grew the objects that use boolean operands by `grew`
    /// predicted faces (not checked before the command, since only binding
    /// shows it): a warning when that growth took the session past
    /// `max_total_faces` (not when it was over already).
    pub(super) fn total_after_operands(&self, grew: i128) -> Option<String> {
        if grew <= 0 {
            return None;
        }
        let total = self.total_faces();
        let limit = self.max_total_faces();
        let before = (total as i128 - grew).max(0) as u64;
        (total > limit && before <= limit).then(|| {
            format!(
                "objects that use a changed boolean operand grew: the session now has about {total} faces, over max_total_faces {limit}; commands that add faces will fail until objects are removed or reduced (or raise it with set_limits)"
            )
        })
    }

    /// Faces of all objects together (the quantity `max_total_faces`
    /// limits); objects with modifiers count with their evaluated size:
    /// predicted where a stage reads another object, and where commands of
    /// 0.7.1 and older ([`Session::set_replay_070`]) left the object as it is.
    pub fn total_faces(&self) -> u64 {
        self.faces_where(|_| true)
    }

    /// [`Session::total_faces`] of the objects `keep` accepts.
    fn faces_where(&self, keep: impl Fn(&super::SessionObject) -> bool) -> u64 {
        let mut seen = std::collections::HashSet::new();
        // (Built once, when the first object asks: not a scan per host.)
        let index = std::cell::OnceCell::new();
        let find = |n: &str| index.get_or_init(|| self.name_index()).get(n).copied();
        self.objects
            .iter()
            .filter(|o| keep(o))
            .filter(|o| o.shared().is_none_or(|(s, _)| seen.insert(Arc::as_ptr(s))))
            .map(|o| self.object_total_faces_by(o, &find))
            .fold(0, u64::saturating_add)
    }

    /// Faces (as counted by [`Session::total_faces`]) of the objects `cmd`
    /// replaces or removes: the object an edit changes; nothing for commands
    /// that add a new object, except `join`'s removed sources.
    fn replaced_faces(&self, cmd: &Command) -> u64 {
        let of = |n: &str| self.object(n).map_or(0, |o| self.object_total_faces(o));
        match cmd {
            Command::CreatePrimitive { .. }
            | Command::Sweep { .. }
            | Command::Pipe { .. }
            | Command::SkinMesh { .. }
            | Command::Revolve { .. }
            | Command::Loft { .. }
            | Command::Animal { .. }
            | Command::Asset { .. }
            | Command::Vehicle { .. }
            | Command::Garment { .. }
            | Command::Duplicate { .. }
            | Command::ImportGltf { .. }
            | Command::ImportObj { .. }
            | Command::ImportStl { .. }
            | Command::Helix { .. }
            | Command::Thread { .. }
            | Command::HairGenerate { .. }
            | Command::HairInterpolate { .. }
            | Command::HairCards { .. }
            | Command::HairFur { .. }
            | Command::CurveCreate { .. }
            | Command::CurveToMesh { .. }
            | Command::CreateText { .. } => 0,
            Command::ConvexHull { name: Some(_), .. } => 0,
            Command::Join {
                objects,
                keep_sources,
                ..
            } => {
                if *keep_sources {
                    0
                } else {
                    let mut seen: Vec<&str> = Vec::new();
                    objects
                        .iter()
                        .filter(|n| {
                            let new = !seen.contains(&n.as_str());
                            seen.push(n);
                            new
                        })
                        .map(|n| of(n))
                        .fold(0, u64::saturating_add)
                }
            }
            c => super::command_object(c).map_or(0, of),
        }
    }

    /// Budget check for a new object of `faces` faces (for dispatch arms
    /// that can only predict after decoding their input, like imports).
    pub(crate) fn check_budget_faces(
        &self,
        op: &str,
        faces: u64,
        field: Option<&'static str>,
        hint: &'static str,
    ) -> Result<(), CommandError> {
        let mut p = Prediction::new_object(faces).hint(hint);
        p.field = field;
        self.check_prediction(op, p, 0)
    }

    /// The `create_text` prediction: `Ok(None)` when the arguments are bad
    /// (the command reports that), an error when the font's outlines are
    /// too complex (reported here, before anything else runs).
    fn text_prediction(&self, cmd: &Command) -> Result<Option<Prediction>, CommandError> {
        let Command::CreateText { text, font, .. } = cmd else {
            return Ok(None);
        };
        let Some(args) = super::text_cmd::TextArgs::of(cmd) else {
            return Ok(None);
        };
        let (Ok(o), Ok(f)) = (
            super::text_cmd::text_options(&args),
            self.text_font(font.as_deref()),
        ) else {
            return Ok(None);
        };
        let faces = crate::text::predict_faces(text, f, &o).map_err(super::text_cmd::text_error)?;
        Ok(Some(
            Prediction::new_object(faces)
                .field("text")
                .hint("shorten the text, lower bevel_segments / curve_segments, or split it over several create_text commands"),
        ))
    }

    /// Runs the budget check for `cmd` (before dispatch).
    pub(crate) fn check_budget(&self, cmd: &Command) -> Result<(), CommandError> {
        self.check_weights_work(cmd)?;
        self.check_shape_key_work(cmd)?;
        self.check_cloth_work(cmd)?;
        self.check_hair_points(cmd)?;
        self.check_edit_b_work(cmd)?;
        self.check_weight_edit_work(cmd)?;
        self.check_bake_work(cmd)?;
        if matches!(cmd, Command::CreateText { .. }) {
            return match self.text_prediction(cmd)? {
                Some(p) => self.check_prediction(cmd.op_name(), p, 0),
                None => Ok(()),
            };
        }
        let Some(mut p) = self.predict(cmd) else { return Ok(()) };
        if !self.as_070() {
            match cmd {
                // Built and counted when the command has run.
                Command::AddModifier { .. } | Command::SetModifier { .. } | Command::SetModifiers { .. }
                    if p.unlimited =>
                {
                    return Ok(())
                }
                // One alone: counted where it is built ([`Session::one_entry`]).
                Command::ApplyModifier { all: false, .. } if p.unlimited => return Ok(()),
                // What it bakes is built anyway.
                Command::ApplyModifier { object, all: true, .. } if p.unlimited => {
                    if let Some(o) = self.object(object) {
                        let cap = build_cap(self.max_faces().max(p.current));
                        let (Ok(n) | Err(n)) = Self::build(o, cap);
                        p.faces = n;
                    }
                }
                _ => {}
            }
        }
        self.check_prediction(cmd.op_name(), p, self.replaced_faces(cmd))
    }
}

/// Most hair points of all hair objects of a session together (64 Mi,
/// about 800 MB of positions).
pub const MAX_TOTAL_HAIR_POINTS: u64 = 1 << 26;

impl Session {
    /// `hair_generate` / `hair_interpolate`: the strand points they would
    /// make (count x points, or density x the surface's area x points),
    /// against [`crate::strands::MAX_POINTS`] per object and
    /// [`MAX_TOTAL_HAIR_POINTS`] for the session. Checked before anything
    /// is allocated; errors are `budget_exceeded` with `limit_kind`
    /// `hair_points` (`estimated_faces` then counts points).
    fn check_hair_points(&self, cmd: &Command) -> Result<(), CommandError> {
        let Some(p) = self.predict_hair_points(cmd) else {
            return Ok(());
        };
        let field = match cmd {
            Command::HairGenerate {
                density: Some(_), ..
            }
            | Command::HairInterpolate {
                density: Some(_), ..
            } => "density",
            Command::HairCurl { .. } => "subdivision",
            _ => "count",
        };
        let err = |est: u64, limit: u64, kind: &str| CommandError::BudgetExceeded {
            op: cmd.op_name().into(),
            estimated_faces: est,
            limit,
            limit_kind: Some(kind.into()),
            field: Some(field.into()),
            hint: match cmd {
                Command::HairCurl { .. } => {
                    "lower subdivision (estimated_faces counts strand points here)"
                }
                _ => "lower count, density or points (estimated_faces counts strand points here)",
            }
            .into(),
        };
        if p > crate::strands::MAX_POINTS {
            return Err(err(p, crate::strands::MAX_POINTS, "hair_points"));
        }
        // A stroke or a curl replaces its own object's points.
        let replaced = match cmd {
            Command::HairStroke { object, .. } | Command::HairCurl { object, .. } => {
                Some(object.as_str())
            }
            _ => None,
        };
        let total = self
            .objects
            .iter()
            .filter(|o| Some(o.name.as_str()) != replaced)
            .filter_map(|o| o.hair.as_ref())
            .map(|h| h.curves.num_points() as u64)
            .fold(p, u64::saturating_add);
        if total > MAX_TOTAL_HAIR_POINTS {
            return Err(err(total, MAX_TOTAL_HAIR_POINTS, "hair_points_total"));
        }
        Ok(())
    }
}

/// Faces after cutting `cuts` loops through each ring of `reps` (one edge
/// per ring, rings disjoint): a quad crossed by rings in both directions
/// ends up as `(cuts+1)^2` faces, in one direction as `cuts+1`.
pub(crate) fn predict_loop_cuts(m: &Mesh, reps: &[crate::EdgeId], cuts: u32) -> u64 {
    use crate::HalfEdgeId;
    // Per face slot: crossed in direction 0 / 1 (edge parity in the loop).
    let mut dir = vec![[false; 2]; m.face_slots()];
    for &e in reps {
        let (ring, _) = crate::ops::edge_ring(m, e.halfedge(0).raw());
        let mut hits: Vec<(u32, usize)> = Vec::new();
        for &h in &ring {
            for h in [h, h ^ 1] {
                let Some(f) = m.face(HalfEdgeId::new(h)) else {
                    continue;
                };
                if m.face_degree(f) != 4 {
                    continue;
                }
                let pos = m.face_halfedges(f).position(|x| x.raw() == h).unwrap_or(0);
                hits.push((f.raw(), pos % 2));
            }
        }
        hits.sort_unstable();
        // A quad is crossed when two ring edges lie on it.
        for w in hits.windows(2) {
            if w[0] == w[1] {
                dir[w[0].0 as usize][w[0].1] = true;
            }
        }
    }
    let c = cuts as u64;
    m.faces()
        .map(|f| {
            let [a, b] = dir[f.index()];
            (1 + c * a as u64).saturating_mul(1 + c * b as u64)
        })
        .fold(0u64, u64::saturating_add)
}

/// Estimated faces after the enabled modifiers of `stack` run on `m` (an
/// estimate: stages see the base mesh, not their real input; an empty base
/// is measured on a unit cube so later stages still count). Most stages
/// scale the running count by their growth on the base mesh. A boolean
/// stage adds instead: the operand's faces plus twice its triangles (a
/// cut splits them: a 1024-segment bore through a cube gives about
/// 8 x 1024 faces) plus `8 * sqrt(t * tb)` for the cut seams, where `tb`
/// is the operand's triangles (`operand(with)` gives faces and triangles;
/// `None` leaves the stage out) and `t` the triangles the operand can meet:
/// the host's own surface at that stage plus the earlier operands'
/// triangles (crossing cuts). So several cuts grow the estimate by a sum,
/// not a product. The session's hard limit is the stage check
/// ([`crate::modifiers::ModifierStack::set_face_limit`]); this estimate
/// only refuses commands early. A remesh stage is estimated on the base's
/// surface, without what stages before it add to that: objects with one are
/// counted by their real faces ([`Session::check_live`]).
pub(super) fn stack_faces(
    m: &Mesh,
    stack: &[crate::modifiers::ModifierEntry],
    operand: &dyn Fn(&str) -> Option<(u64, u64)>,
) -> u64 {
    use crate::modifiers::{Modifier, ModifierKind};
    let probe;
    let pm: &Mesh = if m.num_faces() == 0 {
        probe = Mesh::cube(1.0);
        &probe
    } else {
        m
    };
    let base = pm.num_faces() as u64;
    let scale = |f: u64, g: u64| -> u64 {
        if g >= base {
            f.saturating_mul(g / base)
                .saturating_add(f.saturating_mul(g % base) / base)
        } else {
            f
        }
    };
    let mut f = m.num_faces() as u64;
    // The host's own surface, in faces, its triangles per face, and the
    // triangles earlier operands brought in.
    let mut surface = f;
    let mut cut_tris = 0u64;
    let mut tris_per_face: Option<f64> = None;
    // Remesh and skin make quads, whatever the base's faces are.
    let mut quads = false;
    for e in stack
        .iter()
        .filter(|e| e.enabled && e.kind.validate().is_ok())
    {
        match &e.kind {
            ModifierKind::Boolean { with, .. } => {
                let Some((bf, bt)) = operand(with) else {
                    continue;
                };
                let r = *tris_per_face.get_or_insert_with(|| {
                    let (mf, mt) = super::operands::face_tris(m);
                    if mf == 0 {
                        0.0
                    } else {
                        mt as f64 / mf as f64
                    }
                });
                let t = surface as f64 * r + cut_tris as f64;
                let seams = (t * bt as f64).sqrt().ceil();
                let seams = if seams.is_finite() && seams < u64::MAX as f64 / 16.0 {
                    seams as u64
                } else {
                    u64::MAX / 16
                };
                f = f
                    .saturating_add(bf)
                    .saturating_add(bt.saturating_mul(2))
                    .saturating_add(seams.saturating_mul(8));
                cut_tris = cut_tris.saturating_add(bt);
            }
            // Its count follows the surface's size, not the input's faces.
            // Without faces to measure it adds nothing.
            ModifierKind::Remesh(p) => {
                if m.num_faces() > 0 {
                    f = crate::ops::predict_voxel_faces(m, p.voxel_size);
                    surface = f;
                    cut_tris = 0;
                    quads = true;
                }
            }
            // Adds its own faces, whatever the input.
            ModifierKind::Skin(p) => {
                let s = crate::ops::predict_skin_faces(p);
                f = f.saturating_add(s);
                surface = surface.saturating_add(s);
                quads = true;
            }
            // Triangles, and no more than it was asked for.
            ModifierKind::Decimate(p) => {
                let mut tris = scale(f, super::operands::face_tris(pm).1);
                if quads {
                    tris = tris.max(f.saturating_mul(2));
                }
                let ratio = f64::from(p.ratio.unwrap_or(1.0));
                f = ((tris as f64 * ratio).ceil() as u64)
                    .min(p.triangles.map_or(u64::MAX, u64::from));
                surface = f;
                quads = false;
            }
            k => {
                if let Some(p) = k.predict_faces(pm) {
                    f = scale(f, p as u64);
                    surface = scale(surface, p as u64);
                    cut_tris = scale(cut_tris, p as u64);
                }
            }
        }
    }
    f
}
