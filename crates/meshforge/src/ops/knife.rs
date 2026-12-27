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
//! hidden) or, with `through`, every layer of the mesh.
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
mod project;
mod surface;

use crate::handles::{EdgeId, FaceId, VertId};
use crate::math::{Point3, Scalar, Vec3};
use crate::mesh::Mesh;
use std::fmt;

/// Most points a knife line, and most segments a projected outline, may
/// have.
pub const MAX_KNIFE_POINTS: usize = 65_536;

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
    /// 5 millionths of the mesh's size.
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
    /// Pieces of the line that could not be cut (faces without area,
    /// outlines that touch themselves).
    pub skipped: usize,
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
            KnifeError::NoOutline => {
                write!(f, "the cutter has no outline seen from this direction")
            }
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

/// The snapping distance: `given`, else from the mesh's size.
fn threshold(mesh: &Mesh, given: Option<Scalar>) -> Result<f64, KnifeError> {
    match given {
        Some(t) if t.is_finite() && t >= 0.0 => Ok(t as f64),
        Some(_) => Err(KnifeError::NotFinite),
        None => Ok(mesh.bounding_box().map_or(0.0, |b| {
            (0..3)
                .map(|k| (b.max[k] as f64 - b.min[k] as f64).powi(2))
                .sum::<f64>()
                .sqrt()
                * 5e-6
        })),
    }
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
    let mut res = arrange::apply(mesh, &pieces, thr, opts.ends);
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
    Ok(cut_outline(mesh, &view, &line, opts, thr))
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
    Ok(cut_outline(mesh, &view, &line, opts, thr))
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
) -> KnifeResult {
    let hidden = (!opts.through).then(|| project::Hidden::new(mesh, view));
    let pieces = project::pieces(mesh, view, line, hidden.as_ref(), thr);
    let mut res = arrange::apply(mesh, &pieces, thr, opts.ends);
    if line.closed {
        res.inside = project::inside_faces(mesh, view, line, hidden.as_ref());
    }
    res
}

/// About how many faces a projected cut leaves (for the face budget):
/// today's plus one per edge the line crosses. `None` on bad arguments.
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
    Some(mesh.num_faces() as u64 + project::crossings(mesh, &view, &line))
}

#[cfg(test)]
mod tests;
