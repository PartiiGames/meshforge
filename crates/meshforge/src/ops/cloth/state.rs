//! Setting a simulation's shape, saving and restoring its state, and
//! strain on a given shape without simulating.
//!
//! - [`ClothSim::set_positions`]: put the cloth in a given shape (and
//!   optionally speeds); then [`ClothSim::report`] (or
//!   [`ClothSim::report_worst`] with `&[]` colliders for strain alone)
//!   measures that shape against the sim's rest.
//! - [`strain_report`]: the same strain measure from a rest mesh and a
//!   shape, without building a simulation.
//! - [`ClothSim::state`] / [`ClothSim::restore`]: everything that carries
//!   from one frame to the next, so a restored sim steps on bit for bit as if
//!   it had never been saved (for loops: save at a cycle's start, try a
//!   cycle, go back).

use super::{feature, selfcol, strain_of, ClothError, ClothSim, EdgeStrain, SimMotion, Stiff};
use crate::math::{length, sub, Point3, Vec3};
use crate::mesh::Mesh;
use crate::MAX_COORDINATE;

/// Strain of a shape against a rest, the measure [`ClothSim::report`] uses
/// (mesh edges, not the shear diagonals).
#[derive(Clone, Debug, Default, PartialEq)]
#[non_exhaustive]
pub struct StrainReport {
    /// Edges measured (rest length above zero).
    pub edges: usize,
    /// Largest `|length / rest - 1|` (0.01 = 1 %).
    pub max_strain: f32,
    /// 95th percentile of it (the same index rule as [`ClothSim::report`]).
    pub p95_strain: f32,
    /// Largest positive strain (0 if no edge is longer than at rest).
    pub max_stretch: f32,
    /// Most negative strain (0 if no edge is shorter).
    pub max_compression: f32,
    /// The worst edges, largest `|strain|` first, ties in vertex order.
    pub worst_edges: Vec<EdgeStrain>,
}

/// Strain of `positions` (one per vertex slot of `rest`) against the edge
/// lengths of `rest`, with the `n_worst` worst edges: the same numbers as
/// [`ClothSim::report`]'s strain for a sim built from `rest` and put in that
/// shape ([`ClothSim::set_positions`]), without building one. Its rest
/// lengths are `rest`'s own edge lengths: for a sim built with a
/// [`ClothRest`](super::ClothRest) whose lengths differ from the mesh's
/// (a `length_scale`, a [`RestMetric::EdgeLengths`](super::RestMetric::EdgeLengths)
/// table, a pattern or another rest shape) it no longer matches
/// [`ClothSim::report`], which measures against the sim's rest lengths.
pub fn strain_report(rest: &Mesh, positions: &[Point3], n_worst: usize) -> Result<StrainReport, ClothError> {
    let n = rest.vertex_slots();
    check_points("positions", positions, n)?;
    let x = rest.positions();
    let edges: Vec<(u32, u32, f32)> = rest
        .edges()
        .map(|e| {
            let (a, b) = rest.edge_vertices(e);
            let (a, b) = (a.raw(), b.raw());
            (a, b, length(sub(x[b as usize], x[a as usize])))
        })
        .collect();
    Ok(strain_of(&edges, positions, n_worst))
}

/// FNV-1a over the build of a cloth: slot count, inverse masses, pins,
/// mesh edges, stretch and bend constraints with their rest values.
pub(super) fn fingerprint(
    n: usize,
    w: &[f32],
    pinned: &[u32],
    edges: &[(u32, u32, f32)],
    stretch: impl Iterator<Item = (u32, u32, f32)>,
    bend: impl Iterator<Item = ([u32; 4], f32)>,
) -> u64 {
    let mut h = 0xcbf2_9ce4_8422_2325u64;
    let mut eat = |x: u32| {
        for b in x.to_le_bytes() {
            h = (h ^ b as u64).wrapping_mul(0x0100_0000_01b3);
        }
    };
    eat(n as u32);
    w.iter().for_each(|m| eat(m.to_bits()));
    eat(u32::MAX);
    pinned.iter().for_each(|&p| eat(p));
    eat(u32::MAX);
    for &(a, b, l) in edges {
        eat(a);
        eat(b);
        eat(l.to_bits());
    }
    eat(u32::MAX);
    for (a, b, l) in stretch {
        eat(a);
        eat(b);
        eat(l.to_bits());
    }
    eat(u32::MAX);
    for (v, l) in bend {
        v.iter().for_each(|&i| eat(i));
        eat(l.to_bits());
    }
    h
}

/// `h` with a target surface's build mixed in (positions, triangles,
/// strength, reach, weights); `None` leaves `h` unchanged.
pub(super) fn with_target(h: u64, t: Option<&super::ClothTarget>) -> u64 {
    let Some(t) = t else { return h };
    let mut h = h;
    let mut eat = |x: u32| {
        for b in x.to_le_bytes() {
            h = (h ^ b as u64).wrapping_mul(0x0100_0000_01b3);
        }
    };
    eat(u32::MAX - 1);
    t.positions.iter().flatten().for_each(|c| eat(c.to_bits()));
    eat(u32::MAX);
    t.triangles.iter().flatten().for_each(|&i| eat(i));
    eat(u32::MAX);
    eat(t.strength.to_bits());
    eat(t.max_dist.to_bits());
    t.weights.iter().for_each(|w| eat(w.to_bits()));
    h
}

fn check_points(what: &'static str, p: &[Point3], n: usize) -> Result<(), ClothError> {
    if p.len() != n {
        return Err(ClothError::BadOption(what, format!("has {} points; the cloth has {n} vertex slots", p.len())));
    }
    if let Some(i) = p.iter().position(|q| q.iter().any(|c| !c.is_finite() || c.abs() > MAX_COORDINATE)) {
        return Err(ClothError::BadOption(what, format!("point {i} is not finite or is out of range")));
    }
    Ok(())
}

/// Everything of a [`ClothSim`] that carries from one frame to the next
/// ([`ClothSim::state`]): positions, velocities and the frame count, plus
/// the solver's history (self-collision candidates and sides, the stiff
/// solver's warm starts, moving-collider counters, rest detection).
/// [`ClothSim::restore`] puts it back exactly.
///
/// To keep a state beyond the process (no serde here), store `positions`,
/// `velocities` and `frame` and give them back with
/// [`ClothSim::set_positions`]: the motion continues from the same shape
/// and speeds, but the solver's history starts afresh, so it is not bit for
/// bit the same as never stopping.
#[derive(Clone, Debug)]
pub struct ClothState {
    /// Positions by vertex slot.
    pub positions: Vec<Point3>,
    /// Velocities by vertex slot (m/s).
    pub velocities: Vec<Vec3>,
    /// Frames simulated.
    pub frame: u32,
    pin_pos: Vec<Point3>,
    prev: Vec<Point3>,
    frame_start: Vec<Point3>,
    sweep_back: bool,
    slow_frames: u32,
    slow_substep_frames: u32,
    rest_frame: Option<u32>,
    rms_speed: f32,
    max_speed: f32,
    peak_speed: f32,
    selfc: Option<selfcol::SelfCollision>,
    feat: Option<Box<feature::FeatureContact>>,
    stiff: Option<Box<Stiff>>,
    motion: Option<Box<SimMotion>>,
    /// Build fingerprint and options of the sim it came from, checked on
    /// restore.
    topo: u64,
    opts: super::ClothOptions,
}

impl ClothSim {
    /// Puts the cloth in `positions` (one per vertex slot), with
    /// `velocities` (one per slot) or at rest (`None`). Pinned vertices go
    /// there too and are held there; pins bound to a moving collider
    /// ([`ClothSim::bind_pins`]) keep their binding and go back onto it at the
    /// next moving frame. Pinned and dead slots get zero velocity. The frame
    /// count and the moving-collider history stay; rest detection, the speed
    /// peak, self-collision's history, the contact weights and the
    /// shape-matching warm starts start as in a new sim. Until the next
    /// frame, the report's `rms_speed` is the RMS of the given velocities
    /// (a stepped sim reports its frame's movement times the fps); the next
    /// frame's movement is measured from `positions`. Refused (nothing
    /// changes) if a count is wrong or a value is not finite.
    pub fn set_positions(&mut self, positions: &[Point3], velocities: Option<&[Vec3]>) -> Result<(), ClothError> {
        let n = self.x.len();
        check_points("positions", positions, n)?;
        if let Some(v) = velocities {
            check_points("velocities", v, n)?;
        }
        self.x.copy_from_slice(positions);
        self.prev.copy_from_slice(positions);
        // The next frame's movement (its RMS speed) is measured from here.
        self.frame_start.copy_from_slice(positions);
        for &p in &self.pinned {
            self.pin_pos[p as usize] = positions[p as usize];
        }
        match velocities {
            Some(v) => self.v.copy_from_slice(v),
            None => self.v.iter_mut().for_each(|v| *v = [0.0; 3]),
        }
        // Only free vertices move: pinned and dead slots (no mass, in no
        // face) keep a zero velocity, as in a stepped sim.
        let mut moving = vec![false; n];
        for &i in &self.free {
            moving[i as usize] = true;
        }
        for (v, m) in self.v.iter_mut().zip(&moving) {
            if !m {
                *v = [0.0; 3];
            }
        }
        let (mut sum, mut max) = (0.0f64, 0.0f32);
        for &i in &self.free {
            let s2 = crate::math::dot(self.v[i as usize], self.v[i as usize]);
            sum += s2 as f64;
            max = max.max(s2);
        }
        self.rms_speed = if self.free.is_empty() {
            0.0
        } else {
            (sum / self.free.len() as f64).sqrt() as f32
        };
        self.max_speed = max.sqrt();
        self.peak_speed = self.max_speed;
        self.slow_frames = 0;
        self.slow_substep_frames = 0;
        self.rest_frame = None;
        if let Some(s) = self.selfc.as_mut() {
            s.forget();
        }
        if let Some(f) = self.feat.as_mut() {
            f.forget();
        }
        if let Some(st) = self.stiff.as_mut() {
            // Contact weights and the shape-matching rotations as in a new
            // sim; the rest of `Stiff` (multipliers, Chebyshev iterates,
            // contact pushes) is per substep and starts afresh anyway.
            st.boost.iter_mut().for_each(|b| *b = 1.0);
            if let Some(sm) = st.shape.as_mut() {
                sm.forget();
            }
        }
        Ok(())
    }

    /// Velocities by vertex slot (m/s; zero for pinned and dead slots).
    pub fn velocities(&self) -> &[Vec3] {
        &self.v
    }

    /// Everything that carries from one frame to the next; see
    /// [`ClothState`]. Moving colliders keep their own pose: clone them
    /// with the state to go back to the same moment.
    pub fn state(&self) -> ClothState {
        ClothState {
            positions: self.x.clone(),
            velocities: self.v.clone(),
            frame: self.frame,
            pin_pos: self.pin_pos.clone(),
            prev: self.prev.clone(),
            frame_start: self.frame_start.clone(),
            sweep_back: self.sweep_back,
            slow_frames: self.slow_frames,
            slow_substep_frames: self.slow_substep_frames,
            rest_frame: self.rest_frame,
            rms_speed: self.rms_speed,
            max_speed: self.max_speed,
            peak_speed: self.peak_speed,
            selfc: self.selfc.clone(),
            feat: self.feat.clone(),
            stiff: self.stiff.clone(),
            motion: self.motion.clone(),
            topo: self.topo,
            opts: self.opts.clone(),
        }
    }

    /// Goes back to `s` (taken from this sim, or a clone of it, by
    /// [`ClothSim::state`]): stepping on from here gives the same bits as
    /// stepping on from where it was taken. Refused (nothing changes) if
    /// `s` comes from another cloth (a build fingerprint of slots, masses,
    /// pins, edges and constraints with their rest values is compared, so
    /// equal counts are not enough), other options or another
    /// `ClothOptions::target`, or its
    /// public fields were changed to the wrong count or a non-finite value.
    pub fn restore(&mut self, s: &ClothState) -> Result<(), ClothError> {
        if s.topo != self.topo || s.opts != self.opts || s.positions.len() != self.x.len() {
            return Err(ClothError::BadOption("state", "comes from a different simulation".into()));
        }
        check_points("positions", &s.positions, self.x.len())?;
        check_points("velocities", &s.velocities, self.x.len())?;
        self.x.copy_from_slice(&s.positions);
        self.v.copy_from_slice(&s.velocities);
        self.frame = s.frame;
        self.pin_pos.copy_from_slice(&s.pin_pos);
        self.prev.copy_from_slice(&s.prev);
        self.frame_start.copy_from_slice(&s.frame_start);
        self.sweep_back = s.sweep_back;
        self.slow_frames = s.slow_frames;
        self.slow_substep_frames = s.slow_substep_frames;
        self.rest_frame = s.rest_frame;
        self.rms_speed = s.rms_speed;
        self.max_speed = s.max_speed;
        self.peak_speed = s.peak_speed;
        self.selfc.clone_from(&s.selfc);
        self.feat.clone_from(&s.feat);
        self.stiff.clone_from(&s.stiff);
        self.motion.clone_from(&s.motion);
        Ok(())
    }
}
