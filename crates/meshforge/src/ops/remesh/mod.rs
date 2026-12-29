//! Voxel remesh: rebuilds a mesh as an even grid of quads over the same
//! volume, whatever its topology was.
//!
//! # Method
//! 1. **Close** the source on an integer lattice (1/65536 voxel): unwelded
//!    seams cancel, open borders get a fan to their centre.
//!    The grid is fitted to the bounding box, so that its sides fall just
//!    outside a layer of nodes: box-shaped parts keep sharp edges there, a
//!    symmetric mesh gets a symmetric result, and moving the mesh changes
//!    nothing. That changes the voxel size along each axis by up to half a
//!    voxel over the whole length.
//! 2. **Cross** every grid line with the triangles, exactly.
//! 3. A grid node is **inside** where the source's winding number is not
//!    zero, so overlapping and self-intersecting parts become their union
//!    and a part inside out still counts as solid. Single-node bumps and
//!    pits on thick parts are evened out (`even.rs`): noise as fine as the
//!    grid would only add steps.
//! 4. The **dual surface** (Gibson 1998, "Constrained elastic surface
//!    nets"; Nielson 2004, "Dual marching cubes"): a vertex per surface
//!    patch per cell, at the mean of the patch's crossings, and a quad per
//!    crossed grid edge. Ambiguous cells are resolved so that the result is
//!    always a closed 2-manifold with consistent winding.
//! 5. Optionally **project** the vertices onto the source and simplify flat
//!    areas (**adaptivity**, with [`decimate`](super::decimate())).
//!
//! # What comes out
//! | input | output |
//! |---|---|
//! | closed | closed, manifold |
//! | open | closed: each hole is spanned by a fan to its centre (reported) |
//! | a sheet with no volume (a plane, a card) | [`VoxelRemeshError::Empty`]: give it thickness first (solidify) |
//! | overlapping or self-intersecting parts | their union, inner walls gone |
//! | a cavity (an inner shell facing inwards) | the cavity is kept |
//!
//! Details thinner than a voxel can break up or vanish: at least one grid
//! node must fall inside.
//!
//! # Layers
//! Vertex layers and skin weights are interpolated from the nearest source
//! triangle; corner layers other than UVs, normals and tangents (vertex
//! colours) likewise; face layers (materials, tags) come from the triangle
//! under each quad. UVs, stored normals, tangents, seams and sharp edges do
//! not survive (they belong to the old topology).
//!
//! # Cost
//! Memory follows the input and the output (at most [`BYTES_PER_FACE`] per
//! face, and the layers it carries) plus one counter per grid line, never
//! the grid's volume. It is estimated and checked twice: from the source's
//! size before the grid is crossed, and from the counted faces before they
//! are built.

pub(super) mod carry;
mod cells;
mod even;
mod par;
mod rays;
mod soup;

use super::util::collect;
use crate::mesh::NONE;
use crate::Mesh;
use rays::{Rays, NO_TRI};
use soup::Soup;
use std::fmt;

/// Lattice steps per voxel.
const FRAC_BITS: u32 = 16;
const FRAC: i64 = 1 << FRAC_BITS;

/// Most grid nodes along one axis.
pub const MAX_DIM: usize = 1 << 14;
// Lattice positions along an axis are `i32`.
const _: () = assert!(MAX_DIM as i64 * FRAC <= i32::MAX as i64);

/// Peak working memory per output face without layers, at most. This and the
/// numbers in `grid_memory` and `face_memory` are measured in `tests/remesh_alloc.rs`.
pub const BYTES_PER_FACE: u64 = 200;

/// The default memory budget: 1 GiB.
pub const DEFAULT_MEMORY: u64 = 1 << 30;

/// Grid nodes along x, y and z.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Dims([usize; 3]);

/// Options for [`voxel_remesh`].
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct VoxelRemeshOptions {
    /// Edge length of a voxel (> 0), about the edge length of the quads.
    pub voxel_size: f32,
    /// Simplify where detail is not needed, 0..=1: triangles replace the
    /// quads, straying at most about this share of a voxel from them.
    /// 0 (default) keeps the even quads. A part only a few voxels across
    /// can shrink to a few triangles. Needs the `decimate` feature.
    pub adaptivity: f32,
    /// Move the vertices onto the source surface (nearest point, at most
    /// 1.5 voxels away; default false). Needs one of the `weights`,
    /// `command`, `cloth`, `boolean`, `decimate` or `bake` features.
    pub project: bool,
    /// Refuse to make more faces than this (before simplifying).
    pub max_faces: Option<usize>,
    /// Refuse to use more working memory than this, in bytes.
    pub max_memory: u64,
}

impl VoxelRemeshOptions {
    /// Even quads of `voxel_size`, not projected, within
    /// [`DEFAULT_MEMORY`].
    pub fn new(voxel_size: f32) -> Self {
        VoxelRemeshOptions {
            voxel_size,
            adaptivity: 0.0,
            project: false,
            max_faces: None,
            max_memory: DEFAULT_MEMORY,
        }
    }
}

/// Why [`voxel_remesh`] refused. The mesh is unchanged.
#[derive(Clone, Debug, PartialEq)]
pub enum VoxelRemeshError {
    /// `voxel_size` is not a finite number > 0.
    BadVoxelSize(f32),
    /// `adaptivity` is outside 0..=1.
    BadAdaptivity(f32),
    /// The mesh has no faces.
    NoFaces,
    /// The grid has more than [`MAX_DIM`] nodes along an axis.
    TooFine {
        /// Voxels along the longest axis.
        voxels: f64,
        /// The smallest voxel size that fits.
        min_voxel_size: f32,
    },
    /// About `faces` faces would pass `max_faces`.
    TooManyFaces {
        /// Estimated faces.
        faces: u64,
        /// The limit.
        limit: usize,
        /// A voxel size that fits.
        voxel_size: f32,
    },
    /// The work would need more than `max_memory`.
    TooMuchMemory {
        /// Estimated bytes.
        bytes: u64,
        /// The limit.
        limit: u64,
        /// A voxel size that fits.
        voxel_size: f32,
    },
    /// No grid node is inside: a flat sheet, or thinner than a voxel.
    Empty {
        /// Border loops the mesh has.
        open_loops: usize,
    },
    /// An option needs a cargo feature this build does not have.
    Unsupported {
        /// The option.
        option: &'static str,
        /// The feature.
        feature: &'static str,
    },
    /// Rebuilding failed (a bug).
    Internal(String),
}

impl VoxelRemeshError {
    /// The option at fault.
    pub fn field(&self) -> Option<&'static str> {
        match self {
            VoxelRemeshError::BadVoxelSize(_)
            | VoxelRemeshError::TooFine { .. }
            | VoxelRemeshError::TooManyFaces { .. }
            | VoxelRemeshError::TooMuchMemory { .. }
            | VoxelRemeshError::Empty { .. } => Some("voxel_size"),
            VoxelRemeshError::BadAdaptivity(_) => Some("adaptivity"),
            VoxelRemeshError::Unsupported { option, .. } => Some(option),
            _ => None,
        }
    }
}

impl fmt::Display for VoxelRemeshError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            VoxelRemeshError::BadVoxelSize(v) => write!(f, "voxel size {v} must be a finite number > 0"),
            VoxelRemeshError::BadAdaptivity(a) => write!(f, "adaptivity {a} must be in 0..=1"),
            VoxelRemeshError::NoFaces => write!(f, "the mesh has no faces to remesh"),
            VoxelRemeshError::TooFine {
                voxels,
                min_voxel_size,
            } => write!(
                f,
                "the grid would be {voxels:.0} voxels long, over {MAX_DIM}; use a voxel size of at least {min_voxel_size}"
            ),
            VoxelRemeshError::TooManyFaces {
                faces,
                limit,
                voxel_size,
            } => write!(
                f,
                "it would make about {faces} faces, over the limit {limit}; use a voxel size of at least {voxel_size}"
            ),
            VoxelRemeshError::TooMuchMemory {
                bytes,
                limit,
                voxel_size,
            } => write!(
                f,
                "it would need about {} MiB, over the limit {} MiB; use a voxel size of at least {voxel_size}",
                bytes >> 20,
                limit >> 20
            ),
            VoxelRemeshError::Empty { open_loops: 0 } => write!(
                f,
                "no grid point lies inside the mesh: every part is thinner than a voxel; use a smaller voxel size"
            ),
            VoxelRemeshError::Empty { open_loops } => write!(
                f,
                "no grid point lies inside the mesh: it is open ({open_loops} border loops) and encloses no volume at this voxel size; give it thickness first (solidify), or use a smaller voxel size"
            ),
            VoxelRemeshError::Unsupported { option, feature } => {
                write!(f, "{option} needs meshforge's `{feature}` feature")
            }
            VoxelRemeshError::Internal(e) => write!(f, "voxel remesh failed: {e}"),
        }
    }
}

impl std::error::Error for VoxelRemeshError {}

/// What [`voxel_remesh`] did.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct VoxelRemeshReport {
    /// Border loops of the source that were closed.
    pub closed_loops: usize,
    /// Quads of the even grid surface (before simplifying).
    pub grid_faces: usize,
    /// UV layers dropped.
    pub dropped_uvs: usize,
}

/// About how many faces a remesh of `mesh` at `voxel_size` makes: the
/// surface's projections along x, y and z, in voxels. Exact for a box and a
/// little high for round shapes; walls inside overlapping parts count too,
/// holes do not.
pub fn predict_voxel_faces(mesh: &Mesh, voxel_size: f32) -> u64 {
    let v = voxel_size as f64;
    let Some(b) = mesh.bounding_box() else {
        return 0;
    };
    if !(v > 0.0 && v.is_finite()) {
        return 0;
    }
    let mut s = [0f64; 3];
    for f in mesh.faces() {
        let n = mesh.face_newell(f);
        for a in 0..3 {
            s[a] += 0.5 * n[a].abs() as f64;
        }
    }
    // Saturating for absurd sizes; NaN areas give 0.
    faces_at(s, b.size().map(f64::from), v).round() as u64
}

/// Faces of a surface with projected areas `s` in a box of `size`, at voxel
/// size `v`.
fn faces_at(s: [f64; 3], size: [f64; 3], v: f64) -> f64 {
    // Node layers per length along each axis.
    let per = size.map(|l| {
        if l > 0.0 {
            (soup::fit(l, v).0 as f64 + 1.0) / l
        } else {
            0.0
        }
    });
    s[0] * per[1] * per[2] + s[1] * per[0] * per[2] + s[2] * per[0] * per[1]
}

/// A voxel size at which `s`, which has `faces` faces at `v`, has at most
/// `limit`.
fn size_for(s: &Soup, v: f64, faces: f64, limit: f64) -> f32 {
    let at = |v: f64| faces_at(s.areas(), s.size, v);
    let scale = faces / at(v).max(1.0);
    let mut x = round_up(v, (faces / limit).sqrt());
    for _ in 0..64 {
        if at(x as f64) * scale <= limit {
            break;
        }
        x = round_up(x as f64, 1.02);
    }
    x
}

/// A voxel size `grow` times `v`, rounded up to two digits.
fn round_up(v: f64, grow: f64) -> f32 {
    let x = v * grow * 1.01;
    if !(x > 1e-30 && x < f64::from(f32::MAX)) {
        return x as f32;
    }
    let mut p = 1.0f64;
    while p <= x / 100.0 {
        p *= 10.0;
    }
    while p > x / 10.0 && p > 1e-30 {
        p /= 10.0;
    }
    ((x / p).ceil() * p) as f32
}

/// Remeshes `mesh` on a grid of `opts.voxel_size`: closed, manifold, evenly
/// sized quads (see the module docs). Every id is new.
pub fn voxel_remesh(
    mesh: &Mesh,
    opts: &VoxelRemeshOptions,
) -> Result<(Mesh, VoxelRemeshReport), VoxelRemeshError> {
    let v = opts.voxel_size;
    if !(v.is_finite() && v > 0.0) {
        return Err(VoxelRemeshError::BadVoxelSize(v));
    }
    if !(0.0..=1.0).contains(&opts.adaptivity) {
        return Err(VoxelRemeshError::BadAdaptivity(opts.adaptivity));
    }
    if opts.adaptivity > 0.0 && !cfg!(feature = "decimate") {
        return Err(VoxelRemeshError::Unsupported {
            option: "adaptivity",
            feature: "decimate",
        });
    }
    if opts.project && !HAS_BVH {
        return Err(VoxelRemeshError::Unsupported {
            option: "project",
            feature: "command",
        });
    }
    if mesh.num_faces() == 0 {
        return Err(VoxelRemeshError::NoFaces);
    }
    let s = Soup::new(mesh, v).map_err(|voxels| VoxelRemeshError::TooFine {
        voxels,
        min_voxel_size: round_up(v as f64, voxels / (MAX_DIM - 8) as f64),
    })?;
    check_faces(&s, opts)?;
    let crossings: u64 = (0..3).map(|axis| Rays::count(&s, axis)).sum();
    check_memory(grid_memory(&s, crossings as f64, opts), opts)?;
    let rays = par::map(3, |axis| Rays::cast(&s, axis));
    let [rx, ry, rz] = &rays[..] else {
        unreachable!("one per axis")
    };
    let cells = cells::Cells::find(&s, rz);
    let nq = cells.quads();
    if nq == 0 {
        return Err(VoxelRemeshError::Empty {
            open_loops: s.loops,
        });
    }
    if let Some(limit) = opts.max_faces {
        if nq > limit {
            return Err(VoxelRemeshError::TooManyFaces {
                faces: nq as u64,
                limit,
                voxel_size: size_for(&s, v as f64, nq as f64, limit as f64),
            });
        }
    }
    // The faces are counted now: walls inside other parts are gone.
    debug_assert_eq!(crossings, (rx.len() + ry.len() + rz.len()) as u64);
    check_memory(
        nq as f64 * face_memory(mesh, opts) + grid_memory(&s, crossings as f64, opts),
        opts,
    )?;
    let mut surf = cells.surface(&s, [rx, ry, rz]);
    drop((cells, rays));
    let mut bary = if opts.project {
        project(&s, mesh, &mut surf)
    } else {
        Vec::new()
    };
    if bary.is_empty() && carry::needed(mesh) {
        let (pos, tri) = (&surf.pos, &surf.vert_tri);
        bary = collect(pos.len(), |i| {
            if tri[i] == NO_TRI {
                [1.0, 0.0, 0.0]
            } else {
                nearest_bary(pos[i], tri_points(&s, mesh, tri[i]))
            }
        });
    }
    let mut out = Mesh::from_closed_quads(
        std::mem::take(&mut surf.pos),
        std::mem::take(&mut surf.quads),
        std::mem::take(&mut surf.pair),
    )
    .map_err(|e| VoxelRemeshError::Internal(e.to_string()))?;
    carry_layers(mesh, &s, &surf, &bary, &mut out);
    let report = VoxelRemeshReport {
        closed_loops: s.loops,
        grid_faces: nq,
        dropped_uvs: carry::uv_layers(mesh),
    };
    drop(s);
    if opts.adaptivity > 0.0 {
        simplify(&mut out, opts)?;
        // Triangles now: up to two per quad.
        if let Some(limit) = opts.max_faces.filter(|&l| out.num_faces() > l) {
            let faces = out.num_faces();
            return Err(VoxelRemeshError::TooManyFaces {
                faces: faces as u64,
                limit,
                voxel_size: round_up(v as f64, (faces as f64 / limit as f64).sqrt()),
            });
        }
    }
    Ok((out, report))
}

/// Working memory of the grid stage for `crossings` of the surface with grid
/// lines, in bytes, at most.
fn grid_memory(s: &Soup, crossings: f64, opts: &VoxelRemeshOptions) -> f64 {
    let d = s.dims.0.map(|x| x as f64);
    let lines = 12.0 * d[0] * d[1] + 8.0 * (d[1] * d[2] + d[0] * d[2]);
    // Bit slices of the grid across x: 23 for each of the eight
    // blocks at once (`par::AT_ONCE`).
    let slices = 184.0 * d[1] * (d[2] / 8.0 + 24.0);
    // The source's triangles, and a tree over them.
    let source = s.tris.len() as f64 * if opts.project { 200.0 } else { 80.0 };
    32.0 * crossings + lines + slices + source
}

/// Working memory per face of the result, in bytes, at most.
fn face_memory(m: &Mesh, opts: &VoxelRemeshOptions) -> f64 {
    // A vertex per face: values blended there, copied to the corners.
    let blend = opts.project || carry::needed(m);
    (BYTES_PER_FACE as usize
        + if blend { 40 } else { 0 }
        + carry::bytes_per_face(m)
        + if opts.adaptivity > 0.0 { 1100 } else { 0 }) as f64
}

fn check_memory(bytes: f64, opts: &VoxelRemeshOptions) -> Result<(), VoxelRemeshError> {
    // Crossings are counted in `u32`.
    let limit = opts.max_memory.min(32 << 32);
    if bytes > limit as f64 {
        return Err(VoxelRemeshError::TooMuchMemory {
            bytes: bytes as u64,
            limit,
            voxel_size: round_up(opts.voxel_size as f64, (bytes / limit as f64).sqrt()),
        });
    }
    Ok(())
}

/// Checks the estimated face count against the limit, before anything is
/// cast.
fn check_faces(s: &Soup, opts: &VoxelRemeshOptions) -> Result<(), VoxelRemeshError> {
    let v = opts.voxel_size as f64;
    let faces = faces_at(s.areas(), s.size, v);
    if let Some(limit) = opts.max_faces {
        // The estimate counts walls that vanish; the real count is checked
        // again before the faces are made, so allow some slack here.
        if faces > 1.5 * limit as f64 + 4096.0 {
            return Err(VoxelRemeshError::TooManyFaces {
                faces: faces as u64,
                limit,
                voxel_size: size_for(s, v, faces, limit as f64),
            });
        }
    }
    Ok(())
}

/// The corners of source triangle `t` in model space.
fn tri_points(s: &Soup, m: &Mesh, t: u32) -> [[f32; 3]; 3] {
    s.tris[t as usize].map(|v| {
        let v = v as usize;
        if v < m.pos.len() {
            m.pos[v]
        } else {
            s.point(s.q[v].map(|x| x as f64))
        }
    })
}

/// Barycentric coordinates of the point of triangle `t` closest to `p`
/// (Ericson, "Real-Time Collision Detection", 5.1.5).
fn nearest_bary(p: [f32; 3], t: [[f32; 3]; 3]) -> [f32; 3] {
    let [a, b, c] = t.map(|x| x.map(|c| c as f64));
    let p = p.map(|c| c as f64);
    let sub = |a: [f64; 3], b: [f64; 3]| [a[0] - b[0], a[1] - b[1], a[2] - b[2]];
    let dot = |a: [f64; 3], b: [f64; 3]| a[0] * b[0] + a[1] * b[1] + a[2] * b[2];
    let (ab, ac, ap) = (sub(b, a), sub(c, a), sub(p, a));
    let (d1, d2) = (dot(ab, ap), dot(ac, ap));
    if d1 <= 0.0 && d2 <= 0.0 {
        return [1.0, 0.0, 0.0];
    }
    let bp = sub(p, b);
    let (d3, d4) = (dot(ab, bp), dot(ac, bp));
    if d3 >= 0.0 && d4 <= d3 {
        return [0.0, 1.0, 0.0];
    }
    let vc = d1 * d4 - d3 * d2;
    if vc <= 0.0 && d1 >= 0.0 && d3 <= 0.0 {
        let v = d1 / (d1 - d3);
        return [(1.0 - v) as f32, v as f32, 0.0];
    }
    let cp = sub(p, c);
    let (d5, d6) = (dot(ab, cp), dot(ac, cp));
    if d6 >= 0.0 && d5 <= d6 {
        return [0.0, 0.0, 1.0];
    }
    let vb = d5 * d2 - d1 * d6;
    if vb <= 0.0 && d2 >= 0.0 && d6 <= 0.0 {
        let w = d2 / (d2 - d6);
        return [(1.0 - w) as f32, 0.0, w as f32];
    }
    let va = d3 * d6 - d5 * d4;
    if va <= 0.0 && d4 - d3 >= 0.0 && d5 - d6 >= 0.0 {
        let w = (d4 - d3) / ((d4 - d3) + (d5 - d6));
        return [0.0, (1.0 - w) as f32, w as f32];
    }
    let d = 1.0 / (va + vb + vc);
    let (v, w) = (vb * d, vc * d);
    if !(v.is_finite() && w.is_finite()) {
        return [1.0, 0.0, 0.0];
    }
    [(1.0 - v - w) as f32, v as f32, w as f32]
}

/// Fills `out`'s layers from the source.
fn carry_layers(m: &Mesh, s: &Soup, surf: &cells::Surface, bary: &[[f32; 3]], out: &mut Mesh) {
    // The corners of triangle `t`; a cap's are the border edge's two ends
    // (in the face across it), its centre standing for both.
    let source = |t: u32, b: [f32; 3]| -> carry::Source {
        let t = t as usize;
        if t < s.cap0 {
            let c = s.corners[t];
            [(c[0], b[0]), (c[1], b[1]), (c[2], b[2])]
        } else {
            let twin = m.twin(s.cap_edges[t - s.cap0]);
            [
                (m.next(twin), b[0] + 0.5 * b[2]),
                (twin, b[1] + 0.5 * b[2]),
                carry::NOTHING[2],
            ]
        }
    };
    let vertex = |i: usize| match surf.vert_tri[i] {
        NO_TRI => carry::NOTHING,
        t => source(t, bary[i]),
    };
    let face = |q: usize| match surf.quad_tri[q] {
        NO_TRI => NONE,
        t => m
            .face(source(t, [1.0, 0.0, 0.0])[0].0)
            .map_or(NONE, |f| f.0),
    };
    carry::layers(m, out, vertex, face);
}

const HAS_BVH: bool = cfg!(any(
    feature = "cloth",
    feature = "weights",
    feature = "command",
    feature = "boolean",
    feature = "decimate",
    feature = "bake"
));

/// Moves the vertices to the nearest point of the source (its caps
/// included) and returns that point's barycentric coordinates.
#[cfg(any(
    feature = "cloth",
    feature = "weights",
    feature = "command",
    feature = "boolean",
    feature = "decimate",
    feature = "bake"
))]
fn project(s: &Soup, m: &Mesh, surf: &mut cells::Surface) -> Vec<[f32; 3]> {
    let mut pts = m.pos.clone();
    pts.extend(
        s.q[m.pos.len()..]
            .iter()
            .map(|q| s.point(q.map(|x| x as f64))),
    );
    let bvh = crate::weights::bvh::Bvh::new(&pts, &s.tris);
    let reach = (1.5 * s.h.iter().fold(0.0f64, |x, &h| h.max(x))) as f32;
    let (pos, tri) = (&surf.pos, &surf.vert_tri);
    let hits = collect(pos.len(), |i| {
        match bvh.closest_point(pos[i], reach * reach) {
            Some(h) => (h.point, h.tri, h.bary),
            None if tri[i] == NO_TRI => (pos[i], NO_TRI, [1.0, 0.0, 0.0]),
            None => (
                pos[i],
                tri[i],
                nearest_bary(pos[i], tri_points(s, m, tri[i])),
            ),
        }
    });
    let mut bary = Vec::with_capacity(hits.len());
    for (i, (p, t, b)) in hits.into_iter().enumerate() {
        surf.pos[i] = p;
        surf.vert_tri[i] = t;
        bary.push(b);
    }
    bary
}

#[cfg(not(any(
    feature = "cloth",
    feature = "weights",
    feature = "command",
    feature = "boolean",
    feature = "decimate",
    feature = "bake"
)))]
fn project(_: &Soup, _: &Mesh, _: &mut cells::Surface) -> Vec<[f32; 3]> {
    Vec::new()
}

/// Collapses edges while the surface stays within `adaptivity` voxels.
#[cfg(feature = "decimate")]
fn simplify(m: &mut Mesh, opts: &VoxelRemeshOptions) -> Result<(), VoxelRemeshError> {
    let Some(b) = m.bounding_box() else {
        return Ok(());
    };
    let diag = crate::math::length(b.size());
    let o = super::DecimateOptions {
        hausdorff_guard: false,
        ..Default::default()
    };
    let e = opts.adaptivity * opts.voxel_size / diag;
    super::decimate(m, super::DecimateTarget::Error(e), &o)
        .map_err(|e| VoxelRemeshError::Internal(e.to_string()))?;
    Ok(())
}

#[cfg(not(feature = "decimate"))]
fn simplify(_: &mut Mesh, _: &VoxelRemeshOptions) -> Result<(), VoxelRemeshError> {
    Ok(())
}

#[cfg(test)]
mod tests;
