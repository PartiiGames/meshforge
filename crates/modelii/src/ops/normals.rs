//! Face and vertex normals.
//!
//! [`vertex_normals`] (also behind [`Mesh::vertex_normals`]) computes
//! angle-weighted normals (Thürmer & Wüthrich 1998): face normals come from
//! closed forms for triangles and quads (Newell for larger faces), and the
//! per-vertex pass walks the one-ring once, taking each corner angle as
//! `atan2(|a x b|, a . b)` with a branch-free polynomial (relative error
//! 1.5e-7, so small angles stay accurate). Each vertex is an independent
//! gather, so with the `rayon` feature it runs in parallel.
//!
//! [`NormalTopology`] caches the position-independent part (face corners in
//! SIMD-friendly blocks, grouped by vertex range) so that recomputing after a
//! positions change is one flat, vectorised, parallel pass. Use it when the
//! same mesh is re-normalised many times (deformation, animation, sculpting).

use super::util::{fill, fill_chunks};
use crate::attr::{AttrData, AttrDomain, NORMAL};
use crate::math::{cross, dot, normalize, sub, Vec3};
use crate::mesh::{Mesh, DEAD, NONE};
use std::sync::Mutex;

/// Unit face normals by face slot (zero for deleted or degenerate faces).
pub fn face_normals(mesh: &Mesh) -> Vec<Vec3> {
    let mut out = vec![[0.0f32; 3]; mesh.f_he.len()];
    let he = &mesh.he;
    let pos = &mesh.pos;
    fill(&mut out, |f| {
        let h0 = mesh.f_he[f];
        if h0 == DEAD {
            return [0.0; 3];
        }
        let h1 = he[h0 as usize].next;
        let h2 = he[h1 as usize].next;
        let h3 = he[h2 as usize].next;
        let p = |h: u32| pos[he[h as usize].from as usize];
        let n = if h3 == h0 {
            let a = p(h0);
            cross(sub(p(h1), a), sub(p(h2), a))
        } else if he[h3 as usize].next == h0 {
            cross(sub(p(h2), p(h0)), sub(p(h3), p(h1)))
        } else {
            mesh.face_newell(crate::FaceId(f as u32))
        };
        normalize(n)
    });
    out
}

/// Angle-weighted vertex normals by vertex slot (zero for isolated/deleted).
pub fn vertex_normals(mesh: &Mesh) -> Vec<Vec3> {
    let fnorm = face_normals(mesh);
    let he = &mesh.he;
    let pos = &mesh.pos;
    let mut out = vec![[0.0f32; 3]; mesh.v_he.len()];
    fill_chunks(&mut out, 4096, |base, chunk| {
        // Pass 1 walks the rings and stores, per corner, |e_next x e_prev|^2,
        // e_next . e_prev and the face; pass 2 turns them into angles in a
        // branch-free loop the compiler vectorises; pass 3 sums the weighted
        // face normals per vertex.
        let mut s2v: Vec<f32> = Vec::with_capacity(chunk.len() * 5);
        let mut dv: Vec<f32> = Vec::with_capacity(chunk.len() * 5);
        let mut face: Vec<u32> = Vec::with_capacity(chunk.len() * 5);
        let mut end: Vec<u32> = Vec::with_capacity(chunk.len());
        for v in base..base + chunk.len() {
            let h0 = mesh.v_he[v];
            if h0 < DEAD {
                let p = pos[v];
                let x0 = he[h0 as usize];
                let mut ep = sub(pos[he[x0.prev as usize].from as usize], p);
                let mut h = h0;
                loop {
                    let x = he[h as usize];
                    let t = he[(h ^ 1) as usize];
                    let en = sub(pos[t.from as usize], p);
                    if x.face != NONE {
                        let c = cross(en, ep);
                        s2v.push(dot(c, c));
                        dv.push(dot(en, ep));
                        face.push(x.face);
                    }
                    ep = en;
                    h = t.next;
                    if h == h0 {
                        break;
                    }
                }
            }
            end.push(face.len() as u32);
        }
        for (s, &d) in s2v.iter_mut().zip(&dv) {
            *s = atan2_pos(s.sqrt(), d);
        }
        let cosv = s2v;
        let mut k = 0usize;
        for (o, &e) in chunk.iter_mut().zip(&end) {
            let mut acc = [0.0f32; 3];
            while k < e as usize {
                let n = fnorm[face[k] as usize];
                let a = cosv[k];
                acc[0] += n[0] * a;
                acc[1] += n[1] * a;
                acc[2] += n[2] * a;
                k += 1;
            }
            *o = normalize(acc);
        }
    });
    out
}

/// Recomputes angle-weighted vertex normals into the vertex layer `normal`
/// (replacing it if present).
pub fn recompute_normals(mesh: &mut Mesh) {
    let n = vertex_normals(mesh);
    let _ = mesh.remove_attr(AttrDomain::Vertex, NORMAL);
    mesh.set_attr(AttrDomain::Vertex, NORMAL, AttrData::Vec3(n))
        .expect("one normal per vertex slot");
}

// ---------------------------------------------------------------------------
// Topology cache
// ---------------------------------------------------------------------------

/// Faces per SIMD block of the cached kernel.
const W: usize = 8;
/// Corner slots per block (4 corners x `W` lanes; triangles leave slot 3 unused).
const SLOTS: usize = 4 * W;
/// One value per lane of a block.
type L = [f32; W];

/// Position-independent index for fast repeated [`vertex_normals`].
///
/// Built from the mesh's **topology only** (connectivity, never positions).
/// The vertex slots are cut into contiguous ranges ("partitions"); each
/// partition lists the faces that touch it, as flat corner arrays with
/// triangles and quads in blocks of 8 faces laid out for SIMD (larger faces
/// separately). This is the same kind of face/corner array a face-list mesh
/// stores natively, a fraction of the memory the half-edge walk of the
/// uncached kernel touches.
///
/// A recompute then needs one parallel pass: each partition computes the
/// face normals and corner angles of its blocks (vectorised) and adds the
/// angle-weighted normals into its own range of the output, so threads never
/// share an output element (no atomics). A face that spans partitions is
/// computed once per partition it touches; partitions are sized to keep
/// that overhead small (a few percent on the benchmark sphere).
///
/// # Validity
///
/// The cache stays valid while only positions change. Any topology edit (an
/// op, adding or deleting elements, a rebuild) invalidates it: build a new
/// one. [`NormalTopology::vertex_normals`] panics if the element slot counts
/// no longer match, and debug builds check the whole cache, but an edit that
/// keeps every count (an edge flip, say) is only caught in debug builds.
#[derive(Debug)]
pub struct NormalTopology {
    counts: [usize; 3],
    /// Vertex slots per partition (the last one may be shorter).
    part_len: usize,
    /// Partition `p` owns blocks `part[p][0]..part[p][1]` (triangles),
    /// `part[p][1]..part[p][2]` (quads) and n-gons `part[p][3]..part[p][4]`.
    part: Vec<[u32; 5]>,
    /// Corner vertices of all blocks: block `b`, corner `i`, lane `j` at
    /// `b * SLOTS + i * W + j`.
    cv: Vec<u32>,
    /// Corners of n-gon `k` are `ngon_v[ngon_off[k]..ngon_off[k + 1]]`.
    ngon_off: Vec<u32>,
    ngon_v: Vec<u32>,
    /// Positions as structure-of-arrays, kept between calls so a recompute
    /// does not pay for fresh pages (scratch, never results).
    scratch: Mutex<Vec<f32>>,
}

impl Clone for NormalTopology {
    fn clone(&self) -> Self {
        NormalTopology {
            counts: self.counts,
            part_len: self.part_len,
            part: self.part.clone(),
            cv: self.cv.clone(),
            ngon_off: self.ngon_off.clone(),
            ngon_v: self.ngon_v.clone(),
            scratch: Mutex::default(),
        }
    }
}

impl PartialEq for NormalTopology {
    /// Same topology index (the scratch memory is ignored).
    fn eq(&self, o: &Self) -> bool {
        self.counts == o.counts
            && self.part_len == o.part_len
            && self.part == o.part
            && self.cv == o.cv
            && self.ngon_off == o.ngon_off
            && self.ngon_v == o.ngon_v
    }
}

impl NormalTopology {
    /// Builds the cache from `mesh`'s connectivity (positions are not read).
    pub fn new(mesh: &Mesh) -> Self {
        Self::build(mesh, None)
    }

    /// [`NormalTopology::new`] with `part_len` vertex slots per partition
    /// (`None`: chosen from the mesh and the `rayon` feature).
    pub(crate) fn build(mesh: &Mesh, part_len: Option<usize>) -> Self {
        let he = &mesh.he;
        let nv = mesh.v_he.len();
        // Face corners, by face size.
        let (mut tris, mut quads) = (Vec::new(), Vec::new());
        let (mut ngon_corners, mut ngon_end) = (Vec::new(), Vec::new());
        for &h0 in &mesh.f_he {
            if h0 == DEAD {
                continue;
            }
            let h1 = he[h0 as usize].next;
            let h2 = he[h1 as usize].next;
            let h3 = he[h2 as usize].next;
            let v = |h: u32| he[h as usize].from;
            if h3 == h0 {
                tris.push([v(h0), v(h1), v(h2)]);
            } else if he[h3 as usize].next == h0 {
                quads.push([v(h0), v(h1), v(h2), v(h3)]);
            } else {
                let mut h = h0;
                loop {
                    ngon_corners.push(v(h));
                    h = he[h as usize].next;
                    if h == h0 {
                        break;
                    }
                }
                ngon_end.push(ngon_corners.len());
            }
        }
        let ngon = |k: usize| &ngon_corners[if k == 0 { 0 } else { ngon_end[k - 1] }..ngon_end[k]];
        // Partition size: one partition without threads; with threads small
        // enough to balance the load, doubled while faces spanning
        // partitions would more than double the work.
        let part_len = part_len.unwrap_or_else(|| {
            if !cfg!(feature = "rayon") {
                return nv.max(1);
            }
            let nf = tris.len() + quads.len() + ngon_end.len();
            let mut r = nv.div_ceil(24).max(4096);
            while r < nv {
                let spans = |c: &[u32]| {
                    (0..c.len())
                        .filter(|&i| !c[..i].iter().any(|&u| u as usize / r == c[i] as usize / r))
                        .count()
                };
                let work: usize = tris.iter().map(|c| spans(c)).sum::<usize>()
                    + quads.iter().map(|c| spans(c)).sum::<usize>()
                    + (0..ngon_end.len()).map(|k| spans(ngon(k))).sum::<usize>();
                if work <= 2 * nf {
                    break;
                }
                r *= 2;
            }
            r.min(nv.max(1))
        });
        let np = nv.div_ceil(part_len).max(1);
        // Faces of each partition (a face goes to every partition it touches).
        let mut pt: Vec<Vec<u32>> = vec![Vec::new(); np];
        let mut pq: Vec<Vec<u32>> = vec![Vec::new(); np];
        let mut pn: Vec<Vec<u32>> = vec![Vec::new(); np];
        let add = |lists: &mut Vec<Vec<u32>>, c: &[u32], f: usize| {
            for (i, &v) in c.iter().enumerate() {
                let p = v as usize / part_len;
                if !c[..i].iter().any(|&u| u as usize / part_len == p) {
                    lists[p].push(f as u32);
                }
            }
        };
        for (f, c) in tris.iter().enumerate() {
            add(&mut pt, c, f);
        }
        for (f, c) in quads.iter().enumerate() {
            add(&mut pq, c, f);
        }
        for k in 0..ngon_end.len() {
            add(&mut pn, ngon(k), k);
        }
        let mut cv = Vec::new();
        let mut part = Vec::with_capacity(np);
        let (mut ngon_off, mut ngon_v) = (vec![0u32], Vec::new());
        let push_blocks = |cv: &mut Vec<u32>, list: &[u32], corners: &dyn Fn(usize) -> [u32; 4]| {
            for blk in list.chunks(W) {
                let s = cv.len();
                cv.resize(s + SLOTS, 0);
                for j in 0..W {
                    // Padding lanes repeat lane 0's first vertex: zero area.
                    let c = if j < blk.len() { corners(blk[j] as usize) } else { [cv[s]; 4] };
                    for i in 0..4 {
                        cv[s + i * W + j] = c[i];
                    }
                }
            }
        };
        for p in 0..np {
            let b0 = cv.len() / SLOTS;
            push_blocks(&mut cv, &pt[p], &|f| {
                let t = tris[f];
                [t[0], t[1], t[2], t[0]]
            });
            let b1 = cv.len() / SLOTS;
            push_blocks(&mut cv, &pq[p], &|f| quads[f]);
            let b2 = cv.len() / SLOTS;
            let n0 = ngon_off.len() - 1;
            for &k in &pn[p] {
                ngon_v.extend_from_slice(ngon(k as usize));
                ngon_off.push(ngon_v.len() as u32);
            }
            let n1 = ngon_off.len() - 1;
            part.push([b0, b1, b2, n0, n1].map(|x| x as u32));
        }
        assert!(cv.len() <= u32::MAX as usize && ngon_v.len() <= u32::MAX as usize, "mesh too large");
        NormalTopology {
            counts: counts(mesh),
            part_len,
            part,
            cv,
            ngon_off,
            ngon_v,
            scratch: Mutex::default(),
        }
    }

    /// True if the cache was built from a mesh with `mesh`'s element slot
    /// counts. Necessary, not sufficient, for the cache to be valid.
    pub fn counts_match(&self, mesh: &Mesh) -> bool {
        self.counts == counts(mesh)
    }

    /// Angle-weighted vertex normals of `mesh`, which must have the topology
    /// this cache was built from (see the type docs). Same result as
    /// [`vertex_normals`] up to rounding.
    pub fn vertex_normals(&self, mesh: &Mesh) -> Vec<Vec3> {
        let mut out = vec![[0.0f32; 3]; mesh.v_he.len()];
        self.vertex_normals_into(mesh, &mut out);
        out
    }

    /// [`NormalTopology::vertex_normals`] into a caller-provided buffer of
    /// one entry per vertex slot.
    pub fn vertex_normals_into(&self, mesh: &Mesh, out: &mut [Vec3]) {
        assert!(self.counts_match(mesh), "NormalTopology used with a different mesh topology");
        debug_assert!(
            *self == NormalTopology::build(mesh, Some(self.part_len)),
            "stale NormalTopology"
        );
        assert_eq!(out.len(), mesh.v_he.len());
        let pos = &mesh.pos[..];
        let nv = pos.len();
        if nv == 0 {
            return;
        }
        // Positions as structure-of-arrays, so a block loads each lane with
        // one scalar load per axis. Reuses the cache's buffer unless another
        // thread holds it; every element is overwritten.
        let mut guard = self.scratch.try_lock().ok();
        let mut local = Vec::new();
        let soa = guard.as_deref_mut().unwrap_or(&mut local);
        soa.resize(3 * nv, 0.0);
        {
            let (x, yz) = soa.split_at_mut(nv);
            let (y, z) = yz.split_at_mut(nv);
            const CH: usize = 16384;
            let job = |((x, y), z): ((&mut [f32], &mut [f32]), &mut [f32]), b: usize| {
                for (i, p) in pos[b..b + x.len()].iter().enumerate() {
                    x[i] = p[0];
                    y[i] = p[1];
                    z[i] = p[2];
                }
            };
            #[cfg(feature = "rayon")]
            {
                use rayon::prelude::*;
                x.par_chunks_mut(CH)
                    .zip(y.par_chunks_mut(CH))
                    .zip(z.par_chunks_mut(CH))
                    .enumerate()
                    .for_each(|(k, c)| job(c, k * CH));
            }
            #[cfg(not(feature = "rayon"))]
            for (k, c) in x.chunks_mut(CH).zip(y.chunks_mut(CH)).zip(z.chunks_mut(CH)).enumerate() {
                job(c, k * CH);
            }
        }
        let soa = Soa { x: &soa[..nv], y: &soa[nv..2 * nv], z: &soa[2 * nv..] };
        let run = |p: usize, o: &mut [Vec3]| self.partition(p, &soa, pos, o);
        #[cfg(feature = "rayon")]
        {
            use rayon::prelude::*;
            out.par_chunks_mut(self.part_len).enumerate().for_each(|(p, o)| run(p, o));
        }
        #[cfg(not(feature = "rayon"))]
        for (p, o) in out.chunks_mut(self.part_len).enumerate() {
            run(p, o);
        }
    }

    /// Normals of the vertices of partition `p` into `o`.
    fn partition(&self, p: usize, soa: &Soa, pos: &[Vec3], o: &mut [Vec3]) {
        let lo = p * self.part_len;
        let [b0, b1, b2, n0, n1] = self.part[p].map(|x| x as usize);
        o.fill([0.0; 3]);
        let mut w = [0.0f32; 3 * SLOTS];
        let mut q = [[[0.0f32; W]; 3]; 4];
        for b in b0..b2 {
            let c: &[u32; SLOTS] = self.cv[b * SLOTS..(b + 1) * SLOTS].try_into().expect("block");
            let k = if b < b1 { 3 } else { 4 };
            gather(soa, c, k, &mut q);
            if k == 3 {
                tri_math(&q, &mut w);
            } else {
                quad_math(&q, &mut w);
            }
            for i in 0..k {
                for j in 0..W {
                    let v = (c[i * W + j] as usize).wrapping_sub(lo);
                    if let Some(a) = o.get_mut(v) {
                        let s = 3 * i * W + j;
                        a[0] += w[s];
                        a[1] += w[s + W];
                        a[2] += w[s + 2 * W];
                    }
                }
            }
        }
        // N-gons (scalar): Newell normal (relative to the first corner, for
        // precision on small faces) times corner angle.
        for k in n0..n1 {
            let c = &self.ngon_v[self.ngon_off[k] as usize..self.ngon_off[k + 1] as usize];
            let q = c[0] as usize;
            let mut n = [0.0f32; 3];
            for (i, &v) in c.iter().enumerate() {
                let a = sub(pos[v as usize], pos[q]);
                let b = sub(pos[c[(i + 1) % c.len()] as usize], pos[q]);
                n[0] += (a[1] - b[1]) * (a[2] + b[2]);
                n[1] += (a[2] - b[2]) * (a[0] + b[0]);
                n[2] += (a[0] - b[0]) * (a[1] + b[1]);
            }
            let n = normalize(n);
            for (i, &v) in c.iter().enumerate() {
                let Some(acc) = o.get_mut((v as usize).wrapping_sub(lo)) else {
                    continue;
                };
                let pv = pos[v as usize];
                let a = sub(pos[c[(i + 1) % c.len()] as usize], pv);
                let b = sub(pos[c[(i + c.len() - 1) % c.len()] as usize], pv);
                let x = cross(a, b);
                let ang = atan2_pos(dot(x, x).sqrt(), dot(a, b));
                for d in 0..3 {
                    acc[d] += n[d] * ang;
                }
            }
        }
        // Branch-free normalisation (zero for zero sums, like `normalize`).
        for a in o.iter_mut() {
            let l = (a[0] * a[0] + a[1] * a[1] + a[2] * a[2]).sqrt();
            let s = if l > f32::MIN_POSITIVE * 16.0 && l.is_finite() { 1.0 / l } else { 0.0 };
            *a = [a[0] * s, a[1] * s, a[2] * s];
        }
    }
}

fn counts(mesh: &Mesh) -> [usize; 3] {
    [mesh.v_he.len(), mesh.he.len(), mesh.f_he.len()]
}

/// Positions as structure-of-arrays.
struct Soa<'a> {
    x: &'a [f32],
    y: &'a [f32],
    z: &'a [f32],
}

/// Loads the positions of the first `k` corners of a block into `p`
/// (corner, axis, lane).
#[inline(always)]
fn gather(soa: &Soa, c: &[u32; SLOTS], k: usize, p: &mut [[L; 3]; 4]) {
    // Indices are valid by construction; the clamp (a select, not a branch)
    // lets the compiler drop the bounds checks.
    let last = soa.x.len() - 1;
    let (x, y, z) = (&soa.x[..=last], &soa.y[..=last], &soa.z[..=last]);
    for (i, pi) in p.iter_mut().enumerate().take(k) {
        for j in 0..W {
            let v = (c[i * W + j] as usize).min(last);
            pi[0][j] = x[v];
            pi[1][j] = y[v];
            pi[2][j] = z[v];
        }
    }
}

#[inline(always)]
fn lsub(a: &[L; 3], b: &[L; 3]) -> [L; 3] {
    let mut r = [[0.0f32; W]; 3];
    for k in 0..3 {
        for j in 0..W {
            r[k][j] = a[k][j] - b[k][j];
        }
    }
    r
}

#[inline(always)]
fn lcross(a: &[L; 3], b: &[L; 3]) -> [L; 3] {
    let mut r = [[0.0f32; W]; 3];
    for j in 0..W {
        r[0][j] = a[1][j] * b[2][j] - a[2][j] * b[1][j];
        r[1][j] = a[2][j] * b[0][j] - a[0][j] * b[2][j];
        r[2][j] = a[0][j] * b[1][j] - a[1][j] * b[0][j];
    }
    r
}

#[inline(always)]
fn ldot(a: &[L; 3], b: &[L; 3]) -> L {
    let mut r = [0.0f32; W];
    for j in 0..W {
        r[j] = a[0][j] * b[0][j] + a[1][j] * b[1][j] + a[2][j] * b[2][j];
    }
    r
}

/// Unit vectors of `m` (zero for degenerate lanes, like [`normalize`]).
#[inline(always)]
fn lunit(m: &[L; 3]) -> [L; 3] {
    let l2 = ldot(m, m);
    let mut r = [[0.0f32; W]; 3];
    for j in 0..W {
        let l = l2[j].sqrt();
        let s = if l > f32::MIN_POSITIVE * 16.0 && l.is_finite() { 1.0 / l } else { 0.0 };
        for k in 0..3 {
            r[k][j] = m[k][j] * s;
        }
    }
    r
}

/// Writes `n * angle` for corner `i` of the block.
#[inline(always)]
fn put(w: &mut [f32; 3 * SLOTS], n: &[L; 3], i: usize, ang: &L) {
    for k in 0..3 {
        for j in 0..W {
            w[(3 * i + k) * W + j] = n[k][j] * ang[j];
        }
    }
}

/// Weighted normals (unit face normal times corner angle) of a block of W
/// triangles, per corner (layout: corner `i`, axis `k`, lane `j` at
/// `(3 * i + k) * W + j`). Out of line for the reason given at `quad_math`.
#[inline(never)]
fn tri_math(p: &[[L; 3]; 4], w: &mut [f32; 3 * SLOTS]) {
    let e = [lsub(&p[1], &p[0]), lsub(&p[2], &p[1]), lsub(&p[0], &p[2])];
    let m = lcross(&e[0], &lsub(&p[2], &p[0]));
    let n = lunit(&m);
    // |e_prev x e_i| is twice the area at every corner.
    let l2 = ldot(&m, &m);
    for i in 0..3 {
        let d = ldot(&e[i], &e[(i + 2) % 3]);
        let a: L = std::array::from_fn(|j| atan2_pos(l2[j].sqrt(), -d[j]));
        put(w, &n, i, &a);
    }
}

/// Weighted normals of a block of W quads, laid out as in `tri_math`.
// Kept out of line: inlined into the gathers, the compiler subtracts the
// gathered scalars before packing them into vectors, which costs more
// than the call.
#[inline(never)]
fn quad_math(p: &[[L; 3]; 4], w: &mut [f32; 3 * SLOTS]) {
    let n = lunit(&lcross(&lsub(&p[2], &p[0]), &lsub(&p[3], &p[1])));
    let e = [lsub(&p[1], &p[0]), lsub(&p[2], &p[1]), lsub(&p[3], &p[2]), lsub(&p[0], &p[3])];
    for i in 0..4 {
        let ep = &e[(i + 3) & 3];
        let x = lcross(ep, &e[i]);
        let s2 = ldot(&x, &x);
        let d = ldot(&e[i], ep);
        let a: L = std::array::from_fn(|j| atan2_pos(s2[j].sqrt(), -d[j]));
        put(w, &n, i, &a);
    }
}

/// `a * b + c`, fused where the target has a fast FMA (aarch64, or x86 built
/// with the `fma` feature) and plain elsewhere (a software fused multiply-add
/// would be far slower). Either way the result is within an ulp or so.
#[inline(always)]
fn madd(a: f32, b: f32, c: f32) -> f32 {
    #[cfg(any(target_arch = "aarch64", target_feature = "fma"))]
    {
        a.mul_add(b, c)
    }
    #[cfg(not(any(target_arch = "aarch64", target_feature = "fma")))]
    {
        a * b + c
    }
}

/// `atan2(y, x)` for `y >= 0`, branch-free, |error| <= 1.5e-7 rad (relative
/// to the angle, so small angles stay accurate). Gives 0 for (0, 0).
// Odd minimax polynomial for atan on [0, 1], fitted for this crate.
#[allow(clippy::excessive_precision)]
#[inline(always)]
pub(crate) fn atan2_pos(y: f32, x: f32) -> f32 {
    let ax = x.abs();
    let mx = y.max(ax);
    let mn = y.min(ax);
    let t = mn / mx.max(f32::MIN_POSITIVE);
    let u = t * t;
    let mut p = 0.002_903_452_1f32;
    for c in [
        -0.016_282_610_6,
        0.043_038_733_3,
        -0.075_336_232_8,
        0.106_546_528_6,
        -0.142_071_276_9,
        0.199_930_533_8,
        -0.333_330_929_3,
        1.0,
    ] {
        p = madd(p, u, c);
    }
    let mut r = t * p;
    if y > ax {
        r = std::f32::consts::FRAC_PI_2 - r;
    }
    if x < 0.0 {
        r = std::f32::consts::PI - r;
    }
    r
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{FaceId, Point3};

    /// Angle-weighted normals in f64: Newell face normals, corner angles by
    /// atan2. The reference both kernels are measured against.
    fn reference(m: &Mesh) -> Vec<[f64; 4]> {
        let p = |v: u32| m.pos[v as usize].map(f64::from);
        let mut acc = vec![[0.0f64; 4]; m.v_he.len()];
        for f in m.faces() {
            let vs: Vec<u32> = m.face_vertices(f).map(|v| v.raw()).collect();
            let k = vs.len();
            let mut n = [0.0f64; 3];
            for i in 0..k {
                let (a, b) = (p(vs[i]), p(vs[(i + 1) % k]));
                n[0] += (a[1] - b[1]) * (a[2] + b[2]);
                n[1] += (a[2] - b[2]) * (a[0] + b[0]);
                n[2] += (a[0] - b[0]) * (a[1] + b[1]);
            }
            let l = (n[0] * n[0] + n[1] * n[1] + n[2] * n[2]).sqrt();
            if l == 0.0 {
                continue;
            }
            for i in 0..k {
                let c = p(vs[i]);
                let a = p(vs[(i + 1) % k]);
                let b = p(vs[(i + k - 1) % k]);
                let (a, b) = ([a[0] - c[0], a[1] - c[1], a[2] - c[2]], [b[0] - c[0], b[1] - c[1], b[2] - c[2]]);
                let x = [a[1] * b[2] - a[2] * b[1], a[2] * b[0] - a[0] * b[2], a[0] * b[1] - a[1] * b[0]];
                let s = (x[0] * x[0] + x[1] * x[1] + x[2] * x[2]).sqrt();
                let ang = s.atan2(a[0] * b[0] + a[1] * b[1] + a[2] * b[2]);
                for d in 0..3 {
                    acc[vs[i] as usize][d] += n[d] / l * ang;
                }
                acc[vs[i] as usize][3] += ang;
            }
        }
        acc
    }

    /// Max angle (rad) between `got` and the reference over vertices whose
    /// reference sum is not (near) zero, and the number of vertices compared.
    fn max_err(m: &Mesh, got: &[Vec3]) -> (f64, usize) {
        let s = err_stats(m, got);
        (s[0], s[3] as usize)
    }

    /// [max error, max error / condition, vertices with error > 1e-6,
    /// vertices compared]. The condition of a vertex is
    /// sum(angles) / |sum(angle * normal)| (1 on a flat fan, large where
    /// faces nearly cancel), so error / condition compares the arithmetic
    /// across meshes of different quality.
    fn err_stats(m: &Mesh, got: &[Vec3]) -> [f64; 4] {
        let r = reference(m);
        let mut worst = 0.0f64;
        let mut worst_norm = 0.0f64;
        let mut over = 0;
        let mut n = 0;
        for v in m.vertices() {
            let a = r[v.index()];
            let la = (a[0] * a[0] + a[1] * a[1] + a[2] * a[2]).sqrt();
            let b = got[v.index()].map(f64::from);
            if la < 1e-3 {
                // Isolated, all-degenerate or cancelling: only require finite.
                assert!(b.iter().all(|x| x.is_finite()), "{v:?}: {b:?}");
                continue;
            }
            let x = [a[1] * b[2] - a[2] * b[1], a[2] * b[0] - a[0] * b[2], a[0] * b[1] - a[1] * b[0]];
            let s = (x[0] * x[0] + x[1] * x[1] + x[2] * x[2]).sqrt();
            let e = s.atan2(a[0] * b[0] + a[1] * b[1] + a[2] * b[2]);
            let lb = (b[0] * b[0] + b[1] * b[1] + b[2] * b[2]).sqrt();
            assert!((lb - 1.0).abs() < 1e-5, "{v:?}: not unit {b:?}");
            worst = worst.max(e);
            worst_norm = worst_norm.max(e * la / a[3]);
            over += (e > 1e-6) as usize;
            n += 1;
        }
        [worst, worst_norm, over as f64, n as f64]
    }

    /// xorshift64*, deterministic test noise in [-1, 1).
    struct Rng(u64);
    impl Rng {
        fn next(&mut self) -> f32 {
            self.0 ^= self.0 >> 12;
            self.0 ^= self.0 << 25;
            self.0 ^= self.0 >> 27;
            let x = self.0.wrapping_mul(0x2545_f491_4f6c_dd1d) >> 40;
            x as f32 / (1u64 << 23) as f32 - 1.0
        }
    }

    fn jitter(m: &mut Mesh, amount: f32, seed: u64) {
        let mut r = Rng(seed);
        for p in m.positions_mut() {
            for c in p.iter_mut() {
                *c += amount * r.next();
            }
        }
    }

    /// A non-manifold polygon soup like real scanned/merged input: three
    /// faces on one edge, a bowtie vertex, flipped winding, a repeated
    /// vertex inside a face, a zero-area face, an n-gon and a stray vertex.
    fn soup(seed: u64) -> Mesh {
        let mut r = Rng(seed);
        let mut pos: Vec<Point3> = (0..40).map(|_| [r.next(), r.next(), r.next()]).collect();
        pos[39] = pos[0]; // coincident vertex
        let faces: Vec<Vec<u32>> = vec![
            vec![0, 1, 2],
            vec![1, 0, 3],
            vec![0, 1, 4], // third face on edge 0-1
            vec![2, 5, 6],
            vec![2, 7, 8], // bowtie at 2
            vec![9, 10, 11, 12],
            vec![12, 11, 10, 13], // flipped neighbour
            vec![14, 15, 14, 16, 17], // repeated vertex
            vec![18, 19, 20],
            vec![18, 18, 19], // collapses to a degenerate
            vec![21, 22, 23, 24, 25, 26, 27], // n-gon
            vec![22, 21, 28],
            vec![29, 30, 31, 32],
            vec![29, 31, 33],
            vec![34, 35, 39],
            vec![35, 36, 37, 38],
        ];
        Mesh::from_polygons(&pos, &faces).unwrap()
    }

    fn test_meshes() -> Vec<(&'static str, Mesh)> {
        let mut v = vec![
            ("sphere", Mesh::uv_sphere(1.0, 24, 12)),
            ("cylinder", Mesh::cylinder(1.0, 2.0, 9, true)),
            ("grid", Mesh::grid(5, 4, 2.0, 1.0)),
            ("cube", Mesh::cube(2.0)),
        ];
        let mut s = Mesh::uv_sphere(1.0, 40, 20);
        jitter(&mut s, 0.02, 7);
        v.push(("noisy sphere", s));
        let mut c = Mesh::cylinder(1.0, 2.0, 13, true);
        jitter(&mut c, 0.05, 9);
        v.push(("noisy cylinder", c));
        // Large enough for several default partitions with `rayon`.
        let mut g = Mesh::grid(120, 90, 3.0, 2.0);
        jitter(&mut g, 0.004, 13);
        v.push(("noisy grid", g));
        for seed in 1..6 {
            v.push(("soup", soup(seed)));
        }
        // Tombstones and isolated vertices.
        let mut g = Mesh::grid(6, 6, 1.0, 1.0);
        jitter(&mut g, 0.01, 3);
        g.delete_face(FaceId::new(7), true).unwrap();
        g.delete_face(FaceId::new(20), false).unwrap();
        g.add_vertex([5.0, 5.0, 5.0]);
        v.push(("tombstones", g));
        // Degenerate geometry: a collapsed quad and a needle triangle.
        let pos = [[0.0, 0.0, 0.0], [1.0, 0.0, 0.0], [1.0, 1.0, 0.0], [0.0, 1.0, 0.0], [2.0, 0.0, 0.0], [2.0, 1e-7, 0.0], [1.0, 0.0, 0.0]];
        v.push(("degenerate", Mesh::from_polygons(&pos, &[vec![0, 1, 2, 3], vec![1, 4, 5], vec![1, 6, 4]]).unwrap()));
        v
    }

    #[test]
    fn kernels_match_f64_reference() {
        for (name, m) in test_meshes() {
            m.validate().unwrap();
            let topo = NormalTopology::new(&m);
            let cached = topo.vertex_normals(&m);
            let (e1, n) = max_err(&m, &cached);
            let (e2, _) = max_err(&m, &vertex_normals(&m));
            let (e3, _) = max_err(&m, &m.vertex_normals());
            eprintln!("{name}: {n} vertices, max error cached {e1:.2e} uncached {e2:.2e} core {e3:.2e} rad");
            assert!(e1 < 2e-6, "{name}: cached {e1}");
            assert!(e2 < 2e-6, "{name}: uncached {e2}");
            assert!(e3 < 2e-6, "{name}: core {e3}");
            // Isolated and deleted vertex slots are zero.
            for v in 0..m.v_he.len() {
                if m.v_he[v] >= DEAD {
                    assert_eq!(cached[v], [0.0; 3]);
                }
            }
            // Reuse (warm scratch) and a clone give the same result.
            assert_eq!(topo.vertex_normals(&m), cached);
            assert_eq!(topo.clone().vertex_normals(&m), cached);
            // Many small partitions (faces spanning several of them).
            for r in [1, 3, 7] {
                let (e, _) = max_err(&m, &NormalTopology::build(&m, Some(r)).vertex_normals(&m));
                assert!(e < 2e-6, "{name}: {r} per partition: {e}");
            }
        }
    }

    #[test]
    fn cache_survives_position_changes() {
        let mut m = Mesh::uv_sphere(1.0, 16, 8);
        let topo = NormalTopology::new(&m);
        for seed in 0..4 {
            jitter(&mut m, 0.05, seed + 11);
            let (e, _) = max_err(&m, &topo.vertex_normals(&m));
            assert!(e < 2e-6, "{e}");
        }
    }

    #[test]
    #[should_panic(expected = "different mesh topology")]
    fn cache_rejects_other_topology() {
        let m = Mesh::grid(3, 3, 1.0, 1.0);
        let topo = NormalTopology::new(&m);
        let mut m2 = m.clone();
        m2.add_vertex([0.0; 3]);
        topo.vertex_normals(&m2);
    }

    #[test]
    fn empty_and_isolated() {
        let m = Mesh::new();
        assert!(NormalTopology::new(&m).vertex_normals(&m).is_empty());
        let mut m = Mesh::new();
        m.add_vertex([1.0, 2.0, 3.0]);
        assert_eq!(NormalTopology::new(&m).vertex_normals(&m), vec![[0.0; 3]]);
    }

    #[test]
    fn atan2_pos_accuracy() {
        let mut worst_rel = 0.0f64;
        for i in 0..=2000 {
            for k in -1000..=1000 {
                let y = i as f32 / 1000.0;
                let x = k as f32 / 700.0;
                let e = (atan2_pos(y, x) as f64 - (y as f64).atan2(x as f64)).abs();
                let r = (y as f64).atan2(x as f64);
                if r > 0.0 {
                    worst_rel = worst_rel.max(e / r);
                }
            }
        }
        assert!(worst_rel < 3e-7, "{worst_rel}");
        assert_eq!(atan2_pos(0.0, 0.0), 0.0);
        assert_eq!(atan2_pos(0.0, -1.0), std::f32::consts::PI);
        // Tiny angles keep their relative accuracy.
        let a = atan2_pos(1e-6, 1.0);
        assert!((a - 1e-6).abs() < 1e-12, "{a}");
    }

    /// Accuracy and speed on the benchmark-size sphere and, if present, the
    /// hlab samples. `cargo test --release -p modelii --lib normals_report
    /// -- --ignored --nocapture`.
    #[test]
    #[ignore]
    fn normals_report() {
        let mut cases = vec![("uv_sphere 1024x512", Mesh::uv_sphere(1.0, 1024, 512))];
        let mut s = Mesh::uv_sphere(1.0, 512, 256);
        jitter(&mut s, 0.002, 5);
        cases.push(("noisy uv_sphere 512x256", s));
        #[cfg(feature = "gltf")]
        {
            // `HLAB_DIR` overrides the default sample location.
            let root = std::env::var_os("HLAB_DIR").map(std::path::PathBuf::from).unwrap_or_else(|| {
                std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../testdata/hlab")
            });
            if let Ok(dirs) = std::fs::read_dir(&root) {
                let mut dirs: Vec<_> = dirs.filter_map(|d| d.ok()).map(|d| d.path()).collect();
                dirs.sort();
                for d in dirs {
                    if let Ok(b) = std::fs::read(d.join("hero.glb")) {
                        let scene = crate::io::gltf::import(&b).unwrap();
                        let name: &'static str = Box::leak(format!("hlab {}", d.file_name().unwrap().to_string_lossy()).into_boxed_str());
                        cases.push((name, scene.objects[0].mesh.clone()));
                    }
                }
            }
        }
        // `NORMALS_DUMP=<dir>` also writes each mesh as JSON for the
        // Blender-side accuracy check (bench-blender/normals_accuracy.py).
        let dump = std::env::var_os("NORMALS_DUMP").map(std::path::PathBuf::from);
        for (name, m) in cases {
            let topo = NormalTopology::new(&m);
            let a = topo.vertex_normals(&m);
            let fmt = |s: [f64; 4]| {
                format!("max {:.2e} rad, max/cond {:.2e}, {} of {} > 1e-6", s[0], s[1], s[2], s[3])
            };
            eprintln!("{name}\n  cached:   {}", fmt(err_stats(&m, &a)));
            eprintln!("  uncached: {}", fmt(err_stats(&m, &vertex_normals(&m))));
            eprintln!("  core:     {}", fmt(err_stats(&m, &m.vertex_normals())));
            if let Some(dir) = &dump {
                // Compact first so vertex indices are dense.
                let mut c = m.clone();
                c.compact();
                let faces: Vec<Vec<u32>> = c.faces().map(|f| c.face_vertices(f).map(|v| v.raw()).collect()).collect();
                let pos: Vec<f32> = c.positions().iter().flatten().copied().collect();
                let j = serde_json::json!({ "name": name, "positions": pos, "faces": faces });
                let file = dir.join(format!("{}.json", name.replace(' ', "_")));
                std::fs::write(file, j.to_string()).unwrap();
            }
        }
    }
}
