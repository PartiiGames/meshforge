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
//! its faces' normals ([`corner_normals_with`]), and flat faces take their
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
//! API), not taken from its source.
//!
//! # Winding
//!
//! [`recalculate_normals`] makes the winding of each edge-connected region
//! consistent (two faces on an edge traverse it in opposite directions) and
//! points the region outwards: by the sign of its volume about its
//! centroid, or, for a flat region whose volume is zero, the way its
//! first face (lowest id) already points, as Blender 5.0.1 does (measured
//! through its Python API). [`flip_faces`] reverses faces. Faces are
//! connected through edges and also through open borders whose vertices sit
//! at exactly the same positions, so faces that an earlier import or flip
//! cut apart along an inconsistently wound edge are joined again once their
//! winding agrees.

use super::corner_normals::{corner_normals_with, NormalMode};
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

/// Adds the [`SHARP_FACE`] layer (every face smooth) if it is missing.
pub fn ensure_shading(m: &mut Mesh) {
    if m.attr(AttrDomain::Face, SHARP_FACE).is_none() {
        m.set_attr(
            AttrDomain::Face,
            SHARP_FACE,
            AttrData::I32(vec![0; m.face_slots()]),
        )
        .unwrap_or_else(|_| unreachable!("one value per face slot"));
    }
}

/// True if face `f` is flat-shaded (its [`SHARP_FACE`] value is non-zero).
pub fn is_flat(m: &Mesh, f: FaceId) -> bool {
    flat_layer(m).is_some_and(|l| l.get(f.index()).is_some_and(|&x| x != 0))
}

fn flat_layer(m: &Mesh) -> Option<&[i32]> {
    m.attr(AttrDomain::Face, SHARP_FACE)
        .and_then(|a| a.as_i32())
}

/// Sets faces flat (`flat = true`) or smooth; `None` = every face. Adds the
/// shading layer if needed. Returns how many faces changed.
pub fn set_flat(m: &mut Mesh, faces: Option<&[FaceId]>, flat: bool) -> usize {
    ensure_shading(m);
    if faces.is_none() && m.dead_f == 0 {
        // Every face slot is alive: count, then fill.
        let l = m
            .attr_mut(AttrDomain::Face, SHARP_FACE)
            .and_then(|a| a.as_i32_mut())
            .expect("ensured above");
        let changed = l.iter().filter(|&&x| (x != 0) != flat).count();
        l.fill(flat as i32);
        return changed;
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
    // libm: the same bits on native and wasm32 (std calls the platform libm).
    let c = libm::cosf(angle_deg.clamp(0.0, 180.0).to_radians());
    m.edges()
        .filter(|&e| {
            let (f1, f2) = (m.he[2 * e.index()].face, m.he[2 * e.index() + 1].face);
            f1 != NONE && f2 != NONE && dot(fnorm[f1 as usize], fnorm[f2 as usize]) + 1e-6 < c
        })
        .collect()
}

/// Hard edges of the shading state, by edge slot: sharp edges and every
/// edge of a flat face. Empty when the mesh has neither (so
/// [`corner_normals_with`] gives the plain mode's bits).
pub fn hard_edges(m: &Mesh) -> Vec<bool> {
    let flat = flat_layer(m).filter(|l| l.iter().any(|&x| x != 0));
    if flat.is_none() && m.sharp.is_empty() {
        return Vec::new();
    }
    let ne = m.he.len() / 2;
    let flat_face = |h: usize| {
        let x = m.he[h];
        x.from != DEAD && x.face != NONE && flat.is_some_and(|l| l[x.face as usize] != 0)
    };
    (0..ne)
        .map(|e| m.sharp_raw(e) || flat_face(2 * e) || flat_face(2 * e + 1))
        .collect()
}

/// Per-corner normals (indexed by half-edge slot) of `mode` that also honour
/// the shading state: sharp edges are hard and flat faces take their face
/// normal. Without shading state this is [`corner_normals`](super::corner_normals)
/// bit for bit.
pub fn shaded_corner_normals(m: &Mesh, mode: NormalMode) -> Vec<Vec3> {
    let hard = hard_edges(m);
    let mut out = corner_normals_with(m, mode, &hard);
    if let Some(l) = flat_layer(m).filter(|l| l.iter().any(|&x| x != 0)) {
        let fnorm = m.face_normals();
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

/// The normals an object shows, per corner: its custom normals (a corner or
/// vertex [`NORMAL`] layer) if it has them, else its shading state's
/// ([`shading_normals`]), else auto smooth at 30 degrees (the export
/// default of an object without shading).
pub fn effective_normals(m: &Mesh) -> Vec<Vec3> {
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
    if has_shading(m) {
        shading_normals(m)
    } else {
        shaded_corner_normals(m, NormalMode::Auto { angle_deg: 30.0 })
    }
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

/// Per vertex slot of `target`: the normal of `source`'s surface at the
/// nearest point (the source's [`effective_normals`] interpolated across
/// the nearest triangle of its nearest face). Zero for dead vertices or an
/// empty source.
#[cfg(feature = "command")]
pub fn nearest_surface_normals(target: &Mesh, source: &Mesh) -> Vec<Vec3> {
    let tris = source.triangulate();
    if tris.is_empty() {
        return vec![[0.0; 3]; target.vertex_slots()];
    }
    let idx: Vec<[u32; 3]> = tris
        .iter()
        .map(|t| t.map(|h| source.he[h.index()].from))
        .collect();
    let bvh = crate::weights::bvh::Bvh::new(&source.pos, &idx);
    let sn = effective_normals(source);
    collect(target.vertex_slots(), |v| {
        if target.v_he[v] == DEAD {
            return [0.0; 3];
        }
        let Some(hit) = bvh.closest_point(target.pos[v], f32::INFINITY) else {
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
}

/// Representative vertex per slot: boundary vertices at exactly the same
/// position share the lowest slot; others are themselves (`NONE` if dead).
fn weld_reps(m: &Mesh) -> Vec<u32> {
    use std::collections::HashMap;
    let mut map: HashMap<[u32; 3], u32, crate::hash::FxBuild> = HashMap::default();
    (0..m.v_he.len())
        .map(|v| {
            let h = m.v_he[v];
            if h == DEAD {
                return NONE;
            }
            if h == NONE || m.he[h as usize].face != NONE {
                return v as u32;
            }
            let key = m.pos[v].map(|x| (x + 0.0).to_bits());
            *map.entry(key).or_insert(v as u32)
        })
        .collect()
}

/// Face adjacency through welded edges: for each face corner `h`, the
/// neighbouring face across its edge and whether both traverse the edge in
/// the same direction (`None` on open borders and edges of 3+ faces).
fn neighbours(m: &Mesh, rep: &[u32]) -> Vec<Option<(u32, bool)>> {
    use std::collections::HashMap;
    let nh = m.he.len();
    let mut uses: HashMap<(u32, u32), (u32, u32), crate::hash::FxBuild> = HashMap::default();
    let mut nb: Vec<Option<(u32, bool)>> = vec![None; nh];
    let key = |h: usize| {
        let a = rep[m.he[h].from as usize];
        let b = rep[m.he[m.he[h].next as usize].from as usize];
        (a.min(b), a.max(b), a < b)
    };
    // Count uses; remember the first two.
    let mut count: HashMap<(u32, u32), u32, crate::hash::FxBuild> = HashMap::default();
    for h in 0..nh {
        let x = m.he[h];
        if x.from == DEAD || x.face == NONE {
            continue;
        }
        let (a, b, _) = key(h);
        let c = count.entry((a, b)).or_insert(0);
        *c += 1;
        if *c == 1 {
            uses.insert((a, b), (h as u32, NONE));
        } else if *c == 2 {
            uses.get_mut(&(a, b)).expect("first use").1 = h as u32;
        }
    }
    for ((a, b), (h1, h2)) in uses {
        if count[&(a, b)] != 2 || h2 == NONE {
            continue;
        }
        let (f1, f2) = (m.he[h1 as usize].face, m.he[h2 as usize].face);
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
    let remap = rebuild_flipped(m, &flip, &rep);
    OrientResult {
        flipped: n,
        regions: 0,
        remap: Some(remap),
    }
}

/// Reverses every face in place: each edge's two half-edges swap faces
/// (`h ^ 1` takes `h`'s face, next `prev(h) ^ 1`, prev `next(h) ^ 1`), so
/// vertex, edge and face ids stay; corner layers move to the reversed
/// corners (a face's corner at `v` is now `prev(h) ^ 1`), corner normals
/// are negated, vertex normals and tangents dropped (as the rebuild does).
fn flip_all_in_place(m: &mut Mesh) {
    // Boundary vertices keep a boundary half-edge as their outgoing one:
    // the twin of the boundary half-edge that came into them.
    let (he, v_he) = (&m.he, &m.v_he);
    let new_v_he = collect(v_he.len(), |v| {
        let h = v_he[v];
        if h < DEAD && he[h as usize].face == NONE {
            he[h as usize].prev ^ 1
        } else {
            h
        }
    });
    m.v_he = new_v_he;
    // A half-edge's new links come from its twin's old ones only, so each
    // pair is rewritten in place.
    fill_chunks(&mut m.he, 2, |_, pair| {
        let (a, b) = (pair[0], pair[1]);
        if a.from == DEAD || b.from == DEAD {
            return;
        }
        let turn =
            |own: crate::mesh::HalfEdge, twin: crate::mesh::HalfEdge| crate::mesh::HalfEdge {
                from: own.from,
                next: twin.prev ^ 1,
                prev: twin.next ^ 1,
                face: twin.face,
            };
        pair[0] = turn(a, b);
        pair[1] = turn(b, a);
    });
    for h in m.f_he.iter_mut() {
        if *h != DEAD {
            *h ^= 1;
        }
    }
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
    let remap = rebuild_flipped(m, &flip, &rep);
    OrientResult {
        flipped: n,
        regions,
        remap: Some(remap),
    }
}

/// Rebuilds `m` with the faces in `flip` reversed and the vertices welded
/// onto `rep`. Corner layers follow their corners (a flipped face's corner
/// normals are negated), face layers their faces; vertex layers and skin
/// weights come from the representative; stored tangents and vertex
/// normals are dropped. Seams and sharp edges are carried by vertex pair.
fn rebuild_flipped(m: &mut Mesh, flip: &[bool], rep: &[u32]) -> Remap {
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
    let pair_of = |e: EdgeId| {
        let (a, b) = m.edge_vertices(e);
        (vmap[a.index()], vmap[b.index()])
    };
    let seams: Vec<(u32, u32)> = m.seam_edges().into_iter().map(pair_of).collect();
    let sharp: Vec<(u32, u32)> = m.sharp_edges().into_iter().map(pair_of).collect();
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
    for (pairs, seam) in [(&seams, true), (&sharp, false)] {
        for &(a, b) in pairs.iter() {
            let (a, b) = (VertId(first[a as usize]), VertId(first[b as usize]));
            if let Some(h) = out.find_halfedge(a, b) {
                if seam {
                    out.set_seam(h.edge(), true);
                } else {
                    out.set_sharp(h.edge(), true);
                }
            }
        }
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
    remap
}

#[cfg(test)]
#[path = "shading_tests.rs"]
mod tests;
