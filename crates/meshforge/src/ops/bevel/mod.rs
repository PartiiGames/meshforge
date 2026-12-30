//! Bevel: round or chamfer edges ([`bevel_edges`]) and corners ([`bevel_vertices`]).
//!
//! Written from the geometric description of the operation (offset lines in
//! the adjacent faces, a superellipse profile, a filled patch at each
//! corner), not from any other implementation. See `edges.rs`, `patch.rs`
//! and `profile.rs` for the construction.
//!
//! * **Width** ([`WidthMode`]): `Offset` = distance of the new edges from
//!   the old edge, measured in each face; `Width` = distance between the two
//!   new edges; `Depth` = distance from the old edge to the bevel face;
//!   `Percent` = percentage of the mean length of the neighbouring edges.
//!   For [`bevel_vertices`], `Offset`, `Width` and `Depth` are all the
//!   distance along each edge, and `Percent` is a percentage of each edge.
//! * **Segments** (>= 1) and **profile** (`0.5` = circular, `0.25` =
//!   straight, `1` = square, `0` = inverted; see `profile.rs`).
//! * **Clamp overlap** (default on) scales the bevel down so that no new
//!   vertex passes another along any edge, which keeps faces from folding
//!   over when the width exceeds neighbouring edge lengths. Edge bevels
//!   scale each cluster of interacting edges on its own (see `edges.rs`), so
//!   a tight spot does not shrink unrelated edges; vertex bevels scale
//!   uniformly. [`BevelResult::clamp_factor`] reports the smallest scale
//!   used, [`BevelResult::clamped_edges`] how many edges it shrank.
//!   Limitation: only new vertices on a shared edge are compared, so
//!   offsets that cross inside one face with no such edge (an hourglass
//!   n-gon bevelled on both sides of a narrow waist) are not clamped.
//! * **Harden normals** writes a corner `normal` layer: original faces flat,
//!   bevel faces blending from the adjacent faces' normals.
//!
//! Attributes: new vertices blend the vertex layers and skin weights of the
//! original vertices they come from; corner layers (UVs, colours) are
//! interpolated in the corner frame of an adjacent original face (so seams
//! stay seams); new faces copy the face layers of an adjacent face (strip
//! rows from the face on their side, patch faces from the nearest face).
//!
//! Handles: original faces keep their ids (shrunk), unaffected vertices
//! keep theirs, bevelled vertices are deleted (tombstoned, never reused),
//! and new vertices and faces get fresh ids. If the input had tombstones it
//! is compacted first and [`BevelResult::remap`] translates old handles.
//! Edge ids are not preserved (the mesh is rebuilt).
//!
//! Boundary edges cannot be bevelled and are skipped (counted in
//! [`BevelResult::skipped_edges`]).

pub(crate) mod assemble;
mod edges;
mod patch;
mod profile;
#[cfg(test)]
mod tests;
mod verts;

use crate::math::{dot, length, sub};
use crate::mesh::{Mesh, Remap, NONE};
use crate::{EdgeId, FaceId, VertId};
use assemble::Out;
use profile::ProfileTable;
use std::fmt;

/// Largest segment count accepted.
pub const MAX_BEVEL_SEGMENTS: u32 = 256;

/// Largest width accepted. Widths near `f32::MAX` overflowed to infinite
/// or NaN positions and UVs (found by fuzzing); no real model needs more.
pub const MAX_BEVEL_WIDTH: f32 = 1e6;

/// How the bevel width is measured (see the module docs).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
#[cfg_attr(
    feature = "command",
    derive(serde::Serialize, serde::Deserialize),
    serde(rename_all = "snake_case")
)]
pub enum WidthMode {
    /// Distance of the new edges from the old edge, in each face.
    #[default]
    Offset,
    /// Distance between the two new edges.
    Width,
    /// Distance from the old edge to the bevel face.
    Depth,
    /// Percentage of the neighbouring edge lengths.
    Percent,
}

/// Settings for [`bevel_edges`] / [`bevel_vertices`] besides width,
/// segments and profile.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct BevelOptions {
    /// How `width` is measured.
    pub width_mode: WidthMode,
    /// Scale the bevel down where it would overlap (default true).
    pub clamp_overlap: bool,
    /// Write hardened corner normals (default false).
    pub harden_normals: bool,
}

impl Default for BevelOptions {
    fn default() -> Self {
        BevelOptions {
            width_mode: WidthMode::Offset,
            clamp_overlap: true,
            harden_normals: false,
        }
    }
}

/// What a bevel did.
#[derive(Clone, Debug, Default, PartialEq)]
#[non_exhaustive]
pub struct BevelResult {
    /// New faces: edge strips and corner patches.
    pub new_faces: Vec<FaceId>,
    /// New vertices.
    pub new_vertices: Vec<VertId>,
    /// Original vertices that were replaced (now deleted).
    pub deleted_vertices: Vec<VertId>,
    /// Original faces that changed shape (same ids).
    pub modified_faces: Vec<FaceId>,
    /// Edges actually bevelled (input handles, after any remap).
    pub bevelled_edges: usize,
    /// Edges skipped: boundary, dead or repeated handles.
    pub skipped_edges: usize,
    /// Smallest scale applied by clamping (1 = full width).
    pub clamp_factor: f32,
    /// Bevelled edges whose width clamping shrank (edge bevels only; the
    /// others keep the full width).
    pub clamped_edges: usize,
    /// Whether clusters were clamped to different scales (so
    /// `clamp_factor` is only the smallest).
    pub clamp_varies: bool,
    /// Set if the input had tombstones and was compacted first.
    pub remap: Option<Remap>,
}

/// Why a bevel was refused. The mesh is unchanged.
#[derive(Clone, Debug, PartialEq)]
pub enum BevelError {
    /// Width is not a finite number in `0..=MAX_BEVEL_WIDTH`.
    BadWidth(f32),
    /// Segments outside `1..=MAX_BEVEL_SEGMENTS`.
    BadSegments(u32),
    /// Profile outside `[0, 1]`.
    BadProfile(f32),
    /// The rebuilt mesh could not be assembled (a bug).
    Internal(String),
}

impl fmt::Display for BevelError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            BevelError::BadWidth(w) => {
                write!(f, "width must be a finite number in 0..=1000000, got {w}")
            }
            BevelError::BadSegments(s) => {
                write!(f, "segments must be in 1..={MAX_BEVEL_SEGMENTS}, got {s}")
            }
            BevelError::BadProfile(p) => write!(f, "profile must be in [0, 1], got {p}"),
            BevelError::Internal(s) => write!(f, "internal bevel error: {s}"),
        }
    }
}

impl std::error::Error for BevelError {}

fn check(width: f32, segments: u32, profile: f32) -> Result<(), BevelError> {
    if !(0.0..=MAX_BEVEL_WIDTH).contains(&width) {
        return Err(BevelError::BadWidth(width));
    }
    if segments == 0 || segments > MAX_BEVEL_SEGMENTS {
        return Err(BevelError::BadSegments(segments));
    }
    if !(0.0..=1.0).contains(&profile) {
        return Err(BevelError::BadProfile(profile));
    }
    Ok(())
}

/// Upper bound on the face count after bevelling `edges` edges of a mesh
/// with `faces` faces into `segments` segments. A pure function of counts,
/// for budget checks before any work: every edge adds `segments` strip
/// quads, and the corner patches at its two ends add at most
/// `m (m + 1) + 1` faces per edge end (`m = segments / 2`). Where two
/// bevelled edges pass straight through a vertex there is no patch, so a
/// loop of edges (a cylinder's rim) gets far fewer.
pub fn predict_bevel_edge_faces(faces: usize, edges: usize, segments: u32) -> usize {
    let s = segments.max(1) as usize;
    let m = s / 2;
    faces
        .saturating_add(edges.saturating_mul(s))
        .saturating_add(edges.saturating_mul(2).saturating_mul(m * (m + 1) + 1))
}

/// The same from the mesh, each vertex counted for what it gets: nothing where
/// two bevelled edges pass through or one ends at three edges, a patch of its
/// number of bevelled edges elsewhere ([`patch::patch_faces`]). Boundary edges
/// and repeated ones are skipped, as [`bevel_edges`] does. Never too low.
#[cfg(all(feature = "command", feature = "modifiers"))]
pub(crate) fn foresee_bevel_edge_faces(
    mesh: &Mesh,
    edges: impl Iterator<Item = EdgeId>,
    segments: u32,
) -> usize {
    let seg = segments.max(1) as usize;
    let mut bev = vec![false; mesh.he.len() / 2];
    let mut ends = vec![0u32; mesh.vertex_slots()];
    let mut n = mesh.num_faces();
    for e in edges {
        if mesh.is_boundary_edge(e) || std::mem::replace(&mut bev[e.index()], true) {
            continue;
        }
        n = n.saturating_add(seg);
        for h in [2 * e.index(), 2 * e.index() + 1] {
            ends[mesh.he[h].from as usize] += 1;
        }
    }
    for (v, &k) in ends.iter().enumerate().filter(|(_, &k)| k > 0) {
        let v = VertId(v as u32);
        let none = match k {
            1 => mesh.valence(v) == 3,
            2 => {
                // At most one kept edge on either side: each side is one
                // point then (see `edges.rs`). With more it can be a chain.
                let ring: Vec<bool> = mesh.vertex_outgoing(v).map(|h| bev[h.0 as usize / 2]).collect();
                let at: Vec<usize> = (0..ring.len()).filter(|&i| ring[i]).collect();
                matches!(at[..], [a, b] if b - a <= 2 && ring.len() + a - b <= 2)
            }
            _ => false,
        };
        if !none {
            n = n.saturating_add(patch::patch_faces(k as usize, seg));
        }
    }
    n
}

/// Upper bound on the face count after bevelling vertices whose valences
/// sum to `incident_edges` (count each selected vertex's edges), in a mesh
/// with `faces` faces.
pub fn predict_bevel_vertex_faces(
    faces: usize,
    vertices: usize,
    incident_edges: usize,
    segments: u32,
) -> usize {
    let s = segments.max(1) as usize;
    let m = s / 2;
    faces
        .saturating_add(incident_edges.saturating_mul(m * (m + 1)))
        .saturating_add(vertices)
}

/// Edges whose dihedral angle (between the two face normals) is above
/// `min_angle_deg` degrees. Boundary edges are never returned. Use it to
/// bevel "all sharp edges", e.g. `edges_by_angle(&m, 30.0)`.
pub fn edges_by_angle(mesh: &Mesh, min_angle_deg: f32) -> Vec<EdgeId> {
    sharp_edges(mesh, &mesh.face_normals(), min_angle_deg)
}

/// [`edges_by_angle`] with positions `pos` in place of the mesh's own.
#[cfg(all(feature = "command", feature = "modifiers"))]
pub(crate) fn edges_by_angle_at(mesh: &Mesh, pos: &[crate::math::Point3], min_angle_deg: f32) -> Vec<EdgeId> {
    sharp_edges(mesh, &mesh.face_normals_at(pos), min_angle_deg)
}

fn sharp_edges(mesh: &Mesh, fnorm: &[crate::math::Vec3], min_angle_deg: f32) -> Vec<EdgeId> {
    let c = min_angle_deg.clamp(0.0, 180.0).to_radians().cos();
    mesh.edges()
        .filter(|&e| {
            let (f1, f2) = (mesh.he[2 * e.index()].face, mesh.he[2 * e.index() + 1].face);
            if f1 == NONE || f2 == NONE {
                return false;
            }
            let d = dot(fnorm[f1 as usize], fnorm[f2 as usize]);
            d < c - 1e-6
        })
        .collect()
}

/// The edges on the border of a face region: edges with exactly one side in
/// `faces` (for a single face, all its edges). Boundary edges are included
/// (bevel skips them).
pub fn region_border_edges(mesh: &Mesh, faces: &[FaceId]) -> Vec<EdgeId> {
    let mut sel = vec![false; mesh.face_slots()];
    for &f in faces {
        if mesh.is_face_alive(f) {
            sel[f.index()] = true;
        }
    }
    let is = |f: u32| f != NONE && sel[f as usize];
    mesh.edges()
        .filter(|&e| is(mesh.he[2 * e.index()].face) != is(mesh.he[2 * e.index() + 1].face))
        .collect()
}

fn compact_if_needed(mesh: &mut Mesh) -> Option<Remap> {
    mesh.has_garbage().then(|| mesh.compact())
}

fn finish(
    mesh: &mut Mesh,
    nm: Mesh,
    removed: Vec<bool>,
    nv: usize,
    remap: Option<Remap>,
) -> BevelResult {
    let nf = mesh.face_slots();
    let mut r = BevelResult {
        remap,
        clamp_factor: 1.0,
        ..Default::default()
    };
    r.new_faces = (nf..nm.face_slots())
        .map(|f| FaceId(f as u32))
        .filter(|&f| nm.is_face_alive(f))
        .collect();
    r.new_vertices = (nv..nm.vertex_slots())
        .map(|v| VertId(v as u32))
        .filter(|&v| nm.is_vertex_alive(v))
        .collect();
    r.deleted_vertices = (0..nv)
        .filter(|&v| removed[v] && !nm.is_vertex_alive(VertId(v as u32)))
        .map(|v| VertId(v as u32))
        .collect();
    let mut modified = vec![false; nf];
    for &v in &r.deleted_vertices {
        for f in mesh.vertex_faces(v) {
            modified[f.index()] = true;
        }
    }
    r.modified_faces = (0..nf)
        .filter(|&f| modified[f])
        .map(|f| FaceId(f as u32))
        .collect();
    *mesh = nm;
    r
}

/// Runs `plan` with width scale 1 and, when clamping and an original face
/// came out flipped (the local edge-length clamp is not enough on narrow
/// faces, e.g. pole triangles with every edge bevelled), again with smaller
/// scales until no original face flips. The returned clamp factor includes
/// the scale; the clamped-edge count is the planner's, or `usize::MAX` once
/// the fallback scale shrank everything.
/// A planner's clamp report: smallest scale, clamped edges, scales vary.
type ClampInfo = (f32, usize, bool);

fn clamped(
    m: &Mesh,
    opts: &BevelOptions,
    plan: impl Fn(&mut Out<'_>, f32) -> ClampInfo,
) -> Result<(Mesh, Vec<bool>, usize, ClampInfo), BevelError> {
    let mut k = 1.0f32;
    let mut attempt = 0;
    loop {
        let (nm, removed, nv, (c, n, varies)) =
            run_plan(m, opts.harden_normals, |out| plan(out, k))?;
        if !opts.clamp_overlap || attempt >= 48 || !flips_original(m, &nm) {
            let n = if k < 1.0 { usize::MAX } else { n };
            return Ok((nm, removed, nv, (c * k, n, varies)));
        }
        // Gentle steps first; widths far too large (e.g. depth mode on a
        // flat edge) shrink fast afterwards.
        k *= if attempt < 6 { 0.8 } else { 0.5 };
        attempt += 1;
    }
}

/// The warning for a clamped bevel, or `None` at full width. One text for
/// the `bevel` command and the bevel modifier.
#[cfg(feature = "modifiers")]
pub(crate) fn clamp_warning(r: &BevelResult) -> Option<String> {
    if r.clamp_factor >= 1.0 {
        return None;
    }
    let pct = r.clamp_factor * 100.0;
    let to = if r.clamp_varies {
        format!("to as little as {pct:.1}%")
    } else {
        format!("to {pct:.1}%")
    };
    Some(
        if r.clamped_edges > 0 && r.clamped_edges < r.bevelled_edges {
            let rest = r.bevelled_edges - r.clamped_edges;
            format!(
            "width clamped {to} on {} of the {} bevelled edges so the bevels do not overlap; the other {}",
            r.clamped_edges,
            r.bevelled_edges,
            if rest == 1 {
                "1 keeps the full width".to_string()
            } else {
                format!("{rest} keep the full width")
            }
        )
        } else {
            format!("width clamped {to} so the bevels do not overlap")
        },
    )
}

/// Whether an original face that survived points the other way now.
fn flips_original(m: &Mesh, nm: &Mesh) -> bool {
    m.faces().any(|f| {
        let a = m.face_newell(f);
        nm.is_face_alive(f) && dot(a, a) > 1e-20 && dot(a, nm.face_newell(f)) <= 0.0
    })
}

/// Runs a planner on `mesh` and rebuilds; returns the new mesh, the
/// replaced-vertex mask, the original vertex slot count and the clamp scale.
fn run_plan<T>(
    mesh: &Mesh,
    harden: bool,
    plan: impl FnOnce(&mut Out<'_>) -> T,
) -> Result<(Mesh, Vec<bool>, usize, T), BevelError> {
    let mut out = Out::new(mesh);
    let c = plan(&mut out);
    let nv = out.nv;
    let removed = out.removed.clone();
    let (nm, _) = out
        .finish(harden, mesh.face_slots())
        .map_err(BevelError::Internal)?;
    Ok((nm, removed, nv, c))
}

/// Bevels `edges` by `width` with `segments` segments and the given
/// `profile` (0.5 = round). See the module docs for the width modes,
/// clamping, attributes and handle rules. Boundary, dead and repeated edges
/// are skipped. A zero width or no bevellable edge leaves the mesh
/// untouched (check [`BevelResult::bevelled_edges`]).
pub fn bevel_edges(
    mesh: &mut Mesh,
    edges: &[EdgeId],
    width: f32,
    segments: u32,
    profile: f32,
    opts: &BevelOptions,
) -> Result<BevelResult, BevelError> {
    check(width, segments, profile)?;
    let ne0 = mesh.halfedge_slots() / 2;
    let mut bev = vec![false; ne0];
    let mut skipped = 0usize;
    for &e in edges {
        let i = e.index();
        if i >= ne0 || !mesh.is_edge_alive(e) || mesh.is_boundary_edge(e) || bev[i] {
            skipped += 1;
        } else {
            bev[i] = true;
        }
    }
    let count = bev.iter().filter(|&&b| b).count();
    if count == 0 || width == 0.0 {
        return Ok(BevelResult {
            skipped_edges: skipped,
            clamp_factor: 1.0,
            ..Default::default()
        });
    }
    let remap = compact_if_needed(mesh);
    if let Some(rm) = &remap {
        let ne = mesh.halfedge_slots() / 2;
        let mut b2 = vec![false; ne];
        for (e, &b) in bev.iter().enumerate() {
            if b {
                let h = rm.halfedges[2 * e];
                if h != NONE {
                    b2[(h >> 1) as usize] = true;
                }
            }
        }
        bev = b2;
    }
    let m: &Mesh = mesh;
    let ne = m.halfedge_slots() / 2;
    let elen = |e: usize| {
        length(sub(
            m.pos[m.he[2 * e].from as usize],
            m.pos[m.he[2 * e + 1].from as usize],
        ))
    };
    let fnorm = m.face_normals();
    let d: Vec<f32> = (0..ne)
        .map(|e| {
            if !bev[e] {
                return 0.0;
            }
            match opts.width_mode {
                WidthMode::Offset => width,
                WidthMode::Width | WidthMode::Depth => {
                    // Interior angle between the faces: pi - dihedral.
                    let (f1, f2) = (m.he[2 * e].face, m.he[2 * e + 1].face);
                    let cd = dot(fnorm[f1 as usize], fnorm[f2 as usize]).clamp(-1.0, 1.0);
                    let half = 0.5 * (std::f32::consts::PI - cd.acos());
                    if opts.width_mode == WidthMode::Width {
                        width / (2.0 * half.sin()).max(1e-3)
                    } else {
                        width / half.cos().max(1e-3)
                    }
                }
                WidthMode::Percent => {
                    let h = 2 * e;
                    let hs = [
                        m.he[h].next,
                        m.he[h].prev,
                        m.he[h ^ 1].next,
                        m.he[h ^ 1].prev,
                    ];
                    let mean = hs.iter().map(|&x| elen((x >> 1) as usize)).sum::<f32>() / 4.0;
                    width / 100.0 * mean
                }
            }
        })
        .collect();
    let table = ProfileTable::new(profile, segments);
    let (nm, removed, nv, (c, n, varies)) = clamped(m, opts, |out, k| {
        let ds: Vec<f32> = d.iter().map(|x| x * k).collect();
        let o = edges::plan(
            out,
            &edges::EdgeBevel {
                bev: &bev,
                d: &ds,
                table: &table,
                clamp: opts.clamp_overlap,
            },
        );
        (o.clamp_factor, o.clamped_edges, o.clamp_varies)
    })?;
    let mut r = finish(mesh, nm, removed, nv, remap);
    r.bevelled_edges = count;
    r.skipped_edges = skipped;
    r.clamp_factor = c;
    r.clamped_edges = n.min(count);
    r.clamp_varies = varies;
    Ok(r)
}

/// Bevels (cuts off) `vertices` by `width`: each gets a patch with
/// `segments` rings whose sides are `profile`-shaped curves in the
/// surrounding faces. Dead, isolated and repeated vertices are skipped.
pub fn bevel_vertices(
    mesh: &mut Mesh,
    vertices: &[VertId],
    width: f32,
    segments: u32,
    profile: f32,
    opts: &BevelOptions,
) -> Result<BevelResult, BevelError> {
    check(width, segments, profile)?;
    let nv0 = mesh.vertex_slots();
    let mut sel = vec![false; nv0];
    for &v in vertices {
        if mesh.is_vertex_alive(v) && mesh.vertex_halfedge(v).is_some() {
            sel[v.index()] = true;
        }
    }
    let count = sel.iter().filter(|&&b| b).count();
    if count == 0 || width == 0.0 {
        return Ok(BevelResult {
            clamp_factor: 1.0,
            ..Default::default()
        });
    }
    let remap = compact_if_needed(mesh);
    if let Some(rm) = &remap {
        let mut s2 = vec![false; mesh.vertex_slots()];
        for (v, &b) in sel.iter().enumerate() {
            if b && rm.vertices[v] != NONE {
                s2[rm.vertices[v] as usize] = true;
            }
        }
        sel = s2;
    }
    let m: &Mesh = mesh;
    let table = ProfileTable::new(profile, segments);
    let pct = opts.width_mode == WidthMode::Percent;
    let dist = |e: usize, _v: u32| -> f32 {
        if pct {
            let l = length(sub(
                m.pos[m.he[2 * e].from as usize],
                m.pos[m.he[2 * e + 1].from as usize],
            ));
            width / 100.0 * l
        } else {
            width
        }
    };
    let (nm, removed, nv, (c, _, _)) = clamped(m, opts, |out, k| {
        let dk = |e: usize, v: u32| dist(e, v) * k;
        let c = verts::plan(
            out,
            &verts::VertBevel {
                sel: &sel,
                dist: &dk,
                table: &table,
                clamp: opts.clamp_overlap,
            },
        );
        (c, 0, false)
    })?;
    let mut r = finish(mesh, nm, removed, nv, remap);
    r.clamp_factor = c;
    Ok(r)
}
