//! Spin and screw (Blender's Spin and Screw tools, from its manual): sweep
//! a region of faces around an axis in steps, like extruding it again and
//! again while it turns.
//!
//! The region's border edges sweep into walls of quads, one per step; the
//! region itself ends up at the last step (the end cap). A region that is a
//! whole loose part also keeps a reversed copy at the start (the start
//! cap), so a flat profile becomes a closed solid; a region attached to
//! other faces stays attached through its walls, like extrude. A full turn
//! with no offset joins the last step to the first (no caps): a ring.
//! Vertices on the axis are not copied (the walls next to them become
//! triangles), except when screwing. Screw is spin with an `offset` along
//! the axis per full turn.
//!
//! A loose region swept against its face normals would come out inside
//! out; its new faces are flipped so the solid faces outwards (seams stay
//! on their edges). Each connected group of the region (faces sharing a
//! vertex) is decided on its own: a selection with one loose profile and
//! one patch attached to other faces caps and flips only the loose one. Positions
//! are rotated in f64 with libm's `sin`/`cos` (the same bits on every
//! target).

use super::rebuild::{rebuild, Soup, Src};
use crate::handles::{FaceId, VertId};
use crate::math::{Point3, Scalar};
use crate::mesh::{Mesh, DEAD, NONE};

/// Most steps [`spin`] accepts.
pub const MAX_SPIN_STEPS: u32 = 4096;

/// Options of [`spin`].
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SpinOptions {
    /// Point on the axis.
    pub center: Point3,
    /// Axis direction (normalised internally; must not be zero).
    pub axis: [Scalar; 3],
    /// Total angle in degrees (sign = direction, right-handed about `axis`;
    /// Blender's Spin turns the other way for the same sign).
    pub angle_deg: Scalar,
    /// Steps along the angle (>= 1).
    pub steps: u32,
    /// Distance along the axis per full turn (screw); 0 for spin.
    pub offset: Scalar,
    /// On a full turn with no offset, join the last step to the first
    /// (Blender's Auto Merge, on by default).
    pub merge_full_turn: bool,
}

impl Default for SpinOptions {
    fn default() -> Self {
        SpinOptions {
            center: [0.0; 3],
            axis: [0.0, 1.0, 0.0],
            angle_deg: 360.0,
            steps: 12,
            offset: 0.0,
            merge_full_turn: true,
        }
    }
}

/// Why [`spin`] refused.
#[derive(Clone, Debug, PartialEq)]
pub enum SpinError {
    /// No live faces given.
    EmptyRegion,
    /// The axis has zero length or is not finite.
    BadAxis,
    /// `steps` is 0 or above [`MAX_SPIN_STEPS`].
    BadSteps(u32),
    /// The angle is 0 or not finite.
    BadAngle,
    /// The faces (or one connected group of them) have no border to sweep:
    /// they close up, like a whole closed shell.
    NoBorder,
}

impl std::fmt::Display for SpinError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            SpinError::EmptyRegion => write!(f, "no faces to spin"),
            SpinError::BadAxis => write!(f, "the axis must be a non-zero, finite vector"),
            SpinError::BadSteps(s) => {
                write!(f, "steps must be in 1..={MAX_SPIN_STEPS}, got {s}")
            }
            SpinError::BadAngle => write!(f, "the angle must be finite and not 0"),
            SpinError::NoBorder => write!(
                f,
                "the faces have no open border to sweep (they form a closed shell); spin a profile, or some of the faces"
            ),
        }
    }
}
impl std::error::Error for SpinError {}

/// What [`spin`] made. The mesh is rebuilt: ids change.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct SpinResult {
    /// Old vertex slot -> its vertex at the first step (`None`: deleted).
    pub vertex_map: Vec<Option<VertId>>,
    /// Old face slot -> its face (unselected faces), or its end cap
    /// (region faces; `None` on a joined full turn, where the region is
    /// gone).
    pub face_map: Vec<Option<FaceId>>,
    /// The end cap faces (the region at its last step); empty on a joined
    /// full turn.
    pub end_faces: Vec<FaceId>,
    /// Wall faces made.
    pub walls: usize,
    /// A connected group of the region (faces sharing a vertex) was a
    /// loose part: it got a start cap. Each group is decided on its own.
    pub start_cap: bool,
    /// A group's last step was joined to its first (full turn).
    pub joined: bool,
    /// A loose group's new faces were flipped so its solid faces outwards.
    pub flipped: bool,
    /// Region vertices on the axis (not copied).
    pub on_axis: usize,
}

fn rotate(p: [f64; 3], c: [f64; 3], k: [f64; 3], ang: f64, shift: f64) -> Point3 {
    let v = [p[0] - c[0], p[1] - c[1], p[2] - c[2]];
    let (s, co) = (libm::sin(ang), libm::cos(ang));
    let kv = [
        k[1] * v[2] - k[2] * v[1],
        k[2] * v[0] - k[0] * v[2],
        k[0] * v[1] - k[1] * v[0],
    ];
    let kd = k[0] * v[0] + k[1] * v[1] + k[2] * v[2];
    let mut out = [0.0 as Scalar; 3];
    for i in 0..3 {
        out[i] = (c[i] + v[i] * co + kv[i] * s + k[i] * kd * (1.0 - co) + k[i] * shift) as Scalar;
    }
    out
}

/// The rotation [`rotate`] applies about the unit axis `k`, as a matrix
/// (Rodrigues), for offsets.
fn rotation_matrix(k: [f64; 3], ang: f64) -> [[f32; 3]; 3] {
    let (s, co) = (libm::sin(ang), libm::cos(ang));
    let cross = [[0.0, -k[2], k[1]], [k[2], 0.0, -k[0]], [-k[1], k[0], 0.0]];
    core::array::from_fn(|i| {
        core::array::from_fn(|j| {
            let id = if i == j { 1.0 } else { 0.0 };
            (co * id + s * cross[i][j] + (1.0 - co) * k[i] * k[j]) as f32
        })
    })
}

/// Reverses a face's corners `(vertex, source, edge)`, keeping each edge's
/// source: the edge leaving corner i (to corner i - 1 once reversed) is
/// the one that left corner i - 1 before.
fn reverse_corners(c: &mut [(u32, Src, u32)]) {
    let n = c.len();
    if n == 0 {
        return;
    }
    let last = c[n - 1].2;
    for i in (1..n).rev() {
        c[i].2 = c[i - 1].2;
    }
    c[0].2 = last;
    c.reverse();
}

/// Spins (or screws) the region `faces` around the axis; see the module
/// docs.
pub fn spin(mesh: &mut Mesh, faces: &[FaceId], opts: &SpinOptions) -> Result<SpinResult, SpinError> {
    let a = opts.axis.map(|x| x as f64);
    let len = (a[0] * a[0] + a[1] * a[1] + a[2] * a[2]).sqrt();
    if !(len.is_finite() && len > 0.0) {
        return Err(SpinError::BadAxis);
    }
    let k = a.map(|x| x / len);
    if opts.steps == 0 || opts.steps > MAX_SPIN_STEPS {
        return Err(SpinError::BadSteps(opts.steps));
    }
    if !(opts.angle_deg.is_finite() && opts.angle_deg != 0.0) || !opts.offset.is_finite() {
        return Err(SpinError::BadAngle);
    }
    let nf = mesh.face_slots();
    let mut in_region = vec![false; nf];
    let mut region: Vec<u32> = Vec::new();
    for f in faces {
        if mesh.is_face_alive(*f) && !in_region[f.index()] {
            in_region[f.index()] = true;
            region.push(f.raw());
        }
    }
    if region.is_empty() {
        return Err(SpinError::EmptyRegion);
    }
    region.sort_unstable();
    let steps = opts.steps as usize;
    let c = opts.center.map(|x| x as f64);
    let ang = (opts.angle_deg as f64).to_radians();
    let turn_shift = opts.offset as f64 * (opts.angle_deg.abs() as f64 / 360.0);
    // Region border half-edges (inside a region face; the other side is
    // not in the region).
    let mut border: Vec<u32> = Vec::new();
    for &f in &region {
        for h in mesh.face_halfedges(FaceId(f)) {
            let g = mesh.he[(h.raw() ^ 1) as usize].face;
            if g == NONE || !in_region[g as usize] {
                border.push(h.raw());
            }
        }
    }
    if border.is_empty() {
        return Err(SpinError::NoBorder);
    }
    let nv = mesh.vertex_slots();
    let mut in_rv = vec![false; nv];
    let mut on_border = vec![false; nv];
    for &f in &region {
        for v in mesh.face_vertices(FaceId(f)) {
            in_rv[v.index()] = true;
        }
    }
    // Components of the region (faces sharing a vertex), each decided on
    // its own: a loose one gets caps, a flip and a full-turn join; one
    // attached to other faces gets none of them.
    let mut uf: Vec<u32> = (0..nv as u32).collect();
    fn root(uf: &mut [u32], mut v: u32) -> u32 {
        while uf[v as usize] != v {
            let p = uf[uf[v as usize] as usize];
            uf[v as usize] = p;
            v = p;
        }
        v
    }
    for &f in &region {
        let mut vs = mesh.face_vertices(FaceId(f));
        let first = vs.next().expect("live face").raw();
        for v in vs {
            let (a, b) = (root(&mut uf, first), root(&mut uf, v.raw()));
            if a != b {
                uf[a.max(b) as usize] = a.min(b);
            }
        }
    }
    // comp[v]: component number of region vertex v (in order of first
    // region face), NONE elsewhere.
    let mut comp = vec![NONE; nv];
    let mut comp_of_root = vec![NONE; nv];
    let mut ncomp = 0u32;
    for &f in &region {
        for v in mesh.face_vertices(FaceId(f)) {
            let r = root(&mut uf, v.raw()) as usize;
            if comp_of_root[r] == NONE {
                comp_of_root[r] = ncomp;
                ncomp += 1;
            }
            comp[v.index()] = comp_of_root[r];
        }
    }
    let ncomp = ncomp as usize;
    let face_comp = |f: u32| comp[mesh.face_vertices(FaceId(f)).next().expect("live").index()];
    let mut c_attached = vec![false; ncomp];
    let mut c_border = vec![false; ncomp];
    for &h in &border {
        let ci = comp[mesh.he[h as usize].from as usize] as usize;
        c_border[ci] = true;
        if mesh.he[(h ^ 1) as usize].face != NONE {
            c_attached[ci] = true;
        }
    }
    // A component with no border is a closed shell: nothing to sweep.
    if c_border.iter().any(|&b| !b) {
        return Err(SpinError::NoBorder);
    }
    // A full turn joins only a loose component: an attached one would put
    // three faces on its border edges.
    let full_turn = opts.merge_full_turn
        && opts.offset == 0.0
        && opts.steps >= 3
        && ((opts.angle_deg.abs() - 360.0).abs() <= 1e-4);
    let c_joined: Vec<bool> = c_attached.iter().map(|&a| full_turn && !a).collect();
    let c_start_cap: Vec<bool> = (0..ncomp).map(|i| !c_attached[i] && !c_joined[i]).collect();
    for &h in &border {
        on_border[mesh.he[h as usize].from as usize] = true;
    }
    let on_axis: Vec<bool> = (0..nv)
        .map(|v| {
            if !in_rv[v] || opts.offset != 0.0 {
                return false;
            }
            let p = mesh.pos[v].map(|x| x as f64);
            let d = [p[0] - c[0], p[1] - c[1], p[2] - c[2]];
            let t = d[0] * k[0] + d[1] * k[1] + d[2] * k[2];
            let r2 = d[0] * d[0] + d[1] * d[1] + d[2] * d[2] - t * t;
            let scale = 1.0 + d[0].abs() + d[1].abs() + d[2].abs();
            r2.max(0.0).sqrt() <= 1e-6 * scale
        })
        .collect();
    // Loose component: decide the winding from the sweep direction against
    // its area normal at its centroid.
    let mut c_n = vec![[0.0f64; 3]; ncomp];
    let mut c_ctr = vec![[0.0f64; 3]; ncomp];
    let mut c_area = vec![0.0f64; ncomp];
    for &f in &region {
        let ci = face_comp(f) as usize;
        let fn_ = mesh.face_newell(FaceId(f)).map(|x| x as f64);
        let fa = (fn_[0] * fn_[0] + fn_[1] * fn_[1] + fn_[2] * fn_[2]).sqrt();
        let fc = mesh.face_centroid(FaceId(f)).map(|x| x as f64);
        for i in 0..3 {
            c_n[ci][i] += fn_[i];
            c_ctr[ci][i] += fc[i] * fa;
        }
        c_area[ci] += fa;
    }
    let c_flipped: Vec<bool> = (0..ncomp)
        .map(|ci| {
            if c_attached[ci] {
                return false;
            }
            let (n, area) = (c_n[ci], c_area[ci]);
            let ctr = c_ctr[ci].map(|x| x / area.max(1e-300));
            let r = [ctr[0] - c[0], ctr[1] - c[1], ctr[2] - c[2]];
            let dir = if ang >= 0.0 { 1.0 } else { -1.0 };
            let sweep = [
                dir * (k[1] * r[2] - k[2] * r[1]) + k[0] * turn_shift / ang.abs(),
                dir * (k[2] * r[0] - k[0] * r[2]) + k[1] * turn_shift / ang.abs(),
                dir * (k[0] * r[1] - k[1] * r[0]) + k[2] * turn_shift / ang.abs(),
            ];
            sweep[0] * n[0] + sweep[1] * n[1] + sweep[2] * n[2] < 0.0
        })
        .collect();
    let joined = c_joined.iter().any(|&b| b);
    let start_cap = c_start_cap.iter().any(|&b| b);
    let flipped = c_flipped.iter().any(|&b| b);
    let mut res = SpinResult {
        vertex_map: vec![None; nv],
        face_map: vec![None; nf],
        start_cap,
        joined,
        flipped,
        on_axis: on_axis.iter().filter(|&&b| b).count(),
        ..Default::default()
    };
    // Soup: every live vertex at step 0, then copies per step.
    let mut soup = Soup::with_capacity(nv * 2, mesh.num_halfedges() * 2, nf * 2);
    let mut ring0 = vec![NONE; nv];
    for v in 0..nv {
        if mesh.v_he[v] < DEAD {
            ring0[v] = soup.vertex(mesh.pos[v], Src::copy(v as u32));
        }
    }
    // ring[s][v] for s in 1..=steps: border vertices on every step, the
    // other region vertices on the last one only; a joined component's
    // last step is step 0.
    let mut ring: Vec<Vec<u32>> = vec![Vec::new(); steps + 1];
    // (soup vertex, step) of every rotated copy, to turn shape-key offsets.
    let mut moved: Vec<(u32, usize)> = Vec::new();
    for (s, r) in ring.iter_mut().enumerate().skip(1) {
        *r = vec![NONE; nv];
        let t = s as f64 / steps as f64;
        for v in 0..nv {
            if !in_rv[v] || (s == steps && c_joined[comp[v] as usize]) {
                continue;
            }
            if on_axis[v] {
                r[v] = ring0[v];
            } else if on_border[v] || s == steps {
                let p = mesh.pos[v].map(|x| x as f64);
                let q = rotate(p, c, k, ang * t, turn_shift * t);
                r[v] = soup.vertex(q, Src::copy(v as u32));
                moved.push((r[v], s));
            }
        }
    }
    let at = |s: usize, v: u32| -> u32 {
        if s == 0 || (s == steps && c_joined[comp[v as usize] as usize]) {
            ring0[v as usize]
        } else {
            ring[s][v as usize]
        }
    };
    let from = |h: u32| mesh.he[h as usize].from;
    // Unselected faces, as they are.
    for f in mesh.faces() {
        if in_region[f.index()] {
            continue;
        }
        for h in mesh.face_halfedges(f) {
            soup.corner(ring0[from(h.raw()) as usize], Src::copy(h.raw()), h.raw());
        }
        soup.face(f.raw());
    }
    let first_new = soup.num_faces();
    // Walls: border half-edge a -> b gives [a(s-1), b(s-1), b(s), a(s)].
    let mut ids: Vec<(u32, Src, u32)> = Vec::with_capacity(4);
    for &h in &border {
        let hn = mesh.he[h as usize].next;
        let (va, vb) = (from(h), from(hn));
        let f = mesh.he[h as usize].face;
        let flip = c_flipped[comp[va as usize] as usize];
        for s in 1..=steps {
            ids.clear();
            let bottom = if s == 1 { h } else { NONE };
            ids.push((at(s - 1, va), Src::copy(h), bottom));
            ids.push((at(s - 1, vb), Src::copy(hn), NONE));
            ids.push((at(s, vb), Src::copy(hn), NONE));
            ids.push((at(s, va), Src::copy(h), NONE));
            // Axis vertices repeat: drop the repeats (cyclically).
            let mut i = 0;
            while ids.len() > 1 && i < ids.len() {
                let j = (i + 1) % ids.len();
                if ids[i].0 == ids[j].0 {
                    ids.remove(j);
                } else {
                    i += 1;
                }
            }
            if ids.len() < 3 {
                continue;
            }
            if flip {
                reverse_corners(&mut ids);
            }
            for &(v, src, e) in &ids {
                soup.corner(v, src, e);
            }
            soup.face(f);
            res.walls += 1;
        }
    }
    // End cap: the region at its last step.
    let mut end_soup_faces: Vec<usize> = Vec::new();
    for &f in &region {
        let ci = face_comp(f) as usize;
        if c_joined[ci] {
            continue;
        }
        let mut corners: Vec<(u32, Src, u32)> = mesh
            .face_halfedges(FaceId(f))
            .map(|h| (at(steps, from(h.raw())), Src::copy(h.raw()), h.raw()))
            .collect();
        if c_flipped[ci] {
            reverse_corners(&mut corners);
        }
        for (v, src, e) in corners {
            soup.corner(v, src, e);
        }
        end_soup_faces.push(soup.num_faces());
        soup.face(f);
    }
    // Start cap: a loose region, reversed (facing back along the sweep).
    for &f in &region {
        let ci = face_comp(f) as usize;
        if !c_start_cap[ci] {
            continue;
        }
        let mut corners: Vec<(u32, Src, u32)> = mesh
            .face_halfedges(FaceId(f))
            .map(|h| (ring0[from(h.raw()) as usize], Src::copy(h.raw()), h.raw()))
            .collect();
        if !c_flipped[ci] {
            reverse_corners(&mut corners);
        }
        for (v, src, e) in corners {
            soup.corner(v, src, e);
        }
        soup.face(f);
    }
    // Step-0 vertices of a region that moved away (or of a joined turn)
    // are left unused: drop them.
    let vmap = soup.drop_unused_vertices();
    let (mut out, rep) = rebuild(mesh, &soup);
    // Shape-key offsets turn with their copies (the axis shift moves
    // positions only).
    if crate::shape_keys::has_offsets(&out) && !moved.is_empty() {
        let mut step_of = vec![0usize; soup.pos.len()];
        for &(sv, st) in &moved {
            let n = vmap[sv as usize];
            if n != NONE {
                step_of[n as usize] = st;
            }
        }
        let mut by_step: Vec<Vec<u32>> = vec![Vec::new(); steps + 1];
        for (o, &sv) in rep.vertex_origin.iter().enumerate() {
            let st = step_of[sv as usize];
            if st > 0 {
                by_step[st].push(o as u32);
            }
        }
        for (st, vs) in by_step.iter().enumerate().skip(1) {
            if !vs.is_empty() {
                let lin = rotation_matrix(k, ang * st as f64 / steps as f64);
                crate::shape_keys::transform_offsets(&mut out, &lin, Some(vs));
            }
        }
    }
    // Maps.
    let mut soup_v_src = vec![NONE; soup.pos.len()];
    for v in 0..nv {
        if ring0[v] != NONE && vmap[ring0[v] as usize] != NONE {
            soup_v_src[vmap[ring0[v] as usize] as usize] = v as u32;
        }
    }
    for (o, &sv) in rep.vertex_origin.iter().enumerate() {
        let s = soup_v_src[sv as usize];
        if s != NONE && res.vertex_map[s as usize].is_none() {
            res.vertex_map[s as usize] = Some(VertId(o as u32));
        }
    }
    let mut soup_to_out = vec![NONE; soup.num_faces()];
    for (o, &sf) in rep.face_origin.iter().enumerate() {
        soup_to_out[sf as usize] = o as u32;
    }
    for (o, &sf) in rep.face_origin.iter().enumerate() {
        if (sf as usize) < first_new {
            let src = soup.fsrc[sf as usize] as usize;
            res.face_map[src] = Some(FaceId(o as u32));
        }
    }
    for &sf in &end_soup_faces {
        let o = soup_to_out[sf];
        if o != NONE {
            res.face_map[soup.fsrc[sf] as usize] = Some(FaceId(o));
            res.end_faces.push(FaceId(o));
        }
    }
    *mesh = out;
    Ok(res)
}

/// Faces [`spin`] makes for a region with `region_faces` faces whose border
/// has `border_edges` edges, `others` faces outside it: an upper bound for
/// budgets.
pub fn predict_spin_faces(others: u64, region_faces: u64, border_edges: u64, steps: u64) -> u64 {
    others
        .saturating_add(border_edges.saturating_mul(steps))
        .saturating_add(region_faces.saturating_mul(2))
}

#[cfg(test)]
mod tests;
