//! `cloth_simulate`: an object simulated as cloth against static colliders
//! (`meshforge::ops::cloth`).

use super::types::*;
use super::{has_normals, select, strip_normals, Saved, Session};
use crate::modifiers::{ModifierEntry, ModifierKind};
use crate::ops::cloth::{
    ClothCollider, ClothError, ClothLook, ClothOptions, ClothSim, LookError, MAX_FRAMES, MAX_SUBSTEPS,
    SELF_RING_CAP,
};
use crate::MAX_COORDINATE;

/// Most work one `cloth_simulate` call may do, in vertex-substeps:
/// vertices x (1 + colliders, + 1 with `self_collision`) x substeps x
/// frames, plus the colliders' triangles and, with `self_collision`,
/// [`crate::ops::cloth::SELF_RING_CAP`] per vertex for its rings. At about
/// 120 ns per vertex-substep this is about 30 s on one core (the
/// benchmark's 20k-vertex table cloth, 72 frames, uses 46M).
pub const MAX_CLOTH_WORK: u64 = 1 << 28;
/// Most heap one `cloth_simulate` call may hold, estimated before it runs
/// as [`CLOTH_BYTES_PER_VERTEX`] per cloth vertex, a contact plane
/// ([`CLOTH_PLANE_BYTES`]) per vertex and collider, and
/// [`CLOTH_BYTES_PER_COLLIDER_TRI`] per collider triangle.
pub const MAX_CLOTH_BYTES: u64 = 1 << 30;
/// Constraints, positions, velocities and scratch of one cloth vertex:
/// `ClothSim::new` peaks at 621 to 639 bytes per vertex on 80x80 quad and
/// triangle sheets and keeps about 420, measured with a counting allocator
/// (tests/cloth_sim_alloc.rs).
pub const CLOTH_BYTES_PER_VERTEX: u64 = 768;
/// Self-collision's share per cloth vertex (with `self_collision`, the
/// default): the vertices within four links of each (its direct
/// neighbours and at most [`crate::ops::cloth::SELF_RING_CAP`] more),
/// positions at the last list build, the candidate lists and the build's
/// scratch. With it the same
/// sheets, draped 24 frames over a ball, peak at 1114 to 1144 bytes per
/// vertex in all, a 64x32 UV sphere crushed on the ball at 1777 (the
/// candidates grow with the contact), a 6000-gon at 875, a capped
/// 4000-segment cone at 1023 and a 1 cm sheet with a 1 km strap triangle
/// at 836 (tests/cloth_sim_alloc.rs).
pub const CLOTH_SELF_BYTES_PER_VERTEX: u64 = 1280;
/// One cached contact plane: an optional point and direction.
pub const CLOTH_PLANE_BYTES: u64 = 28;
/// One collider triangle at its build-time peak, measured with a counting
/// allocator (tests/cloth_collider_alloc.rs): `ClothCollider::new` peaks at
/// 334 to 338 bytes per fanned triangle (the edge map is still alive while
/// the BVH is built) and keeps 138; the evaluated mesh it is built from (a
/// copy when the object has no modifiers) holds 45 to 59 beside it. About
/// 400 in all, with headroom.
pub const CLOTH_BYTES_PER_COLLIDER_TRI: u64 = 448;
/// Most colliders one call may list.
pub const MAX_CLOTH_COLLIDERS: usize = 16;
/// Default frames (5 s at 24 fps).
pub const DEF_CLOTH_FRAMES: u32 = 120;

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
    pub gravity: Option<[f32; 3]>,
    pub fps: Option<f32>,
    pub substeps: Option<u32>,
    pub look: Option<ClothLookArg>,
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
        if let Some(g) = a.gravity {
            o.gravity = g;
        }
        if let Some(x) = a.fps {
            o.fps = x;
        }
        if let Some(x) = a.substeps {
            o.substeps = x;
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

    /// Fails with `budget_exceeded` when the call would do more than
    /// [`MAX_CLOTH_WORK`] (before dispatch, like the other budget checks).
    pub(super) fn check_cloth_work(&self, cmd: &Command) -> Result<(), CommandError> {
        let Command::ClothSimulate {
            object,
            colliders,
            frames,
            substeps,
            self_collision,
            ..
        } = cmd
        else {
            return Ok(());
        };
        let verts = self
            .object(object)
            .map_or(0, |o| o.mesh.num_vertices() as u64);
        let frames = frames.unwrap_or(DEF_CLOTH_FRAMES) as u64;
        let substeps = substeps.unwrap_or(ClothOptions::default().substeps) as u64;
        let names = dedup_names(colliders.as_deref().unwrap_or_default());
        // The colliders as simulated: evaluated (modifiers applied), every
        // face fanned into triangles.
        let tris: u64 = names
            .iter()
            .filter_map(|n| self.object(n))
            .map(|o| {
                let m = o.evaluated();
                m.faces()
                    .map(|f| m.face_vertices(f).count().saturating_sub(2) as u64)
                    .sum::<u64>()
            })
            .sum();
        let self_collision = self_collision.unwrap_or(ClothOptions::default().self_collision);
        // Self-collision costs about one more collider per substep, and its
        // rings are walked once: each vertex's direct links (linear in the
        // mesh, like the per-vertex terms) and at most SELF_RING_CAP more,
        // charged as SELF_RING_CAP per vertex.
        let sc = self_collision as u64;
        let work = verts
            .saturating_mul(1 + names.len() as u64 + sc)
            .saturating_mul(frames)
            .saturating_mul(substeps)
            .saturating_add(tris)
            .saturating_add(verts.saturating_mul(sc * SELF_RING_CAP as u64));
        cloth_memory_check(cmd.op_name(), verts, names.len() as u64, tris, self_collision, MAX_CLOTH_BYTES)?;
        if work <= MAX_CLOTH_WORK {
            return Ok(());
        }
        Err(CommandError::BudgetExceeded {
            op: cmd.op_name().into(),
            estimated_faces: work,
            limit: MAX_CLOTH_WORK,
            limit_kind: Some("cloth".into()),
            field: Some("frames".into()),
            hint: format!(
                "{verts} vertices x {} collider(s) x {frames} frames x {substeps} substeps is too much work for one call; simulate fewer frames per call (the cloth keeps its shape between calls), lower substeps, or decimate the cloth or the colliders", names.len()
            ),
        })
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
        let mut colliders = Vec::with_capacity(names.len());
        for n in &names {
            let ci = self.require(n)?;
            if ci == idx {
                return Err(CommandError::invalid_with(
                    "colliders",
                    format!("'{n}' is the cloth itself"),
                    "other objects",
                    "self-collision is not part of cloth_simulate yet; list only the bodies the cloth falls onto",
                ));
            }
            let m = self.objects[ci].evaluated();
            colliders.push(ClothCollider::new(&m).ok_or_else(|| {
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
        let mut sim = ClothSim::new(&o.mesh, &pins, &opts).map_err(|e| match e {
            ClothError::NoFaces => CommandError::invalid_with(
                "object",
                format!("'{}' has no faces", a.object),
                "an object with faces",
                "cloth is a surface: build a grid or a garment first",
            ),
            e => opt_err(e),
        })?;
        let refs: Vec<&ClothCollider> = colliders.iter().collect();
        sim.run(frames, until_rest, &refs)
            .map_err(|e| CommandError::OpFailed {
                op: op.into(),
                reason: format!("{e}; nothing was changed"),
            })?;
        let rep = sim.report(&refs);
        if look.is_some() || has_normals(&self.objects[idx].mesh) {
            self.save_object(tx, &a.object);
        } else {
            self.save_positions(tx, idx);
        }
        let mesh = &mut self.obj_mut(idx).mesh;
        sim.write_back(mesh);
        strip_normals(mesh);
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
        if !refs.is_empty() && rep.max_substep_move > 0.5 * opts.thickness {
            warnings.push(format!(
                "cloth_simulate: a vertex moved {:.4} in one substep, more than half the thickness ({:.4}): it may pass through a thin collider; raise substeps or thickness",
                rep.max_substep_move, opts.thickness
            ));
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
            pinned: rep.pinned,
            penetrations: rep.penetrations,
            max_penetration: rep.max_penetration,
            colliders: names,
        });
        res.warnings = warnings;
        Ok(res)
    }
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
    limit: u64,
) -> Result<(), CommandError> {
    let per_vertex = CLOTH_BYTES_PER_VERTEX + if self_collision { CLOTH_SELF_BYTES_PER_VERTEX } else { 0 };
    let cloth_bytes = verts.saturating_mul(per_vertex + CLOTH_PLANE_BYTES * colliders);
    let collider_bytes = tris.saturating_mul(CLOTH_BYTES_PER_COLLIDER_TRI);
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
            "{verts} cloth vertices with {colliders} collider(s) of {tris} triangles need about {} MiB; decimate the cloth or the colliders, or list fewer colliders",
            bytes >> 20
        ),
    })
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
