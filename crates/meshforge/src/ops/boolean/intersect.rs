//! Exact triangle/triangle intersection between the two operands.
//!
//! Every intersection point is named by the pair of lowest-dimensional
//! simplices (one per mesh) it lies in ([`Loc`]), which gives it a canonical
//! [`Key`]: the same point found from different triangle pairs gets the same
//! key, so the sub-triangulations of neighbouring triangles agree without any
//! tolerance. All classifications use the exact predicates of `exact.rs`.

use super::exact::{
    cmp_coord, lerp_point, lpi, orient2d_p3, orient2d_val, orient3d, HPoint, Proj, P3,
};
use super::input::Operand;
use crate::weights::bvh::Bvh;
use std::cmp::Ordering;

/// Location of a point on one mesh: a vertex slot, an edge id, or a triangle.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) enum Loc {
    V(u32),
    E(u32),
    F(u32),
}

/// Canonical name of an intersection point. `V` holds a point id (A vertices
/// first, then B vertices); the others hold (A element, B element).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub(crate) enum Key {
    V(u32),
    /// A edge × B edge.
    EE(u32, u32),
    /// A edge × B triangle.
    EF(u32, u32),
    /// A triangle × B edge.
    FE(u32, u32),
}

/// An intersection point with its location on both meshes.
#[derive(Clone, Copy, Debug)]
pub(crate) struct PtRec {
    pub key: Key,
    pub p: HPoint,
    /// Location on A, then on B.
    pub loc: [Loc; 2],
}

/// Everything the triangle pairs produced.
#[derive(Default)]
pub(crate) struct Hits {
    /// (A triangle, B triangle, point).
    pub pts: Vec<(u32, u32, PtRec)>,
    /// (A triangle, B triangle, segment end keys): lies in both triangles.
    pub segs: Vec<(u32, u32, Key, Key)>,
    /// Point ids of an A vertex and a B vertex that coincide.
    pub merges: Vec<(u32, u32)>,
    /// Triangle pairs whose boxes overlapped (for reporting).
    pub pairs_tested: usize,
}

impl Hits {
    fn append(&mut self, mut o: Hits) {
        self.pts.append(&mut o.pts);
        self.segs.append(&mut o.segs);
        self.merges.append(&mut o.merges);
        self.pairs_tested += o.pairs_tested;
    }
}

pub(crate) struct Ctx<'a, 'm> {
    pub ops: [&'a Operand<'m>; 2],
    /// Number of A vertex slots (B vertex `v` has point id `nva + v`).
    pub nva: u32,
}

impl Ctx<'_, '_> {
    #[inline]
    fn pid(&self, side: usize, v: u32) -> u32 {
        if side == 0 {
            v
        } else {
            self.nva + v
        }
    }
}

/// A triangle in counter-clockwise order for some projection.
struct Tri2 {
    v: [u32; 3],
    p: [P3; 3],
    /// Edge `i` joins `v[i]` and `v[i+1]`.
    e: [u32; 3],
}

impl Tri2 {
    fn new(op: &Operand, t: u32, reversed: bool) -> Tri2 {
        let v = op.tris[t as usize];
        let e = op.tri_edges[t as usize];
        let (v, e) = if reversed {
            ([v[0], v[2], v[1]], [e[2], e[1], e[0]])
        } else {
            (v, e)
        };
        Tri2 {
            v,
            p: v.map(|x| op.pos[x as usize]),
            e,
        }
    }
}

/// Location in a triangle from the zero pattern of its three edge tests
/// (edge `i` joins corner `i` and `i+1`).
fn loc_from_zeros(z: [bool; 3], v: [u32; 3], e: [u32; 3], t: u32) -> Loc {
    match (z[0], z[1], z[2]) {
        (false, false, false) => Loc::F(t),
        (true, false, false) => Loc::E(e[0]),
        (false, true, false) => Loc::E(e[1]),
        (false, false, true) => Loc::E(e[2]),
        (true, true, _) => Loc::V(v[1]),
        (false, true, true) => Loc::V(v[2]),
        (true, false, true) => Loc::V(v[0]),
    }
}

/// Collects the points of one triangle pair before they are emitted.
struct Acc<'c, 'a, 'm> {
    ctx: &'c Ctx<'a, 'm>,
    pts: Vec<PtRec>,
    merges: Vec<(u32, u32)>,
}

impl Acc<'_, '_, '_> {
    /// Records a point with location `lm` on mesh `side` and `lo` on the
    /// other mesh; returns its key (None for an impossible face/face pair).
    fn add(&mut self, side: usize, lm: Loc, lo: Loc, p: impl FnOnce() -> HPoint) -> Option<Key> {
        let loc = if side == 0 { [lm, lo] } else { [lo, lm] };
        let key = match loc {
            [Loc::V(va), Loc::V(vb)] => {
                self.merges.push((self.ctx.pid(0, va), self.ctx.pid(1, vb)));
                Key::V(self.ctx.pid(0, va))
            }
            [Loc::V(va), _] => Key::V(self.ctx.pid(0, va)),
            [_, Loc::V(vb)] => Key::V(self.ctx.pid(1, vb)),
            [Loc::E(ea), Loc::E(eb)] => Key::EE(ea, eb),
            [Loc::E(ea), Loc::F(tb)] => Key::EF(ea, tb),
            [Loc::F(ta), Loc::E(eb)] => Key::FE(ta, eb),
            [Loc::F(_), Loc::F(_)] => return None,
        };
        if !self.pts.iter().any(|r| r.key == key) {
            // Vertex keys use the vertex's own exact coordinates.
            let hp = match key {
                Key::V(pid) => {
                    let (s, v) = if pid < self.ctx.nva {
                        (0, pid)
                    } else {
                        (1, pid - self.ctx.nva)
                    };
                    HPoint::explicit(&self.ctx.ops[s].pos[v as usize])
                }
                _ => p(),
            };
            self.pts.push(PtRec { key, p: hp, loc });
        }
        Some(key)
    }
}

#[inline]
fn frac_cmp(a: (i128, i128), b: (i128, i128)) -> Ordering {
    // Denominators are positive.
    (a.0 * b.1).cmp(&(b.0 * a.1))
}

/// Clips edge `i` of triangle `tm` (mesh `side`), which lies in the plane of
/// `tri` (other mesh), against `tri` in projection `pr`. Returns the keys of
/// the clipped piece's end points (0, 1 or 2 distinct).
fn clip_edge(
    acc: &mut Acc,
    side: usize,
    tm: u32,
    i: usize,
    tri: &Tri2,
    to: u32,
    pr: Proj,
) -> Vec<Key> {
    let op = acc.ctx.ops[side];
    let (vp, vq) = op.edge_verts(tm, i);
    let e = op.tri_edges[tm as usize][i];
    let (p, q) = (op.pos[vp as usize], op.pos[vq as usize]);
    let mut sp = [0i128; 3];
    let mut sq = [0i128; 3];
    let mut lo = (0i128, 1i128);
    let mut hi = (1i128, 1i128);
    let (mut lo_e, mut hi_e) = (usize::MAX, usize::MAX);
    for k in 0..3 {
        let (a, b) = (&tri.p[k], &tri.p[(k + 1) % 3]);
        sp[k] = orient2d_val(pr, a, b, &p);
        sq[k] = orient2d_val(pr, a, b, &q);
        if sp[k] < 0 && sq[k] < 0 {
            return Vec::new();
        }
        if sp[k] < 0 {
            let t = (-sp[k], sq[k] - sp[k]);
            if frac_cmp(t, lo) == Ordering::Greater {
                lo = t;
                lo_e = k;
            }
        } else if sq[k] < 0 {
            let t = (sp[k], sp[k] - sq[k]);
            if frac_cmp(t, hi) == Ordering::Less {
                hi = t;
                hi_e = k;
            }
        }
    }
    if frac_cmp(lo, hi) == Ordering::Greater {
        return Vec::new();
    }
    let mut keys = Vec::with_capacity(2);
    let ends: &[((i128, i128), usize)] = if frac_cmp(lo, hi) == Ordering::Equal {
        &[(lo, lo_e)]
    } else {
        &[(lo, lo_e), (hi, hi_e)]
    };
    for &(t, k) in ends {
        let key = if t.0 == 0 {
            let lo_loc = loc_from_zeros(sp.map(|x| x == 0), tri.v, tri.e, to);
            acc.add(side, Loc::V(vp), lo_loc, || HPoint::explicit(&p))
        } else if t.0 == t.1 {
            let lo_loc = loc_from_zeros(sq.map(|x| x == 0), tri.v, tri.e, to);
            acc.add(side, Loc::V(vq), lo_loc, || HPoint::explicit(&q))
        } else {
            let (ka, kb) = (k, (k + 1) % 3);
            let lo_loc = if orient2d_val(pr, &p, &q, &tri.p[ka]) == 0 {
                Loc::V(tri.v[ka])
            } else if orient2d_val(pr, &p, &q, &tri.p[kb]) == 0 {
                Loc::V(tri.v[kb])
            } else {
                Loc::E(tri.e[k])
            };
            acc.add(side, Loc::E(e), lo_loc, || lerp_point(&p, &q, t.0, t.1))
        };
        if let Some(key) = key {
            if !keys.contains(&key) {
                keys.push(key);
            }
        }
    }
    keys
}

/// Intersects edge `i` of triangle `tm` (mesh `side`) with triangle `to` of
/// the other mesh, given the plane values of its end points.
fn edge_vs_tri(acc: &mut Acc, side: usize, tm: u32, i: usize, sp: i128, sq: i128, to: u32) {
    let ops = acc.ctx.ops;
    let (op, oo) = (ops[side], ops[1 - side]);
    let (vp, vq) = op.edge_verts(tm, i);
    let e = op.tri_edges[tm as usize][i];
    let (p, q) = (op.pos[vp as usize], op.pos[vq as usize]);
    let pl = &oo.planes[to as usize];
    let tri = Tri2::new(oo, to, false);
    if sp == 0 && sq == 0 {
        let pr = pl.projection();
        clip_edge(acc, side, tm, i, &tri, to, pr);
        return;
    }
    if sp == 0 || sq == 0 {
        let (v, x) = if sp == 0 { (vp, p) } else { (vq, q) };
        let pr = pl.projection();
        let o: [i32; 3] =
            std::array::from_fn(|k| orient2d_p3(pr, &tri.p[k], &tri.p[(k + 1) % 3], &x));
        if o.iter().any(|&s| s < 0) {
            return;
        }
        let lo = loc_from_zeros(o.map(|s| s == 0), tri.v, tri.e, to);
        acc.add(side, Loc::V(v), lo, || HPoint::explicit(&x));
        return;
    }
    if (sp > 0) == (sq > 0) {
        return;
    }
    let s: [i32; 3] = std::array::from_fn(|k| orient3d(&p, &q, &tri.p[k], &tri.p[(k + 1) % 3]));
    let pos = s.iter().all(|&x| x >= 0);
    let neg = s.iter().all(|&x| x <= 0);
    if !(pos || neg) {
        return;
    }
    let lo = loc_from_zeros(s.map(|x| x == 0), tri.v, tri.e, to);
    acc.add(side, Loc::E(e), lo, || lpi(&p, &q, sp, sq));
}

/// Intersects A triangle `ta` with B triangle `tb` (both non-degenerate).
fn tri_tri(ctx: &Ctx, ta: u32, tb: u32, out: &mut Hits) {
    let [a, b] = ctx.ops;
    let (pla, plb) = (&a.planes[ta as usize], &b.planes[tb as usize]);
    let pa = a.tri_pts(ta);
    let sa = pa.map(|p| plb.eval(&p));
    if sa.iter().all(|&s| s > 0) || sa.iter().all(|&s| s < 0) {
        return;
    }
    let pb = b.tri_pts(tb);
    let sb = pb.map(|p| pla.eval(&p));
    if sb.iter().all(|&s| s > 0) || sb.iter().all(|&s| s < 0) {
        return;
    }
    let mut acc = Acc {
        ctx,
        pts: Vec::new(),
        merges: Vec::new(),
    };
    if sa.iter().all(|&s| s == 0) {
        // Coplanar: the boundary of the overlap consists of pieces of both
        // triangles' edges; each piece is a constraint in both triangles.
        let pr = pla.projection();
        let ta2 = Tri2::new(a, ta, false);
        let rev = orient2d_p3(pr, &pb[0], &pb[1], &pb[2]) < 0;
        let tb2 = Tri2::new(b, tb, rev);
        let mut segs = Vec::new();
        for i in 0..3 {
            let k = clip_edge(&mut acc, 0, ta, i, &tb2, tb, pr);
            if k.len() == 2 {
                segs.push((k[0], k[1]));
            }
        }
        for i in 0..3 {
            let k = clip_edge(&mut acc, 1, tb, i, &ta2, ta, pr);
            if k.len() == 2 {
                segs.push((k[0], k[1]));
            }
        }
        for (k0, k1) in segs {
            out.segs.push((ta, tb, k0, k1));
        }
    } else {
        for i in 0..3 {
            edge_vs_tri(&mut acc, 0, ta, i, sa[i], sa[(i + 1) % 3], tb);
        }
        for i in 0..3 {
            edge_vs_tri(&mut acc, 1, tb, i, sb[i], sb[(i + 1) % 3], ta);
        }
        if acc.pts.len() >= 2 {
            // All points lie on the line of the two planes; the intersection
            // is the segment between the extreme ones.
            let (na, nb) = (pla.n, plb.n);
            let d = [
                na[1] as i128 * nb[2] as i128 - na[2] as i128 * nb[1] as i128,
                na[2] as i128 * nb[0] as i128 - na[0] as i128 * nb[2] as i128,
                na[0] as i128 * nb[1] as i128 - na[1] as i128 * nb[0] as i128,
            ];
            let k = (0..3).max_by_key(|&k| d[k].unsigned_abs()).unwrap_or(0);
            let (mut lo, mut hi) = (0usize, 0usize);
            for j in 1..acc.pts.len() {
                if cmp_coord(&acc.pts[j].p, &acc.pts[lo].p, k) == Ordering::Less {
                    lo = j;
                }
                if cmp_coord(&acc.pts[j].p, &acc.pts[hi].p, k) == Ordering::Greater {
                    hi = j;
                }
            }
            if lo != hi {
                out.segs.push((ta, tb, acc.pts[lo].key, acc.pts[hi].key));
            }
        }
    }
    for r in acc.pts {
        out.pts.push((ta, tb, r));
    }
    out.merges.append(&mut acc.merges);
}

/// Broad phase (BVH over B in grid units) plus exact pair tests.
///
/// With `max_pts`, the pass stops as soon as it has proven that more than
/// `max_pts` point records exist and returns `None`; otherwise (and always
/// without a cap) it returns every hit. The decision is deterministic: the
/// pass stops only on a count of records it really found, so it refuses
/// exactly when the full pass would have more than `max_pts` records,
/// whatever the thread timing. Records kept in memory stay below about
/// `max_pts` plus a small allowance per worker thread.
pub(crate) fn find_hits(ctx: &Ctx, max_pts: Option<usize>) -> Option<Hits> {
    use std::sync::atomic::{AtomicUsize, Ordering as AO};
    let [a, b] = ctx.ops;
    let to_f = |p: &P3| p.map(|x| x as f32);
    let bpos: Vec<[f32; 3]> = b.pos.iter().map(to_f).collect();
    let btris: Vec<[u32; 3]> = b
        .tris
        .iter()
        .enumerate()
        .map(|(t, v)| {
            if b.planes[t].is_degenerate() {
                [u32::MAX; 3]
            } else {
                *v
            }
        })
        .collect();
    let bvh = Bvh::new(&bpos, &btris);
    // Records found so far by all chunks (flushed in small steps), only
    // kept with a cap. It never exceeds the true total, so going over the
    // cap proves the full pass would too.
    let found = AtomicUsize::new(0);
    // A chunk publishes its count at least every FLUSH records.
    const FLUSH: usize = 64;
    // Snapped coordinates are < 2^29; f32 rounds them by < 2^5.
    const PAD: f32 = 64.0;
    let run = |range: std::ops::Range<usize>| -> Option<Hits> {
        let mut out = Hits::default();
        let mut cand = Vec::new();
        let mut flushed = 0usize;
        if let Some(cap) = max_pts {
            if found.load(AO::Relaxed) > cap {
                return None;
            }
        }
        for ta in range {
            if a.planes[ta].is_degenerate() {
                continue;
            }
            let p = a.tri_pts(ta as u32);
            let mut mn = [f32::INFINITY; 3];
            let mut mx = [f32::NEG_INFINITY; 3];
            for v in &p {
                for k in 0..3 {
                    mn[k] = mn[k].min(v[k] as f32 - PAD);
                    mx[k] = mx[k].max(v[k] as f32 + PAD);
                }
            }
            cand.clear();
            bvh.for_each_box_overlap(mn, mx, |t| cand.push(t));
            out.pairs_tested += cand.len();
            match max_pts {
                None => {
                    for &tb in &cand {
                        tri_tri(ctx, ta as u32, tb, &mut out);
                    }
                }
                Some(cap) => {
                    for &tb in &cand {
                        tri_tri(ctx, ta as u32, tb, &mut out);
                        let n = out.pts.len();
                        if n - flushed >= FLUSH {
                            found.fetch_add(n - flushed, AO::Relaxed);
                            flushed = n;
                        }
                        if n > cap || found.load(AO::Relaxed) > cap {
                            found.fetch_add(n - flushed, AO::Relaxed);
                            return None;
                        }
                    }
                }
            }
        }
        if max_pts.is_some() {
            found.fetch_add(out.pts.len() - flushed, AO::Relaxed);
        }
        Some(out)
    };
    let n = a.tris.len();
    const CHUNK: usize = 512;
    #[cfg(feature = "rayon")]
    let parts: Vec<Option<Hits>> = {
        use rayon::prelude::*;
        (0..n.div_ceil(CHUNK))
            .into_par_iter()
            .map(|c| run(c * CHUNK..((c + 1) * CHUNK).min(n)))
            .collect()
    };
    #[cfg(not(feature = "rayon"))]
    let parts: Vec<Option<Hits>> = {
        let mut parts = Vec::new();
        for c in 0..n.div_ceil(CHUNK) {
            let p = run(c * CHUNK..((c + 1) * CHUNK).min(n));
            let stop = p.is_none();
            parts.push(p);
            if stop {
                break;
            }
        }
        parts
    };
    let mut all = Hits::default();
    let mut total = 0usize;
    for p in parts {
        let p = p?;
        total += p.pts.len();
        all.append(p);
    }
    // Every chunk finished: the count is exact.
    if max_pts.is_some_and(|cap| total > cap) {
        return None;
    }
    Some(all)
}
