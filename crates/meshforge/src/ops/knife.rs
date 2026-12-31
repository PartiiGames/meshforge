//! Knife: cut faces right through along a closed line or an outline, seen
//! from a direction (a part of Blender's Knife tool and Knife Project,
//! written from its manual).
//!
//! * [`knife_project`]: a closed polyline is projected along a direction, as
//!   if drawn in that view.
//! * [`knife_project_mesh`]: the outline of another mesh is projected. An
//!   open mesh gives its border, a closed one its silhouette; parts of the
//!   outline inside the outline of another part are left out.
//!
//! The cut reaches every layer of the mesh. A face is inside if the line goes
//! round it an odd number of times. Open lines, cuts of only what is in
//! sight and lines over the surface are refused ([`KnifeError::NotYet`]).
//!
//! **What a cut does.** The line may cross edges, pass through vertices, run
//! along edges, turn inside faces, cross itself and close inside one face.
//! Crossed edges are split. In each face the pieces of the line, with new
//! vertices at its corners and crossings, split the face. A loop closed
//! inside one face becomes a face of its own, joined to the outline by two
//! edges, since a face has no holes.
//!
//! New vertices take vertex layers, skin weights and corner layers (UVs,
//! colours) from where they lie: along the split edge, or inside the face
//! from the corners of the triangle they lie in. Existing handles stay
//! valid.
//!
//! **How.** A face is cut as its triangles. In each the line is straight
//! pieces between whole points (`fan`), whose crossings are worked out
//! exactly (`cross`); the cells they leave are joined again wherever they are
//! on the same side of the line (`cells`). So the line has no gaps, and the
//! number of faces is known before the mesh is touched. The diagonals of the
//! triangles do not stay: where a face is bent, its parts may be split into
//! triangles another way than it was, which moves the surface a little
//! ([`KnifeResult::moved`]).

mod cells;
mod cross;
mod fan;
mod index;
mod poly;
mod project;

use crate::handles::{EdgeId, FaceId, VertId};
use crate::math::{Point3, Scalar, Vec3};
use crate::mesh::{Mesh, NONE};
use std::fmt;
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};

/// Most points a knife line, and most segments a projected outline, may
/// have.
pub const MAX_KNIFE_POINTS: usize = 65_536;

/// Most pieces a line may be cut into by the faces it runs over.
pub const MAX_KNIFE_PIECES: usize = 1 << 20;

/// Most times a line may cross itself (within the faces it cuts).
pub const MAX_KNIFE_CROSSINGS: usize = 1 << 18;

/// Most elementary steps one stage of a cut may take (following the line,
/// joining its parts): a few seconds on one core, far beyond any drawn line.
const MAX_STEPS: u64 = 1 << 30;

/// Options of [`knife_project`] and [`knife_project_mesh`]. Both are refused
/// so far unless `through` and `closed` are true.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct KnifeProjectOptions {
    /// The viewing direction (non-zero).
    pub direction: Vec3,
    /// Cut every layer, not just the visible one.
    pub through: bool,
    /// Join the last point back to the first ([`knife_project`]).
    pub closed: bool,
    /// Vertices and edges closer to the line than this are on it. `None`:
    /// 5 millionths of the mesh's size. Never less than four steps of the
    /// coordinates, which are coarser far from the origin.
    pub threshold: Option<Scalar>,
}

impl Default for KnifeProjectOptions {
    fn default() -> Self {
        KnifeProjectOptions {
            direction: [0.0, 0.0, -1.0],
            through: false,
            closed: false,
            threshold: None,
        }
    }
}

/// What a knife cut did.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct KnifeResult {
    /// New vertices.
    pub new_vertices: Vec<VertId>,
    /// Edges along the line (new ones and existing ones it runs along).
    pub cut_edges: Vec<EdgeId>,
    /// Faces inside a closed line, ascending.
    pub inside: Vec<FaceId>,
    /// Faces that were split.
    pub split_faces: usize,
    /// Loose parts of the line trimmed, each longer than the snapping
    /// distance.
    pub trimmed: usize,
    /// The same, but no longer than that.
    pub stubs: usize,
    /// Loose parts the line takes an even number of times, there and back,
    /// each longer than the snapping distance. They hang on the rest by one
    /// end, so they part nothing, and are left out; they are not in `trimmed`.
    pub doubled: usize,
    /// Parts narrower than the snapping distance: slivers where the line
    /// crosses itself at a narrow angle or passes close to a corner or edge.
    pub narrow: usize,
    /// Places where the knife could not tell which side of the line a part of
    /// a face is on.
    pub unsure: usize,
    /// How far at most the surface of a cut face moved: a face whose corners
    /// are not in a plane is drawn as triangles, and its parts as others.
    /// Looked up only where it can be over a hundredth of the mesh's size,
    /// else 0. Triangulate such faces first to keep their surface.
    pub moved: Scalar,
}

/// Why a knife refused (the mesh is unchanged).
#[derive(Clone, Debug, PartialEq)]
pub enum KnifeError {
    /// Fewer than 3 points or more than [`MAX_KNIFE_POINTS`].
    PointCount(usize),
    /// A number is not finite, or the threshold is negative.
    NotFinite,
    /// The direction has zero length.
    ZeroDirection,
    /// The mesh has no faces.
    NoFaces,
    /// A kind of cut that is not there yet: the option to set.
    NotYet(&'static str),
    /// The cutter has no outline seen from this direction.
    NoOutline,
    /// The cutter's outline is narrower than the snapping distance.
    TooSmall,
    /// The line crosses faces or itself too often (see
    /// [`MAX_KNIFE_PIECES`] and [`MAX_KNIFE_CROSSINGS`]), or a stage of the
    /// cut takes over 2^30 steps (counted, not timed: the same on every
    /// machine), as over about 10,000 separate outlines in one face do.
    TooComplex,
}

impl fmt::Display for KnifeError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            KnifeError::PointCount(n) => write!(
                f,
                "a knife line needs 3 to {MAX_KNIFE_POINTS} points, got {n}"
            ),
            KnifeError::NotFinite => write!(f, "numbers must be finite and threshold >= 0"),
            KnifeError::ZeroDirection => write!(f, "the direction must be non-zero"),
            KnifeError::NoFaces => write!(f, "the mesh has no faces"),
            KnifeError::NotYet(x) => write!(
                f,
                "only a closed line or outline right through the mesh can be cut so far: set {x}"
            ),
            KnifeError::TooSmall => write!(
                f,
                "the cutter's outline is narrower than the snapping distance"
            ),
            KnifeError::NoOutline => {
                write!(f, "the cutter has no outline seen from this direction")
            }
            KnifeError::TooComplex => write!(
                f,
                "the line crosses the faces or itself too often (over {MAX_KNIFE_PIECES} pieces or {MAX_KNIFE_CROSSINGS} self-crossings), or has too many separate parts or loose ends in one face to join"
            ),
        }
    }
}

impl std::error::Error for KnifeError {}

/// What a cut may still cost. The counts are the same on every machine, so
/// the same cut is refused everywhere.
#[derive(Clone, Copy, Debug)]
struct Work {
    /// Elementary steps (pair tests, corners looked at).
    steps: u64,
    /// Crossings of the line with itself.
    crossings: u64,
}

impl Work {
    fn new() -> Work {
        Work {
            steps: MAX_STEPS,
            crossings: MAX_KNIFE_CROSSINGS as u64,
        }
    }
    /// Takes `n` steps, or refuses.
    fn step(&mut self, n: usize) -> Result<(), KnifeError> {
        self.steps = self
            .steps
            .checked_sub(n as u64)
            .ok_or(KnifeError::TooComplex)?;
        Ok(())
    }
    fn crossing(&mut self) -> Result<(), KnifeError> {
        self.crossings = self
            .crossings
            .checked_sub(1)
            .ok_or(KnifeError::TooComplex)?;
        Ok(())
    }
}

/// The same for faces looked at in parallel: which face hits the limit
/// depends on the threads, whether one does not.
#[derive(Default)]
struct SharedWork {
    steps: AtomicU64,
    pieces: AtomicU64,
}

impl SharedWork {
    /// Adds to the counts; false once either is over its limit.
    fn add(&self, steps: u64, pieces: u64) -> bool {
        let s = self.steps.fetch_add(steps, Relaxed).saturating_add(steps);
        let p = self.pieces.fetch_add(pieces, Relaxed) + pieces;
        s <= MAX_STEPS && p <= MAX_KNIFE_PIECES as u64
    }
    fn check(&self) -> Result<(), KnifeError> {
        self.add(0, 0).then_some(()).ok_or(KnifeError::TooComplex)
    }
}

/// The snapping distance: `given`, else from the mesh's size, and not less
/// than what its coordinates are rounded to (nearer points could change
/// places, and the line cross itself or the outline).
fn threshold(mesh: &Mesh, given: Option<Scalar>) -> Result<f64, KnifeError> {
    if given.is_some_and(|t| !(t.is_finite() && t >= 0.0)) {
        return Err(KnifeError::NotFinite);
    }
    Ok(mesh.bounding_box().map_or(0.0, |b| {
        let size = (0..3)
            .map(|k| (b.max[k] as f64 - b.min[k] as f64).powi(2))
            .sum::<f64>()
            .sqrt();
        given
            .map_or(size * 5e-6, |t| t as f64)
            .max(4.0 * rounding(&b))
    }))
}

/// The step between neighbouring f32 numbers as large as the box's farthest
/// coordinate: positions are no finer than this.
fn rounding(b: &crate::math::Aabb) -> f64 {
    let far = (b.max.iter().chain(&b.min)).fold(0.0f64, |a, x| a.max(x.abs() as f64));
    far * f32::EPSILON as f64
}

/// Why a cut of `mesh` can come out coarse, if its snapping distance (the
/// second number) is over a thousandth of its size: true for the rounding of
/// its coordinates, a step of which is an eighth of that or more (a quarter is
/// the most there is), false for the threshold given.
#[cfg(feature = "command")]
pub(crate) fn knife_is_coarse(mesh: &Mesh, given: Option<Scalar>) -> Option<(bool, f64)> {
    let thr = threshold(mesh, given).ok()?;
    let b = mesh.bounding_box()?;
    let size = (0..3).fold(0.0f64, |s, k| s.max((b.max[k] - b.min[k]) as f64));
    (thr > 1e-3 * size).then(|| (thr <= 8.0 * rounding(&b), thr))
}

fn check_points(points: &[Point3], opts: &KnifeProjectOptions) -> Result<(), KnifeError> {
    if !opts.closed {
        return Err(KnifeError::NotYet("closed"));
    }
    if points.len() < 3 || points.len() > MAX_KNIFE_POINTS {
        return Err(KnifeError::PointCount(points.len()));
    }
    if !points.iter().flatten().all(|x| x.is_finite()) {
        return Err(KnifeError::NotFinite);
    }
    Ok(())
}

/// Cuts along the closed polyline `points` projected along `opts.direction`.
pub fn knife_project(
    mesh: &mut Mesh,
    points: &[Point3],
    opts: &KnifeProjectOptions,
) -> Result<KnifeResult, KnifeError> {
    check_points(points, opts)?;
    let (view, thr) = view_of(mesh, opts)?;
    let line = project::Outline::from_points(&view, points, thr)?;
    cut_outline(mesh, &view, &line, thr)
}

/// Cuts along the outline of `cutter` (in the same space as `mesh`)
/// projected along `opts.direction`.
pub fn knife_project_mesh(
    mesh: &mut Mesh,
    cutter: &Mesh,
    opts: &KnifeProjectOptions,
) -> Result<KnifeResult, KnifeError> {
    let (view, thr) = view_of(mesh, opts)?;
    let line = project::Outline::from_mesh(&view, cutter, thr)?;
    cut_outline(mesh, &view, &line, thr)
}

fn view_of(mesh: &Mesh, opts: &KnifeProjectOptions) -> Result<(project::View, f64), KnifeError> {
    if !opts.through {
        return Err(KnifeError::NotYet("through"));
    }
    if !opts.direction.iter().all(|x| x.is_finite()) {
        return Err(KnifeError::NotFinite);
    }
    if crate::math::length(opts.direction) <= 1e-20 {
        return Err(KnifeError::ZeroDirection);
    }
    let thr = threshold(mesh, opts.threshold)?;
    Ok((project::View::new(opts.direction), thr))
}

/// The sides of a closed line, which faces it does not cut, and the edges
/// between two of those that it runs along. (Its cut and what is foretold of
/// it ask the same, so that they agree on what hangs loose.)
#[allow(clippy::type_complexity)]
fn sides_of<'a>(
    mesh: &Mesh,
    view: &'a project::View,
    line: &'a project::Outline,
    cuts: &[cells::Cut],
    thr: f64,
) -> Result<(project::Sides<'a>, Vec<bool>, Vec<EdgeId>), KnifeError> {
    // (Every cut piece leaves at most one more face to look at.)
    let faces = (mesh.num_faces() + cuts.iter().map(|c| c.bits.len()).sum::<usize>()) as u64;
    if faces.saturating_mul(line.row_len()) > 4 * MAX_STEPS {
        return Err(KnifeError::TooComplex);
    }
    let faces = project::inside_faces(mesh, view, line, thr);
    let mut whole = vec![true; mesh.f_he.len()];
    for c in cuts {
        whole[c.fan.f as usize] = false;
    }
    let between: Vec<EdgeId> = (mesh.edges())
        .filter(|e| {
            let own = |k: usize| {
                let f = mesh.he[2 * e.index() + k].face;
                (f != NONE && whole[f as usize]).then(|| faces[f as usize])?
            };
            own(0).zip(own(1)).is_some_and(|(a, b)| a != b)
        })
        .collect();
    let mut goes_on = vec![false; mesh.v_he.len()];
    for e in &between {
        for k in [0, 1] {
            goes_on[mesh.he[2 * e.index() + k].from as usize] = true;
        }
    }
    let sides = project::Sides {
        view,
        line,
        thr,
        faces,
        whole: between.is_empty(),
        goes_on,
    };
    Ok((sides, whole, between))
}

fn cut_outline(
    mesh: &mut Mesh,
    view: &project::View,
    line: &project::Outline,
    thr: f64,
) -> Result<KnifeResult, KnifeError> {
    let cuts = project::cuts(mesh, view, line, thr)?;
    let (sides, whole, between) = sides_of(mesh, view, line, &cuts, thr)?;
    let mut res = cells::apply(mesh, cuts, thr, &sides, &mut Work::new())?;
    res.cut_edges.extend(between);
    res.cut_edges.sort_unstable();
    let faces = (0..).zip(&sides.faces).zip(&whole);
    let faces = faces.filter(|((_, own), whole)| **whole && **own == Some(true));
    res.inside.extend(faces.map(|((f, _), _)| FaceId(f)));
    res.inside.sort_unstable();
    Ok(res)
}

/// How many faces [`knife_project`] (or, given a cutter,
/// [`knife_project_mesh`]) leaves. `None` if the cut is refused.
pub fn predict_knife_faces(
    mesh: &Mesh,
    points: Result<&[Point3], &Mesh>,
    opts: &KnifeProjectOptions,
) -> Option<u64> {
    let (view, thr) = view_of(mesh, opts).ok()?;
    let line = match points {
        Ok(p) => {
            check_points(p, opts).ok()?;
            project::Outline::from_points(&view, p, thr).ok()?
        }
        Err(cutter) => project::Outline::from_mesh(&view, cutter, thr).ok()?,
    };
    let pieces = project::cuts(mesh, &view, &line, thr).ok()?;
    let (sides, ..) = sides_of(mesh, &view, &line, &pieces, thr).ok()?;
    cells::count_faces(mesh, pieces, thr, &sides).ok()
}

// (By this name for the check, which the fuzz target includes.)
#[cfg(test)]
use crate as meshforge;
#[cfg(test)]
mod check;
#[cfg(test)]
mod tests;
