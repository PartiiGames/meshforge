//! The modifier stages that rebuild their input: voxel remesh, decimate
//! and skin. The work is in [`crate::ops`]; this file maps the parameters
//! and errors.

use super::stack::{over_limit, ModifierOutput};
use crate::ops::{
    predict_skin_faces, skin_mesh, voxel_remesh, SkinParams, VoxelRemeshError, VoxelRemeshOptions,
};
use crate::Mesh;

/// Parameters of [`super::ModifierKind::Remesh`].
#[derive(Clone, Debug, PartialEq)]
#[cfg_attr(
    feature = "command",
    derive(serde::Serialize, serde::Deserialize),
    serde(deny_unknown_fields)
)]
pub struct RemeshParams {
    /// Voxel edge length (> 0), about the quads' edge length.
    pub voxel_size: f32,
    /// Simplify flat areas, 0..=1 voxels of error (default 0).
    #[cfg_attr(feature = "command", serde(default))]
    pub adaptivity: f32,
    /// Move the vertices onto the input's surface (default false).
    #[cfg_attr(feature = "command", serde(default))]
    pub project: bool,
}

/// Parameters of [`super::ModifierKind::Decimate`]: exactly one of
/// `ratio`, `triangles` and `error`, as for the `decimate` op.
#[derive(Clone, Debug, Default, PartialEq)]
#[cfg_attr(
    feature = "command",
    derive(serde::Serialize, serde::Deserialize),
    serde(deny_unknown_fields)
)]
pub struct DecimateParams {
    /// Keep this fraction of the triangles, in (0, 1].
    #[cfg_attr(
        feature = "command",
        serde(default, skip_serializing_if = "Option::is_none")
    )]
    pub ratio: Option<f32>,
    /// Keep at most this many triangles.
    #[cfg_attr(
        feature = "command",
        serde(default, skip_serializing_if = "Option::is_none")
    )]
    pub triangles: Option<u32>,
    /// Collapse while the error stays below this share of the bounding-box
    /// diagonal.
    #[cfg_attr(
        feature = "command",
        serde(default, skip_serializing_if = "Option::is_none")
    )]
    pub error: Option<f32>,
    /// Keep edges sharper than this many degrees (default: none).
    #[cfg_attr(
        feature = "command",
        serde(default, skip_serializing_if = "Option::is_none")
    )]
    pub feature_angle: Option<f32>,
    /// Never move border vertices (default false).
    #[cfg_attr(feature = "command", serde(default))]
    pub lock_boundary: bool,
    /// Never remove a small shell entirely (default false).
    #[cfg_attr(feature = "command", serde(default))]
    pub keep_shells: bool,
    /// Keep UV seams in place (default true).
    #[cfg_attr(
        feature = "command",
        serde(default, skip_serializing_if = "Option::is_none")
    )]
    pub preserve_seams: Option<bool>,
    /// Also bound the largest error, as the `decimate` op does: several
    /// times slower, for a final result (default false).
    #[cfg_attr(feature = "command", serde(default))]
    pub guard: bool,
}

type Check = Result<(), (&'static str, String)>;

impl RemeshParams {
    /// Checks the parameters, naming the bad field.
    pub fn validate(&self) -> Check {
        if !(self.voxel_size.is_finite() && self.voxel_size > 0.0) {
            return Err(("voxel_size", "must be a finite number > 0".into()));
        }
        if !(0.0..=1.0).contains(&self.adaptivity) {
            return Err(("adaptivity", "must be in 0..=1".into()));
        }
        Ok(())
    }
}

impl DecimateParams {
    /// Checks the parameters, naming the bad field.
    pub fn validate(&self) -> Check {
        match (self.ratio, self.triangles, self.error) {
            (Some(r), None, None) if !(r > 0.0 && r <= 1.0) => {
                return Err(("ratio", "must be in (0, 1]".into()))
            }
            (None, None, Some(e)) if !(e.is_finite() && e >= 0.0) => {
                return Err(("error", "must be a finite number >= 0".into()))
            }
            (Some(_), None, None) | (None, Some(_), None) | (None, None, Some(_)) => {}
            _ => {
                return Err((
                    "ratio",
                    "give exactly one of ratio, triangles, error".into(),
                ))
            }
        }
        if let Some(a) = self.feature_angle {
            if !(0.0..=180.0).contains(&a) {
                return Err(("feature_angle", "must be in 0..=180".into()));
            }
        }
        Ok(())
    }

    /// Most faces of the result on `m`: the triangles asked for.
    pub fn predict_faces(&self, m: &Mesh) -> usize {
        let tris: usize = m.faces().map(|f| m.face_degree(f).saturating_sub(2)).sum();
        match (self.ratio, self.triangles) {
            (Some(r), _) => (tris as f64 * f64::from(r.clamp(0.0, 1.0))) as usize,
            (None, Some(t)) => tris.min(t as usize),
            _ => tris,
        }
    }
}

/// The remesh stage: a new mesh from `input` (nothing is copied first).
pub(super) fn remesh_stage(
    p: &RemeshParams,
    input: &Mesh,
    limit: Option<usize>,
) -> Result<(Option<Mesh>, ModifierOutput), String> {
    p.validate().map_err(|(f, r)| format!("{f}: {r}"))?;
    let mut out = ModifierOutput::default();
    if input.num_faces() == 0 {
        out.warnings
            .push("the mesh has no faces; nothing to remesh".into());
        return Ok((None, out));
    }
    let mut o = VoxelRemeshOptions::new(p.voxel_size);
    o.adaptivity = p.adaptivity;
    o.project = p.project;
    o.max_faces = limit;
    let (m, r) = voxel_remesh(input, &o).map_err(|e| match e {
        VoxelRemeshError::TooManyFaces {
            faces,
            limit,
            voxel_size,
        } => format!(
            "{}; a voxel_size of at least {voxel_size} fits",
            over_limit(faces.min(usize::MAX as u64) as usize, limit)
        ),
        e => match e.field() {
            Some(f) => format!("{f}: {e}"),
            None => e.to_string(),
        },
    })?;
    if r.closed_loops > 0 {
        out.warnings.push(closed_warning(r.closed_loops));
    }
    out.renumbered = true;
    Ok((Some(m), out))
}

/// The note that a remesh closed holes.
pub(crate) fn closed_warning(loops: usize) -> String {
    format!(
        "the input is open: its {loops} border loop{} closed (a voxel remesh is always closed)",
        if loops == 1 { " was" } else { "s were" }
    )
}

/// The decimate stage.
#[cfg(feature = "decimate")]
pub(super) fn decimate_stage(p: &DecimateParams, m: &mut Mesh) -> Result<ModifierOutput, String> {
    use crate::ops::{decimate, DecimateOptions, DecimateTarget};
    let mut out = ModifierOutput::default();
    if m.num_faces() == 0 {
        out.warnings
            .push("the mesh has no faces; nothing to decimate".into());
        return Ok(out);
    }
    let target = match (p.ratio, p.triangles, p.error) {
        (Some(r), _, _) => DecimateTarget::Ratio(r),
        (_, Some(t), _) => DecimateTarget::Triangles(t as usize),
        (_, _, e) => DecimateTarget::Error(e.unwrap_or(0.0)),
    };
    let o = DecimateOptions {
        feature_angle_deg: p.feature_angle,
        lock_boundary: p.lock_boundary,
        keep_shells: p.keep_shells,
        preserve_seams: p.preserve_seams.unwrap_or(true),
        hausdorff_guard: p.guard,
        ..Default::default()
    };
    let r = decimate(m, target, &o).map_err(|e| e.to_string())?;
    out.renumbered = true;
    if r.target_triangles >= r.triangles_before && p.error.is_none() {
        out.warnings.push(format!(
            "the target {} is at or above the input's {} triangles; the mesh was only triangulated",
            r.target_triangles, r.triangles_before
        ));
    } else if !r.reached_target {
        out.warnings.push(format!(
            "stopped at {} triangles (target {}): no further collapse is legal",
            r.triangles_after, r.target_triangles
        ));
    }
    Ok(out)
}

#[cfg(not(feature = "decimate"))]
pub(super) fn decimate_stage(_: &DecimateParams, _: &mut Mesh) -> Result<ModifierOutput, String> {
    Err("decimate modifiers need meshforge's `decimate` feature".into())
}

/// The skin stage: the skin joins the input's faces as shells of its own.
pub(super) fn skin_stage(p: &SkinParams, m: &mut Mesh) -> Result<ModifierOutput, String> {
    let s = skin_mesh(p, false).map_err(|e| e.to_string())?;
    let mut out = ModifierOutput::default();
    if !s.narrowed.is_empty() {
        out.warnings.push(narrowed_warning(&s.narrowed));
    }
    *m = if m.num_vertices() == 0 {
        s.mesh
    } else {
        out.renumbered = m.has_garbage();
        // (A copy has no spare room; joined, the layers have up to as much
        // again, and an applied mesh would keep it.)
        crate::ops::join_meshes(&[m, &s.mesh])
            .map_err(|e| e.to_string())?
            .clone()
    };
    Ok(out)
}

/// The note that joints had to narrow their tubes.
pub(crate) fn narrowed_warning(points: &[u32]) -> String {
    let some: Vec<String> = points.iter().take(8).map(u32::to_string).collect();
    format!(
        "the tubes are narrower than their radius at joint point{} {}{}: an edge there is too short, or two edges too close together, for that radius",
        if points.len() == 1 { "" } else { "s" },
        some.join(", "),
        if points.len() > 8 { ", ..." } else { "" }
    )
}

/// Faces a skin stage adds.
pub(super) fn skin_faces(p: &SkinParams) -> usize {
    predict_skin_faces(p).min(usize::MAX as u64) as usize
}
