//! Shape-building commands: `revolve` (alias `lathe`) and `loft`. Each builds a new
//! object from 2D input, with face tags (see [`crate::ops::shape_tags`]).

use super::types::{
    Axis, CommandError, CommandResult, LoftSectionArg, SectionRotate, SectionScale,
};
use super::{euler_xyz_deg, finite3, Saved, Session};
use crate::math::add;
use crate::ops::{
    self, LoftOptions, LoftSection, RevolveAxis, RevolveOptions, ShapeError, ShapeOutput,
};

pub(super) const DEF_REVOLVE_SEGMENTS: u32 = 24;

impl From<ShapeError> for CommandError {
    fn from(e: ShapeError) -> Self {
        CommandError::invalid_with(&e.field, e.reason, e.expected, e.hint)
    }
}

pub(super) fn revolve_axis(a: Option<Axis>) -> RevolveAxis {
    match a.unwrap_or(Axis::Y) {
        Axis::X => RevolveAxis::X,
        Axis::Y => RevolveAxis::Y,
        Axis::Z => RevolveAxis::Z,
    }
}

/// The kernel options of a `revolve` command.
#[allow(clippy::too_many_arguments)]
/// The warning when [`close_repeated_start`] closes a profile.
pub(super) const REVOLVE_CLOSED_WARNING: &str =
    "revolve: the last point repeats the first: read as closed (point dropped)";

/// A `revolve` profile whose last point repeats its first (within 1e-6 of
/// its size) describes a closed outline: drop the repeat and set `closed`
/// (a `sharp` index on the dropped point moves to point 0). True when it
/// did. An explicit `closed: true` profile, or one under 4 points, is left
/// alone.
pub(super) fn close_repeated_start(
    profile: &mut Vec<[f32; 2]>,
    closed: &mut Option<bool>,
    sharp: &mut Option<Vec<u32>>,
) -> bool {
    let n = profile.len();
    if *closed == Some(true) || n < 4 {
        return false;
    }
    let scale = profile
        .iter()
        .flat_map(|p| [p[0].abs(), p[1].abs()])
        .fold(0.0f32, f32::max);
    let eps = scale * 1e-6;
    let (f, l) = (profile[0], profile[n - 1]);
    if (f[0] - l[0]).abs() > eps || (f[1] - l[1]).abs() > eps {
        return false;
    }
    profile.pop();
    *closed = Some(true);
    if let Some(s) = sharp {
        for i in s.iter_mut() {
            if *i as usize == n - 1 {
                *i = 0;
            }
        }
        s.sort_unstable();
        s.dedup();
    }
    true
}

pub(super) fn revolve_options(
    segments: Option<u32>,
    angle_deg: Option<f32>,
    axis: Option<Axis>,
    closed: Option<bool>,
    caps: Option<bool>,
    sharp: Option<&[u32]>,
) -> RevolveOptions {
    RevolveOptions {
        segments: segments.unwrap_or(DEF_REVOLVE_SEGMENTS),
        angle_deg: angle_deg.unwrap_or(360.0),
        axis: revolve_axis(axis),
        closed: closed.unwrap_or(false),
        caps: caps.unwrap_or(true),
        sharp: sharp.map(|s| s.iter().map(|&i| i as usize).collect()),
    }
}

/// Point counts of `loft` sections (inherited points count too); `None`
/// when the first section has no points.
pub(super) fn loft_counts(sections: &[LoftSectionArg]) -> Option<Vec<usize>> {
    let mut last: Option<usize> = None;
    sections
        .iter()
        .map(|s| {
            if let Some(p) = &s.points {
                last = Some(p.len());
            }
            last
        })
        .collect()
}

/// Kernel sections from the wire form.
pub(super) fn loft_sections(sections: &[LoftSectionArg]) -> Result<Vec<LoftSection>, CommandError> {
    let mut out: Vec<LoftSection> = Vec::with_capacity(sections.len());
    for (k, s) in sections.iter().enumerate() {
        let points = match (&s.points, out.last()) {
            (Some(p), _) => p.clone(),
            (None, Some(prev)) => prev.points.clone(),
            (None, None) => {
                return Err(CommandError::invalid_with(
                    "sections[0].points",
                    "is missing",
                    "the first section's outline as [x, z] points",
                    "give the first section its points; later sections reuse the previous outline when they omit them, e.g. [{\"points\":[[-0.5,-0.5],[0.5,-0.5],[0.5,0.5],[-0.5,0.5]],\"y\":0},{\"y\":1,\"scale\":0.5}]",
                ))
            }
        };
        let (sx, sz) = match s.scale.unwrap_or(SectionScale::Uniform(1.0)) {
            SectionScale::Uniform(v) => (v, v),
            SectionScale::Xz([a, b]) => (a, b),
        };
        let rot = match s.rotate_deg {
            None => [0.0; 3],
            Some(SectionRotate::Twist(t)) => [0.0, t, 0.0],
            Some(SectionRotate::Euler(e)) => e,
        };
        let r = euler_xyz_deg(rot);
        let d = [sx, 1.0, sz];
        let linear: [[f32; 3]; 3] =
            std::array::from_fn(|i| std::array::from_fn(|j| r[i][j] * d[j]));
        let off = s.offset.unwrap_or([0.0; 3]);
        let y = s.y.unwrap_or(k as f32);
        out.push(LoftSection {
            points,
            linear,
            translate: [off[0], off[1] + y, off[2]],
        });
    }
    Ok(out)
}

impl Session {
    /// Inserts a built shape as a new object and reports its tags.
    pub(super) fn insert_shape(
        &mut self,
        tx: &mut Vec<Saved>,
        op: &str,
        base: &str,
        name: Option<String>,
        shape: ShapeOutput,
        center: Option<[f32; 3]>,
    ) -> Result<CommandResult, CommandError> {
        let ShapeOutput {
            mut mesh,
            tags: _,
            warnings,
            closed,
        } = shape;
        if let Some(c) = center {
            let c = finite3("center", c)?;
            for p in mesh.positions_mut() {
                *p = add(*p, c);
            }
        }
        let name = match name {
            Some(n) => {
                self.check_new_name(&n)?;
                n
            }
            None => self.unique_name(base),
        };
        self.insert_object(tx, name.clone(), mesh, None);
        let new = self.objects.len() - 1;
        self.obj_mut(new).uv0_generated = true;
        let mut res = self.base_result(op, new);
        res.created_objects = vec![name.clone()];
        res.changed_objects = vec![name];
        res.closed = Some(closed);
        res.warnings = warnings;
        Ok(res)
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) fn revolve_cmd(
        &mut self,
        tx: &mut Vec<Saved>,
        op: &str,
        profile: &[[f32; 2]],
        name: Option<String>,
        opts: RevolveOptions,
        center: Option<[f32; 3]>,
    ) -> Result<CommandResult, CommandError> {
        let shape = ops::revolve(profile, &opts)?;
        self.insert_shape(tx, op, "revolve", name, shape, center)
    }

    pub(super) fn loft_cmd(
        &mut self,
        tx: &mut Vec<Saved>,
        op: &str,
        sections: &[LoftSectionArg],
        name: Option<String>,
        caps: Option<bool>,
    ) -> Result<CommandResult, CommandError> {
        let secs = loft_sections(sections)?;
        let shape = ops::loft(
            &secs,
            LoftOptions {
                caps: caps.unwrap_or(true),
            },
        )?;
        self.insert_shape(tx, op, "loft", name, shape, None)
    }
}
