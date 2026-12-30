//! Mesh booleans (union, difference, intersection) of closed meshes.
//!
//! ```
//! use meshforge::Mesh;
//! use meshforge::ops::{boolean, BooleanOp, BooleanOptions};
//! let a = Mesh::cube(2.0);
//! let mut b = Mesh::cube(2.0);
//! for p in b.positions_mut() { p[0] += 1.0; }
//! let u = boolean(&a, &b, BooleanOp::Union, &BooleanOptions::default()).unwrap();
//! u.validate().unwrap();
//! assert!(u.boundary_loops().is_empty());
//! ```
//!
//! # Method
//!
//! A mesh-arrangement approach in the spirit of Zhou, Grinspun, Zorin and
//! Jacobson, "Mesh Arrangements for Solid Geometry" (SIGGRAPH 2016), with
//! the exact-but-filtered implicit-point arithmetic of Attene ("Indirect
//! Predicates for Geometric Constructions", CAD 2020) and Cherchi et al.
//! ("Interactive and Robust Mesh Booleans", SIGGRAPH Asia 2022):
//!
//! 1. **Snap**: both operands are mapped by one power-of-two scale onto an
//!    integer grid with `|x| <= 2^28` (float32 coordinates within a factor 32
//!    of the largest stay exact). All later decisions are exact integer
//!    arithmetic on these coordinates; there is no epsilon anywhere.
//! 2. **Intersect**: a BVH broad phase, then an exact triangle/triangle test
//!    per candidate pair (including coplanar overlap). Each intersection point
//!    is a homogeneous point `X / W` named by the simplices it lies on, so
//!    every triangle that sees the same point gets the same vertex.
//! 3. **Re-triangulate** every intersected triangle with its points and
//!    segments (exact constrained triangulation, `cdt.rs`).
//! 4. **Classify** each patch of sub-triangles (connected without crossing
//!    the other surface) as inside, outside, or coplanar with the same or
//!    opposite orientation, by an exact local test at an intersection edge
//!    (the dihedral wedge of the other mesh there), or by exact ray parity
//!    for patches that never touch the other mesh.
//! 5. **Assemble** the kept patches (B's flipped for a difference), keeping
//!    faces nobody cut as the original polygons, and carry every attribute
//!    layer across (corner layers interpolated barycentrically on split faces).
//!
//! 6. **Clean up slivers** left by rounding to float32: zero-length edges
//!    are collapsed and zero-area caps flipped (`cleanup.rs`), so the result
//!    passes `validate`; the clean-up is dropped if it cannot keep the mesh
//!    closed and manifold.
//!
//! The output is closed and manifold whenever both inputs are closed (each
//! vertex has a disk neighbourhood; where two solids touch along an edge or
//! at a vertex, that edge/vertex is duplicated rather than shared by four
//! faces). New vertex positions are rounded to float32 at the end.
//!
//! Inputs must be closed (no boundary edges) and are expected to be free of
//! self-intersections; a self-intersecting operand that makes two
//! intersection segments cross inside one triangle gives
//! [`BooleanError::SelfIntersecting`] instead of a broken mesh.

mod assemble;
mod cdt;
mod classify;
mod cleanup;
mod exact;
mod input;
mod intersect;
#[cfg(test)]
mod tests;

use crate::handles::HalfEdgeId;
use crate::hash::FxBuild;
use crate::mesh::triangles::Rule;
use crate::mesh::{BuildError, Mesh, NONE};
use crate::ops::util::join;
use exact::{cmp_coord, HPoint};
use input::Operand;
use intersect::{Ctx, Key, Loc};
use std::collections::HashMap;
use std::fmt;

/// Which boolean.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum BooleanOp {
    /// Everything in A or B.
    Union,
    /// Everything in A and not in B (`A − B`).
    Difference,
    /// Everything in both A and B.
    Intersection,
}

impl BooleanOp {
    /// `"union"`, `"difference"` or `"intersection"`.
    pub fn as_str(self) -> &'static str {
        match self {
            BooleanOp::Union => "union",
            BooleanOp::Difference => "difference",
            BooleanOp::Intersection => "intersection",
        }
    }
}

/// Options for [`boolean`].
#[derive(Clone, Debug, PartialEq)]
pub struct BooleanOptions {
    /// Output only triangles. Default `false`: faces no intersection touched
    /// keep their original polygon (quads stay quads); only cut faces are
    /// re-triangulated.
    pub triangulate_all: bool,
    /// Improve the shape of new triangles with Delaunay flips (default `true`).
    pub delaunay: bool,
    /// Refuse with [`BooleanError::BudgetExceeded`] if a rigorous upper bound
    /// on the output face count exceeds this. The bound is the triangle
    /// count of both operands plus 12 per intersection point record. The
    /// operands' triangles are checked before any work, and the intersection
    /// pass stops as soon as its records push the bound over the limit, so
    /// the limit also bounds the memory of the intersection pass (dense,
    /// overlapping or coplanar inputs can otherwise make up to
    /// `tris(A) · tris(B)` points), and its time for triangle pairs that make
    /// points. Pairs whose boxes overlap but that do not cross make no points
    /// and are not counted, so they can still cost about `tris(A) · tris(B)`
    /// exact tests. Results are unchanged whenever the limit is not hit.
    /// `None` (default): no limit.
    pub max_faces: Option<usize>,
}

impl Default for BooleanOptions {
    fn default() -> Self {
        BooleanOptions {
            triangulate_all: false,
            delaunay: true,
            max_faces: None,
        }
    }
}

/// Which operand an error refers to.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BooleanOperand {
    /// The first mesh.
    A,
    /// The second mesh.
    B,
}

impl fmt::Display for BooleanOperand {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            BooleanOperand::A => "A",
            BooleanOperand::B => "B",
        })
    }
}

/// Why a boolean failed.
#[derive(Clone, Debug, PartialEq)]
pub enum BooleanError {
    /// An operand has boundary edges (it is not a closed surface).
    NotClosed {
        /// Which operand.
        operand: BooleanOperand,
        /// Number of boundary edges.
        boundary_edges: usize,
    },
    /// An operand has a NaN or infinite position.
    NonFinite {
        /// Which operand.
        operand: BooleanOperand,
    },
    /// Two intersection segments crossed inside one triangle: an operand
    /// intersects itself.
    SelfIntersecting,
    /// The output could exceed `max_faces`.
    BudgetExceeded {
        /// Upper bound on the output face count. A refusal before any work
        /// reports the operands' triangle count. Every refusal from the
        /// intersection pass reports the smallest strict bound above `limit`
        /// (the operands' triangles plus 12 per point record, one record
        /// over the cap), the same with any thread count: a lower bound on
        /// the real one.
        estimated_faces: usize,
        /// The limit.
        limit: usize,
    },
    /// The output could not be built (more elements than 32-bit handles).
    Build(BuildError),
}

impl fmt::Display for BooleanError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            BooleanError::NotClosed {
                operand,
                boundary_edges,
            } => write!(
                f,
                "operand {operand} is not closed ({boundary_edges} boundary edges); booleans need watertight meshes"
            ),
            BooleanError::NonFinite { operand } => {
                write!(f, "operand {operand} has a non-finite vertex position")
            }
            BooleanError::SelfIntersecting => {
                write!(f, "an operand intersects itself; booleans need non-self-intersecting meshes")
            }
            BooleanError::BudgetExceeded {
                estimated_faces,
                limit,
            } => write!(
                f,
                "the result could have up to {estimated_faces} faces (limit {limit})"
            ),
            BooleanError::Build(e) => write!(f, "{e}"),
        }
    }
}
impl std::error::Error for BooleanError {}

/// Counters from one boolean.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct BooleanStats {
    /// Triangle pairs whose boxes overlapped.
    pub pairs_tested: usize,
    /// Distinct intersection points created (not counting input vertices).
    pub new_points: usize,
    /// Input triangles that were re-triangulated.
    pub split_triangles: usize,
    /// Upper bound on output faces used for the `max_faces` check.
    pub face_bound: usize,
    /// Vertices welded by the sliver clean-up (zero-length edges collapsed
    /// after rounding to float32).
    pub slivers_collapsed: usize,
    /// Zero-area triangles removed by the sliver clean-up (edge flips).
    pub slivers_flipped: usize,
    /// Zero-volume shells (films where the solids only touch) removed by
    /// the clean-up.
    pub films_removed: usize,
}

/// A boolean result with warnings and counters.
#[derive(Clone, Debug)]
pub struct BooleanOutput {
    /// The result (compact: no tombstones).
    pub mesh: Mesh,
    /// Non-fatal notes, e.g. that the operands did not overlap, so the result
    /// is one operand unchanged or empty.
    pub warnings: Vec<String>,
    /// Counters.
    pub stats: BooleanStats,
}

/// Cheap estimate of the output face count, for refusing a boolean before
/// any work (`O(1)`, reads only face counts).
///
/// It is `faces(a) + faces(b) + 8 · ceil(sqrt(tris(a) · tris(b)))`, with
/// `tris` the triangle count after triangulating polygons. The first two
/// terms bound the faces that survive unchanged; the last is an allowance for
/// re-triangulated faces along the intersection curve, which for ordinary
/// solids grows like the square root of the face counts. It is an estimate,
/// not a hard bound: a strict bound is quadratic (`tris(a)·tris(b)`) and
/// useless for budgeting. [`BooleanOptions::max_faces`] applies a strict bound
/// during the intersection pass, before re-triangulating.
pub fn predict_faces(a: &Mesh, b: &Mesh) -> usize {
    let (ta, tb) = (input::tri_count(a), input::tri_count(b));
    let cross = ((ta as f64) * (tb as f64)).sqrt().ceil() as usize;
    a.num_faces() + b.num_faces() + 8 * cross
}

/// Computes `a op b`. See the [module docs](self).
pub fn boolean(
    a: &Mesh,
    b: &Mesh,
    op: BooleanOp,
    opts: &BooleanOptions,
) -> Result<Mesh, BooleanError> {
    boolean_with_report(a, b, op, opts).map(|o| o.mesh)
}

/// A boolean cutter's faces with no material (`-1`, or no material layer)
/// take the target's most used material, so a drilled hole's walls match
/// the object it was drilled into. Faces with their own material keep it.
/// The cutter object itself is not changed (this runs on a copy).
#[cfg(feature = "modifiers")]
pub(crate) fn cutter_takes_target_material(target: &Mesh, cutter: &mut Mesh) {
    use crate::attr::{AttrData, AttrDomain, MATERIAL};
    let Some(t) = target
        .attr(AttrDomain::Face, MATERIAL)
        .and_then(|a| a.as_i32())
    else {
        return;
    };
    let mut tally: Vec<(i32, usize)> = Vec::new();
    for f in target.faces() {
        let m = t[f.raw() as usize];
        if m < 0 {
            continue;
        }
        match tally.iter_mut().find(|(k, _)| *k == m) {
            Some((_, n)) => *n += 1,
            None => tally.push((m, 1)),
        }
    }
    // Most used; ties go to the lowest material index.
    let Some(&(main, _)) = tally
        .iter()
        .max_by(|a, b| a.1.cmp(&b.1).then(b.0.cmp(&a.0)))
    else {
        return;
    };
    let n = cutter.face_slots();
    if cutter.attr(AttrDomain::Face, MATERIAL).is_none() {
        let _ = cutter.set_attr(AttrDomain::Face, MATERIAL, AttrData::I32(vec![-1; n]));
    }
    if let Some(layer) = cutter
        .attr_mut(AttrDomain::Face, MATERIAL)
        .and_then(|a| a.as_i32_mut())
    {
        for m in layer.iter_mut().filter(|m| **m < 0) {
            *m = main;
        }
    }
}

/// Inserted points and constraints of one triangle.
#[derive(Default)]
struct TriWork {
    /// (point id, location on this triangle's mesh).
    pts: Vec<(u32, Loc)>,
    segs: Vec<[u32; 2]>,
}

/// The re-triangulation of one mesh.
pub(crate) struct SubMesh {
    /// Sub-triangles as point ids.
    pub tris: Vec<[u32; 3]>,
    /// Source input triangle of each sub-triangle.
    pub src: Vec<u32>,
    /// Sub-triangles of input triangle t: `off[t]..off[t+1]`.
    pub off: Vec<u32>,
    /// True if input triangle t was re-triangulated (gained points).
    pub split: Vec<bool>,
    /// Edges lying on the other mesh's surface, as `(min << 32) | max`.
    pub cut: std::collections::HashSet<u64, FxBuild>,
}

#[inline]
pub(crate) fn ekey(u: u32, v: u32) -> u64 {
    ((u.min(v) as u64) << 32) | u.max(v) as u64
}

fn find(uf: &mut [u32], mut x: u32) -> u32 {
    while uf[x as usize] != x {
        let p = uf[x as usize];
        uf[x as usize] = uf[p as usize];
        x = p;
    }
    x
}

/// Like [`boolean`], also returning warnings and counters.
pub fn boolean_with_report(
    a: &Mesh,
    b: &Mesh,
    op: BooleanOp,
    opts: &BooleanOptions,
) -> Result<BooleanOutput, BooleanError> {
    let first = attempt(a, b, op, opts, false)?;
    Ok(without_holes(first, a, b, op, || {
        attempt(a, b, op, opts, true)
    }))
}

/// `first`, or if that has holes, what `again` makes.
///
/// A triangle without area along a side (a face with a corner between two
/// others) is cut in other points than the face behind that side; `again` has
/// none. It counts if it is closed and about as large as `first`. Else
/// `first` stays, with a warning.
fn without_holes(
    mut first: BooleanOutput,
    a: &Mesh,
    b: &Mesh,
    op: BooleanOp,
    again: impl FnOnce() -> Result<BooleanOutput, BooleanError>,
) -> BooleanOutput {
    let open = |m: &Mesh| m.he.iter().filter(|h| h.face == NONE).count();
    let n = open(&first.mesh);
    if n == 0 {
        return first;
    }
    if !Rule::keeps_reversed() {
        if let Ok(o) = again() {
            if open(&o.mesh) == 0 && as_large(&o.mesh, &first.mesh, a, b, op) {
                return o;
            }
        }
    }
    first.warnings.push(format!(
        "boolean {}: the result has holes ({n} open edges): an operand passes through itself, or the outline of one of its faces crosses itself",
        op.as_str()
    ));
    first
}

/// Whether closed `m` has the volume that `op` can give, and the one of
/// `first`, which has holes: each closed by a fan round its middle. That is
/// off by less than the fan's area times twice its thickness, so not at all
/// for a flat hole. The least and the most that `op` can give (nothing was
/// cut, or all) only count if `first` says so, too.
fn as_large(m: &Mesh, first: &Mesh, a: &Mesh, b: &Mesh, op: BooleanOp) -> bool {
    let holes = first.boundary_loops();
    if holes.is_empty() || m.num_faces() == 0 {
        return false;
    }
    let from = |h: HalfEdgeId| first.pos[first.from_vertex(h).index()].map(f64::from);
    let o = from(holes[0][0]);
    let sub = |a: [f64; 3], b: [f64; 3]| [a[0] - b[0], a[1] - b[1], a[2] - b[2]];
    let dot = |a: [f64; 3], b: [f64; 3]| a[0] * b[0] + a[1] * b[1] + a[2] * b[2];
    let cross = |a: [f64; 3], b: [f64; 3]| {
        [
            a[1] * b[2] - a[2] * b[1],
            a[2] * b[0] - a[0] * b[2],
            a[0] * b[1] - a[1] * b[0],
        ]
    };
    let volume = |m: &Mesh| {
        let six = m.to_triangles().iter().fold(0.0, |s, t| {
            let [a, b, c] = t.map(|v| sub(m.pos[v as usize].map(f64::from), o));
            s + dot(a, cross(b, c))
        });
        six / 6.0
    };
    let [v, mut was, va, vb] = [m, first, a, b].map(volume);
    let near = 1e-5 * (va.abs() + vb.abs());
    let mut off = near;
    for hole in &holes {
        let k = hole.len() as f64;
        let mid = (hole.iter()).fold([0.0; 3], |s, &h| {
            let p = sub(from(h), o);
            [s[0] + p[0] / k, s[1] + p[1] / k, s[2] + p[2] / k]
        });
        let at = |i: usize| sub(sub(from(hole[i % hole.len()]), o), mid);
        // Twice the fan's area, as a vector and in all.
        let (mut n, mut area) = ([0.0; 3], 0.0);
        for i in 0..hole.len() {
            let x = cross(at(i), at(i + 1));
            n = [n[0] + x[0], n[1] + x[1], n[2] + x[2]];
            area += dot(x, x).sqrt();
        }
        was += dot(mid, n) / 6.0;
        let len = dot(n, n).sqrt();
        let thick = (0..hole.len()).fold(0.0f64, |most, i| {
            let p = at(i);
            most.max(if len < 0.1 * area {
                dot(p, p).sqrt()
            } else {
                dot(p, n).abs() / len
            })
        });
        off += thick * area;
    }
    let (least, most) = match op {
        BooleanOp::Union => (va.max(vb), va + vb),
        BooleanOp::Difference => ((va - vb).max(0.0), va),
        BooleanOp::Intersection => (0.0, va.min(vb)),
    };
    let same = |x: f64, y: f64| (x - y).abs() <= near;
    v >= least - near
        && v <= most + near
        && (v - was).abs() <= off
        && [least, most].iter().all(|&e| !same(v, e) || same(was, e))
}

/// One go; `no_thin`: with no triangle without area, where a face allows it.
#[inline(never)]
fn attempt(
    a: &Mesh,
    b: &Mesh,
    op: BooleanOp,
    opts: &BooleanOptions,
    no_thin: bool,
) -> Result<BooleanOutput, BooleanError> {
    for (m, which) in [(a, BooleanOperand::A), (b, BooleanOperand::B)] {
        if m.vertices()
            .any(|v| !m.position(v).iter().all(|x| x.is_finite()))
        {
            return Err(BooleanError::NonFinite { operand: which });
        }
        let nb = input::boundary_halfedges(m);
        if nb > 0 {
            return Err(BooleanError::NotClosed {
                operand: which,
                boundary_edges: nb,
            });
        }
    }
    // Strict bound: an input triangle with n inserted points becomes at most
    // 2n + 1 triangles, and each point record reaches at most 6 triangles,
    // so the output has at most tris(A) + tris(B) + 12 * records faces.
    // The input triangles alone are counted before any work.
    if let Some(limit) = opts.max_faces {
        let base = input::tri_count(a).saturating_add(input::tri_count(b));
        if base > limit {
            return Err(BooleanError::BudgetExceeded {
                estimated_faces: base,
                limit,
            });
        }
    }
    let scale = input::grid_scale(a, b);
    let (oa, ob) = join(
        || Operand::new(a, scale, no_thin),
        || Operand::new(b, scale, no_thin),
    );
    let ops = [oa, ob];
    let nva = a.vertex_slots() as u32;
    let nvb = b.vertex_slots() as u32;
    let ctx = Ctx {
        ops: [&ops[0], &ops[1]],
        nva,
    };
    let base = ops[0].tris.len() + ops[1].tris.len();
    // The most point records the cap allows; the intersection pass stops
    // as soon as it has found more.
    let max_pts = opts.max_faces.map(|limit| limit.saturating_sub(base) / 12);
    let Some(hits) = intersect::find_hits(&ctx, max_pts) else {
        let limit = opts.max_faces.unwrap_or(usize::MAX);
        // The bound the first record over the cap gives (deterministic,
        // whichever thread found it): the true bound is at least this.
        let reached = max_pts.map_or(usize::MAX, |m| {
            base.saturating_add(m.saturating_add(1).saturating_mul(12))
        });
        return Err(BooleanError::BudgetExceeded {
            estimated_faces: reached.max(limit.saturating_add(1)),
            limit,
        });
    };
    let mut stats = BooleanStats {
        pairs_tested: hits.pairs_tested,
        ..Default::default()
    };
    let bound = base + 12 * hits.pts.len();
    stats.face_bound = bound;
    if let Some(limit) = opts.max_faces {
        // Defensive, unreachable: the triangle check before the pass and
        // find_hits's cap already keep the bound within the limit.
        if bound > limit {
            return Err(BooleanError::BudgetExceeded {
                estimated_faces: bound,
                limit,
            });
        }
    }

    // --- points: canonical keys -> point ids ------------------------------
    let nv = (nva + nvb) as usize;
    let mut uf: Vec<u32> = (0..nv as u32).collect();
    for &(x, y) in &hits.merges {
        let (rx, ry) = (find(&mut uf, x), find(&mut uf, y));
        if rx != ry {
            let (lo, hi) = (rx.min(ry), rx.max(ry));
            uf[hi as usize] = lo;
        }
    }
    let mut rep: Vec<u32> = (0..nv as u32).map(|x| find(&mut uf, x)).collect();
    drop(uf);
    let mut pts: Vec<HPoint> = Vec::with_capacity(nv + hits.pts.len() / 2);
    for (s, op_) in ops.iter().enumerate() {
        let n = if s == 0 { nva } else { nvb };
        for v in 0..n as usize {
            pts.push(HPoint::explicit(&op_.pos[v]));
        }
    }
    // Location of each implicit point on A and on B (for vertex attributes).
    let mut ploc: Vec<[Loc; 2]> = Vec::new();
    let mut kmap: HashMap<Key, u32, FxBuild> =
        HashMap::with_capacity_and_hasher(hits.pts.len(), Default::default());
    let mut resolve = |key: Key, p: &HPoint, loc: [Loc; 2], pts: &mut Vec<HPoint>| -> u32 {
        match key {
            Key::V(pid) => rep[pid as usize],
            _ => *kmap.entry(key).or_insert_with(|| {
                pts.push(*p);
                ploc.push(loc);
                (pts.len() - 1) as u32
            }),
        }
    };
    let mut work: [HashMap<u32, TriWork, FxBuild>; 2] = [HashMap::default(), HashMap::default()];
    let mut key_pid: HashMap<Key, u32, FxBuild> = HashMap::default();
    for (ta, tb, r) in &hits.pts {
        let pid = resolve(r.key, &r.p, r.loc, &mut pts);
        key_pid.insert(r.key, pid);
        for s in 0..2 {
            let own = if s == 0 { *ta } else { *tb };
            let loc = r.loc[s];
            let op_ = &ops[s];
            let mut add = |t: u32| {
                if t != u32::MAX {
                    work[s].entry(t).or_default().pts.push((pid, loc));
                }
            };
            add(own);
            match loc {
                Loc::E(e) => {
                    let [t0, t1] = op_.edge_tris[e as usize];
                    add(t0);
                    add(t1);
                }
                Loc::F(t) => add(t),
                Loc::V(_) => {}
            }
        }
    }
    for (ta, tb, k0, k1) in &hits.segs {
        let (Some(&p0), Some(&p1)) = (key_pid.get(k0), key_pid.get(k1)) else {
            continue;
        };
        if p0 == p1 {
            continue;
        }
        work[0].entry(*ta).or_default().segs.push([p0, p1]);
        work[1].entry(*tb).or_default().segs.push([p0, p1]);
    }
    drop(hits);
    drop(key_pid);
    stats.new_points = pts.len() - nv;

    // --- re-triangulate ----------------------------------------------------
    let mut subs: Vec<SubMesh> = Vec::with_capacity(2);
    for s in 0..2 {
        let op_ = &ops[s];
        let base = if s == 0 { 0 } else { nva };
        let corner = |t: u32| op_.tris[t as usize].map(|v| rep[(base + v) as usize]);
        let mut items: Vec<(u32, TriWork)> = std::mem::take(&mut work[s]).into_iter().collect();
        items.sort_unstable_by_key(|x| x.0);
        let run = |(t, w): &(u32, TriWork)| -> Result<(u32, cdt::CdtOut), BooleanError> {
            retriangulate(op_, *t, corner(*t), w, &pts, opts.delaunay).map(|o| (*t, o))
        };
        #[cfg(feature = "rayon")]
        let done: Vec<Result<(u32, cdt::CdtOut), BooleanError>> = {
            use rayon::prelude::*;
            items.par_iter().map(run).collect()
        };
        #[cfg(not(feature = "rayon"))]
        let done: Vec<Result<(u32, cdt::CdtOut), BooleanError>> = items.iter().map(run).collect();
        let nt = op_.tris.len();
        let mut res: Vec<Option<cdt::CdtOut>> = (0..nt).map(|_| None).collect();
        for d in done {
            let (t, o) = d?;
            res[t as usize] = Some(o);
        }
        let mut sm = SubMesh {
            tris: Vec::with_capacity(nt + 2 * items.len()),
            src: Vec::with_capacity(nt + 2 * items.len()),
            off: Vec::with_capacity(nt + 1),
            split: vec![false; nt],
            cut: Default::default(),
        };
        for t in 0..nt {
            sm.off.push(sm.tris.len() as u32);
            match res[t].take() {
                Some(o) => {
                    sm.split[t] = o.tris.len() > 1;
                    if sm.split[t] {
                        stats.split_triangles += 1;
                    }
                    for c in o.cons {
                        sm.cut.insert(ekey(c[0], c[1]));
                    }
                    for tri in o.tris {
                        sm.tris.push(tri);
                        sm.src.push(t as u32);
                    }
                }
                None => {
                    sm.tris.push(corner(t as u32));
                    sm.src.push(t as u32);
                }
            }
        }
        sm.off.push(sm.tris.len() as u32);
        subs.push(sm);
    }
    rep.truncate(nv);

    // --- classify and assemble ---------------------------------------------
    let (la, lb) = join(
        || classify::label(&ops, &subs, &pts, 0),
        || classify::label(&ops, &subs, &pts, 1),
    );
    let labels = [la, lb];
    let (mut mesh, warn) = assemble::assemble(
        &ops, &subs, &labels, &pts, &ploc, &rep, nva, scale, op, opts,
    )?;
    if let Some((clean, cs)) = cleanup::clean_slivers(&mesh) {
        mesh = clean;
        stats.slivers_collapsed = cs.collapsed;
        stats.slivers_flipped = cs.flipped;
        stats.films_removed = cs.films;
    }
    let mut warnings = Vec::new();
    if subs.iter().all(|s| s.cut.is_empty()) {
        warnings.push(no_overlap_warning(op, &labels));
    }
    warnings.extend(warn);
    Ok(BooleanOutput {
        mesh,
        warnings,
        stats,
    })
}

/// Warning for operands whose surfaces never cross.
fn no_overlap_warning(op: BooleanOp, labels: &[Vec<classify::Label>; 2]) -> String {
    use classify::Label;
    let all = |s: usize, l: Label| !labels[s].is_empty() && labels[s].iter().all(|&x| x == l);
    let a_in_b = all(0, Label::In);
    let b_in_a = all(1, Label::In);
    let disjoint = all(0, Label::Out) && all(1, Label::Out);
    let what = if disjoint {
        match op {
            BooleanOp::Union => "the result is both meshes side by side",
            BooleanOp::Difference => "B misses A, so the result is A unchanged",
            BooleanOp::Intersection => "the result is empty",
        }
    } else if a_in_b {
        match op {
            BooleanOp::Union => "A lies inside B, so the result is B",
            BooleanOp::Difference => "A lies inside B, so the result is empty",
            BooleanOp::Intersection => "A lies inside B, so the result is A",
        }
    } else if b_in_a {
        match op {
            BooleanOp::Union => "B lies inside A, so the result is A",
            BooleanOp::Difference => "B lies inside A, so the result is A with a hollow cavity",
            BooleanOp::Intersection => "B lies inside A, so the result is B",
        }
    } else {
        "the surfaces do not cross"
    };
    if disjoint {
        format!(
            "boolean {}: the operands do not overlap; {what}",
            op.as_str()
        )
    } else {
        format!("boolean {}: the surfaces do not cross; {what}", op.as_str())
    }
}

/// Re-triangulates input triangle `t` of `op_` with its inserted points and
/// constraint segments.
fn retriangulate(
    op_: &Operand,
    t: u32,
    corners: [u32; 3],
    w: &TriWork,
    pts: &[HPoint],
    delaunay: bool,
) -> Result<cdt::CdtOut, BooleanError> {
    let mut ps: Vec<(u32, Loc)> = w
        .pts
        .iter()
        .copied()
        .filter(|(p, _)| !corners.contains(p))
        .collect();
    ps.sort_unstable_by_key(|x| x.0);
    ps.dedup_by_key(|x| x.0);
    let plane = &op_.planes[t as usize];
    if plane.is_degenerate() {
        return Ok(fan_degenerate(op_, t, corners, &ps, pts));
    }
    let mut c = cdt::Cdt::new(pts, plane.projection(), corners);
    let mut local: HashMap<u32, u32, FxBuild> = HashMap::default();
    for (i, &g) in corners.iter().enumerate() {
        local.insert(g, i as u32);
    }
    for &(g, _) in &ps {
        let l = c
            .insert_point(g)
            .map_err(|_| BooleanError::SelfIntersecting)?;
        local.insert(g, l);
    }
    for sg in &w.segs {
        let (Some(&l0), Some(&l1)) = (local.get(&sg[0]), local.get(&sg[1])) else {
            continue;
        };
        c.insert_constraint(c.local_alias(l0), c.local_alias(l1))
            .map_err(|_| BooleanError::SelfIntersecting)?;
    }
    Ok(c.finish(delaunay))
}

/// A zero-area input triangle: fan-triangulate its boundary with the points
/// on its edges, so its neighbours' edge splits match.
fn fan_degenerate(
    op_: &Operand,
    t: u32,
    corners: [u32; 3],
    ps: &[(u32, Loc)],
    pts: &[HPoint],
) -> cdt::CdtOut {
    let edges = op_.tri_edges[t as usize];
    let mut poly: Vec<u32> = Vec::new();
    for i in 0..3 {
        poly.push(corners[i]);
        let (u, v) = (corners[i], corners[(i + 1) % 3]);
        let mut on: Vec<u32> = ps
            .iter()
            .filter(|(_, l)| *l == Loc::E(edges[i]))
            .map(|x| x.0)
            .collect();
        let (pu, pv) = (&pts[u as usize], &pts[v as usize]);
        let k = (0..3)
            .max_by(|&x, &y| {
                (pu.approx[x] - pv.approx[x])
                    .abs()
                    .total_cmp(&(pu.approx[y] - pv.approx[y]).abs())
            })
            .unwrap_or(0);
        let forward = cmp_coord(pu, pv, k) == std::cmp::Ordering::Less;
        on.sort_by(|&x, &y| {
            let o = cmp_coord(&pts[x as usize], &pts[y as usize], k);
            if forward {
                o
            } else {
                o.reverse()
            }
        });
        poly.extend(on);
    }
    poly.dedup();
    let tris = (1..poly.len().saturating_sub(1))
        .map(|i| [poly[0], poly[i], poly[i + 1]])
        .collect();
    cdt::CdtOut {
        tris,
        cons: Vec::new(),
    }
}
