//! Decimation (mesh simplification) by quadric-error edge collapse.
//!
//! [`decimate`] reduces a mesh to a target triangle count, ratio or error while
//! keeping its shape, UVs, normals and skin weights usable. It is meant for
//! level-of-detail chains, e.g. a 110k-triangle hero character down to
//! 48k / 14k / 7.7k / 1.9k triangles.
//!
//! # Method
//!
//! * **Error metric.** Garland & Heckbert 1997 quadric error metrics (QEM):
//!   every vertex carries the sum of area-weighted squared distances to the
//!   planes of its original faces. Appearance attributes use Hoppe 1999 ("New
//!   quadric metric for simplifying meshes with appearance attributes",
//!   building on Garland & Heckbert 1998): each face also fits a linear field
//!   for every corner attribute (UVs, normals, colours) and the quadric
//!   measures how far the attributes drift. Attribute terms are kept per
//!   *wedge* (the distinct corner values of a vertex), so the two sides of a
//!   UV seam keep their own UVs. See `quadric.rs`.
//! * **Hausdorff guard.** The quadric alone is an average: it lets thin
//!   features, garment edges and long new edges drift far from the input.
//!   Following Klein, Liebich & Straßer 1996 ("Mesh reduction with error
//!   control"), every input vertex that is removed or moved stays tracked on
//!   the nearest live triangle (each triangle keeps its farthest few), and a
//!   collapse is charged the largest squared distance from those points to
//!   the new fan, and from the new vertex and its edge midpoints back to the
//!   input surface (a walk over the input mesh, confirmed with a BVH). The
//!   cost of a collapse is that squared distance plus a sixteenth of the
//!   quadric cost. A shell that vanishes is charged the distance from its
//!   points to the other shells still present (kept per edge until its
//!   shell changes or another shell disappears). A tracked triangle's
//!   points are skipped as a whole when its farthest point plus the move of
//!   its moving corner cannot raise the maximum.
//! * **Collapse.** Greedy edge collapse ordered by a monotone radix heap
//!   (Ahuja et al. 1990) with lazy invalidation (per-vertex version stamps).
//!   Queue keys are estimates (the error already measured around the edge,
//!   or its quadric cost times the running ratio of measured to quadric
//!   error). When an unmeasured edge reaches the front, it and the next
//!   cheapest unmeasured edges (up to 32) are measured together and go back
//!   into a second heap of measured costs; a measured cost is trusted while
//!   no triangle around either end has changed since (per-vertex geometry
//!   versions), otherwise it is measured again. Free vertices try the
//!   quadric-optimal position, the best point on the edge and the endpoints;
//!   the valid candidate with the lowest full cost wins (the points part of
//!   each cost is measured first; as a lower bound it skips the probes of
//!   candidates that cannot win), and merged attributes are the
//!   quadric-optimal values (Hoppe 1999).
//! * **What is preserved.** Open boundaries, UV seams (and hard-normal or other
//!   corner-attribute seams; unless [`DecimateOptions::preserve_seams`] is
//!   off) and optional feature edges (dihedral angle above
//!   [`DecimateOptions::feature_angle_deg`]) only collapse *along* themselves,
//!   with Garland & Heckbert boundary planes keeping them in place; their
//!   corners never move. Locked vertices (explicit, by face, or by bone
//!   influence, e.g. the face or the hands of a character) never move and
//!   their faces are never removed.
//! * **Topology safety.** Each collapse must satisfy the link condition (no
//!   non-manifold edges, no fins), may not leave a vertex with a degenerate
//!   fan, may not turn any face normal by more than 90° (nor make a face
//!   degenerate) and may not flip a triangle in UV space. With the guard, a
//!   collapse near another layer whose new triangles would face away from
//!   the nearest input triangle tries the other candidates first, then is
//!   deferred at four times its cost.
//! * **Skin weights** are interpolated along the collapsed edge, pruned to the
//!   top [`DecimateOptions::max_influences`] (default 8) and renormalised.
//!   Vertex-domain float layers are interpolated the same way, integer layers
//!   follow the surviving vertex.
//!
//! # Input and output
//!
//! Quads and n-gons are triangulated first ([`Mesh::triangulate`]); the result
//! is all triangles, like Blender's Collapse decimate. Any mesh that passes
//! [`Mesh::validate`] works, including the non-manifold-repaired output of the
//! builders (cut edges are boundaries; vertices with several fans stay fixed).
//! The mesh is rebuilt: vertex, face and half-edge ids all change
//! ([`DecimateResult::vertex_map`] / [`DecimateResult::face_map`] translate
//! them). Isolated vertices are dropped.
//!
//! Triangle targets are met exactly or one below (a collapse removes two
//! triangles, one at a boundary) unless the safety rules or locks run out of
//! legal collapses first; [`DecimateResult::reached_target`] says which.
//!
//! The implementation is our own (no code from Blender or meshoptimizer).
//! With the `rayon` feature, quadric setup, the initial queue and the batched
//! guard measurements run in parallel; collapses are applied sequentially,
//! and the result does not depend on the thread count.

mod engine;
mod heap;
mod quadric;
pub mod quality;
#[cfg(test)]
mod tests;

use crate::attr::{AttrData, AttrDomain};
use crate::handles::HalfEdgeId;
use crate::mesh::flatten::{flatten, flatten_with};
use crate::skin::{SkinWeights, MAX_INFLUENCES};
use crate::{FaceId, Mesh, VertId};
use engine::{Input, Params, Work, NONE};
use std::fmt;

/// Weight of the quadric cost next to the squared Hausdorff estimate in a
/// collapse's cost (tuned on our character test meshes: 1 and 1/4 gave higher
/// mean and max error, 1/64 and less about the same max with a slightly
/// lower mean on some tiers and higher on others).
const QUADRIC_WEIGHT: f64 = 1.0 / 16.0;

/// Tracked input points kept per triangle by the Hausdorff guard (its
/// farthest ones; 3 raised the error on character meshes by up to 80 %, 64 is effectively
/// all of them while bounding pathological pile-ups).
const MAX_POINTS: usize = 64;

/// Edges whose guard cost is measured together, in parallel with `rayon`
/// (the batch depends only on the queue, so results do not depend on the
/// thread count).
const BATCH: usize = 32;

/// How far to simplify.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum DecimateTarget {
    /// Keep this fraction of the (triangulated) triangles, in `(0, 1]`.
    Ratio(f32),
    /// Keep at most this many triangles.
    Triangles(usize),
    /// Collapse while the error stays below this distance, relative to the
    /// bounding-box diagonal (e.g. `0.001` = 0.1 % of the diagonal). The error
    /// is the measured one-sided Hausdorff estimate of the Hausdorff guard
    /// (see the module docs) with a small quadric term added: close to, but
    /// not a strict bound of, the true Hausdorff distance.
    Error(f32),
}

/// Options for [`decimate`]. `Default` suits characters and props.
#[derive(Clone, Debug, PartialEq)]
pub struct DecimateOptions {
    /// Weight of UV layers (`uv*` corner layers) in the Hoppe attribute
    /// quadric. Positions are measured relative to the bounding-box diagonal,
    /// UVs in texture units. Default `0.1`: it steers collapses away from UV
    /// distortion and gives the merged wedges quadric-optimal UVs, at little
    /// cost in shape (at `1.0` a test character's game tier had 3x the
    /// Hausdorff error for no measurable gain in UV stretch). `0` still
    /// interpolates UVs, linearly along the collapsed edge.
    pub uv_weight: f32,
    /// Weight of `normal` corner layers. Default `0`: normals are then
    /// interpolated along the collapsed edge and renormalised. Measured on
    /// a test character, even `0.005` made both the shape *and* the normal
    /// deviation worse (geometry already follows curvature; authored normals
    /// are noisier than the surface).
    pub normal_weight: f32,
    /// Weight of `color*` corner layers. Default `0` (interpolated).
    pub color_weight: f32,
    /// Weight of other float corner layers. Default `0` (interpolated).
    pub other_weight: f32,
    /// Weight of the boundary / seam / feature planes (Garland & Heckbert's
    /// perpendicular planes, times edge length squared). Default `0.3`.
    /// Boundary and seam vertices only ever slide along their line, so the
    /// planes only decide how freely they slide.
    pub boundary_weight: f32,
    /// Edges whose dihedral angle exceeds this (degrees) are feature edges and
    /// are kept like seams. `None` (default): no feature edges.
    pub feature_angle_deg: Option<f32>,
    /// Keep UV seams (and other corner-attribute seams) in place: they only
    /// collapse along themselves, like open boundaries, so every chart keeps
    /// its outline. Default `true`. `false` lets seams move like any other
    /// edge (Blender's Collapse decimate behaves this way): the shape error
    /// is lower at strong reductions, but the UVs next to a seam can
    /// stretch; each side of a seam still keeps its own UVs (the wedges are
    /// extrapolated along their own chart, Hoppe 1999).
    pub preserve_seams: bool,
    /// Bound each collapse by its measured one-sided Hausdorff distance (see
    /// the module docs). Default `true`. `false` uses the quadric cost alone:
    /// several times faster, but thin parts, garment edges and small shells
    /// can drift far from the input (worse maximum error than Blender on
    /// character meshes). The guard runs at roughly Blender's speed (0.8-1.5x
    /// on the bench sphere, by node) and is meant for offline LOD builds;
    /// quadric-only (4-6x Blender) is the speed path (see
    /// `bench-blender/README.md`).
    pub hausdorff_guard: bool,
    /// Never move boundary vertices. Default `false` (they slide along the
    /// boundary).
    pub lock_boundary: bool,
    /// Vertices that never move (their faces are never removed).
    pub locked_vertices: Vec<VertId>,
    /// Faces whose vertices are locked (a region kept exactly).
    pub locked_faces: Vec<FaceId>,
    /// Lock vertices whose total skin weight on these bones is at least
    /// [`DecimateOptions::lock_bone_threshold`] (e.g. the head and hand bones).
    pub locked_bones: Vec<u16>,
    /// See [`DecimateOptions::locked_bones`]. Default `0.5`.
    pub lock_bone_threshold: f32,
    /// Influences kept per vertex when skin weights are merged (1..=8). Default 8.
    pub max_influences: usize,
    /// Never remove a shell (connected piece) entirely. By default small open
    /// shells, e.g. hair cards, may erode away when that is the cheapest
    /// way to reach the target (the error charged is the distance from the
    /// vanished geometry to the surviving point). Closed shells never vanish.
    pub keep_shells: bool,
    /// Also stop once the error (as in [`DecimateTarget::Error`]) would exceed
    /// this, whatever the target. Default `None`.
    pub max_error: Option<f32>,
}

impl Default for DecimateOptions {
    fn default() -> Self {
        DecimateOptions {
            uv_weight: 0.1,
            normal_weight: 0.0,
            color_weight: 0.0,
            other_weight: 0.0,
            boundary_weight: 0.3,
            feature_angle_deg: None,
            preserve_seams: true,
            hausdorff_guard: true,
            lock_boundary: false,
            locked_vertices: Vec::new(),
            locked_faces: Vec::new(),
            locked_bones: Vec::new(),
            lock_bone_threshold: 0.5,
            max_influences: MAX_INFLUENCES,
            keep_shells: false,
            max_error: None,
        }
    }
}

/// What [`decimate`] did.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct DecimateResult {
    /// Triangles after triangulation, before simplification.
    pub triangles_before: usize,
    /// Triangles in the result.
    pub triangles_after: usize,
    /// The triangle target derived from [`DecimateTarget`] (0 for `Error`).
    pub target_triangles: usize,
    /// True if the triangle target (or, for `Error`, the error bound) was what stopped it.
    pub reached_target: bool,
    /// Edge collapses applied.
    pub collapses: usize,
    /// Largest collapse error, relative to the bounding-box diagonal.
    pub max_error: f32,
    /// Vertices that could not move (corners, locks, seam junctions).
    pub fixed_vertices: usize,
    /// Old vertex slot to new vertex (`None`: collapsed away).
    pub vertex_map: Vec<Option<VertId>>,
    /// Old face slot to the first new triangle that came from it (`None`: none left).
    pub face_map: Vec<Option<FaceId>>,
}

/// Invalid [`decimate`] arguments.
#[derive(Clone, Debug, PartialEq)]
pub enum DecimateError {
    /// Ratio not in `(0, 1]`, or a non-finite / negative error.
    InvalidTarget(String),
    /// An option is out of range.
    InvalidOption(String),
    /// A locked vertex or face id is not alive.
    DeadElement(String),
}

impl fmt::Display for DecimateError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            DecimateError::InvalidTarget(s) => write!(f, "invalid target: {s}"),
            DecimateError::InvalidOption(s) => write!(f, "invalid option: {s}"),
            DecimateError::DeadElement(s) => write!(f, "{s}"),
        }
    }
}
impl std::error::Error for DecimateError {}

#[derive(Clone, Copy, PartialEq)]
enum Role {
    Normal,
    Plain,
}

struct Channel {
    name: String,
    dims: usize,
    off: usize,
    role: Role,
}

fn channel_weight(name: &str, o: &DecimateOptions) -> (f32, Role) {
    if name.starts_with("uv") {
        (o.uv_weight, Role::Plain)
    } else if name == "normal" || name.starts_with("normal") {
        (o.normal_weight, Role::Normal)
    } else if name.starts_with("color") {
        (o.color_weight, Role::Plain)
    } else {
        (o.other_weight, Role::Plain)
    }
}

fn float_dims(d: &AttrData) -> Option<usize> {
    match d {
        AttrData::F32(_) => Some(1),
        AttrData::Vec2(_) => Some(2),
        AttrData::Vec3(_) => Some(3),
        AttrData::Vec4(_) => Some(4),
        AttrData::I32(_) => None,
    }
}

fn read_f(d: &AttrData, i: usize, c: usize) -> f64 {
    match d {
        AttrData::F32(v) => v[i] as f64,
        AttrData::Vec2(v) => v[i][c] as f64,
        AttrData::Vec3(v) => v[i][c] as f64,
        AttrData::Vec4(v) => v[i][c] as f64,
        AttrData::I32(v) => v[i] as f64,
    }
}

/// Builds a float layer of `len` values from `get(i, c)`.
fn build_layer(proto: &AttrData, len: usize, mut get: impl FnMut(usize, usize) -> f32) -> AttrData {
    match proto {
        AttrData::F32(_) => AttrData::F32((0..len).map(|i| get(i, 0)).collect()),
        AttrData::Vec2(_) => AttrData::Vec2((0..len).map(|i| [get(i, 0), get(i, 1)]).collect()),
        AttrData::Vec3(_) => AttrData::Vec3(
            (0..len)
                .map(|i| [get(i, 0), get(i, 1), get(i, 2)])
                .collect(),
        ),
        AttrData::Vec4(_) => AttrData::Vec4(
            (0..len)
                .map(|i| [get(i, 0), get(i, 1), get(i, 2), get(i, 3)])
                .collect(),
        ),
        AttrData::I32(_) => AttrData::I32((0..len).map(|i| get(i, 0) as i32).collect()),
    }
}

fn normalize_slice(v: &mut [f64]) {
    let l = v.iter().map(|x| x * x).sum::<f64>().sqrt();
    if l > 1e-30 {
        v.iter_mut().for_each(|x| *x /= l);
    }
}

/// Runs `f` on a thread of the rayon pool (with the `rayon` feature; else
/// here). The collapse loop forks many small batches of guard
/// measurements: forked from a pool thread, a batch starts at once on that
/// thread, where from outside the pool it waits for a sleeping worker to
/// wake (and the caller to be woken again after it).
fn on_pool<R: Send>(f: impl FnOnce() -> R + Send) -> R {
    #[cfg(feature = "rayon")]
    {
        rayon::scope(|_| f())
    }
    #[cfg(not(feature = "rayon"))]
    {
        f()
    }
}

/// Simplifies `mesh` in place to `target`. See the [module docs](self).
///
/// ```
/// use meshforge::Mesh;
/// use meshforge::ops::{decimate, DecimateOptions, DecimateTarget};
/// let mut m = Mesh::uv_sphere(1.0, 32, 16);
/// let r = decimate(&mut m, DecimateTarget::Ratio(0.5), &DecimateOptions::default()).unwrap();
/// assert!(r.triangles_after <= r.target_triangles);
/// m.validate().unwrap();
/// ```
pub fn decimate(
    mesh: &mut Mesh,
    target: DecimateTarget,
    opts: &DecimateOptions,
) -> Result<DecimateResult, DecimateError> {
    // ----- arguments ---------------------------------------------------------
    match target {
        DecimateTarget::Ratio(r) if !(r > 0.0 && r <= 1.0) => {
            return Err(DecimateError::InvalidTarget(format!(
                "ratio {r} is not in (0, 1]"
            )))
        }
        DecimateTarget::Error(e) if !(e.is_finite() && e >= 0.0) => {
            return Err(DecimateError::InvalidTarget(format!(
                "error {e} must be finite and >= 0"
            )))
        }
        _ => {}
    }
    for (name, w) in [
        ("uv_weight", opts.uv_weight),
        ("normal_weight", opts.normal_weight),
        ("color_weight", opts.color_weight),
        ("other_weight", opts.other_weight),
        ("boundary_weight", opts.boundary_weight),
        ("lock_bone_threshold", opts.lock_bone_threshold),
    ] {
        if !(w.is_finite() && w >= 0.0) {
            return Err(DecimateError::InvalidOption(format!(
                "{name} = {w} must be finite and >= 0"
            )));
        }
    }
    if let Some(a) = opts.feature_angle_deg {
        if !(a.is_finite() && (0.0..=180.0).contains(&a)) {
            return Err(DecimateError::InvalidOption(format!(
                "feature_angle_deg = {a} is not in [0, 180]"
            )));
        }
    }
    if let Some(e) = opts.max_error {
        if !(e.is_finite() && e >= 0.0) {
            return Err(DecimateError::InvalidOption(format!(
                "max_error = {e} must be finite and >= 0"
            )));
        }
    }
    if !(1..=MAX_INFLUENCES).contains(&opts.max_influences) {
        return Err(DecimateError::InvalidOption(format!(
            "max_influences = {} is not in 1..=8",
            opts.max_influences
        )));
    }
    for v in &opts.locked_vertices {
        if !mesh.is_vertex_alive(*v) {
            return Err(DecimateError::DeadElement(format!(
                "locked vertex {} is not alive",
                v.raw()
            )));
        }
    }
    for f in &opts.locked_faces {
        if !mesh.is_face_alive(*f) {
            return Err(DecimateError::DeadElement(format!(
                "locked face {} is not alive",
                f.raw()
            )));
        }
    }

    decimate_with(mesh, target, opts, None)
}

/// [`decimate`] after the argument checks, on `tri` (the mesh's default
/// triangulation if `None`).
fn decimate_with(
    mesh: &mut Mesh,
    target: DecimateTarget,
    opts: &DecimateOptions,
    tri: Option<Vec<[HalfEdgeId; 3]>>,
) -> Result<DecimateResult, DecimateError> {
    let retriangulated = tri.is_some();
    // ----- wedges (corner-attribute splits) ------------------------------------
    let corner_names: Vec<String> = mesh
        .attr_names(AttrDomain::Corner)
        .map(String::from)
        .collect();
    let corner_layers: Vec<&AttrData> = corner_names
        .iter()
        .map(|n| mesh.attr(AttrDomain::Corner, n).expect("listed"))
        .collect();
    let flat = match tri {
        Some(tri) => flatten_with(mesh, &corner_layers, tri),
        None => flatten(mesh, &corner_layers),
    };
    let nv_slots = mesh.vertex_slots();

    // Position vertices: mesh vertices used by at least one triangle.
    let mut vcompact = vec![NONE; nv_slots];
    let mut vorig: Vec<u32> = Vec::new();
    for t in &flat.tris {
        for &w in t {
            let v = flat.vert_src[w as usize] as usize;
            if vcompact[v] == NONE {
                vcompact[v] = vorig.len() as u32;
                vorig.push(v as u32);
            }
        }
    }
    // Keep vertex slot order for the output (stable, predictable ids).
    {
        let mut order: Vec<u32> = vorig.clone();
        order.sort_unstable();
        for (i, &v) in order.iter().enumerate() {
            vcompact[v as usize] = i as u32;
        }
        vorig = order;
    }
    let nv = vorig.len();
    let nw = flat.vert_src.len();
    let wvert: Vec<u32> = flat
        .vert_src
        .iter()
        .map(|&v| vcompact[v as usize])
        .collect();
    let tv: Vec<[u32; 3]> = flat
        .tris
        .iter()
        .map(|t| t.map(|w| wvert[w as usize]))
        .collect();
    let tw = flat.tris.clone();
    let triangles_before = tv.len();

    // Normalised positions: centred, unit bounding-box diagonal.
    let mut lo = [f64::INFINITY; 3];
    let mut hi = [f64::NEG_INFINITY; 3];
    for &v in &vorig {
        let p = mesh.pos[v as usize];
        for k in 0..3 {
            lo[k] = lo[k].min(p[k] as f64);
            hi[k] = hi[k].max(p[k] as f64);
        }
    }
    let (center, diag) = if nv > 0 {
        let c = [
            0.5 * (lo[0] + hi[0]),
            0.5 * (lo[1] + hi[1]),
            0.5 * (lo[2] + hi[2]),
        ];
        let d =
            ((hi[0] - lo[0]).powi(2) + (hi[1] - lo[1]).powi(2) + (hi[2] - lo[2]).powi(2)).sqrt();
        (c, if d > 0.0 { d } else { 1.0 })
    } else {
        ([0.0; 3], 1.0)
    };
    let inv = 1.0 / diag;
    let pos: Vec<[f64; 3]> = vorig
        .iter()
        .map(|&v| {
            let p = mesh.pos[v as usize];
            [
                (p[0] as f64 - center[0]) * inv,
                (p[1] as f64 - center[1]) * inv,
                (p[2] as f64 - center[2]) * inv,
            ]
        })
        .collect();

    // Corner attribute channels.
    let mut channels = Vec::new();
    let mut qdims = Vec::new();
    let mut na = 0usize;
    let mut uv_off = None;
    for (name, layer) in corner_names.iter().zip(&corner_layers) {
        let Some(dims) = float_dims(layer) else {
            continue;
        };
        let (w, role) = channel_weight(name, opts);
        if w > 0.0 {
            for c in 0..dims {
                qdims.push((na + c, w as f64));
            }
        }
        if uv_off.is_none() && name.starts_with("uv") && dims == 2 {
            uv_off = Some(na);
        }
        channels.push(Channel {
            name: name.clone(),
            dims,
            off: na,
            role,
        });
        na += dims;
    }
    let mut wattr = vec![0f64; nw * na];
    for w in 0..nw {
        let c = flat.corner_src[w];
        if c == NONE {
            continue;
        }
        for (ch, layer) in channels
            .iter()
            .zip(corner_layers.iter().filter(|l| float_dims(l).is_some()))
        {
            for k in 0..ch.dims {
                wattr[w * na + ch.off + k] = read_f(layer, c as usize, k);
            }
        }
    }

    // Vertex-domain float layers.
    let vnames: Vec<String> = mesh
        .attr_names(AttrDomain::Vertex)
        .map(String::from)
        .collect();
    let mut vchannels = Vec::new();
    let mut nva = 0usize;
    for name in &vnames {
        let layer = mesh.attr(AttrDomain::Vertex, name).expect("listed");
        if let Some(dims) = float_dims(layer) {
            let role = if name.starts_with("normal") {
                Role::Normal
            } else {
                Role::Plain
            };
            vchannels.push(Channel {
                name: name.clone(),
                dims,
                off: nva,
                role,
            });
            nva += dims;
        }
    }
    let mut vattr = vec![0f64; nv * nva];
    for ch in &vchannels {
        let layer = mesh.attr(AttrDomain::Vertex, &ch.name).expect("listed");
        for (i, &v) in vorig.iter().enumerate() {
            for k in 0..ch.dims {
                vattr[i * nva + ch.off + k] = read_f(layer, v as usize, k);
            }
        }
    }

    // Locks.
    let mut locked = vec![false; nv];
    let mut lock = |v: u32| {
        let c = vcompact[v as usize];
        if c != NONE {
            locked[c as usize] = true;
        }
    };
    for v in &opts.locked_vertices {
        lock(v.raw());
    }
    for &f in &opts.locked_faces {
        for v in mesh.face_vertices(f) {
            lock(v.raw());
        }
    }
    if !opts.locked_bones.is_empty() {
        if let Some(sk) = mesh.skin_weights() {
            for &v in &vorig {
                let s: f32 = sk
                    .get(v as usize)
                    .iter()
                    .filter(|i| opts.locked_bones.contains(&i.bone))
                    .map(|i| i.weight)
                    .sum();
                if s >= opts.lock_bone_threshold && s > 0.0 {
                    lock(v);
                }
            }
        }
    }
    if opts.lock_boundary {
        for v in mesh.vertices() {
            if mesh.is_boundary_vertex(v) {
                lock(v.raw());
            }
        }
    }

    let skin = mesh.skin_weights().map(|s| s.gather(&vorig));

    // ----- simplify --------------------------------------------------------------
    let target_tris = match target {
        DecimateTarget::Ratio(r) => ((triangles_before as f64) * r as f64).round() as usize,
        DecimateTarget::Triangles(n) => n,
        DecimateTarget::Error(_) => 0,
    };
    let mut max_cost = f64::INFINITY;
    if let DecimateTarget::Error(e) = target {
        max_cost = (e as f64).powi(2);
    }
    if let Some(e) = opts.max_error {
        max_cost = max_cost.min((e as f64).powi(2));
    }
    let params = Params {
        cos_flip: 0.0,
        cos_orig: 0.0,
        boundary_weight: opts.boundary_weight as f64,
        feature_cos: opts
            .feature_angle_deg
            .map(|a| (a as f64).to_radians().cos()),
        uv: uv_off,
        max_influences: opts.max_influences,
        erode: !opts.keep_shells,
        seams: opts.preserve_seams,
        track: opts.hausdorff_guard,
        face_check: true,
        quadric_weight: QUADRIC_WEIGHT,
        max_points: MAX_POINTS,
        batch: BATCH,
    };
    let mut work = Work::new(
        Input {
            pos,
            tv,
            tw,
            wvert,
            na,
            wattr,
            qdims,
            locked,
            skin,
            nva,
            vattr,
        },
        params,
    );
    if work.overused_edge && !retriangulated {
        // A degenerate polygon's triangles put a third triangle on an edge
        // (the rebuild would cut the mesh there: holes, split shells). Split
        // those polygons another way and start again (nothing has changed
        // yet). Valid meshes never get here.
        if let Some(tri) = mesh.triangulate_avoiding_overused_edges() {
            drop(work);
            return decimate_with(mesh, target, opts, Some(tri));
        }
    }
    let fixed_vertices = work
        .kind
        .iter()
        .zip(&work.stamp)
        .filter(|(k, s)| **k == engine::Kind::Fixed && **s != NONE)
        .count();
    let stats = if target_tris < triangles_before || matches!(target, DecimateTarget::Error(_)) {
        on_pool(|| work.run(target_tris, max_cost))
    } else {
        Default::default()
    };

    // ----- rebuild the mesh ------------------------------------------------------------
    let mut out_index = vec![NONE; nv];
    let mut out_src: Vec<u32> = Vec::new(); // compact vertex of each output vertex
    let mut out_tris: Vec<u32> = Vec::with_capacity(work.live_tris * 3);
    let mut out_tri_src: Vec<u32> = Vec::with_capacity(work.live_tris);
    for v in 0..nv {
        if work.stamp[v] != NONE {
            out_index[v] = out_src.len() as u32;
            out_src.push(v as u32);
        }
    }
    for (t, tri) in work.tv.iter().enumerate() {
        if tri[0] == NONE {
            continue;
        }
        out_tris.extend(tri.iter().map(|&v| out_index[v as usize]));
        out_tri_src.push(t as u32);
    }
    let out_pos: Vec<[f32; 3]> = out_src
        .iter()
        .map(|&v| {
            if !work.moved[v as usize] {
                return mesh.pos[vorig[v as usize] as usize];
            }
            let p = work.pos[v as usize];
            [
                (p[0] * diag + center[0]) as f32,
                (p[1] * diag + center[1]) as f32,
                (p[2] * diag + center[2]) as f32,
            ]
        })
        .collect();
    let (mut out, report) = Mesh::from_triangles_with_report(&out_pos, &out_tris)
        .expect("decimated positions are finite and indices in range");

    // Corner layers from the wedges.
    let nh = out.halfedge_slots();
    let corner_wedge: Vec<u32> = report
        .corner_origin
        .iter()
        .map(|&c| {
            if c == u32::MAX {
                NONE
            } else {
                let t = out_tri_src[c as usize / 3] as usize;
                work.tw[t][c as usize % 3]
            }
        })
        .collect();
    // Renormalise unit-vector channels of every wedge once.
    for ch in channels
        .iter()
        .filter(|c| c.role == Role::Normal && c.dims >= 3)
    {
        for w in 0..nw {
            normalize_slice(&mut work.wattr[w * na + ch.off..w * na + ch.off + 3]);
        }
    }
    for (name, layer) in corner_names.iter().zip(&corner_layers) {
        let data = if let Some(ch) = channels.iter().find(|c| &c.name == name) {
            build_layer(layer, nh, |h, k| {
                let w = corner_wedge[h];
                if w == NONE {
                    0.0
                } else {
                    work.wattr[w as usize * na + ch.off + k] as f32
                }
            })
        } else {
            // Integer layers: the wedge's representative corner.
            let src: Vec<u32> = corner_wedge
                .iter()
                .map(|&w| {
                    if w == NONE {
                        u32::MAX
                    } else {
                        flat.corner_src[w as usize]
                    }
                })
                .collect();
            layer.gather(&src)
        };
        out.set_attr(AttrDomain::Corner, name, data)
            .expect("corner layer has one value per half-edge slot");
    }

    // Vertex layers.
    let nvo = out.vertex_slots();
    for name in &vnames {
        let layer = mesh.attr(AttrDomain::Vertex, name).expect("listed");
        let data = if let Some(ch) = vchannels.iter().find(|c| &c.name == name) {
            if ch.role == Role::Normal && ch.dims >= 3 {
                for &v in &out_src {
                    let b = v as usize * nva + ch.off;
                    normalize_slice(&mut work.vattr[b..b + 3]);
                }
            }
            build_layer(layer, nvo, |i, k| {
                let v = out_src[report.vertex_origin[i] as usize] as usize;
                work.vattr[v * nva + ch.off + k] as f32
            })
        } else {
            let src: Vec<u32> = (0..nvo)
                .map(|i| vorig[out_src[report.vertex_origin[i] as usize] as usize])
                .collect();
            layer.gather(&src)
        };
        out.set_attr(AttrDomain::Vertex, name, data)
            .expect("vertex layer has one value per vertex slot");
    }

    // Face layers: each triangle inherits its source face's values.
    let face_src: Vec<u32> = report
        .face_origin
        .iter()
        .map(|&t| flat.tri_face[out_tri_src[t as usize] as usize])
        .collect();
    let fnames: Vec<String> = mesh
        .attr_names(AttrDomain::Face)
        .map(String::from)
        .collect();
    for name in &fnames {
        let data = mesh
            .attr(AttrDomain::Face, name)
            .expect("listed")
            .gather(&face_src);
        out.set_attr(AttrDomain::Face, name, data)
            .expect("face layer has one value per face slot");
    }

    // Skin weights.
    if let Some(sk) = &work.skin {
        let src: Vec<u32> = (0..nvo)
            .map(|i| out_src[report.vertex_origin[i] as usize])
            .collect();
        let mut w: SkinWeights = sk.gather(&src);
        w.compact_storage();
        out.set_skin_weights(w)
            .expect("skin weights have one entry per vertex slot");
    }

    // Maps for callers holding old ids.
    let mut vertex_map = vec![None; nv_slots];
    for i in 0..nvo {
        let old = vorig[out_src[report.vertex_origin[i] as usize] as usize] as usize;
        if vertex_map[old].is_none() {
            vertex_map[old] = Some(VertId(i as u32));
        }
    }
    let mut face_map = vec![None; mesh.face_slots()];
    for (f, &src) in face_src.iter().enumerate() {
        let s = src as usize;
        if face_map[s].is_none() {
            face_map[s] = Some(FaceId(f as u32));
        }
    }

    let triangles_after = out.num_faces();
    let reached_target = match target {
        DecimateTarget::Error(_) => true,
        _ => triangles_after <= target_tris || stats.error_limited,
    };
    *mesh = out;
    Ok(DecimateResult {
        triangles_before,
        triangles_after,
        target_triangles: target_tris,
        reached_target,
        collapses: stats.collapses,
        max_error: stats.max_cost.sqrt() as f32,
        fixed_vertices,
        vertex_map,
        face_map,
    })
}
