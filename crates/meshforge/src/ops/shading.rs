//! Shading: flat and smooth faces, sharp edges, auto smooth by angle,
//! weighted normals, custom normals, consistent winding and flipping (the
//! normals tools of a modelling package).
//!
//! # Shading state
//!
//! A mesh carries its shading as data, the way a modelling package does:
//!
//! * a face layer [`SHARP_FACE`] (`I32`, non-zero = flat-shaded face);
//! * sharp edges ([`Mesh::is_sharp`]), hard wherever they are;
//! * optionally custom normals: a corner [`NORMAL`] layer.
//!
//! [`has_shading`] is true once any of the first two is present; the
//! command layer writes the face layer with every shading command, so an
//! object that was never given shading keeps the old export defaults.
//! [`shading_normals`] turns the state into per-corner normals: corners are
//! grouped into smooth fans across every interior edge that is neither
//! sharp nor next to a flat face, each fan takes the angle-weighted mean of
//! its faces' normals ([`corner_normals_with`](super::corner_normals_with)), and flat faces take their
//! own normal.
//!
//! # Weighted normals
//!
//! [`weighted_normals`] follows the documented behaviour of a Weighted
//! Normal modifier: within each fan (all faces around a vertex, or with
//! `keep_sharp` the fans between hard edges) every face contributes its
//! normal times a weight. The face's *value* is its area, its corner angle
//! at the vertex, or their product. Values are ranked from the largest
//! down; a value within `threshold` of the first value of the current rank
//! shares that rank, otherwise it opens the next one. A face of rank `r`
//! weighs `value * f^r`, where `f = 50 / weight` for `weight <= 50` and
//! `min(50 / weight, 2 / (weight - 50))` above it, so 50 weighs by value
//! alone, lower settings favour the smaller faces and higher ones the
//! larger. `weight` 100 keeps only the first rank and 1 only the last. The
//! curve was measured on Blender 5.0.1 as a black box (corner normals of a
//! three-face fan with known areas and angles, through the public Python
//! API), not taken from its source: at weights 51 and 52 the rank factor
//! is 50 / weight (0.980, 0.962), at 53 and 54 it is 2 / (weight - 50)
//! (0.667, 0.5), so the smaller of the two applies.
//!
//! # Winding
//!
//! [`recalculate_normals`] makes the winding of each edge-connected region
//! consistent (two faces on an edge traverse it in opposite directions) and
//! points the region outwards: by the sign of its volume about its
//! centroid, or, for a flat region whose volume is zero, the way its
//! first face (lowest id) already points, as Blender 5.0.1 does (measured
//! through its Python API). [`flip_faces`] reverses faces. Faces are
//! connected through edges and also through pairs of open borders at
//! exactly the same positions that both faces traverse in the same
//! direction (a half-edge mesh cannot join those, so an earlier import or
//! flip cut them apart): they are welded again once their winding agrees.
//! Borders that meet with consistent winding belong to shells that were
//! separate on input and stay separate.

use super::corner_normals::{corner_normals_fnorm, hard_cos, NormalMode};
use super::util::{acos_fast, collect, fill_chunks};
use crate::attr::{AttrData, AttrDomain, AttrLayers, NORMAL, SHARP_FACE, TANGENT};
use crate::handles::{EdgeId, FaceId, HalfEdgeId, VertId};
use crate::math::{dot, normalize, scale, sub, Point3, Vec3};
use crate::mesh::{Mesh, Remap, DEAD, NONE};

/// True if the mesh carries shading state: the [`SHARP_FACE`] face layer
/// or any sharp edge.
pub fn has_shading(m: &Mesh) -> bool {
    m.attr(AttrDomain::Face, SHARP_FACE).is_some() || m.has_sharp()
}

/// The angle (degrees) an object without shading state is auto smoothed
/// at on export ([`ExportNormals::Object`](crate::io::gltf::ExportNormals)
/// and [`effective_normals`]).
pub const DEFAULT_AUTO_SMOOTH_DEG: f32 = 30.0;

/// Adds the [`SHARP_FACE`] layer (every face smooth) if it is missing, and
/// nothing else. Use [`ensure_shading`] to start shading state on an object
/// without changing how it looks.
pub fn add_shading_layer(m: &mut Mesh) {
    if m.attr(AttrDomain::Face, SHARP_FACE).is_none() {
        m.set_attr(
            AttrDomain::Face,
            SHARP_FACE,
            AttrData::I32(vec![0; m.face_slots()]),
        )
        .unwrap_or_else(|_| unreachable!("one value per face slot"));
    }
}

/// Starts shading state without changing the look. An object without
/// shading state shows auto smooth at [`DEFAULT_AUTO_SMOOTH_DEG`]; this
/// marks exactly the edges that auto smooth makes hard as sharp (the same
/// test, so [`shading_normals`] then gives the same bits) and adds the
/// [`SHARP_FACE`] layer, every face smooth. On an object that already has
/// shading state it only adds a missing layer. Returns the edges marked.
pub fn ensure_shading(m: &mut Mesh) -> usize {
    if has_shading(m) {
        add_shading_layer(m);
        return 0;
    }
    let es = auto_hard_edges(m, DEFAULT_AUTO_SMOOTH_DEG);
    for &e in &es {
        m.set_sharp(e, true);
    }
    add_shading_layer(m);
    es.len()
}

/// Auto smooth by angle: every face smooth, every sharp flag cleared
/// unless `keep_sharp`, then the edges sharper than `angle_deg` (the test of
/// [`edges_sharper_than`]) marked sharp. Returns how many edges it marked.
pub fn shade_auto_smooth(m: &mut Mesh, angle_deg: f32, keep_sharp: bool) -> usize {
    let fnorm = m.face_normals();
    auto_smooth_fnorm(m, angle_deg, keep_sharp, &fnorm)
}

/// [`shade_auto_smooth`], then the resulting [`shading_normals`], with one
/// face-normal pass for both. Returns the edges marked and the normals.
pub fn shade_auto_smooth_normals(
    m: &mut Mesh,
    angle_deg: f32,
    keep_sharp: bool,
) -> (usize, Vec<Vec3>) {
    let fnorm = m.face_normals();
    let n = auto_smooth_fnorm(m, angle_deg, keep_sharp, &fnorm);
    // Every face is smooth now: the sharp flags are the hard edges.
    let out = corner_normals_fnorm(m, NormalMode::Smooth, &m.sharp, &fnorm);
    (n, out)
}

fn auto_smooth_fnorm(m: &mut Mesh, angle_deg: f32, keep_sharp: bool, fnorm: &[Vec3]) -> usize {
    set_flat(m, None, false);
    if !keep_sharp {
        m.clear_sharp();
    }
    let c = hard_cos(angle_deg);
    let ne = m.he.len() / 2;
    let he = &m.he;
    let marks: Vec<bool> = collect(ne, |e| {
        let (x, y) = (he[2 * e], he[2 * e + 1]);
        x.from != DEAD
            && x.face != NONE
            && y.face != NONE
            && dot(fnorm[x.face as usize], fnorm[y.face as usize]) + 1e-6 < c
    });
    if m.sharp.is_empty() {
        let n = marks.iter().filter(|&&b| b).count();
        if n > 0 {
            m.sharp = marks;
        }
        return n;
    }
    if m.sharp.len() < ne {
        m.sharp.resize(ne, false);
    }
    let mut n = 0;
    for (s, &b) in m.sharp.iter_mut().zip(&marks) {
        if b && !*s {
            *s = true;
            n += 1;
        }
    }
    n
}

/// Edges that [`NormalMode::Auto`] with `angle_deg` makes hard: interior
/// edges whose face normals differ by more than the angle, by the very test
/// [`corner_normals`](super::corner_normals) uses.
pub fn auto_hard_edges(m: &Mesh, angle_deg: f32) -> Vec<EdgeId> {
    let fnorm = m.face_normals();
    let c = hard_cos(angle_deg);
    m.edges()
        .filter(|&e| {
            let (f1, f2) = (m.he[2 * e.index()].face, m.he[2 * e.index() + 1].face);
            f1 != NONE && f2 != NONE && dot(fnorm[f1 as usize], fnorm[f2 as usize]) + 1e-6 < c
        })
        .collect()
}

/// Removes shading state: the [`SHARP_FACE`] layer and every sharp flag.
pub fn clear_shading(m: &mut Mesh) {
    m.remove_attr(AttrDomain::Face, SHARP_FACE);
    m.clear_sharp();
}

/// True if face `f` is flat-shaded (its [`SHARP_FACE`] value is non-zero).
pub fn is_flat(m: &Mesh, f: FaceId) -> bool {
    flat_layer(m).is_some_and(|l| l.get(f.index()).is_some_and(|&x| x != 0))
}

fn flat_layer(m: &Mesh) -> Option<&[i32]> {
    m.attr(AttrDomain::Face, SHARP_FACE)
        .and_then(|a| a.as_i32())
}

/// Sets faces flat (`flat = true`) or smooth; `None` = every face. With
/// `faces`, an object without shading state first gets it by
/// [`ensure_shading`] (so the other faces keep their look); for the whole
/// object only the layer is added (every face is set anyway). Returns how
/// many faces changed.
pub fn set_flat(m: &mut Mesh, faces: Option<&[FaceId]>, flat: bool) -> usize {
    if faces.is_none() {
        let n = m.face_slots();
        if m.attr(AttrDomain::Face, SHARP_FACE).is_none() {
            // A new layer holds the answer directly (all zeros is a
            // zeroed allocation: nothing to write).
            m.set_attr(AttrDomain::Face, SHARP_FACE, AttrData::I32(vec![flat as i32; n]))
                .unwrap_or_else(|_| unreachable!("one value per face slot"));
            return if flat { m.num_faces() } else { 0 };
        }
        if m.dead_f == 0 {
            // Every face slot is alive: count and write in one pass.
            let l = m
                .attr_mut(AttrDomain::Face, SHARP_FACE)
                .and_then(|a| a.as_i32_mut())
                .expect("checked above");
            let v = flat as i32;
            let mut changed = 0;
            for x in l.iter_mut() {
                changed += ((*x != 0) != flat) as usize;
                *x = v;
            }
            return changed;
        }
    } else {
        ensure_shading(m);
    }
    let ids: Vec<usize> = match faces {
        Some(fs) => fs
            .iter()
            .filter(|&&f| m.is_face_alive(f))
            .map(|f| f.index())
            .collect(),
        None => m.faces().map(|f| f.index()).collect(),
    };
    let l = m
        .attr_mut(AttrDomain::Face, SHARP_FACE)
        .and_then(|a| a.as_i32_mut())
        .expect("ensured above");
    let v = flat as i32;
    let mut changed = 0;
    for i in ids {
        if (l[i] != 0) != flat {
            changed += 1;
        }
        l[i] = v;
    }
    changed
}

/// Edges sharper than `angle_deg` (dihedral angle between the face
/// normals, the rule auto smooth uses). Open borders are never included.
pub fn edges_sharper_than(m: &Mesh, angle_deg: f32) -> Vec<EdgeId> {
    let fnorm = m.face_normals();
    let c = hard_cos(angle_deg);
    m.edges()
        .filter(|&e| {
            let (f1, f2) = (m.he[2 * e.index()].face, m.he[2 * e.index() + 1].face);
            f1 != NONE && f2 != NONE && dot(fnorm[f1 as usize], fnorm[f2 as usize]) + 1e-6 < c
        })
        .collect()
}

/// Hard edges of the shading state, by edge slot: sharp edges and every
/// edge of a flat face. Empty when the mesh has neither (so
/// [`corner_normals_with`](super::corner_normals_with) gives the plain mode's bits).
pub fn hard_edges(m: &Mesh) -> Vec<bool> {
    let flat = flat_layer(m).filter(|l| l.iter().any(|&x| x != 0));
    let Some(flat) = flat else {
        // Sharp edges alone: the flags are the hard edges (short is fine).
        return m.sharp.clone();
    };
    let ne = m.he.len() / 2;
    let flat_face = |h: usize| {
        let x = m.he[h];
        x.from != DEAD && x.face != NONE && flat[x.face as usize] != 0
    };
    collect(ne, |e| m.sharp_raw(e) || flat_face(2 * e) || flat_face(2 * e + 1))
}

/// Per-corner normals (indexed by half-edge slot) of `mode` that also honour
/// the shading state: sharp edges are hard and flat faces take their face
/// normal. Without shading state this is [`corner_normals`](super::corner_normals)
/// bit for bit.
pub fn shaded_corner_normals(m: &Mesh, mode: NormalMode) -> Vec<Vec3> {
    shaded_fnorm(m, mode, &m.face_normals())
}

/// [`shaded_corner_normals`] given the face normals.
fn shaded_fnorm(m: &Mesh, mode: NormalMode, fnorm: &[Vec3]) -> Vec<Vec3> {
    let flat = flat_layer(m).filter(|l| l.iter().any(|&x| x != 0));
    let mut out = match flat {
        None => corner_normals_fnorm(m, mode, &m.sharp, fnorm),
        Some(_) => corner_normals_fnorm(m, mode, &hard_edges(m), fnorm),
    };
    if let Some(l) = flat {
        for (h, n) in out.iter_mut().enumerate() {
            let x = m.he[h];
            if x.from != DEAD && x.face != NONE && l[x.face as usize] != 0 {
                *n = fnorm[x.face as usize];
            }
        }
    }
    out
}

/// The shading state's per-corner normals: smooth across every edge that is
/// not hard (see [`hard_edges`]), flat faces flat.
pub fn shading_normals(m: &Mesh) -> Vec<Vec3> {
    shaded_corner_normals(m, NormalMode::Smooth)
}

/// The normals an object shows, per corner, exactly as the default glTF
/// export ([`ExportNormals::Object`](crate::io::gltf::ExportNormals))
/// writes them: with shading state, its custom normals (a corner or vertex
/// [`NORMAL`] layer) if it has them, else [`shading_normals`]; without
/// shading state, auto smooth at [`DEFAULT_AUTO_SMOOTH_DEG`] (stored normals
/// that are not custom normals, such as an import's, are recomputed).
pub fn effective_normals(m: &Mesh) -> Vec<Vec3> {
    if !has_shading(m) {
        return shaded_corner_normals(
            m,
            NormalMode::Auto {
                angle_deg: DEFAULT_AUTO_SMOOTH_DEG,
            },
        );
    }
    if let Some(c) = m.attr(AttrDomain::Corner, NORMAL).and_then(|a| a.as_vec3()) {
        return c.to_vec();
    }
    if let Some(v) = m.attr(AttrDomain::Vertex, NORMAL).and_then(|a| a.as_vec3()) {
        return (0..m.he.len())
            .map(|h| {
                let x = m.he[h];
                if x.from == DEAD || x.face == NONE {
                    [0.0; 3]
                } else {
                    v[x.from as usize]
                }
            })
            .collect();
    }
    shading_normals(m)
}

// ---------------------------------------------------------------------------
// Weighted normals
// ---------------------------------------------------------------------------

/// What a face's weight in [`weighted_normals`] grows with.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WeightMode {
    /// The face's area.
    FaceArea,
    /// The face's corner angle at the vertex.
    CornerAngle,
    /// Area times corner angle.
    FaceAreaAngle,
}

/// Options of [`weighted_normals`].
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct WeightedNormalOptions {
    /// What the weights grow with.
    pub mode: WeightMode,
    /// 1..=100: 50 weighs by value alone, higher favours large values more,
    /// lower favours small ones (see the module docs).
    pub weight: u32,
    /// Values within this of their rank's first value share its rank.
    pub threshold: f32,
    /// Do not smooth across sharp edges or flat faces' edges.
    pub keep_sharp: bool,
}

impl Default for WeightedNormalOptions {
    fn default() -> Self {
        WeightedNormalOptions {
            mode: WeightMode::FaceArea,
            weight: 50,
            threshold: 0.01,
            keep_sharp: false,
        }
    }
}

fn find(parent: &mut [u32], mut x: u32) -> u32 {
    while parent[x as usize] != x {
        let p = parent[parent[x as usize] as usize];
        parent[x as usize] = p;
        x = p;
    }
    x
}

fn union(parent: &mut [u32], a: u32, b: u32) {
    let (ra, rb) = (find(parent, a), find(parent, b));
    if ra != rb {
        parent[ra.max(rb) as usize] = ra.min(rb);
    }
}

/// Smooth fans of corners: each face corner's fan id (its fan's lowest
/// half-edge slot), `NONE` for boundary and dead half-edges. Fans join
/// across interior edges that are not `hard`.
fn fans(m: &Mesh, hard: &[bool]) -> Vec<u32> {
    let nh = m.he.len();
    let face_of = |h: usize| {
        let x = m.he[h];
        x.from != DEAD && x.face != NONE
    };
    let mut parent: Vec<u32> = (0..nh as u32).collect();
    for e in 0..nh / 2 {
        let (h, t) = (2 * e, 2 * e + 1);
        if !face_of(h) || !face_of(t) || hard.get(e).copied().unwrap_or(false) {
            continue;
        }
        union(&mut parent, h as u32, m.he[t].next);
        union(&mut parent, t as u32, m.he[h].next);
    }
    (0..nh)
        .map(|h| {
            if face_of(h) {
                find(&mut parent, h as u32)
            } else {
                NONE
            }
        })
        .collect()
}

/// Corner angle of the face corner at half-edge `h` (radians).
fn corner_angle(m: &Mesh, h: usize) -> f32 {
    let x = m.he[h];
    let p = m.pos[x.from as usize];
    let a = normalize(sub(m.pos[m.he[h ^ 1].from as usize], p));
    let b = normalize(sub(m.pos[m.he[x.prev as usize].from as usize], p));
    acos_fast(dot(a, b).clamp(-1.0, 1.0))
}

/// Weighted per-corner normals (indexed by half-edge slot; zero on boundary
/// and dead half-edges), see the module docs. Deterministic: each fan is
/// summed in a fixed order in `f64`, fans in parallel with `rayon`.
pub fn weighted_normals(m: &Mesh, o: &WeightedNormalOptions) -> Vec<Vec3> {
    let nh = m.he.len();
    let fnorm = m.face_normals();
    let area: Vec<f64> = if o.mode == WeightMode::CornerAngle {
        Vec::new()
    } else {
        collect(m.face_slots(), |f| {
            if m.f_he[f] == DEAD {
                0.0
            } else {
                m.face_area(FaceId::new(f as u32)) as f64
            }
        })
    };
    let hard = if o.keep_sharp {
        hard_edges(m)
    } else {
        Vec::new()
    };
    let fan = fans(m, &hard);
    // Group corners by fan: counting sort on the fan id, members in
    // half-edge order.
    let mut start = vec![0u32; nh + 1];
    for &r in &fan {
        if r != NONE {
            start[r as usize + 1] += 1;
        }
    }
    for i in 0..nh {
        start[i + 1] += start[i];
    }
    let mut members = vec![0u32; start[nh] as usize];
    let mut fillp = start.clone();
    for (h, &r) in fan.iter().enumerate() {
        if r != NONE {
            members[fillp[r as usize] as usize] = h as u32;
            fillp[r as usize] += 1;
        }
    }
    let roots: Vec<u32> = (0..nh as u32).filter(|&h| fan[h as usize] == h).collect();
    let w = o.weight.clamp(1, 100);
    let f = if w <= 50 {
        50.0 / w as f64
    } else {
        (50.0 / w as f64).min(2.0 / (w - 50) as f64)
    };
    let thr = o.threshold.max(0.0) as f64;
    let fan_normals: Vec<Vec3> = collect(roots.len(), |i| {
        let r = roots[i] as usize;
        let mem = &members[start[r] as usize..start[r + 1] as usize];
        let mut vals: Vec<(f64, u32)> = mem
            .iter()
            .map(|&h| {
                let face = m.he[h as usize].face as usize;
                let v = match o.mode {
                    WeightMode::FaceArea => area[face],
                    WeightMode::CornerAngle => corner_angle(m, h as usize) as f64,
                    WeightMode::FaceAreaAngle => area[face] * corner_angle(m, h as usize) as f64,
                };
                (v, h)
            })
            .collect();
        vals.sort_by(|a, b| b.0.total_cmp(&a.0).then(a.1.cmp(&b.1)));
        let mut ranks = Vec::with_capacity(vals.len());
        let (mut anchor, mut rank) = (vals.first().map_or(0.0, |v| v.0), 0u32);
        for &(v, _) in &vals {
            if anchor - v > thr {
                rank += 1;
                anchor = v;
            }
            ranks.push(rank);
        }
        let last = rank;
        let mut acc = [0.0f64; 3];
        let mut fr = 1.0f64;
        let mut cur = 0u32;
        for (k, &(v, h)) in vals.iter().enumerate() {
            while cur < ranks[k] {
                fr *= f;
                cur += 1;
            }
            let wt = match w {
                100 => {
                    if ranks[k] == 0 {
                        v
                    } else {
                        0.0
                    }
                }
                1 => {
                    if ranks[k] == last {
                        v
                    } else {
                        0.0
                    }
                }
                _ => v * fr,
            };
            let n = fnorm[m.he[h as usize].face as usize];
            for (a, &x) in acc.iter_mut().zip(&n) {
                *a += x as f64 * wt;
            }
        }
        let l = (acc[0] * acc[0] + acc[1] * acc[1] + acc[2] * acc[2]).sqrt();
        if l > 0.0 && l.is_finite() {
            [
                (acc[0] / l) as f32,
                (acc[1] / l) as f32,
                (acc[2] / l) as f32,
            ]
        } else {
            [0.0; 3]
        }
    });
    let mut fan_of_root = vec![NONE; nh];
    for (i, &r) in roots.iter().enumerate() {
        fan_of_root[r as usize] = i as u32;
    }
    (0..nh)
        .map(|h| {
            let r = fan[h];
            if r == NONE {
                return [0.0; 3];
            }
            let n = fan_normals[fan_of_root[r as usize] as usize];
            if n == [0.0; 3] {
                fnorm[m.he[h].face as usize]
            } else {
                n
            }
        })
        .collect()
}

// ---------------------------------------------------------------------------
// Custom normals
// ---------------------------------------------------------------------------

/// Writes custom normals: corners of `faces` (`None` = all) get `normal(h)`
/// (normalised; a zero result keeps the corner's current normal), the other
/// corners keep [`effective_normals`]. Stores them as the corner [`NORMAL`]
/// layer, drops a vertex [`NORMAL`] layer and stored tangents, and adds the
/// shading layer. Returns the number of corners set.
pub fn set_custom_normals(
    m: &mut Mesh,
    faces: Option<&[FaceId]>,
    normal: impl Fn(HalfEdgeId) -> Vec3,
) -> usize {
    let mut base = effective_normals(m);
    let fs: Vec<FaceId> = match faces {
        Some(fs) => fs.iter().copied().filter(|&f| m.is_face_alive(f)).collect(),
        None => m.faces().collect(),
    };
    let mut n = 0;
    for f in fs {
        for h in m.face_halfedges(f) {
            let v = normalize(normal(h));
            if v != [0.0; 3] {
                base[h.index()] = v;
                n += 1;
            }
        }
    }
    m.remove_attr(AttrDomain::Vertex, NORMAL);
    m.remove_attr(AttrDomain::Corner, TANGENT);
    m.remove_attr(AttrDomain::Vertex, TANGENT);
    m.set_attr(AttrDomain::Corner, NORMAL, AttrData::Vec3(base))
        .unwrap_or_else(|_| unreachable!("one value per half-edge slot"));
    ensure_shading(m);
    n
}

/// Per corner (half-edge slot) of `target`: the normal of `source`'s
/// surface near the corner, the source's [`effective_normals`] (per corner,
/// so its hard edges stay hard) interpolated across its nearest triangle.
/// Each corner looks from its vertex nudged a thousandth of the way towards
/// its face's centroid, so the corners of a vertex on a crease each find
/// the source face on their own side. Zero for boundary or dead half-edges
/// and for an empty source.
#[cfg(feature = "command")]
pub fn nearest_surface_normals(target: &Mesh, source: &Mesh) -> Vec<Vec3> {
    let nh = target.he.len();
    let tris = source.triangulate();
    if tris.is_empty() {
        return vec![[0.0; 3]; nh];
    }
    let idx: Vec<[u32; 3]> = tris
        .iter()
        .map(|t| t.map(|h| source.he[h.index()].from))
        .collect();
    let bvh = crate::weights::bvh::Bvh::new(&source.pos, &idx);
    let sn = effective_normals(source);
    let centroid = collect(target.face_slots(), |f| {
        if target.f_he[f] == DEAD {
            [0.0; 3]
        } else {
            target.face_centroid(FaceId::new(f as u32))
        }
    });
    collect(nh, |h| {
        let x = target.he[h];
        if x.from == DEAD || x.face == NONE {
            return [0.0; 3];
        }
        let p = target.pos[x.from as usize];
        let q = crate::math::add(p, scale(sub(centroid[x.face as usize], p), 1e-3));
        let Some(hit) = bvh.closest_point(q, f32::INFINITY) else {
            return [0.0; 3];
        };
        let t = &tris[hit.tri as usize];
        let mut n = [0.0; 3];
        for (tk, &b) in t.iter().zip(&hit.bary) {
            n = crate::math::add(n, scale(sn[tk.index()], b));
        }
        normalize(n)
    })
}

// ---------------------------------------------------------------------------
// Winding
// ---------------------------------------------------------------------------

/// What [`recalculate_normals`] or [`flip_faces`] did.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct OrientResult {
    /// Faces whose winding was reversed.
    pub flipped: usize,
    /// Edge-connected regions looked at.
    pub regions: usize,
    /// Set if the mesh was rebuilt (vertices welded along rejoined borders,
    /// every id renumbered); `None` if nothing changed.
    pub remap: Option<Remap>,
    /// Faces the rebuild dropped as degenerate (fewer than three distinct
    /// corners once rejoined borders were welded).
    pub dropped: usize,
}

/// Representative vertex per slot (`NONE` if dead). Only open borders
/// whose winding conflicts are welded: two border edges at exactly the same
/// positions whose faces traverse them in the same direction (a half-edge
/// mesh cannot join those, so an import or an earlier flip left them cut
/// apart). Their end vertices share the lowest slot; every other vertex is
/// itself, so shells that merely touch (borders at the same positions,
/// wound consistently) stay separate.
fn weld_reps(m: &Mesh) -> Vec<u32> {
    use std::collections::HashMap;
    let nv = m.v_he.len();
    let mut rep: Vec<u32> = (0..nv)
        .map(|v| if m.v_he[v] == DEAD { NONE } else { v as u32 })
        .collect();
    let key = |v: u32| m.pos[v as usize].map(|x| (x + 0.0).to_bits());
    // Border edges by their two end positions (unordered): the face
    // half-edge (twin of the border half-edge) and its direction.
    type Key = ([u32; 3], [u32; 3]);
    let mut by_pos: HashMap<Key, (u32, u32), crate::hash::FxBuild> = HashMap::default();
    let mut pairs: Vec<(u32, u32, Key)> = Vec::new();
    for h in 0..m.he.len() {
        let x = m.he[h];
        if x.from == DEAD || x.face != NONE || m.he[h ^ 1].face == NONE {
            continue;
        }
        let t = (h ^ 1) as u32;
        let (a, b) = (key(m.he[t as usize].from), key(x.from));
        if a == b {
            continue;
        }
        let k = if a < b { (a, b) } else { (b, a) };
        let e = by_pos.entry(k).or_insert((t, 0));
        e.1 += 1;
        if e.1 == 2 {
            pairs.push((e.0, t, k));
        }
    }
    for (t0, t1, k) in pairs {
        if by_pos[&k].1 != 2 {
            continue; // three or more borders there: ambiguous, left alone
        }
        let (a0, b0) = (m.he[t0 as usize].from, m.he[(t0 ^ 1) as usize].from);
        let (a1, b1) = (m.he[t1 as usize].from, m.he[(t1 ^ 1) as usize].from);
        // Same direction (a conflict): a0 sits on a1 and b0 on b1.
        if key(a0) != key(a1) {
            continue;
        }
        for (u, v) in [(a0, a1), (b0, b1)] {
            let (ru, rv) = (find(&mut rep, u), find(&mut rep, v));
            if ru != rv {
                rep[ru.max(rv) as usize] = ru.min(rv);
            }
        }
    }
    (0..nv)
        .map(|v| if rep[v] == NONE { NONE } else { find(&mut rep, v as u32) })
        .collect()
}

/// Face adjacency: for each face corner `h`, the neighbouring face across
/// its edge and whether both traverse the edge in the same direction
/// (`None` on open borders and edges of 3+ faces). Interior edges are read
/// from the twins (always opposite directions); open borders are paired
/// through the welded vertices `rep` (see [`weld_reps`]).
fn neighbours(m: &Mesh, rep: &[u32]) -> Vec<Option<(u32, bool)>> {
    use std::collections::HashMap;
    let nh = m.he.len();
    let he = &m.he;
    let mut nb: Vec<Option<(u32, bool)>> = collect(nh, |h| {
        let (x, t) = (he[h], he[h ^ 1]);
        (x.from != DEAD && x.face != NONE && t.face != NONE && t.face != x.face)
            .then_some((t.face, false))
    });
    // Open borders: the face half-edge of each, by its welded end pair.
    let key = |h: usize| {
        let a = rep[he[h].from as usize];
        let b = rep[he[h ^ 1].from as usize];
        (a.min(b), a.max(b), a < b)
    };
    let mut uses: HashMap<(u32, u32), (u32, u32, u32), crate::hash::FxBuild> = HashMap::default();
    for h in 0..nh {
        let x = he[h];
        if x.from == DEAD || x.face == NONE || he[h ^ 1].face != NONE {
            continue;
        }
        let (a, b, _) = key(h);
        let e = uses.entry((a, b)).or_insert((h as u32, NONE, 0));
        e.2 += 1;
        if e.2 == 2 {
            e.1 = h as u32;
        }
    }
    let mut pairs: Vec<(u32, u32)> = uses
        .into_values()
        .filter(|&(_, h2, n)| n == 2 && h2 != NONE)
        .map(|(h1, h2, _)| (h1, h2))
        .collect();
    pairs.sort_unstable();
    for (h1, h2) in pairs {
        let (f1, f2) = (he[h1 as usize].face, he[h2 as usize].face);
        if f1 == f2 {
            continue;
        }
        let same = key(h1 as usize).2 == key(h2 as usize).2;
        nb[h1 as usize] = Some((f2, same));
        nb[h2 as usize] = Some((f1, same));
    }
    nb
}

/// Edges (welded by position along open borders) used by exactly two faces
/// that traverse them in the same direction: 0 when the winding is
/// consistent.
pub fn winding_conflicts(m: &Mesh) -> usize {
    let rep = weld_reps(m);
    neighbours(m, &rep)
        .iter()
        .filter(|n| n.is_some_and(|(_, same)| same))
        .count()
        / 2
}

/// Reverses the winding of `faces` (`None` = every face). Returns the
/// count and the remap of the rebuild (see [`OrientResult`]).
pub fn flip_faces(m: &mut Mesh, faces: Option<&[FaceId]>) -> OrientResult {
    flip_faces_as(m, faces, false)
}

/// [`flip_faces`], with the edge marks as `old_marks` says (see
/// [`rebuild_flipped`]).
pub(crate) fn flip_faces_as(
    m: &mut Mesh,
    faces: Option<&[FaceId]>,
    old_marks: bool,
) -> OrientResult {
    if faces.is_none() {
        // Every face: reversed in place, nothing renumbered.
        let n = m.num_faces();
        if n > 0 {
            flip_all_in_place(m);
        }
        return OrientResult {
            flipped: n,
            ..Default::default()
        };
    }
    let mut flip = vec![false; m.face_slots()];
    match faces {
        Some(fs) => {
            for &f in fs {
                if m.is_face_alive(f) {
                    flip[f.index()] = true;
                }
            }
        }
        None => {
            for f in m.faces() {
                flip[f.index()] = true;
            }
        }
    }
    let n = flip.iter().filter(|&&b| b).count();
    if n == 0 {
        return OrientResult::default();
    }
    if n == m.num_faces() {
        // Every face: reversed in place, nothing renumbered.
        flip_all_in_place(m);
        return OrientResult {
            flipped: n,
            ..Default::default()
        };
    }
    let rep = weld_reps(m);
    let (remap, dropped) = rebuild_flipped(m, &flip, &rep, old_marks);
    OrientResult {
        flipped: n,
        regions: 0,
        remap: Some(remap),
        dropped,
    }
}

/// Reverses every face in place: each edge's two half-edges swap faces
/// (`h ^ 1` takes `h`'s face, next `prev(h) ^ 1`, prev `next(h) ^ 1`), so
/// vertex, edge and face ids stay; corner layers move to the reversed
/// corners (a face's corner at `v` is now `prev(h) ^ 1`), corner normals
/// are negated, vertex normals and tangents dropped (as the rebuild does).
fn flip_all_in_place(m: &mut Mesh) {
    use core::sync::atomic::{AtomicBool, Ordering};
    // A half-edge's new links come from its twin's old ones only, so each
    // pair is rewritten in place.
    let open = AtomicBool::new(false);
    fill_chunks(&mut m.he, 4096, |_, block| {
        let mut border = false;
        for pair in block.chunks_exact_mut(2) {
            let (a, b) = (pair[0], pair[1]);
            if a.from == DEAD || b.from == DEAD {
                continue;
            }
            border |= a.face == NONE || b.face == NONE;
            pair[0].next = b.prev ^ 1;
            pair[0].prev = b.next ^ 1;
            pair[0].face = b.face;
            pair[1].next = a.prev ^ 1;
            pair[1].prev = a.next ^ 1;
            pair[1].face = a.face;
        }
        if border {
            open.store(true, Ordering::Relaxed);
        }
    });
    // Boundary vertices keep a boundary half-edge as their outgoing one.
    // Their stored half-edge h was a boundary one, so its twin now is: the
    // new boundary half-edge leaving the vertex follows that twin (it is
    // the twin of the boundary half-edge that came into the vertex). On a
    // closed mesh nothing changes.
    if open.load(Ordering::Relaxed) {
        let he = &m.he;
        for h in m.v_he.iter_mut() {
            if *h < DEAD && he[(*h ^ 1) as usize].face == NONE {
                *h = he[(*h ^ 1) as usize].next;
            }
        }
    }
    fill_chunks(&mut m.f_he, 4096, |_, block| {
        for h in block.iter_mut() {
            if *h != DEAD {
                *h ^= 1;
            }
        }
    });
    // Corner data: the new corner g (a face half-edge) is the old corner
    // next(g ^ 1), which is the new prev(g) ^ 1; boundary half-edges get
    // the default value (as a built mesh's do).
    if !m.cattrs.layers.is_empty() {
        let src: Vec<u32> = collect(m.he.len(), |g| {
            let x = m.he[g];
            if x.from == DEAD {
                g as u32
            } else if x.face == NONE {
                u32::MAX
            } else {
                x.prev ^ 1
            }
        });
        m.cattrs.gather(&src);
        if let Some(n) = m
            .attr_mut(AttrDomain::Corner, NORMAL)
            .and_then(|a| a.as_vec3_mut())
        {
            for x in n.iter_mut() {
                *x = scale(*x, -1.0);
            }
        }
    }
    m.remove_attr(AttrDomain::Vertex, NORMAL);
    m.remove_attr(AttrDomain::Corner, TANGENT);
    m.remove_attr(AttrDomain::Vertex, TANGENT);
}

/// Makes the winding of `faces` (`None` = every face) consistent and points
/// each edge-connected region outwards, or inwards with `inside` (see the
/// module docs). Only rebuilds when a face turns.
pub fn recalculate_normals(m: &mut Mesh, inside: bool, faces: Option<&[FaceId]>) -> OrientResult {
    recalculate_normals_as(m, inside, faces, false)
}

/// [`recalculate_normals`], with the edge marks as `old_marks` says (see
/// [`rebuild_flipped`]).
pub(crate) fn recalculate_normals_as(
    m: &mut Mesh,
    inside: bool,
    faces: Option<&[FaceId]>,
    old_marks: bool,
) -> OrientResult {
    let nf = m.face_slots();
    let mut allowed = vec![false; nf];
    match faces {
        Some(fs) => {
            for &f in fs {
                if m.is_face_alive(f) {
                    allowed[f.index()] = true;
                }
            }
        }
        None => {
            for f in m.faces() {
                allowed[f.index()] = true;
            }
        }
    }
    let rep = weld_reps(m);
    let nb = neighbours(m, &rep);
    let mut rel = vec![false; nf];
    let mut seen = vec![false; nf];
    let mut flip = vec![false; nf];
    let mut regions = 0;
    let mut stack = Vec::new();
    let mut comp = Vec::new();
    for seed in 0..nf {
        if !allowed[seed] || seen[seed] {
            continue;
        }
        regions += 1;
        comp.clear();
        seen[seed] = true;
        stack.push(seed as u32);
        while let Some(f) = stack.pop() {
            comp.push(f);
            for h in m.face_halfedges(FaceId::new(f)) {
                if let Some((g, same)) = nb[h.index()] {
                    let g = g as usize;
                    if allowed[g] && !seen[g] {
                        seen[g] = true;
                        rel[g] = rel[f as usize] ^ same;
                        stack.push(g as u32);
                    }
                }
            }
        }
        // Outwards: the signed volume about the region's centroid.
        let mut c = [0.0f64; 3];
        let mut k = 0usize;
        for &f in &comp {
            for h in m.face_halfedges(FaceId::new(f)) {
                let p = m.pos[m.he[h.index()].from as usize];
                for (cj, &x) in c.iter_mut().zip(&p) {
                    *cj += x as f64;
                }
                k += 1;
            }
        }
        for x in c.iter_mut() {
            *x /= k.max(1) as f64;
        }
        let (mut vol, mut mag) = (0.0f64, 0.0f64);
        let mut ring: Vec<[f64; 3]> = Vec::new();
        for &f in &comp {
            ring.clear();
            ring.extend(m.face_halfedges(FaceId::new(f)).map(|h| {
                let p = m.pos[m.he[h.index()].from as usize];
                [p[0] as f64 - c[0], p[1] as f64 - c[1], p[2] as f64 - c[2]]
            }));
            let mut fv = 0.0;
            for i in 1..ring.len().saturating_sub(1) {
                let (a, b, d) = (ring[0], ring[i], ring[i + 1]);
                let cr = [
                    b[1] * d[2] - b[2] * d[1],
                    b[2] * d[0] - b[0] * d[2],
                    b[0] * d[1] - b[1] * d[0],
                ];
                let t = a[0] * cr[0] + a[1] * cr[1] + a[2] * cr[2];
                fv += t;
                mag += t.abs();
            }
            vol += if rel[f as usize] { -fv } else { fv };
        }
        let invert = if vol.abs() > 1e-6 * mag && mag > 0.0 {
            vol < 0.0
        } else {
            // Flat: keep the winding of the region's first face (the seed,
            // `rel` false), as Blender 5.0.1 does (measured as a black box).
            false
        };
        for &f in &comp {
            flip[f as usize] = rel[f as usize] ^ invert ^ inside;
        }
    }
    let n = flip.iter().filter(|&&b| b).count();
    if n == 0 {
        return OrientResult {
            regions,
            ..Default::default()
        };
    }
    let (remap, dropped) = rebuild_flipped(m, &flip, &rep, old_marks);
    OrientResult {
        flipped: n,
        regions,
        remap: Some(remap),
        dropped,
    }
}

/// Rebuilds `m` with the faces in `flip` reversed and the vertices welded
/// onto `rep`. Corner layers follow their corners (a flipped face's corner
/// normals are negated), face layers their faces; vertex layers and skin
/// weights come from the representative; stored tangents and vertex
/// normals are dropped. Seams and sharp edges are carried by vertex pair, to
/// every edge a pair now has; with `old_marks`, the rule up to 0.7.1, only to
/// one between the first copies of its vertices, if there is one.
/// Returns the remap and the number of faces dropped as degenerate.
fn rebuild_flipped(m: &mut Mesh, flip: &[bool], rep: &[u32], old_marks: bool) -> (Remap, usize) {
    let nv = m.v_he.len();
    let mut new_id = vec![NONE; nv];
    let mut root_slot: Vec<u32> = Vec::new();
    for v in 0..nv {
        if rep[v] == v as u32 {
            new_id[v] = root_slot.len() as u32;
            root_slot.push(v as u32);
        }
    }
    let vmap: Vec<u32> = (0..nv)
        .map(|v| {
            if rep[v] == NONE {
                NONE
            } else {
                new_id[rep[v] as usize]
            }
        })
        .collect();
    let mut corners: Vec<u32> = Vec::with_capacity(m.he.len() / 2 + 8);
    let mut corner_he: Vec<u32> = Vec::with_capacity(corners.capacity());
    let mut offsets: Vec<u32> = vec![0];
    let mut face_src: Vec<u32> = Vec::new();
    for f in 0..m.f_he.len() {
        let h0 = m.f_he[f];
        if h0 == DEAD {
            continue;
        }
        let mut h = h0;
        loop {
            corners.push(vmap[m.he[h as usize].from as usize]);
            corner_he.push(h);
            h = if flip[f] {
                m.he[h as usize].prev
            } else {
                m.he[h as usize].next
            };
            if h == h0 {
                break;
            }
        }
        offsets.push(corners.len() as u32);
        face_src.push(f as u32);
    }
    let positions: Vec<Point3> = root_slot.iter().map(|&v| m.pos[v as usize]).collect();
    let (mut out, report) = Mesh::from_flat_polygons(&positions, &corners, &offsets)
        .expect("indices and positions come from a valid mesh");
    let vsrc: Vec<u32> = report
        .vertex_origin
        .iter()
        .map(|&i| root_slot[i as usize])
        .collect();
    let csrc: Vec<u32> = report
        .corner_origin
        .iter()
        .map(|&c| {
            if c == NONE {
                NONE
            } else {
                corner_he[c as usize]
            }
        })
        .collect();
    let fsrc: Vec<u32> = report
        .face_origin
        .iter()
        .map(|&i| face_src[i as usize])
        .collect();
    let gather = |l: &AttrLayers, src: &[u32]| AttrLayers {
        layers: l
            .layers
            .iter()
            .map(|(n, d)| (n.clone(), d.gather(src)))
            .collect(),
    };
    out.vattrs = gather(&m.vattrs, &vsrc);
    out.cattrs = gather(&m.cattrs, &csrc);
    out.fattrs = gather(&m.fattrs, &fsrc);
    out.weights = m.weights.as_ref().map(|w| w.gather(&vsrc));
    out.remove_attr(AttrDomain::Vertex, NORMAL);
    out.remove_attr(AttrDomain::Corner, TANGENT);
    out.remove_attr(AttrDomain::Vertex, TANGENT);
    let flipped_corner: Vec<bool> = (0..out.he.len())
        .map(|h| {
            let x = out.he[h];
            x.face != NONE && x.from != DEAD && flip[fsrc[x.face as usize] as usize]
        })
        .collect();
    if let Some(n) = out
        .attr_mut(AttrDomain::Corner, NORMAL)
        .and_then(|a| a.as_vec3_mut())
    {
        for (h, x) in n.iter_mut().enumerate() {
            if flipped_corner[h] {
                *x = scale(*x, -1.0);
            }
        }
    }
    // New vertex of each representative (its first copy).
    let mut first = vec![NONE; root_slot.len()];
    for (nvx, &o) in report.vertex_origin.iter().enumerate() {
        if first[o as usize] == NONE {
            first[o as usize] = nvx as u32;
        }
    }
    if old_marks {
        for (edges, seam) in [(m.seam_edges(), true), (m.sharp_edges(), false)] {
            for e in edges {
                let (a, b) = m.edge_vertices(e);
                let new = |v: VertId| VertId(first[vmap[v.index()] as usize]);
                let Some(h) = out.find_halfedge(new(a), new(b)) else {
                    continue;
                };
                if seam {
                    out.set_seam(h.edge(), true);
                } else {
                    out.set_sharp(h.edge(), true);
                }
            }
        }
    } else if m.has_seams() || m.has_sharp() {
        super::merge::carry_edge_flags(m, &vmap, &report.vertex_origin, &mut out);
    }
    let mut faces = vec![NONE; m.f_he.len()];
    for (nf, &i) in report.face_origin.iter().enumerate() {
        faces[face_src[i as usize] as usize] = nf as u32;
    }
    let remap = Remap {
        vertices: vmap
            .iter()
            .map(|&r| if r == NONE { NONE } else { first[r as usize] })
            .collect(),
        halfedges: Vec::new(),
        faces,
    };
    *m = out;
    (remap, report.dropped_faces.len())
}

#[cfg(test)]
#[path = "shading_tests.rs"]
mod tests;
