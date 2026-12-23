//! `cloth_simulate`: an object simulated as cloth against colliders
//! (`meshforge::ops::cloth`), static or moving (`collider_motion`: skeleton
//! poses and rigid moves keyed per frame), with pins that can be bound to a
//! moving collider's surface (`pin_to`).

use super::types::*;
use super::{has_normals, select, strip_normals, Saved, Session};
use crate::modifiers::{ModifierEntry, ModifierKind};
use crate::math::{add, length, mat4_transform_point, sub, Point3};
use crate::ops::cloth::{
    crossings_capped, ClothCollider, ClothError, ClothTarget, ClothLook, ClothOptions, BendModel, ClothRest, ClothSim, Crossings, LookError,
    RestBend, RestMetric, RestPanels, MAX_FRAMES, MAX_SUBSTEPS,
};
use crate::skin::{euler_xyz_degrees, skin_positions};
use crate::{Mesh, Skeleton, MAX_COORDINATE};
use std::collections::BTreeMap;
use std::sync::Arc;

// The cloth budgets live with the solver (`ops::cloth::budget`): the
// browser engine applies them too, without the command layer.
pub use crate::ops::cloth::budget::{MAX_CLOTH_BYTES, MAX_CLOTH_WORK};
/// Most colliders one call may list.
pub const MAX_CLOTH_COLLIDERS: usize = 16;
/// Most stiffness regions one call may list.
pub const MAX_CLOTH_REGIONS: usize = 64;
// The `regions` field text in schema.rs (and so web/runtime/meshforge.d.ts)
// and docs/command-api.md say "at most 64": change them with the constant.
const _: () = assert!(MAX_CLOTH_REGIONS == 64, "update the regions text in schema.rs, the d.ts and the docs");
/// Default frames (5 s at 24 fps).
pub const DEF_CLOTH_FRAMES: u32 = 120;
/// Most keys one collider's motion may have.
pub const MAX_MOTION_KEYS: usize = 4096;
/// Most `worst_edges` one call may ask for.
pub const MAX_WORST_EDGES: u32 = 1024;
/// Crossing face pairs `check_crossings` lists, before and after.
pub const CROSSING_PAIRS: usize = 16;
/// Crossing face pairs `check_crossings` keeps to compare before with
/// after (8 bytes each).
pub const CROSSING_COMPARE_PAIRS: usize = 1 << 16;
/// The two scans' kept pairs (8 bytes each), held together while compared.
pub const CROSSING_COMPARE_BYTES: u64 = 2 * CROSSING_COMPARE_PAIRS as u64 * 8;

/// Most `target_regions` one call may list.
pub const MAX_TARGET_REGIONS: usize = 64;
/// `target_strength`'s default (1/s): a time constant of 50 ms, and a
/// vertex held by the pull alone hangs 25 mm short under gravity (weak
/// beside the cloth's own stiffness).
pub const DEF_TARGET_STRENGTH: f32 = 20.0;
/// `target_max_dist`'s default (m).
pub const DEF_TARGET_MAX_DIST: f32 = 0.05;
/// Largest strength x substep length (the strongest weight's) the target
/// pull is known stable at.
const TARGET_STABLE_RH: f32 = 0.2;

/// The arguments of a `cloth_simulate` command, in one place.
pub(super) struct ClothArgs {
    pub object: String,
    pub colliders: Option<Vec<String>>,
    pub pin: Option<Selector>,
    pub frames: Option<u32>,
    pub until_rest: Option<bool>,
    pub preset: Option<ClothMaterial>,
    pub material: Option<ClothMaterial>,
    pub density: Option<f32>,
    pub stretch: Option<f32>,
    pub shear: Option<f32>,
    pub bend: Option<f32>,
    pub damping: Option<f32>,
    pub thickness: Option<f32>,
    pub friction: Option<f32>,
    pub self_collision: Option<bool>,
    pub self_exclusion: Option<ClothSelfExclusion>,
    pub edge_contact: Option<bool>,
    pub gravity: Option<[f32; 3]>,
    pub fps: Option<f32>,
    pub substeps: Option<u32>,
    pub look: Option<ClothLookArg>,
    pub collider_motion: Option<Vec<ColliderMotion>>,
    pub pin_to: Option<String>,
    pub union_colliders: Option<Vec<String>>,
    pub regions: Option<Vec<ClothRegion>>,
    pub solver_iterations: Option<u32>,
    pub shape_stiffness: Option<f32>,
    pub shape_radius: Option<f32>,
    pub shape_levels: Option<u32>,
    pub rest_object: Option<String>,
    pub rest_from_pattern: Option<bool>,
    pub rest_bend: Option<ClothRestBend>,
    pub seam_bend_deg: Option<f32>,
    pub bend_model_from: Option<ClothBendModelFrom>,
    pub worst_edges: Option<u32>,
    pub check_crossings: Option<bool>,
    pub untangle: Option<bool>,
    pub target_object: Option<String>,
    pub target_strength: Option<f32>,
    pub target_max_dist: Option<f32>,
    pub target_regions: Option<Vec<ClothTargetRegion>>,
    #[cfg(feature = "gpu")]
    pub backend: Option<super::types::ComputeBackend>,
}

/// A driver's pose at one frame: joint rotations (skinned colliders), the
/// rigid turn about its pivot and the translation, all in degrees / metres.
type KeyAt = (Option<BTreeMap<String, [f32; 3]>>, [f32; 3], [f32; 3]);

/// One moving collider of a call: its keys and the mesh they pose.
struct Driver {
    /// Index in the colliders list.
    ci: usize,
    keys: Vec<MotionKey>,
    pivot: Point3,
    /// The mesh posed: the evaluated bind mesh when keys carry skeleton
    /// rotations (with its skeleton), else the mesh the collider shows now.
    base: Arc<Mesh>,
    skel: Option<Skeleton>,
}

impl Driver {
    /// Skeleton rotations, turn and move at frame `f`, keys interpolated
    /// linearly (joints a key does not name are at 0 there).
    fn at(&self, f: u32) -> KeyAt {
        let k = &self.keys;
        let j = k.partition_point(|key| key.frame <= f);
        let (a, b, t) = if j == 0 {
            (&k[0], &k[0], 0.0)
        } else if j == k.len() {
            (&k[j - 1], &k[j - 1], 0.0)
        } else {
            let (a, b) = (&k[j - 1], &k[j]);
            (a, b, (f - a.frame) as f32 / (b.frame - a.frame) as f32)
        };
        let mix = |x: [f32; 3], y: [f32; 3]| -> [f32; 3] {
            if t == 0.0 {
                x
            } else {
                [0, 1, 2].map(|i| x[i] + (y[i] - x[i]) * t)
            }
        };
        let z = [0.0; 3];
        let rot = self.skel.as_ref().map(|_| {
            let empty = BTreeMap::new();
            let (ra, rb) = (a.rotations.as_ref().unwrap_or(&empty), b.rotations.as_ref().unwrap_or(&empty));
            ra.keys()
                .chain(rb.keys())
                .map(|n| {
                    let x = ra.get(n).copied().unwrap_or(z);
                    let y = rb.get(n).copied().unwrap_or(z);
                    (n.clone(), mix(x, y))
                })
                .collect()
        });
        (
            rot,
            mix(a.rotate.unwrap_or(z), b.rotate.unwrap_or(z)),
            mix(a.translate.unwrap_or(z), b.translate.unwrap_or(z)),
        )
    }

    /// The collider's vertex positions at frame `f`, by mesh slot.
    fn slot_positions(&self, f: u32) -> Vec<Point3> {
        let (rot, turn, mv) = self.at(f);
        let mut pos = self.base.positions().to_vec();
        if let (Some(rot), Some(skel), Some(w)) = (rot, &self.skel, self.base.skin_weights()) {
            let pose = super::pose_cmd::ObjectPose {
                rotations: rot,
                ..Default::default()
            };
            let skin = skel.skin_matrices(&pose.local_rotations(skel));
            skin_positions(&mut pos, w, &skin);
        }
        if turn != [0.0; 3] {
            let r = euler_xyz_degrees(turn);
            for p in &mut pos {
                *p = add(mat4_transform_point(&r, sub(*p, self.pivot)), self.pivot);
            }
        }
        if mv != [0.0; 3] {
            for p in &mut pos {
                *p = add(*p, mv);
            }
        }
        pos
    }

    /// The last key's frame.
    fn last_frame(&self) -> u32 {
        self.keys.last().map_or(0, |k| k.frame)
    }
}


/// The look from the arguments (defaults filled in), checked.
pub(super) fn cloth_look(a: &ClothLookArg) -> Result<ClothLook, CommandError> {
    let d = ClothLook::default();
    let l = ClothLook {
        thickness: a.thickness.unwrap_or(d.thickness),
        offset: a.offset.unwrap_or(d.offset),
        subdivide: a.subdivide.unwrap_or(d.subdivide),
        ..d
    };
    l.validate().map_err(|e| match e {
        LookError::BadOption(k, why) => CommandError::invalid_with(
            &format!("look.{k}"),
            why,
            match k {
                "thickness" => "metres, e.g. 0.003 for cotton".to_string(),
                "offset" => "-1..=1; 0 centres the wall on the cloth".to_string(),
                _ => "0..=3 levels".to_string(),
            },
            "",
        ),
        e => CommandError::invalid("look", e.to_string()),
    })?;
    Ok(l)
}

/// `stack` with its trailing `subdivide` and `solidify` entries replaced by
/// `look`'s (so calling `cloth_simulate` again with a look does not stack
/// a second one).
pub(super) fn look_stack(stack: &[ModifierEntry], look: &ClothLook) -> Vec<ModifierEntry> {
    let mut st = stack.to_vec();
    while st.last().is_some_and(|e| {
        matches!(e.kind, ModifierKind::Subdivide { .. } | ModifierKind::Solidify { .. })
    }) {
        st.pop();
    }
    st.extend(look.modifiers().into_iter().map(ModifierEntry::new));
    st
}

fn opt_err(e: ClothError) -> CommandError {
    match e {
        // The cloth's own vertices, not an option: name the object.
        ClothError::BadOption("mesh", why) => CommandError::invalid_with(
            "object",
            why,
            "finite vertex positions",
            "the object has a non-finite vertex position: rebuild it or restore it from a checkpoint",
        ),
        ClothError::BadOption(k, why) => {
            let hint = match k {
                "substeps" => format!("1..={MAX_SUBSTEPS}; 32 is the default"),
                "density" => "mass per area in kg/m², e.g. 0.15 for cotton".into(),
                "fps" => "frames per second, e.g. 24".into(),
                _ => "a finite, non-negative number".into(),
            };
            CommandError::invalid_with(k, why, hint, "")
        }
        other => CommandError::invalid("object", other.to_string()),
    }
}

impl Session {
    /// The fabric preset of the arguments (`preset`, or its older name
    /// `material`; not both).
    fn cloth_preset(a: &ClothArgs) -> Result<Option<ClothMaterial>, CommandError> {
        match (a.preset, a.material) {
            (Some(_), Some(_)) => Err(CommandError::invalid_with(
                "material",
                "is the older name of preset; both were given",
                "preset alone",
                "",
            )),
            (p, m) => Ok(p.or(m)),
        }
    }

    /// Options from the arguments (preset, then overrides), checked.
    pub(super) fn cloth_options(a: &ClothArgs) -> Result<ClothOptions, CommandError> {
        let mut o = ClothOptions::default();
        if let Some(p) = Self::cloth_preset(a)? {
            p.preset().apply(&mut o);
        }
        if let Some(x) = a.density {
            o.density = x;
        }
        if let Some(x) = a.stretch {
            o.stretch = x;
        }
        if let Some(x) = a.shear {
            o.shear = x;
        }
        if let Some(x) = a.bend {
            o.bend = x;
        }
        if let Some(x) = a.damping {
            o.damping = x;
        }
        if let Some(x) = a.thickness {
            o.thickness = x;
        }
        if let Some(x) = a.friction {
            o.friction = x;
        }
        if let Some(x) = a.self_collision {
            o.self_collision = x;
        }
        if let Some(x) = a.self_exclusion {
            o.self_exclusion = match x {
                ClothSelfExclusion::Rings => crate::ops::cloth::SelfExclusion::Rings,
                ClothSelfExclusion::Rest => crate::ops::cloth::SelfExclusion::Rest,
            };
        }
        if let Some(x) = a.edge_contact {
            o.edge_contact = x;
        }
        if let Some(g) = a.gravity {
            o.gravity = g;
        }
        if let Some(x) = a.fps {
            o.fps = x;
        }
        if let Some(x) = a.substeps {
            o.substeps = x;
        }
        if let Some(x) = a.solver_iterations {
            o.solver_iterations = x;
        }
        if let Some(x) = a.shape_radius {
            o.shape_radius = x;
        }
        if let Some(x) = a.shape_levels {
            o.shape_levels = x;
        }
        if let Some(x) = a.shape_stiffness {
            if !(x.is_finite() && (0.0..=1e9).contains(&x)) {
                return Err(CommandError::invalid_with("shape_stiffness", format!("must be in [0, 1e9], got {x}"), "0..=1e9 (1/s²; 0 = off, 1e5 holds a hat's brim)", ""));
            }
        }
        if a.thickness.is_some_and(|t| t > MAX_COORDINATE) {
            return Err(CommandError::invalid_with(
                "thickness",
                "is past the coordinate limit",
                format!("0..={MAX_COORDINATE}"),
                "",
            ));
        }
        o.validate().map_err(opt_err)?;
        Ok(o)
    }

    /// The target surface of a `cloth_simulate` call (`target_object`,
    /// `target_strength`, `target_max_dist`, `target_regions`).
    fn cloth_target(&self, a: &ClothArgs, idx: usize, warnings: &mut Vec<String>) -> Result<Option<ClothTarget>, CommandError> {
        let Some(name) = &a.target_object else {
            for (f, set) in [
                ("target_strength", a.target_strength.is_some()),
                ("target_max_dist", a.target_max_dist.is_some()),
                ("target_regions", a.target_regions.is_some()),
            ] {
                if set {
                    return Err(CommandError::invalid_with(f, "needs a target_object", "with target_object", "name the surface to pull the cloth onto in target_object"));
                }
            }
            return Ok(None);
        };
        let ti = self.require(name)?;
        if ti == idx {
            return Err(CommandError::invalid_with("target_object", format!("'{name}' is the cloth itself"), "another object", "duplicate the cloth's goal shape into its own object"));
        }
        let strength = a.target_strength.unwrap_or(DEF_TARGET_STRENGTH);
        if !(strength.is_finite() && (0.0..=1e4).contains(&strength)) {
            return Err(CommandError::invalid_with("target_strength", format!("must be in [0, 10000], got {strength}"), "0..=10000 (1/s)", "20 (the default) closes a gap with a 50 ms time constant; 0 turns the pull off"));
        }
        let max_dist = a.target_max_dist.unwrap_or(DEF_TARGET_MAX_DIST);
        if !(max_dist.is_finite() && max_dist > 0.0 && max_dist <= 1e3) {
            return Err(CommandError::invalid_with("target_max_dist", format!("must be in (0, 1000], got {max_dist}"), "(0, 1000] m", "0.05 pulls what is within 5 cm"));
        }
        let m = self.display_of(&self.objects[ti]);
        let pos = m.positions().to_vec();
        let mut tris = Vec::new();
        for f in m.faces() {
            let v: Vec<u32> = m.face_vertices(f).map(|v| v.raw()).collect();
            for k in 1..v.len().saturating_sub(1) {
                tris.push([v[0], v[k], v[k + 1]]);
            }
        }
        if tris.is_empty() {
            return Err(CommandError::invalid_with("target_object", format!("'{name}' has no faces"), "an object with faces", ""));
        }
        let o = &self.objects[idx];
        let regions = a.target_regions.as_deref().unwrap_or_default();
        if regions.len() > MAX_TARGET_REGIONS {
            return Err(CommandError::invalid_with("target_regions", format!("{} regions listed", regions.len()), format!("at most {MAX_TARGET_REGIONS}"), "tag the parts that share a weight and select the tag once"));
        }
        let mut weights = Vec::new();
        for (k, r) in regions.iter().enumerate() {
            if !(r.weight.is_finite() && (0.0..=1e3).contains(&r.weight)) {
                return Err(CommandError::invalid_with("target_regions", format!("region {k}: weight must be in [0, 1000], got {}", r.weight), "0..=1000 (1 = target_strength)", ""));
            }
            let vs = select::evaluate(&o.mesh, &o.name, &o.selection, &r.select, SelectMode::Replace)?.vertex_ids(&o.mesh);
            if vs.is_empty() {
                warnings.push(format!("cloth_simulate: target region {k} matched nothing on '{}'", a.object));
            }
            weights.resize(o.mesh.vertex_slots(), 1.0);
            for &v in &vs {
                weights[v as usize] = r.weight;
            }
        }
        Ok(Some(ClothTarget::new(pos, tris, strength, max_dist).with_weights(weights)))
    }

    /// The rest of a `cloth_simulate` call (`rest_object`,
    /// `rest_from_pattern`, `rest_bend`, `seam_bend_deg`), or `None` when
    /// it gives none (the cloth rests in its start shape, as before).
    fn cloth_rest(&self, a: &ClothArgs, idx: usize) -> Result<Option<ClothRest>, CommandError> {
        let pattern = a.rest_from_pattern.unwrap_or(false);
        if a.rest_object.is_none() && !pattern && a.rest_bend.is_none() && a.seam_bend_deg.is_none() && a.bend_model_from.is_none() {
            return Ok(None);
        }
        let o = &self.objects[idx];
        let rest_pos = match &a.rest_object {
            Some(n) => {
                let ri = self.require(n)?;
                let r = &self.objects[ri].mesh;
                let m = &o.mesh;
                let same = r.vertex_slots() == m.vertex_slots()
                    && r.face_slots() == m.face_slots()
                    && m.faces().all(|f| r.is_face_alive(f) && r.face_vertices(f).eq(m.face_vertices(f)));
                if !same {
                    return Err(CommandError::invalid_with(
                        "rest_object",
                        format!(
                            "'{n}' does not have the topology of '{}' ({} vs {} vertex slots, {} vs {} faces, or other face loops)",
                            a.object,
                            r.vertex_slots(),
                            m.vertex_slots(),
                            r.num_faces(),
                            m.num_faces()
                        ),
                        "a copy of the cloth with only its vertices moved",
                        "duplicate the cloth and move its vertices (transform, cloth_simulate) to make a rest shape",
                    ));
                }
                Some(r.positions().to_vec())
            }
            None => None,
        };
        let has_rest = rest_pos.is_some();
        // The rest object's angles: its positions are the metric's, or
        // (with a pattern) their own shape.
        let (metric, rest_shape) = if pattern {
            (RestMetric::Panels(Self::pattern_of(o, &a.object)?), rest_pos.map(RestBend::Shape))
        } else {
            match rest_pos {
                Some(p) => (RestMetric::Positions(p), Some(RestBend::Rest)),
                None => (RestMetric::Start, None),
            }
        };
        let bend = match a.rest_bend {
            Some(ClothRestBend::Flat) => RestBend::Flat,
            Some(ClothRestBend::Start) => RestBend::Start,
            Some(ClothRestBend::RestObject) | None if has_rest => rest_shape.unwrap_or_default(),
            Some(ClothRestBend::RestObject) => {
                return Err(CommandError::invalid_with(
                    "rest_bend",
                    "rest_object angles need a rest_object",
                    "flat, start, or rest_object with rest_object",
                    "",
                ))
            }
            None if pattern => RestBend::Flat,
            None => RestBend::Start,
        };
        let seam = match a.seam_bend_deg {
            Some(d) if !pattern => {
                return Err(CommandError::invalid_with(
                    "seam_bend_deg",
                    format!("{d} given without rest_from_pattern (seams are where the pattern's panels meet)"),
                    "with rest_from_pattern",
                    "",
                ))
            }
            Some(d) if !(d.is_finite() && (-180.0..=180.0).contains(&d)) => {
                return Err(CommandError::invalid_with("seam_bend_deg", format!("must be in [-180, 180], got {d}"), "-180..=180", ""))
            }
            Some(d) => Some(d.to_radians()),
            None => None,
        };
        // The model choice only matters where the rest angles can differ
        // from the start's: not when they resolve to the start's with no
        // seam angle.
        if a.bend_model_from.is_some() && matches!(bend, RestBend::Start) && seam.is_none() {
            return Err(CommandError::invalid_with(
                "bend_model_from",
                "the rest angles are the start's, so both choices pick the same models",
                "with rest angles other than the start's: rest_bend flat or rest_object, a rest_object, rest_from_pattern (flat by default), or seam_bend_deg",
                "give rest angles other than the start's (rest_bend flat, a rest_object, rest_from_pattern without rest_bend start, or seam_bend_deg), or leave bend_model_from out",
            ));
        }
        let mut r = ClothRest::default().with_bend(bend);
        r.metric = metric;
        r.seam_bend = seam;
        if a.bend_model_from == Some(ClothBendModelFrom::Start) {
            r.bend_model = BendModel::Start;
        }
        Ok(Some(r))
    }

    /// The flat pattern of `o` from its corner UVs (pattern metres, as the
    /// `garment` command writes them); panels by UV continuity.
    fn pattern_of(o: &super::SessionObject, name: &str) -> Result<RestPanels, CommandError> {
        use crate::attr::{AttrDomain, UV0};
        let m = &o.mesh;
        let uv = m
            .attr(AttrDomain::Corner, UV0)
            .and_then(|a| a.as_vec2())
            .filter(|l| l.len() >= m.halfedge_slots())
            .ok_or_else(|| {
                CommandError::invalid_with(
                    "rest_from_pattern",
                    format!("'{name}' has no corner UVs (uv0) to take its pattern from"),
                    "a garment's corner UVs (pattern metres)",
                    "make the cloth with garment, or give rest_object instead",
                )
            })?;
        let mut tris = Vec::with_capacity(m.num_faces());
        let mut corners = Vec::with_capacity(m.num_faces());
        for f in m.faces() {
            let hs: Vec<_> = m.face_halfedges(f).collect();
            if hs.len() != 3 {
                return Err(CommandError::invalid_with(
                    "rest_from_pattern",
                    format!("face {} of '{name}' has {} corners; a pattern rest needs triangles", f.raw(), hs.len()),
                    "a triangle mesh (a garment as sewn)",
                    "",
                ));
            }
            tris.push([0, 1, 2].map(|k| m.from_vertex(hs[k]).raw()));
            corners.push([0, 1, 2].map(|k| {
                let u = uv[hs[k].index()];
                [u[0] as f64, u[1] as f64]
            }));
        }
        Ok(RestPanels::new(tris, corners, Vec::new()))
    }

    /// Fails with `budget_exceeded` when the call would do more than
    /// [`MAX_CLOTH_WORK`] (before dispatch, like the other budget checks).
    pub(super) fn check_cloth_work(&self, cmd: &Command) -> Result<(), CommandError> {
        let Command::ClothSimulate {
            object,
            colliders,
            frames,
            substeps,
            self_collision,
            collider_motion,
            solver_iterations,
            shape_stiffness,
            shape_levels,
            preset,
            material,
            regions,
            rest_object,
            rest_from_pattern,
            rest_bend,
            seam_bend_deg,
            bend_model_from,
            union_colliders,
            check_crossings,
            untangle,
            self_exclusion,
            edge_contact,
            target_object,
            ..
        } = cmd
        else {
            return Ok(());
        };
        let verts = self
            .object(object)
            .map_or(0, |o| o.mesh.num_vertices() as u64);
        let frames = frames.unwrap_or(DEF_CLOTH_FRAMES) as u64;
        // Each solver iteration is another constraint (and contact) pass.
        let substeps = (substeps.unwrap_or(ClothOptions::default().substeps) as u64)
            .saturating_mul(solver_iterations.unwrap_or(1).max(1) as u64);
        let names = dedup_names(colliders.as_deref().unwrap_or_default());
        // The colliders as simulated: as shown (modifiers applied; a pose moves
        // vertices, not faces), every
        // face fanned into triangles.
        let tri_count = |n: &String| -> u64 {
            self.object(n).map_or(0, |o| {
                let m = o.evaluated();
                m.faces()
                    .map(|f| m.face_vertices(f).count().saturating_sub(2) as u64)
                    .sum::<u64>()
            })
        };
        // A target surface is charged as one more collider: its BVH, and a
        // closest-point query per vertex and substep.
        let target_tris: u64 = target_object.as_ref().map_or(0, tri_count);
        let tris: u64 = names.iter().map(tri_count).sum::<u64>().saturating_add(target_tris);
        let n_cols = names.len() as u64 + u64::from(target_object.is_some());
        // A union collider (`ClothCollider::union`) also holds a copy of its
        // shells and one shell's collider while it finds the buried parts:
        // charged its triangles twice (tests/cloth_collider_alloc.rs).
        let union_tris: u64 = dedup_names(union_colliders.as_deref().unwrap_or_default())
            .iter()
            .filter(|n| names.contains(n))
            .map(tri_count)
            .sum();
        // A moving collider is posed every frame and refitted (normals and
        // BVH boxes) at the start of each contact window: every 4 substeps,
        // down to every substep when it is fast for its size, so it is
        // charged its triangles once per substep (the most). Its memory fits CLOTH_BYTES_PER_COLLIDER_TRI (the
        // pose state keeps about 40 bytes per triangle beside the 138 a
        // static collider keeps, far below the build peak the estimate
        // covers; `moving_collider_memory_fits_the_estimate`).
        let moving_tris: u64 = collider_motion
            .as_deref()
            .unwrap_or_default()
            .iter()
            .filter(|m| names.contains(&m.object))
            .map(|m| tri_count(&m.object))
            .sum();
        let self_collision = self_collision.unwrap_or(ClothOptions::default().self_collision);
        // Self-collision costs about one more collider per substep, and its
        // rings are walked once: each vertex's direct links (linear in the
        // mesh, like the per-vertex terms) and at most SELF_RING_CAP more,
        // charged as SELF_RING_CAP per vertex.
        // Shape matching (given, or set by a stiff preset, or per region):
        // each level is about one more pass over the vertices per
        // iteration (measured: three levels took a 100k-vertex sheet from
        // 1.46 to 2.62 s a frame), charged as one per level.
        let preset_shape = (*preset).or(*material).and_then(|p| p.shape_stiffness()).unwrap_or(0.0);
        let shape_on = shape_stiffness.unwrap_or(preset_shape) > 0.0
            || regions.as_deref().unwrap_or_default().iter().any(|r| r.shape_stiffness.is_some_and(|s| s > 0.0));
        let levels = if shape_on { shape_levels.unwrap_or(ClothOptions::default().shape_levels) as u64 } else { 0 };
        let stiff = shape_on || solver_iterations.is_some_and(|i| i > 1);
        // A union's burial pass: each of its triangles queried against up
        // to MAX_UNION_SHELLS shells, once.
        let mut work = crate::ops::cloth::budget::estimate_work(verts, n_cols, tris, moving_tris, frames, substeps, self_collision, levels)
            .saturating_add(union_tris.saturating_mul(crate::ops::cloth::MAX_UNION_SHELLS as u64));
        // Over a budget with union colliders: say what they cost.
        let union_note = |e: CommandError| match e {
            CommandError::BudgetExceeded { op, estimated_faces, limit, limit_kind, field, hint } if union_tris > 0 => {
                CommandError::BudgetExceeded {
                    op,
                    estimated_faces,
                    limit,
                    limit_kind,
                    field,
                    hint: format!(
                        "{hint}; union_colliders ({union_tris} triangles) are charged twice their triangles in memory and {} queries per triangle in work: decimate them, or list fewer in union_colliders",
                        crate::ops::cloth::MAX_UNION_SHELLS
                    ),
                }
            }
            e => e,
        };
        cloth_memory_check(cmd.op_name(), verts, n_cols, tris.saturating_add(union_tris), self_collision, (stiff, levels), MAX_CLOTH_BYTES)
            .map_err(union_note)?;
        // A rest apart from the start (its data and the build's rest
        // scratch; any rest field builds one, rest_bend or seam_bend_deg
        // alone too) and check_crossings (two capped scans of the cloth,
        // before and after, one at a time beside the simulation): both
        // charged on top of the cloth's own estimate.
        let rest_field = if rest_object.is_some() {
            Some("rest_object")
        } else if *rest_from_pattern == Some(true) {
            Some("rest_from_pattern")
        } else if rest_bend.is_some() {
            Some("rest_bend")
        } else if seam_bend_deg.is_some() {
            Some("seam_bend_deg")
        } else if bend_model_from.is_some() {
            Some("bend_model_from")
        } else {
            None
        };
        let rest_bytes = if rest_field.is_some() {
            verts.saturating_mul(crate::ops::cloth::budget::CLOTH_REST_BYTES_PER_VERTEX)
        } else {
            0
        };
        let mut cross_bytes = 0u64;
        // The work of each extra, for the refusal to name the largest.
        let base_work = work;
        let (mut chk_work, mut rest_work, mut unt_work, mut edge_work) = (0u64, 0u64, 0u64, 0u64);
        let cloth_tris = self.object(object).map_or(0, |o| {
            o.mesh.faces().map(|f| o.mesh.face_vertices(f).count().saturating_sub(2) as u64).sum::<u64>()
        });
        if check_crossings.unwrap_or(false) {
            use crate::ops::cloth::budget::{crossing_bytes, crossing_work};
            chk_work = crossing_work(cloth_tris, 2);
            work = work.saturating_add(chk_work);
            cross_bytes = crossing_bytes(cloth_tris).saturating_add(CROSSING_COMPARE_BYTES);
        }
        // The rest exclusion: each vertex's near triangles as candidates
        // (memory and a solve per substep), charged as more self-collision.
        // The untangle step: its scans and passes, and its copies of the
        // cloth; both charged with the crossing check's extras.
        if self_collision && *self_exclusion == Some(ClothSelfExclusion::Rest) {
            use crate::ops::cloth::budget::{self_rest_bytes, self_rest_work};
            rest_work = self_rest_work(verts, frames, substeps);
            work = work.saturating_add(rest_work);
            cross_bytes = cross_bytes.saturating_add(self_rest_bytes(verts));
        }
        // Collider feature contact: its points and candidates (memory, by
        // collider triangle) and a cloth-triangle pass a substep (work).
        let edge_b = if edge_contact.unwrap_or(false) {
            let w = crate::ops::cloth::budget::edge_contact_work(cloth_tris, frames, substeps);
            work = work.saturating_add(w);
            edge_work = w;
            crate::ops::cloth::budget::edge_contact_bytes(tris)
        } else {
            0
        };
        cross_bytes = cross_bytes.saturating_add(edge_b);
        if untangle.unwrap_or(false) {
            use crate::ops::cloth::budget::untangle_bytes;
            unt_work = crate::ops::cloth::UntangleOptions::default().work(verts, cloth_tris);
            work = work.saturating_add(unt_work);
            cross_bytes = cross_bytes.saturating_add(untangle_bytes(verts, cloth_tris));
        }
        if rest_bytes > 0 || cross_bytes > 0 {
            let (c, k) = crate::ops::cloth::budget::estimate_bytes(verts, names.len() as u64, tris.saturating_add(union_tris), self_collision, stiff, levels);
            let bytes = c.saturating_add(k).saturating_add(rest_bytes).saturating_add(cross_bytes);
            if bytes > MAX_CLOTH_BYTES {
                // The extra beside the rest that the hint names: the largest.
                let rest_sel = if self_collision && *self_exclusion == Some(ClothSelfExclusion::Rest) { crate::ops::cloth::budget::self_rest_bytes(verts) } else { 0 };
                let unt = if untangle.unwrap_or(false) { crate::ops::cloth::budget::untangle_bytes(verts, cloth_tris) } else { 0 };
                let chk = if check_crossings.unwrap_or(false) { crate::ops::cloth::budget::crossing_bytes(cloth_tris).saturating_add(CROSSING_COMPARE_BYTES) } else { 0 };
                let cross_field = if edge_b > rest_sel.max(unt).max(chk) {
                    "edge_contact"
                } else if rest_sel > unt.max(chk) {
                    "self_exclusion"
                } else if unt > chk {
                    "untangle"
                } else {
                    "check_crossings"
                };
                let (field, hint) = extra_refusal(verts, bytes, rest_field, rest_bytes, cross_bytes, cloth_tris, cross_field);
                return Err(union_note(CommandError::BudgetExceeded {
                    op: cmd.op_name().into(),
                    estimated_faces: bytes,
                    limit: MAX_CLOTH_BYTES,
                    limit_kind: Some("cloth_memory".into()),
                    field: Some(field.into()),
                    hint,
                }));
            }
        }
        if work <= MAX_CLOTH_WORK {
            return Ok(());
        }
        let (field, hint) = work_refusal(verts, names.len(), frames, substeps, base_work, [chk_work, rest_work, unt_work, edge_work]);
        Err(union_note(CommandError::BudgetExceeded {
            op: cmd.op_name().into(),
            estimated_faces: work,
            limit: MAX_CLOTH_WORK,
            limit_kind: Some("cloth".into()),
            field: Some(field.into()),
            hint,
        }))
    }

    pub(super) fn cloth_simulate(
        &mut self,
        tx: &mut Vec<Saved>,
        op: &str,
        a: ClothArgs,
    ) -> Result<CommandResult, CommandError> {
        let idx = self.require(&a.object)?;
        let opts = Self::cloth_options(&a)?;
        let look = a.look.as_ref().map(cloth_look).transpose()?;
        let frames = a.frames.unwrap_or(DEF_CLOTH_FRAMES);
        if frames == 0 || frames > MAX_FRAMES {
            return Err(CommandError::invalid_with(
                "frames",
                format!("must be in 1..={MAX_FRAMES}, got {frames}"),
                format!("1..={MAX_FRAMES}"),
                "24 frames is one second at the default fps",
            ));
        }
        let worst = a.worst_edges.unwrap_or(0);
        if worst > MAX_WORST_EDGES {
            return Err(CommandError::invalid_with(
                "worst_edges",
                format!("must be in 0..={MAX_WORST_EDGES}, got {worst}"),
                format!("0..={MAX_WORST_EDGES}"),
                "8 shows where the cloth stretches most; the default 0 lists none",
            ));
        }
        let until_rest = a.until_rest.unwrap_or(true);
        let names = dedup_names(a.colliders.as_deref().unwrap_or_default());
        if names.len() > MAX_CLOTH_COLLIDERS {
            return Err(CommandError::invalid_with(
                "colliders",
                format!("{} colliders listed", names.len()),
                format!("at most {MAX_CLOTH_COLLIDERS}"),
                "join small colliders into one object first",
            ));
        }
        let drivers = self.motion_drivers(&names, a.collider_motion.as_deref().unwrap_or_default())?;
        let pin_to = match &a.pin_to {
            Some(n) => Some(names.iter().position(|c| c == n).ok_or_else(|| {
                CommandError::invalid_with(
                    "pin_to",
                    format!("'{n}' is not in colliders"),
                    "one of the colliders",
                    "list the body in colliders too",
                )
            })?),
            None => None,
        };
        if pin_to.is_some() && a.pin.is_none() {
            return Err(CommandError::invalid_with(
                "pin_to",
                "has no pin vertices to bind",
                "pin_to with pin",
                "e.g. \"pin\":{\"tag\":\"waistband\"},\"pin_to\":\"body\"",
            ));
        }
        let mut union_of = vec![false; names.len()];
        for n in a.union_colliders.as_deref().unwrap_or_default() {
            let Some(k) = names.iter().position(|c| c == n) else {
                return Err(CommandError::invalid_with(
                    "union_colliders",
                    format!("'{n}' is not in colliders"),
                    "one of the colliders",
                    "list it in colliders too",
                ));
            };
            if drivers.iter().any(|d| d.ci == k) || pin_to == Some(k) {
                return Err(CommandError::invalid_with(
                    "union_colliders",
                    format!("'{n}' moves (collider_motion or pin_to)"),
                    "static colliders",
                    "which parts are buried is fixed when the collider is built, so a union is for static forms; join the pieces with a boolean union for a moving one",
                ));
            }
            union_of[k] = true;
        }
        let mut union_unburied: Vec<String> = Vec::new();
        let mut colliders = Vec::with_capacity(names.len());
        for (k, n) in names.iter().enumerate() {
            let ci = self.require(n)?;
            if ci == idx {
                return Err(CommandError::invalid_with(
                    "colliders",
                    format!("'{n}' is the cloth itself"),
                    "other objects",
                    "self-collision is not part of cloth_simulate yet; list only the bodies the cloth falls onto",
                ));
            }
            // The collider as it shows (posed, if it has a pose); a moving
            // one at its frame-0 pose.
            let driver = drivers.iter().find(|d| d.ci == k);
            let m = match driver {
                Some(d) => {
                    let mut m = (*d.base).clone();
                    m.positions_mut().copy_from_slice(&d.slot_positions(0));
                    Arc::new(m)
                }
                None => self.display_of(&self.objects[ci]),
            };
            let c = if union_of[k] {
                let c = ClothCollider::new_union(&m).map_err(|e| {
                    use crate::ops::cloth::UnionError;
                    let (range, hint) = match e {
                        UnionError::TooManyShells(_) => (
                            format!("at most {} shells", crate::ops::cloth::MAX_UNION_SHELLS),
                            "join or weld its pieces (merge vertices at the same place), or leave it out of union_colliders",
                        ),
                        UnionError::NoTriangles | UnionError::IndexOutOfRange => {
                            ("a mesh with faces".to_string(), "give it faces with an area")
                        }
                    };
                    CommandError::invalid_with("union_colliders", format!("'{n}' {e}"), range, hint)
                })?;
                if c.buried_triangles() == 0 {
                    union_unburied.push(n.clone());
                }
                Some(c)
            } else if driver.is_some() || pin_to == Some(k) {
                ClothCollider::new_moving(&m)
            } else {
                ClothCollider::new(&m)
            };
            colliders.push(c.ok_or_else(|| {
                CommandError::invalid_with(
                    "colliders",
                    format!("'{n}' has no faces"),
                    "objects with faces",
                    "",
                )
            })?);
        }
        let o = &self.objects[idx];
        let pins: Vec<u32> = match &a.pin {
            Some(s) => select::evaluate(&o.mesh, &o.name, &o.selection, s, SelectMode::Replace)?
                .vertex_ids(&o.mesh),
            None => Vec::new(),
        };
        let mut warnings = Vec::new();
        for n in &union_unburied {
            warnings.push(format!(
                "union_colliders: '{n}' buried nothing (no solid shells overlap, or its pieces are split at seams into open shells); weld it (merge vertices at the same place) so each piece is closed, or leave it out of union_colliders"
            ));
        }
        let mut opts = opts;
        // Shape matching over the whole cloth: given, or the stiff preset's.
        let whole_shape = a.shape_stiffness.or_else(|| Self::cloth_preset(&a).ok().flatten().and_then(|p| p.shape_stiffness()));
        if let Some(s) = whole_shape.filter(|&s| s > 0.0) {
            opts.shape_stiffness = vec![s; o.mesh.vertex_slots()];
        }
        let regions = a.regions.as_deref().unwrap_or_default();
        if regions.len() > MAX_CLOTH_REGIONS {
            return Err(CommandError::invalid_with(
                "regions",
                format!("{} regions listed", regions.len()),
                format!("at most {MAX_CLOTH_REGIONS}"),
                "tag the parts that share a stiffness and select the tag once",
            ));
        }
        for (k, r) in regions.iter().enumerate() {
            if r.bend_scale.is_none() && r.stretch_scale.is_none() && r.shape_stiffness.is_none() {
                warnings.push(format!(
                    "cloth_simulate: region {k} sets neither bend_scale, stretch_scale nor shape_stiffness, so it changes nothing"
                ));
            }
            for (name, x) in [("bend_scale", r.bend_scale), ("stretch_scale", r.stretch_scale)] {
                if x.is_some_and(|x| !(x.is_finite() && (0.0..=1e6).contains(&x))) {
                    return Err(CommandError::invalid_with(
                        "regions",
                        format!("region {k}: {name} must be in [0, 1e6], got {}", x.unwrap()),
                        "0..=1e6 (1 = the cloth's own stiffness)",
                        "",
                    ));
                }
            }
            if let Some(x) = r.shape_stiffness.filter(|x| !(x.is_finite() && (0.0..=1e9).contains(x))) {
                return Err(CommandError::invalid_with(
                    "regions",
                    format!("region {k}: shape_stiffness must be in [0, 1e9], got {x}"),
                    "0..=1e9 (1/s²; 0 = none)",
                    "",
                ));
            }
            let vs = select::evaluate(&o.mesh, &o.name, &o.selection, &r.select, SelectMode::Replace)?
                .vertex_ids(&o.mesh);
            if vs.is_empty() {
                warnings.push(format!("cloth_simulate: region {k} matched nothing on '{}'", a.object));
            }
            let n = o.mesh.vertex_slots();
            for (x, sc) in [(r.bend_scale, &mut opts.bend_scale), (r.stretch_scale, &mut opts.stretch_scale)] {
                if let Some(x) = x {
                    if sc.is_empty() {
                        sc.resize(n, 1.0);
                    }
                    for &v in &vs {
                        sc[v as usize] = x;
                    }
                }
            }
            if let Some(x) = r.shape_stiffness {
                if opts.shape_stiffness.is_empty() {
                    opts.shape_stiffness.resize(n, 0.0);
                }
                for &v in &vs {
                    opts.shape_stiffness[v as usize] = x;
                }
            }
        }
        opts.target = self.cloth_target(&a, idx, &mut warnings)?;
        if let Some(t) = &opts.target {
            // The pull is stable while strength x substep length stays
            // under about 0.2 (measured: a 40 cm sheet on a ball held at
            // 60 1/s and 16 substeps, rh 0.16, and collapsed at 200, 0.52).
            // The fastest free vertex's rate: the largest weight off the
            // pins (unselected vertices weigh 1; no regions: all 1).
            let w = if t.weights.is_empty() {
                1.0
            } else {
                let mut pinned = vec![false; t.weights.len()];
                for &p in &pins {
                    if let Some(x) = pinned.get_mut(p as usize) {
                        *x = true;
                    }
                }
                t.weights.iter().zip(&pinned).filter(|(_, &p)| !p).map(|(&w, _)| w).fold(0.0f32, f32::max)
            };
            let rh = t.strength * w / (opts.fps * opts.substeps as f32);
            if rh > TARGET_STABLE_RH {
                let need = (t.strength * w / (opts.fps * TARGET_STABLE_RH)).ceil();
                warnings.push(format!(
                    "cloth_simulate: target_strength {} at {} substeps may ring or fold through (strength x substep {rh:.2}, stable under {TARGET_STABLE_RH}): use substeps {need} or more",
                    t.strength, opts.substeps
                ));
            }
        }
        if a.pin.is_some() && pins.is_empty() {
            warnings.push(format!(
                "cloth_simulate: pin matched nothing on '{}'; the whole cloth is free",
                a.object
            ));
        }
        if pins.is_empty() && colliders.is_empty() && opts.gravity != [0.0; 3] {
            warnings.push(
                "cloth_simulate: nothing holds the cloth (no colliders, no pins), so it only falls; add colliders or pin"
                    .to_string(),
            );
        }
        let rest = self.cloth_rest(&a, idx)?;
        let o = &self.objects[idx];
        let pattern = a.rest_from_pattern == Some(true);
        // The command field behind a refused ClothRest field.
        let rest_field = |k: &str| match k {
            "rest.metric" if pattern => "rest_from_pattern",
            "rest.seam_bend" => "seam_bend_deg",
            "rest.bend" if a.rest_object.is_none() => "rest_bend",
            _ => "rest_object",
        };
        let built = match &rest {
            None => ClothSim::new(&o.mesh, &pins, &opts),
            Some(r) => ClothSim::with_rest(&o.mesh, r, &pins, &opts),
        };
        let mut sim = built.map_err(|e| match e {
            ClothError::NoFaces => CommandError::invalid_with(
                "object",
                format!("'{}' has no faces", a.object),
                "an object with faces",
                "cloth is a surface: build a grid or a garment first",
            ),
            ClothError::BadOption(k, why) if k.starts_with("rest.") => CommandError::invalid_with(
                rest_field(k),
                why,
                "a rest of the cloth's own topology",
                "rest_object: a copy of the cloth (duplicate) in its rest shape; rest_from_pattern: the garment as sewn (corner UVs in pattern metres), unchanged",
            ),
            e => opt_err(e),
        })?;
        drop(rest);
        let scan = |m: &Mesh| crossings_capped(m, crate::ops::cloth::CROSSING_MAX_TESTS, CROSSING_COMPARE_PAIRS);
        let crossings_before = a.check_crossings.unwrap_or(false).then(|| scan(&o.mesh));
        let shape_on = opts.shape_stiffness.iter().any(|&s| s > 0.0);
        if shape_on && sim.shape_clusters().0 == 0 {
            warnings.push(format!(
                "cloth_simulate: shape matching was asked for but no cluster formed on '{}' (each needs 3 free or pinned vertices within shape_radius), or no stiff vertex is free; it is off",
                a.object
            ));
        }
        if a.self_exclusion.is_some() && !opts.self_collision {
            warnings.push(
                "cloth_simulate: self_exclusion does nothing with self_collision off (set self_collision true, or leave self_exclusion out)".into(),
            );
        }
        if !shape_on && (a.shape_radius.is_some() || a.shape_levels.is_some()) {
            warnings.push(
                "cloth_simulate: shape_radius and shape_levels do nothing with shape matching off (set shape_stiffness, or use a twill or felt preset)".into(),
            );
        }
        if sim.shape_capped() > 0 {
            warnings.push(format!(
                "cloth_simulate: '{}' packs more than 32 shape-matching clusters of one size onto some vertices at rest; {} cluster memberships were left out",
                a.object,
                sim.shape_capped()
            ));
        }
        let failed = |e: ClothError| CommandError::OpFailed {
            op: op.into(),
            reason: format!("{e}; nothing was changed"),
        };
        // A driver whose frame-0 keys do not give the pose the object shows:
        // the simulation starts with the collider at its frame-0 key, so the
        // cloth (and any pin binding) meets it there, not where it shows.
        for d in &drivers {
            let shown = self.display_of(&self.objects[self.require(&names[d.ci])?]);
            let key0 = d.slot_positions(0);
            let gap = if shown.positions().len() == key0.len() {
                shown
                    .positions()
                    .iter()
                    .zip(&key0)
                    .map(|(a, b)| length(sub(*a, *b)))
                    .fold(0.0f32, f32::max)
            } else {
                f32::INFINITY
            };
            if gap > 1e-4 {
                warnings.push(format!(
                    "cloth_simulate: the keys of '{}' at frame 0 differ from its pose now by up to {gap:.4}; the simulation starts with it at its frame-0 key, so the cloth may start inside it; key frame 0 as it is shown (its pose, or no rotate/translate)",
                    names[d.ci]
                ));
            }
        }
        let mut pins_bound = 0;
        if let Some(k) = pin_to {
            let bindable: Vec<u32> = pins.iter().copied().filter(|&p| sim.is_pinned(p)).collect();
            pins_bound = sim.bind_pins(&colliders[k], k, &bindable).map_err(failed)?;
        }
        // Without the `gpu` feature this is the CPU loop, unchanged.
        #[cfg(not(feature = "gpu"))]
        if drivers.is_empty() && pin_to.is_none() {
            let refs: Vec<&ClothCollider> = colliders.iter().collect();
            if until_rest {
                sim.run_until_rest(frames, &refs)
            } else {
                sim.run(frames, false, &refs)
            }.map_err(failed)?;
        } else {
            // Moving colliders: pose each one at the end of every frame.
            let settle_from = drivers.iter().map(Driver::last_frame).max().unwrap_or(0);
            let mut poses: Vec<Option<Vec<Point3>>> = vec![None; colliders.len()];
            for f in 1..=frames.min(MAX_FRAMES) {
                for d in &drivers {
                    let slot_pos = d.slot_positions(f);
                    let slots = colliders[d.ci].mesh_slots().unwrap_or_default();
                    poses[d.ci] = Some(slots.iter().map(|&s| slot_pos[s as usize]).collect());
                }
                let refs: Vec<Option<&[Point3]>> = poses.iter().map(|p| p.as_deref()).collect();
                sim.step_frame_moving(&mut colliders, &refs).map_err(failed)?;
                if until_rest && f >= settle_from && sim.rest_frame().is_some() {
                    break;
                }
            }
        }
        // With it, the same frames through the backend chosen.
        #[cfg(feature = "gpu")]
        let (sim, backend) = {
            let (mut stepper, mut backend) = Stepper::choose(sim, &colliders, a.backend, &opts, &mut warnings);
            if drivers.is_empty() && pin_to.is_none() {
                for _ in 0..frames.min(MAX_FRAMES) {
                    stepper.step(&mut colliders, None, &mut warnings, &mut backend).map_err(failed)?;
                    if until_rest && stepper.sim().rest_frame().is_some() {
                        break;
                    }
                }
            } else {
                // Moving colliders: pose each one at the end of every frame.
                let settle_from = drivers.iter().map(Driver::last_frame).max().unwrap_or(0);
                let mut poses: Vec<Option<Vec<Point3>>> = vec![None; colliders.len()];
                for f in 1..=frames.min(MAX_FRAMES) {
                    for d in &drivers {
                        let slot_pos = d.slot_positions(f);
                        let slots = colliders[d.ci].mesh_slots().unwrap_or_default();
                        poses[d.ci] = Some(slots.iter().map(|&s| slot_pos[s as usize]).collect());
                    }
                    let refs: Vec<Option<&[Point3]>> = poses.iter().map(|p| p.as_deref()).collect();
                    stepper.step(&mut colliders, Some(&refs), &mut warnings, &mut backend).map_err(failed)?;
                    if until_rest && f >= settle_from && stepper.sim().rest_frame().is_some() {
                        break;
                    }
                }
            }
            (stepper.into_sim().map_err(failed)?, backend)
        };
        let refs: Vec<&ClothCollider> = colliders.iter().collect();
        // The GPU path hands back the sim it stepped.
        #[cfg(feature = "gpu")]
        let mut sim = sim;
        // Whether the run settled, and how fast it ended, before any
        // untangle: an untangle that moves the cloth zeroes the moved
        // vertices' speed and ends the rest (a stepped run carries on from
        // there), but the reply says how the simulation itself ended.
        let (run_rest_frame, run_rms_speed) = (sim.rest_frame(), sim.rms_speed());
        let untangled = if a.untangle.unwrap_or(false) {
            let u = sim
                .untangle(&self.objects[idx].mesh, &refs, &crate::ops::cloth::UntangleOptions::default())
                .map_err(failed)?;
            if u.after > 0 {
                warnings.push(format!(
                    "cloth_simulate: untangle left {} crossing triangle pair(s){} (of {}); try self_exclusion rest, more substeps, or another run then untangle again",
                    u.after,
                    if u.complete { "" } else { " or more (its scan stopped at its cap)" },
                    u.before
                ));
            }
            Some(ClothUntangle {
                before: u.before,
                before_complete: u.before_complete,
                after: u.after,
                complete: u.complete,
                rounds: u.rounds,
                moved: u.moved,
                max_move: u.max_move,
            })
        } else {
            None
        };
        let mut rep = sim.report_worst(&refs, worst as usize);
        rep.rest_frame = run_rest_frame;
        rep.rms_speed = run_rms_speed;
        let pin_drift = sim.pin_drift(&refs);
        if look.is_some() || has_normals(&self.objects[idx].mesh) {
            self.save_object(tx, &a.object);
        } else {
            self.save_positions(tx, idx);
        }
        let mesh = &mut self.obj_mut(idx).mesh;
        sim.write_back(mesh);
        strip_normals(mesh);
        let crossing_report = crossings_before.map(|before| {
            let after = scan(mesh);
            let first = |v: &[[u32; 2]]| v[..v.len().min(CROSSING_PAIRS)].to_vec();
            let (new, new_exact) = new_crossings(&before, &after);
            ClothCrossings {
                before: before.count,
                after: after.count,
                new,
                new_exact,
                before_pairs: first(&before.pairs),
                after_pairs: first(&after.pairs),
                complete: before.complete && after.complete,
            }
        });
        if let Some(l) = &look {
            let st = &mut self.obj_mut(idx).modifiers;
            let entries = look_stack(st.entries(), l);
            *st.entries_mut() = entries;
            // How far the wall reaches past the simulated surface towards
            // a collider (either side: a garment may face either way).
            let reach = l.thickness * (1.0 + l.offset.abs()) * 0.5;
            if !refs.is_empty() && reach > opts.thickness {
                warnings.push(format!(
                    "cloth_simulate: the look's wall reaches {reach:.4} from the cloth, more than the collision thickness ({:.4}): it may show inside the colliders; lower look.thickness or raise thickness",
                    opts.thickness
                ));
            }
        }
        if rep.rest_frame.is_none() && until_rest {
            warnings.push(format!(
                "cloth_simulate: still moving after {} frames (rms speed {:.3} m/s); run it again to continue, or raise frames or damping",
                rep.frames, rep.rms_speed
            ));
        }
        if rep.penetrations > 0 {
            warnings.push(format!(
                "cloth_simulate: {} cloth vertices ended inside a collider (deepest {:.4}); raise substeps or thickness",
                rep.penetrations, rep.max_penetration
            ));
        }
        if rep.high_strain {
            warnings.push(format!(
                "cloth_simulate: p95 strain {:.1}% exceeds 10% on stiff cloth. Try more substeps, pin attachments (tethers) or shape stiffness.",
                rep.p95_strain * 100.0
            ));
        }
        if !refs.is_empty() && rep.max_substep_move > 0.5 * opts.thickness {
            warnings.push(format!(
                "cloth_simulate: a vertex moved {:.4} in one substep, more than half the thickness ({:.4}): it may pass through a thin collider; raise substeps or thickness",
                rep.max_substep_move, opts.thickness
            ));
        }
        if sim.fast_collider_frames() > 0 {
            warnings.push(format!(
                "cloth_simulate: in {} frames a collider moved more than an eighth of its thickness (its extent across its thinnest axis, at least twice the cloth's thickness) in one substep, so cloth may have passed through it; raise substeps",
                sim.fast_collider_frames()
            ));
        }
        let (bind_off, slivers) = sim.pin_binding_report();
        if pins_bound > 0 && bind_off > 4.0 * opts.thickness {
            warnings.push(format!(
                "cloth_simulate: a bound pin is {bind_off:.4} from the surface of '{}' (more than 4x thickness); it follows the surface rigidly at that distance",
                names[pin_to.unwrap_or(0)]
            ));
        }
        if slivers > 0 {
            warnings.push(format!(
                "cloth_simulate: {slivers} pins are bound to sliver triangles of '{}', which turn sharply as the surface bends; remesh or smooth the collider there",
                names[pin_to.unwrap_or(0)]
            ));
        }
        for (c, w) in crossing_report.iter().flat_map(|c| crossing_warnings(c.new, c.new_exact, c.complete).iter().map(move |w| (c, w))) {
            warnings.push(match w {
                CrossingWarning::New => format!(
                    "cloth_simulate: the run made {}{} face pairs of the cloth pass through each other that did not before ({} cross now, {} did before; crossings.after_pairs lists some); raise substeps, or try self_collision (it does not help every drape)",
                    if c.new_exact { "" } else { "at least " },
                    c.new,
                    c.after,
                    c.before
                ),
                CrossingWarning::CannotTell => format!(
                    "cloth_simulate: cannot tell whether the run made new crossings ({} face pairs cross now, {} did before; the check compares only the first 65,536 pairs of each); check a smaller part of the cloth",
                    c.after, c.before
                ),
                CrossingWarning::Cap => format!(
                    "cloth_simulate: the crossing check stopped at its work cap ({} tested triangle pairs, or {} visited), so the crossing counts are lower bounds; check a smaller part of the cloth",
                    crate::ops::cloth::CROSSING_MAX_TESTS,
                    crate::ops::cloth::CROSSING_MAX_TESTS * crate::ops::cloth::CROSSING_VISITS_PER_TEST
                ),
            });
        }
        if rep.max_strain > 0.25 {
            warnings.push(format!(
                "cloth_simulate: some edges stretched {:.0}%; raise substeps or stretch, or pin fewer vertices",
                rep.max_strain * 100.0
            ));
        }
        let mut res = self.base_result(op, idx);
        res.moved_vertices = Some(sim.moved_vertices());
        res.changed_objects = vec![a.object.clone()];
        res.cloth = Some(ClothInfo {
            material: Self::cloth_preset(&a)?.map_or("default", |p| p.as_str()).into(),
            frames: rep.frames,
            seconds: rep.seconds,
            at_rest: rep.rest_frame.is_some(),
            rest_frame: rep.rest_frame,
            rms_speed: rep.rms_speed,
            max_strain: rep.max_strain,
            p95_strain: rep.p95_strain,
            max_stretch: rep.max_stretch,
            max_compression: rep.max_compression,
            worst_edges: rep
                .worst_edges
                .iter()
                .map(|e| ClothEdgeStrain { a: e.a, b: e.b, rest: e.rest, length: e.length, strain: e.strain })
                .collect(),
            crossings: crossing_report,
            untangle: untangled,
            pinned: rep.pinned,
            penetrations: rep.penetrations,
            max_penetration: rep.max_penetration,
            target_distance: rep.target_distance.map(|d| ClothTargetDistance { mean: d.mean, p95: d.p95, max: d.max }),
            moving: drivers.iter().map(|d| names[d.ci].clone()).collect(),
            colliders: names,
            pins_bound,
            pin_drift,
            #[cfg(feature = "gpu")]
            backend,
        });
        res.warnings = warnings;
        Ok(res)
    }
}

impl Session {
    /// Checks `collider_motion` against the colliders `names` and prepares
    /// one [`Driver`] per moving collider.
    fn motion_drivers(&self, names: &[String], motion: &[ColliderMotion]) -> Result<Vec<Driver>, CommandError> {
        let bad = |why: String, hint: &str| {
            CommandError::invalid_with("collider_motion", why, "keys per listed collider", hint)
        };
        let mut out: Vec<Driver> = Vec::with_capacity(motion.len());
        for m in motion {
            let Some(ci) = names.iter().position(|n| *n == m.object) else {
                return Err(bad(
                    format!("'{}' is not in colliders", m.object),
                    "list the moving body in colliders too",
                ));
            };
            if out.iter().any(|d| d.ci == ci) {
                return Err(bad(format!("'{}' has two motions", m.object), "one entry per collider"));
            }
            if m.keys.is_empty() || m.keys.len() > MAX_MOTION_KEYS {
                return Err(bad(
                    format!("'{}' has {} keys", m.object, m.keys.len()),
                    "1 to 4096 keys, e.g. [{\"frame\":0},{\"frame\":24,\"rotate\":[0,90,0]}]",
                ));
            }
            if m.keys.windows(2).any(|w| w[1].frame <= w[0].frame) {
                return Err(bad(
                    format!("'{}': key frames must increase", m.object),
                    "sort the keys by frame, each frame once",
                ));
            }
            let finite = |v: &[f32; 3], lim: f32| v.iter().all(|x| x.is_finite() && x.abs() <= lim);
            let pivot = m.pivot.unwrap_or([0.0; 3]);
            let mut skinned = false;
            for k in &m.keys {
                let rot_ok = k.rotations.iter().flatten().all(|(_, r)| finite(r, 1e5));
                if !(rot_ok
                    && k.rotate.as_ref().is_none_or(|r| finite(r, 1e5))
                    && k.translate.as_ref().is_none_or(|t| finite(t, MAX_COORDINATE))
                    && finite(&pivot, MAX_COORDINATE))
                {
                    return Err(bad(
                        format!("'{}': key at frame {} has a non-finite or huge number", m.object, k.frame),
                        "degrees for rotations and rotate, metres for translate",
                    ));
                }
                skinned |= k.rotations.is_some();
            }
            let o = &self.objects[self.require(&m.object)?];
            let (base, skel) = if skinned {
                let skel = o
                    .skeleton
                    .as_deref()
                    .and_then(|s| self.skeleton(s))
                    .filter(|_| o.evaluated().skin_weights().is_some())
                    .ok_or_else(|| {
                        bad(
                            format!("'{}' has rotations keyed but is not skinned", m.object),
                            "weight it to a skeleton first (auto_weights), or key rotate/translate only",
                        )
                    })?;
                for k in &m.keys {
                    if let Some(n) = k.rotations.iter().flatten().map(|(n, _)| n).find(|n| skel.find(n).is_none()) {
                        return Err(bad(
                            format!("'{}' has no joint '{n}' (key at frame {})", m.object, k.frame),
                            "joint names as in pose",
                        ));
                    }
                }
                (o.evaluated(), Some(skel.clone()))
            } else {
                (self.display_of(o), None)
            };
            // Turned about the pivot and moved, a rigid collider stays
            // within MAX_COORDINATE. Skinning turns parts about joints
            // inside the shape, which can carry a vertex further (about 3x
            // the reach with a joint inside a limb), so for a skinned
            // collider this is a heuristic screen at three times its reach,
            // not a bound; non-finite poses are still refused frame by
            // frame (begin_motion).
            let reach = base
                .positions()
                .iter()
                .map(|p| length(sub(*p, pivot)))
                .fold(0.0f32, f32::max)
                * if skel.is_some() { 3.0 } else { 1.0 };
            let far = pivot.iter().fold(0.0f32, |a, c| a.max(c.abs())) + reach;
            if let Some(k) = m.keys.iter().find(|k| {
                far + k.translate.map_or(0.0, |t| t.iter().fold(0.0f32, |a, c| a.max(c.abs()))) > MAX_COORDINATE
            }) {
                return Err(bad(
                    format!(
                        "'{}' would reach past {MAX_COORDINATE} at frame {} (pivot plus its size plus translate)",
                        m.object, k.frame
                    ),
                    "smaller translate, or a pivot nearer the object",
                ));
            }
            out.push(Driver {
                ci,
                keys: m.keys.clone(),
                pivot,
                base,
                skel,
            });
        }
        Ok(out)
    }
}

/// About `b` bytes, rounded up: KiB below 1 MiB, else MiB (never "0").
pub(super) fn approx_size(b: u64) -> String {
    const KIB: u64 = 1 << 10;
    const MIB: u64 = 1 << 20;
    if b < MIB {
        format!("{} KiB", b.div_ceil(KIB).max(1))
    } else {
        format!("{} MiB", b.div_ceil(MIB))
    }
}

/// The field and hint of a `cloth_simulate` memory refusal caused with a
/// rest (`rest_field`, `rest_bytes`) and/or `check_crossings`
/// (`cross_bytes` for `cloth_tris` triangles) on top of the cloth: the
/// field of the larger extra (the rest's on a tie), a hint naming each
/// extra present and advice for those only.
/// The field and hint of a cloth work refusal. `extras` is the work of
/// check_crossings, self_exclusion rest and untangle (0 when off): the
/// field is the largest of them when it is more than the run's own work
/// (`base`), else frames; the hint names every extra that is on.
pub(super) fn work_refusal(verts: u64, colliders: usize, frames: u64, substeps: u64, base: u64, extras: [u64; 4]) -> (&'static str, String) {
    const NAMES: [(&str, &str, &str); 4] = [
        ("check_crossings", "the crossing check", "leave check_crossings off"),
        ("self_exclusion", "self_exclusion rest", "use self_exclusion rings"),
        ("untangle", "untangle", "leave untangle off"),
        ("edge_contact", "edge_contact", "leave edge_contact off"),
    ];
    let mut field = "frames";
    let mut top = base;
    for (i, &w) in extras.iter().enumerate() {
        if w > top {
            top = w;
            field = NAMES[i].0;
        }
    }
    let mut hint = format!(
        "{verts} vertices x {colliders} collider(s) x {frames} frames x {substeps} substeps is too much work for one call (substeps here counts solver_iterations, and each shape-matching level is one more pass)"
    );
    let on: Vec<usize> = (0..4).filter(|&i| extras[i] > 0).collect();
    if !on.is_empty() {
        let parts: Vec<String> = on.iter().map(|&i| format!("{} adds {} of it (the run itself {base})", NAMES[i].1, extras[i])).collect();
        hint.push_str(&format!("; {}", parts.join(", ")));
    }
    let mut advice: Vec<&str> = on.iter().map(|&i| NAMES[i].2).collect();
    advice.push("simulate fewer frames per call (the cloth keeps its shape between calls), lower substeps or solver_iterations, or decimate the cloth or the colliders");
    hint.push_str(&format!("; {}", advice.join(", ")));
    (field, hint)
}

pub(super) fn extra_refusal(
    verts: u64,
    total: u64,
    rest_field: Option<&'static str>,
    rest_bytes: u64,
    cross_bytes: u64,
    cloth_tris: u64,
    cross_field: &'static str,
) -> (&'static str, String) {
    let rest = rest_field.filter(|_| rest_bytes > 0);
    let cross = cross_bytes > 0;
    let field = match rest {
        Some(f) if !cross || rest_bytes >= cross_bytes => f,
        _ => cross_field,
    };
    let mut parts = Vec::new();
    let mut advice = vec!["decimate the cloth".to_string()];
    if rest.is_some() {
        parts.push(format!("a separate rest adds about {} (about 0.5 KiB per vertex)", approx_size(rest_bytes)));
        advice.push("simulate without the rest".into());
    }
    if cross {
        match cross_field {
            "check_crossings" => {
                parts.push(format!("the crossing check of {cloth_tris} cloth triangles adds about {}", approx_size(cross_bytes)));
                advice.push("leave check_crossings off".into());
            }
            "untangle" => {
                parts.push(format!("untangling {cloth_tris} cloth triangles (and any crossing check) adds about {}", approx_size(cross_bytes)));
                advice.push("leave untangle off".into());
            }
            _ => {
                parts.push(format!("self_exclusion rest (and any crossing check or untangle) adds about {}", approx_size(cross_bytes)));
                advice.push("use self_exclusion rings".into());
            }
        }
    }
    let advice = match advice.len() {
        1 => advice[0].clone(),
        n => format!("{}, or {}", advice[..n - 1].join(", "), advice[n - 1]),
    };
    let hint = format!(
        "{verts} cloth vertices: the call needs about {}; {}; {advice}",
        approx_size(total),
        parts.join(", ")
    );
    (field, hint)
}

/// The field a `cloth_memory` refusal names: the larger share is the cause.
pub(super) fn memory_field(cloth_bytes: u64, collider_bytes: u64) -> &'static str {
    if cloth_bytes >= collider_bytes {
        "object"
    } else {
        "colliders"
    }
}

/// The memory estimate of a `cloth_simulate` call against `limit` bytes:
/// [`CLOTH_BYTES_PER_VERTEX`] per cloth vertex (plus
/// [`CLOTH_SELF_BYTES_PER_VERTEX`] with `self_collision`) and
/// [`CLOTH_PLANE_BYTES`] per vertex and collider, and
/// [`CLOTH_BYTES_PER_COLLIDER_TRI`] per collider triangle. Over the limit it is refused with `limit_kind`
/// "cloth_memory" and `field` naming the larger share ([`memory_field`]).
pub(super) fn cloth_memory_check(
    op: &str,
    verts: u64,
    colliders: u64,
    tris: u64,
    self_collision: bool,
    (stiff, shape_levels): (bool, u64),
    limit: u64,
) -> Result<(), CommandError> {
    let (cloth_bytes, collider_bytes) = crate::ops::cloth::budget::estimate_bytes(verts, colliders, tris, self_collision, stiff, shape_levels);
    let bytes = cloth_bytes.saturating_add(collider_bytes);
    if bytes <= limit {
        return Ok(());
    }
    Err(CommandError::BudgetExceeded {
        op: op.into(),
        estimated_faces: bytes,
        limit,
        limit_kind: Some("cloth_memory".into()),
        field: Some(memory_field(cloth_bytes, collider_bytes).into()),
        hint: format!(
            "{verts} cloth vertices with {colliders} collider(s) of {tris} triangles need about {} MiB (shape matching adds up to 1.5 KiB per vertex per level); decimate the cloth or the colliders, list fewer colliders, or lower shape_levels",
            bytes >> 20
        ),
    })
}

/// The crossings a run made, whatever happened to the count (a run can
/// untangle some and make others): pairs of `after` that are not in
/// `before`, and whether that is exact (else a lower bound).
///
/// Both keep the first of their pairs, sorted. Where `before` kept all of
/// them, every kept pair of `after` is compared. Where it kept only the
/// first (`keep` ran out), the pairs up to its last kept one are all known;
/// where its scan stopped (the work cap), the faces before its last kept
/// pair's first face were scanned whole. Only `after` pairs in that known
/// range are compared. Exact only if both scans kept every pair.
pub(super) fn new_crossings(before: &Crossings, after: &Crossings) -> (usize, bool) {
    let all = |c: &Crossings| c.complete && c.pairs.len() == c.count;
    let known = |p: &[u32; 2]| match before.pairs.last() {
        _ if all(before) => true,
        None => false,
        Some(last) if before.complete => p <= last,
        Some(last) => p[0] < last[0],
    };
    let new = after.pairs.iter().filter(|p| known(p) && before.pairs.binary_search(p).is_err()).count();
    (new, all(before) && all(after))
}

/// A `check_crossings` warning (the texts are in `simulate`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum CrossingWarning {
    /// The run made `new` crossings (at least, unless `new_exact`).
    New,
    /// `new` is 0 but not exact: the scans finished but kept only some of
    /// their pairs, so new crossings may be among the rest.
    CannotTell,
    /// A scan stopped at its work cap: the counts are lower bounds (this
    /// one covers an inexact 0 too, so "cannot tell" is not added).
    Cap,
}

/// The warnings for a crossing report, in order.
pub(super) fn crossing_warnings(new: usize, new_exact: bool, complete: bool) -> &'static [CrossingWarning] {
    use CrossingWarning::*;
    match (new > 0, new_exact, complete) {
        (true, _, true) => &[New],
        (true, _, false) => &[New, Cap],
        (false, true, true) => &[],
        (false, false, true) => &[CannotTell],
        (false, _, false) => &[Cap],
    }
}

/// Collider names in first-seen order, each once.
fn dedup_names(names: &[String]) -> Vec<String> {
    let mut out: Vec<String> = Vec::with_capacity(names.len());
    for n in names {
        if !out.contains(n) {
            out.push(n.clone());
        }
    }
    out
}

/// Runs the frames of a `cloth_simulate` on the CPU or (native) on the
/// GPU, falling back to the CPU if the GPU fails (feature `gpu`).
#[cfg(feature = "gpu")]
enum Stepper {
    Cpu(Box<ClothSim>),
    #[cfg(not(target_arch = "wasm32"))]
    Gpu(Box<crate::ops::cloth::gpu::GpuCloth>),
}

#[cfg(feature = "gpu")]
impl Stepper {
    /// The backend for this call (`backend` argument, default `cpu`) and
    /// its reply label.
    fn choose(
        sim: ClothSim,
        colliders: &[ClothCollider],
        want: Option<ComputeBackend>,
        opts: &ClothOptions,
        warnings: &mut Vec<String>,
    ) -> (Stepper, String) {
        use crate::gpu::{decide, Backend};
        let want: Backend = want.map_or(Backend::Cpu, Into::into);
        // The command API is synchronous: in the browser the GPU path is
        // the async `GpuCloth`, not this.
        #[cfg(target_arch = "wasm32")]
        {
            let _ = (colliders, opts, warnings);
            (Stepper::Cpu(Box::new(sim)), decide(want, false, None, 0, None).label())
        }
        #[cfg(not(target_arch = "wasm32"))]
        {
            use crate::gpu::{Decision, GpuError, Reason};
            use crate::ops::cloth::gpu::{GpuCloth, AUTO_MIN_FREE};
            let has_path = !opts.self_collision && opts.target.is_none();
            let fallback = |r: Reason| Decision { reason: r }.label();
            let dev = match (want != Backend::Cpu && has_path).then(crate::gpu::shared_device) {
                Some(Ok(d)) => Some(d),
                Some(Err(GpuError::Device(e))) => {
                    // An adapter, but no device on it.
                    warnings.push(format!("cloth_simulate: no GPU device could be opened ({e}); the CPU ran it"));
                    return (Stepper::Cpu(Box::new(sim)), fallback(Reason::DeviceFailed));
                }
                _ => None,
            };
            let d = decide(want, has_path, dev.as_ref().map(|d| d.summary()), sim.free_count(), AUTO_MIN_FREE);
            if let (true, Some(dev)) = (d.gpu(), dev) {
                let refs: Vec<&ClothCollider> = colliders.iter().collect();
                return match crate::gpu::block_on(GpuCloth::new(dev, &sim, &refs, None)) {
                    Ok(g) => (Stepper::Gpu(Box::new(g)), d.label()),
                    Err(GpuError::Unsupported(e)) => {
                        warnings.push(format!("cloth_simulate: this cloth has no GPU path ({e}); the CPU ran it"));
                        (Stepper::Cpu(Box::new(sim)), fallback(Reason::NoGpuPath))
                    }
                    Err(e) => {
                        warnings.push(format!("cloth_simulate: the GPU setup failed ({e}); the CPU ran it"));
                        (Stepper::Cpu(Box::new(sim)), fallback(Reason::Failed))
                    }
                };
            }
            (Stepper::Cpu(Box::new(sim)), d.label())
        }
    }

    fn sim(&self) -> &ClothSim {
        match self {
            Stepper::Cpu(s) => s,
            #[cfg(not(target_arch = "wasm32"))]
            Stepper::Gpu(g) => g.sim(),
        }
    }

    fn into_sim(self) -> Result<ClothSim, ClothError> {
        match self {
            Stepper::Cpu(s) => Ok(*s),
            #[cfg(not(target_arch = "wasm32"))]
            Stepper::Gpu(g) => g.into_sim(),
        }
    }

    /// One frame; `poses` for moving colliders (else static). A GPU
    /// failure moves the rest of the run to the CPU (from the last good
    /// frame) with a warning.
    #[cfg_attr(target_arch = "wasm32", allow(unused_variables, clippy::ptr_arg))]
    fn step(
        &mut self,
        colliders: &mut [ClothCollider],
        poses: Option<&[Option<&[Point3]>]>,
        warnings: &mut Vec<String>,
        backend: &mut String,
    ) -> Result<(), ClothError> {
        #[cfg(not(target_arch = "wasm32"))]
        if let Stepper::Gpu(g) = self {
            use crate::ops::cloth::gpu::StepError;
            let r = match poses {
                Some(p) => crate::gpu::block_on(g.step_frame_moving(colliders, p)),
                None => {
                    let refs: Vec<&ClothCollider> = colliders.iter().collect();
                    crate::gpu::block_on(g.step_frame(&refs))
                }
            };
            match r {
                Ok(()) => return Ok(()),
                Err(StepError::Cloth(e)) => return Err(e),
                Err(StepError::Gpu(e)) => {
                    warnings.push(format!(
                        "cloth_simulate: the GPU failed at frame {} ({e}); the CPU ran the rest",
                        g.sim().frame() + 1
                    ));
                    *backend = "cpu (gpu failed)".into();
                    // The CPU carries on from the last good frame. A moving
                    // frame was already begun (colliders on their way to
                    // this frame's poses): the CPU runs its substeps only.
                    let (sim, done) = g.resume_on_cpu(colliders)?;
                    *self = Stepper::Cpu(Box::new(sim));
                    if done {
                        return Ok(());
                    }
                }
            }
        }
        #[allow(clippy::infallible_destructuring_match)]
        let sim = match self {
            Stepper::Cpu(sim) => sim,
            #[cfg(not(target_arch = "wasm32"))]
            Stepper::Gpu(_) => unreachable!("GPU stepping handled above"),
        };
        match poses {
            Some(p) => sim.step_frame_moving(colliders, p),
            None => {
                let refs: Vec<&ClothCollider> = colliders.iter().collect();
                sim.step_frame(&refs)
            }
        }
    }
}
