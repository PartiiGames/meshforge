//! A cloth's rest state apart from its start shape ([`ClothRest`], for
//! [`ClothSim::with_rest`](super::ClothSim::with_rest)).
//!
//! Without a rest, a cloth rests in the shape it starts in: every edge's
//! rest length, every triangle's area and every hinge's rest angle are
//! measured on the mesh as given. A garment placed around a body starts
//! curved and slightly strained, though, and real fabric is cut flat: its
//! lengths are the pattern's and, inside a panel, it is flat at rest, so
//! it settles under its own weight instead of holding the shape it was
//! placed in. A [`ClothRest`] gives the lengths and areas (the *metric*)
//! and the rest angles (the *bend*) separately from the start positions:
//!
//! - [`RestMetric::Panels`]: each triangle's corners in its flat pattern
//!   piece (metres), so every edge's rest length is its length in its own
//!   panel ([`RestPanels::from_sewn`] takes them from
//!   [`sew_panels`](crate::ops::garment::sew_panels)).
//! - [`RestMetric::Positions`]: a rest mesh of the same topology.
//! - [`RestBend::Flat`]: every hinge flat at rest (cut cloth); with it
//!   every hinge takes the isometric bending model, the cheaper one, by
//!   default ([`BendModel::Start`] keeps hinges bent at the start dihedral).
//! - [`ClothRest::seam_bend`]: the rest angle across seams (hinges whose
//!   two triangles are in different panels).
//! - [`ClothRest::shape`]: the shape that shape matching keeps (a cap's
//!   blocked front), apart from both.
//! - [`RestMetric::EdgeLengths`]: a rest length for every mesh edge, with
//!   areas and masses from the start shape.
//! - [`ClothRest::measures`]: [`RestMeasures::LengthsOnly`] takes only the
//!   rest lengths from the metric; areas, masses and hinge weights stay
//!   the start shape's.
//! - [`RestBend::Zero`]: hinges picked and modelled by the start shape,
//!   every dihedral hinge resting flat.
//! - [`ClothRest::length_scale`]: a per-face factor on every rest length
//!   (a region cut smaller or larger), over any metric.
//!
//! **Angles.** A hinge's angle is the signed angle between its two
//! triangles' normals (0 flat), positive where the surface is convex seen
//! from the side the normals point to (counter-clockwise winding seen from
//! that side): on a ball wound to face outward every hinge is positive.

use std::collections::{HashMap, HashSet};

use crate::math::{length, sub, Point3};
use crate::mesh::Mesh;

use super::{dihedral, ClothError};

/// The rest state of a cloth: its lengths and areas, its rest angles and
/// its shape-matching shape. The default is the start shape for all three
/// (what [`ClothSim::new`](super::ClothSim::new) does).
#[derive(Clone, Debug, Default, PartialEq)]
#[non_exhaustive]
pub struct ClothRest {
    /// Rest lengths and areas (default: the start shape's).
    pub metric: RestMetric,
    /// Rest angles of the bending hinges (default: the start shape's).
    pub bend: RestBend,
    /// Rest angle (radians, in `[-π, π]`) of every hinge across a seam
    /// (its two triangles in different panels, or in one panel sewn to
    /// itself: the edge's two sides have different pattern corners), over
    /// `bend`. `None`, the
    /// default: seams follow `bend`. Needs [`RestMetric::Panels`].
    pub seam_bend: Option<f32>,
    /// The shape shape matching keeps, and the bend links' rest lengths
    /// ([`ClothOptions::bend_links`](super::ClothOptions::bend_links)), by
    /// vertex slot. `None`, the default: the start shape. Bend links and
    /// shape matching follow this shape (the start's by default), never
    /// `metric` or `bend`: a pattern rest leaves them at the start shape.
    pub shape: Option<Vec<Point3>>,
    /// Which angle picks each hinge's bending model (default
    /// [`BendModel::Target`]: today's).
    pub bend_model: BendModel,
    /// What the metric gives (default [`RestMeasures::Rest`]: lengths,
    /// areas, masses and hinge weights). [`RestMetric::EdgeLengths`] forces
    /// [`RestMeasures::LengthsOnly`], whatever this says (a table has no
    /// areas).
    pub measures: RestMeasures,
    /// A factor on the rest lengths, one per face slot of the mesh (in
    /// wasm, one per triangle of `indices`), each in `[0.25, 4]`. `None`,
    /// the default: no scaling (the build is bit for bit as without it).
    ///
    /// Each edge rests at its metric length (after the pattern's
    /// [`SeamLength`] rule, or [`RestMetric::EdgeLengths`]'s table) times
    /// its scale: an edge of one face, and a face's shear diagonals, take
    /// that face's value; an edge of two faces the mean `0.5 * (s1 + s2)`,
    /// in f32. Faces are matched by vertex pair. Three or more faces on one
    /// pair needs a non-manifold edge, which the mesh builder cuts into
    /// boundary edges and normally separates by splitting the vertex fans;
    /// should a pair still be on three or more faces, each of its edges
    /// takes their sum over their count, in face order.
    /// The scaled lengths are what stretch and shear hold, what the
    /// long-range attachments measure and what the strain reports compare
    /// against. Areas, masses, compliance areas, hinge weights (from the
    /// unscaled length), rest angles, bend links, the shape-matching shape
    /// and the self-collision contact size (from the unscaled lengths) are
    /// left as without it. The free
    /// [`strain_report`](super::strain_report) measures against the mesh's
    /// own lengths, so it does not see the scale.
    pub length_scale: Option<Vec<f32>>,
}

/// What a [`ClothRest`]'s metric gives the cloth.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
#[non_exhaustive]
pub enum RestMeasures {
    /// Rest lengths, and the areas, masses, compliance areas, hinge
    /// weights and isometric hinges' corners measured on the rest.
    #[default]
    Rest,
    /// Only the rest lengths (stretch, shear, attachments, strain); areas,
    /// masses, compliance areas, hinge weights and isometric corners are
    /// measured on the start shape, as without a rest.
    LengthsOnly,
}

/// Which angle picks a hinge's bending model. A hinge flat at rest takes
/// the cheaper isometric model (quadratic in the bending, exact for a flat
/// rest); any other the dihedral model, which bends towards its rest angle.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
#[non_exhaustive]
pub enum BendModel {
    /// The rest (target) angle: every hinge flat at rest is isometric,
    /// however bent it starts (a flat `bend` makes them all isometric).
    #[default]
    Target,
    /// The start: isometric only where both the rest angle and the
    /// start's angle (the [`ClothRest::shape`]'s, when given) are flat; a
    /// hinge bent at the start but flat at rest keeps the dihedral model
    /// and bends towards flat.
    Start,
}

impl ClothRest {
    /// The smallest [`ClothRest::length_scale`] value.
    pub const MIN_LENGTH_SCALE: f32 = 0.25;
    /// The largest [`ClothRest::length_scale`] value.
    pub const MAX_LENGTH_SCALE: f32 = 4.0;

    /// Whether `s` is a valid [`ClothRest::length_scale`] value (finite, in
    /// `[MIN_LENGTH_SCALE, MAX_LENGTH_SCALE]`).
    pub fn length_scale_ok(s: f32) -> bool {
        s.is_finite() && (Self::MIN_LENGTH_SCALE..=Self::MAX_LENGTH_SCALE).contains(&s)
    }

    /// Cut from a flat pattern: the panels' lengths, flat inside every
    /// panel and across the seams.
    pub fn from_panels(panels: RestPanels) -> ClothRest {
        ClothRest {
            metric: RestMetric::Panels(panels),
            bend: RestBend::Flat,
            ..ClothRest::default()
        }
    }

    /// At rest in another shape of the same mesh: its lengths and its
    /// angles (`positions` by vertex slot).
    pub fn from_positions(positions: Vec<Point3>) -> ClothRest {
        ClothRest {
            metric: RestMetric::Positions(positions),
            bend: RestBend::Rest,
            ..ClothRest::default()
        }
    }

    /// With the rest angles `bend`.
    pub fn with_bend(mut self, bend: RestBend) -> ClothRest {
        self.bend = bend;
        self
    }

    /// With the seam rest angle `angle` (radians).
    pub fn with_seam_bend(mut self, angle: f32) -> ClothRest {
        self.seam_bend = Some(angle);
        self
    }

    /// With the shape-matching shape `shape` (by vertex slot).
    pub fn with_shape(mut self, shape: Vec<Point3>) -> ClothRest {
        self.shape = Some(shape);
        self
    }

    /// With the bending model picked by `model`.
    pub fn with_bend_model(mut self, model: BendModel) -> ClothRest {
        self.bend_model = model;
        self
    }

    /// At rest at these mesh-edge lengths (every mesh edge, each by its two
    /// vertices, in either order): areas, masses and hinge weights from the
    /// start shape, and the start's rest angles (see
    /// [`RestMetric::EdgeLengths`]; it forces [`RestMeasures::LengthsOnly`],
    /// which this sets too).
    pub fn from_edge_lengths(lengths: Vec<([u32; 2], f32)>) -> ClothRest {
        ClothRest {
            metric: RestMetric::EdgeLengths(lengths),
            measures: RestMeasures::LengthsOnly,
            ..ClothRest::default()
        }
    }

    /// With the metric giving `measures`.
    pub fn with_measures(mut self, measures: RestMeasures) -> ClothRest {
        self.measures = measures;
        self
    }

    /// With the rest lengths scaled per face slot by `scale` (see
    /// [`ClothRest::length_scale`]).
    pub fn with_length_scale(mut self, scale: Vec<f32>) -> ClothRest {
        self.length_scale = Some(scale);
        self
    }

    /// The checks [`ClothSim::with_rest`](super::ClothSim::with_rest)
    /// makes on this rest for a cloth starting at `mesh`'s positions (the
    /// same errors), without building the simulation: to refuse a bad
    /// rest when it is given rather than at the first step.
    pub fn validate(&self, mesh: &Mesh) -> Result<(), ClothError> {
        RestGeo::new(self, mesh, mesh.positions()).map(|_| ())
    }
}

/// Where a cloth's rest lengths and areas come from.
#[derive(Clone, Debug, Default, PartialEq)]
#[non_exhaustive]
pub enum RestMetric {
    /// The start shape (as without a rest).
    #[default]
    Start,
    /// A rest shape of the same mesh, by vertex slot.
    Positions(Vec<Point3>),
    /// Flat pattern pieces: each triangle's corners in its panel.
    Panels(RestPanels),
    /// A rest length (metres, finite, at least 0) for every mesh edge, each
    /// by its two vertices (either order, at most once; a pair that is not
    /// an edge of the mesh, or a mesh edge left out, is refused). Only the
    /// mesh edges' stretch constraints (and so the attachments and strain
    /// reports) take them: shear diagonals rest at their start length, and
    /// areas, masses and hinge weights are the start shape's (this metric
    /// always acts as [`RestMeasures::LengthsOnly`], whatever
    /// [`ClothRest::measures`] says). A zero length drops that edge's
    /// stretch constraint, like a degenerate start edge, but the edge stays
    /// in the long-range attachments' graph at length 0 (its two ends are
    /// as far from a pin) and out of the strain reports.
    EdgeLengths(Vec<([u32; 2], f32)>),
}

/// Where a cloth's rest angles come from.
#[derive(Clone, Debug, Default, PartialEq)]
#[non_exhaustive]
pub enum RestBend {
    /// The start shape's angles (as without a rest).
    #[default]
    Start,
    /// Flat everywhere (cut cloth): every hinge takes the isometric
    /// bending model by default ([`BendModel::Target`]); with
    /// [`BendModel::Start`] those bent at the start stay dihedral.
    Flat,
    /// The angles of the [`RestMetric::Positions`] shape (needs it).
    Rest,
    /// The angles of this shape, by vertex slot.
    Shape(Vec<Point3>),
    /// These hinges' angles (radians, in `[-π, π]`), each by its edge's two
    /// vertices (each an edge of the mesh, at most once); every other
    /// hinge is flat.
    Hinges(Vec<([u32; 2], f32)>),
    /// Hinges picked and modelled as at the start (a hinge whose start
    /// angle is flat is isometric, any other dihedral), but every dihedral
    /// hinge rests at 0. Unlike [`RestBend::Flat`], a hinge bent at the
    /// start stays dihedral and bends towards flat. Seams still follow
    /// [`ClothRest::seam_bend`] when it is given.
    Zero,
}

/// Which side's length a seam edge rests at when its two panels' lengths
/// differ (an eased seam).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
#[non_exhaustive]
pub enum SeamLength {
    /// The mean of the two.
    #[default]
    Mean,
    /// The lower-numbered panel's. A panel sewn to itself is decided edge
    /// by edge: the side whose midpoint comes first in the pattern, by u
    /// then v (a tie: the side of the later pattern triangle). A seam whose
    /// two sides lie apart in the pattern (a sleeve's underarm, a tube)
    /// so takes one whole side.
    First,
    /// The higher-numbered panel's; a panel sewn to itself: the other side
    /// of [`SeamLength::First`]'s, edge by edge.
    Second,
}

/// A cloth's flat pattern: per triangle, its vertices (the simulated
/// mesh's vertex slots), its corners in its panel (metres) and its panel.
/// The mesh simulated must have exactly these triangles (in any order and
/// with any rotation of their corners).
#[derive(Clone, Debug, Default, PartialEq)]
#[non_exhaustive]
pub struct RestPanels {
    /// The triangles, over the mesh's vertex slots.
    pub triangles: Vec<[u32; 3]>,
    /// Each triangle's corners in its panel, in the order of `triangles`.
    pub corners: Vec<[[f64; 2]; 3]>,
    /// Each triangle's panel. Empty: triangles whose shared edge has the
    /// same corners in both are one panel (UV islands).
    pub panel: Vec<u32>,
    /// Seam edges' rest length (default: the mean of the two sides).
    pub seam_length: SeamLength,
}

impl RestPanels {
    /// A pattern from triangles, their panel corners and their panels
    /// (`panel` empty: by corner continuity).
    pub fn new(triangles: Vec<[u32; 3]>, corners: Vec<[[f64; 2]; 3]>, panel: Vec<u32>) -> RestPanels {
        RestPanels {
            triangles,
            corners,
            panel,
            seam_length: SeamLength::Mean,
        }
    }

    /// The pattern of panels sewn by
    /// [`sew_panels`](crate::ops::garment::sew_panels): its welded
    /// triangles, each with its panel's pattern points.
    pub fn from_sewn(s: &crate::ops::garment::Sewn) -> RestPanels {
        let mut corners = Vec::with_capacity(s.triangles.len());
        for (p, (pts, tris)) in s.panel_points.iter().zip(&s.panel_triangles).enumerate() {
            debug_assert!(s.panel_vertex[p].len() == pts.len());
            for t in tris {
                corners.push(t.map(|i| pts[i as usize]));
            }
        }
        RestPanels::new(
            s.triangles.clone(),
            corners,
            s.triangle_panel.iter().map(|&p| p as u32).collect(),
        )
    }

    /// With the seam rule `rule`.
    pub fn with_seam_length(mut self, rule: SeamLength) -> RestPanels {
        self.seam_length = rule;
        self
    }
}

/// Rest lengths: from positions, or per undirected edge.
enum Lens<'a> {
    Positions(&'a [Point3]),
    Map(HashMap<(u32, u32), f32>),
    /// Mesh edges from the table, anything else (shear diagonals) from the
    /// start positions.
    Table(HashMap<(u32, u32), f32>, &'a [Point3]),
}

/// A [`ClothRest`] checked against a mesh, in the constraint build's
/// terms. Fan triangles in the order `ClothSim`'s build makes them.
pub(super) struct RestGeo<'a> {
    /// Per fan triangle: rest positions of its three corners, in the
    /// triangle's vertex order (panels: relative to the first corner).
    pub tri: Vec<[Point3; 3]>,
    lens: Lens<'a>,
    /// Seam edges (key order): sides with different pattern corners or
    /// panels. Empty without panels.
    seams: HashSet<(u32, u32)>,
    bend: Bend<'a>,
    seam: Option<f32>,
    /// Picks the bending model by the start (or `shape`) angle too.
    model_start: bool,
    /// The shape-matching and bend-link shape, if not the start.
    pub shape: Option<&'a [Point3]>,
    /// Only the lengths come from the rest: areas, masses, hinge weights
    /// and isometric corners are the start's (`tri` is then unused).
    pub lengths_only: bool,
    /// Per face slot length factors, if given.
    face_scale: Option<&'a [f32]>,
    /// Per mesh edge (key order): its length factor (with `face_scale`).
    edge_scale: HashMap<(u32, u32), f32>,
    /// Dihedral hinges rest at 0 ([`RestBend::Zero`]).
    zero: bool,
}

enum Bend<'a> {
    Start,
    /// Selection and model by the start angle, rest at 0.
    Zero,
    Flat,
    Shape(&'a [Point3]),
    Hinges(HashMap<(u32, u32), f32>),
}

fn bad(field: &'static str, why: String) -> ClothError {
    ClothError::BadOption(field, why)
}

fn key(a: u32, b: u32) -> (u32, u32) {
    (a.min(b), a.max(b))
}

impl<'a> RestGeo<'a> {
    /// Checks `rest` against `mesh` (start positions `x`, `n` vertex slots).
    pub fn new(rest: &'a ClothRest, mesh: &Mesh, x: &'a [Point3]) -> Result<RestGeo<'a>, ClothError> {
        let n = x.len();
        let check_shape = |field: &'static str, what: &str, p: &[Point3]| -> Result<(), ClothError> {
            if p.len() != n {
                return Err(bad(field, format!("{what} has {} positions; the mesh has {n} vertex slots", p.len())));
            }
            let ok = |c: &f32| c.is_finite() && c.abs() <= crate::MAX_COORDINATE;
            if let Some(v) = mesh.vertices().find(|v| !p[v.raw() as usize].iter().all(ok)) {
                return Err(bad(field, format!(
                    "{what}: vertex {} has a non-finite position or one beyond {} m",
                    v.raw(),
                    crate::MAX_COORDINATE
                )));
            }
            Ok(())
        };
        let faces = mesh.num_faces();
        let mut tri = Vec::with_capacity(faces * 2);
        let mut seams = HashSet::new();
        let lens = match &rest.metric {
            RestMetric::Start | RestMetric::Positions(_) => {
                let p: &[Point3] = match &rest.metric {
                    RestMetric::Positions(p) => {
                        check_shape("rest.metric", "the rest positions", p)?;
                        p
                    }
                    _ => x,
                };
                let mut lv: Vec<u32> = Vec::new();
                for f in mesh.faces() {
                    lv.clear();
                    lv.extend(mesh.face_vertices(f).map(|v| v.raw()));
                    for k in 1..lv.len() - 1 {
                        tri.push([p[lv[0] as usize], p[lv[k] as usize], p[lv[k + 1] as usize]]);
                    }
                }
                Lens::Positions(p)
            }
            RestMetric::EdgeLengths(table) => {
                let mut mesh_edges = HashSet::with_capacity(mesh.num_edges());
                for e in mesh.edges() {
                    let (a, b) = mesh.edge_vertices(e);
                    mesh_edges.insert(key(a.raw(), b.raw()));
                }
                let mut map = HashMap::with_capacity(table.len());
                for &([a, b], l) in table {
                    if !mesh_edges.contains(&key(a, b)) {
                        return Err(bad("rest.edge_lengths", format!("[{a}, {b}] is not an edge of the mesh")));
                    }
                    if !(l.is_finite() && l >= 0.0) {
                        return Err(bad("rest.edge_lengths", format!("edge [{a}, {b}]: length must be finite and at least 0, got {l}")));
                    }
                    if map.insert(key(a, b), l).is_some() {
                        return Err(bad("rest.edge_lengths", format!("edge [{a}, {b}] is given twice")));
                    }
                }
                if map.len() != mesh_edges.len() {
                    let mut missing: Vec<(u32, u32)> = mesh_edges.iter().filter(|k| !map.contains_key(k)).copied().collect();
                    missing.sort_unstable();
                    return Err(bad("rest.edge_lengths", format!(
                        "{} of the mesh's {} edges have no length (first: {:?}): give every mesh edge",
                        missing.len(),
                        mesh_edges.len(),
                        missing[0]
                    )));
                }
                Lens::Table(map, x)
            }
            RestMetric::Panels(pp) => {
                let m = pp.triangles.len();
                if pp.corners.len() != m || !(pp.panel.is_empty() || pp.panel.len() == m) {
                    return Err(bad("rest.metric", format!(
                        "the pattern has {m} triangles, {} corner triples and {} panel ids (give one per triangle; panel ids may be left empty)",
                        pp.corners.len(),
                        pp.panel.len()
                    )));
                }
                if m != faces {
                    return Err(bad("rest.metric", format!(
                        "the pattern has {m} triangles; the mesh has {faces} faces (it must be the sewn mesh, unchanged)"
                    )));
                }
                let mut by_tri: HashMap<[u32; 3], u32> = HashMap::with_capacity(m);
                for (i, t) in pp.triangles.iter().enumerate() {
                    if let Some(&v) = t.iter().find(|&&v| v as usize >= n || !mesh.is_vertex_alive(crate::VertId::new(v))) {
                        return Err(bad("rest.metric", format!("pattern triangle {i} names vertex {v}, not a live vertex of the mesh")));
                    }
                    if !pp.corners[i].iter().flatten().all(|c| c.is_finite() && c.abs() <= 1e6) {
                        return Err(bad("rest.metric", format!("pattern triangle {i} has a non-finite corner (or beyond 1e6 m)")));
                    }
                    let mut s = *t;
                    s.sort_unstable();
                    if by_tri.insert(s, i as u32).is_some() {
                        return Err(bad("rest.metric", format!("pattern triangle {i} repeats the vertices {t:?}")));
                    }
                }
                // Panels: given, or the islands of corner continuity.
                let pan: Vec<u32> = if pp.panel.is_empty() {
                    islands(&pp.triangles, &pp.corners, mesh.num_edges())
                } else {
                    pp.panel.clone()
                };
                let mut lv: Vec<u32> = Vec::new();
                for f in mesh.faces() {
                    lv.clear();
                    lv.extend(mesh.face_vertices(f).map(|v| v.raw()));
                    if lv.len() != 3 {
                        return Err(bad("rest.metric", format!(
                            "face {} has {} corners; a pattern rest needs a triangle mesh (the sewn mesh, unchanged)",
                            f.raw(),
                            lv.len()
                        )));
                    }
                    let mut s = [lv[0], lv[1], lv[2]];
                    s.sort_unstable();
                    let Some(&i) = by_tri.get(&s) else {
                        return Err(bad("rest.metric", format!(
                            "face {} (vertices {:?}) is not a pattern triangle (the mesh must be the sewn mesh, unchanged)",
                            f.raw(),
                            [lv[0], lv[1], lv[2]]
                        )));
                    };
                    let (t, c) = (pp.triangles[i as usize], pp.corners[i as usize]);
                    // Corners in the face's vertex order, relative to the first
                    // (so f32 keeps their precision far from the origin).
                    let at = |v: u32| c[t.iter().position(|&u| u == v).unwrap_or(0)];
                    let o = at(lv[0]);
                    tri.push([lv[0], lv[1], lv[2]].map(|v| {
                        let q = at(v);
                        [(q[0] - o[0]) as f32, (q[1] - o[1]) as f32, 0.0]
                    }));
                }
                // Rest length per edge, in f64 from the pattern: an edge's
                // length in its panel; a seam edge's by `seam_length`. A
                // seam is an edge whose two sides have different corners
                // (or panels): across panels, or a panel sewn to itself.
                // Per edge (key order): the first side's panel, triangle and
                // length, and once seen, the second side's length and
                // which side comes first (0: not a seam).
                struct Sides {
                    panel: u32,
                    tri: u32,
                    first: f64,
                    second: f64,
                    seam: u8,
                }
                const NOT_SEAM: u8 = 0;
                const SEAM_FIRST: u8 = 1;
                const SEAM_SECOND: u8 = 2;
                const ONE_SIDE: u8 = 3;
                let corners_of = |i: usize, k: (u32, u32)| {
                    let (t, c) = (pp.triangles[i], pp.corners[i]);
                    let at = |v: u32| c[t.iter().position(|&u| u == v).unwrap_or(0)];
                    [at(k.0), at(k.1)]
                };
                let mut side: HashMap<(u32, u32), Sides> = HashMap::with_capacity(mesh.num_edges());
                for (i, (t, c)) in pp.triangles.iter().zip(&pp.corners).enumerate() {
                    for k in 0..3 {
                        let (a, b) = (k, (k + 1) % 3);
                        let l = ((c[b][0] - c[a][0]).powi(2) + (c[b][1] - c[a][1]).powi(2)).sqrt();
                        let ek = key(t[a], t[b]);
                        match side.entry(ek) {
                            std::collections::hash_map::Entry::Vacant(e) => {
                                e.insert(Sides { panel: pan[i], tri: i as u32, first: l, second: 0.0, seam: ONE_SIDE });
                            }
                            std::collections::hash_map::Entry::Occupied(mut e) => {
                                let e = e.get_mut();
                                if e.seam != ONE_SIDE {
                                    continue;
                                }
                                let (ea, eb) = (corners_of(e.tri as usize, ek), corners_of(i, ek));
                                e.second = l;
                                e.seam = if e.panel == pan[i] && ea == eb {
                                    NOT_SEAM
                                } else {
                                    // First: the lower panel's side; in a panel
                                    // sewn to itself, per edge, the side whose
                                    // midpoint comes first in (u, v), a tie
                                    // going to this (the later) triangle's.
                                    let mid = |c: [[f64; 2]; 2]| [c[0][0] + c[1][0], c[0][1] + c[1][1]];
                                    let stored_first =
                                        if e.panel != pan[i] { e.panel < pan[i] } else { mid(ea) < mid(eb) };
                                    if stored_first {
                                        SEAM_FIRST
                                    } else {
                                        SEAM_SECOND
                                    }
                                };
                            }
                        }
                    }
                }
                let rule = pp.seam_length;
                let mut map = HashMap::with_capacity(side.len());
                for (k, e) in side {
                    let l = match e.seam {
                        SEAM_FIRST | SEAM_SECOND => {
                            seams.insert(k);
                            let (lo, hi) = if e.seam == SEAM_FIRST { (e.first, e.second) } else { (e.second, e.first) };
                            match rule {
                                SeamLength::Mean => 0.5 * (lo + hi),
                                SeamLength::First => lo,
                                SeamLength::Second => hi,
                            }
                        }
                        _ => e.first,
                    };
                    map.insert(k, l as f32);
                }
                Lens::Map(map)
            }
        };
        let bend = match &rest.bend {
            RestBend::Start => Bend::Start,
            RestBend::Zero => Bend::Zero,
            RestBend::Flat => Bend::Flat,
            RestBend::Rest => match &rest.metric {
                RestMetric::Positions(p) => Bend::Shape(p),
                _ => return Err(bad("rest.bend", "bend Rest takes the angles of the rest positions: give RestMetric::Positions".into())),
            },
            RestBend::Shape(p) => {
                check_shape("rest.bend", "the bend shape", p)?;
                Bend::Shape(p)
            }
            RestBend::Hinges(h) => {
                let mut edges = HashSet::with_capacity(faces * 3);
                let mut lv: Vec<u32> = Vec::new();
                for f in mesh.faces() {
                    lv.clear();
                    lv.extend(mesh.face_vertices(f).map(|v| v.raw()));
                    for k in 0..lv.len() {
                        edges.insert(key(lv[k], lv[(k + 1) % lv.len()]));
                    }
                }
                let mut map = HashMap::with_capacity(h.len());
                for &([a, b], ang) in h {
                    if a as usize >= n || b as usize >= n || a == b {
                        return Err(bad("rest.bend", format!("hinge [{a}, {b}] is not an edge of two vertex slots below {n}")));
                    }
                    if !(ang.is_finite() && ang.abs() <= std::f32::consts::PI) {
                        return Err(bad("rest.bend", format!("hinge [{a}, {b}]: angle must be in [-pi, pi], got {ang}")));
                    }
                    if !edges.contains(&key(a, b)) {
                        return Err(bad("rest.bend", format!("hinge [{a}, {b}] is not an edge of the mesh")));
                    }
                    if map.insert(key(a, b), ang).is_some() {
                        return Err(bad("rest.bend", format!("hinge [{a}, {b}] is given twice")));
                    }
                }
                Bend::Hinges(map)
            }
        };
        if let Some(s) = rest.seam_bend {
            if !matches!(rest.metric, RestMetric::Panels(_)) {
                return Err(bad("rest.seam_bend", "seam_bend needs a pattern rest (RestMetric::Panels): seams are where panels meet".into()));
            }
            if !(s.is_finite() && s.abs() <= std::f32::consts::PI) {
                return Err(bad("rest.seam_bend", format!("seam_bend must be in [-pi, pi], got {s}")));
            }
        }
        if let Some(s) = &rest.shape {
            check_shape("rest.shape", "the shape-matching shape", s)?;
        }
        let mut edge_scale = HashMap::new();
        if let Some(sc) = &rest.length_scale {
            if sc.len() != mesh.face_slots() {
                return Err(bad("rest.length_scale", format!(
                    "has {} values; the mesh has {} face slots (one per face slot)",
                    sc.len(),
                    mesh.face_slots()
                )));
            }
            if let Some(i) = sc.iter().position(|s| !ClothRest::length_scale_ok(*s)) {
                return Err(bad("rest.length_scale", format!(
                    "face slot {i}: the scale must be in [{}, {}], got {}",
                    ClothRest::MIN_LENGTH_SCALE,
                    ClothRest::MAX_LENGTH_SCALE,
                    sc[i]
                )));
            }
            // Sum and count per edge, in face order; plain f32.
            let mut acc: HashMap<(u32, u32), (f32, u32)> = HashMap::with_capacity(mesh.num_edges());
            let mut lv: Vec<u32> = Vec::new();
            for f in mesh.faces() {
                let s = sc[f.raw() as usize];
                lv.clear();
                lv.extend(mesh.face_vertices(f).map(|v| v.raw()));
                for k in 0..lv.len() {
                    let e = acc.entry(key(lv[k], lv[(k + 1) % lv.len()])).or_insert((0.0, 0));
                    e.0 += s;
                    e.1 += 1;
                }
            }
            edge_scale = acc
                .into_iter()
                .map(|(k, (sum, c))| {
                    let s = match c {
                        1 => sum,
                        2 => 0.5 * sum,
                        _ => sum / c as f32,
                    };
                    (k, s)
                })
                .collect();
        }
        Ok(RestGeo {
            tri,
            lens,
            seams,
            bend,
            seam: rest.seam_bend,
            model_start: rest.bend_model == BendModel::Start,
            shape: rest.shape.as_deref(),
            lengths_only: rest.measures == RestMeasures::LengthsOnly
                || matches!(rest.metric, RestMetric::EdgeLengths(_)),
            face_scale: rest.length_scale.as_deref(),
            edge_scale,
            zero: matches!(rest.bend, RestBend::Zero),
        })
    }

    /// The metric's rest length of the edge (or quad diagonal) `a`-`b`,
    /// unscaled.
    pub fn metric_len(&self, a: u32, b: u32) -> f32 {
        match &self.lens {
            Lens::Positions(p) => length(sub(p[b as usize], p[a as usize])),
            Lens::Map(m) => m.get(&key(a, b)).copied().unwrap_or(0.0),
            Lens::Table(m, x) => match m.get(&key(a, b)) {
                Some(&l) => l,
                None => length(sub(x[b as usize], x[a as usize])),
            },
        }
    }

    /// Whether a length scale is given.
    pub fn scaled(&self) -> bool {
        self.face_scale.is_some()
    }

    /// Rest length of the mesh edge `a`-`b`, with its length scale.
    pub fn len(&self, a: u32, b: u32) -> f32 {
        let l = self.metric_len(a, b);
        if self.face_scale.is_none() {
            return l;
        }
        l * self.edge_scale.get(&key(a, b)).copied().unwrap_or(1.0)
    }

    /// Rest length of the diagonal `a`-`b` of face slot `face`, with that
    /// face's length scale.
    pub fn diag_len(&self, a: u32, b: u32, face: u32) -> f32 {
        let l = self.metric_len(a, b);
        match self.face_scale {
            None => l,
            Some(s) => l * s[face as usize],
        }
    }

    /// Whether hinge `v` rests at 0 whatever its selection angle
    /// ([`RestBend::Zero`], except seams given by `seam_bend`).
    pub fn zero_rest(&self, v: [u32; 4]) -> bool {
        self.zero && !(self.seam.is_some() && self.seams.contains(&key(v[2], v[3])))
    }

    /// Rest angle of the hinge `v` (`[x1, x2, e0, e1]`) between fan
    /// triangles `t1` and `t2`, `None` where the shape it comes from is
    /// degenerate there (the hinge is left out, as without a rest).
    pub fn angle(&self, x: &[Point3], tris: &[[u32; 3]], v: [u32; 4], t1: u32) -> Option<f32> {
        // A given angle (convex towards the normals positive) in the
        // solver's sign: `dihedral` measures a convex hinge negative when
        // `t1`'s winding runs `e1` to `e0`, positive when `e0` to `e1`.
        let given = |a: f32| {
            let t = tris[t1 as usize];
            let i = t.iter().position(|&u| u == v[2]).unwrap_or(0);
            if t[(i + 1) % 3] == v[3] {
                a
            } else {
                -a
            }
        };
        if let Some(s) = self.seam {
            if self.seams.contains(&key(v[2], v[3])) {
                return Some(given(s));
            }
        }
        match &self.bend {
            Bend::Start | Bend::Zero => dihedral(x, v).map(|d| d.0),
            Bend::Flat => Some(0.0),
            Bend::Shape(p) => dihedral(p, v).map(|d| d.0),
            Bend::Hinges(m) => Some(given(m.get(&key(v[2], v[3])).copied().unwrap_or(0.0))),
        }
    }

    /// Whether hinge `v` (flat at rest) may take the isometric model:
    /// always by the target; by the start, only if the start's (or the
    /// shape's) angle there is flat too (a degenerate one counts as flat).
    pub fn iso_allowed(&self, x: &[Point3], v: [u32; 4], flat: f32) -> bool {
        if !self.model_start {
            return true;
        }
        let p = self.shape.unwrap_or(x);
        dihedral(p, v).is_none_or(|d| d.0.abs() < flat)
    }

    /// Rest position of vertex `v` in fan triangle `t` (of `tris`).
    pub fn corner(&self, tris: &[[u32; 3]], t: u32, v: u32) -> Point3 {
        let tv = tris[t as usize];
        self.tri[t as usize][tv.iter().position(|&u| u == v).unwrap_or(0)]
    }
}

/// Panel ids by corner continuity: triangles sharing an edge whose two
/// ends have the same corners in both are one panel (union-find; each
/// panel numbered by its first triangle).
fn islands(tris: &[[u32; 3]], corners: &[[[f64; 2]; 3]], edges: usize) -> Vec<u32> {
    let m = tris.len();
    let mut parent: Vec<u32> = (0..m as u32).collect();
    fn root(p: &mut [u32], mut a: u32) -> u32 {
        while p[a as usize] != a {
            p[a as usize] = p[p[a as usize] as usize];
            a = p[a as usize];
        }
        a
    }
    // Edge key -> (first triangle, its two pattern corners in key order).
    type FirstSide = (u32, [[f64; 2]; 2]);
    let mut first: HashMap<(u32, u32), FirstSide> = HashMap::with_capacity(edges);
    for (i, (t, c)) in tris.iter().zip(corners).enumerate() {
        for k in 0..3 {
            let (a, b) = (k, (k + 1) % 3);
            // Corners in key order.
            let ends = if t[a] < t[b] { [c[a], c[b]] } else { [c[b], c[a]] };
            match first.get(&key(t[a], t[b])) {
                None => {
                    first.insert(key(t[a], t[b]), (i as u32, ends));
                }
                Some(&(j, e)) => {
                    if e == ends {
                        let (ra, rb) = (root(&mut parent, i as u32), root(&mut parent, j));
                        if ra != rb {
                            let (lo, hi) = (ra.min(rb), ra.max(rb));
                            parent[hi as usize] = lo;
                        }
                    }
                }
            }
        }
    }
    (0..m as u32).map(|i| root(&mut parent, i)).collect()
}

