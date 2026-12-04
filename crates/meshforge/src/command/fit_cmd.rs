//! `shrinkwrap`, `snap_to_surface` and `check_poke_through`: fitting one
//! object onto another (`meshforge::ops::fit`).

use super::types::*;
use super::{has_normals, select, strip_normals, Saved, Session};
use crate::math::{add, cross, dot, normalize, scale, sub, Aabb, Point3, Vec3};
use crate::ops::fit::{
    poke_through, shrinkwrap, FitTarget, PokeOptions, ShrinkwrapOptions, WrapMode, MAX_SMOOTH,
};
use crate::VertId;

/// Most samples `check_poke_through` lists of each kind.
pub(crate) const MAX_POKE_SAMPLES: usize = 64;

impl Session {
    /// The prepared surface of `target` (its evaluated mesh: what export
    /// writes), after checking it is another object with faces.
    fn fit_target(
        &self,
        field: &str,
        object: &str,
        target: &str,
    ) -> Result<(usize, FitTarget), CommandError> {
        let idx = self.require(object)?;
        let ti = self.require(target)?;
        if idx == ti {
            return Err(CommandError::invalid_with(
                field,
                format!("'{object}' cannot be fitted to itself"),
                "another object",
                format!("name the body or surface to fit '{object}' onto"),
            ));
        }
        let m = self.objects[ti].evaluated();
        let t = FitTarget::new(&m).ok_or_else(|| {
            CommandError::invalid_with(
                field,
                format!("'{target}' has no faces"),
                "an object with faces",
                "build or import the surface first",
            )
        })?;
        Ok((idx, t))
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) fn shrinkwrap(
        &mut self,
        tx: &mut Vec<Saved>,
        op: &str,
        object: String,
        target: String,
        offset: Option<f32>,
        sel: Option<Selector>,
        mode: Option<WrapModeArg>,
        smooth: Option<u32>,
    ) -> Result<CommandResult, CommandError> {
        let (idx, t) = self.fit_target("target", &object, &target)?;
        let offset = offset.unwrap_or(0.0);
        if !offset.is_finite() {
            return Err(CommandError::invalid_with(
                "offset",
                "must be a finite number",
                "a distance, e.g. 0.005",
                "",
            ));
        }
        let smooth = smooth.unwrap_or(0);
        if smooth > MAX_SMOOTH {
            return Err(CommandError::invalid_with(
                "smooth",
                format!("must be in 0..={MAX_SMOOTH}, got {smooth}"),
                format!("0..={MAX_SMOOTH}"),
                "a few passes (2-5) are usually enough",
            ));
        }
        let o = &self.objects[idx];
        let verts: Vec<u32> = match &sel {
            Some(s) => select::evaluate(&o.mesh, &o.name, &o.selection, s, SelectMode::Replace)?
                .vertex_ids(&o.mesh),
            None => o.mesh.vertices().map(|v| v.raw()).collect(),
        };
        let mut warnings = Vec::new();
        if verts.is_empty() {
            warnings.push(format!(
                "shrinkwrap: {} nothing on '{object}'; nothing moved",
                if sel.is_some() {
                    "select matched"
                } else {
                    "there is"
                }
            ));
            let mut res = self.base_result(op, idx);
            res.fit = Some(FitInfo {
                target,
                ..Default::default()
            });
            res.warnings = warnings;
            return Ok(res);
        }
        let opts = ShrinkwrapOptions {
            offset,
            mode: match mode.unwrap_or(WrapModeArg::Nearest) {
                WrapModeArg::Nearest => WrapMode::Nearest,
                WrapModeArg::Project => WrapMode::Project,
            },
            smooth,
        };
        if has_normals(&self.objects[idx].mesh) {
            self.save_object(tx, &object);
        } else {
            self.save_positions(tx, idx);
        }
        let ids: Vec<VertId> = verts.into_iter().map(VertId::new).collect();
        let mesh = &mut self.obj_mut(idx).mesh;
        let rep = shrinkwrap(mesh, &t, &ids, &opts);
        strip_normals(mesh);
        if rep.missed > 0 {
            warnings.push(format!(
                "shrinkwrap: {} vertices' normal lines miss '{target}', so they did not move; \"mode\":\"nearest\" moves every vertex",
                rep.missed
            ));
        }
        if rep.flipped > 0 {
            warnings.push(format!(
                "shrinkwrap: {} faces turned over (folded onto the surface); try \"smooth\":3, a larger offset, or wrap only the part near '{target}' with select",
                rep.flipped
            ));
        }
        let mut res = self.base_result(op, idx);
        res.moved_vertices = Some(rep.moved);
        res.changed_objects = vec![object];
        res.fit = Some(FitInfo {
            target,
            moved: rep.moved,
            max_displacement: rep.max_displacement,
            flipped: rep.flipped,
            flipped_faces: rep.flipped_faces,
            missed: rep.missed,
        });
        res.warnings = warnings;
        Ok(res)
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) fn snap_to_surface(
        &mut self,
        tx: &mut Vec<Saved>,
        op: &str,
        object: String,
        target: String,
        anchor: Option<Anchor>,
        align_normal: Option<bool>,
        axis: Option<Axis>,
        offset: Option<f32>,
    ) -> Result<CommandResult, CommandError> {
        let (idx, t) = self.fit_target("target", &object, &target)?;
        let offset = offset.unwrap_or(0.0);
        if !offset.is_finite() {
            return Err(CommandError::invalid_with(
                "offset",
                "must be a finite number",
                "a distance, e.g. 0.01",
                "",
            ));
        }
        let m = &self.objects[idx].mesh;
        let Some(bb) = Aabb::from_points(m.vertices().map(|v| m.position(v))) else {
            return Err(CommandError::invalid(
                "object",
                format!("'{object}' has no vertices to place"),
            ));
        };
        let a: Point3 = match anchor.unwrap_or(Anchor::Named(AnchorKind::MinY)) {
            Anchor::Named(AnchorKind::MinY) => {
                let c = bb.center();
                [c[0], bb.min[1], c[2]]
            }
            Anchor::Named(AnchorKind::Center) => bb.center(),
            Anchor::Named(AnchorKind::Origin) => [0.0; 3],
            Anchor::Point(p) => {
                if !p.iter().all(|x| x.is_finite()) {
                    return Err(CommandError::invalid("anchor", "must be finite numbers"));
                }
                p
            }
        };
        let Some(hit) = t.nearest(a) else {
            return Err(CommandError::Internal {
                reason: "no closest point on a target with faces".into(),
            });
        };
        let dest = add(hit.point, scale(hit.normal, offset));
        let axis_v: Vec3 = match axis.unwrap_or(Axis::Y) {
            Axis::X => [1.0, 0.0, 0.0],
            Axis::Y => [0.0, 1.0, 0.0],
            Axis::Z => [0.0, 0.0, 1.0],
        };
        let (rot, angle) = if align_normal.unwrap_or(false) {
            rotation_between(axis_v, hit.normal)
        } else {
            ([[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]], 0.0)
        };
        let mut warnings = Vec::new();
        if axis.is_some() && !align_normal.unwrap_or(false) {
            warnings.push(
                "snap_to_surface: axis is used only with \"align_normal\":true; the object was moved, not turned"
                    .to_string(),
            );
        }
        if has_normals(&self.objects[idx].mesh) {
            self.save_object(tx, &object);
        } else {
            self.save_positions(tx, idx);
        }
        let mesh = &mut self.obj_mut(idx).mesh;
        let verts: Vec<VertId> = mesh.vertices().collect();
        for v in verts {
            let d = sub(mesh.position(v), a);
            let mut q = dest;
            for i in 0..3 {
                q[i] += rot[i][0] * d[0] + rot[i][1] * d[1] + rot[i][2] * d[2];
            }
            mesh.set_position(v, q);
        }
        strip_normals(mesh);
        let mut res = self.base_result(op, idx);
        res.moved_vertices = Some(self.objects[idx].mesh.num_vertices());
        res.changed_objects = vec![object];
        res.snap = Some(SnapInfo {
            target,
            point: dest,
            normal: hit.normal,
            translate: sub(dest, a),
            rotation_deg: angle,
        });
        res.warnings = warnings;
        Ok(res)
    }

    pub(super) fn check_poke_through(
        &self,
        op: &str,
        object: String,
        against: String,
        clearance: Option<f32>,
        limit: Option<usize>,
    ) -> Result<CommandResult, CommandError> {
        let (idx, body) = self.fit_target("against", &object, &against)?;
        let clearance = clearance.unwrap_or(0.0);
        if !(clearance.is_finite() && clearance >= 0.0) {
            return Err(CommandError::invalid_with(
                "clearance",
                format!("must be a finite number >= 0, got {clearance}"),
                ">= 0",
                "use the shrinkwrap offset you fitted with, e.g. 0.005",
            ));
        }
        let limit = limit.unwrap_or(5);
        if !(1..=MAX_POKE_SAMPLES).contains(&limit) {
            return Err(CommandError::invalid_with(
                "limit",
                format!("must be in 1..={MAX_POKE_SAMPLES}, got {limit}"),
                format!("1..={MAX_POKE_SAMPLES}"),
                "",
            ));
        }
        // The cage, so sample vertex ids are the object's own.
        let p = poke_through(
            &self.objects[idx].mesh,
            &body,
            &PokeOptions {
                clearance,
                max_samples: limit,
                ..Default::default()
            },
        );
        let mut res = self.base_result(op, idx);
        if !p.body_closed {
            res.warnings.push(format!(
                "check_poke_through: '{against}' has holes, so 'inside' can be wrong near them; crossings are still exact (merge_by_distance or a closed body fixes it)"
            ));
        }
        if !p.complete {
            res.warnings.push(
                "check_poke_through: the garment is very large; crossings were counted on a sample of its triangles".into(),
            );
        }
        res.poke_through = Some(PokeInfo {
            against,
            clean: p.clean(),
            vertices: p.vertices,
            inside: p.inside,
            max_depth: p.max_depth,
            samples: p
                .samples
                .iter()
                .map(|s| PokeSampleInfo {
                    vertex: s.vertex,
                    position: s.position,
                    depth: s.depth,
                })
                .collect(),
            crossings: p.crossings,
            crossing_points: p.crossing_points,
        });
        Ok(res)
    }
}

/// The rotation (row-major) turning unit `a` onto the direction of `b`, and
/// its angle in degrees.
fn rotation_between(a: Vec3, b: Vec3) -> ([[f32; 3]; 3], f32) {
    let b = normalize(b);
    let c = dot(a, b).clamp(-1.0, 1.0);
    let angle = libm::acosf(c).to_degrees();
    if c > 1.0 - 1e-7 {
        return ([[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]], 0.0);
    }
    if c < -1.0 + 1e-6 {
        // Half a turn about any axis perpendicular to a.
        let p = if a[0].abs() < 0.9 {
            [1.0, 0.0, 0.0]
        } else {
            [0.0, 1.0, 0.0]
        };
        let k = normalize(cross(a, p));
        let mut r = [[0.0f32; 3]; 3];
        for i in 0..3 {
            for j in 0..3 {
                r[i][j] = 2.0 * k[i] * k[j] - if i == j { 1.0 } else { 0.0 };
            }
        }
        return (r, 180.0);
    }
    let v = cross(a, b);
    let k = 1.0 / (1.0 + c);
    let vx = [[0.0, -v[2], v[1]], [v[2], 0.0, -v[0]], [-v[1], v[0], 0.0]];
    let mut r = [[0.0f32; 3]; 3];
    for i in 0..3 {
        for j in 0..3 {
            let vx2: f32 = (0..3).map(|m| vx[i][m] * vx[m][j]).sum();
            r[i][j] = if i == j { 1.0 } else { 0.0 } + vx[i][j] + vx2 * k;
        }
    }
    (r, angle)
}
