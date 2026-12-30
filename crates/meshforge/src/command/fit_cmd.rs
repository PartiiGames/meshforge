//! `shrinkwrap`, `snap_to_surface` and `check_poke_through`: fitting one
//! object onto another (`meshforge::ops::fit`).

use super::types::*;
use super::{has_normals, select, strip_normals, Saved, Session};
use crate::math::{add, normalize, scale, sub, Aabb, Point3, Vec3};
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
    #[inline(never)]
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
        if rep.degenerate > 0 || rep.self_intersections > 0 {
            warnings.push(format!(
                "shrinkwrap: {} faces collapsed to zero area and {} new face pairs pass through each other; try \"smooth\":3, a larger offset, or more rings on the object",
                rep.degenerate, rep.self_intersections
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
            degenerate: rep.degenerate,
            self_intersections: rep.self_intersections,
        });
        res.warnings = warnings;
        Ok(res)
    }

    #[allow(clippy::too_many_arguments)]
    #[inline(never)]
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
        let mut warnings = Vec::new();
        if normalize(hit.normal) == [0.0; 3] {
            warnings.push(format!(
                "snap_to_surface: the surface of '{target}' has no usable normal there (a degenerate face); the object was moved onto it but not turned or offset"
            ));
        }
        let dest = add(hit.point, scale(hit.normal, offset));
        let axis_v: Vec3 = match axis.unwrap_or(Axis::Y) {
            Axis::X => [1.0, 0.0, 0.0],
            Axis::Y => [0.0, 1.0, 0.0],
            Axis::Z => [0.0, 0.0, 1.0],
        };
        let identity = ([[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]], 0.0);
        let (rot, angle) = if align_normal.unwrap_or(false) {
            rotation_between(axis_v, hit.normal).unwrap_or(identity)
        } else {
            identity
        };
        if axis.is_some() && !align_normal.unwrap_or(false) {
            warnings.push(
                "snap_to_surface: axis is used only with \"align_normal\":true; the object was moved, not turned"
                    .to_string(),
            );
        }
        // The object's frame and children follow.
        let mut m = crate::scene_graph::Affine {
            m: rot.map(|r| r.map(f64::from)),
            t: [0.0; 3],
        };
        let back = m.vector(a.map(f64::from));
        m.t = std::array::from_fn(|i| dest[i] as f64 - back[i]);
        self.moves.push((object.clone(), m));
        let keyed = crate::shape_keys::has_offsets(&self.objects[idx].mesh);
        // An animal keeps the normals it was made with.
        let animal = self.objects[idx].creature.is_some();
        if animal || keyed || has_normals(&self.objects[idx].mesh) {
            self.save_object(tx, &object);
        } else {
            self.save_positions(tx, idx);
        }
        let mesh = &mut self.obj_mut(idx).mesh;
        if animal {
            crate::scene_graph::transform_mesh(mesh, &m);
        } else {
            let verts: Vec<VertId> = mesh.vertices().collect();
            for v in verts {
                let d = sub(mesh.position(v), a);
                let mut q = dest;
                for i in 0..3 {
                    q[i] += rot[i][0] * d[0] + rot[i][1] * d[1] + rot[i][2] * d[2];
                }
                mesh.set_position(v, q);
            }
            if keyed {
                // Shape-key offsets turn with the object.
                crate::shape_keys::transform_offsets(mesh, &rot, None);
            }
            strip_normals(mesh);
        }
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

    #[inline(never)]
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
                "check_poke_through: the crossing count stopped at its work cap (a huge garment, or a large triangle over a dense body), so crossings is a lower bound; check a smaller part, or subdivide the large faces".into(),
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
            complete: p.complete,
        });
        Ok(res)
    }
}

/// The rotation (row-major) turning unit `a` onto the direction of `b`, and
/// its angle in degrees, computed in `f64`. `None` if `b` is zero.
pub(super) fn rotation_between(a: Vec3, b: Vec3) -> Option<([[f32; 3]; 3], f32)> {
    let a = a.map(f64::from);
    let b = b.map(f64::from);
    let bl = (b[0] * b[0] + b[1] * b[1] + b[2] * b[2]).sqrt();
    if bl.is_nan() || bl <= 1e-12 {
        return None;
    }
    let b = b.map(|x| x / bl);
    let dot = a[0] * b[0] + a[1] * b[1] + a[2] * b[2];
    let c = dot.clamp(-1.0, 1.0);
    let angle = (libm::acos(c) as f32).to_degrees();
    let id = [[1.0f32, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]];
    if c > 1.0 - 1e-12 {
        return Some((id, 0.0));
    }
    let cross = |u: [f64; 3], v: [f64; 3]| {
        [
            u[1] * v[2] - u[2] * v[1],
            u[2] * v[0] - u[0] * v[2],
            u[0] * v[1] - u[1] * v[0],
        ]
    };
    let mut r = [[0.0f32; 3]; 3];
    if c < -1.0 + 1e-4 {
        // Nearly a half turn: about an axis perpendicular to a (the
        // Rodrigues form below loses its digits as 1 + c goes to 0).
        let p = if a[0].abs() < 0.9 {
            [1.0, 0.0, 0.0]
        } else {
            [0.0, 1.0, 0.0]
        };
        let k = cross(a, p);
        let kl = (k[0] * k[0] + k[1] * k[1] + k[2] * k[2]).sqrt();
        let k = k.map(|x| x / kl);
        for i in 0..3 {
            for j in 0..3 {
                r[i][j] = (2.0 * k[i] * k[j] - if i == j { 1.0 } else { 0.0 }) as f32;
            }
        }
        return Some((r, 180.0));
    }
    let v = cross(a, b);
    let k = 1.0 / (1.0 + c);
    let vx = [[0.0, -v[2], v[1]], [v[2], 0.0, -v[0]], [-v[1], v[0], 0.0]];
    for i in 0..3 {
        for j in 0..3 {
            let vx2: f64 = (0..3).map(|m| vx[i][m] * vx[m][j]).sum();
            r[i][j] = ((if i == j { 1.0 } else { 0.0 }) + vx[i][j] + vx2 * k) as f32;
        }
    }
    Some((r, angle))
}
