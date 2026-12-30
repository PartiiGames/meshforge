//! Knife: cut faces along a line over the surface, or along an outline seen
//! from a direction (Blender's Knife tool and Knife Project, written from
//! its manual).
//!
//! * [`knife_surface`]: the line runs over the surface from point to point.
//!   Between two points it follows the plane through both that stands on
//!   the surface there, face by face.
//! * [`knife_project`]: a polyline is projected along a direction, as if
//!   drawn in that view.
//! * [`knife_project_mesh`]: the outline of another mesh is projected. An
//!   open mesh gives its border, a closed one its silhouette; parts of the
//!   outline inside the outline of another part are left out.
//!
//! The projected cuts reach the front (turned towards the viewer and not
//! hidden) or, with `through`, every layer of the mesh. Whether a piece of
//! the line is hidden is judged by its middle: it is cut whole or not at
//! all, and a cut does not stop where something in front begins.
//!
//! **What a cut does.** The line may cross edges, pass through vertices, run
//! along edges, turn inside faces, cross itself and close inside one face.
//! Crossed edges are split. In each face the pieces of the line, with new
//! vertices at its corners and crossings, split the face. A piece that ends
//! inside a face cannot stay (a face has no loose edges): it is trimmed
//! back to its last crossing, or with [`KnifeEnds::Extend`] carried straight
//! on to the face's outline, or with [`KnifeEnds::Join`] joined to the outline
//! by a helper edge. A loop closed inside one face becomes a face of
//! its own, joined to the outline by two edges, since a face has no holes.
//!
//! New vertices take vertex layers, skin weights and corner layers (UVs,
//! colours) from where they lie: along the split edge, or inside the face
//! by mean value coordinates (exact for a planar UV map). Existing handles
//! stay valid.

mod arrange;
mod cells;
mod fan;
mod index;
mod poly;
mod project;
mod surface;

use crate::handles::{EdgeId, FaceId, VertId};
use crate::math::{Point3, Scalar, Vec3};
use crate::mesh::Mesh;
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

/// What happens to a line that ends inside a face.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum KnifeEnds {
    /// Cut back to where the line last met an edge or itself.
    #[default]
    Trim,
    /// Carried straight on to the face's outline.
    Extend,
    /// Kept, and joined to the face's outline by a helper edge.
    Join,
}

/// Options of [`knife_surface`].
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct KnifeOptions {
    /// Join the last point back to the first.
    pub closed: bool,
    /// Ends inside a face.
    pub ends: KnifeEnds,
    /// Vertices and edges closer to the line than this are on it. `None`:
    /// 5 millionths of the mesh's size. Never less than four steps of the
    /// coordinates, which are coarser far from the origin.
    pub threshold: Option<Scalar>,
}

/// Options of [`knife_project`] and [`knife_project_mesh`].
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct KnifeProjectOptions {
    /// The viewing direction (non-zero).
    pub direction: Vec3,
    /// Cut every layer, not just the visible one.
    pub through: bool,
    /// Join the last point back to the first ([`knife_project`]).
    pub closed: bool,
    /// Ends inside a face.
    pub ends: KnifeEnds,
    /// As in [`KnifeOptions::threshold`].
    pub threshold: Option<Scalar>,
}

impl Default for KnifeProjectOptions {
    fn default() -> Self {
        KnifeProjectOptions {
            direction: [0.0, 0.0, -1.0],
            through: false,
            closed: false,
            ends: KnifeEnds::Trim,
            threshold: None,
        }
    }
}

/// What a knife cut did.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct KnifeResult {
    /// New vertices.
    pub new_vertices: Vec<VertId>,
    /// Edges along the line (new ones and existing ones it runs along).
    pub cut_edges: Vec<EdgeId>,
    /// Faces inside a closed line, ascending.
    pub inside: Vec<FaceId>,
    /// Faces that were split.
    pub split_faces: usize,
    /// Loose parts of the line trimmed.
    pub trimmed: usize,
    /// Of loose parts those the line takes an even number of times, there and
    /// back. They hang on the rest by one end, so they part nothing; they are
    /// not in `trimmed`.
    pub doubled: usize,
    /// For measuring: loose ends of up to eight thresholds taken away as
    /// stubs, from a point of the line and from elsewhere; those of them
    /// longer than one; the longest in thousandths of the threshold.
    #[doc(hidden)]
    pub stubs: [[usize; 2]; 3],
    /// Pieces of the line left out: in faces without area or no wider than
    /// a few snapping distances, or whose outline touches itself. The mesh
    /// is valid without them.
    pub skipped: usize,
    /// Parts narrower than the snapping distance: slivers where the line
    /// crosses itself or an edge at a narrow angle.
    pub narrow: usize,
}

/// Why a knife refused (the mesh is unchanged).
#[derive(Clone, Debug, PartialEq)]
pub enum KnifeError {
    /// Fewer than 2 points (3 if closed) or more than [`MAX_KNIFE_POINTS`].
    PointCount(usize),
    /// A number is not finite, or the threshold is negative.
    NotFinite,
    /// The direction has zero length.
    ZeroDirection,
    /// The mesh has no faces.
    NoFaces,
    /// Over the surface, the way from this point to the next runs into an
    /// open border or a fold.
    OffSurface(usize),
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
                "a knife line needs 2 to {MAX_KNIFE_POINTS} points (3 if closed), got {n}"
            ),
            KnifeError::NotFinite => write!(f, "numbers must be finite and threshold >= 0"),
            KnifeError::ZeroDirection => write!(f, "the direction must be non-zero"),
            KnifeError::NoFaces => write!(f, "the mesh has no faces"),
            KnifeError::OffSurface(i) => write!(
                f,
                "the way over the surface from point {i} to the next runs into an open border or a fold"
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

/// Where a piece of the line ends on or in a face.
#[derive(Clone, Copy, Debug)]
enum End {
    Vert(u32),
    /// Fraction along half-edge `2 * e`.
    Edge {
        e: u32,
        t: f64,
    },
    /// Inside the face; the same `key` in one face is one point.
    Inside {
        key: u32,
        pos: [f64; 3],
    },
}

/// A straight piece of the line within one face.
#[derive(Clone, Copy, Debug)]
struct Piece {
    face: u32,
    a: End,
    b: End,
    /// It runs along the face's outline: nothing to cut.
    along: bool,
}

/// Whether the straight way from `a` to `b` is part of one of the edges
/// `hs`: both ends are on it. (A short way near an edge is not enough: it
/// may lead from inside the face to the edge.)
fn along_edge(mesh: &Mesh, hs: &[u32], a: End, b: End) -> bool {
    let on = |h: u32, x: End| match x {
        End::Vert(v) => mesh.he[h as usize].from == v || mesh.he[h as usize ^ 1].from == v,
        End::Edge { e, .. } => e == h >> 1,
        End::Inside { .. } => false,
    };
    hs.iter().any(|&h| on(h, a) && on(h, b))
}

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

/// Why a cut of `mesh` can come out coarse, if its snapping distance is over
/// a thousandth of its size: true for the rounding of its coordinates, false
/// for the threshold given.
#[cfg(feature = "command")]
pub(crate) fn knife_is_coarse(mesh: &Mesh, given: Option<Scalar>) -> Option<bool> {
    let thr = threshold(mesh, given).ok()?;
    let b = mesh.bounding_box()?;
    let size = (0..3).fold(0.0f64, |s, k| s.max((b.max[k] - b.min[k]) as f64));
    (thr > 1e-3 * size).then(|| thr <= 4.0 * rounding(&b))
}

fn check_points(points: &[Point3], closed: bool) -> Result<(), KnifeError> {
    let need = if closed { 3 } else { 2 };
    if points.len() < need || points.len() > MAX_KNIFE_POINTS {
        return Err(KnifeError::PointCount(points.len()));
    }
    if !points.iter().flatten().all(|x| x.is_finite()) {
        return Err(KnifeError::NotFinite);
    }
    Ok(())
}

/// Cuts along the line through `points` over the surface (each is moved to
/// the nearest surface point first).
pub fn knife_surface(
    mesh: &mut Mesh,
    points: &[Point3],
    opts: &KnifeOptions,
) -> Result<KnifeResult, KnifeError> {
    check_points(points, opts.closed)?;
    let thr = threshold(mesh, opts.threshold)?;
    if mesh.num_faces() == 0 {
        return Err(KnifeError::NoFaces);
    }
    let pieces = surface::pieces(mesh, points, opts.closed, thr)?;
    let mut res = arrange::apply(mesh, &pieces, thr, opts.ends)?;
    if opts.closed {
        res.inside = surface::smaller_side(mesh, &res.cut_edges);
    }
    Ok(res)
}

/// Cuts along the polyline `points` projected along `opts.direction`.
pub fn knife_project(
    mesh: &mut Mesh,
    points: &[Point3],
    opts: &KnifeProjectOptions,
) -> Result<KnifeResult, KnifeError> {
    check_points(points, opts.closed)?;
    let (view, thr) = view_of(mesh, opts)?;
    let line = project::Outline::from_points(&view, points, opts.closed, thr);
    cut_outline(mesh, &view, &line, opts, thr)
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
    cut_outline(mesh, &view, &line, opts, thr)
}

fn view_of(mesh: &Mesh, opts: &KnifeProjectOptions) -> Result<(project::View, f64), KnifeError> {
    if !opts.direction.iter().all(|x| x.is_finite()) {
        return Err(KnifeError::NotFinite);
    }
    if crate::math::length(opts.direction) <= 1e-20 {
        return Err(KnifeError::ZeroDirection);
    }
    let thr = threshold(mesh, opts.threshold)?;
    Ok((project::View::new(opts.direction), thr))
}

fn cut_outline(
    mesh: &mut Mesh,
    view: &project::View,
    line: &project::Outline,
    opts: &KnifeProjectOptions,
    thr: f64,
) -> Result<KnifeResult, KnifeError> {
    let hidden = (!opts.through).then(|| project::Hidden::new(mesh, view));
    let cuts = project::cuts(mesh, view, line, hidden.as_ref(), thr)?;
    if line.closed {
        // (Every cut piece leaves at most one more face to look at.)
        let faces = (mesh.num_faces() + cuts.iter().map(|c| c.bits.len()).sum::<usize>()) as u64;
        if faces.saturating_mul(line.row_len()) > 4 * MAX_STEPS {
            return Err(KnifeError::TooComplex);
        }
    }
    let mut res = cells::apply(mesh, cuts, thr, opts.ends, &mut Work::new())?;
    if line.closed {
        res.inside = project::inside_faces(mesh, view, line, hidden.as_ref());
    }
    Ok(res)
}

/// At most how many faces [`knife_project`] (or, given a cutter,
/// [`knife_project_mesh`]) leaves. `None` if the cut is refused.
pub fn predict_knife_faces(
    mesh: &Mesh,
    points: Result<&[Point3], &Mesh>,
    opts: &KnifeProjectOptions,
) -> Option<u64> {
    let (view, thr) = view_of(mesh, opts).ok()?;
    let line = match points {
        Ok(p) => {
            check_points(p, opts.closed).ok()?;
            project::Outline::from_points(&view, p, opts.closed, thr)
        }
        Err(cutter) => project::Outline::from_mesh(&view, cutter, thr).ok()?,
    };
    let hidden = (!opts.through).then(|| project::Hidden::new(mesh, &view));
    let pieces = project::cuts(mesh, &view, &line, hidden.as_ref(), thr).ok()?;
    cells::count_faces(mesh, pieces, thr, opts.ends).ok()
}

/// At most how many faces [`knife_surface`] leaves. `None` if the cut is
/// refused.
pub fn predict_knife_surface_faces(
    mesh: &Mesh,
    points: &[Point3],
    opts: &KnifeOptions,
) -> Option<u64> {
    check_points(points, opts.closed).ok()?;
    let thr = threshold(mesh, opts.threshold).ok()?;
    if mesh.num_faces() == 0 {
        return None;
    }
    let pieces = surface::pieces(mesh, points, opts.closed, thr).ok()?;
    arrange::count_faces(mesh, pieces, thr, opts.ends).ok()
}

// (By this name for the check, which the fuzz target includes.)
#[cfg(test)]
use crate as meshforge;
#[cfg(test)]
mod check;
#[cfg(test)]
mod tests;
