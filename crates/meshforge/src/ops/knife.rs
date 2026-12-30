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
//! the line is hidden is judged by its middle (of a closed line by whether at
//! least half its length is in sight): it is cut whole or not at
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
//! from the corners of the triangle they lie in. Existing handles stay
//! valid.
//!
//! **How.** A face is cut as its triangles. In each the line is straight
//! pieces between whole points (`fan`), whose crossings are worked out
//! exactly (`cross`); the cells they leave are joined again wherever the line
//! does not run (`cells`). So no piece of the line is ever left out, and the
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
mod surface;

use cells::Stop;
use fan::{pos64, vlen, vlerp, vsub};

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

/// How far a cut over the surface may be from the line drawn, in snapping
/// distances (why, step by step: `Drawn::new` in the check).
const MARGIN: f64 = 5.72;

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
    /// end, so they part nothing, and are left out whatever `ends` says; they
    /// are not in `trimmed`. (A closed line right through the mesh leaves
    /// none, and no shorter ones either.)
    pub doubled: usize,
    /// Parts narrower than the snapping distance: slivers where the line
    /// crosses itself at a narrow angle or passes close to a corner or edge.
    pub narrow: usize,
    /// Places where the knife could not tell where the line goes on, and may
    /// have left a piece of it out or let it end somewhere else: of an open
    /// line where only faces seen edge-on join its pieces, and in more ways
    /// than one; of a closed one a part of a face that is on both sides.
    pub unsure: usize,
    /// Steps of a line over the surface between two places that face opposite
    /// ways, as the top and the bottom of a box: nothing drawn says on which
    /// side to go round, and the shorter of two ways was taken. A point in
    /// between says it.
    pub either: usize,
    /// How far at most the surface of a cut face moved: a face whose corners
    /// are not in a plane is drawn as triangles, and its parts as others.
    /// Looked up only where it can be over a hundredth of the mesh's size,
    /// else 0. Triangulate such faces first to keep their surface.
    pub moved: Scalar,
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
    /// Over the surface, the closed line has less on one side of it than its
    /// length times 5.72 snapping distances: it runs there and back, is all at
    /// one place, or follows the mesh's border.
    NothingInside,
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
            KnifeError::NothingInside => write!(
                f,
                "the closed line has next to nothing on one side (it runs there and back, is all at one place or follows the border)"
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
    let (cuts, either) = surface::cuts(mesh, points, opts.closed, thr)?;
    let work = &mut Work::new();
    let plan = cells::Plan::new(mesh, cuts, thr, opts.ends, over(opts.closed), work)?;
    // A closed line that encloses less than its length times what a cut may
    // be off by cuts nothing out: there and back, or all at one place. (So a
    // slot three times as wide as that is cut from twice its width on.)
    let least = MARGIN * thr;
    // The smaller side of the line, and how long the line is.
    let sides = |m: &Mesh, odd: &[EdgeId], res: &mut KnifeResult| {
        res.inside = surface::smaller_side(m, odd);
        let long = (odd.iter())
            .map(|e| [0, 1].map(|k| pos64(m, m.he[2 * e.index() + k].from)))
            .map(|[a, b]| vlen(vsub(b, a)));
        let area = res.inside.iter().map(|&f| m.face_area(f) as f64);
        let found: (f64, f64) = (area.sum(), long.sum());
        #[cfg(test)]
        check::AREA.set([found.0, least * found.1]);
        found
    };
    let (area, long) = plan.encloses();
    let mut res = if !opts.closed || area >= least * long && area > 0.0 {
        let (mut res, odd) = plan.cut(mesh);
        if opts.closed {
            sides(mesh, &odd, &mut res);
        }
        res
    } else {
        // Seldom: also a line along edges, round whole faces. Tried on a copy,
        // where both sides are known.
        let mut copy = mesh.clone();
        let (mut res, odd) = plan.cut(&mut copy);
        let (area, long) = sides(&copy, &odd, &mut res);
        // (No smaller side: round a handle, with the same place on both.)
        if odd.is_empty() || !res.inside.is_empty() && area < least * long {
            return Err(KnifeError::NothingInside);
        }
        *mesh = copy;
        res
    };
    res.either = either;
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
    let line = project::Outline::from_points(&view, points, opts.closed, thr)?;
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

/// Where a line over the surface may stop.
fn over(closed: bool) -> &'static Stop<'static> {
    match closed {
        true => &Stop::Shut,
        false => &Stop::Open,
    }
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

/// The sides of a closed line, which faces it does not cut, and the edges
/// between two of those that it runs along. (Its cut and what is foretold of
/// it ask the same, so that they agree on what hangs loose.)
#[allow(clippy::type_complexity)]
fn sides_of<'a>(
    mesh: &Mesh,
    view: &'a project::View,
    line: &'a project::Outline,
    hidden: Option<&'a project::Hidden>,
    cuts: &[cells::Cut],
    thr: f64,
) -> Result<(project::Sides<'a>, Vec<bool>, Vec<EdgeId>), KnifeError> {
    // (Every cut piece leaves at most one more face to look at.)
    let faces = (mesh.num_faces() + cuts.iter().map(|c| c.bits.len()).sum::<usize>()) as u64;
    if faces.saturating_mul(line.row_len()) > 4 * MAX_STEPS {
        return Err(KnifeError::TooComplex);
    }
    let faces = project::inside_faces(mesh, view, line, hidden.is_some(), thr);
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
            let [a, b] = [0, 1].map(|k| pos64(mesh, mesh.he[2 * e.index() + k].from));
            own(0).zip(own(1)).is_some_and(|(a, b)| a != b)
                && hidden.is_none_or(|h| !h.hides(vlerp(a, b, 0.5)))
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
        hidden,
        whole: between.is_empty() && hidden.is_none(),
        goes_on,
    };
    Ok((sides, whole, between))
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
    if !line.closed {
        let work = &mut Work::new();
        return Ok(cells::apply(mesh, cuts, thr, opts.ends, &Stop::Border, work)?.0);
    }
    let hidden = hidden.as_ref();
    let (sides, whole, between) = sides_of(mesh, view, line, hidden, &cuts, thr)?;
    let stop = Stop::Sides(&sides);
    let mut res = cells::apply(mesh, cuts, thr, opts.ends, &stop, &mut Work::new())?.0;
    res.cut_edges.extend(between);
    res.cut_edges.sort_unstable();
    let faces = (0..).zip(&sides.faces).zip(&whole);
    let faces = faces.filter(|((_, own), whole)| **whole && **own == Some(true));
    res.inside.extend(faces.map(|((f, _), _)| FaceId(f)));
    if let Some(h) = hidden {
        res.inside = project::in_sight(mesh, view, line, h, &res.inside, thr);
    }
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
            check_points(p, opts.closed).ok()?;
            project::Outline::from_points(&view, p, opts.closed, thr).ok()?
        }
        Err(cutter) => project::Outline::from_mesh(&view, cutter, thr).ok()?,
    };
    let hidden = (!opts.through).then(|| project::Hidden::new(mesh, &view));
    let pieces = project::cuts(mesh, &view, &line, hidden.as_ref(), thr).ok()?;
    if !line.closed {
        return cells::count_faces(mesh, pieces, thr, opts.ends, &Stop::Border).ok();
    }
    let sides = sides_of(mesh, &view, &line, hidden.as_ref(), &pieces, thr);
    let (sides, ..) = sides.ok()?;
    let stop = Stop::Sides(&sides);
    cells::count_faces(mesh, pieces, thr, opts.ends, &stop).ok()
}

/// How many faces [`knife_surface`] leaves. `None` if the cut is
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
    let (cuts, _) = surface::cuts(mesh, points, opts.closed, thr).ok()?;
    cells::count_faces(mesh, cuts, thr, opts.ends, over(opts.closed)).ok()
}

// (By this name for the check, which the fuzz target includes.)
#[cfg(test)]
use crate as meshforge;
#[cfg(test)]
mod check;
#[cfg(test)]
mod tests;
